/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The codelab's driver (README.md, here): /dev/vrng<N>, random bytes from
 * QEMU's virtio-rng.
 *
 *   devr-virtio-rng [N]     the Nth such device (default 0)
 */

#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/iofunc.h>
#include <sys/dispatch.h>
#include <sys/neutrino.h>
#include <unistd.h>

#include <pci/cap_msix.h>
#include <pci/pci.h>

#include "log.h"
#include "vpci.h"

#define VIRTIO_ID_ENTROPY 4
#define VIRTIO_F_VERSION_1 32

#define SLOTS 8
#define SLOT_SIZE 4096

/* A client's read, while the device has it. */
struct slot {
   bool busy;
   rcvid_t rcvid; /* who to answer; 0: nobody any more */
   uint32_t want;
   uint8_t *data; /* SLOT_SIZE bytes that the device writes... */
   uint64_t phys; /* ...and where it sees them */
};

int log_verbosity;

static struct vpci pci;
static struct vq queue;
static struct slot slots[SLOTS];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER; /* queue, slots */

/* Step 2: the device, and a queue. */
static int
device_start(unsigned instance)
{
   int ret = vpci_open(&pci, VIRTIO_ID_ENTROPY, instance);
   if (ret)
      return ret;
   ret = vpci_negotiate(&pci, 1ull << VIRTIO_F_VERSION_1,
                        1ull << VIRTIO_F_VERSION_1);
   if (!ret)
      ret = vpci_setup_queue(&pci, &queue, 0, SLOTS);
   uint64_t phys;
   uint8_t *data = ret ? NULL : dma_alloc(SLOTS * SLOT_SIZE, &phys);
   if (!ret && !data)
      ret = ENOMEM;
   if (ret) {
      vpci_fail(&pci);
      vpci_close(&pci);
      return ret;
   }
   for (unsigned i = 0; i < SLOTS; i++) {
      slots[i].data = data + i * SLOT_SIZE;
      slots[i].phys = phys + i * SLOT_SIZE;
   }
   vpci_driver_ok(&pci);
   return 0;
}

/* Step 4: answers the clients whose bytes have come. */
static void
complete(void)
{
   struct slot *s;
   uint32_t len;
   pthread_mutex_lock(&lock);
   while ((s = vq_get_used(&queue, &len))) {
      if (len > s->want)
         len = s->want;
      if (s->rcvid)
         MsgReply(s->rcvid, len, s->data, len);
      s->busy = false;
   }
   pthread_mutex_unlock(&lock);
}

/* Step 4: the interrupt, which on QNX is something that a thread waits for. */
static void *
interrupt_thread(void *arg)
{
   const int id = InterruptAttachThread(pci.irq, _NTO_INTR_FLAGS_END);
   if (id == -1) {
      log_err("InterruptAttachThread(%d): %s", pci.irq, strerror(errno));
      exit(EXIT_FAILURE);
   }
   if (pci.msix)
      cap_msix_unmask_irq_entry(pci.hdl, pci.msix_cap, 0);
   for (;;) {
      /* (woken now and then regardless: QEMU's legacy interrupts lose edges) */
      const uint64_t timeout = 100 * 1000 * 1000;
      TimerTimeout(CLOCK_MONOTONIC, _NTO_TIMEOUT_INTR, NULL, &timeout, NULL);
      const bool interrupted = InterruptWait(0, NULL) != -1;
      if (interrupted && !pci.msix)
         vpci_isr(&pci); /* reading it lowers a legacy interrupt */
      complete();
      if (interrupted)
         InterruptUnmask(pci.irq, id);
   }
   return NULL;
}

/* Step 3: a client's read() arrives as a message. */
static int
io_read(resmgr_context_t *ctp, io_read_t *msg, iofunc_ocb_t *ocb)
{
   const int status = iofunc_read_verify(ctp, msg, ocb, NULL);
   if (status != EOK)
      return status;
   if ((msg->i.xtype & _IO_XTYPE_MASK) != _IO_XTYPE_NONE)
      return ENOSYS;
   size_t want = _IO_READ_GET_NBYTES(msg);
   if (want == 0) {
      _IO_SET_READ_NBYTES(ctp, 0);
      return _RESMGR_NPARTS(0);
   }
   if (want > SLOT_SIZE)
      want = SLOT_SIZE; /* a short read: the client asks again */

   int ret = EAGAIN; /* with every slot taken */
   pthread_mutex_lock(&lock);
   for (unsigned i = 0; i < SLOTS; i++) {
      struct slot *s = &slots[i];
      if (s->busy)
         continue;
      const struct vq_buf buf = { .phys = s->phys, .len = want };
      if (!vq_add(&queue, &buf, 0, 1, s))
         break;
      s->busy = true;
      s->rcvid = ctp->rcvid;
      s->want = want;
      vq_kick(&queue);
      ret = _RESMGR_NOREPLY; /* complete() replies */
      break;
   }
   pthread_mutex_unlock(&lock);
   return ret;
}

/* Step 5: a client that waits for us was killed, or got a signal. */
static int
io_unblock(resmgr_context_t *ctp, io_pulse_t *msg, iofunc_ocb_t *ocb)
{
   int ret = _RESMGR_DEFAULT;
   pthread_mutex_lock(&lock);
   for (unsigned i = 0; i < SLOTS; i++) {
      if (slots[i].busy && slots[i].rcvid == ctp->rcvid) {
         /* The device still has the slot's memory, so the slot stays busy. */
         slots[i].rcvid = 0;
         ret = EINTR;
      }
   }
   pthread_mutex_unlock(&lock);
   return ret == EINTR ? EINTR : iofunc_unblock_default(ctp, msg, ocb);
}

int
main(int argc, char **argv)
{
   const unsigned instance = argc > 1 ? strtoul(argv[1], NULL, 0) : 0;

   /* Step 2 */
   if (ThreadCtl(_NTO_TCTL_IO, 0) == -1) {
      log_err("ThreadCtl: %s (run as root)", strerror(errno));
      return EXIT_FAILURE;
   }
   int ret = device_start(instance);
   if (ret) {
      log_err("virtio-rng device %u: %s", instance, strerror(ret));
      return EXIT_FAILURE;
   }

   /* Step 4 */
   pthread_t thread;
   ret = pthread_create(&thread, NULL, interrupt_thread, NULL);
   if (ret) {
      log_err("pthread_create: %s", strerror(ret));
      return EXIT_FAILURE;
   }

   /* Step 3 */
   resmgr_connect_funcs_t connect_funcs;
   resmgr_io_funcs_t io_funcs;
   iofunc_attr_t attr;
   iofunc_func_init(_RESMGR_CONNECT_NFUNCS, &connect_funcs,
                    _RESMGR_IO_NFUNCS, &io_funcs);
   io_funcs.read = io_read;
   io_funcs.unblock = io_unblock;
   iofunc_attr_init(&attr, S_IFCHR | 0444, NULL, NULL);

   char path[32];
   snprintf(path, sizeof(path), "/dev/vrng%u", instance);
   dispatch_t *dpp = dispatch_create();
   resmgr_attr_t rattr = { .nparts_max = 1, .msg_max_size = 2048 };
   if (!dpp || resmgr_attach(dpp, &rattr, path, _FTYPE_ANY, 0, &connect_funcs,
                             &io_funcs, &attr) == -1) {
      log_err("%s: %s", path, strerror(errno));
      return EXIT_FAILURE;
   }
   dispatch_context_t *ctp = dispatch_context_alloc(dpp);
   while (ctp && (ctp = dispatch_block(ctp)))
      dispatch_handler(ctp);
   log_err("dispatch: %s", strerror(errno));
   return EXIT_FAILURE;
}
