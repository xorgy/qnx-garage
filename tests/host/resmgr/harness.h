/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * For tests that include a driver's main.c: the kernel's side of its
 * messages (a client blocked in each), and lib/virtio/vpci.h without PCI.
 * The device's addresses are the process's own.
 */

#ifndef HARNESS_H
#define HARNESS_H

#include <semaphore.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

#include "log.h"
#include "vpci.h"

#define CHECK(c)                                                             \
   do {                                                                      \
      if (!(c)) {                                                            \
         fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c);             \
         _exit(1);                                                           \
      }                                                                      \
   } while (0)

/* ----- clients --------------------------------------------------------------- */

/* A client's message: its rcvid is its address. */
struct call {
   sem_t replied;
   void *buf; /* for the reply, size bytes */
   size_t size;
   long status;
   int err;
   atomic_int replies;
};

static void
call_init(struct call *c, void *buf, size_t size)
{
   *c = (struct call){.buf = buf, .size = size};
   sem_init(&c->replied, 0, 0);
}

/* Waits for the reply, if ret, what the driver's handler returned, isn't
 * one.  Returns the error.
 */
static int
call_finish(struct call *c, int ret)
{
   if (ret != _RESMGR_NOREPLY) {
      CHECK(!c->replies);
      return c->err = ret;
   }
   sem_wait(&c->replied);
   CHECK(c->replies == 1);
   return c->err;
}

int
MsgReplyv(rcvid_t rcvid, long status, const iov_t *iov, int parts)
{
   struct call *c = (struct call *)rcvid;
   size_t at = 0;
   for (int i = 0; i < parts; i++) {
      size_t n = iov[i].iov_len;
      if (n > c->size - at)
         n = c->size - at;
      if (n)
         memcpy((uint8_t *)c->buf + at, iov[i].iov_base, n);
      at += n;
   }
   c->status = status;
   c->replies++;
   sem_post(&c->replied);
   return 0;
}

int
MsgReply(rcvid_t rcvid, long status, const void *msg, size_t bytes)
{
   const iov_t iov = {.iov_base = (void *)msg, .iov_len = bytes};
   return MsgReplyv(rcvid, status, &iov, 1);
}

int
MsgError(rcvid_t rcvid, int error)
{
   ((struct call *)rcvid)->err = error;
   return MsgReplyv(rcvid, -1, NULL, 0);
}

ssize_t
resmgr_msgread(resmgr_context_t *ctp, void *msg, size_t size, size_t offset)
{
   if (offset > ctp->size)
      return 0;
   if (size > ctp->size - offset)
      size = ctp->size - offset;
   memcpy(msg, ctp->msg + offset, size);
   return (ssize_t)size;
}

/* ----- the device's transport ------------------------------------------------ */

static uint16_t queue_size = 256;
static uint64_t offered;
static uint8_t config[136];
static uint16_t notified;

void *
dma_alloc(size_t size, uint64_t *phys)
{
   void *mem = aligned_alloc(4096, (size + 4095) & ~(size_t)4095);
   CHECK(mem);
   memset(mem, 0, size);
   *phys = (uintptr_t)mem;
   return mem;
}

void
dma_free(void *ptr, size_t size)
{
   free(ptr);
}

int
vpci_open(struct vpci *dev, unsigned device_type, unsigned instance)
{
   *dev = (struct vpci){
      .irq = -1,
      .device_cfg = config,
      .device_cfg_len = sizeof(config),
   };
   return 0;
}

int
vpci_negotiate(struct vpci *dev, uint64_t wanted, uint64_t required)
{
   dev->features = wanted & offered;
   return 0;
}

int
vpci_setup_queue_vector(struct vpci *dev, struct vq *vq, uint16_t index,
                        uint16_t max_size, uint16_t vector)
{
   const uint16_t size = queue_size < max_size ? queue_size : max_size;
   uint64_t phys;
   void *mem = dma_alloc(vq_layout(size).size, &phys);
   CHECK(!vq_init(vq, index, size, mem));
   vq->notify = &notified;
   return 0;
}

int
vpci_setup_queue(struct vpci *dev, struct vq *vq, uint16_t index,
                 uint16_t max_size)
{
   return vpci_setup_queue_vector(dev, vq, index, max_size, 0);
}

void
vpci_read_device_cfg(struct vpci *dev, size_t offset, void *data, size_t size)
{
   memcpy(data, config + offset, size);
}

void
vpci_write_device_cfg32(struct vpci *dev, size_t offset, uint32_t value)
{
}

uint8_t
vpci_isr(struct vpci *dev)
{
   return 0;
}

void
vpci_close(struct vpci *dev)
{
}

void
vpci_driver_ok(struct vpci *dev)
{
}

void
vpci_fail(struct vpci *dev)
{
}

/* The next request the driver made available, after *seen of them, or -1. */
static int
device_next(struct vq *vq, uint16_t *seen)
{
   const uint16_t idx = vq->avail[1];
   __sync_synchronize();
   if (idx == *seen)
      return -1;
   return vq->avail[2 + (*seen)++ % vq->size];
}

static void
device_complete(struct vq *vq, uint32_t id, uint32_t len)
{
   volatile struct vq_used_elem *ring =
      (volatile struct vq_used_elem *)(vq->used + 2);
   const uint16_t idx = vq->used[1];
   ring[idx % vq->size].id = id;
   ring[idx % vq->size].len = len;
   __sync_synchronize();
   vq->used[1] = (uint16_t)(idx + 1);
}

#endif /* HARNESS_H */
