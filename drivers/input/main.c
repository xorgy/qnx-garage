/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * devi-virtio-input: a resource manager for virtio-input devices, each as
 * a file of evdev events.  See include/vinput_qnx.h for the interface.
 *
 *   devi-virtio-input [-d] [-v]... [-p path]
 *
 * The devices' events come in on their event queues, each a buffer of one
 * event; an interrupt thread per device moves them into the device's ring,
 * from which each open reads at its own pace, and puts the buffers back.
 */

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/neutrino.h>
#include <sys/procmgr.h>
#include <time.h>
#include <unistd.h>

struct vin_dev;
struct vin_ocb;
#define IOFUNC_ATTR_T struct vin_dev
#define IOFUNC_OCB_T struct vin_ocb
#define RESMGR_OCB_T struct vin_ocb
#include <sys/dispatch.h>
#include <sys/iofunc.h>

#include <pci/cap_msix.h>

#include "log.h"
#include "vpci.h"
#include "vinput_qnx.h"

#define VIRTIO_ID_INPUT 18
#define VIRTIO_F_VERSION_1 32

#define MAX_DEVICES 16
/* Events each device keeps for opens that are behind. */
#define RING_SIZE 4096
/* Event buffers on the device's queue. */
#define EVENTQ_MAX 64
/* Without interrupts, or between them in case one is lost. */
#define POLL_INTERVAL_NS 10000000ull

int log_verbosity;

struct vin_ocb {
   iofunc_ocb_t base;
   struct vin_ocb *next;
   /* The next event this open reads (of all the device has had). */
   uint64_t pos;
   bool dropped;
   iofunc_notify_t notify[3];
   /* A read waiting for events, if rcvid is not -1. */
   rcvid_t rcvid;
   size_t nbytes;
};

struct vin_dev {
   iofunc_attr_t attr;
   unsigned index;
   struct vpci pci;
   struct vq eventq;
   struct vinput_qnx_event *bufs;
   uint64_t bufs_phys;

   pthread_mutex_t lock;
   struct vinput_qnx_event ring[RING_SIZE];
   uint64_t head; /* events had so far */
   struct vin_ocb *ocbs;
};

static struct vin_dev *devices[MAX_DEVICES];
static unsigned device_count;

/* Takes up to max of the events the open hasn't read.  Must hold the lock. */
static unsigned
take_locked(struct vin_dev *d, struct vin_ocb *o, struct vinput_qnx_event *out,
            unsigned max)
{
   if (d->head - o->pos > RING_SIZE) {
      log_err_counted("device %u: an open fell behind and lost %llu events",
                      d->index,
                      (unsigned long long)(d->head - o->pos - RING_SIZE));
      o->pos = d->head - RING_SIZE;
      o->dropped = true;
   }
   unsigned n = 0;
   if (o->dropped && n < max) {
      out[n++] = (struct vinput_qnx_event){.type = 0, .code = 3};
      o->dropped = false;
   }
   while (n < max && o->pos < d->head)
      out[n++] = d->ring[o->pos++ % RING_SIZE];
   return n;
}

static bool
readable_locked(struct vin_dev *d, struct vin_ocb *o)
{
   return o->dropped || o->pos < d->head;
}

/* Replies to a waiting read with what there is.  Must hold the lock. */
static void
answer_locked(struct vin_dev *d, struct vin_ocb *o)
{
   struct vinput_qnx_event evs[256];
   size_t max = o->nbytes / sizeof(evs[0]);
   if (max > 256)
      max = 256;
   const unsigned n = take_locked(d, o, evs, (unsigned)max);
   MsgReply(o->rcvid, n * sizeof(evs[0]), evs, n * sizeof(evs[0]));
   o->rcvid = -1;
}

/* Wakes the opens that wait for events.  Must hold the lock. */
static void
wake_locked(struct vin_dev *d)
{
   for (struct vin_ocb *o = d->ocbs; o; o = o->next) {
      if (!readable_locked(d, o))
         continue;
      if (o->rcvid != -1)
         answer_locked(d, o);
      if (readable_locked(d, o))
         iofunc_notify_trigger(o->notify, 1, IOFUNC_NOTIFY_INPUT);
   }
}

/* Moves the device's events to its ring and gives the buffers back. */
static unsigned
drain_locked(struct vin_dev *d)
{
   unsigned n = 0, returned = 0;
   void *cookie;
   uint32_t len;
   while ((cookie = vq_get_used(&d->eventq, &len))) {
      const unsigned i = (unsigned)((uintptr_t)cookie - 1);
      if (len >= sizeof(struct vinput_qnx_event)) {
         d->ring[d->head++ % RING_SIZE] = d->bufs[i];
         n++;
      } else {
         log_err_counted("device %u: an event of %u bytes", d->index, len);
      }
      const struct vq_buf buf = {
         .phys = d->bufs_phys + i * sizeof(struct vinput_qnx_event),
         .len = sizeof(struct vinput_qnx_event),
      };
      vq_add(&d->eventq, &buf, 0, 1, cookie);
      returned++;
   }
   if (returned)
      vq_kick(&d->eventq);
   return n;
}

static void *
irq_thread(void *arg)
{
   struct vin_dev *d = arg;
   char name[32];
   snprintf(name, sizeof(name), "irq%u", d->index);
   pthread_setname_np(pthread_self(), name);

   int id = -1;
   if (d->pci.irq >= 0) {
      id = InterruptAttachThread(d->pci.irq, _NTO_INTR_FLAGS_END);
      if (id == -1)
         log_err("device %u: InterruptAttachThread(%d): %s; polling",
                 d->index, d->pci.irq, strerror(errno));
   }
   if (id != -1 && d->pci.msix) {
      const pci_err_t err =
         cap_msix_unmask_irq_entry(d->pci.hdl, d->pci.msix_cap, 0);
      if (err != PCI_ERR_OK)
         log_err("device %u: cannot unmask MSI-X vector 0: %s", d->index,
                 pci_strerror(err));
   }

   for (;;) {
      bool interrupted = false;
      if (id != -1) {
         const uint64_t timeout = POLL_INTERVAL_NS;
         TimerTimeout(CLOCK_MONOTONIC, _NTO_TIMEOUT_INTR, NULL, &timeout,
                      NULL);
         if (InterruptWait(0, NULL) != -1)
            interrupted = true;
         else if (errno != ETIMEDOUT)
            usleep(1000); /* don't spin, at this priority */
      } else {
         usleep(2000);
      }

      pthread_mutex_lock(&d->lock);
      /* Reading the status deasserts a legacy interrupt: before draining,
       * so that nothing comes unseen in between.
       */
      if (interrupted && !d->pci.msix)
         (void)vpci_isr(&d->pci);
      unsigned n = drain_locked(d);
      if (!interrupted && n && !d->pci.msix) {
         /* A lost edge: clear the status, or no new one comes. */
         (void)vpci_isr(&d->pci);
         n += drain_locked(d);
      }
      if (n) {
         log_dbg("device %u: %u events", d->index, n);
         wake_locked(d);
      }
      pthread_mutex_unlock(&d->lock);

      if (interrupted)
         InterruptUnmask(d->pci.irq, id);
   }
   return NULL;
}

/* Reads the device's configuration for cfg's select and subsel. */
static void
read_config_locked(struct vin_dev *d, struct vinput_qnx_config *cfg)
{
   vpci_write_device_cfg32(&d->pci, 0, cfg->select | (uint32_t)cfg->subsel << 8);
   struct vinput_qnx_config got;
   vpci_read_device_cfg(&d->pci, 0, &got, sizeof(got));
   cfg->size = got.size <= sizeof(cfg->u) ? got.size : sizeof(cfg->u);
   memset(&cfg->u, 0, sizeof(cfg->u));
   memcpy(&cfg->u, &got.u, cfg->size);
}

static IOFUNC_OCB_T *
ocb_calloc(resmgr_context_t *ctp, IOFUNC_ATTR_T *d)
{
   (void)ctp;
   struct vin_ocb *o = calloc(1, sizeof(*o));
   if (!o)
      return NULL;
   o->rcvid = -1;
   IOFUNC_NOTIFY_INIT(o->notify);
   pthread_mutex_lock(&d->lock);
   o->pos = d->head;
   o->next = d->ocbs;
   d->ocbs = o;
   pthread_mutex_unlock(&d->lock);
   return o;
}

static void
ocb_free(IOFUNC_OCB_T *o)
{
   struct vin_dev *d = o->base.attr;
   pthread_mutex_lock(&d->lock);
   for (struct vin_ocb **p = &d->ocbs; *p; p = &(*p)->next) {
      if (*p == o) {
         *p = o->next;
         break;
      }
   }
   if (o->rcvid != -1)
      MsgError(o->rcvid, EBADF);
   pthread_mutex_unlock(&d->lock);
   free(o);
}

static int
io_read(resmgr_context_t *ctp, io_read_t *msg, RESMGR_OCB_T *o)
{
   int nonblock = 0;
   int status = iofunc_read_verify(ctp, msg, &o->base, &nonblock);
   if (status != EOK)
      return status;
   if ((msg->i.xtype & _IO_XTYPE_MASK) != _IO_XTYPE_NONE)
      return ENOSYS;

   struct vin_dev *d = o->base.attr;
   struct vinput_qnx_event evs[256];
   const size_t nbytes = _IO_READ_GET_NBYTES(msg);
   size_t max = nbytes / sizeof(evs[0]);
   if (!max)
      return EINVAL;
   if (max > 256)
      max = 256;

   pthread_mutex_lock(&d->lock);
   const unsigned n = take_locked(d, o, evs, (unsigned)max);
   if (!n && !nonblock) {
      if (o->rcvid != -1) {
         pthread_mutex_unlock(&d->lock);
         return EBUSY;
      }
      o->rcvid = ctp->rcvid;
      o->nbytes = nbytes;
      log_dbg("device %u: read by rcvid %ld waits", d->index, (long)ctp->rcvid);
      pthread_mutex_unlock(&d->lock);
      return _RESMGR_NOREPLY;
   }
   pthread_mutex_unlock(&d->lock);
   if (!n)
      return EAGAIN;
   MsgReply(ctp->rcvid, n * sizeof(evs[0]), evs, n * sizeof(evs[0]));
   return _RESMGR_NOREPLY;
}

static int
io_notify(resmgr_context_t *ctp, io_notify_t *msg, RESMGR_OCB_T *o)
{
   struct vin_dev *d = o->base.attr;
   pthread_mutex_lock(&d->lock);
   const int trig = readable_locked(d, o) ? _NOTIFY_COND_INPUT : 0;
   log_dbg("device %u: notify (readable: %d)", d->index, !!trig);
   const int status = iofunc_notify(ctp, msg, o->notify, trig, NULL, NULL);
   pthread_mutex_unlock(&d->lock);
   return status;
}

static int
io_unblock(resmgr_context_t *ctp, io_pulse_t *msg, RESMGR_OCB_T *o)
{
   (void)msg;
   struct vin_dev *d = o->base.attr;
   pthread_mutex_lock(&d->lock);
   log_dbg("device %u: unblock rcvid %ld (waiting: %ld)", d->index, (long)ctp->rcvid,
           (long)o->rcvid);
   if (o->rcvid == ctp->rcvid) {
      MsgError(o->rcvid, EINTR);
      o->rcvid = -1;
   }
   pthread_mutex_unlock(&d->lock);
   return _RESMGR_NOREPLY;
}

static int
io_close_ocb(resmgr_context_t *ctp, void *reserved, RESMGR_OCB_T *o)
{
   /* All of the open's, whoever armed them: it's going.  Under the lock, as
    * wake_locked() may be going through them.
    */
   struct vin_dev *d = o->base.attr;
   pthread_mutex_lock(&d->lock);
   iofunc_notify_remove(NULL, o->notify);
   pthread_mutex_unlock(&d->lock);
   return iofunc_close_ocb_default(ctp, reserved, &o->base);
}

static int
io_devctl(resmgr_context_t *ctp, io_devctl_t *msg, RESMGR_OCB_T *o)
{
   int status = iofunc_devctl_default(ctp, msg, &o->base);
   if (status != _RESMGR_DEFAULT)
      return status;

   struct vin_dev *d = o->base.attr;
   switch (msg->i.dcmd) {
   case DCMD_VINPUT_CONFIG: {
      struct vinput_qnx_config cfg;
      if (msg->i.nbytes < sizeof(cfg))
         return EINVAL;
      memcpy(&cfg, _DEVCTL_DATA(msg->i), sizeof(cfg));
      pthread_mutex_lock(&d->lock);
      read_config_locked(d, &cfg);
      pthread_mutex_unlock(&d->lock);

      struct _io_devctl_reply reply;
      memset(&reply, 0, sizeof(reply));
      reply.nbytes = sizeof(cfg);
      iov_t iov[2];
      SETIOV(&iov[0], &reply, sizeof(reply));
      SETIOV(&iov[1], &cfg, sizeof(cfg));
      MsgReplyv(ctp->rcvid, EOK, iov, 2);
      return _RESMGR_NOREPLY;
   }
   default:
      return ENOTTY;
   }
}

/* Sets up the instance'th virtio-input device, or returns an errno. */
static int
device_init(struct vin_dev *d, unsigned instance)
{
   int ret = vpci_open(&d->pci, VIRTIO_ID_INPUT, instance);
   if (ret)
      return ret;
   ret = vpci_negotiate(&d->pci, 1ull << VIRTIO_F_VERSION_1,
                        1ull << VIRTIO_F_VERSION_1);
   if (!ret && (!d->pci.device_cfg ||
                d->pci.device_cfg_len < sizeof(struct vinput_qnx_config))) {
      log_err("the device has no configuration");
      ret = EIO;
   }
   if (!ret)
      ret = vpci_setup_queue(&d->pci, &d->eventq, 0, EVENTQ_MAX);
   if (!ret) {
      d->bufs = dma_alloc(d->eventq.size * sizeof(*d->bufs), &d->bufs_phys);
      if (!d->bufs)
         ret = ENOMEM;
   }
   if (ret) {
      vpci_fail(&d->pci);
      vpci_close(&d->pci);
      return ret;
   }
   for (unsigned i = 0; i < d->eventq.size; i++) {
      const struct vq_buf buf = {
         .phys = d->bufs_phys + i * sizeof(*d->bufs),
         .len = sizeof(*d->bufs),
      };
      vq_add(&d->eventq, &buf, 0, 1, (void *)(uintptr_t)(i + 1));
   }
   vpci_driver_ok(&d->pci);
   vq_kick(&d->eventq);
   pthread_mutex_init(&d->lock, NULL);
   return 0;
}

/* Resets the devices: they must not write events to memory that is no
 * longer this process's, so before it exits.  Leaves them locked, for
 * nothing to touch them after.
 */
static void
stop_devices(void)
{
   for (unsigned i = 0; i < device_count; i++) {
      pthread_mutex_lock(&devices[i]->lock);
      vpci_reset(&devices[i]->pci);
   }
}

/* Waits for a signal to terminate. */
static void *
stop_thread(void *arg)
{
   const sigset_t *signals = arg;
   int signal;
   while (sigwait(signals, &signal))
      ;
   log_info("signal %d: resetting the devices", signal);
   stop_devices();
   _exit(0);
}

static int
start_thread(void *(*func)(void *), void *arg, int priority)
{
   pthread_t thread;
   pthread_attr_t tattr;
   pthread_attr_init(&tattr);
   pthread_attr_setdetachstate(&tattr, PTHREAD_CREATE_DETACHED);
   if (priority) {
      const struct sched_param param = {.sched_priority = priority};
      pthread_attr_setinheritsched(&tattr, PTHREAD_EXPLICIT_SCHED);
      pthread_attr_setschedparam(&tattr, &param);
   }
   const int ret = pthread_create(&thread, &tattr, func, arg);
   pthread_attr_destroy(&tattr);
   if (ret)
      log_err("pthread_create: %s", strerror(ret));
   return ret;
}

static void
usage(const char *argv0)
{
   fprintf(stderr,
           "usage: %s [-d] [-v]... [-p path]\n"
           "  -d       run in the background once the devices are up\n"
           "  -v       say more (repeat for more still)\n"
           "  -p path  the devices' paths, followed by their numbers\n"
           "           (default %s)\n",
           argv0, VINPUT_QNX_PATH);
}

int
main(int argc, char **argv)
{
   const char *path = VINPUT_QNX_PATH;
   bool daemonize = false;

   int opt;
   while ((opt = getopt(argc, argv, "dvp:")) != -1) {
      switch (opt) {
      case 'd':
         daemonize = true;
         break;
      case 'v':
         log_verbosity++;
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
   /* libpci accesses the configuration space with port I/O. */
   if (ThreadCtl(_NTO_TCTL_IO, 0) == -1) {
      log_err("ThreadCtl(_NTO_TCTL_IO): %s (run as root)", strerror(errno));
      return 1;
   }
#endif
   /* As in devg-virtgpu: mkqnximage images keep libpci's capability
    * modules in /proc/boot.
    */
   if (!getenv("PCI_CAP_MODULE_DIR") && access("/lib/dll/pci", F_OK) &&
       !access("/proc/boot/pci_cap-0x11.so", F_OK))
      setenv("PCI_CAP_MODULE_DIR", "/proc/boot", 0);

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
   io_funcs.notify = io_notify;
   io_funcs.unblock = io_unblock;
   io_funcs.close_ocb = io_close_ocb;
   io_funcs.devctl = io_devctl;

   static iofunc_funcs_t ocb_funcs = {
      _IOFUNC_NFUNCS,
      ocb_calloc,
      ocb_free,
   };
   static iofunc_mount_t mount = {.funcs = &ocb_funcs};

   resmgr_attr_t rattr;
   memset(&rattr, 0, sizeof(rattr));
   rattr.nparts_max = 4;
   rattr.msg_max_size = 2048;

   /* For stop_thread(), in every thread.  Those ignored (by nohup, say) stay so. */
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

   for (unsigned i = 0;; i++) {
      if (i == MAX_DEVICES) {
         struct vpci more;
         if (!vpci_open(&more, VIRTIO_ID_INPUT, i)) {
            log_err("only the first %u devices are served", MAX_DEVICES);
            vpci_close(&more);
         }
         break;
      }
      struct vin_dev *d = calloc(1, sizeof(*d));
      if (!d) {
         log_err("virtio-input #%u: %s", i, strerror(ENOMEM));
         break;
      }
      const int ret = device_init(d, i);
      if (ret) {
         free(d);
         if (ret == ENODEV)
            break; /* there are no more */
         /* One that fails, or that another driver has, isn't the last. */
         log_err("virtio-input #%u: %s", i, strerror(ret));
         continue;
      }
      d->index = device_count;
      devices[device_count++] = d;
      iofunc_attr_init(&d->attr, S_IFCHR | 0666, NULL, NULL);
      d->attr.mount = &mount;

      struct vinput_qnx_config name = {.select = VINPUT_QNX_CFG_ID_NAME};
      read_config_locked(d, &name);
      char dev_path[PATH_MAX];
      snprintf(dev_path, sizeof(dev_path), "%s%u", path, d->index);
      if (resmgr_attach(dpp, &rattr, dev_path, _FTYPE_ANY, 0, &connect_funcs,
                        &io_funcs, &d->attr) == -1) {
         log_err("resmgr_attach(%s): %s", dev_path, strerror(errno));
         stop_devices();
         return 1;
      }
      log_info("%s: %.*s at %u:%u.%u, irq %d (%s)", dev_path, name.size,
               name.u.string, PCI_BUS(d->pci.bdf), PCI_DEV(d->pci.bdf),
               PCI_FUNC(d->pci.bdf), d->pci.irq,
               d->pci.msix ? "MSI-X" : "legacy");
   }
   if (!device_count) {
      log_err("no virtio-input devices");
      return 1;
   }

   /* Above what may keep the CPUs busy: a device out of buffers for its
    * events can drop them.
    */
   int failed = 0;
   for (unsigned i = 0; i < device_count && !failed; i++)
      failed = start_thread(irq_thread, devices[i], 21);
   if (!failed)
      failed = start_thread(stop_thread, &stop_signals, 0);
   if (failed) {
      stop_devices();
      return 1;
   }

   if (daemonize && procmgr_daemon(EXIT_SUCCESS, PROCMGR_DAEMON_NOCLOSE |
                                                    PROCMGR_DAEMON_NODEVNULL) == -1) {
      log_err("procmgr_daemon: %s", strerror(errno));
      stop_devices();
      return 1;
   }

   dispatch_context_t *ctp = dispatch_context_alloc(dpp);
   if (!ctp) {
      log_err("dispatch_context_alloc: %s", strerror(errno));
      stop_devices();
      return 1;
   }
   for (;;) {
      dispatch_context_t *got = dispatch_block(ctp);
      if (!got) {
         if (errno == EINTR)
            continue;
         log_err("dispatch_block: %s", strerror(errno));
         stop_devices();
         return 1;
      }
      ctp = got;
      dispatch_handler(ctp);
   }
}
