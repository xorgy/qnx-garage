/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Split virtqueues: the rings in memory shared with the device, apart from
 * how the device is found and told of them (vpci.h).  A queue has no lock
 * of its own.
 */

#ifndef VIRTQ_H
#define VIRTQ_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct vq_desc {
   uint64_t addr;
   uint32_t len;
   uint16_t flags;
   uint16_t next;
};

struct vq_used_elem {
   uint32_t id;
   uint32_t len;
};

/* One physically contiguous piece of a request. */
struct vq_buf {
   uint64_t phys;
   uint32_t len;
};

struct vq {
   uint16_t index;
   uint16_t size;
   uint16_t num_free;
   uint16_t free_head;
   uint16_t last_used;
   uint16_t avail_idx;
   uint16_t in_flight; /* chains the device has */
   /* The device completed something it wasn't given: nothing it says about
    * the queue can be trusted any more, and no completions come from it.
    */
   bool broken;

   volatile struct vq_desc *desc;
   volatile uint16_t *avail; /* flags, idx, ring[size] */
   volatile uint16_t *used;  /* flags, idx, then struct vq_used_elem[size] */
   void *ring_mem;
   size_t ring_size;

   /* by descriptor chain head: its cookie, and its length (0: the device
    * doesn't have it)
    */
   void **cookies;
   uint16_t *chain_len;
   volatile uint16_t *notify;
};

/* Where the rings of a queue are in its memory. */
struct vq_layout {
   size_t avail_off;
   size_t used_off;
   size_t size;
};

struct vq_layout vq_layout(uint16_t size);
/* Makes a queue of the size (a power of two) in zeroed memory of
 * vq_layout()'s size.  Returns 0 or ENOMEM.
 */
int vq_init(struct vq *vq, uint16_t index, uint16_t size, void *ring_mem);
/* Frees what vq_init() allocated (not ring_mem). */
void vq_fini(struct vq *vq);

/* Adds a chain of out device-readable then in device-writable buffers.
 * Returns false when the queue lacks free descriptors.  Does not notify.
 * The cookie must not be NULL.
 */
bool vq_add(struct vq *vq, const struct vq_buf *bufs, unsigned out,
            unsigned in, void *cookie);
void vq_kick(struct vq *vq);
/* Returns the cookie of the next chain the device is done with, or NULL. */
void *vq_get_used(struct vq *vq, uint32_t *len);

#endif /* VIRTQ_H */
