/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests devi-virtio-input on the build machine (run-blkinput.sh): what
 * opens read, wait for and miss, and closing them while events come.
 */

#include <stdatomic.h>

struct vin_dev;
#define IOFUNC_ATTR_T struct vin_dev
#include "qnx_stub.h"

#define main driver_main
#include "drivers/input/main.c"
#undef main

#include "harness.h"

static struct vin_dev *d;
static atomic_int triggered;

int
iofunc_notify(resmgr_context_t *ctp, io_notify_t *msg, iofunc_notify_t *nop,
              int trig, const int *counts, int *armed)
{
   if (!trig)
      nop->armed = true;
   return trig;
}

void
iofunc_notify_trigger(iofunc_notify_t *nop, int count, int index)
{
   if (nop[index].armed)
      triggered++;
   nop[index].armed = false;
}

void
iofunc_notify_remove(resmgr_context_t *ctp, iofunc_notify_t *nop)
{
   nop[IOFUNC_NOTIFY_INPUT].armed = false;
}

int
vpci_reset(struct vpci *dev)
{
   return 0;
}

/* The device sends n events of len bytes, valued from first on, and the
 * interrupt thread takes them, some at a time.
 */
static void
send(uint32_t first, unsigned n, uint32_t len)
{
   static uint16_t seen;
   pthread_mutex_lock(&d->lock);
   for (unsigned i = 0; i < n; i++) {
      const int id = device_next(&d->eventq, &seen);
      CHECK(id >= 0); /* it always gets its buffers back */
      struct vinput_qnx_event *ev = (void *)(uintptr_t)d->eventq.desc[id].addr;
      *ev = (struct vinput_qnx_event){.type = 1, .code = 30, .value = first + i};
      device_complete(&d->eventq, (uint32_t)id, len);
      if ((i % 32 == 31 || i == n - 1) && drain_locked(d))
         wake_locked(d);
   }
   pthread_mutex_unlock(&d->lock);
}

static struct vin_ocb *
open_device(void)
{
   struct vin_ocb *o = ocb_calloc(NULL, d);
   CHECK(o);
   o->base.attr = d;
   return o;
}

static void
close_device(struct vin_ocb *o)
{
   io_close_ocb(NULL, NULL, o);
   ocb_free(o);
}

/* Starts a read of size bytes into buf; call_finish() waits for it. */
static int
start_read(struct vin_ocb *o, struct call *c, void *buf, size_t size)
{
   call_init(c, buf, size);
   io_read_t msg = {.i.nbytes = (uint32_t)size};
   resmgr_context_t ctp = {.rcvid = (rcvid_t)c};
   return io_read(&ctp, &msg, o);
}

static void *
send_many(void *arg)
{
   for (unsigned i = 0; i < 3000; i++)
      send(i, 3, sizeof(struct vinput_qnx_event));
   return NULL;
}

int
main(void)
{
   const uint32_t whole = sizeof(struct vinput_qnx_event);
   struct vinput_qnx_event got[300];
   struct call c, other;
   io_notify_t notify;

   offered = 1ull << VIRTIO_F_VERSION_1;
   d = calloc(1, sizeof(*d));
   CHECK(d && !device_init(d, 0));
   struct vin_ocb *o = open_device();

   /* A read waits for events, and gets those there are. */
   int ret = start_read(o, &c, got, sizeof(got));
   CHECK(ret == _RESMGR_NOREPLY && !c.replies);
   send(10, 3, whole);
   CHECK(!call_finish(&c, ret) && c.status == 3 * whole);
   CHECK(got[0].value == 10 && got[2].value == 12);
   CHECK(start_read(o, &c, got, whole - 1) == EINVAL);

   /* Another can't wait too; unblocking ends the one that does, once. */
   ret = start_read(o, &c, got, whole);
   CHECK(start_read(o, &other, got, whole) == EBUSY);
   resmgr_context_t ctp = {.rcvid = (rcvid_t)&c};
   io_unblock(&ctp, NULL, o);
   CHECK(call_finish(&c, ret) == EINTR);
   io_unblock(&ctp, NULL, o);
   CHECK(c.replies == 1);

   /* poll(): armed, then told; with events there, told at once. */
   CHECK(io_notify(&ctp, &notify, o) == 0);
   send(0, 1, whole);
   CHECK(triggered == 1);
   CHECK(io_notify(&ctp, &notify, o) == _NOTIFY_COND_INPUT);
   CHECK(!call_finish(&c, start_read(o, &c, got, whole)));

   /* Too short to be events: no one sees them, the device gets its buffers
    * back.
    */
   for (int i = 0; i < 5; i++)
      send(0, EVENTQ_MAX, whole - 1);
   CHECK(!readable_locked(d, o) && !d->eventq.num_free);

   /* The oldest events are lost, SYN_DROPPED is where they were, and the
    * rest is whole and in order.
    */
   send(0, RING_SIZE, whole);
   send(RING_SIZE, 100, whole);
   CHECK(!call_finish(&c, start_read(o, &c, got, 2 * whole)));
   CHECK(c.status == 2 * whole && got[0].type == 0 && got[0].code == 3);
   CHECK(got[1].type == 1 && got[1].value == 100);
   uint32_t next = 101;
   while (readable_locked(d, o)) {
      CHECK(!call_finish(&c, start_read(o, &c, got, sizeof(got))));
      for (long i = 0; i < c.status / whole; i++)
         CHECK(got[i].value == next++);
   }
   CHECK(next == RING_SIZE + 100);

   /* Closing ends a read that waits. */
   ret = start_read(o, &c, got, whole);
   close_device(o);
   CHECK(call_finish(&c, ret) == EBADF);

   /* Opens that come, wait and go while events do. */
   pthread_t thread;
   pthread_create(&thread, NULL, send_many, NULL);
   for (int i = 0; i < 20000; i++) {
      o = open_device();
      io_notify(&ctp, &notify, o);
      ret = start_read(o, &c, got, sizeof(got));
      close_device(o);
      const int err = call_finish(&c, ret);
      CHECK(!err || err == EBADF);
   }
   pthread_join(thread, NULL);
   return 0;
}
