/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests drivers/virtgpu/gpu.c on the build machine (run-virtgpu.sh), against
 * a device that keeps account of contexts, resources, mappings and
 * scanouts, and stops the test when it is told something that makes no
 * sense.  Its fences complete late and out of order.  Threads do at random
 * what clients do, on the same few contexts, with handles that other
 * threads may have closed.
 */

#define _GNU_SOURCE
#include "../../drivers/virtgpu/gpu.c"

#include <stdatomic.h>
#include <semaphore.h>
#include <stdio.h>

int log_verbosity;

#define CHECK(c)                                                             \
   do {                                                                      \
      if (!(c)) {                                                            \
         fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c);             \
         abort();                                                            \
      }                                                                      \
   } while (0)

/* ----- the system ---------------------------------------------------------- */

static sem_t irq_sem;
static atomic_int open_fds;
static atomic_long unblocked_rcvid; /* MsgInfo() says so of this one */

int
MsgInfo(rcvid_t rcvid, struct _msg_info *info)
{
   info->flags = rcvid == unblocked_rcvid ? _NTO_MI_UNBLOCK_REQ : 0;
   return 0;
}

int
InterruptAttachThread(int irq, unsigned flags)
{
   return 1;
}

int
InterruptWait(int flags, const uint64_t *timeout)
{
   struct timespec t;
   clock_gettime(CLOCK_REALTIME, &t);
   t.tv_nsec += 10000000;
   if (t.tv_nsec >= 1000000000) {
      t.tv_nsec -= 1000000000;
      t.tv_sec++;
   }
   return sem_timedwait(&irq_sem, &t);
}

int
InterruptUnmask(int irq, int id)
{
   return 0;
}

int
TimerTimeout(int clock, int flags, const void *event, const uint64_t *timeout,
             uint64_t *left)
{
   return 0;
}

int
stub_shm_open(const char *name, int oflag, int mode)
{
   const int fd = open("/dev/null", O_RDWR | O_CLOEXEC);
   if (fd >= 0)
      open_fds++;
   return fd;
}

int
shm_ctl(int fd, int flags, uint64_t paddr, uint64_t size)
{
   return 0;
}

int
shm_create_handle(int fd, pid_t pid, int flags, shm_handle_t *handle,
                  int options)
{
   *handle = fd;
   return 0;
}

int
shm_revoke(int fd, pid_t pid)
{
   open_fds--; /* the driver closes it next */
   return 0;
}

void *
dma_alloc(size_t size, uint64_t *phys)
{
   void *p = aligned_alloc(4096, (size + 4095) & ~(size_t)4095);
   if (p)
      memset(p, 0, size);
   *phys = (uintptr_t)p;
   return p;
}

void
dma_free(void *p, size_t size)
{
   free(p);
}

/* ----- the device ---------------------------------------------------------- */

#define REGION_SIZE (64u << 20)
#define ALIGNMENT 65536
#define MAX_RES 400000

static struct {
   bool used, failed, mapped;
   uint64_t size, off;
   uint64_t attached[MAX_CONTEXTS / 64 + 1];
} *res;
static uint32_t res_count;
static bool ctxs[MAX_CONTEXTS];
static uint32_t ctx_count;
static bool region[REGION_SIZE / ALIGNMENT];
static uint32_t shown[2];
static atomic_bool device_stop, device_mute, device_bad;
static struct vpci *the_dev;
static struct vq *the_q;
static uint16_t dev_seen;
static struct virtio_gpu_config config = {
   .num_scanouts = 2, .num_capsets = 1, .blob_alignment = ALIGNMENT};

struct late {
   uint16_t head;
   uint32_t len;
};
static struct late late[256];
static unsigned late_count;

static void
device_complete(uint16_t head, uint32_t len)
{
   volatile struct vq_used_elem *ring =
      (volatile struct vq_used_elem *)(the_q->used + 2);
   const uint16_t i = the_q->used[1];
   ring[i % the_q->size].id = head;
   ring[i % the_q->size].len = len;
   atomic_thread_fence(memory_order_seq_cst);
   the_q->used[1] = (uint16_t)(i + 1);
}

static uint32_t
device_run(const void *cmd, size_t cmd_size, void *resp, size_t resp_size)
{
   const struct virtio_gpu_ctrl_hdr *hdr = cmd;
   CHECK(cmd_size >= sizeof(*hdr) && resp_size >= sizeof(*hdr));
   const uint32_t ctx = hdr->ctx_id;

   switch (hdr->type) {
   case VIRTIO_GPU_CMD_GET_CAPSET_INFO: {
      struct virtio_gpu_resp_capset_info *info = resp;
      info->capset_id = 4;
      info->capset_max_size = 160;
      return VIRTIO_GPU_RESP_OK_CAPSET_INFO;
   }
   case VIRTIO_GPU_CMD_GET_CAPSET:
      CHECK(resp_size == sizeof(*hdr) + 160);
      return VIRTIO_GPU_RESP_OK_CAPSET;
   case VIRTIO_GPU_CMD_CTX_CREATE:
      CHECK(ctx && ctx < MAX_CONTEXTS && !ctxs[ctx]);
      ctxs[ctx] = true;
      ctx_count++;
      return VIRTIO_GPU_RESP_OK_NODATA;
   case VIRTIO_GPU_CMD_CTX_DESTROY:
      CHECK(ctx < MAX_CONTEXTS && ctxs[ctx]);
      ctxs[ctx] = false;
      ctx_count--;
      return VIRTIO_GPU_RESP_OK_NODATA;
   case VIRTIO_GPU_CMD_SUBMIT_3D: {
      const struct virtio_gpu_cmd_submit *c = cmd;
      CHECK(ctxs[ctx] && c->size == cmd_size - sizeof(*c));
      for (uint32_t i = 0; i < c->size; i++)
         CHECK(((const uint8_t *)(c + 1))[i] == 0x5a);
      return rand() % 50 ? VIRTIO_GPU_RESP_OK_NODATA
                         : VIRTIO_GPU_RESP_ERR_UNSPEC;
   }
   case VIRTIO_GPU_CMD_RESOURCE_CREATE_BLOB: {
      const struct virtio_gpu_resource_create_blob *c = cmd;
      CHECK(ctxs[ctx] && c->resource_id && c->resource_id < MAX_RES);
      CHECK(!res[c->resource_id].used && c->size && c->size % ALIGNMENT == 0);
      memset(&res[c->resource_id], 0, sizeof(res[0]));
      res[c->resource_id].used = true;
      res[c->resource_id].size = c->size;
      res[c->resource_id].failed = rand() % 50 == 0;
      res_count++;
      return res[c->resource_id].failed ? VIRTIO_GPU_RESP_ERR_OUT_OF_MEMORY
                                        : VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE:
   case VIRTIO_GPU_CMD_CTX_DETACH_RESOURCE: {
      const struct virtio_gpu_ctx_resource *c = cmd;
      CHECK(ctxs[ctx] && c->resource_id < MAX_RES && res[c->resource_id].used);
      uint64_t *word = &res[c->resource_id].attached[ctx / 64];
      const uint64_t bit = 1ull << ctx % 64;
      const bool attach = hdr->type == VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE;
      CHECK(!(*word & bit) == attach);
      *word ^= bit;
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_RESOURCE_MAP_BLOB: {
      const struct virtio_gpu_resource_map_blob *c = cmd;
      CHECK(res[c->resource_id].used && !res[c->resource_id].mapped);
      if (res[c->resource_id].failed)
         return VIRTIO_GPU_RESP_ERR_INVALID_RESOURCE_ID;
      const uint64_t size = res[c->resource_id].size;
      CHECK(c->offset % ALIGNMENT == 0 && c->offset + size <= REGION_SIZE);
      for (uint64_t i = 0; i < size / ALIGNMENT; i++) {
         CHECK(!region[c->offset / ALIGNMENT + i]);
         region[c->offset / ALIGNMENT + i] = true;
      }
      res[c->resource_id].mapped = true;
      res[c->resource_id].off = c->offset;
      ((struct virtio_gpu_resp_map_info *)resp)->map_info = 1;
      return VIRTIO_GPU_RESP_OK_MAP_INFO;
   }
   case VIRTIO_GPU_CMD_RESOURCE_UNMAP_BLOB: {
      const struct virtio_gpu_resource_unmap_blob *c = cmd;
      CHECK(res[c->resource_id].used && res[c->resource_id].mapped);
      for (uint64_t i = 0; i < res[c->resource_id].size / ALIGNMENT; i++)
         region[res[c->resource_id].off / ALIGNMENT + i] = false;
      res[c->resource_id].mapped = false;
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_RESOURCE_UNREF: {
      const struct virtio_gpu_resource_unref *c = cmd;
      CHECK(res[c->resource_id].used && !res[c->resource_id].mapped);
      CHECK(shown[0] != c->resource_id && shown[1] != c->resource_id);
      for (unsigned i = 0; i < MAX_CONTEXTS / 64; i++)
         CHECK(!res[c->resource_id].attached[i]);
      res[c->resource_id].used = false;
      res_count--;
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_SET_SCANOUT_BLOB: {
      const struct virtio_gpu_set_scanout_blob *c = cmd;
      CHECK(c->scanout_id < 2);
      CHECK(!c->resource_id || res[c->resource_id].used);
      if (res[c->resource_id].failed)
         return VIRTIO_GPU_RESP_ERR_INVALID_RESOURCE_ID;
      shown[c->scanout_id] = c->resource_id;
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_RESOURCE_FLUSH: {
      const struct virtio_gpu_resource_flush *c = cmd;
      CHECK(shown[0] == c->resource_id || shown[1] == c->resource_id);
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_QEMU_RESOURCE_MODIFIER: {
      const struct virtio_gpu_cmd_qemu_resource_modifier *c = cmd;
      CHECK(res[c->resource_id].used);
      return VIRTIO_GPU_RESP_OK_NODATA;
   }
   case VIRTIO_GPU_CMD_GET_DISPLAY_INFO: {
      struct virtio_gpu_resp_display_info *info = resp;
      info->pmodes[0].enabled = 1;
      info->pmodes[0].r.width = 640;
      info->pmodes[0].r.height = 480;
      return VIRTIO_GPU_RESP_OK_DISPLAY_INFO;
   }
   case VIRTIO_GPU_CMD_GET_EDID:
      return VIRTIO_GPU_RESP_OK_EDID;
   case VIRTIO_GPU_CMD_QEMU_GET_SCANOUT_FORMATS: {
      struct virtio_gpu_resp_qemu_scanout_formats *f = resp;
      f->count = 1000; /* more than there are */
      f->formats[0].fourcc = 1;
      return VIRTIO_GPU_RESP_OK_QEMU_SCANOUT_FORMATS;
   }
   default:
      CHECK(!"known command");
      return 0;
   }
}

static void *
device_thread(void *arg)
{
   while (!device_stop) {
      unsigned work = 0;
      atomic_thread_fence(memory_order_seq_cst);
      if (device_bad) {
         device_bad = false;
         device_complete(the_q->size, 0);
         work++;
      }
      while (!device_mute && dev_seen != the_q->avail[1]) {
         atomic_thread_fence(memory_order_seq_cst);
         const uint16_t head = the_q->avail[2 + dev_seen++ % the_q->size];
         const struct vq_desc c = the_q->desc[head];
         const struct vq_desc r = the_q->desc[c.next];
         struct virtio_gpu_ctrl_hdr *resp = (void *)(uintptr_t)r.addr;
         const struct virtio_gpu_ctrl_hdr *cmd = (void *)(uintptr_t)c.addr;
         resp->type = device_run(cmd, c.len, resp, r.len);
         if (cmd->flags & VIRTIO_GPU_FLAG_FENCE)
            late[late_count++] = (struct late){head, r.len};
         else
            device_complete(head, r.len);
         work++;
      }
      while (late_count && !device_mute && (rand() % 4 || late_count > 100)) {
         const unsigned i = (unsigned)rand() % late_count;
         device_complete(late[i].head, late[i].len);
         late[i] = late[--late_count];
         work++;
      }
      if (work)
         sem_post(&irq_sem);
      else
         usleep(rand() % 50);
   }
   return NULL;
}

int
vpci_open(struct vpci *dev, unsigned type, unsigned instance)
{
   dev->irq = 1;
   dev->msix = true;
   dev->shm[VIRTIO_GPU_SHM_ID_HOST_VISIBLE] =
      (struct vpci_shm_region){true, 1ull << 40, REGION_SIZE};
   the_dev = dev;
   return 0;
}

int
vpci_negotiate(struct vpci *dev, uint64_t wanted, uint64_t required)
{
   dev->features = wanted;
   return 0;
}

int
vpci_setup_queue(struct vpci *dev, struct vq *vq, uint16_t index,
                 uint16_t max_size)
{
   static uint16_t notify;
   uint64_t phys;
   /* small, for threads to wait for room in it */
   const uint16_t size = index ? 16 : 32;
   void *mem = dma_alloc(vq_layout(size).size, &phys);
   CHECK(mem && !vq_init(vq, index, size, mem));
   vq->notify = &notify;
   if (!index)
      the_q = vq;
   return 0;
}

static pthread_t device;

void
vpci_driver_ok(struct vpci *dev)
{
   CHECK(!pthread_create(&device, NULL, device_thread, NULL));
}

void
vpci_fail(struct vpci *dev)
{
}

int
vpci_reset(struct vpci *dev)
{
   return 0;
}

bool
vpci_needs_reset(struct vpci *dev)
{
   return false;
}

uint8_t
vpci_isr(struct vpci *dev)
{
   return 0;
}

void
vpci_read_device_cfg(struct vpci *dev, size_t offset, void *data, size_t size)
{
   memcpy(data, (const uint8_t *)&config + offset, size);
}

void
vpci_write_device_cfg32(struct vpci *dev, size_t offset, uint32_t value)
{
   config.events_read &= ~value;
}

/* ----- clients ------------------------------------------------------------- */

static int
read_commands_stub(void *cookie, void *dst, size_t size, size_t offset)
{
   memset(dst, 0x5a, size);
   return 0;
}

static struct gpu_ctx *
new_ctx(void)
{
   struct gpu_ctx *ctx = gpu_ctx_create(getpid());
   const struct virtgpu_qnx_context_init init = {.capset_id = 4,
                                                 .num_rings = 4};
   CHECK(ctx && !gpu_ctx_init(ctx, &init));
   CHECK(gpu_ctx_init(ctx, &init) == EBUSY);
   return ctx;
}

static uint32_t
new_blob(struct gpu_ctx *ctx, uint64_t size)
{
   struct virtgpu_qnx_create_blob b = {
      .blob_mem = VIRTGPU_QNX_BLOB_MEM_HOST3D,
      .blob_flags = VIRTGPU_QNX_BLOB_FLAG_USE_MAPPABLE,
      .size = size,
      .cmd_size = 100,
   };
   CHECK(!gpu_create_blob(ctx, &b, read_commands_stub, NULL));
   return b.handle;
}

static int
wait_sync(struct gpu_ctx *ctx, uint32_t handle, uint64_t value,
          uint64_t timeout, rcvid_t rcvid)
{
   const struct virtgpu_qnx_wait wait = {.timeout_ns = timeout,
                                         .sync_count = 1};
   const struct virtgpu_qnx_sync_point point = {.handle = handle,
                                                .value = value};
   struct gpu_waiter w = {.rcvid = rcvid};
   return gpu_wait(ctx, &wait, &point, &w);
}

static int
submit(struct gpu_ctx *ctx, uint32_t handle, uint64_t value, uint32_t size)
{
   const struct virtgpu_qnx_execbuffer exec = {
      .ring_idx = (uint32_t)(value % 4), .sync_count = 1, .cmd_size = size};
   const struct virtgpu_qnx_sync_point point = {.handle = handle,
                                                .value = value};
   return gpu_execbuffer(ctx, &exec, &point, read_commands_stub, NULL);
}

#define CTXS 3
#define THREADS 12
#define OPS 4000
static struct gpu_ctx *shared[CTXS];
static _Atomic uint64_t tokens[8];

static void *
client_thread(void *arg)
{
   unsigned seed = (unsigned)(uintptr_t)arg;
   const rcvid_t rcvid = 100 + (rcvid_t)(uintptr_t)arg;
   for (unsigned n = 0; n < OPS; n++) {
      struct gpu_ctx *ctx = shared[rand_r(&seed) % CTXS];
      const uint32_t handle = 1 + rand_r(&seed) % 80;
      struct gpu_waiter w = {.rcvid = rcvid};
      switch (rand_r(&seed) % 16) {
      case 0:
      case 1:
      case 2:
         new_blob(ctx, 1 + rand_r(&seed) % (1 << 20));
         break;
      case 3:
      case 4:
         gpu_close(ctx, handle);
         break;
      case 5:
      case 6: {
         struct virtgpu_qnx_map map = {.handle = handle};
         gpu_map(ctx, &map);
         break;
      }
      case 7: {
         struct virtgpu_qnx_export ex = {.handle = handle};
         if (!gpu_export(ctx, &ex)) {
            CHECK(ex.token);
            tokens[rand_r(&seed) % 8] = ex.token;
         }
         break;
      }
      case 8:
      case 9: {
         struct virtgpu_qnx_import im = {.token = tokens[rand_r(&seed) % 8]};
         const int ret = gpu_import(ctx, &im);
         CHECK(ret == ENOENT || (!ret && im.handle && im.res_id && im.size));
         break;
      }
      case 10:
      case 11: {
         struct virtgpu_qnx_flip flip = {
            .scanout = rand_r(&seed) % 2,
            .handle = handle,
            .format = VIRTGPU_QNX_FORMAT_B8G8R8X8,
            .width = 16,
            .height = 16,
            .stride = 64,
            .modifier = rand_r(&seed) % 2,
         };
         if (!gpu_flip(ctx, &flip, NULL, &w)) {
            const struct virtgpu_qnx_wait_flip wait = {
               .scanout = flip.scanout, .seq = flip.seq,
               .timeout_ns = rand_r(&seed) % 2 ? UINT64_MAX : 1000};
            const int ret = gpu_wait_flip(ctx, &wait, &w);
            CHECK(!ret || ret == ETIMEDOUT);
         }
         break;
      }
      case 12:
         gpu_release_scanout(ctx, rand_r(&seed) % 2);
         break;
      case 13:
         gpu_sync_destroy(ctx, handle);
         break;
      case 14: {
         struct virtgpu_qnx_sync_create c = {0};
         CHECK(!gpu_sync_create(ctx, &c));
         const uint64_t value = 1 + rand_r(&seed) % 4;
         if (!submit(ctx, c.handle, value, rand_r(&seed) % 10000)) {
            /* (another thread may destroy it, or make another of it) */
            const int ret = wait_sync(ctx, c.handle, value, 20000000, rcvid);
            CHECK(!ret || ret == EINVAL || ret == ETIMEDOUT);
         }
         break;
      }
      case 15: {
         if (!(rand_r(&seed) % 8)) {
            pthread_mutex_lock(&g.lock);
            g.display_generation++;
            pthread_mutex_unlock(&g.lock);
         }
         struct virtgpu_qnx_scanout_formats f = {0};
         CHECK(!gpu_scanout_formats(&f) && f.count == 128);
         struct virtgpu_qnx_display_info info;
         CHECK(!gpu_display_info(&info) && info.displays[0].width == 640);

         /* an open for a resource's file */
         struct gpu_ctx *file = gpu_ctx_create(getpid());
         const struct virtgpu_qnx_bound bind = {
            .token = tokens[rand_r(&seed) % 8]};
         struct virtgpu_qnx_bound bound;
         CHECK(file);
         if (!gpu_bind(file, &bind))
            CHECK(!gpu_bound(file, &bound) && bound.token == bind.token);
         gpu_ctx_destroy(file);
         break;
      }
      }
   }
   return NULL;
}

static void
check_idle(void)
{
   /* Fences may still be out. */
   for (unsigned i = 0; i < 1000; i++) {
      pthread_mutex_lock(&g.lock);
      const bool idle = !g.ctrlq.in_flight;
      pthread_mutex_unlock(&g.lock);
      if (idle)
         break;
      usleep(1000);
   }
   pthread_mutex_lock(&g.lock);
   CHECK(!g.ctrlq.in_flight && g.ctrlq.num_free == g.ctrlq.size);
   CHECK(!resources && !g.waiters && !g.waiter_count);
   CHECK(g.bar_free_count == 1 && g.bar_free[0].size == REGION_SIZE);
   for (unsigned i = 1; i < MAX_CONTEXTS; i++)
      CHECK(!g.ctx_used[i]);
   CHECK(!ctx_count && !res_count && !shown[0] && !shown[1] && !open_fds);
   pthread_mutex_unlock(&g.lock);
}

static void
test_clients(void)
{
   for (unsigned i = 0; i < CTXS; i++)
      shared[i] = new_ctx();
   pthread_t threads[THREADS];
   for (uintptr_t i = 0; i < THREADS; i++)
      CHECK(!pthread_create(&threads[i], NULL, client_thread, (void *)(i + 1)));
   for (unsigned i = 0; i < THREADS; i++)
      pthread_join(threads[i], NULL);
   for (unsigned i = 0; i < CTXS; i++)
      gpu_ctx_destroy(shared[i]);
   check_idle();
}

/* A submission that fails at once doesn't signal the one before it. */
static void
test_fences(void)
{
   struct gpu_ctx *ctx = new_ctx();
   struct virtgpu_qnx_sync_create a = {0}, b = {0};
   CHECK(!gpu_sync_create(ctx, &a) && !gpu_sync_create(ctx, &b));
   device_mute = true;
   usleep(10000);
   CHECK(!submit(ctx, a.handle, 1, 0) && !submit(ctx, b.handle, 1, 0));
   pthread_mutex_lock(&g.lock);
   fence_signal_locked(ctx, g.next_fence_id - 1);
   pthread_mutex_unlock(&g.lock);
   CHECK(!wait_sync(ctx, b.handle, 1, 0, 1));
   CHECK(wait_sync(ctx, a.handle, 1, 1000000, 1) == ETIMEDOUT);
   device_mute = false;
   CHECK(!wait_sync(ctx, a.handle, 1, UINT64_MAX - 1, 1));
   gpu_ctx_destroy(ctx);
   check_idle();
}

static void *
waiting_thread(void *arg)
{
   return (void *)(intptr_t)wait_sync(arg, 1, 1, UINT64_MAX, 7);
}

static void
test_waits(void)
{
   struct gpu_ctx *ctx = new_ctx();
   struct virtgpu_qnx_sync_create c = {0};
   CHECK(!gpu_sync_create(ctx, &c) && c.handle == 1);
   CHECK(wait_sync(ctx, 1, 1, 0, 1) == ETIMEDOUT);

   /* unblocked before it waits */
   unblocked_rcvid = 7;
   CHECK(!gpu_cancel_wait(7));
   CHECK(wait_sync(ctx, 1, 1, UINT64_MAX, 7) == EINTR);
   unblocked_rcvid = 0;

   /* too many of one context; then all unblocked */
   pthread_t threads[GPU_MAX_CTX_WAITERS];
   for (unsigned i = 0; i < GPU_MAX_CTX_WAITERS; i++)
      CHECK(!pthread_create(&threads[i], NULL, waiting_thread, ctx));
   for (unsigned n = 0; n != GPU_MAX_CTX_WAITERS;) {
      usleep(1000);
      pthread_mutex_lock(&g.lock);
      n = ctx->waiters;
      pthread_mutex_unlock(&g.lock);
   }
   CHECK(wait_sync(ctx, 1, 1, UINT64_MAX, 8) == EAGAIN);
   struct gpu_ctx *other = new_ctx();
   CHECK(!gpu_sync_create(other, &c));
   CHECK(wait_sync(other, c.handle, 1, 1000000, 9) == ETIMEDOUT);
   CHECK(gpu_cancel_wait(7));
   for (unsigned i = 0; i < GPU_MAX_CTX_WAITERS; i++) {
      void *ret;
      pthread_join(threads[i], &ret);
      CHECK((intptr_t)ret == EINTR);
   }
   gpu_ctx_destroy(other);
   gpu_ctx_destroy(ctx);
   check_idle();
}

static void
test_sizes(void)
{
   struct gpu_ctx *ctx = new_ctx();
   struct virtgpu_qnx_create_blob b = {
      .blob_mem = VIRTGPU_QNX_BLOB_MEM_HOST3D, .size = UINT64_MAX - 5};
   CHECK(gpu_create_blob(ctx, &b, read_commands_stub, NULL) == EINVAL);
   CHECK(submit(ctx, 1, 1, UINT32_MAX) == E2BIG);

   /* ids that wrap skip 0 and the one in use */
   const uint32_t first = new_blob(ctx, 1);
   struct virtgpu_qnx_resource_info info = {.handle = first};
   CHECK(!gpu_resource_info(ctx, &info));
   pthread_mutex_lock(&g.lock);
   g.res_ids_wrapped = true;
   g.next_res_id = info.res_id;
   CHECK(new_res_id_locked() == info.res_id + 1);
   pthread_mutex_unlock(&g.lock);
   gpu_ctx_destroy(ctx);
   check_idle();
}

/* The device fails: nothing hangs. */
static void
test_lost(void)
{
   struct gpu_ctx *ctx = new_ctx();
   struct virtgpu_qnx_sync_create c = {0};
   CHECK(!gpu_sync_create(ctx, &c) && c.handle == 1);
   const uint32_t blob = new_blob(ctx, 1);
   pthread_t thread;
   CHECK(!pthread_create(&thread, NULL, waiting_thread, ctx));
   usleep(10000);
   device_mute = true;
   usleep(10000);
   CHECK(!submit(ctx, 1, 2, 100));
   device_bad = true;
   struct virtgpu_qnx_map map = {.handle = blob};
   CHECK(gpu_map(ctx, &map) == EIO);
   void *ret;
   pthread_join(thread, &ret);
   CHECK((intptr_t)ret == EIO);
   CHECK(submit(ctx, 1, 3, 100) == EIO);
   CHECK(wait_sync(ctx, 1, 3, UINT64_MAX, 1) == EIO);
   gpu_ctx_destroy(ctx);
}

int
main(void)
{
   res = calloc(MAX_RES, sizeof(*res));
   CHECK(res && !sem_init(&irq_sem, 0, 0));
   CHECK(!gpu_init(0, ALIGNMENT));
   uint8_t capset[160];
   CHECK(gpu_get_capset(4, 0, capset, sizeof(capset)) == sizeof(capset));
   test_sizes();
   test_fences();
   test_waits();
   test_clients();
   test_lost();
   device_stop = true;
   pthread_join(device, NULL);
   puts("gpu: ok");
   return 0;
}
