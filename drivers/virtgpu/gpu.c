/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */

#include "gpu.h"

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <pthread.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/neutrino.h>
#include <time.h>
#include <unistd.h>

#include <pci/cap_msix.h>

#include "edid.h"
#include "log.h"
#include "virtio_gpu_proto.h"
#include "vpci.h"

#define MAX_CAPSETS 16
#define MAX_CAPSET_SIZE (1u << 20)
#define MAX_CONTEXTS 1024
#define CTRLQ_MAX_SIZE 256
/* The most commands a client may give for the device at once, in bytes. */
#define MAX_CMD_SIZE (64u << 20)

/* A command to the device: the command (device-readable), then room for
 * the response (device-writable), in one physically contiguous buffer.
 */
struct req {
   void *mem;
   size_t mem_size;
   uint64_t phys;
   size_t cmd_size;
   size_t resp_off;
   size_t resp_size;
   uint32_t resp_len;
   bool done;
   /* The device never answered, and may still write the response: the memory
    * stays its own.
    */
   bool abandoned;
   /* A thread waits for the response and frees the request; otherwise the
    * interrupt thread frees it.
    */
   bool waited;
   /* Sent without waiting (send_locked()): the response it should get. */
   uint32_t want;

   /* For fenced commands. */
   bool fenced;
   struct gpu_ctx *ctx;
   uint8_t ring;
   uint64_t fence_id;

   /* For the fenced flush of a flip. */
   bool flip;
   uint8_t flip_scanout;
   uint64_t flip_seq;
};

/* A resource: the device's, shared by the contexts with blobs of it
 * (DCMD_VIRTGPU_EXPORT, DCMD_VIRTGPU_IMPORT), and gone with the last.
 */
struct resource {
   struct resource *next;
   unsigned refs;
   uint32_t res_id;
   uint32_t blob_mem;
   uint32_t blob_flags;
   uint64_t size; /* rounded up to g.blob_alignment */
   uint64_t modifier; /* the layout the device was told (0: linear) */
   unsigned closing; /* blobs of it being closed, not detached yet */
   bool mapping; /* a thread is mapping it; g.cond tells when it has */
   bool mapped;
   uint64_t bar_off;
   uint32_t map_info;
   uint64_t token; /* 0 until exported */
};

/* A context's handle of a resource. */
struct blob {
   bool used;
   struct resource *res;
   uint32_t res_id;
   uint32_t blob_mem;
   uint32_t blob_flags;
   uint64_t size;
   int shm_fd; /* the context's process' mapping of it */
};

struct pending_signal {
   uint64_t fence_id;
   uint64_t point;
};

struct sync {
   bool used;
   uint64_t value;
   struct pending_signal *pending;
   uint32_t pending_count;
   uint32_t pending_cap;
};

struct gpu_ctx {
   pid_t pid;
   uint32_t id;
   bool initialized;
   bool dead;
   unsigned refs;
   unsigned waiters; /* of it in g.waiters */
   uint32_t capset_id;
   uint32_t num_rings;

   struct blob *blobs;
   uint32_t blob_count;
   struct sync *syncs;
   uint32_t sync_count;

   /* the tokens of flip waits cancelled last (DCMD_VIRTGPU_CANCEL_WAIT):
    * a wait that starts after its cancel ends at once, too
    */
   uint32_t cancelled[8];
   uint32_t cancelled_next;

   /* the resource an open is bound to (DCMD_VIRTGPU_BIND), which it keeps:
    * such an open is that resource's file, and nothing else
    */
   struct resource *bound;
};

#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))

static bool
ctx_token_cancelled_locked(const struct gpu_ctx *ctx, uint32_t token)
{
   if (!token)
      return false;
   for (uint32_t i = 0; i < ARRAY_SIZE(ctx->cancelled); i++) {
      if (ctx->cancelled[i] == token)
         return true;
   }
   return false;
}

struct bar_range {
   uint64_t off;
   uint64_t size;
};

struct capset {
   uint32_t id;
   uint32_t max_version;
   uint32_t max_size;
};

/* At most this many flips may wait for the host to draw them. */
#define MAX_FLIPS_PENDING 3

struct scanout {
   /* A thread is telling the device what to show, or not to: others keep
    * off all of this until it is done (scanout_lock_locked()).
    */
   bool switching;
   uint32_t next_res_id; /* what it is switching to, if to a resource */
   /* the context that has the scanout, and the resource shown */
   struct gpu_ctx *owner;
   uint32_t res_id;
   uint32_t format, width, height, stride, offset;
   uint32_t src_x, src_y, src_w, src_h; /* the part of it shown */
   uint64_t modifier;
   /* the last flip, and the last one the host drew */
   uint64_t flip_seq;
   uint64_t drawn_seq;
};

static struct {
   pthread_mutex_t lock;
   pthread_cond_t cond;

   struct vpci pci;
   struct vq ctrlq;
   struct vq cursorq;
   bool irq_ready;
   /* The device failed, and completes nothing more (device_lost_locked()). */
   bool lost;

   struct capset capsets[MAX_CAPSETS];
   uint32_t capset_count;
   uint32_t capset_mask;

   /* Sizes and host visible region offsets of blobs are multiples of this
    * (see gpu_init).
    */
   uint32_t blob_alignment;

   uint64_t next_fence_id;
   uint32_t next_res_id;
   bool res_ids_wrapped;
   uint8_t ctx_used[MAX_CONTEXTS];

   /* Free ranges of the host visible region, sorted by offset. */
   struct bar_range *bar_free;
   uint32_t bar_free_count;
   uint32_t bar_free_cap;

   struct gpu_waiter *waiters;
   unsigned waiter_count;

   struct scanout scanouts[VIRTGPU_QNX_MAX_SCANOUTS];
   uint32_t scanout_count;
   /* bumped on each display change event */
   uint32_t display_generation;
   struct virtgpu_qnx_display_info display_cache;
   uint32_t display_cache_generation; /* 0: none */
   /* with it, per scanout */
   struct virtgpu_qnx_scanout_formats scanout_formats[VIRTGPU_QNX_MAX_SCANOUTS];
} g = {
   .lock = PTHREAD_MUTEX_INITIALIZER,
};

/* ----- device memory for requests ------------------------------------- */

/* Freed request buffers by power-of-two size class, from 4 KiB. */
#define POOL_CLASSES 12
struct pool_entry {
   struct pool_entry *next;
   uint64_t phys;
};
/* More than this is given back instead. */
#define POOL_MAX_BYTES ((size_t)32 << 20)
static struct pool_entry *pool[POOL_CLASSES];
static size_t pool_bytes;
static pthread_mutex_t pool_lock = PTHREAD_MUTEX_INITIALIZER;

static unsigned
pool_class(size_t size)
{
   unsigned c = 0;
   while (((size_t)4096 << c) < size)
      c++;
   return c;
}

static void
req_free(struct req *r)
{
   if (!r || r->abandoned)
      return;
   const unsigned c = pool_class(r->mem_size);
   bool pooled = false;
   if (c < POOL_CLASSES) {
      struct pool_entry *e = r->mem;
      pthread_mutex_lock(&pool_lock);
      if (pool_bytes + r->mem_size <= POOL_MAX_BYTES) {
         e->phys = r->phys;
         e->next = pool[c];
         pool[c] = e;
         pool_bytes += r->mem_size;
         pooled = true;
      }
      pthread_mutex_unlock(&pool_lock);
   }
   if (!pooled)
      dma_free(r->mem, r->mem_size);
   free(r);
}

/* Gives the free request buffers back to the system. */
static void
pool_trim(void)
{
   pthread_mutex_lock(&pool_lock);
   for (unsigned c = 0; c < POOL_CLASSES; c++) {
      while (pool[c]) {
         struct pool_entry *e = pool[c];
         pool[c] = e->next;
         dma_free(e, (size_t)4096 << c);
      }
   }
   pool_bytes = 0;
   pthread_mutex_unlock(&pool_lock);
}

static struct req *
req_alloc(size_t cmd_size, size_t resp_size)
{
   struct req *r = calloc(1, sizeof(*r));
   if (!r)
      return NULL;

   r->cmd_size = cmd_size;
   r->resp_off = (cmd_size + 63) & ~(size_t)63;
   r->resp_size = resp_size;
   const size_t size = r->resp_off + resp_size;
   const unsigned c = pool_class(size);

   if (c < POOL_CLASSES) {
      r->mem_size = (size_t)4096 << c;
      pthread_mutex_lock(&pool_lock);
      struct pool_entry *e = pool[c];
      if (e) {
         pool[c] = e->next;
         pool_bytes -= r->mem_size;
      }
      pthread_mutex_unlock(&pool_lock);
      if (e) {
         r->phys = e->phys;
         r->mem = e;
      }
   } else {
      r->mem_size = size;
   }
   if (!r->mem)
      r->mem = dma_alloc(r->mem_size, &r->phys);
   if (!r->mem) {
      pool_trim();
      r->mem = dma_alloc(r->mem_size, &r->phys);
   }
   if (!r->mem) {
      log_err_counted("no contiguous memory for a request of %zu bytes",
                      r->mem_size);
      free(r);
      return NULL;
   }
   memset(r->mem, 0, r->resp_off < r->mem_size ? r->resp_off : r->mem_size);
   memset((uint8_t *)r->mem + r->resp_off, 0, resp_size);
   return r;
}

static inline void *
req_cmd(struct req *r)
{
   return r->mem;
}

static inline void *
req_resp(struct req *r)
{
   return (uint8_t *)r->mem + r->resp_off;
}

static inline uint32_t
req_resp_type(struct req *r)
{
   return ((struct virtio_gpu_ctrl_hdr *)req_resp(r))->type;
}

/* ----- the control queue ---------------------------------------------- */

static void
wait_locked(void)
{
   pthread_cond_wait(&g.cond, &g.lock);
}

/* The descriptors of a request. */
#define REQ_DESCS 2

/* The device is in an error only a reset gets it out of.  What waits for it
 * fails with EIO, as does all that needs it from now on.  (Started again,
 * the driver resets the device; clients have to open it again.)
 */
static void
device_lost_locked(const char *why)
{
   if (g.lost)
      return;
   g.lost = true;
   log_err("the device failed: %s; restart the driver", why);
   pthread_cond_broadcast(&g.cond);
}

/* Waits for room for count requests.  Like everything here that waits, it
 * releases the lock meanwhile: what was looked up before (blobs, syncs,
 * scanouts) has to be looked up again after.  Returns 0, or EIO if the
 * device is lost.
 */
static int
wait_room_locked(unsigned count)
{
   while (g.ctrlq.num_free < count * REQ_DESCS && !g.lost)
      wait_locked();
   return g.lost ? EIO : 0;
}

/* Queues r, for which there must be room (wait_room_locked()).  Doesn't
 * release the lock.
 */
static void
queue_locked(struct req *r)
{
   const struct vq_buf bufs[REQ_DESCS] = {
      {r->phys, (uint32_t)r->cmd_size},
      {r->phys + r->resp_off, (uint32_t)r->resp_size},
   };
   (void)vq_add(&g.ctrlq, bufs, 1, 1, r);
   vq_kick(&g.ctrlq);
}

static const char *
resp_name(uint32_t type)
{
   switch (type) {
   case VIRTIO_GPU_RESP_ERR_UNSPEC: return "ERR_UNSPEC";
   case VIRTIO_GPU_RESP_ERR_OUT_OF_MEMORY: return "ERR_OUT_OF_MEMORY";
   case VIRTIO_GPU_RESP_ERR_INVALID_SCANOUT_ID: return "ERR_INVALID_SCANOUT_ID";
   case VIRTIO_GPU_RESP_ERR_INVALID_RESOURCE_ID: return "ERR_INVALID_RESOURCE_ID";
   case VIRTIO_GPU_RESP_ERR_INVALID_CONTEXT_ID: return "ERR_INVALID_CONTEXT_ID";
   case VIRTIO_GPU_RESP_ERR_INVALID_PARAMETER: return "ERR_INVALID_PARAMETER";
   default: return "unknown";
   }
}

/* Logs a command's failure: for each type of command, the 1st, 2nd, 4th,
 * 8th... (clients can make some fail as often as they like).
 */
static void
log_failure_locked(uint32_t type, uint32_t resp)
{
   static unsigned long counts[64];
   /* (commands are 0x100 and up, 0x1ff and down, and 0x200 and up) */
   const unsigned long n = ++counts[(type & 0x1f) | (type >> 4 & 0x20)];
   if (!(n & (n - 1)))
      log_err("command 0x%x failed: 0x%x (%s; %lu so far)", type, resp,
              resp_name(resp), n);
}

/* Sends r and waits for the response, which must be of type want.  Must
 * hold the lock, and releases it meanwhile.  Returns 0 or an errno value;
 * does not free r.
 */
static int
exec_locked(struct req *r, uint32_t want)
{
   const uint32_t type = ((struct virtio_gpu_ctrl_hdr *)req_cmd(r))->type;

   const int ret = wait_room_locked(1);
   if (ret)
      return ret;
   r->waited = true;
   queue_locked(r);
   while (!r->done && !g.lost)
      wait_locked();
   if (!r->done) {
      r->abandoned = true;
      return EIO;
   }

   const uint32_t resp = req_resp_type(r);
   log_dbg("cmd 0x%x -> 0x%x", type, resp);
   if (resp == want)
      return 0;

   log_failure_locked(type, resp);
   return resp == VIRTIO_GPU_RESP_ERR_OUT_OF_MEMORY ? ENOMEM : EIO;
}

/* Sends r without waiting for the response, which should be of type want
 * (else the failure is logged); r is freed once it completes.  For commands
 * whose result later commands, which the device runs in order, find out
 * anyway: creating and destroying resources.  Must hold the lock, with room
 * in the queue, and doesn't release it.
 */
static void
send_locked(struct req *r, uint32_t want)
{
   r->waited = false;
   r->want = want;
   queue_locked(r);
}

/* send_locked() of a command without payload beyond its structure, that
 * gets a response without data, once there is room (so it can release the
 * lock).  Returns 0 or an errno value.
 */
static int
send_simple_locked(const void *cmd, size_t size)
{
   struct req *r = req_alloc(size, sizeof(struct virtio_gpu_ctrl_hdr));
   if (!r)
      return ENOMEM;
   memcpy(req_cmd(r), cmd, size);
   const int ret = wait_room_locked(1);
   if (ret) {
      req_free(r);
      return ret;
   }
   send_locked(r, VIRTIO_GPU_RESP_OK_NODATA);
   return 0;
}

/* Sends a command without payload beyond its structure and waits for a
 * response without data.  Must hold the lock.
 */
static int
exec_simple_locked(const void *cmd, size_t size)
{
   struct req *r = req_alloc(size, sizeof(struct virtio_gpu_ctrl_hdr));
   if (!r)
      return ENOMEM;
   memcpy(req_cmd(r), cmd, size);
   const int ret = exec_locked(r, VIRTIO_GPU_RESP_OK_NODATA);
   req_free(r);
   return ret;
}

static void ctx_unref_locked(struct gpu_ctx *ctx);
static void fence_signal_locked(struct gpu_ctx *ctx, uint64_t fence_id);

static void
complete_locked(struct req *r, uint32_t len)
{
   r->resp_len = len;
   if (r->fenced) {
      const uint32_t resp = req_resp_type(r);
      if (resp != VIRTIO_GPU_RESP_OK_NODATA)
         log_err_counted("submit of context %u on ring %u failed: 0x%x (%s)",
                         r->ctx->id, r->ring, resp, resp_name(resp));
      fence_signal_locked(r->ctx, r->fence_id);
      ctx_unref_locked(r->ctx);
      r->ctx = NULL;
   }
   if (r->flip) {
      struct scanout *s = &g.scanouts[r->flip_scanout];
      if (r->flip_seq > s->drawn_seq)
         s->drawn_seq = r->flip_seq;
   }
   if (r->want) {
      const uint32_t resp = req_resp_type(r);
      if (resp != r->want)
         log_failure_locked(((struct virtio_gpu_ctrl_hdr *)req_cmd(r))->type,
                            resp);
   }
   if (r->waited)
      r->done = true;
   else
      req_free(r);
}

/* Returns how many requests completed. */
static unsigned
drain_locked(void)
{
   struct req *r;
   uint32_t len;
   unsigned count = 0;
   while ((r = vq_get_used(&g.ctrlq, &len))) {
      complete_locked(r, len);
      count++;
   }
   while ((r = vq_get_used(&g.cursorq, &len))) {
      req_free(r);
      count++;
   }
   if (count)
      pthread_cond_broadcast(&g.cond);
   if (g.ctrlq.broken)
      device_lost_locked("its control queue is broken");
   return count;
}

/* Display change events: the host resized or moved the window, or the like.
 * Readers find out by the generation.
 */
static void
config_events_locked(void)
{
   uint32_t events = 0;
   vpci_read_device_cfg(&g.pci, offsetof(struct virtio_gpu_config, events_read),
                        &events, sizeof(events));
   if (!(events & VIRTIO_GPU_EVENT_DISPLAY))
      return;
   vpci_write_device_cfg32(&g.pci,
                           offsetof(struct virtio_gpu_config, events_clear),
                           VIRTIO_GPU_EVENT_DISPLAY);
   g.display_generation++;
   log_info("display change (generation %u)", g.display_generation);
   pthread_cond_broadcast(&g.cond);
}

/* How often to look at the queues without an interrupt, in case one was
 * lost (legacy interrupts can be, when the line is shared).
 */
#define POLL_INTERVAL_NS 10000000ull

static void *
irq_thread(void *arg)
{
   (void)arg;
   pthread_setname_np(pthread_self(), "irq");

   int id = -1;
   if (g.pci.irq >= 0) {
      id = InterruptAttachThread(g.pci.irq, _NTO_INTR_FLAGS_END);
      if (id == -1)
         log_err("InterruptAttachThread(%d) failed: %s; polling instead",
                 g.pci.irq, strerror(errno));
   } else {
      log_err("no interrupt for the device; polling instead");
   }

   /* MSI-X table entries start out masked, whatever the function mask. */
   if (id != -1 && g.pci.msix) {
      const pci_err_t err =
         cap_msix_unmask_irq_entry(g.pci.hdl, g.pci.msix_cap, 0);
      if (err != PCI_ERR_OK)
         log_err("cannot unmask MSI-X vector 0: %s", pci_strerror(err));
   }

   pthread_mutex_lock(&g.lock);
   g.irq_ready = true;
   pthread_cond_broadcast(&g.cond);
   pthread_mutex_unlock(&g.lock);

   unsigned long lost = 0;
   unsigned polls = 0;
   for (;;) {
      bool interrupted = false;
      if (id != -1) {
         const uint64_t timeout = POLL_INTERVAL_NS;
         TimerTimeout(CLOCK_MONOTONIC, _NTO_TIMEOUT_INTR, NULL, &timeout,
                      NULL);
         if (InterruptWait(0, NULL) != -1)
            interrupted = true;
         else if (errno != ETIMEDOUT && errno != EINTR) {
            log_err_counted("InterruptWait: %s", strerror(errno));
            usleep(500);
         }
      } else {
         usleep(500);
      }

      pthread_mutex_lock(&g.lock);
      /* Reading the status deasserts a legacy interrupt; do it before
       * draining, so that nothing completes unseen in between.  The line
       * may be shared, so check the queues regardless.
       */
      uint8_t isr = 0;
      if (interrupted && !g.pci.msix)
         isr = vpci_isr(&g.pci);
      /* MSI-X shares vector 0 with configuration changes; legacy interrupts
       * say so.  Polls look as well.
       */
      if (g.pci.msix || (isr & VPCI_ISR_CONFIG) || !interrupted)
         config_events_locked();
      unsigned completed = drain_locked();
      /* If polling found work, an edge was lost: as long as the status
       * stays set, the line stays up and no new edge can come, so clear it
       * and look again.
       */
      if (!interrupted && completed && !g.pci.msix) {
         (void)vpci_isr(&g.pci);
         completed += drain_locked();
      }
      /* A device that failed says so in its status, and is idle then. */
      if (!interrupted && !completed && ++polls % 64 == 0 && !g.lost &&
          vpci_needs_reset(&g.pci))
         device_lost_locked("it needs a reset");
      pthread_mutex_unlock(&g.lock);

      if (interrupted) {
         InterruptUnmask(g.pci.irq, id);
      } else if (completed && id != -1) {
         /* Log at powers of two. */
         lost++;
         if (!(lost & (lost - 1)))
            log_info("%lu completions found without an interrupt", lost);
      }
   }
   return NULL;
}

/* ----- the host visible region ------------------------------------------ */

static bool
bar_alloc_locked(uint64_t size, uint64_t *off)
{
   for (uint32_t i = 0; i < g.bar_free_count; i++) {
      struct bar_range *fr = &g.bar_free[i];
      if (fr->size < size)
         continue;
      *off = fr->off;
      fr->off += size;
      fr->size -= size;
      if (!fr->size) {
         memmove(fr, fr + 1, (g.bar_free_count - i - 1) * sizeof(*fr));
         g.bar_free_count--;
      }
      return true;
   }
   return false;
}

static void
bar_free_locked(uint64_t off, uint64_t size)
{
   uint32_t i = 0;
   while (i < g.bar_free_count && g.bar_free[i].off < off)
      i++;

   /* Merge with the neighbours where possible. */
   const bool merge_prev =
      i > 0 && g.bar_free[i - 1].off + g.bar_free[i - 1].size == off;
   const bool merge_next = i < g.bar_free_count && off + size == g.bar_free[i].off;
   if (merge_prev && merge_next) {
      g.bar_free[i - 1].size += size + g.bar_free[i].size;
      memmove(&g.bar_free[i], &g.bar_free[i + 1],
              (g.bar_free_count - i - 1) * sizeof(*g.bar_free));
      g.bar_free_count--;
      return;
   }
   if (merge_prev) {
      g.bar_free[i - 1].size += size;
      return;
   }
   if (merge_next) {
      g.bar_free[i].off = off;
      g.bar_free[i].size += size;
      return;
   }

   if (g.bar_free_count == g.bar_free_cap) {
      const uint32_t cap = g.bar_free_cap ? g.bar_free_cap * 2 : 64;
      struct bar_range *ranges = realloc(g.bar_free, cap * sizeof(*ranges));
      if (!ranges) {
         log_err_counted("lost %" PRIu64 " bytes of the host visible region",
                         size);
         return;
      }
      g.bar_free = ranges;
      g.bar_free_cap = cap;
   }
   memmove(&g.bar_free[i + 1], &g.bar_free[i],
           (g.bar_free_count - i) * sizeof(*g.bar_free));
   g.bar_free[i] = (struct bar_range){off, size};
   g.bar_free_count++;
}

/* ----- bring-up ----------------------------------------------------------- */

static int
query_capsets_locked(uint32_t count)
{
   if (count > MAX_CAPSETS) {
      log_err("using %u capsets of the device's %u", MAX_CAPSETS, count);
      count = MAX_CAPSETS;
   }
   for (uint32_t i = 0; i < count; i++) {
      struct req *r = req_alloc(sizeof(struct virtio_gpu_get_capset_info),
                                sizeof(struct virtio_gpu_resp_capset_info));
      if (!r)
         return ENOMEM;
      struct virtio_gpu_get_capset_info *cmd = req_cmd(r);
      cmd->hdr.type = VIRTIO_GPU_CMD_GET_CAPSET_INFO;
      cmd->capset_index = i;
      const int ret = exec_locked(r, VIRTIO_GPU_RESP_OK_CAPSET_INFO);
      if (!ret) {
         const struct virtio_gpu_resp_capset_info *info = req_resp(r);
         if (info->capset_max_size > MAX_CAPSET_SIZE) {
            log_err("ignoring capset %u: %u bytes", info->capset_id,
                    info->capset_max_size);
            req_free(r);
            continue;
         }
         g.capsets[g.capset_count++] = (struct capset){
            .id = info->capset_id,
            .max_version = info->capset_max_version,
            .max_size = info->capset_max_size,
         };
         if (info->capset_id < 32)
            g.capset_mask |= 1u << info->capset_id;
         log_info("capset %u: id %u, version %u, size %u", i, info->capset_id,
                  info->capset_max_version, info->capset_max_size);
      }
      req_free(r);
      if (ret)
         return ret;
   }
   return 0;
}

static bool
has_feature(unsigned bit)
{
   return g.pci.features & (1ull << bit);
}

int
gpu_init(unsigned instance, uint32_t default_alignment)
{
   pthread_condattr_t attr;
   pthread_condattr_init(&attr);
   pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
   pthread_cond_init(&g.cond, &attr);
   pthread_condattr_destroy(&attr);

   int ret = vpci_open(&g.pci, VIRTIO_ID_GPU, instance);
   if (ret) {
      log_err("no virtio-gpu PCI device #%u: %s", instance, strerror(ret));
      return ret;
   }
   log_info("virtio-gpu at %u:%u.%u, irq %d (%s)", PCI_BUS(g.pci.bdf),
            PCI_DEV(g.pci.bdf), PCI_FUNC(g.pci.bdf), g.pci.irq,
            g.pci.msix ? "MSI-X" : "legacy");

   const uint64_t wanted = (1ull << VIRTIO_F_VERSION_1) |
                           (1ull << VIRTIO_GPU_F_VIRGL) |
                           (1ull << VIRTIO_GPU_F_EDID) |
                           (1ull << VIRTIO_GPU_F_RESOURCE_BLOB) |
                           (1ull << VIRTIO_GPU_F_CONTEXT_INIT) |
                           (1ull << VIRTIO_GPU_F_BLOB_ALIGNMENT) |
                           (1ull << VIRTIO_GPU_F_QEMU_SCANOUT_FORMATS);
   ret = vpci_negotiate(&g.pci, wanted, 1ull << VIRTIO_F_VERSION_1);
   if (ret)
      return ret;

   ret = vpci_setup_queue(&g.pci, &g.ctrlq, 0, CTRLQ_MAX_SIZE);
   if (!ret)
      ret = vpci_setup_queue(&g.pci, &g.cursorq, 1, 16);
   if (ret) {
      log_err("queue setup failed: %s", strerror(ret));
      vpci_fail(&g.pci);
      return ret;
   }
   if (g.ctrlq.size < 4 * REQ_DESCS) {
      log_err("the control queue is too small (%u)", g.ctrlq.size);
      vpci_fail(&g.pci);
      return EINVAL;
   }
   vpci_driver_ok(&g.pci);

   /* blob_alignment exists only with its feature. */
   struct virtio_gpu_config cfg = {0};
   vpci_read_device_cfg(&g.pci, 0, &cfg,
                        has_feature(VIRTIO_GPU_F_BLOB_ALIGNMENT)
                           ? sizeof(cfg)
                           : offsetof(struct virtio_gpu_config, blob_alignment));
   log_info("features 0x%" PRIx64 ", %u scanouts, %u capsets", g.pci.features,
            cfg.num_scanouts, cfg.num_capsets);

   /* The host maps blobs into the host visible region in its own pages,
    * which may be larger than ours (16 KiB on Apple silicon, 64 KiB on
    * some Arm servers): a blob's size and offset there must be multiples
    * of them, or the mapping fails, which can take the VMM down.  Devices
    * that know say how much; for those that don't, default_alignment errs
    * on the large side.
    */
   const uint32_t page = (uint32_t)sysconf(_SC_PAGESIZE);
   const uint32_t asked = cfg.blob_alignment;
   if (has_feature(VIRTIO_GPU_F_BLOB_ALIGNMENT) && asked &&
       !(asked & (asked - 1)) && asked <= (1u << 30)) {
      g.blob_alignment = asked;
      log_info("the device aligns blobs to %u KiB", asked >> 10);
   } else {
      if (has_feature(VIRTIO_GPU_F_BLOB_ALIGNMENT))
         log_err("ignoring invalid blob alignment %u", asked);
      g.blob_alignment = default_alignment;
      log_info("aligning blobs to %u KiB (the device does not say; see -a)",
               default_alignment >> 10);
   }
   if (g.blob_alignment < page)
      g.blob_alignment = page;

   const struct vpci_shm_region *shm =
      &g.pci.shm[VIRTIO_GPU_SHM_ID_HOST_VISIBLE];
   if (shm->present && shm->size) {
      log_info("host visible region: %" PRIu64 " MiB at 0x%" PRIx64,
               shm->size >> 20, shm->phys);
      bar_free_locked(0, shm->size & ~(uint64_t)(g.blob_alignment - 1));
   }

   g.next_fence_id = 1;
   g.next_res_id = 1;
   g.scanout_count = cfg.num_scanouts < VIRTGPU_QNX_MAX_SCANOUTS
                        ? cfg.num_scanouts
                        : VIRTGPU_QNX_MAX_SCANOUTS;
   g.display_generation = 1;

   pthread_t thread;
   pthread_attr_t tattr;
   pthread_attr_init(&tattr);
   pthread_attr_setdetachstate(&tattr, PTHREAD_CREATE_DETACHED);
   ret = pthread_create(&thread, &tattr, irq_thread, NULL);
   pthread_attr_destroy(&tattr);
   if (ret)
      return ret;

   pthread_mutex_lock(&g.lock);
   while (!g.irq_ready)
      wait_locked();
   ret = query_capsets_locked(cfg.num_capsets);
   pthread_mutex_unlock(&g.lock);

   return ret;
}

void
gpu_stop(void)
{
   if (g.pci.common)
      (void)vpci_reset(&g.pci);
}

void
gpu_get_info(struct virtgpu_qnx_info *info)
{
   *info = (struct virtgpu_qnx_info){
      .abi_version = VIRTGPU_QNX_ABI_VERSION,
      .capset_mask = g.capset_mask,
      .blob_alignment = g.blob_alignment,
      .pci_domain = 0,
      .pci_bus = PCI_BUS(g.pci.bdf),
      .pci_dev = PCI_DEV(g.pci.bdf),
      .pci_func = PCI_FUNC(g.pci.bdf),
   };
   if (has_feature(VIRTIO_GPU_F_VIRGL))
      info->features |= VIRTGPU_QNX_FEATURE_3D;
   if (has_feature(VIRTIO_GPU_F_RESOURCE_BLOB))
      info->features |= VIRTGPU_QNX_FEATURE_RESOURCE_BLOB;
   if (has_feature(VIRTIO_GPU_F_CONTEXT_INIT))
      info->features |= VIRTGPU_QNX_FEATURE_CONTEXT_INIT;
   const struct vpci_shm_region *shm =
      &g.pci.shm[VIRTIO_GPU_SHM_ID_HOST_VISIBLE];
   if (shm->present && shm->size) {
      info->features |= VIRTGPU_QNX_FEATURE_HOST_VISIBLE;
      info->host_visible_size = shm->size;
   }
}

int
gpu_get_capset(uint32_t id, uint32_t version, void *data, uint32_t size)
{
   const struct capset *cs = NULL;
   for (uint32_t i = 0; i < g.capset_count; i++) {
      if (g.capsets[i].id == id)
         cs = &g.capsets[i];
   }
   if (!cs || version > cs->max_version)
      return -EINVAL;

   struct req *r = req_alloc(sizeof(struct virtio_gpu_get_capset),
                             sizeof(struct virtio_gpu_resp_capset) +
                                cs->max_size);
   if (!r)
      return -ENOMEM;
   struct virtio_gpu_get_capset *cmd = req_cmd(r);
   cmd->hdr.type = VIRTIO_GPU_CMD_GET_CAPSET;
   cmd->capset_id = id;
   cmd->capset_version = version;

   pthread_mutex_lock(&g.lock);
   const int ret = exec_locked(r, VIRTIO_GPU_RESP_OK_CAPSET);
   pthread_mutex_unlock(&g.lock);

   if (!ret) {
      const struct virtio_gpu_resp_capset *resp = req_resp(r);
      memcpy(data, resp->capset_data, size < cs->max_size ? size : cs->max_size);
   }
   req_free(r);
   return ret ? -ret : (int)cs->max_size;
}

/* ----- contexts --------------------------------------------------------- */

struct gpu_ctx *
gpu_ctx_create(pid_t pid)
{
   struct gpu_ctx *ctx = calloc(1, sizeof(*ctx));
   if (!ctx)
      return NULL;
   ctx->pid = pid;
   ctx->refs = 1;
   /* (its id comes with gpu_ctx_init: opens that are only files of
    * resources, or that only ask about the device, have none)
    */
   return ctx;
}

static void
ctx_unref_locked(struct gpu_ctx *ctx)
{
   if (--ctx->refs)
      return;
   for (uint32_t i = 0; i < ctx->sync_count; i++)
      free(ctx->syncs[i].pending);
   free(ctx->syncs);
   free(ctx->blobs);
   if (ctx->id)
      g.ctx_used[ctx->id] = 0;
   free(ctx);
}

int
gpu_ctx_init(struct gpu_ctx *ctx, const struct virtgpu_qnx_context_init *args)
{
   if (!has_feature(VIRTIO_GPU_F_CONTEXT_INIT) && args->capset_id)
      return ENOTSUP;
   if (args->num_rings > VIRTGPU_QNX_MAX_RINGS || args->capset_id > 0xff)
      return EINVAL;
   if (args->capset_id && (args->capset_id >= 32 ||
                           !(g.capset_mask & (1u << args->capset_id))))
      return EINVAL;

   struct virtio_gpu_ctx_create cmd = {
      .hdr = {.type = VIRTIO_GPU_CMD_CTX_CREATE},
      .context_init = args->capset_id & VIRTIO_GPU_CONTEXT_INIT_CAPSET_ID_MASK,
   };
   cmd.nlen = (uint32_t)strnlen(args->name, sizeof(args->name));
   memcpy(cmd.debug_name, args->name, cmd.nlen);

   pthread_mutex_lock(&g.lock);
   int ret = EBUSY;
   /* (with an id, it is being initialized by another thread) */
   if (!ctx->initialized && !ctx->id && !ctx->bound) {
      ret = EAGAIN; /* no ids left */
      for (uint32_t i = 1; i < MAX_CONTEXTS; i++) {
         if (!g.ctx_used[i]) {
            g.ctx_used[i] = 1;
            ctx->id = i;
            ret = 0;
            break;
         }
      }
      if (ret)
         log_err_counted("no context for pid %d: all %u are in use", ctx->pid,
                         MAX_CONTEXTS - 1);
   }
   if (!ret) {
      cmd.hdr.ctx_id = ctx->id;
      ret = exec_simple_locked(&cmd, sizeof(cmd));
      if (!ret) {
         ctx->initialized = true;
         ctx->capset_id = args->capset_id;
         ctx->num_rings = args->num_rings ? args->num_rings : 1;
      } else {
         g.ctx_used[ctx->id] = 0;
         ctx->id = 0;
      }
   }
   pthread_mutex_unlock(&g.lock);

   log_info("context %u (pid %d, capset %u, %u rings): %s", ctx->id,
            ctx->pid, args->capset_id, args->num_rings,
            ret ? strerror(ret) : "created");
   return ret;
}

static struct blob *
blob_get(struct gpu_ctx *ctx, uint32_t handle)
{
   if (!handle || handle > ctx->blob_count || !ctx->blobs[handle - 1].used)
      return NULL;
   return &ctx->blobs[handle - 1];
}

static void scanout_lock_locked(struct scanout *s);
static void scanout_unlock_locked(struct scanout *s);
static void scanout_disable_locked(uint32_t i);

static struct resource *resources;

/* Turns the scanouts off that show the resource: the context's, or anyone's
 * without one.
 */
static void
resource_hide_locked(uint32_t res_id, const struct gpu_ctx *ctx)
{
   for (uint32_t i = 0; i < g.scanout_count; i++) {
      struct scanout *s = &g.scanouts[i];
      if (s->res_id != res_id && s->next_res_id != res_id)
         continue;
      scanout_lock_locked(s);
      if (s->res_id == res_id && (!ctx || s->owner == ctx))
         scanout_disable_locked(i);
      scanout_unlock_locked(s);
   }
}

/* Lets go of a reference to a resource (a blob's, or a file's), and of
 * the resource with the last.  Can release the lock.
 */
static void
resource_unref_locked(struct resource *res)
{
   if (--res->refs)
      return;
   /* First, so that no token finds it any more. */
   for (struct resource **p = &resources; *p; p = &(*p)->next) {
      if (*p == res) {
         *p = res->next;
         break;
      }
   }
   resource_hide_locked(res->res_id, NULL);
   if (res->mapped) {
      const struct virtio_gpu_resource_unmap_blob unmap = {
         .hdr = {.type = VIRTIO_GPU_CMD_RESOURCE_UNMAP_BLOB},
         .resource_id = res->res_id,
      };
      /* If the device doesn't say it is unmapped, the range may still be in
       * use: it isn't used again.
       */
      if (!exec_simple_locked(&unmap, sizeof(unmap)))
         bar_free_locked(res->bar_off, res->size);
      else
         log_err_counted("lost %" PRIu64 " bytes of the host visible region",
                         res->size);
   }
   const struct virtio_gpu_resource_unref unref = {
      .hdr = {.type = VIRTIO_GPU_CMD_RESOURCE_UNREF},
      .resource_id = res->res_id,
   };
   send_simple_locked(&unref, sizeof(unref));
   free(res);
}

/* Can release the lock. */
static void
blob_destroy_locked(struct gpu_ctx *ctx, struct blob *slot)
{
   /* The handle goes first: once the lock is released, another thread may
    * close it too, or make blobs, which can move the context's.
    */
   const struct blob b = *slot;
   memset(slot, 0, sizeof(*slot));
   slot->shm_fd = -1;
   b.res->closing++;

   /* The context's scanouts must not show a resource it lets go of. */
   resource_hide_locked(b.res_id, ctx);

   if (b.shm_fd >= 0) {
      /* Take the mapping away from the client, so that the range can be
       * reused for someone else.
       */
      shm_revoke(b.shm_fd, ctx->pid);
      close(b.shm_fd);
   }

   /* Nothing waits for these: later commands come after them anyway. */
   const struct virtio_gpu_ctx_resource detach = {
      .hdr = {.type = VIRTIO_GPU_CMD_CTX_DETACH_RESOURCE, .ctx_id = ctx->id},
      .resource_id = b.res_id,
   };
   send_simple_locked(&detach, sizeof(detach));
   b.res->closing--;
   pthread_cond_broadcast(&g.cond);

   resource_unref_locked(b.res);
}

/* A free handle of the context (its blob, zeroed), or NULL. */
static struct blob *
blob_alloc_locked(struct gpu_ctx *ctx, uint32_t *handle)
{
   uint32_t slot = 0;
   while (slot < ctx->blob_count && ctx->blobs[slot].used)
      slot++;
   if (slot == ctx->blob_count) {
      const uint32_t count = ctx->blob_count ? ctx->blob_count * 2 : 64;
      struct blob *blobs = realloc(ctx->blobs, count * sizeof(*blobs));
      if (!blobs)
         return NULL;
      memset(blobs + ctx->blob_count, 0,
             (count - ctx->blob_count) * sizeof(*blobs));
      ctx->blobs = blobs;
      ctx->blob_count = count;
   }
   *handle = slot + 1;
   return &ctx->blobs[slot];
}

void
gpu_ctx_destroy(struct gpu_ctx *ctx)
{
   pthread_mutex_lock(&g.lock);
   ctx->dead = true;

   for (uint32_t i = 0; i < g.scanout_count; i++) {
      struct scanout *s = &g.scanouts[i];
      /* (a dead context gets no scanout any more) */
      if (s->owner != ctx)
         continue;
      scanout_lock_locked(s);
      if (s->owner == ctx)
         scanout_disable_locked(i);
      scanout_unlock_locked(s);
   }

   for (uint32_t i = 0; i < ctx->blob_count; i++) {
      if (ctx->blobs[i].used)
         blob_destroy_locked(ctx, &ctx->blobs[i]);
   }

   if (ctx->initialized) {
      const struct virtio_gpu_ctx_destroy cmd = {
         .hdr = {.type = VIRTIO_GPU_CMD_CTX_DESTROY, .ctx_id = ctx->id},
      };
      exec_simple_locked(&cmd, sizeof(cmd));
      log_info("context %u destroyed", ctx->id);
   }
   if (ctx->bound) {
      resource_unref_locked(ctx->bound);
      ctx->bound = NULL;
   }

   /* Wake up waits on the context, which fail now. */
   pthread_cond_broadcast(&g.cond);
   ctx_unref_locked(ctx);
   pthread_mutex_unlock(&g.lock);
}

/* An id no resource has. */
static uint32_t
new_res_id_locked(void)
{
   for (;;) {
      const uint32_t id = g.next_res_id++;
      if (!g.next_res_id)
         g.res_ids_wrapped = true;
      const struct resource *res = NULL;
      if (g.res_ids_wrapped) {
         res = resources;
         while (res && res->res_id != id)
            res = res->next;
      }
      if (id && !res)
         return id;
   }
}

/* Whether a client may give so many bytes of commands. */
static bool
cmd_size_ok(const struct gpu_ctx *ctx, uint32_t size)
{
   if (size <= MAX_CMD_SIZE)
      return true;
   log_err_counted("refusing %u bytes of commands of context %u", size,
                   ctx->id);
   return false;
}

static int
read_commands(struct req *r, size_t offset, uint32_t size, gpu_read_fn read,
              void *cookie)
{
   if (!size)
      return 0;
   return read(cookie, (uint8_t *)req_cmd(r) + offset, size, 0);
}

int
gpu_create_blob(struct gpu_ctx *ctx, struct virtgpu_qnx_create_blob *args,
                gpu_read_fn read, void *cookie)
{
   if (args->blob_mem != VIRTGPU_QNX_BLOB_MEM_HOST3D || !args->size)
      return EINVAL;
   if (args->blob_flags & ~(VIRTGPU_QNX_BLOB_FLAG_USE_MAPPABLE |
                            VIRTGPU_QNX_BLOB_FLAG_USE_SHAREABLE))
      return EINVAL;
   if (!has_feature(VIRTIO_GPU_F_RESOURCE_BLOB))
      return ENOTSUP;

   const uint64_t size = (args->size + g.blob_alignment - 1) &
                         ~(uint64_t)(g.blob_alignment - 1);
   if (size < args->size)
      return EINVAL;
   if (!cmd_size_ok(ctx, args->cmd_size))
      return E2BIG;

   /* Venus allocates the memory the blob exports with these commands. */
   struct req *submit = NULL;
   if (args->cmd_size) {
      submit = req_alloc(sizeof(struct virtio_gpu_cmd_submit) + args->cmd_size,
                         sizeof(struct virtio_gpu_ctrl_hdr));
      if (!submit)
         return ENOMEM;
      int ret = read_commands(submit, sizeof(struct virtio_gpu_cmd_submit),
                              args->cmd_size, read, cookie);
      if (ret) {
         req_free(submit);
         return ret;
      }
      struct virtio_gpu_cmd_submit *cmd = req_cmd(submit);
      cmd->hdr.type = VIRTIO_GPU_CMD_SUBMIT_3D;
      cmd->hdr.ctx_id = ctx->id;
      cmd->size = args->cmd_size;
   }

   struct req *create = req_alloc(sizeof(struct virtio_gpu_resource_create_blob),
                                  sizeof(struct virtio_gpu_ctrl_hdr));
   struct req *attach = req_alloc(sizeof(struct virtio_gpu_ctx_resource),
                                  sizeof(struct virtio_gpu_ctrl_hdr));
   struct resource *res = calloc(1, sizeof(*res));
   int ret = create && attach && res ? 0 : ENOMEM;

   /*
    * The commands go to the device without waiting for it, as with Linux's
    * virtgpu: the host allocates (and Venus's commands may wait for that)
    * while the client goes on.  The device runs them in order, so later
    * commands find the resource; one that failed shows when it is mapped
    * or shown, which wait for their answers.
    *
    * With room for all of them, the lock isn't released from finding a free
    * handle to using it.
    */
   pthread_mutex_lock(&g.lock);
   if (!ret) {
      ret = wait_room_locked(3);
      if (!ret && (!ctx->initialized || ctx->dead))
         ret = EINVAL;
   }
   uint32_t handle = 0;
   struct blob *b = NULL;
   if (!ret) {
      b = blob_alloc_locked(ctx, &handle);
      if (!b)
         ret = ENOMEM;
   }
   if (!ret) {
      const uint32_t res_id = new_res_id_locked();
      *(struct virtio_gpu_resource_create_blob *)req_cmd(create) =
         (struct virtio_gpu_resource_create_blob){
            .hdr = {.type = VIRTIO_GPU_CMD_RESOURCE_CREATE_BLOB,
                    .ctx_id = ctx->id},
            .resource_id = res_id,
            .blob_mem = args->blob_mem,
            .blob_flags = args->blob_flags,
            .blob_id = args->blob_id,
            .size = size,
         };
      *(struct virtio_gpu_ctx_resource *)req_cmd(attach) =
         (struct virtio_gpu_ctx_resource){
            .hdr = {.type = VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE,
                    .ctx_id = ctx->id},
            .resource_id = res_id,
         };
      if (submit)
         send_locked(submit, VIRTIO_GPU_RESP_OK_NODATA);
      send_locked(create, VIRTIO_GPU_RESP_OK_NODATA);
      send_locked(attach, VIRTIO_GPU_RESP_OK_NODATA);
      submit = create = attach = NULL;

      *res = (struct resource){
         .next = resources,
         .refs = 1,
         .res_id = res_id,
         .blob_mem = args->blob_mem,
         .blob_flags = args->blob_flags,
         .size = size,
      };
      resources = res;
      *b = (struct blob){
         .used = true,
         .res = res,
         .res_id = res_id,
         .blob_mem = args->blob_mem,
         .blob_flags = args->blob_flags,
         .size = size,
         .shm_fd = -1,
      };
      res = NULL;
      args->handle = handle;
      args->res_id = res_id;
   }
   pthread_mutex_unlock(&g.lock);

   free(res);
   req_free(submit);
   req_free(create);
   req_free(attach);
   log_dbg("ctx %u: blob %u (res %u, flags 0x%x, size %" PRIu64 ", id %" PRIu64
           "): %s",
           ctx->id, handle, ret ? 0 : args->res_id, args->blob_flags, size,
           args->blob_id, ret ? strerror(ret) : "ok");
   return ret;
}

int
gpu_close(struct gpu_ctx *ctx, uint32_t handle)
{
   pthread_mutex_lock(&g.lock);
   struct blob *b = blob_get(ctx, handle);
   if (b)
      blob_destroy_locked(ctx, b);
   pthread_mutex_unlock(&g.lock);
   return b ? 0 : EINVAL;
}

int
gpu_resource_info(struct gpu_ctx *ctx, struct virtgpu_qnx_resource_info *args)
{
   pthread_mutex_lock(&g.lock);
   const struct blob *b = blob_get(ctx, args->handle);
   if (b) {
      args->res_id = b->res_id;
      args->blob_mem = b->blob_mem;
      args->blob_flags = b->blob_flags;
      args->size = b->size;
   }
   pthread_mutex_unlock(&g.lock);
   return b ? 0 : EINVAL;
}

/* 64 bits no one can guess, for a token. */
static uint64_t
random64(void)
{
   uint64_t v = 0;
   const int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
   if (fd >= 0) {
      if (read(fd, &v, sizeof(v)) != sizeof(v))
         v = 0;
      close(fd);
   }
   if (!v) {
      log_err_counted("no random numbers: the token of a blob can be guessed");
      struct timespec t;
      clock_gettime(CLOCK_MONOTONIC, &t);
      v = (uint64_t)t.tv_sec << 32 ^ (uint64_t)t.tv_nsec << 8 ^
          (uint64_t)getpid();
   }
   return v;
}

static struct resource *
resource_by_token_locked(uint64_t token)
{
   struct resource *res = resources;
   while (res && (!token || res->token != token))
      res = res->next;
   return res;
}

int
gpu_export(struct gpu_ctx *ctx, struct virtgpu_qnx_export *args)
{
   uint64_t token = 0;
   for (;;) {
      pthread_mutex_lock(&g.lock);
      const struct blob *b = blob_get(ctx, args->handle);
      if (b && !b->res->token && token && !resource_by_token_locked(token))
         b->res->token = token;
      if (b)
         args->token = b->res->token;
      pthread_mutex_unlock(&g.lock);
      if (!b)
         return EINVAL;
      if (args->token)
         return 0;
      token = random64(); /* asks another process: not with the lock */
   }
}

int
gpu_bind(struct gpu_ctx *ctx, const struct virtgpu_qnx_bound *args)
{
   pthread_mutex_lock(&g.lock);
   struct resource *res = resource_by_token_locked(args->token);
   int ret = 0;
   if (ctx->initialized || ctx->id || ctx->bound || ctx->dead)
      ret = EBUSY;
   else if (!res)
      ret = ENOENT;
   else {
      res->refs++;
      ctx->bound = res;
   }
   pthread_mutex_unlock(&g.lock);
   log_dbg("open of pid %d: bound to %" PRIx64 ": %s", ctx->pid, args->token,
           ret ? strerror(ret) : "ok");
   return ret;
}

int
gpu_bound(struct gpu_ctx *ctx, struct virtgpu_qnx_bound *args)
{
   pthread_mutex_lock(&g.lock);
   const struct resource *res = ctx->bound;
   if (res)
      *args = (struct virtgpu_qnx_bound){
         .token = res->token,
         .size = res->size,
         .res_id = res->res_id,
         .blob_flags = res->blob_flags,
         .modifier = res->modifier,
      };
   pthread_mutex_unlock(&g.lock);
   return res ? 0 : EINVAL;
}

int
gpu_import(struct gpu_ctx *ctx, struct virtgpu_qnx_import *args)
{
   struct req *attach = req_alloc(sizeof(struct virtio_gpu_ctx_resource),
                                  sizeof(struct virtio_gpu_ctrl_hdr));
   if (!attach)
      return ENOMEM;

   pthread_mutex_lock(&g.lock);
   int ret;
   struct resource *res;
   for (;;) {
      ret = wait_room_locked(1);
      res = resource_by_token_locked(args->token);
      /* A blob of this context being closed would detach what is attached
       * here.
       */
      if (ret || !res || !res->closing)
         break;
      wait_locked();
   }
   /* Nothing releases the lock from here on. */
   if (!ret && !res)
      ret = ENOENT;
   if (!ret && (!ctx->initialized || ctx->dead))
      ret = EINVAL;

   uint32_t handle = 0;
   /* A blob of it the context has already. */
   for (uint32_t i = 0; !ret && !handle && i < ctx->blob_count; i++) {
      if (ctx->blobs[i].used && ctx->blobs[i].res == res)
         handle = i + 1;
   }
   if (!ret && !handle) {
      struct blob *b = blob_alloc_locked(ctx, &handle);
      if (!b) {
         ret = ENOMEM;
      } else {
         *b = (struct blob){
            .used = true,
            .res = res,
            .res_id = res->res_id,
            .blob_mem = res->blob_mem,
            .blob_flags = res->blob_flags,
            .size = res->size,
            .shm_fd = -1,
         };
         res->refs++;
         *(struct virtio_gpu_ctx_resource *)req_cmd(attach) =
            (struct virtio_gpu_ctx_resource){
               .hdr = {.type = VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE,
                       .ctx_id = ctx->id},
               .resource_id = res->res_id,
            };
         send_locked(attach, VIRTIO_GPU_RESP_OK_NODATA);
         attach = NULL;
      }
   }
   if (!ret) {
      args->handle = handle;
      args->res_id = res->res_id;
      args->blob_flags = res->blob_flags;
      args->size = res->size;
   }
   pthread_mutex_unlock(&g.lock);
   req_free(attach);
   log_dbg("ctx %u: import of %" PRIx64 ": %s", ctx->id, args->token,
           ret ? strerror(ret) : "ok");
   return ret;
}

int
gpu_map(struct gpu_ctx *ctx, struct virtgpu_qnx_map *args)
{
   const struct vpci_shm_region *shm =
      &g.pci.shm[VIRTIO_GPU_SHM_ID_HOST_VISIBLE];

   pthread_mutex_lock(&g.lock);
   int ret = 0;
   struct blob *b = blob_get(ctx, args->handle);
   if (!b || !(b->blob_flags & VIRTGPU_QNX_BLOB_FLAG_USE_MAPPABLE))
      ret = EINVAL;
   else if (!shm->present)
      ret = ENOTSUP;

   if (ret) {
      pthread_mutex_unlock(&g.lock);
      return ret;
   }

   /* Keep the resource while the device maps it: the blob can be closed
    * meanwhile.
    */
   struct resource *res = b->res;
   res->refs++;
   while (res->mapping)
      wait_locked();
   if (!res->mapped) {
      res->mapping = true;
      uint64_t off = 0;
      struct req *r = NULL;
      if (!bar_alloc_locked(res->size, &off)) {
         log_err_counted("host visible region exhausted (blob of %" PRIu64
                         " bytes of context %u)",
                         res->size, ctx->id);
         ret = ENOMEM;
      } else {
         r = req_alloc(sizeof(struct virtio_gpu_resource_map_blob),
                       sizeof(struct virtio_gpu_resp_map_info));
         if (!r) {
            ret = ENOMEM;
         } else {
            struct virtio_gpu_resource_map_blob *cmd = req_cmd(r);
            cmd->hdr.type = VIRTIO_GPU_CMD_RESOURCE_MAP_BLOB;
            cmd->hdr.ctx_id = ctx->id;
            cmd->resource_id = res->res_id;
            cmd->offset = off;
            ret = exec_locked(r, VIRTIO_GPU_RESP_OK_MAP_INFO);
         }
         if (ret) {
            bar_free_locked(off, res->size);
         } else {
            const struct virtio_gpu_resp_map_info *info = req_resp(r);
            res->mapped = true;
            res->bar_off = off;
            res->map_info = info->map_info & VIRTIO_GPU_MAP_CACHE_MASK;
            log_dbg("ctx %u: blob %u (res %u) mapped: offset 0x%" PRIx64
                    ", size 0x%" PRIx64 ", cache %u",
                    ctx->id, args->handle, res->res_id, off, res->size,
                    res->map_info);
         }
      }
      req_free(r);
      res->mapping = false;
      pthread_cond_broadcast(&g.cond);
   }

   b = blob_get(ctx, args->handle);
   if (!ret && (!b || b->res != res))
      ret = EINVAL; /* closed meanwhile */

   if (!ret && b->shm_fd < 0) {
      /* A revocable shared memory object over the blob's pages of the
       * region, which the client can map but the server can take back.
       */
      int fd = shm_open(SHM_ANON, O_RDWR | O_CREAT, 0600);
      if (fd < 0) {
         ret = errno;
         log_err_counted("shm_open: %s", strerror(ret));
      } else if (shm_ctl(fd, SHMCTL_PHYS | SHMCTL_REVOCABLE,
                         shm->phys + res->bar_off, b->size) == -1) {
         ret = errno;
         log_err_counted("shm_ctl: %s", strerror(ret));
         close(fd);
      } else {
         b->shm_fd = fd;
      }
   }

   if (!ret) {
      shm_handle_t handle;
      if (shm_create_handle(b->shm_fd, ctx->pid, O_RDWR, &handle, 0) == -1) {
         ret = errno;
         log_err_counted("shm_create_handle: %s", strerror(ret));
      } else {
         args->shm_handle = handle;
         args->size = b->size;
         args->map_info = res->map_info;
      }
   }
   resource_unref_locked(res);
   pthread_mutex_unlock(&g.lock);
   return ret;
}

/* ----- syncs ------------------------------------------------------------ */

static struct sync *
sync_get(struct gpu_ctx *ctx, uint32_t handle)
{
   if (!handle || handle > ctx->sync_count || !ctx->syncs[handle - 1].used)
      return NULL;
   return &ctx->syncs[handle - 1];
}

int
gpu_sync_create(struct gpu_ctx *ctx, struct virtgpu_qnx_sync_create *args)
{
   pthread_mutex_lock(&g.lock);
   uint32_t slot = 0;
   while (slot < ctx->sync_count && ctx->syncs[slot].used)
      slot++;
   int ret = 0;
   if (slot == ctx->sync_count) {
      const uint32_t count = ctx->sync_count ? ctx->sync_count * 2 : 64;
      struct sync *syncs = realloc(ctx->syncs, count * sizeof(*syncs));
      if (!syncs) {
         ret = ENOMEM;
      } else {
         memset(syncs + ctx->sync_count, 0,
                (count - ctx->sync_count) * sizeof(*syncs));
         ctx->syncs = syncs;
         ctx->sync_count = count;
      }
   }
   if (!ret) {
      struct sync *s = &ctx->syncs[slot];
      s->used = true;
      s->value = args->initial_value;
      s->pending_count = 0;
      args->handle = slot + 1;
   }
   pthread_mutex_unlock(&g.lock);
   return ret;
}

int
gpu_sync_destroy(struct gpu_ctx *ctx, uint32_t handle)
{
   pthread_mutex_lock(&g.lock);
   struct sync *s = sync_get(ctx, handle);
   if (s) {
      s->used = false;
      s->pending_count = 0;
      pthread_cond_broadcast(&g.cond); /* waits for it fail */
   }
   pthread_mutex_unlock(&g.lock);
   return s ? 0 : EINVAL;
}

int
gpu_sync_read(struct gpu_ctx *ctx, struct virtgpu_qnx_sync_point *point)
{
   pthread_mutex_lock(&g.lock);
   const struct sync *s = sync_get(ctx, point->handle);
   if (s)
      point->value = s->value;
   pthread_mutex_unlock(&g.lock);
   return s ? 0 : EINVAL;
}

int
gpu_sync_write(struct gpu_ctx *ctx, const struct virtgpu_qnx_sync_point *point)
{
   pthread_mutex_lock(&g.lock);
   struct sync *s = sync_get(ctx, point->handle);
   if (s) {
      s->value = point->value;
      pthread_cond_broadcast(&g.cond);
   }
   pthread_mutex_unlock(&g.lock);
   return s ? 0 : EINVAL;
}

int
gpu_sync_reset(struct gpu_ctx *ctx, uint32_t handle)
{
   pthread_mutex_lock(&g.lock);
   struct sync *s = sync_get(ctx, handle);
   if (s) {
      s->value = 0;
      s->pending_count = 0;
   }
   pthread_mutex_unlock(&g.lock);
   return s ? 0 : EINVAL;
}

/* Advances the syncs that wait for the fence.  Those of other fences stay,
 * even of earlier ones on the same ring: each has a completion of its own,
 * and one that failed completes before the work ahead of it is done.
 */
static void
fence_signal_locked(struct gpu_ctx *ctx, uint64_t fence_id)
{
   for (uint32_t i = 0; i < ctx->sync_count; i++) {
      struct sync *s = &ctx->syncs[i];
      if (!s->used)
         continue;
      uint32_t kept = 0;
      for (uint32_t j = 0; j < s->pending_count; j++) {
         const struct pending_signal p = s->pending[j];
         if (p.fence_id != fence_id)
            s->pending[kept++] = p;
         else if (p.point > s->value)
            s->value = p.point;
      }
      s->pending_count = kept;
   }
}

static int
sync_add_pending_locked(struct sync *s, const struct pending_signal *p)
{
   if (s->pending_count == s->pending_cap) {
      const uint32_t cap = s->pending_cap ? s->pending_cap * 2 : 8;
      struct pending_signal *pending =
         realloc(s->pending, cap * sizeof(*pending));
      if (!pending)
         return ENOMEM;
      s->pending = pending;
      s->pending_cap = cap;
   }
   s->pending[s->pending_count++] = *p;
   return 0;
}

int
gpu_execbuffer(struct gpu_ctx *ctx, const struct virtgpu_qnx_execbuffer *args,
               const struct virtgpu_qnx_sync_point *points, gpu_read_fn read,
               void *cookie)
{
   if (!cmd_size_ok(ctx, args->cmd_size))
      return E2BIG;
   struct req *r = req_alloc(sizeof(struct virtio_gpu_cmd_submit) +
                                args->cmd_size,
                             sizeof(struct virtio_gpu_ctrl_hdr));
   if (!r)
      return ENOMEM;
   int ret = read_commands(r, sizeof(struct virtio_gpu_cmd_submit),
                           args->cmd_size, read, cookie);
   if (ret) {
      req_free(r);
      return ret;
   }

   pthread_mutex_lock(&g.lock);
   /* Nothing releases the lock after this, so that fences enter the queue in
    * the order of their ids, and the syncs stay.  The last places in the
    * queue are for commands the device answers without waiting for the GPU:
    * work of one client doesn't keep others from maps, flips, or cleanup.
    */
   ret = wait_room_locked(1 + g.ctrlq.size / REQ_DESCS / 8);
   if (!ret && (!ctx->initialized || ctx->dead ||
                args->ring_idx >= ctx->num_rings))
      ret = EINVAL;
   for (uint32_t i = 0; !ret && i < args->sync_count; i++) {
      if (!sync_get(ctx, points[i].handle))
         ret = EINVAL;
   }

   const uint64_t fence_id = g.next_fence_id++;
   struct virtio_gpu_cmd_submit *cmd = req_cmd(r);
   cmd->hdr = (struct virtio_gpu_ctrl_hdr){
      .type = VIRTIO_GPU_CMD_SUBMIT_3D,
      .flags = VIRTIO_GPU_FLAG_FENCE | VIRTIO_GPU_FLAG_INFO_RING_IDX,
      .fence_id = fence_id,
      .ctx_id = ctx->id,
      .ring_idx = (uint8_t)args->ring_idx,
   };
   cmd->size = args->cmd_size;

   uint32_t added = 0;
   while (!ret && added < args->sync_count) {
      const struct pending_signal p = {
         .fence_id = fence_id,
         .point = points[added].value,
      };
      ret = sync_add_pending_locked(sync_get(ctx, points[added].handle), &p);
      if (!ret)
         added++;
   }
   if (ret) {
      /* Take back the signals, the last of each sync. */
      while (added > 0)
         sync_get(ctx, points[--added].handle)->pending_count--;
      pthread_mutex_unlock(&g.lock);
      req_free(r);
      return ret;
   }

   r->fenced = true;
   r->ctx = ctx;
   r->ring = (uint8_t)args->ring_idx;
   r->fence_id = fence_id;
   ctx->refs++;
   queue_locked(r);
   pthread_mutex_unlock(&g.lock);
   return 0;
}

/* ----- waits of clients ------------------------------------------------- */

/* Whether a wait is over, with what it returns in ret (0 so far). */
typedef bool (*wait_over_fn)(const void *arg, int *ret);

/* Whether the client of the request was signalled or killed.  The pulse
 * that tells so comes once, perhaps before the request's thread is
 * in g.waiters (gpu_cancel_wait()).
 */
static bool
unblock_requested(rcvid_t rcvid)
{
   struct _msg_info info;
   return MsgInfo(rcvid, &info) != -1 && (info.flags & _NTO_MI_UNBLOCK_REQ);
}

/* Takes completions that the interrupt thread hasn't come to yet, before a
 * wait says it timed out.  (A legacy interrupt's thread has to find them
 * itself, to see whether the line is stuck.)
 */
static void
late_look_locked(void)
{
   if (g.pci.msix)
      drain_locked();
}

/* Sleeps until over(arg), the timeout (relative; UINT64_MAX: none), or
 * until the client is unblocked or cancels the wait.  Returns what over
 * says, ETIMEDOUT, or EINTR, or EAGAIN if there are too many waits.
 */
static int
wait_until_locked(struct gpu_waiter *waiter, uint64_t timeout_ns,
                  wait_over_fn over, const void *arg)
{
   struct gpu_ctx *ctx = waiter->ctx;
   int ret = 0;

   if (over(arg, &ret))
      return ret;
   if (!timeout_ns) {
      late_look_locked();
      return over(arg, &ret) ? ret : ETIMEDOUT;
   }

   if (g.waiter_count >= GPU_MAX_WAITERS ||
       (ctx && ctx->waiters >= GPU_MAX_CTX_WAITERS)) {
      log_err_counted("refusing a wait: %u already, %u of context %u",
                      g.waiter_count, ctx ? ctx->waiters : 0,
                      ctx ? ctx->id : 0);
      return EAGAIN;
   }

   /* Centuries count as forever, rather than overflow. */
   const bool forever = timeout_ns > UINT64_MAX / 4;
   struct timespec deadline = {0};
   if (!forever) {
      clock_gettime(CLOCK_MONOTONIC, &deadline);
      const uint64_t ns = (uint64_t)deadline.tv_nsec + timeout_ns;
      deadline.tv_sec += ns / 1000000000u;
      deadline.tv_nsec = ns % 1000000000u;
   }

   if (ctx) {
      ctx->refs++;
      ctx->waiters++;
   }
   g.waiter_count++;
   waiter->next = g.waiters;
   g.waiters = waiter;
   waiter->cancelled = unblock_requested(waiter->rcvid);

   bool timed_out = false;
   while (!over(arg, &ret)) {
      if (waiter->cancelled) {
         ret = EINTR;
         break;
      }
      if (timed_out) {
         ret = ETIMEDOUT;
         break;
      }
      if (forever) {
         wait_locked();
         continue;
      }
      const int err = pthread_cond_timedwait(&g.cond, &g.lock, &deadline);
      if (err == ETIMEDOUT) {
         late_look_locked();
         timed_out = true;
      } else if (err && err != EINTR) {
         ret = err;
         break;
      }
   }

   for (struct gpu_waiter **w = &g.waiters; *w; w = &(*w)->next) {
      if (*w == waiter) {
         *w = waiter->next;
         break;
      }
   }
   g.waiter_count--;
   if (ctx) {
      ctx->waiters--;
      ctx_unref_locked(ctx);
   }
   return ret;
}

struct sync_wait {
   struct gpu_ctx *ctx;
   const struct virtgpu_qnx_wait *args;
   const struct virtgpu_qnx_sync_point *points;
};

static bool
syncs_reached(const void *arg, int *ret)
{
   const struct sync_wait *w = arg;
   if (w->ctx->dead) {
      *ret = EBADF;
      return true;
   }
   uint32_t reached = 0;
   for (uint32_t i = 0; i < w->args->sync_count; i++) {
      const struct sync *s = sync_get(w->ctx, w->points[i].handle);
      if (!s) {
         *ret = EINVAL;
         return true;
      }
      if (s->value >= w->points[i].value)
         reached++;
   }
   if (w->args->wait_any ? (reached > 0 || !w->args->sync_count)
                         : reached == w->args->sync_count)
      return true;
   if (g.lost)
      *ret = EIO;
   return g.lost;
}

int
gpu_wait(struct gpu_ctx *ctx, const struct virtgpu_qnx_wait *args,
         const struct virtgpu_qnx_sync_point *points,
         struct gpu_waiter *waiter)
{
   const struct sync_wait wait = {ctx, args, points};

   pthread_mutex_lock(&g.lock);
   waiter->ctx = ctx;
   const int ret =
      wait_until_locked(waiter, args->timeout_ns, syncs_reached, &wait);
   pthread_mutex_unlock(&g.lock);
   return ret;
}

bool
gpu_cancel_wait(rcvid_t rcvid)
{
   bool found = false;
   pthread_mutex_lock(&g.lock);
   for (struct gpu_waiter *w = g.waiters; w; w = w->next) {
      if (w->rcvid == rcvid) {
         w->cancelled = true;
         found = true;
      }
   }
   if (found)
      pthread_cond_broadcast(&g.cond);
   pthread_mutex_unlock(&g.lock);
   return found;
}

/* ----- displays --------------------------------------------------------- */

static void
scanout_lock_locked(struct scanout *s)
{
   while (s->switching)
      wait_locked();
   s->switching = true;
}

static void
scanout_unlock_locked(struct scanout *s)
{
   s->switching = false;
   s->next_res_id = 0;
   pthread_cond_broadcast(&g.cond);
}

/* Turns scanout i off, whose lock the caller has; flips waiting for it are
 * done.
 */
static void
scanout_disable_locked(uint32_t i)
{
   struct scanout *s = &g.scanouts[i];
   if (s->res_id) {
      const struct virtio_gpu_set_scanout_blob cmd = {
         .hdr = {.type = VIRTIO_GPU_CMD_SET_SCANOUT_BLOB},
         .scanout_id = i,
         .resource_id = 0,
      };
      /* before whatever destroys the resource, which is what matters */
      send_simple_locked(&cmd, sizeof(cmd));
   }
   s->owner = NULL;
   s->res_id = 0;
   s->drawn_seq = s->flip_seq;
   pthread_cond_broadcast(&g.cond);
}

static int
get_edid_locked(uint32_t scanout, struct virtio_gpu_resp_edid *out)
{
   struct req *r = req_alloc(sizeof(struct virtio_gpu_get_edid),
                             sizeof(struct virtio_gpu_resp_edid));
   if (!r)
      return ENOMEM;
   struct virtio_gpu_get_edid *cmd = req_cmd(r);
   cmd->hdr.type = VIRTIO_GPU_CMD_GET_EDID;
   cmd->scanout = scanout;
   const int ret = exec_locked(r, VIRTIO_GPU_RESP_OK_EDID);
   if (!ret)
      memcpy(out, req_resp(r), sizeof(*out));
   req_free(r);
   return ret;
}

/* What the host shows from a scanout without copying; nothing, if it
 * doesn't say.
 */
static void
get_scanout_formats_locked(uint32_t scanout,
                           struct virtgpu_qnx_scanout_formats *out)
{
   out->count = 0;
   struct req *r =
      req_alloc(sizeof(struct virtio_gpu_cmd_qemu_get_scanout_formats),
                sizeof(struct virtio_gpu_resp_qemu_scanout_formats));
   if (!r)
      return;
   struct virtio_gpu_cmd_qemu_get_scanout_formats *cmd = req_cmd(r);
   cmd->hdr.type = VIRTIO_GPU_CMD_QEMU_GET_SCANOUT_FORMATS;
   cmd->scanout = scanout;
   if (!exec_locked(r, VIRTIO_GPU_RESP_OK_QEMU_SCANOUT_FORMATS)) {
      const struct virtio_gpu_resp_qemu_scanout_formats *resp = req_resp(r);
      uint32_t count = resp->count;
      if (count > VIRTGPU_QNX_MAX_SCANOUT_FORMATS)
         count = VIRTGPU_QNX_MAX_SCANOUT_FORMATS;
      for (uint32_t i = 0; i < count; i++) {
         out->formats[i].fourcc = resp->formats[i].fourcc;
         out->formats[i].modifier = resp->formats[i].modifier;
      }
      out->count = count;
   }
   req_free(r);
}

/* Everything the device says of its displays. */
struct displays {
   struct virtgpu_qnx_display_info info;
   struct virtgpu_qnx_scanout_formats formats[VIRTGPU_QNX_MAX_SCANOUTS];
};

/* Asks the device about display i. */
static void
query_display_locked(uint32_t i, const struct virtio_gpu_display_one *mode,
                     struct displays *out)
{
   struct virtgpu_qnx_display *d = &out->info.displays[i];
   d->flags = VIRTGPU_QNX_DISPLAY_ENABLED;
   d->width = mode->r.width;
   d->height = mode->r.height;

   struct virtio_gpu_resp_edid edid;
   if (has_feature(VIRTIO_GPU_F_EDID) && !get_edid_locked(i, &edid)) {
      const size_t size = edid.size < sizeof(edid.edid) ? edid.size
                                                        : sizeof(edid.edid);
      if (!edid_parse(edid.edid, size, d))
         log_err_counted("display %u: invalid EDID", i);
   }
   /* The device's idea of the mode wins over the EDID's. */
   if (!d->mode_count || d->modes[0].width != d->width ||
       d->modes[0].height != d->height) {
      if (d->mode_count == VIRTGPU_QNX_MAX_MODES)
         d->mode_count--;
      memmove(&d->modes[1], &d->modes[0], d->mode_count * sizeof(d->modes[0]));
      d->modes[0] = (struct virtgpu_qnx_mode){
         .width = d->width,
         .height = d->height,
         .refresh_mhz = d->refresh_mhz,
      };
      d->mode_count++;
      for (uint32_t m = 1; m < d->mode_count; m++)
         d->modes[m].flags &= ~VIRTGPU_QNX_MODE_PREFERRED;
   }
   d->modes[0].flags |= VIRTGPU_QNX_MODE_PREFERRED;
   d->refresh_mhz = d->modes[0].refresh_mhz;

   if (has_feature(VIRTIO_GPU_F_QEMU_SCANOUT_FORMATS))
      get_scanout_formats_locked(i, &out->formats[i]);
}

/* Brings the cache of what the device says of its displays up to date,
 * asking it only after a change.
 */
static int
refresh_displays_locked(void)
{
   const uint32_t generation = g.display_generation;
   if (g.display_cache_generation == generation)
      return 0;

   /* The cache changes all at once, when the device has answered
    * everything: the lock is released meanwhile.
    */
   struct displays *now = calloc(1, sizeof(*now));
   struct req *r = req_alloc(sizeof(struct virtio_gpu_ctrl_hdr),
                             sizeof(struct virtio_gpu_resp_display_info));
   int ret = now && r ? 0 : ENOMEM;
   if (!ret) {
      ((struct virtio_gpu_ctrl_hdr *)req_cmd(r))->type =
         VIRTIO_GPU_CMD_GET_DISPLAY_INFO;
      ret = exec_locked(r, VIRTIO_GPU_RESP_OK_DISPLAY_INFO);
   }
   if (!ret) {
      const struct virtio_gpu_resp_display_info *di = req_resp(r);
      now->info.count = g.scanout_count;
      now->info.generation = generation;
      for (uint32_t i = 0; i < g.scanout_count; i++) {
         if (di->pmodes[i].enabled)
            query_display_locked(i, &di->pmodes[i], now);
      }
      g.display_cache = now->info;
      memcpy(g.scanout_formats, now->formats, sizeof(g.scanout_formats));
      g.display_cache_generation = generation;
   }
   req_free(r);
   free(now);
   return ret;
}

int
gpu_scanout_formats(struct virtgpu_qnx_scanout_formats *args)
{
   const uint32_t scanout = args->scanout;
   if (scanout >= g.scanout_count)
      return EINVAL;
   pthread_mutex_lock(&g.lock);
   const int ret = refresh_displays_locked();
   if (!ret) {
      *args = g.scanout_formats[scanout];
      args->scanout = scanout;
   }
   pthread_mutex_unlock(&g.lock);
   return ret;
}

int
gpu_display_info(struct virtgpu_qnx_display_info *info)
{
   pthread_mutex_lock(&g.lock);
   const int ret = refresh_displays_locked();
   if (!ret)
      *info = g.display_cache;
   pthread_mutex_unlock(&g.lock);
   return ret;
}

int
gpu_get_edid(struct virtgpu_qnx_get_edid *args)
{
   if (!has_feature(VIRTIO_GPU_F_EDID))
      return ENOTSUP;
   if (args->scanout >= g.scanout_count)
      return EINVAL;

   struct virtio_gpu_resp_edid edid;
   pthread_mutex_lock(&g.lock);
   const int ret = get_edid_locked(args->scanout, &edid);
   pthread_mutex_unlock(&g.lock);
   if (ret)
      return ret;
   args->size = edid.size < sizeof(args->edid) ? edid.size : sizeof(args->edid);
   memcpy(args->edid, edid.edid, args->size);
   return 0;
}

static bool
display_changed(const void *arg, int *ret)
{
   const uint32_t *generation = arg;
   return g.display_generation != *generation;
}

int
gpu_wait_display(const struct virtgpu_qnx_wait_display *args,
                 struct gpu_waiter *waiter)
{
   pthread_mutex_lock(&g.lock);
   const int ret = wait_until_locked(waiter, args->timeout_ns,
                                     display_changed, &args->generation);
   pthread_mutex_unlock(&g.lock);
   return ret;
}

/* The blob a flip shows, if the flip can show it. */
static int
flip_blob_locked(struct gpu_ctx *ctx, const struct virtgpu_qnx_flip *args,
                 struct blob **out)
{
   struct blob *b = blob_get(ctx, args->handle);
   if (!b || ctx->dead)
      return EINVAL;
   if (args->modifier != b->res->modifier &&
       !has_feature(VIRTIO_GPU_F_QEMU_SCANOUT_FORMATS))
      return ENOTSUP; /* the device knows no layout but linear */
   if ((uint64_t)args->offset + (uint64_t)args->stride * (args->height - 1) +
          (uint64_t)args->width * 4 > b->size)
      return EINVAL;
   *out = b;
   return 0;
}

/* Shows the part of the resource on the scanout, which is the context's and
 * whose lock the caller has, and flushes it.
 */
static int
show_resource_locked(struct virtgpu_qnx_flip *args, uint32_t sx, uint32_t sy,
                     uint32_t sw, uint32_t sh, struct resource *res)
{
   struct scanout *s = &g.scanouts[args->scanout];

   /* A fenced flush, whose fence signals once the host has drawn it (where
    * the host can tell; at once elsewhere).
    */
   struct req *r = req_alloc(sizeof(struct virtio_gpu_resource_flush),
                             sizeof(struct virtio_gpu_ctrl_hdr));
   if (!r)
      return ENOMEM;

   /* The resource's layout, before the device shows it. */
   if (args->modifier != res->modifier) {
      const struct virtio_gpu_cmd_qemu_resource_modifier cmd = {
         .hdr = {.type = VIRTIO_GPU_CMD_QEMU_RESOURCE_MODIFIER},
         .resource_id = res->res_id,
         .modifier = args->modifier,
      };
      const int ret = send_simple_locked(&cmd, sizeof(cmd));
      if (ret) {
         req_free(r);
         return ret;
      }
      res->modifier = args->modifier;
   }

   /* Switch the scanout, if needed; once the device has, it no longer
    * reads what it showed before.
    */
   if (s->res_id != res->res_id || s->format != args->format ||
       s->width != args->width || s->height != args->height ||
       s->stride != args->stride || s->offset != args->offset ||
       s->modifier != args->modifier || s->src_x != sx || s->src_y != sy ||
       s->src_w != sw || s->src_h != sh) {
      const struct virtio_gpu_set_scanout_blob cmd = {
         .hdr = {.type = VIRTIO_GPU_CMD_SET_SCANOUT_BLOB},
         .r = {sx, sy, sw, sh},
         .scanout_id = args->scanout,
         .resource_id = res->res_id,
         .width = args->width,
         .height = args->height,
         .format = args->format,
         .strides = {args->stride},
         .offsets = {args->offset},
      };
      const int ret = exec_simple_locked(&cmd, sizeof(cmd));
      if (ret) {
         req_free(r);
         return ret;
      }
      s->res_id = res->res_id;
      s->format = args->format;
      s->width = args->width;
      s->height = args->height;
      s->stride = args->stride;
      s->offset = args->offset;
      s->modifier = args->modifier;
      s->src_x = sx;
      s->src_y = sy;
      s->src_w = sw;
      s->src_h = sh;
   }

   const int ret = wait_room_locked(1);
   if (ret) {
      req_free(r);
      return ret;
   }
   struct virtio_gpu_resource_flush *cmd = req_cmd(r);
   cmd->hdr.type = VIRTIO_GPU_CMD_RESOURCE_FLUSH;
   cmd->hdr.flags = VIRTIO_GPU_FLAG_FENCE;
   cmd->hdr.fence_id = g.next_fence_id++;
   cmd->r = (struct virtio_gpu_rect){sx, sy, sw, sh};
   cmd->resource_id = res->res_id;
   r->want = VIRTIO_GPU_RESP_OK_NODATA;
   r->flip = true;
   r->flip_scanout = (uint8_t)args->scanout;
   r->flip_seq = ++s->flip_seq;
   args->seq = r->flip_seq;
   queue_locked(r);
   return 0;
}

struct flip_wait {
   const struct scanout *s;
   struct gpu_ctx *ctx;
   uint64_t seq;
   uint32_t token;
};

static bool
flip_has_room(const void *arg, int *ret)
{
   const struct flip_wait *w = arg;
   if (w->s->owner != w->ctx || w->ctx->dead) {
      *ret = EBUSY;
      return true;
   }
   if (g.lost) {
      *ret = EIO;
      return true;
   }
   return !w->s->switching &&
          w->s->flip_seq - w->s->drawn_seq < MAX_FLIPS_PENDING;
}

/* Done once drawn, or when the context lost the scanout. */
static bool
flip_drawn(const void *arg, int *ret)
{
   const struct flip_wait *w = arg;
   if (w->s->drawn_seq >= w->seq || w->s->owner != w->ctx)
      return true;
   if (w->ctx->dead)
      *ret = EBADF;
   else if (g.lost)
      *ret = EIO;
   else if (ctx_token_cancelled_locked(w->ctx, w->token))
      *ret = EINTR;
   return *ret != 0;
}

int
gpu_flip(struct gpu_ctx *ctx, struct virtgpu_qnx_flip *args,
         const struct virtgpu_qnx_flip_rect *rect, struct gpu_waiter *waiter)
{
   if (args->scanout >= g.scanout_count || !args->width || !args->height)
      return EINVAL;
   /* the part shown (all of it, if no rectangle) */
   uint32_t sx = 0, sy = 0, sw = args->width, sh = args->height;
   if (rect) {
      sx = rect->src_x;
      sy = rect->src_y;
      sw = rect->src_w;
      sh = rect->src_h;
      if (!sw || !sh || sx > args->width || sy > args->height ||
          sw > args->width - sx || sh > args->height - sy)
         return EINVAL;
   }
   if (args->format != VIRTGPU_QNX_FORMAT_B8G8R8X8 &&
       args->format != VIRTGPU_QNX_FORMAT_R8G8B8X8)
      return EINVAL;
   if (args->stride < (uint64_t)args->width * 4 || (args->stride & 3))
      return EINVAL;

   pthread_mutex_lock(&g.lock);
   struct scanout *s = &g.scanouts[args->scanout];
   struct blob *b;
   int ret = flip_blob_locked(ctx, args, &b);
   if (!ret && s->owner && s->owner != ctx)
      ret = EBUSY;
   if (ret) {
      pthread_mutex_unlock(&g.lock);
      return ret;
   }
   s->owner = ctx;

   /* Keep a few flips at most waiting for the host, for hosts that do not
    * draw (or have no window).  The client may be unblocked meanwhile, and
    * may close the blob or the context from another thread.
    */
   const struct flip_wait wait = {.s = s, .ctx = ctx};
   waiter->ctx = ctx;
   ret = wait_until_locked(waiter, UINT64_MAX, flip_has_room, &wait);
   if (!ret)
      ret = flip_blob_locked(ctx, args, &b);
   if (ret) {
      pthread_mutex_unlock(&g.lock);
      return ret;
   }

   /* From here on the scanout is locked, and the resource stays, whatever
    * other threads do to the blob.
    */
   struct resource *res = b->res;
   res->refs++;
   scanout_lock_locked(s);
   s->next_res_id = res->res_id;
   ret = show_resource_locked(args, sx, sy, sw, sh, res);
   scanout_unlock_locked(s);
   resource_unref_locked(res);

   pthread_mutex_unlock(&g.lock);
   return ret;
}

void
gpu_cancel_flip_waits(struct gpu_ctx *ctx, uint32_t token)
{
   if (!token)
      return;
   pthread_mutex_lock(&g.lock);
   ctx->cancelled[ctx->cancelled_next++ % ARRAY_SIZE(ctx->cancelled)] = token;
   for (struct gpu_waiter *w = g.waiters; w; w = w->next) {
      if (w->ctx == ctx && w->token == token)
         w->cancelled = true;
   }
   pthread_cond_broadcast(&g.cond);
   pthread_mutex_unlock(&g.lock);
}

int
gpu_wait_flip(struct gpu_ctx *ctx, const struct virtgpu_qnx_wait_flip *args,
              struct gpu_waiter *waiter)
{
   if (args->scanout >= g.scanout_count)
      return EINVAL;

   const struct flip_wait wait = {
      .s = &g.scanouts[args->scanout],
      .ctx = ctx,
      .seq = args->seq,
      .token = args->token,
   };

   pthread_mutex_lock(&g.lock);
   waiter->ctx = ctx;
   waiter->token = args->token;
   const int ret =
      wait_until_locked(waiter, args->timeout_ns, flip_drawn, &wait);
   pthread_mutex_unlock(&g.lock);
   return ret;
}

int
gpu_release_scanout(struct gpu_ctx *ctx, uint32_t scanout)
{
   if (scanout >= g.scanout_count)
      return EINVAL;
   pthread_mutex_lock(&g.lock);
   int ret = 0;
   struct scanout *s = &g.scanouts[scanout];
   scanout_lock_locked(s);
   if (s->owner == ctx)
      scanout_disable_locked(scanout);
   else
      ret = EPERM;
   scanout_unlock_locked(s);
   pthread_mutex_unlock(&g.lock);
   return ret;
}
