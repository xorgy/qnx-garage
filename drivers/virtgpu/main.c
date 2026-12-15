/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * devg-virtgpu: a resource manager for virtio-gpu devices with 3D blob
 * resources and context initialization, as Venus (Vulkan) uses them, and
 * their scanouts.  See include/virtgpu_qnx.h for the interface.
 *
 *   devg-virtgpu [-d] [-v]... [-a alignment] [-i instance] [-p path]
 */

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/neutrino.h>
#include <sys/procmgr.h>
#include <sys/resource.h>
#include <unistd.h>

struct vgq_ocb;
#define IOFUNC_OCB_T struct vgq_ocb
#define RESMGR_OCB_T struct vgq_ocb
#define THREAD_POOL_PARAM_T dispatch_context_t
#include <sys/dispatch.h>
#include <sys/iofunc.h>

#include "gpu.h"
#include "log.h"

int log_verbosity;

struct vgq_ocb {
   iofunc_ocb_t base;
   struct gpu_ctx *ctx;
};

static IOFUNC_OCB_T *
ocb_calloc(resmgr_context_t *ctp, IOFUNC_ATTR_T *attr)
{
   (void)attr;
   struct vgq_ocb *ocb = calloc(1, sizeof(*ocb));
   if (!ocb)
      return NULL;
   ocb->ctx = gpu_ctx_create(ctp->info.pid);
   if (!ocb->ctx) {
      free(ocb);
      errno = ENOMEM;
      return NULL;
   }
   return ocb;
}

static void
ocb_free(IOFUNC_OCB_T *ocb)
{
   gpu_ctx_destroy(ocb->ctx);
   free(ocb);
}

/* Replies to a devctl with the concatenation of a and b. */
static int
reply(resmgr_context_t *ctp, const void *a, size_t alen, const void *b,
      size_t blen)
{
   struct _io_devctl_reply o;
   memset(&o, 0, sizeof(o));
   o.nbytes = alen + blen;

   iov_t iov[3];
   int parts = 0;
   SETIOV(&iov[parts++], &o, sizeof(o));
   if (alen)
      SETIOV(&iov[parts++], (void *)a, alen);
   if (blen)
      SETIOV(&iov[parts++], (void *)b, blen);
   MsgReplyv(ctp->rcvid, EOK, iov, parts);
   return _RESMGR_NOREPLY;
}

/* Reads bytes of the devctl's input data. */
static int
read_input(resmgr_context_t *ctp, io_devctl_t *msg, void *dst, size_t size,
           size_t offset)
{
   if (offset + size > msg->i.nbytes)
      return EINVAL;
   const ssize_t n = resmgr_msgread(ctp, dst, size, sizeof(msg->i) + offset);
   if (n < 0)
      return errno;
   return (size_t)n == size ? 0 : EINVAL;
}

struct input_cursor {
   resmgr_context_t *ctp;
   io_devctl_t *msg;
   size_t offset;
};

static int
read_commands(void *cookie, void *dst, size_t size, size_t offset)
{
   struct input_cursor *in = cookie;
   return read_input(in->ctp, in->msg, dst, size, in->offset + offset);
}

#define READ_ARGS(var)                                                       \
   do {                                                                      \
      const int r_ = read_input(ctp, msg, &(var), sizeof(var), 0);           \
      if (r_)                                                                \
         return r_;                                                          \
   } while (0)

/* Reads count sync points at offset into a heap array. */
static int
read_points(resmgr_context_t *ctp, io_devctl_t *msg, size_t offset,
            uint32_t count, struct virtgpu_qnx_sync_point **out)
{
   *out = NULL;
   if (!count)
      return 0;
   if (count > 4096) {
      log_err_counted("refusing %u sync points in a request", count);
      return E2BIG;
   }
   struct virtgpu_qnx_sync_point *points = malloc(count * sizeof(*points));
   if (!points)
      return ENOMEM;
   const int ret =
      read_input(ctp, msg, points, count * sizeof(*points), offset);
   if (ret) {
      free(points);
      return ret;
   }
   *out = points;
   return 0;
}

static int
io_devctl(resmgr_context_t *ctp, io_devctl_t *msg, RESMGR_OCB_T *ocb)
{
   int status = iofunc_devctl_default(ctp, msg, &ocb->base);
   if (status != _RESMGR_DEFAULT)
      return status;

   struct gpu_ctx *ctx = ocb->ctx;
   int ret;

   switch (msg->i.dcmd) {
   case DCMD_VIRTGPU_GET_INFO: {
      struct virtgpu_qnx_info info;
      gpu_get_info(&info);
      return reply(ctp, &info, sizeof(info), NULL, 0);
   }
   case DCMD_VIRTGPU_GET_CAPSET: {
      struct virtgpu_qnx_get_capset args;
      READ_ARGS(args);
      if (args.size > 65536)
         return EINVAL;
      void *data = calloc(1, args.size ? args.size : 1);
      if (!data)
         return ENOMEM;
      const int size = gpu_get_capset(args.id, args.version, data, args.size);
      if (size < 0) {
         free(data);
         return -size;
      }
      const uint32_t copied = args.size < (uint32_t)size ? args.size : size;
      args.size = size;
      ret = reply(ctp, &args, sizeof(args), data, copied);
      free(data);
      return ret;
   }
   case DCMD_VIRTGPU_CONTEXT_INIT: {
      struct virtgpu_qnx_context_init args;
      READ_ARGS(args);
      ret = gpu_ctx_init(ctx, &args);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_CREATE_BLOB: {
      struct virtgpu_qnx_create_blob args;
      READ_ARGS(args);
      struct input_cursor in = {ctp, msg, sizeof(args)};
      ret = gpu_create_blob(ctx, &args, read_commands, &in);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_CLOSE: {
      struct virtgpu_qnx_handle args;
      READ_ARGS(args);
      ret = gpu_close(ctx, args.handle);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_EXPORT: {
      struct virtgpu_qnx_export args;
      READ_ARGS(args);
      ret = gpu_export(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_IMPORT: {
      struct virtgpu_qnx_import args;
      READ_ARGS(args);
      ret = gpu_import(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_BIND: {
      struct virtgpu_qnx_bound args;
      READ_ARGS(args);
      ret = gpu_bind(ctx, &args);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_BOUND: {
      struct virtgpu_qnx_bound args;
      ret = gpu_bound(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_RESOURCE_INFO: {
      struct virtgpu_qnx_resource_info args;
      READ_ARGS(args);
      ret = gpu_resource_info(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_MAP: {
      struct virtgpu_qnx_map args;
      READ_ARGS(args);
      ret = gpu_map(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_SYNC_CREATE: {
      struct virtgpu_qnx_sync_create args;
      READ_ARGS(args);
      ret = gpu_sync_create(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_SYNC_DESTROY: {
      struct virtgpu_qnx_handle args;
      READ_ARGS(args);
      ret = gpu_sync_destroy(ctx, args.handle);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_SYNC_READ: {
      struct virtgpu_qnx_sync_point args;
      READ_ARGS(args);
      ret = gpu_sync_read(ctx, &args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_SYNC_WRITE: {
      struct virtgpu_qnx_sync_point args;
      READ_ARGS(args);
      ret = gpu_sync_write(ctx, &args);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_SYNC_RESET: {
      struct virtgpu_qnx_handle args;
      READ_ARGS(args);
      ret = gpu_sync_reset(ctx, args.handle);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_EXECBUFFER: {
      struct virtgpu_qnx_execbuffer args;
      READ_ARGS(args);
      struct virtgpu_qnx_sync_point *points;
      ret = read_points(ctp, msg, sizeof(args), args.sync_count, &points);
      if (ret)
         return ret;
      struct input_cursor in = {
         ctp, msg, sizeof(args) + args.sync_count * sizeof(*points)};
      ret = gpu_execbuffer(ctx, &args, points, read_commands, &in);
      free(points);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_WAIT: {
      struct virtgpu_qnx_wait args;
      READ_ARGS(args);
      struct virtgpu_qnx_sync_point *points;
      ret = read_points(ctp, msg, sizeof(args), args.sync_count, &points);
      if (ret)
         return ret;
      struct gpu_waiter waiter = {.rcvid = ctp->rcvid};
      ret = gpu_wait(ctx, &args, points, &waiter);
      free(points);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_DISPLAY_INFO: {
      struct virtgpu_qnx_display_info info;
      ret = gpu_display_info(&info);
      return ret ? ret : reply(ctp, &info, sizeof(info), NULL, 0);
   }
   case DCMD_VIRTGPU_GET_EDID: {
      struct virtgpu_qnx_get_edid args;
      if (read_input(ctp, msg, &args.scanout, sizeof(args.scanout), 0))
         return EINVAL;
      ret = gpu_get_edid(&args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_WAIT_DISPLAY: {
      struct virtgpu_qnx_wait_display args;
      READ_ARGS(args);
      struct gpu_waiter waiter = {.rcvid = ctp->rcvid};
      ret = gpu_wait_display(&args, &waiter);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_FLIP: {
      struct virtgpu_qnx_flip args;
      READ_ARGS(args);
      struct gpu_waiter waiter = {.rcvid = ctp->rcvid};
      ret = gpu_flip(ctx, &args, NULL, &waiter);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_FLIP_RECT: {
      struct virtgpu_qnx_flip_rect args;
      READ_ARGS(args);
      struct gpu_waiter waiter = {.rcvid = ctp->rcvid};
      ret = gpu_flip(ctx, &args.flip, &args, &waiter);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_WAIT_FLIP: {
      struct virtgpu_qnx_wait_flip args;
      READ_ARGS(args);
      struct gpu_waiter waiter = {.rcvid = ctp->rcvid};
      ret = gpu_wait_flip(ctx, &args, &waiter);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_SCANOUT_FORMATS: {
      struct virtgpu_qnx_scanout_formats args;
      READ_ARGS(args);
      ret = gpu_scanout_formats(&args);
      return ret ? ret : reply(ctp, &args, sizeof(args), NULL, 0);
   }
   case DCMD_VIRTGPU_CANCEL_WAIT: {
      struct virtgpu_qnx_handle args;
      READ_ARGS(args);
      gpu_cancel_flip_waits(ctx, args.handle);
      return reply(ctp, NULL, 0, NULL, 0);
   }
   case DCMD_VIRTGPU_RELEASE_SCANOUT: {
      struct virtgpu_qnx_handle args;
      READ_ARGS(args);
      ret = gpu_release_scanout(ctx, args.handle);
      return ret ? ret : reply(ctp, NULL, 0, NULL, 0);
   }
   default:
      return ENOTTY;
   }
}

/* A client blocked in a wait (DCMD_VIRTGPU_WAIT, _WAIT_FLIP,
 * _WAIT_DISPLAY, or a flip waiting for room) was signalled or killed.
 */
static int
io_unblock(resmgr_context_t *ctp, io_pulse_t *msg, RESMGR_OCB_T *ocb)
{
   if (gpu_cancel_wait(ctp->rcvid))
      return _RESMGR_NOREPLY; /* the waiting thread replies EINTR */
   return iofunc_unblock_default(ctp, msg, &ocb->base);
}

/* The signals that end the driver, which a thread waits for (blocked in all
 * of them).
 */
static sigset_t end_signals;

/* Ends the driver in order: the device writes its answers to memory of this
 * process, some only when the GPU or the display is done, and must not
 * once the system gives that memory to someone else.
 */
static void *
end_thread(void *arg)
{
   int sig, ret;
   while ((ret = sigwait(&end_signals, &sig)) == EINTR)
      ;
   if (ret) {
      log_err("sigwait: %s; only SIGKILL ends this", strerror(ret));
      return NULL;
   }
   log_info("signal %d: resetting the device", sig);
   gpu_stop();
   _exit(EXIT_SUCCESS);
}

/* Before the other threads start, which inherit the mask. */
static void
handle_end_signals(void)
{
   static const int signals[] = {SIGTERM, SIGINT, SIGHUP};
   bool any = false;
   sigemptyset(&end_signals);
   for (unsigned i = 0; i < sizeof(signals) / sizeof(signals[0]); i++) {
      /* nohup and the like start it with some ignored, and they stay so. */
      struct sigaction sa;
      if (!sigaction(signals[i], NULL, &sa) && sa.sa_handler != SIG_IGN) {
         sigaddset(&end_signals, signals[i]);
         any = true;
      }
   }
   if (!any)
      return;
   pthread_sigmask(SIG_BLOCK, &end_signals, NULL);

   pthread_t thread;
   const int ret = pthread_create(&thread, NULL, end_thread, NULL);
   if (ret) {
      log_err("pthread_create: %s", strerror(ret));
      pthread_sigmask(SIG_UNBLOCK, &end_signals, NULL);
   } else {
      pthread_detach(thread);
   }
}

/* Each blob a client has mapped takes a file descriptor here, and the
 * default limit is about a thousand.
 */
static void
raise_fd_limit(void)
{
   struct rlimit rl;
   if (getrlimit(RLIMIT_NOFILE, &rl) == -1) {
      log_err("getrlimit: %s", strerror(errno));
      return;
   }
   for (rlim_t want = 65536; want > rl.rlim_cur; want /= 2) {
      const struct rlimit to = {
         .rlim_cur = want,
         .rlim_max = want > rl.rlim_max ? want : rl.rlim_max,
      };
      if (!setrlimit(RLIMIT_NOFILE, &to)) {
         rl = to;
         break;
      }
   }
   log_info("at most %llu file descriptors",
            (unsigned long long)rl.rlim_cur);
}

static void
usage(const char *argv0)
{
   fprintf(stderr,
           "usage: %s [-d] [-v]... [-a alignment] [-i instance] [-p path]\n"
           "  -d           run in the background once the device is up\n"
           "  -v           log more (twice: every device command)\n"
           "  -a bytes     align blobs to this, a power of two, unless the\n"
           "               device says what it needs (default 65536: enough\n"
           "               for hosts with 4, 16, or 64 KiB pages)\n"
           "  -i instance  use the instance'th virtio-gpu (default 0)\n"
           "  -p path      register this path (default %s)\n",
           argv0, VIRTGPU_QNX_PATH);
}

int
main(int argc, char **argv)
{
   unsigned instance = 0;
   const char *path = VIRTGPU_QNX_PATH;
   bool daemonize = false;
   unsigned long alignment = 65536;

   int opt;
   while ((opt = getopt(argc, argv, "dva:i:p:")) != -1) {
      switch (opt) {
      case 'a':
         alignment = strtoul(optarg, NULL, 0);
         if (!alignment || (alignment & (alignment - 1)) ||
             alignment > (1ul << 30)) {
            log_err("-a needs a power of two");
            return 2;
         }
         break;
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
      default:
         usage(argv[0]);
         return 2;
      }
   }

#if defined(__x86_64__)
   /* libpci accesses the configuration space with port I/O from this
    * thread.
    */
   if (ThreadCtl(_NTO_TCTL_IO, 0) == -1) {
      log_err("ThreadCtl(_NTO_TCTL_IO): %s (run as root)", strerror(errno));
      return 1;
   }
#endif

   /* libpci loads capability modules (MSI-X) from PCI_CAP_MODULE_DIR,
    * default /lib/dll/pci; mkqnximage images keep them in /proc/boot and
    * set the variable only for the drivers they start.
    */
   if (!getenv("PCI_CAP_MODULE_DIR") && access("/lib/dll/pci", F_OK) &&
       !access("/proc/boot/pci_cap-0x11.so", F_OK))
      setenv("PCI_CAP_MODULE_DIR", "/proc/boot", 0);

   raise_fd_limit();
   handle_end_signals();

   int ret = gpu_init(instance, (uint32_t)alignment);
   if (ret)
      return 1;

   dispatch_t *dpp = dispatch_create();
   if (!dpp) {
      log_err("dispatch_create: %s", strerror(errno));
      return 1;
   }

   static resmgr_connect_funcs_t connect_funcs;
   static resmgr_io_funcs_t io_funcs;
   iofunc_func_init(_RESMGR_CONNECT_NFUNCS, &connect_funcs, _RESMGR_IO_NFUNCS,
                    &io_funcs);
   io_funcs.devctl = io_devctl;
   io_funcs.unblock = io_unblock;
   /* Handlers block (waits, device commands); don't serialize the clients
    * on the attribute lock.  gpu.c does its own locking.
    */
   io_funcs.lock_ocb = NULL;
   io_funcs.unlock_ocb = NULL;

   static iofunc_funcs_t ocb_funcs = {
      _IOFUNC_NFUNCS,
      ocb_calloc,
      ocb_free,
   };
   static iofunc_mount_t mount = {.funcs = &ocb_funcs};
   static iofunc_attr_t attr;
   iofunc_attr_init(&attr, S_IFCHR | 0666, NULL, NULL);
   attr.mount = &mount;

   resmgr_attr_t rattr;
   memset(&rattr, 0, sizeof(rattr));
   rattr.nparts_max = 4;
   rattr.msg_max_size = 4096;

   if (resmgr_attach(dpp, &rattr, path, _FTYPE_ANY, 0, &connect_funcs,
                     &io_funcs, &attr) == -1) {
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
   /* Waits never take them all (GPU_MAX_WAITERS). */
   pattr.maximum = GPU_MAX_WAITERS + 64;
   pattr.tid_name = "devg-virtgpu";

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
