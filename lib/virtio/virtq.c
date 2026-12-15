/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */

#include "virtq.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>

#include "log.h"

#define VQ_DESC_F_NEXT 0x0001
#define VQ_DESC_F_WRITE 0x0002

#define VQ_USED_F_NO_NOTIFY 0x0001

static inline void
mb(void)
{
   __atomic_thread_fence(__ATOMIC_SEQ_CST);
}

/* Orders the ring updates before a device register write. */
static inline void
io_wmb(void)
{
#if defined(__aarch64__)
   __asm__ volatile("dsb st" ::: "memory");
#else
   mb();
#endif
}

struct vq_layout
vq_layout(uint16_t size)
{
   struct vq_layout l;
   l.avail_off = sizeof(struct vq_desc) * size;
   l.used_off =
      (l.avail_off + sizeof(uint16_t) * (3 + (size_t)size) + 3) & ~(size_t)3;
   l.size = l.used_off + sizeof(uint16_t) * 3 +
            sizeof(struct vq_used_elem) * size;
   return l;
}

int
vq_init(struct vq *vq, uint16_t index, uint16_t size, void *ring_mem)
{
   const struct vq_layout l = vq_layout(size);

   memset(vq, 0, sizeof(*vq));
   vq->cookies = calloc(size, sizeof(*vq->cookies));
   vq->chain_len = calloc(size, sizeof(*vq->chain_len));
   if (!vq->cookies || !vq->chain_len) {
      vq_fini(vq);
      return ENOMEM;
   }

   vq->index = index;
   vq->size = size;
   vq->ring_mem = ring_mem;
   vq->ring_size = l.size;
   vq->desc = ring_mem;
   vq->avail = (volatile uint16_t *)((uint8_t *)ring_mem + l.avail_off);
   vq->used = (volatile uint16_t *)((uint8_t *)ring_mem + l.used_off);
   vq->num_free = size;
   vq->free_head = 0;
   for (uint16_t i = 0; i < size; i++)
      vq->desc[i].next = (uint16_t)(i + 1);
   return 0;
}

void
vq_fini(struct vq *vq)
{
   free(vq->cookies);
   free(vq->chain_len);
   memset(vq, 0, sizeof(*vq));
}

bool
vq_add(struct vq *vq, const struct vq_buf *bufs, unsigned out, unsigned in,
       void *cookie)
{
   const unsigned n = out + in;
   if (!n || n > vq->num_free)
      return false;

   /* The free list is threaded through next, so the chain takes the first n
    * entries of it as they are linked.
    */
   const uint16_t head = vq->free_head;
   uint16_t idx = head;
   for (unsigned i = 0; i < n; i++) {
      volatile struct vq_desc *d = &vq->desc[idx];
      d->addr = bufs[i].phys;
      d->len = bufs[i].len;
      d->flags = (i + 1 < n ? VQ_DESC_F_NEXT : 0) |
                 (i >= out ? VQ_DESC_F_WRITE : 0);
      idx = d->next;
   }
   vq->free_head = idx;
   vq->num_free -= n;
   vq->cookies[head] = cookie;
   vq->chain_len[head] = (uint16_t)n;
   vq->in_flight++;

   /* avail: flags, idx, ring[] */
   vq->avail[2 + (vq->avail_idx % vq->size)] = head;
   mb();
   vq->avail_idx++;
   vq->avail[1] = vq->avail_idx;
   return true;
}

void
vq_kick(struct vq *vq)
{
   io_wmb();
   /* Unless the device asked not to be notified. */
   if (!(vq->used[0] & VQ_USED_F_NO_NOTIFY))
      *vq->notify = vq->index;
}

void *
vq_get_used(struct vq *vq, uint32_t *len)
{
   if (vq->broken)
      return NULL;

   mb();
   const uint16_t done = (uint16_t)(vq->used[1] - vq->last_used);
   if (!done)
      return NULL;
   /* Read the entry, and what the device wrote for it, only after the index
    * that says it is there.
    */
   mb();

   volatile struct vq_used_elem *ring =
      (volatile struct vq_used_elem *)(vq->used + 2);
   const struct vq_used_elem e = {
      .id = ring[vq->last_used % vq->size].id,
      .len = ring[vq->last_used % vq->size].len,
   };
   if (done > vq->in_flight || e.id >= vq->size || !vq->chain_len[e.id]) {
      log_err("queue %u: the device completed what it doesn't have "
              "(descriptor %u; %u completions, %u requests); ignoring the "
              "queue from now on",
              vq->index, e.id, done, vq->in_flight);
      vq->broken = true;
      return NULL;
   }
   vq->last_used++;
   vq->in_flight--;

   /* Return the chain to the free list. */
   const uint16_t count = vq->chain_len[e.id];
   uint16_t idx = (uint16_t)e.id;
   for (uint16_t i = 1; i < count; i++)
      idx = vq->desc[idx].next;
   vq->desc[idx].next = vq->free_head;
   vq->free_head = (uint16_t)e.id;
   vq->num_free += count;
   vq->chain_len[e.id] = 0;

   void *cookie = vq->cookies[e.id];
   vq->cookies[e.id] = NULL;
   if (len)
      *len = e.len;
   return cookie;
}
