/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * A virtio 1.x PCI transport ("modern" devices only) with split
 * virtqueues, on top of QNX's libpci, or of the configuration space
 * itself where there is no PCI server (ecam.c).
 */

#ifndef VPCI_H
#define VPCI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <pci/pci.h>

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

   volatile struct vq_desc *desc;
   volatile uint16_t *avail; /* flags, idx, ring[size] */
   volatile uint16_t *used;  /* flags, idx, then struct vq_used_elem[size] */
   void *ring_mem;
   size_t ring_size;

   void **cookies; /* per descriptor chain head */
   volatile uint16_t *notify;
};

struct vpci_shm_region {
   bool present;
   uint64_t phys;
   uint64_t size;
};

struct vpci {
   pci_bdf_t bdf;
   /* Through the PCI server, or, without one, direct configuration space
    * access (ecam.c).
    */
   pci_devhdl_t hdl;
   volatile uint8_t *ecam_cfg;
   int irq;
   /* The interrupt is MSI-X vector 0, which every queue uses; otherwise it
    * is the legacy interrupt.
    */
   bool msix;
   pci_cap_t msix_cap;
   /* With MSI-X, the interrupt of each vector (irqs[0] is irq). */
   int irqs[16];
   unsigned nirq;

   uint64_t bar_phys[6];
   uint64_t bar_size[6];

   volatile uint8_t *common;
   size_t common_len;
   volatile uint8_t *notify_base;
   size_t notify_len;
   uint32_t notify_mult;
   volatile uint8_t *isr;
   size_t isr_len;
   volatile uint8_t *device_cfg;
   size_t device_cfg_len;

   /* Indexed by shared memory region id. */
   struct vpci_shm_region shm[4];

   uint64_t features; /* negotiated */
};

/* Physically contiguous, cache-coherent memory for the device. */
void *dma_alloc(size_t size, uint64_t *phys);
void dma_free(void *ptr, size_t size);

/* Finds the instance'th modern virtio PCI device of the given type and maps
 * its configuration structures.  Returns 0 or an errno value.
 */
int vpci_open(struct vpci *dev, unsigned device_type, unsigned instance);
void vpci_close(struct vpci *dev);

/* Resets the device and negotiates features: the result is
 * wanted & offered, which must include required.
 */
int vpci_negotiate(struct vpci *dev, uint64_t wanted, uint64_t required);
int vpci_setup_queue(struct vpci *dev, struct vq *vq, uint16_t index,
                     uint16_t max_size);
/* The same, with the queue's interrupts on MSI-X vector (rather than 0). */
int vpci_setup_queue_vector(struct vpci *dev, struct vq *vq, uint16_t index,
                            uint16_t max_size, uint16_t vector);
/* Queues the device has. */
unsigned vpci_num_queues(struct vpci *dev);
void vpci_driver_ok(struct vpci *dev);
void vpci_fail(struct vpci *dev);

/* Reads and clears the interrupt status (VIRTIO_PCI_ISR_*). */
uint8_t vpci_isr(struct vpci *dev);

void vpci_read_device_cfg(struct vpci *dev, size_t offset, void *data,
                          size_t size);
void vpci_write_device_cfg32(struct vpci *dev, size_t offset, uint32_t value);

/* Interrupt status bits of the legacy interrupt */
#define VPCI_ISR_QUEUE 0x01
#define VPCI_ISR_CONFIG 0x02

/* Adds a chain of out device-readable then in device-writable buffers.
 * Returns false when the queue lacks free descriptors.  Does not notify.
 */
bool vq_add(struct vq *vq, const struct vq_buf *bufs, unsigned out,
            unsigned in, void *cookie);
void vq_kick(struct vq *vq);
/* Returns the cookie of the next chain the device is done with, or NULL. */
void *vq_get_used(struct vq *vq, uint32_t *len);

#endif /* VPCI_H */
