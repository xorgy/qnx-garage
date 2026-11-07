/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */

#include "vpci.h"

#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#include <pci/cap_msix.h>

#include "ecam.h"
#include "log.h"

/* Virtio PCI capability types (cfg_type). */
#define VIRTIO_PCI_CAP_COMMON_CFG 1
#define VIRTIO_PCI_CAP_NOTIFY_CFG 2
#define VIRTIO_PCI_CAP_ISR_CFG 3
#define VIRTIO_PCI_CAP_DEVICE_CFG 4
#define VIRTIO_PCI_CAP_SHARED_MEMORY_CFG 8

#define PCI_CAP_ID_VNDR 0x09
#define PCI_CFG_STATUS 0x06
#define PCI_CFG_CAP_PTR 0x34
#define PCI_STATUS_CAP_LIST 0x10
#define PCI_COMMAND_MEMORY 0x0002
#define PCI_COMMAND_MASTER 0x0004

/* struct virtio_pci_common_cfg, by offset. */
#define CC_DEVICE_FEATURE_SELECT 0x00
#define CC_DEVICE_FEATURE 0x04
#define CC_DRIVER_FEATURE_SELECT 0x08
#define CC_DRIVER_FEATURE 0x0c
#define CC_MSIX_CONFIG 0x10
#define CC_NUM_QUEUES 0x12
#define CC_DEVICE_STATUS 0x14
#define CC_QUEUE_SELECT 0x16
#define CC_QUEUE_SIZE 0x18
#define CC_QUEUE_MSIX_VECTOR 0x1a
#define CC_QUEUE_ENABLE 0x1c
#define CC_QUEUE_NOTIFY_OFF 0x1e
#define CC_QUEUE_DESC 0x20
#define CC_QUEUE_DRIVER 0x28
#define CC_QUEUE_DEVICE 0x30

#define STATUS_ACKNOWLEDGE 0x01
#define STATUS_DRIVER 0x02
#define STATUS_DRIVER_OK 0x04
#define STATUS_FEATURES_OK 0x08
#define STATUS_FAILED 0x80

#define VQ_DESC_F_NEXT 0x0001
#define VQ_DESC_F_WRITE 0x0002

#define VIRTIO_MSI_NO_VECTOR 0xffff

#define VIRTIO_PCI_VENDOR 0x1af4
#define VIRTIO_PCI_MODERN_DEVICE(type) (0x1040 + (type))

static inline void
mb(void)
{
   __atomic_thread_fence(__ATOMIC_SEQ_CST);
}

static inline uint8_t
rd8(volatile uint8_t *base, size_t off)
{
   return *(volatile uint8_t *)(base + off);
}

static inline uint16_t
rd16(volatile uint8_t *base, size_t off)
{
   return *(volatile uint16_t *)(base + off);
}

static inline uint32_t
rd32(volatile uint8_t *base, size_t off)
{
   return *(volatile uint32_t *)(base + off);
}

static inline void
wr8(volatile uint8_t *base, size_t off, uint8_t v)
{
   *(volatile uint8_t *)(base + off) = v;
}

static inline void
wr16(volatile uint8_t *base, size_t off, uint16_t v)
{
   *(volatile uint16_t *)(base + off) = v;
}

static inline void
wr32(volatile uint8_t *base, size_t off, uint32_t v)
{
   *(volatile uint32_t *)(base + off) = v;
}

/* 64-bit fields of the common configuration may be written as two 32-bit
 * halves, low first.
 */
static inline void
wr64(volatile uint8_t *base, size_t off, uint64_t v)
{
   wr32(base, off, (uint32_t)v);
   wr32(base, off + 4, (uint32_t)(v >> 32));
}

/* Configuration space, through the PCI server or ECAM. */
static uint8_t
cfg_rd8(struct vpci *dev, unsigned off)
{
   uint8_t v = 0xff;
   if (dev->ecam_cfg)
      v = rd8(dev->ecam_cfg, off);
   else
      pci_device_cfg_rd8(dev->bdf, off, &v);
   return v;
}

static uint16_t
cfg_rd16(struct vpci *dev, unsigned off)
{
   uint16_t v = 0xffff;
   if (dev->ecam_cfg)
      v = rd16(dev->ecam_cfg, off);
   else
      pci_device_cfg_rd16(dev->bdf, off, &v);
   return v;
}

static uint32_t
cfg_rd32(struct vpci *dev, unsigned off)
{
   uint32_t v = 0xffffffff;
   if (dev->ecam_cfg)
      v = rd32(dev->ecam_cfg, off);
   else
      pci_device_cfg_rd32(dev->bdf, off, &v);
   return v;
}

void *
dma_alloc(size_t size, uint64_t *phys)
{
   size = (size + 4095) & ~(size_t)4095;
   /* MAP_PHYS with MAP_ANON allocates physically contiguous memory, as long
    * as the mapping is shared.
    */
   void *ptr = mmap(NULL, size, PROT_READ | PROT_WRITE,
                    MAP_SHARED | MAP_PHYS | MAP_ANON,
                    NOFD, 0);
   if (ptr == MAP_FAILED)
      return NULL;

   /* off_t is 64 bits wide (_FILE_OFFSET_BITS=64). */
   off_t off;
   size_t contig;
   if (mem_offset(ptr, NOFD, size, &off, &contig) != 0 || contig < size) {
      munmap(ptr, size);
      errno = ENOMEM;
      return NULL;
   }
   memset(ptr, 0, size);
   *phys = (uint64_t)off;
   return ptr;
}

void
dma_free(void *ptr, size_t size)
{
   if (ptr)
      munmap(ptr, (size + 4095) & ~(size_t)4095);
}

static volatile uint8_t *
map_region(struct vpci *dev, unsigned bar, uint64_t offset, uint64_t len)
{
   if (bar >= 6 || !dev->bar_size[bar] || offset + len > dev->bar_size[bar])
      return NULL;
   void *ptr = mmap_device_memory(NULL, len, PROT_READ | PROT_WRITE |
                                  PROT_NOCACHE, 0,
                                  dev->bar_phys[bar] + offset);
   return ptr == MAP_FAILED ? NULL : ptr;
}

/* Walks the vendor-specific capabilities, which describe where virtio's
 * configuration structures live.
 */
static int
parse_caps(struct vpci *dev)
{
   if (!(cfg_rd16(dev, PCI_CFG_STATUS) & PCI_STATUS_CAP_LIST))
      return ENODEV;

   uint8_t ptr = cfg_rd8(dev, PCI_CFG_CAP_PTR) & ~3u;
   for (unsigned guard = 0; ptr && guard < 64; guard++) {
      const uint8_t id = cfg_rd8(dev, ptr);
      const uint8_t next = cfg_rd8(dev, ptr + 1) & ~3u;
      if (id == PCI_CAP_ID_VNDR) {
         const uint8_t type = cfg_rd8(dev, ptr + 3);
         const uint8_t bar = cfg_rd8(dev, ptr + 4);
         const uint8_t shmid = cfg_rd8(dev, ptr + 5);
         const uint32_t off = cfg_rd32(dev, ptr + 8);
         const uint32_t len = cfg_rd32(dev, ptr + 12);

         switch (type) {
         case VIRTIO_PCI_CAP_COMMON_CFG:
            if (!dev->common) {
               dev->common = map_region(dev, bar, off, len);
               dev->common_len = len;
            }
            break;
         case VIRTIO_PCI_CAP_NOTIFY_CFG:
            if (!dev->notify_base) {
               dev->notify_mult = cfg_rd32(dev, ptr + 16);
               dev->notify_base = map_region(dev, bar, off, len);
               dev->notify_len = len;
            }
            break;
         case VIRTIO_PCI_CAP_ISR_CFG:
            if (!dev->isr) {
               dev->isr = map_region(dev, bar, off, len);
               dev->isr_len = len;
            }
            break;
         case VIRTIO_PCI_CAP_DEVICE_CFG:
            if (!dev->device_cfg) {
               dev->device_cfg = map_region(dev, bar, off, len);
               dev->device_cfg_len = len;
            }
            break;
         case VIRTIO_PCI_CAP_SHARED_MEMORY_CFG: {
            const uint32_t off_hi = cfg_rd32(dev, ptr + 16);
            const uint32_t len_hi = cfg_rd32(dev, ptr + 20);
            const uint64_t off64 = ((uint64_t)off_hi << 32) | off;
            const uint64_t len64 = ((uint64_t)len_hi << 32) | len;
            if (shmid < 4 && bar < 6 && dev->bar_size[bar] &&
                off64 + len64 <= dev->bar_size[bar]) {
               dev->shm[shmid] = (struct vpci_shm_region){
                  .present = true,
                  .phys = dev->bar_phys[bar] + off64,
                  .size = len64,
               };
            }
            break;
         }
         default:
            break;
         }
      }
      ptr = next;
   }

   if (!dev->common || !dev->notify_base || !dev->isr) {
      log_err("virtio PCI capabilities incomplete (common %p notify %p isr %p)",
              (void *)dev->common, (void *)dev->notify_base, (void *)dev->isr);
      return ENODEV;
   }
   return 0;
}

/* The PCI device id of a transitional device of the type (one that has
 * the legacy interface as well as the modern one, as QEMU's virtio-blk-pci
 * and virtio-net-pci are by default), or 0 if the type has none.
 */
static unsigned
transitional_device(unsigned device_type)
{
   switch (device_type) {
   case 1: return 0x1000; /* network */
   case 2: return 0x1001; /* block */
   case 3: return 0x1003; /* console */
   case 4: return 0x1005; /* entropy */
   case 5: return 0x1002; /* memory balloon */
   case 8: return 0x1004; /* SCSI */
   case 9: return 0x1009; /* 9P */
   default: return 0;
   }
}

int
vpci_open(struct vpci *dev, unsigned device_type, unsigned instance)
{
   memset(dev, 0, sizeof(*dev));
   dev->irq = -1;

   /* Without a PCI server (it registers /dev/pci), libpci cannot work. */
   if (access("/dev/pci", F_OK)) {
      log_info("no PCI server; looking for a host bridge in the device tree");
      int r = ecam_open(dev, VIRTIO_PCI_VENDOR,
                        VIRTIO_PCI_MODERN_DEVICE(device_type), instance);
      if (!r)
         r = parse_caps(dev);
      if (r)
         vpci_close(dev);
      return r;
   }

   dev->bdf = pci_device_find(instance, VIRTIO_PCI_VENDOR,
                              VIRTIO_PCI_MODERN_DEVICE(device_type),
                              PCI_CCODE_ANY);
   /* Transitional devices have the modern interface too (instances
    * count among those only, if there are no modern devices).
    */
   if (dev->bdf == PCI_BDF_NONE && transitional_device(device_type))
      dev->bdf = pci_device_find(instance, VIRTIO_PCI_VENDOR,
                                 transitional_device(device_type),
                                 PCI_CCODE_ANY);
   if (dev->bdf == PCI_BDF_NONE)
      return ENODEV;

   pci_err_t err;
   dev->hdl = pci_device_attach(dev->bdf, pci_attachFlags_EXCLUSIVE_OWNER, &err);
   if (!dev->hdl) {
      log_err("pci_device_attach failed: %d", err);
      return EBUSY;
   }

   pci_ba_t ba[7];
   int_t nba = 7;
   err = pci_device_read_ba(dev->hdl, &nba, ba, pci_reqType_e_UNSPECIFIED);
   if (err != PCI_ERR_OK) {
      log_err("pci_device_read_ba failed: %d", err);
      vpci_close(dev);
      return EIO;
   }
   for (int i = 0; i < nba; i++) {
      if (ba[i].type != pci_asType_e_MEM || ba[i].bar_num < 0 ||
          ba[i].bar_num >= 6)
         continue;
      /* PCI and CPU physical addresses are the same on the x86 and Arm
       * virtual machines this targets.
       */
      dev->bar_phys[ba[i].bar_num] = ba[i].addr;
      dev->bar_size[ba[i].bar_num] = ba[i].size;
   }

   pci_cmd_t cmd;
   pci_device_read_cmd(dev->bdf, &cmd);
   pci_device_write_cmd(dev->hdl, cmd | PCI_COMMAND_MEMORY | PCI_COMMAND_MASTER,
                        NULL);

   int r = parse_caps(dev);
   if (r) {
      vpci_close(dev);
      return r;
   }

   /* Prefer MSI-X: legacy interrupts are shared on QEMU's PC machine, and
    * edges get lost there.  The PCI server gives all of a device's vectors
    * or none (asking for fewer fails); vector 0 serves configuration
    * changes, and the queues not given one of their own
    * (vpci_setup_queue_vector()).
    */
   const int_t msix_idx = pci_device_find_capid(dev->bdf, CAPID_MSIX);
   pci_cap_t msix = NULL;
   if (msix_idx >= 0) {
      const char *step = "pci_device_read_cap";
      err = pci_device_read_cap(dev->bdf, &msix, (uint_t)msix_idx);
      if (err == PCI_ERR_OK) {
         step = "pci_device_cfg_cap_enable";
         err = pci_device_cfg_cap_enable(dev->hdl, pci_reqType_e_MANDATORY,
                                         msix);
      }
      if (err == PCI_ERR_OK) {
         dev->msix = true;
         cap_msix_unmask_irq_all(dev->hdl, msix);
      } else {
         log_err("cannot enable MSI-X: %s: %s; using the legacy interrupt",
                 step, pci_strerror(err));
      }
   }

   pci_irq_t irq[16];
   int_t nirq = 16;
   if (pci_device_read_irq(dev->hdl, &nirq, irq) == PCI_ERR_OK && nirq > 0) {
      dev->irq = irq[0];
      dev->nirq = (unsigned)nirq < 16 ? (unsigned)nirq : 16;
      for (unsigned i = 0; i < dev->nirq; i++)
         dev->irqs[i] = irq[i];
   }
   dev->msix_cap = msix;

   return 0;
}

void
vpci_close(struct vpci *dev)
{
   if (dev->common)
      wr8(dev->common, CC_DEVICE_STATUS, 0);
   if (dev->common)
      munmap_device_memory((void *)dev->common, dev->common_len);
   if (dev->notify_base)
      munmap_device_memory((void *)dev->notify_base, dev->notify_len);
   if (dev->isr)
      munmap_device_memory((void *)dev->isr, dev->isr_len);
   if (dev->device_cfg)
      munmap_device_memory((void *)dev->device_cfg, dev->device_cfg_len);
   if (dev->hdl)
      pci_device_detach(dev->hdl);
   ecam_close(dev);
   memset(dev, 0, sizeof(*dev));
   dev->irq = -1;
}

int
vpci_negotiate(struct vpci *dev, uint64_t wanted, uint64_t required)
{
   volatile uint8_t *cc = dev->common;

   wr8(cc, CC_DEVICE_STATUS, 0);
   for (unsigned i = 0; rd8(cc, CC_DEVICE_STATUS) != 0 && i < 1000; i++)
      usleep(1000);
   wr8(cc, CC_DEVICE_STATUS, STATUS_ACKNOWLEDGE);
   wr8(cc, CC_DEVICE_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);

   uint64_t offered = 0;
   for (unsigned word = 0; word < 2; word++) {
      wr32(cc, CC_DEVICE_FEATURE_SELECT, word);
      mb();
      offered |= (uint64_t)rd32(cc, CC_DEVICE_FEATURE) << (32 * word);
   }

   const uint64_t features = offered & wanted;
   /* Configuration changes (display events) interrupt on vector 0 too. */
   if (dev->msix) {
      wr16(cc, CC_MSIX_CONFIG, 0);
      mb();
      if (rd16(cc, CC_MSIX_CONFIG) != 0)
         log_err("device refused MSI-X vector 0 for configuration changes");
   }

   if ((features & required) != required) {
      log_err("device lacks required features 0x%" PRIx64 " (offers 0x%" PRIx64 ")",
              required & ~features, offered);
      vpci_fail(dev);
      return ENOTSUP;
   }

   for (unsigned word = 0; word < 2; word++) {
      wr32(cc, CC_DRIVER_FEATURE_SELECT, word);
      mb();
      wr32(cc, CC_DRIVER_FEATURE, (uint32_t)(features >> (32 * word)));
   }
   wr8(cc, CC_DEVICE_STATUS,
       STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK);
   mb();
   if (!(rd8(cc, CC_DEVICE_STATUS) & STATUS_FEATURES_OK)) {
      log_err("device rejected features 0x%" PRIx64, features);
      vpci_fail(dev);
      return ENOTSUP;
   }

   dev->features = features;
   return 0;
}

unsigned
vpci_num_queues(struct vpci *dev)
{
   return rd16(dev->common, CC_NUM_QUEUES);
}

int
vpci_setup_queue(struct vpci *dev, struct vq *vq, uint16_t index,
                 uint16_t max_size)
{
   return vpci_setup_queue_vector(dev, vq, index, max_size, 0);
}

/* Frees a queue that wasn't enabled. */
static void
vq_free(struct vq *vq)
{
   dma_free(vq->ring_mem, vq->ring_size);
   free(vq->cookies);
   memset(vq, 0, sizeof(*vq));
}

int
vpci_setup_queue_vector(struct vpci *dev, struct vq *vq, uint16_t index,
                        uint16_t max_size, uint16_t vector)
{
   volatile uint8_t *cc = dev->common;

   memset(vq, 0, sizeof(*vq));
   if (index >= rd16(cc, CC_NUM_QUEUES))
      return ENOENT;

   wr16(cc, CC_QUEUE_SELECT, index);
   mb();
   uint16_t size = rd16(cc, CC_QUEUE_SIZE);
   if (!size)
      return ENOENT;
   /* Queue sizes are powers of two. */
   while (size > max_size)
      size >>= 1;
   wr16(cc, CC_QUEUE_SIZE, size);

   const size_t desc_size = sizeof(struct vq_desc) * size;
   const size_t avail_size = sizeof(uint16_t) * (3 + size);
   const size_t used_off = (desc_size + avail_size + 3) & ~(size_t)3;
   const size_t used_size =
      sizeof(uint16_t) * 3 + sizeof(struct vq_used_elem) * size;
   vq->ring_size = used_off + used_size;

   uint64_t phys;
   vq->ring_mem = dma_alloc(vq->ring_size, &phys);
   if (!vq->ring_mem)
      return ENOMEM;
   vq->cookies = calloc(size, sizeof(void *));
   if (!vq->cookies) {
      dma_free(vq->ring_mem, vq->ring_size);
      return ENOMEM;
   }

   vq->index = index;
   vq->size = size;
   vq->desc = vq->ring_mem;
   vq->avail = (volatile uint16_t *)((uint8_t *)vq->ring_mem + desc_size);
   vq->used = (volatile uint16_t *)((uint8_t *)vq->ring_mem + used_off);
   vq->num_free = size;
   vq->free_head = 0;
   for (uint16_t i = 0; i < size; i++)
      vq->desc[i].next = (uint16_t)(i + 1);

   const uint16_t notify_off = rd16(cc, CC_QUEUE_NOTIFY_OFF);
   const size_t notify = (size_t)notify_off * dev->notify_mult;
   if (notify + 2 > dev->notify_len) {
      log_err("queue %u notify offset %zu out of range", index, notify);
      vq_free(vq);
      return EIO;
   }
   vq->notify = (volatile uint16_t *)(dev->notify_base + notify);

   if (dev->msix) {
      wr16(cc, CC_QUEUE_MSIX_VECTOR, vector);
      mb();
      if (rd16(cc, CC_QUEUE_MSIX_VECTOR) != vector) {
         log_err("queue %u: device refused MSI-X vector %u", index, vector);
         vq_free(vq);
         return EIO;
      }
   }

   wr64(cc, CC_QUEUE_DESC, phys);
   wr64(cc, CC_QUEUE_DRIVER, phys + desc_size);
   wr64(cc, CC_QUEUE_DEVICE, phys + used_off);
   mb();
   wr16(cc, CC_QUEUE_ENABLE, 1);
   return 0;
}

void
vpci_driver_ok(struct vpci *dev)
{
   wr8(dev->common, CC_DEVICE_STATUS,
       STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK |
          STATUS_DRIVER_OK);
   mb();
}

void
vpci_fail(struct vpci *dev)
{
   wr8(dev->common, CC_DEVICE_STATUS,
       rd8(dev->common, CC_DEVICE_STATUS) | STATUS_FAILED);
}

uint8_t
vpci_isr(struct vpci *dev)
{
   return rd8(dev->isr, 0);
}

void
vpci_read_device_cfg(struct vpci *dev, size_t offset, void *data,
                     size_t size)
{
   uint8_t *out = data;
   for (size_t i = 0; i < size; i += 4) {
      const uint32_t v = rd32(dev->device_cfg, offset + i);
      memcpy(out + i, &v, size - i < 4 ? size - i : 4);
   }
}

void
vpci_write_device_cfg32(struct vpci *dev, size_t offset, uint32_t value)
{
   wr32(dev->device_cfg, offset, value);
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

   /* avail: flags, idx, ring[] */
   vq->avail[2 + (vq->avail_idx % vq->size)] = head;
   mb();
   vq->avail_idx++;
   vq->avail[1] = vq->avail_idx;
   return true;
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

void
vq_kick(struct vq *vq)
{
   io_wmb();
   /* Unless the device asked not to be notified. */
   if (!(vq->used[0] & 0x1))
      *vq->notify = vq->index;
}

void *
vq_get_used(struct vq *vq, uint32_t *len)
{
   mb();
   if (vq->last_used == vq->used[1])
      return NULL;

   volatile struct vq_used_elem *ring =
      (volatile struct vq_used_elem *)(vq->used + 2);
   const struct vq_used_elem e = {
      .id = ring[vq->last_used % vq->size].id,
      .len = ring[vq->last_used % vq->size].len,
   };
   vq->last_used++;
   if (e.id >= vq->size)
      return NULL;

   /* Return the chain to the free list. */
   uint16_t idx = (uint16_t)e.id;
   unsigned count = 1;
   while (vq->desc[idx].flags & VQ_DESC_F_NEXT) {
      idx = vq->desc[idx].next;
      count++;
   }
   vq->desc[idx].next = vq->free_head;
   vq->free_head = (uint16_t)e.id;
   vq->num_free += count;

   void *cookie = vq->cookies[e.id];
   vq->cookies[e.id] = NULL;
   if (len)
      *len = e.len;
   return cookie;
}
