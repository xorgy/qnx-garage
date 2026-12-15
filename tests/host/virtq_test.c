/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests lib/virtio/virtq.c on the build machine, with a device that takes
 * requests in any order and misbehaves on demand (run-virtgpu.sh).
 */

#include "virtq.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int log_verbosity;

#define CHECK(c)                                                             \
   do {                                                                      \
      if (!(c)) {                                                            \
         fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c);             \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

#define SIZE 8

static uint16_t notified;

static void
make(struct vq *vq)
{
   void *mem = calloc(1, vq_layout(SIZE).size);
   CHECK(mem && !vq_init(vq, 3, SIZE, mem));
   vq->notify = &notified;
}

static void
destroy(struct vq *vq)
{
   void *mem = vq->ring_mem;
   vq_fini(vq);
   free(mem);
}

static void
complete(struct vq *vq, uint32_t id, uint32_t len)
{
   volatile struct vq_used_elem *ring =
      (volatile struct vq_used_elem *)(vq->used + 2);
   const uint16_t i = vq->used[1];
   ring[i % vq->size].id = id;
   ring[i % vq->size].len = len;
   vq->used[1] = (uint16_t)(i + 1);
}

/* Chains of one to three buffers, completed out of order, past the wrap of
 * the 16-bit indices.
 */
static void
test_order(void)
{
   struct vq vq;
   make(&vq);
   int tokens[SIZE];
   uint16_t heads[SIZE];
   uint16_t taken = 0;
   for (unsigned round = 0; round < 70000; round++) {
      const struct vq_buf bufs[3] = {{0x1000, 16}, {0x2000, 32}, {0x3000, 64}};
      unsigned n = 0, descs = 0;
      for (;; n++) {
         const unsigned len = 1 + (round + n) % 3;
         if (!vq_add(&vq, bufs, len > 1, len - (len > 1), &tokens[n]))
            break;
         descs += len;
         heads[n] = vq.avail[2 + taken++ % SIZE];
         CHECK(vq.desc[heads[n]].addr == 0x1000);
         CHECK(vq.desc[heads[n]].len == 16);
      }
      CHECK(n >= 2 && vq.num_free == SIZE - descs && vq.in_flight == n);
      CHECK(vq.avail[1] == taken);
      vq_kick(&vq);
      CHECK(notified == 3);
      CHECK(!vq_get_used(&vq, NULL));
      for (unsigned i = 0; i < n; i++) {
         const unsigned which = (i + round) % n;
         uint32_t len = 0;
         complete(&vq, heads[which], 100 + which);
         CHECK(vq_get_used(&vq, &len) == &tokens[which]);
         CHECK(len == 100 + which);
      }
      CHECK(!vq_get_used(&vq, NULL));
      CHECK(vq.num_free == SIZE && !vq.in_flight && !vq.broken);
   }
   destroy(&vq);
}

/* One request is out; the device completes something else. */
static void
test_bad_completion(uint32_t id, unsigned times)
{
   struct vq vq;
   make(&vq);
   int token;
   const struct vq_buf bufs[2] = {{0x1000, 16}, {0x2000, 32}};
   CHECK(vq_add(&vq, bufs, 1, 1, &token));
   for (unsigned i = 0; i < times; i++)
      complete(&vq, id, 0);
   CHECK(!vq_get_used(&vq, NULL));
   CHECK(vq.broken);
   CHECK(vq.num_free == SIZE - 2);
   CHECK(!vq_get_used(&vq, NULL));
   destroy(&vq);
}

static void
test_no_notify(void)
{
   struct vq vq;
   make(&vq);
   notified = 0;
   vq.used[0] = 1;
   vq_kick(&vq);
   CHECK(!notified);
   destroy(&vq);
}

int
main(void)
{
   test_order();
   test_bad_completion(SIZE, 1);
   test_bad_completion(UINT32_MAX, 1);
   test_bad_completion(1, 1); /* the middle of the chain */
   test_bad_completion(5, 1); /* free */
   test_bad_completion(0, 2); /* more than there are */
   test_no_notify();
   puts("virtq: ok");
   return 0;
}
