/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests devv-virtio-blk on the build machine (run-blkinput.sh), on a
 * device that completes out of order, checks what it is asked, and fails
 * on demand:
 *
 *   blk_test BLOCK_SIZE SIZE_MAX SCATTERED QUEUE_SIZE reset|broken
 */

#include "qnx_stub.h"

#define main driver_main
#include "drivers/blk/main.c"
#undef main

#include "harness.h"

#define DISK (8u << 20)
#define SHARED (2u << 20)
#define SHARED_PAGES (SHARED / PAGE)
#define CLIENTS 40

/* ----- the device ------------------------------------------------------------ */

static uint8_t *disk;
static atomic_bool held;        /* completes nothing */
static atomic_bool failing;     /* completes with an error */
static atomic_bool short_reads; /* says it wrote only the status */
static atomic_bool needs_reset, bogus;
static atomic_bool stopped;
static atomic_uint stopped_queues;

static void
device_request(struct queue *q, int id)
{
   volatile struct vq_desc *desc = &q->vq.desc[id];
   const struct blk_outhdr *hdr = (void *)(uintptr_t)desc->addr;
   CHECK(desc->len == sizeof(*hdr) && desc->flags & 1);
   uint64_t at = hdr->sector * SECTOR;
   const bool in = hdr->type == VIRTIO_BLK_T_IN;
   CHECK(in || hdr->type == VIRTIO_BLK_T_OUT);
   CHECK(at % g.block_size == 0);

   uint32_t written = 0;
   unsigned segments = 0;
   for (desc = &q->vq.desc[desc->next]; desc->flags & 1;
        desc = &q->vq.desc[desc->next]) {
      uint8_t *data = (void *)(uintptr_t)desc->addr;
      CHECK(!!(desc->flags & 2) == in);
      CHECK(!g.size_max || desc->len <= g.size_max);
      CHECK(at <= DISK && desc->len <= DISK - at);
      if (in)
         memcpy(data, disk + at, desc->len);
      else
         memcpy(disk + at, data, desc->len);
      written += in ? desc->len : 0;
      at += desc->len;
      segments++;
   }
   CHECK(segments && segments <= g.seg_max && at % g.block_size == 0);
   CHECK(desc->len == 1 && desc->flags & 2);
   *(uint8_t *)(uintptr_t)desc->addr = failing ? 1 : VIRTIO_BLK_S_OK;
   device_complete(&q->vq, (uint32_t)id, short_reads ? 1 : written + 1);
}

static void *
device_thread(void *arg)
{
   struct queue *q = arg;
   uint16_t seen = 0;
   while (!stopped) {
      if (bogus && q->index == 0) {
         device_complete(&q->vq, q->vq.size + 5u, 1);
         bogus = false;
      }
      int ids[8], n = 0;
      while (!held && n < 8 && (ids[n] = device_next(&q->vq, &seen)) >= 0)
         n++;
      if (!n)
         usleep(20);
      while (n > 0)
         device_request(q, ids[--n]);
   }
   stopped_queues++;
   return NULL;
}

bool
vpci_needs_reset(struct vpci *dev)
{
   return needs_reset;
}

int
vpci_reset(struct vpci *dev)
{
   stopped = true;
   while (stopped_queues < g.nqueues)
      usleep(10);
   return 0;
}

/* ----- shared memory ------------------------------------------------------------ */

static bool scattered;
static uint8_t *shared;   /* the client's */
static uint8_t *physical; /* its pages, as they lie in physical memory */

int
shm_open_handle(shm_handle_t handle, int flags)
{
   return dup((int)handle);
}

/* Of the driver's mapping, which it goes through from its start. */
int
mem_offset(const void *addr, int fd, size_t length, off_t *offset,
           size_t *contig)
{
   static const uint8_t *base;
   if (length == SHARED)
      base = addr;
   const size_t page = (size_t)((const uint8_t *)addr - base) / PAGE;
   *offset = (off_t)(uintptr_t)(scattered
                                   ? physical + (SHARED_PAGES - 1 - page) * PAGE
                                   : (const uint8_t *)addr);
   *contig = scattered ? PAGE : length;
   return 0;
}

static int
make_shared(void)
{
   const int fd = memfd_create("shared", 0);
   CHECK(fd >= 0 && !ftruncate(fd, SHARED));
   shared = mmap(NULL, SHARED, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
   physical = mmap(NULL, SHARED, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
   CHECK(shared != MAP_FAILED && physical != MAP_FAILED);
   for (size_t i = 0; i < SHARED_PAGES; i++)
      CHECK(mmap(physical + (SHARED_PAGES - 1 - i) * PAGE, PAGE,
                 PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED, fd,
                 (off_t)(i * PAGE)) != MAP_FAILED);
   return fd;
}

/* ----- clients --------------------------------------------------------------------- */

/* The resource manager library holds it around each handler. */
static pthread_mutex_t attr_lock = PTHREAD_MUTEX_INITIALIZER;

static struct vblk_ocb *
open_device(void)
{
   struct vblk_ocb *o = ocb_calloc(NULL, NULL);
   CHECK(o);
   o->base.ioflag = _IO_FLAG_RD;
   return o;
}

#define CURRENT (-2) /* the open's offset, rather than one given */

struct rw_msg {
   io_read_t io;
   struct _xtype_offset at;
};

static struct rw_msg
rw_msg(uint64_t n, off_t at)
{
   return (struct rw_msg){
      .io.i = {.nbytes = (uint32_t)n,
               .nbytes_hi = (uint32_t)(n >> 32),
               .xtype = at == CURRENT ? _IO_XTYPE_NONE : _IO_XTYPE_OFFSET},
      .at.offset = at,
   };
}

/* These return the bytes done, or an error, negated. */
static long
do_read(struct vblk_ocb *o, void *buf, uint64_t n, off_t at)
{
   struct call c;
   call_init(&c, buf, n);
   struct rw_msg msg = rw_msg(n, at);
   resmgr_context_t ctp = {.rcvid = (rcvid_t)&c};
   pthread_mutex_lock(&attr_lock);
   const int ret = io_read(&ctp, &msg.io, o);
   pthread_mutex_unlock(&attr_lock);
   const int err = call_finish(&c, ret);
   return err ? -err : c.status;
}

/* (have: how much of the n bytes the client's message has) */
static long
do_write(struct vblk_ocb *o, const void *buf, size_t n, off_t at, size_t have)
{
   struct call c;
   call_init(&c, NULL, 0);
   struct rw_msg msg = rw_msg(n, at);
   uint8_t *all = malloc(sizeof(msg) + have);
   CHECK(all);
   memcpy(all, &msg, sizeof(msg));
   memcpy(all + sizeof(msg), buf, have);
   resmgr_context_t ctp = {
      .rcvid = (rcvid_t)&c, .msg = all, .size = sizeof(msg) + have};
   pthread_mutex_lock(&attr_lock);
   const int ret = io_write(&ctp, &msg.io, o);
   pthread_mutex_unlock(&attr_lock);
   const int err = call_finish(&c, ret);
   free(all);
   return err ? -err : c.status;
}

static int
do_devctl(struct vblk_ocb *o, int dcmd, void *data, size_t size)
{
   struct {
      io_devctl_t io;
      uint8_t data[64];
   } msg = {.io.i = {.dcmd = dcmd, .nbytes = (uint32_t)size}};
   CHECK(size <= sizeof(msg.data));
   memcpy(msg.data, data, size);
   uint8_t reply[sizeof(struct _io_devctl_reply) + 64] = {0};
   struct call c;
   call_init(&c, reply, sizeof(reply));
   resmgr_context_t ctp = {.rcvid = (rcvid_t)&c};
   pthread_mutex_lock(&attr_lock);
   const int ret = io_devctl(&ctp, &msg.io, o);
   pthread_mutex_unlock(&attr_lock);
   const int err = call_finish(&c, ret);
   if (!err && dcmd != DCMD_VBLK_READ)
      memcpy(data, reply + sizeof(struct _io_devctl_reply), size);
   return err;
}

static int
do_direct(struct vblk_ocb *o, uint32_t id, uint32_t count, uint64_t offset,
          uint64_t sector)
{
   struct vblk_qnx_read args = {id, count, offset, sector};
   return do_devctl(o, DCMD_VBLK_READ, &args, sizeof(args));
}

static uint32_t
do_attach(struct vblk_ocb *o, int fd)
{
   struct vblk_qnx_attach args = {.handle = (shm_handle_t)fd, .size = SHARED};
   CHECK(!do_devctl(o, DCMD_VBLK_ATTACH, &args, sizeof(args)));
   return args.id;
}

/* ----- tests ------------------------------------------------------------------------- */

static void
test_ranges(struct vblk_ocb *o, uint8_t *buf)
{
   const size_t block = g.block_size;
   const long most = (long)g.max_transfer;

   CHECK(do_read(o, buf, 100, DISK) == 0);
   CHECK(do_read(o, buf, 0, 5) == 0);
   CHECK(do_read(o, buf, 1, -1) == -EINVAL);
   CHECK(do_read(o, buf, 100, DISK - 40) == 40);
   CHECK(!memcmp(buf, disk + DISK - 40, 40));
   CHECK(do_read(o, buf, 4u << 20, 513) == most - (long)(513 % block));
   CHECK(!memcmp(buf, disk + 513, (size_t)most - 513 % block));
   CHECK(do_read(o, buf, 1ull << 32, 0) == most);
   CHECK(do_read(o, buf, 700, CURRENT) == 700 && o->base.offset == 700);
   CHECK(do_read(o, buf, 700, CURRENT) == 700 && o->base.offset == 1400);
   CHECK(!memcmp(buf, disk + 700, 700));

   CHECK(do_write(o, buf, block, DISK, block) == -ENOSPC);
   CHECK(do_write(o, buf, 2 * block, (off_t)(DISK - block), 2 * block) ==
         (long)block);
   CHECK(do_write(o, buf, block - 1, 0, block) == -EINVAL);
   CHECK(do_write(o, buf, block, 256, block) == -EINVAL);
   CHECK(do_write(o, buf, 2 * block, 0, block) == -EFAULT);
   CHECK(do_write(o, disk, 2u << 20, 0, 2u << 20) == most);
}

static void
test_direct(struct vblk_ocb *o, uint32_t id)
{
   const uint32_t block = g.block_size / SECTOR;
   const uint64_t disk_end = DISK / SECTOR;

   CHECK(!do_direct(o, id, block, PAGE, 64));
   CHECK(!memcmp(shared + PAGE, disk + 64 * SECTOR, g.block_size));
   /* As much as the device takes of the memory's pieces, and more. */
   const uint32_t pages = g.seg_max < 256 ? g.seg_max : 256;
   if (!g.size_max || g.size_max >= PAGE) {
      CHECK(!do_direct(o, id, pages * 8, PAGE, 8));
      CHECK(!memcmp(shared + PAGE, disk + PAGE, pages * PAGE));
   }
   if (scattered)
      CHECK(do_direct(o, id, pages * 8 + 8, PAGE, 8) == E2BIG);

   CHECK(do_direct(o, id, 8, -(uint64_t)PAGE, 0) == EINVAL);
   CHECK(do_direct(o, id, 8, -(uint64_t)SECTOR, 0) == EINVAL);
   CHECK(do_direct(o, id, 8, SHARED - SECTOR, 0) == EINVAL);
   CHECK(do_direct(o, id, 8, 0, UINT64_MAX) == EINVAL);
   CHECK(do_direct(o, id, 8, 0, UINT64_MAX - 7) == EINVAL);
   CHECK(do_direct(o, id, 8, 0, disk_end - 1) == EINVAL);
   CHECK(do_direct(o, id, 0, 0, 0) == EINVAL);
   CHECK(do_direct(o, id, 4096, 0, 0) == EINVAL);
   CHECK(do_direct(o, id, UINT32_MAX, 0, 0) == EINVAL);
   CHECK(do_direct(o, id, 8, 100, 0) == EINVAL);
   CHECK(do_direct(o, id + 1, 8, 0, 0) == EINVAL);
   if (block > 1) {
      CHECK(do_direct(o, id, 1, 0, 0) == EINVAL);
      CHECK(do_direct(o, id, block, 0, 1) == EINVAL);
   }

   struct vblk_qnx_attach args = {.size = SHARED};
   o->base.ioflag = 0;
   CHECK(do_devctl(o, DCMD_VBLK_ATTACH, &args, sizeof(args)) == EBADF);
   o->base.ioflag = _IO_FLAG_RD;
}

/* Reads anywhere in the disk's first half, and writes of its own part of
 * the second.
 */
static void *
busy_client(void *arg)
{
   unsigned seed = (unsigned)(uintptr_t)arg;
   const off_t own = DISK / 2 + (off_t)(uintptr_t)arg * 65536;
   struct vblk_ocb *o = open_device();
   uint8_t *buf = malloc(1u << 20);
   for (int i = 0; i < 150; i++) {
      const off_t at = rand_r(&seed) % (DISK / 2 - (1u << 20));
      const size_t n = 1 + rand_r(&seed) % (i % 10 ? 9000 : 1u << 20);
      const long got = do_read(o, buf, n, at);
      CHECK(got > 0 && got <= (long)n && !memcmp(buf, disk + at, (size_t)got));
      if (i % 4 == 0) {
         const size_t len =
            g.block_size * (1 + rand_r(&seed) % (65536 / g.block_size));
         memset(buf, i, len);
         CHECK(do_write(o, buf, len, own, len) == (long)len);
         CHECK(!memcmp(disk + own, buf, len));
      }
   }
   free(buf);
   ocb_free(o);
   return NULL;
}

struct direct_client {
   struct vblk_ocb *o;
   uint32_t id;
};

static void *
direct_client(void *arg)
{
   const struct direct_client *c = arg;
   return (void *)(intptr_t)do_direct(c->o, c->id, g.block_size / SECTOR, 0, 0);
}

/* Reads or writes until that fails. */
static void *
client_until_error(void *arg)
{
   struct vblk_ocb *o = open_device();
   uint8_t *buf = malloc(8192);
   long ret;
   do {
      ret = (uintptr_t)arg % 2 ? do_read(o, buf, 5000, PAGE)
                               : do_write(o, buf, 8192, 5u << 20, 8192);
   } while (ret > 0);
   free(buf);
   ocb_free(o);
   return (void *)(intptr_t)-ret;
}

/* That each queue has all of its requests back. */
static void
check_idle(void)
{
   usleep(20000); /* (clients are replied to first) */
   for (unsigned i = 0; i < g.nqueues; i++) {
      struct queue *q = &g.queues[i];
      unsigned n = 0;
      pthread_mutex_lock(&q->lock);
      for (struct req *r = q->free; r; r = r->next)
         n++;
      CHECK(n == q->vq.size / 3u);
      CHECK(g.lost || q->vq.num_free == q->vq.size);
      pthread_mutex_unlock(&q->lock);
   }
}

int
main(int argc, char **argv)
{
   CHECK(argc == 6);
   const uint32_t block_size = (uint32_t)atoi(argv[1]);
   const uint32_t size_max = (uint32_t)atoi(argv[2]);
   scattered = atoi(argv[3]);
   queue_size = (uint16_t)atoi(argv[4]);

   disk = malloc(DISK);
   for (uint32_t i = 0; i < DISK; i++)
      disk[i] = (uint8_t)(i * 2654435761u >> 24);
   const uint64_t sectors = DISK / SECTOR;
   const uint32_t seg_max = 254;
   const uint16_t queues = 3;
   memcpy(config, &sectors, 8);
   memcpy(config + 8, &size_max, 4);
   memcpy(config + 12, &seg_max, 4);
   memcpy(config + 20, &block_size, 4);
   memcpy(config + 34, &queues, 2);
   offered = 1ull << VIRTIO_F_VERSION_1 | 1ull << VIRTIO_BLK_F_SEG_MAX |
             1ull << VIRTIO_BLK_F_BLK_SIZE | 1ull << VIRTIO_BLK_F_MQ |
             (size_max ? 1ull << VIRTIO_BLK_F_SIZE_MAX : 0);
   CHECK(!device_init(0, MAX_QUEUES) && g.nqueues == queues);
   pthread_t thread[CLIENTS + 1];
   for (unsigned i = 0; i < g.nqueues; i++)
      pthread_create(&thread[i], NULL, device_thread, &g.queues[i]);

   struct vblk_ocb *o = open_device();
   uint8_t *buf = malloc(4u << 20);
   const int fd = make_shared();
   struct direct_client direct = {o, do_attach(o, fd)};
   test_ranges(o, buf);
   test_direct(o, direct.id);

   failing = true;
   for (int i = 0; i < 9; i++)
      CHECK(do_read(o, buf, 100, 0) == -EIO);
   failing = false;
   short_reads = true;
   CHECK(do_read(o, buf, 100, 0) == -EIO);
   CHECK(do_direct(o, direct.id, g.block_size / SECTOR, 0, 0) == EIO);
   short_reads = false;

   for (uintptr_t i = 0; i < CLIENTS; i++)
      pthread_create(&thread[i], NULL, busy_client, (void *)i);
   for (int i = 0; i < CLIENTS; i++)
      pthread_join(thread[i], NULL);
   check_idle();

   /* Closed with reads into its memory on the device: it, and the memory,
    * stay until they are done.
    */
   memset(shared, 0, PAGE);
   held = true;
   const unsigned reads = queue_size >= 16 ? 10 : 2;
   for (unsigned i = 0; i < reads; i++)
      pthread_create(&thread[i], NULL, direct_client, &direct);
   for (unsigned on = 0; on < reads; usleep(10)) {
      pthread_mutex_lock(&g.ocb_lock);
      on = o->reads;
      pthread_mutex_unlock(&g.ocb_lock);
   }
   pthread_mutex_lock(&attr_lock);
   ocb_free(o);
   pthread_mutex_unlock(&attr_lock);
   held = false;
   for (unsigned i = 0; i < reads; i++) {
      void *err;
      pthread_join(thread[i], &err);
      CHECK(!err);
   }
   CHECK(!memcmp(shared, disk, g.block_size));
   check_idle();

   /* The device fails, with requests of every kind on it, and more waiting
    * for a place: all end.
    */
   direct.o = o = open_device();
   direct.id = do_attach(o, fd);
   for (uintptr_t i = 0; i < CLIENTS; i++)
      pthread_create(&thread[i], NULL, client_until_error, (void *)i);
   usleep(20000);
   held = true;
   pthread_create(&thread[CLIENTS], NULL, direct_client, &direct);
   usleep(2000);
   if (!strcmp(argv[5], "broken"))
      bogus = true;
   else
      needs_reset = true;
   for (int i = 0; i <= CLIENTS; i++) {
      void *err;
      pthread_join(thread[i], &err);
      CHECK((intptr_t)err == EIO);
   }
   CHECK(do_read(o, buf, 100, 0) == -EIO);
   CHECK(do_read(o, buf, 100, DISK) == 0);
   CHECK(do_direct(o, direct.id, g.block_size / SECTOR, 0, 0) == EIO);
   ocb_free(o);
   check_idle();
   _exit(0); /* (the driver's threads go on) */
}
