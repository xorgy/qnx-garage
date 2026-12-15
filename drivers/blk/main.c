/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * devv-virtio-blk: a resource manager serving virtio-blk devices as files
 * of their bytes, without io-blk.  See include/vblk_qnx.h for the interface.
 *
 *   devv-virtio-blk [-d] [-v]... [-i instance] [-p path] [-q queues]
 *
 * It aims to cost the device's latency and one copy, no more:
 *
 * - Every queue the device offers (up to -q, and the MSI-X vectors there
 *   are) is used, each with its own interrupt and interrupt thread; a
 *   request goes on the next queue in turn.
 * - The thread that receives a message puts its request on the queue and
 *   goes back to receiving; the interrupt thread replies to the client
 *   when the device is done, straight from the request's DMA buffer (the
 *   one copy), or with nothing at all when the device wrote into the
 *   client's own shared memory (DCMD_VBLK_READ).
 * - DMA buffers are kept for reuse, by size.
 *
 * The device's flush command (VIRTIO_BLK_F_FLUSH) is not negotiated, so the
 * device completes a write once it is on stable storage: fsync() has nothing
 * to do.
 */

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/neutrino.h>
#include <sys/procmgr.h>
#include <time.h>
#include <unistd.h>

struct vblk_ocb;
#define IOFUNC_OCB_T struct vblk_ocb
#define RESMGR_OCB_T struct vblk_ocb
#define THREAD_POOL_PARAM_T dispatch_context_t
#include <sys/dispatch.h>
#include <sys/iofunc.h>

#include <pci/cap_msix.h>
#include <sys/cam_device.h>
#include <sys/dcmd_cam.h>

#include "log.h"
#include "vpci.h"
#include "vblk_qnx.h"

#define VIRTIO_ID_BLOCK 2
#define VIRTIO_F_VERSION_1 32
#define VIRTIO_BLK_F_SIZE_MAX 1
#define VIRTIO_BLK_F_SEG_MAX 2
#define VIRTIO_BLK_F_RO 5
#define VIRTIO_BLK_F_BLK_SIZE 6
#define VIRTIO_BLK_F_MQ 12

#define VIRTIO_BLK_T_IN 0
#define VIRTIO_BLK_T_OUT 1
#define VIRTIO_BLK_S_OK 0

#define SECTOR 512u
#define PAGE 4096u
#define MAX_QUEUES 8
#define QUEUE_MAX 256
/* Data segments a request takes at most (one per physically contiguous
 * run of a client's memory, or one for a DMA buffer): what the largest
 * queue has descriptors for, beside the header's and the status's.  The
 * device and its queues may take less (g.seg_max).
 */
#define MAX_SEGS (QUEUE_MAX - 2)
/* Logical block sizes a device may have: 512 to 64 KiB. */
#define BLOCK_MAX 65536u
/* Bounce buffer sizes: 64 KiB << class, up to VBLK_QNX_MAX_TRANSFER. */
#define BOUNCE_CLASSES 5
#define BOUNCE_KEEP 16
#define POLL_INTERVAL_NS 10000000ull

int log_verbosity;

struct blk_outhdr {
   uint32_t type;
   uint32_t ioprio;
   uint64_t sector;
};

struct bounce {
   struct bounce *next;
   void *ptr;
   uint64_t phys;
   unsigned cls;
};

/* Memory a client shares (DCMD_VBLK_ATTACH). */
struct attachment {
   struct attachment *next;
   uint32_t id;
   uint8_t *ptr;
   uint64_t size;
   uint64_t *pages; /* physical address of each page */
};

struct vblk_ocb {
   iofunc_ocb_t base;
   struct attachment *attachments;
   uint32_t next_id;
   /* Reads into its attachments the device has yet to finish, and whether
    * it was closed (its client may go while they're in flight: it, and the
    * memory, are freed once they finish), under g.ocb_lock.
    */
   unsigned reads;
   bool closed;
};

enum req_kind { REQ_READ, REQ_WRITE, REQ_DIRECT };

struct queue;

struct req {
   struct req *next; /* free, or completed */
   struct queue *q;
   enum req_kind kind;
   rcvid_t rcvid;
   struct vblk_ocb *ocb; /* REQ_DIRECT */
   struct bounce *bounce;
   size_t skip, len; /* the reply: len bytes of the bounce from skip */
   size_t span;      /* reads: the data's bytes, from the device */
   uint32_t written; /* what the device says it wrote, with the status */
   bool submitted;   /* the device has it; under the queue's lock */
   struct blk_outhdr *hdr;
   uint64_t hdr_phys;
   volatile uint8_t *status;
   uint64_t status_phys;
};

struct queue {
   unsigned index;
   struct vq vq;
   pthread_mutex_t lock;
   pthread_cond_t freed;
   struct req *reqs;
   struct req *free;
   int irq;
   uint16_t vector;
};

static struct {
   iofunc_attr_t attr;
   struct vpci pci;
   uint64_t sectors;
   uint32_t block_size; /* what requests' positions and sizes are multiples of */
   uint32_t seg_max;
   uint32_t size_max;
   size_t max_transfer; /* bytes a request of one contiguous buffer takes */
   bool read_only;
   unsigned nqueues;
   struct queue queues[MAX_QUEUES];
   atomic_uint next_queue;

   pthread_mutex_t bounce_lock;
   struct bounce *bounces[BOUNCE_CLASSES];
   unsigned kept[BOUNCE_CLASSES];

   pthread_mutex_t ocb_lock;

   /* The device failed, and was reset: requests fail.  Written with every
    * queue's lock held, read with any.
    */
   bool lost;
} g;

static struct bounce *
bounce_get(size_t size)
{
   unsigned cls = 0;
   while (((size_t)65536 << cls) < size)
      cls++;
   if (cls >= BOUNCE_CLASSES)
      return NULL;

   pthread_mutex_lock(&g.bounce_lock);
   struct bounce *b = g.bounces[cls];
   if (b) {
      g.bounces[cls] = b->next;
      g.kept[cls]--;
   }
   pthread_mutex_unlock(&g.bounce_lock);
   if (b)
      return b;

   b = calloc(1, sizeof(*b));
   if (b) {
      b->cls = cls;
      b->ptr = dma_alloc((size_t)65536 << cls, &b->phys);
   }
   if (!b || !b->ptr) {
      log_err_counted("no memory for a DMA buffer of %zu KiB", (size_t)64 << cls);
      free(b);
      return NULL;
   }
   return b;
}

static void
bounce_put(struct bounce *b)
{
   if (!b)
      return;
   pthread_mutex_lock(&g.bounce_lock);
   if (g.kept[b->cls] < BOUNCE_KEEP) {
      b->next = g.bounces[b->cls];
      g.bounces[b->cls] = b;
      g.kept[b->cls]++;
      b = NULL;
   }
   pthread_mutex_unlock(&g.bounce_lock);
   if (b) {
      dma_free(b->ptr, (size_t)65536 << b->cls);
      free(b);
   }
}

/* Takes a request of the next queue in turn, waiting for one to be free.
 * Returns NULL if the device is lost.
 */
static struct req *
req_get(void)
{
   struct queue *q = &g.queues[atomic_fetch_add(&g.next_queue, 1) % g.nqueues];
   pthread_mutex_lock(&q->lock);
   while (!q->free && !g.lost)
      pthread_cond_wait(&q->freed, &q->lock);
   struct req *r = g.lost ? NULL : q->free;
   if (r)
      q->free = r->next;
   pthread_mutex_unlock(&q->lock);
   if (!r) {
      log_err_counted("request refused: the device failed");
      return NULL;
   }
   r->next = NULL;
   r->bounce = NULL;
   return r;
}

/* Must hold the queue's lock. */
static void
req_put_locked(struct req *r)
{
   struct queue *q = r->q;
   r->next = q->free;
   q->free = r;
   /* Waits for descriptors are on it too: all of them look again. */
   pthread_cond_broadcast(&q->freed);
}

static void
req_put(struct req *r)
{
   pthread_mutex_lock(&r->q->lock);
   req_put_locked(r);
   pthread_mutex_unlock(&r->q->lock);
}

/* Adds len bytes of physically contiguous memory at phys to a request's
 * data segments: to the last, if it ends there, and in pieces of size_max
 * bytes at most, if the device says.  Returns false if they are more
 * segments than a request may have.
 */
static bool
add_segments(uint64_t phys, size_t len, struct vq_buf *data, unsigned *nsegs)
{
   const size_t seg = g.size_max ? g.size_max : UINT32_MAX;
   while (len) {
      struct vq_buf *last = *nsegs ? &data[*nsegs - 1] : NULL;
      if (!last || last->phys + last->len != phys || last->len >= seg) {
         if (*nsegs == g.seg_max)
            return false;
         last = &data[(*nsegs)++];
         *last = (struct vq_buf){.phys = phys};
      }
      const size_t n = len < seg - last->len ? len : seg - last->len;
      last->len += (uint32_t)n;
      phys += n;
      len -= n;
   }
   return true;
}

/* Puts a request (its header set) with its data segments on its queue. */
static int
req_submit(struct req *r, const struct vq_buf *data, unsigned nsegs, bool in)
{
   struct vq_buf bufs[MAX_SEGS + 2];
   unsigned n = 0;
   bufs[n++] = (struct vq_buf){.phys = r->hdr_phys, .len = sizeof(*r->hdr)};
   for (unsigned i = 0; i < nsegs; i++)
      bufs[n++] = data[i];
   *r->status = 0xff;
   bufs[n++] = (struct vq_buf){.phys = r->status_phys, .len = 1};

   /* out: the header (and data, for writes); in: data for reads, status */
   const unsigned out = in ? 1 : 1 + nsegs;
   struct queue *q = r->q;
   pthread_mutex_lock(&q->lock);
   while (g.lost || !vq_add(&q->vq, bufs, out, n - out, r)) {
      if (g.lost) {
         pthread_mutex_unlock(&q->lock);
         return EIO;
      }
      if (q->vq.num_free == q->vq.size) {
         pthread_mutex_unlock(&q->lock);
         return E2BIG; /* more segments than the queue has descriptors */
      }
      pthread_cond_wait(&q->freed, &q->lock);
   }
   r->written = 0;
   r->submitted = true;
   vq_kick(&q->vq);
   pthread_mutex_unlock(&q->lock);
   return 0;
}

static void ocb_read_done(struct vblk_ocb *o);

/* Replies for a request the device is done with, and frees what it held. */
static void
req_complete(struct req *r)
{
   const uint8_t status = *r->status;
   bool ok = status == VIRTIO_BLK_S_OK;
   if (!ok) {
      log_err_counted("%s at sector %" PRIu64 " failed: status %u",
                      r->kind == REQ_WRITE ? "write" : "read", r->hdr->sector,
                      status);
   } else if (r->kind != REQ_WRITE && r->written < r->span + 1) {
      /* The rest of the buffer is an earlier request's: not for this one. */
      log_err_counted("read at sector %" PRIu64 " came short: %u of %zu bytes",
                      r->hdr->sector, r->written, r->span + 1);
      ok = false;
   }
   switch (r->kind) {
   case REQ_READ:
      if (ok)
         MsgReply(r->rcvid, (long)r->len, (uint8_t *)r->bounce->ptr + r->skip,
                  r->len);
      break;
   case REQ_WRITE:
      if (ok)
         MsgReply(r->rcvid, (long)r->len, NULL, 0);
      break;
   case REQ_DIRECT:
      if (ok) {
         struct _io_devctl_reply reply;
         memset(&reply, 0, sizeof(reply));
         MsgReply(r->rcvid, EOK, &reply, sizeof(reply));
      }
      break;
   }
   if (!ok)
      MsgError(r->rcvid, EIO);
   if (r->kind == REQ_DIRECT) {
      ocb_read_done(r->ocb);
      r->ocb = NULL;
   }
   bounce_put(r->bounce);
   r->bounce = NULL;
}

static void
drain_locked(struct queue *q, struct req **done)
{
   struct req *r;
   uint32_t len;
   /* (once it's lost, its requests are failed: what it completed too) */
   while (!g.lost && (r = vq_get_used(&q->vq, &len))) {
      r->submitted = false;
      r->written = len;
      r->next = *done;
      *done = r;
   }
}

/* Replies to done requests, of any queues, and frees them. */
static void
complete(struct req *done)
{
   /* Outside the queues' locks: replies copy. */
   while (done) {
      struct req *next = done->next;
      req_complete(done);
      req_put(done);
      done = next;
   }
}

/* Takes what the device is done with.  Returns whether it can go on: the
 * queue isn't broken.
 */
static bool
drain(struct queue *q)
{
   struct req *done = NULL;
   pthread_mutex_lock(&q->lock);
   drain_locked(q, &done);
   if (done)
      pthread_cond_broadcast(&q->freed); /* descriptors came free */
   const bool broken = q->vq.broken && !g.lost;
   pthread_mutex_unlock(&q->lock);
   complete(done);
   return !broken;
}

/* The device failed: it completes nothing more.  Resets it, so that it
 * leaves the requests' memory alone, and fails them.
 */
static void
lose_device(const char *why)
{
   struct req *failed = NULL;
   for (unsigned i = 0; i < g.nqueues; i++)
      pthread_mutex_lock(&g.queues[i].lock);
   if (!g.lost) {
      log_err("%s: resetting the device; requests fail from here on", why);
      g.lost = true;
      /* (if it doesn't reset, the memory is still its own: so are the
       * requests, and their clients wait)
       */
      const bool reset = !vpci_reset(&g.pci);
      for (unsigned i = 0; i < g.nqueues; i++) {
         struct queue *q = &g.queues[i];
         for (unsigned j = 0; reset && j < q->vq.size / 3u; j++) {
            struct req *r = &q->reqs[j];
            if (!r->submitted)
               continue;
            r->submitted = false;
            r->next = failed;
            failed = r;
         }
         pthread_cond_broadcast(&q->freed);
      }
   }
   for (unsigned i = g.nqueues; i-- > 0;)
      pthread_mutex_unlock(&g.queues[i].lock);
   complete(failed);
}

/* Whether the queue waits for the device, in which case it's worth asking
 * the device if it failed.
 */
static bool
waiting(struct queue *q)
{
   pthread_mutex_lock(&q->lock);
   const bool some = !g.lost && q->vq.num_free != q->vq.size;
   pthread_mutex_unlock(&q->lock);
   return some;
}

/* One per interrupt: the queues on it (all of them, without MSI-X). */
static void *
irq_thread(void *arg)
{
   struct queue *q = arg; /* NULL: all queues, on the one interrupt */
   char name[32];
   snprintf(name, sizeof(name), "irq%d", q ? (int)q->index : -1);
   pthread_setname_np(pthread_self(), name);

   const int irq = q ? q->irq : g.pci.irq;
   int id = -1;
   if (irq >= 0) {
      id = InterruptAttachThread(irq, _NTO_INTR_FLAGS_END);
      if (id == -1)
         log_err("InterruptAttachThread(%d): %s; polling", irq,
                 strerror(errno));
   }
   if (id != -1 && g.pci.msix) {
      const pci_err_t err = cap_msix_unmask_irq_entry(
         g.pci.hdl, g.pci.msix_cap, q ? q->vector : 0);
      if (err != PCI_ERR_OK)
         log_err("cannot unmask MSI-X vector %u: %s", q ? q->vector : 0,
                 pci_strerror(err));
   }

   for (;;) {
      bool interrupted = false;
      if (id != -1) {
         const uint64_t timeout = POLL_INTERVAL_NS;
         TimerTimeout(CLOCK_MONOTONIC, _NTO_TIMEOUT_INTR, NULL, &timeout,
                      NULL);
         interrupted = InterruptWait(0, NULL) != -1;
         if (!interrupted && errno != ETIMEDOUT)
            usleep(1000); /* don't spin, at this priority */
      } else {
         usleep(1000);
      }
      if (interrupted && !g.pci.msix)
         (void)vpci_isr(&g.pci);
      const unsigned first = q ? q->index : 0;
      const unsigned end = q ? q->index + 1 : g.nqueues;
      for (unsigned i = first; i < end; i++) {
         if (!drain(&g.queues[i]))
            lose_device("a queue is broken");
         else if (!interrupted && waiting(&g.queues[i]) &&
                  vpci_needs_reset(&g.pci))
            lose_device("the device says that it failed");
      }
      if (interrupted)
         InterruptUnmask(irq, id);
   }
   return NULL;
}

static IOFUNC_OCB_T *
ocb_calloc(resmgr_context_t *ctp, IOFUNC_ATTR_T *attr)
{
   (void)ctp;
   (void)attr;
   struct vblk_ocb *o = calloc(1, sizeof(*o));
   if (o)
      o->next_id = 1;
   return o;
}

static void
ocb_destroy(struct vblk_ocb *o)
{
   while (o->attachments) {
      struct attachment *a = o->attachments;
      o->attachments = a->next;
      munmap(a->ptr, a->size);
      free(a->pages);
      free(a);
   }
   free(o);
}

static void
ocb_free(IOFUNC_OCB_T *o)
{
   pthread_mutex_lock(&g.ocb_lock);
   o->closed = true;
   const bool idle = !o->reads;
   pthread_mutex_unlock(&g.ocb_lock);
   if (idle)
      ocb_destroy(o);
}

/* A read into o's attachments is finished. */
static void
ocb_read_done(struct vblk_ocb *o)
{
   pthread_mutex_lock(&g.ocb_lock);
   const bool last = !--o->reads && o->closed;
   pthread_mutex_unlock(&g.ocb_lock);
   if (last)
      ocb_destroy(o);
}

/* The offset a read or write is at, from its message or the open. */
static int
io_offset(io_read_t *msg, uint32_t xtype, RESMGR_OCB_T *o, off64_t *offset,
          bool *explicit)
{
   switch (xtype & _IO_XTYPE_MASK) {
   case _IO_XTYPE_NONE:
      *offset = o->base.offset;
      *explicit = false;
      return EOK;
   case _IO_XTYPE_OFFSET:
      *offset = ((struct _xtype_offset *)(&msg->i + 1))->offset;
      *explicit = true;
      return EOK;
   default:
      return ENOSYS;
   }
}

/* Submits a read or write of len bytes of its bounce buffer; the open is
 * then at next, unless that is -1.
 */
static int
submit_bounce(struct req *r, struct vblk_ocb *o, off64_t next, size_t len,
              bool in)
{
   /* Set first: once it's submitted, the client may be back for more. */
   const off64_t before = o->base.offset;
   if (next != -1)
      o->base.offset = next;
   struct vq_buf data[MAX_SEGS];
   unsigned nsegs = 0;
   const int status = add_segments(r->bounce->phys, len, data, &nsegs)
                         ? req_submit(r, data, nsegs, in)
                         : E2BIG;
   if (status) {
      o->base.offset = before;
      bounce_put(r->bounce);
      r->bounce = NULL;
      req_put(r);
      return status;
   }
   return _RESMGR_NOREPLY;
}

static int
io_read(resmgr_context_t *ctp, io_read_t *msg, RESMGR_OCB_T *o)
{
   int status = iofunc_read_verify(ctp, msg, &o->base, NULL);
   if (status != EOK)
      return status;
   off64_t offset = 0;
   bool explicit;
   status = io_offset(msg, msg->i.xtype, o, &offset, &explicit);
   log_dbg("read %zu at %jd (xtype 0x%x): %d", (size_t)_IO_READ_GET_NBYTES(msg),
           (intmax_t)offset, (unsigned)msg->i.xtype, status);
   if (status != EOK)
      return status;

   const uint64_t size = g.sectors * SECTOR;
   uint64_t n = _IO_READ_GET_NBYTES(msg);
   if (offset < 0)
      return EINVAL;
   if ((uint64_t)offset >= size || !n) {
      MsgReply(ctp->rcvid, 0, NULL, 0);
      return _RESMGR_NOREPLY;
   }

   /* The whole blocks around it, as many as a request takes. */
   const size_t skip = (size_t)((uint64_t)offset % g.block_size);
   const uint64_t start = (uint64_t)offset - skip;
   if (n > g.max_transfer - skip)
      n = g.max_transfer - skip;
   if (n > size - (uint64_t)offset)
      n = size - (uint64_t)offset;
   const size_t span =
      (skip + (size_t)n + g.block_size - 1) & ~(size_t)(g.block_size - 1);

   struct bounce *b = bounce_get(span);
   if (!b)
      return ENOMEM;
   struct req *r = req_get();
   if (!r) {
      bounce_put(b);
      return EIO;
   }
   r->bounce = b;
   r->kind = REQ_READ;
   r->rcvid = ctp->rcvid;
   r->skip = skip;
   r->len = (size_t)n;
   r->span = span;
   *r->hdr = (struct blk_outhdr){.type = VIRTIO_BLK_T_IN, .sector = start / SECTOR};
   return submit_bounce(r, o, explicit ? -1 : offset + (off64_t)n, span, true);
}

static int
io_write(resmgr_context_t *ctp, io_write_t *msg, RESMGR_OCB_T *o)
{
   int status = iofunc_write_verify(ctp, msg, &o->base, NULL);
   if (status != EOK)
      return status;
   if (g.read_only)
      return EROFS;
   off64_t offset = 0;
   bool explicit;
   status = io_offset((io_read_t *)msg, msg->i.xtype, o, &offset, &explicit);
   if (status != EOK)
      return status;

   const uint64_t size = g.sectors * SECTOR;
   uint64_t n = _IO_WRITE_GET_NBYTES(msg);
   if (offset < 0 || offset % g.block_size || n % g.block_size)
      return EINVAL;
   if (!n) {
      MsgReply(ctp->rcvid, 0, NULL, 0);
      return _RESMGR_NOREPLY;
   }
   if ((uint64_t)offset >= size)
      return ENOSPC;
   /* More than a request takes, or than there is: a shorter write. */
   if (n > g.max_transfer)
      n = g.max_transfer;
   if (n > size - (uint64_t)offset)
      n = size - (uint64_t)offset;

   struct bounce *b = bounce_get((size_t)n);
   if (!b)
      return ENOMEM;
   const size_t at = sizeof(msg->i) + ((msg->i.xtype & _IO_XTYPE_MASK) ==
                                             _IO_XTYPE_OFFSET
                                          ? sizeof(struct _xtype_offset)
                                          : 0);
   if (resmgr_msgread(ctp, b->ptr, (size_t)n, at) != (ssize_t)n) {
      bounce_put(b);
      return EFAULT;
   }
   struct req *r = req_get();
   if (!r) {
      bounce_put(b);
      return EIO;
   }
   r->bounce = b;
   r->kind = REQ_WRITE;
   r->rcvid = ctp->rcvid;
   r->len = (size_t)n;
   *r->hdr = (struct blk_outhdr){.type = VIRTIO_BLK_T_OUT,
                                 .sector = (uint64_t)offset / SECTOR};
   return submit_bounce(r, o, explicit ? -1 : offset + (off64_t)n, (size_t)n,
                        false);
}

static int
reply_devctl(resmgr_context_t *ctp, const void *data, size_t size)
{
   struct _io_devctl_reply reply;
   memset(&reply, 0, sizeof(reply));
   reply.nbytes = size;
   iov_t iov[2];
   SETIOV(&iov[0], &reply, sizeof(reply));
   SETIOV(&iov[1], (void *)data, size);
   MsgReplyv(ctp->rcvid, EOK, iov, size ? 2 : 1);
   return _RESMGR_NOREPLY;
}

static int
attach(struct vblk_ocb *o, struct vblk_qnx_attach *args)
{
   if (!args->size || args->size % PAGE)
      return EINVAL;
   const int fd = shm_open_handle(args->handle, O_RDWR);
   if (fd == -1)
      return errno;
   void *ptr = mmap(NULL, args->size, PROT_READ | PROT_WRITE, MAP_SHARED, fd,
                    0);
   close(fd);
   if (ptr == MAP_FAILED)
      return errno;

   struct attachment *a = calloc(1, sizeof(*a));
   const uint64_t npages = args->size / PAGE;
   uint64_t *pages = malloc(npages * sizeof(*pages));
   if (!a || !pages) {
      free(a);
      free(pages);
      munmap(ptr, args->size);
      return ENOMEM;
   }
   /* The memory must be resident for its physical addresses to hold:
    * shared memory on QNX is, and stays where it is.
    */
   for (uint64_t i = 0; i < npages;) {
      off_t off;
      size_t contig = 0;
      errno = 0;
      if (mem_offset((uint8_t *)ptr + i * PAGE, NOFD,
                       (size_t)((npages - i) * PAGE), &off, &contig) != 0 ||
          contig < PAGE) {
         const int err = errno ? errno : EFAULT;
         free(pages);
         free(a);
         munmap(ptr, args->size);
         return err;
      }
      for (uint64_t c = 0; c < contig / PAGE && i < npages; c++, i++)
         pages[i] = (uint64_t)off + c * PAGE;
   }
   a->id = o->next_id++;
   a->ptr = ptr;
   a->size = args->size;
   a->pages = pages;
   a->next = o->attachments;
   o->attachments = a;
   args->id = a->id;
   log_dbg("attached %" PRIu64 " MiB as %u", args->size >> 20, a->id);
   return 0;
}

static int
read_direct(resmgr_context_t *ctp, struct vblk_ocb *o,
            const struct vblk_qnx_read *args)
{
   struct attachment *a = o->attachments;
   while (a && a->id != args->id)
      a = a->next;
   const uint64_t len = (uint64_t)args->count * SECTOR;
   if (!a || !args->count || len > VBLK_QNX_MAX_TRANSFER ||
       args->offset % SECTOR || args->offset > a->size ||
       len > a->size - args->offset || args->sector > g.sectors ||
       args->count > g.sectors - args->sector ||
       (args->sector * SECTOR | len) % g.block_size)
      return EINVAL;

   /* The memory's physically contiguous runs, each a segment. */
   struct vq_buf data[MAX_SEGS];
   unsigned nsegs = 0;
   const uint64_t end = args->offset + len;
   for (uint64_t at = args->offset; at < end;) {
      uint64_t piece = PAGE - at % PAGE;
      if (piece > end - at)
         piece = end - at;
      if (!add_segments(a->pages[at / PAGE] + at % PAGE, (size_t)piece, data,
                        &nsegs)) {
         log_err_counted("read of %" PRIu64 " KiB into memory of more pieces than "
                         "the device takes (%u)", len >> 10, g.seg_max);
         return E2BIG;
      }
      at += piece;
   }

   struct req *r = req_get();
   if (!r)
      return EIO;
   r->kind = REQ_DIRECT;
   r->rcvid = ctp->rcvid;
   r->ocb = o;
   r->span = (size_t)len;
   *r->hdr = (struct blk_outhdr){.type = VIRTIO_BLK_T_IN, .sector = args->sector};
   pthread_mutex_lock(&g.ocb_lock);
   o->reads++;
   pthread_mutex_unlock(&g.ocb_lock);
   const int status = req_submit(r, data, nsegs, true);
   if (status) {
      r->ocb = NULL;
      req_put(r);
      ocb_read_done(o);
      return status;
   }
   return _RESMGR_NOREPLY;
}

static int
io_devctl(resmgr_context_t *ctp, io_devctl_t *msg, RESMGR_OCB_T *o)
{
   int status = iofunc_devctl_default(ctp, msg, &o->base);
   if (status != _RESMGR_DEFAULT)
      return status;

   void *data = _DEVCTL_DATA(msg->i);
   switch (msg->i.dcmd) {
   case DCMD_CAM_DEVINFO: {
      /* What io-blk asks a disk (devb-loopback, of its fd) */
      const uint64_t heads = 255, tracks = 63;
      const uint64_t blocks = g.sectors / (g.block_size / SECTOR);
      cam_devinfo_t info = {
         .num_sctrs = blocks > UINT32_MAX ? UINT32_MAX : (uint32_t)blocks,
         .num_sctrs64 = blocks,
         .heads = (uint32_t)heads,
         .tracks = (uint32_t)tracks,
         .cylinders = (uint32_t)(blocks / (heads * tracks)),
         .sctr_size = g.block_size,
         .flags = DEV_NON_ROTATING | DEV_DMA_64BIT |
                  (g.read_only ? DEV_RDONLY : 0),
         .type = D_DIR_ACC,
         .xfer_len_max = VBLK_QNX_MAX_TRANSFER / g.block_size,
         .xfer_len_optimal = g.block_size < PAGE ? PAGE / g.block_size : 1,
         .xfer_len_granularity = 1,
      };
      return reply_devctl(ctp, &info, sizeof(info));
   }
   case DCMD_VBLK_INFO: {
      const struct vblk_qnx_info info = {
         .sectors = g.sectors,
         .block_size = g.block_size,
         .queues = g.nqueues,
         .queue_depth = g.queues[0].vq.size,
         .read_only = g.read_only,
         .pid = getpid(),
      };
      return reply_devctl(ctp, &info, sizeof(info));
   }
   case DCMD_VBLK_ATTACH: {
      struct vblk_qnx_attach args;
      if (msg->i.nbytes < sizeof(args))
         return EINVAL;
      if (!(o->base.ioflag & _IO_FLAG_RD))
         return EBADF;
      memcpy(&args, data, sizeof(args));
      status = attach(o, &args);
      if (status)
         log_err_counted("cannot share %" PRIu64 " KiB of a client's memory: %s",
                         args.size >> 10, strerror(status));
      return status ? status : reply_devctl(ctp, &args, sizeof(args));
   }
   case DCMD_VBLK_READ: {
      struct vblk_qnx_read args;
      if (msg->i.nbytes < sizeof(args))
         return EINVAL;
      memcpy(&args, data, sizeof(args));
      return read_direct(ctp, o, &args);
   }
   default:
      log_info("devctl 0x%x not handled", (unsigned)msg->i.dcmd);
      return ENOTTY;
   }
}

static int
io_unblock(resmgr_context_t *ctp, io_pulse_t *msg, RESMGR_OCB_T *o)
{
   /* A request on the device can't be taken back: the client waits for
    * it (it takes no longer than the device does).
    */
   (void)ctp;
   (void)msg;
   (void)o;
   return _RESMGR_NOREPLY;
}

static int
queue_init(struct queue *q, unsigned index, uint16_t vector, int irq)
{
   q->index = index;
   q->vector = vector;
   q->irq = irq;
   int ret = vpci_setup_queue_vector(&g.pci, &q->vq, (uint16_t)index,
                                     QUEUE_MAX, vector);
   if (ret)
      return ret;
   pthread_mutex_init(&q->lock, NULL);
   pthread_cond_init(&q->freed, NULL);

   /* A request takes three descriptors at least. */
   if (q->vq.size < 3)
      return ENOTSUP;
   const unsigned nreqs = q->vq.size / 3;
   q->reqs = calloc(nreqs, sizeof(*q->reqs));
   uint64_t phys;
   uint8_t *mem = dma_alloc(nreqs * 32, &phys);
   if (!q->reqs || !mem)
      return ENOMEM;
   for (unsigned i = 0; i < nreqs; i++) {
      struct req *r = &q->reqs[i];
      r->q = q;
      r->hdr = (struct blk_outhdr *)(mem + i * 32);
      r->hdr_phys = phys + i * 32;
      r->status = mem + i * 32 + 16;
      r->status_phys = phys + i * 32 + 16;
      r->next = q->free;
      q->free = r;
   }
   return 0;
}

static int
device_init(unsigned instance, unsigned max_queues)
{
   int ret = vpci_open(&g.pci, VIRTIO_ID_BLOCK, instance);
   if (ret) {
      log_err("no virtio-blk PCI device #%u: %s", instance, strerror(ret));
      return ret;
   }
   const uint64_t wanted =
      (1ull << VIRTIO_F_VERSION_1) | (1ull << VIRTIO_BLK_F_SIZE_MAX) |
      (1ull << VIRTIO_BLK_F_SEG_MAX) | (1ull << VIRTIO_BLK_F_RO) |
      (1ull << VIRTIO_BLK_F_BLK_SIZE) | (1ull << VIRTIO_BLK_F_MQ);
   ret = vpci_negotiate(&g.pci, wanted, 1ull << VIRTIO_F_VERSION_1);
   if (ret)
      return ret;
   const uint64_t f = g.pci.features;
   /* (the rest of it comes with features, and reads as zeros without) */
   if (!g.pci.device_cfg || g.pci.device_cfg_len < sizeof(g.sectors)) {
      log_err("the device has no configuration");
      vpci_fail(&g.pci);
      return EIO;
   }

   uint8_t cfg[40] = {0};
   vpci_read_device_cfg(&g.pci, 0, cfg, sizeof(cfg));
   memcpy(&g.sectors, cfg, 8);
   if (f & (1ull << VIRTIO_BLK_F_SIZE_MAX))
      memcpy(&g.size_max, cfg + 8, 4);
   g.seg_max = MAX_SEGS;
   if (f & (1ull << VIRTIO_BLK_F_SEG_MAX)) {
      uint32_t seg_max;
      memcpy(&seg_max, cfg + 12, 4);
      if (seg_max)
         g.seg_max = seg_max < MAX_SEGS ? seg_max : MAX_SEGS;
   }
   g.block_size = SECTOR;
   if (f & (1ull << VIRTIO_BLK_F_BLK_SIZE))
      memcpy(&g.block_size, cfg + 20, 4);
   if (g.block_size < SECTOR || g.block_size > BLOCK_MAX ||
       (g.block_size & (g.block_size - 1))) {
      log_err("the device's block size is %u", g.block_size);
      vpci_fail(&g.pci);
      return ENOTSUP;
   }
   /* (a last part of a block can't be read or written) */
   g.sectors -= g.sectors % (g.block_size / SECTOR);
   g.read_only = f & (1ull << VIRTIO_BLK_F_RO);
   uint16_t nq = 1;
   if (f & (1ull << VIRTIO_BLK_F_MQ))
      memcpy(&nq, cfg + 34, 2);

   /* A queue each, with a vector each after the configuration's (0),
    * as far as there are vectors.
    */
   unsigned queues = nq ? nq : 1;
   if (queues > max_queues)
      queues = max_queues;
   if (queues > MAX_QUEUES)
      queues = MAX_QUEUES;
   const bool own_vectors = g.pci.msix && g.pci.nirq > 1;
   if (own_vectors && queues > g.pci.nirq - 1)
      queues = g.pci.nirq - 1;
   g.nqueues = queues;
   for (unsigned i = 0; i < queues; i++) {
      const uint16_t vector = own_vectors ? (uint16_t)(i + 1) : 0;
      ret = queue_init(&g.queues[i], i, vector,
                       own_vectors ? g.pci.irqs[vector] : g.pci.irq);
      if (ret) {
         log_err("queue %u: %s", i, strerror(ret));
         vpci_fail(&g.pci);
         return ret;
      }
      if (g.seg_max > g.queues[i].vq.size - 2u)
         g.seg_max = g.queues[i].vq.size - 2u;
   }
   g.max_transfer = VBLK_QNX_MAX_TRANSFER;
   if (g.size_max && g.max_transfer / g.size_max >= g.seg_max)
      g.max_transfer = ((size_t)g.size_max * g.seg_max) & ~(size_t)(g.block_size - 1);
   if (!g.max_transfer) {
      log_err("requests of %u segments of %u bytes don't hold a block of %u",
              g.seg_max, g.size_max, g.block_size);
      vpci_fail(&g.pci);
      return ENOTSUP;
   }
   vpci_driver_ok(&g.pci);
   pthread_mutex_init(&g.bounce_lock, NULL);
   pthread_mutex_init(&g.ocb_lock, NULL);

   log_info("virtio-blk at %u:%u.%u: %" PRIu64 " MiB%s, %u queue(s) of %u, "
            "%s, blocks of %u, segments %u%s",
            PCI_BUS(g.pci.bdf), PCI_DEV(g.pci.bdf), PCI_FUNC(g.pci.bdf),
            g.sectors * SECTOR >> 20, g.read_only ? " (read only)" : "",
            g.nqueues, g.queues[0].vq.size,
            own_vectors ? "an MSI-X vector each"
                        : (g.pci.msix ? "one MSI-X vector" : "legacy interrupt"),
            g.block_size, g.seg_max, g.size_max ? " (size limited)" : "");

   const unsigned threads = own_vectors ? queues : 1;
   for (unsigned i = 0; i < threads; i++) {
      pthread_t thread;
      pthread_attr_t tattr;
      pthread_attr_init(&tattr);
      pthread_attr_setdetachstate(&tattr, PTHREAD_CREATE_DETACHED);
      /* Above the resource manager's threads: completions first. */
      struct sched_param param = {.sched_priority = 21};
      pthread_attr_setinheritsched(&tattr, PTHREAD_EXPLICIT_SCHED);
      pthread_attr_setschedparam(&tattr, &param);
      ret = pthread_create(&thread, &tattr, irq_thread,
                           own_vectors ? &g.queues[i] : NULL);
      pthread_attr_destroy(&tattr);
      if (ret)
         return ret;
   }
   return 0;
}

/* Resets the device and exits, on a signal to terminate: the device must
 * not write to memory that is no longer this process's.
 */
static void *
stop_device(void *arg)
{
   const sigset_t *signals = arg;
   int signal;
   while (sigwait(signals, &signal))
      ;
   /* Nothing more is submitted (or touches the device): the process exits
    * with these held, and its clients' requests fail with it.
    */
   for (unsigned i = 0; i < g.nqueues; i++)
      pthread_mutex_lock(&g.queues[i].lock);
   log_info("signal %d: resetting the device", signal);
   vpci_reset(&g.pci);
   _exit(0);
}

static void
usage(const char *argv0)
{
   fprintf(stderr,
           "usage: %s [-d] [-v]... [-i instance] [-p path] [-q queues]\n"
           "  -d           run in the background once the device is up\n"
           "  -v           say more (twice: every attachment)\n"
           "  -i instance  use the instance'th virtio-blk (default 0)\n"
           "  -p path      register this path (default %s<instance>)\n"
           "  -q queues    use at most this many queues (default %u)\n",
           argv0, VBLK_QNX_PATH, MAX_QUEUES);
}

int
main(int argc, char **argv)
{
   unsigned instance = 0, max_queues = MAX_QUEUES;
   const char *path = NULL;
   bool daemonize = false;

   int opt;
   while ((opt = getopt(argc, argv, "dvi:p:q:")) != -1) {
      switch (opt) {
      case 'd':
         daemonize = true;
         break;
      case 'v':
         log_verbosity++;
         break;
      case 'i':
         instance = (unsigned)strtoul(optarg, NULL, 0);
         break;
      case 'p':
         path = optarg;
         break;
      case 'q':
         max_queues = (unsigned)strtoul(optarg, NULL, 0);
         if (!max_queues)
            max_queues = 1;
         break;
      default:
         usage(argv[0]);
         return 2;
      }
   }
   char default_path[PATH_MAX];
   if (!path) {
      snprintf(default_path, sizeof(default_path), "%s%u", VBLK_QNX_PATH,
               instance);
      path = default_path;
   }

#if defined(__x86_64__)
   if (ThreadCtl(_NTO_TCTL_IO, 0) == -1) {
      log_err("ThreadCtl(_NTO_TCTL_IO): %s (run as root)", strerror(errno));
      return 1;
   }
#endif
   if (!getenv("PCI_CAP_MODULE_DIR") && access("/lib/dll/pci", F_OK) &&
       !access("/proc/boot/pci_cap-0x11.so", F_OK))
      setenv("PCI_CAP_MODULE_DIR", "/proc/boot", 0);

   /* For stop_device(), in every thread.  Those ignored (by nohup, say) stay so. */
   static sigset_t stop_signals;
   sigemptyset(&stop_signals);
   sigaddset(&stop_signals, SIGTERM);
   static const int others[] = {SIGINT, SIGHUP};
   for (unsigned i = 0; i < 2; i++) {
      struct sigaction act;
      if (!sigaction(others[i], NULL, &act) && act.sa_handler != SIG_IGN)
         sigaddset(&stop_signals, others[i]);
   }
   pthread_sigmask(SIG_BLOCK, &stop_signals, NULL);

   if (device_init(instance, max_queues))
      return 1;
   pthread_t stop_thread;
   const int err = pthread_create(&stop_thread, NULL, stop_device, &stop_signals);
   if (err) {
      log_err("pthread_create: %s", strerror(err));
      return 1;
   }
   pthread_detach(stop_thread);

   dispatch_t *dpp = dispatch_create();
   if (!dpp) {
      log_err("dispatch_create: %s", strerror(errno));
      return 1;
   }
   static resmgr_connect_funcs_t connect_funcs;
   static resmgr_io_funcs_t io_funcs;
   iofunc_func_init(_RESMGR_CONNECT_NFUNCS, &connect_funcs, _RESMGR_IO_NFUNCS,
                    &io_funcs);
   io_funcs.read = io_read;
   io_funcs.write = io_write;
   io_funcs.devctl = io_devctl;
   io_funcs.unblock = io_unblock;

   static iofunc_funcs_t ocb_funcs = {
      _IOFUNC_NFUNCS,
      ocb_calloc,
      ocb_free,
   };
   static iofunc_mount_t mount = {.funcs = &ocb_funcs};
   /* stat()'s st_blksize: devb-loopback takes it for the sector size */
   mount.blocksize = g.block_size;
   iofunc_attr_init(&g.attr, S_IFBLK | (g.read_only ? 0444 : 0666), NULL,
                    NULL);
   g.attr.mount = &mount;
   g.attr.nbytes = (off_t)(g.sectors * SECTOR);

   resmgr_attr_t rattr;
   memset(&rattr, 0, sizeof(rattr));
   rattr.nparts_max = 4;
   rattr.msg_max_size = 4096;
   if (resmgr_attach(dpp, &rattr, path, _FTYPE_ANY, 0, &connect_funcs,
                     &io_funcs, &g.attr) == -1) {
      log_err("resmgr_attach(%s): %s", path, strerror(errno));
      return 1;
   }

   thread_pool_attr_t pattr;
   memset(&pattr, 0, sizeof(pattr));
   pattr.handle = dpp;
   pattr.context_alloc = dispatch_context_alloc;
   pattr.block_func = dispatch_block;
   pattr.unblock_func = dispatch_unblock;
   pattr.handler_func = dispatch_handler;
   pattr.context_free = dispatch_context_free;
   pattr.lo_water = 2;
   pattr.increment = 2;
   pattr.hi_water = 8;
   pattr.maximum = 32;
   pattr.tid_name = "devv-virtio-blk";
   thread_pool_t *pool = thread_pool_create(&pattr, POOL_FLAG_EXIT_SELF);
   if (!pool) {
      log_err("thread_pool_create: %s", strerror(errno));
      return 1;
   }

   log_info("serving %s", path);
   if (daemonize && procmgr_daemon(EXIT_SUCCESS, PROCMGR_DAEMON_NOCLOSE |
                                                    PROCMGR_DAEMON_NODEVNULL) == -1) {
      log_err("procmgr_daemon: %s", strerror(errno));
      return 1;
   }
   thread_pool_start(pool);
   return 0;
}
