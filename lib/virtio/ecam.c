/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * PCI access without a PCI server, for images that have none (such as
 * mkqnximage's for QEMU's Arm "virt" machine): finds the generic ECAM host
 * bridge in the device tree, maps the device's configuration space, assigns
 * its BARs from the bridge's memory windows, and looks its legacy
 * interrupt up in the bridge's interrupt-map.
 *
 * The device must be on the bridge's first bus, as on "virt", and nothing
 * but drivers using this may be managing the bridge.  Those of several
 * devices assign their BARs each without knowing of the others': each
 * device's go in a part of each window of its own, by its slot.
 */

#include "ecam.h"

#include <errno.h>
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syspage.h>

#include <libfdt.h>

#include "log.h"

#define PCI_CFG_VENDOR 0x00
#define PCI_CFG_COMMAND 0x04
#define PCI_CFG_BAR0 0x10
#define PCI_CFG_INTERRUPT_PIN 0x3d

#define PCI_COMMAND_MEMORY 0x0002
#define PCI_COMMAND_MASTER 0x0004

#define PCI_BAR_IO 0x1
#define PCI_BAR_TYPE_64 0x4
#define PCI_BAR_PREFETCH 0x8

/* Bits 24-25 of the first cell of a PCI address (phys.hi). */
#define PCI_SPACE_MEM32 0x2
#define PCI_SPACE_MEM64 0x3

struct window {
   bool present;
   uint64_t pci;  /* bus address */
   uint64_t cpu;  /* CPU physical address */
   uint64_t size;
   uint64_t next; /* first free bus address */
};

static uint64_t
read_cells(const fdt32_t *cells, int count)
{
   uint64_t v = 0;
   for (int i = 0; i < count; i++)
      v = (v << 32) | fdt32_to_cpu(cells[i]);
   return v;
}

/* Copies the device tree that startup left in memory (the "fdt" entry of
 * the syspage's address space list).
 */
static void *
load_fdt(void)
{
   const struct asinfo_entry *as = SYSPAGE_ENTRY(asinfo);
   const unsigned count =
      _syspage_ptr->asinfo.entry_size / sizeof(struct asinfo_entry);
   const char *strings = SYSPAGE_ENTRY(strings)->data;

   for (unsigned i = 0; i < count; i++) {
      if (strcmp(strings + as[i].name, "fdt"))
         continue;
      const size_t size = as[i].end - as[i].start + 1;
      void *map = mmap_device_memory(NULL, size, PROT_READ, 0, as[i].start);
      if (map == MAP_FAILED)
         return NULL;
      void *copy = NULL;
      if (!fdt_check_header(map) && fdt_totalsize(map) <= size) {
         copy = malloc(fdt_totalsize(map));
         if (copy)
            memcpy(copy, map, fdt_totalsize(map));
      }
      munmap_device_memory(map, size);
      return copy;
   }
   return NULL;
}

/* An interrupt specifier in the interrupt controller node's format, as an
 * interrupt number: for Arm GICs, the INTID.
 */
static int
gic_intid(const void *fdt, int ic, const fdt32_t *spec, int cells)
{
   if (fdt_node_check_compatible(fdt, ic, "arm,cortex-a15-gic") &&
       fdt_node_check_compatible(fdt, ic, "arm,gic-v3") &&
       fdt_node_check_compatible(fdt, ic, "arm,gic-400")) {
      log_err("interrupt-map points to an interrupt controller other than a GIC");
      return -1;
   }
   if (cells < 2)
      return -1;
   const uint32_t type = fdt32_to_cpu(spec[0]);
   const uint32_t num = fdt32_to_cpu(spec[1]);
   switch (type) {
   case 0: return (int)num + 32; /* SPI */
   case 1: return (int)num + 16; /* PPI */
   default: return -1;
   }
}

/* Looks up the interrupt of pin (1-4) of device dev on the bridge's first
 * bus.  Returns it, or -1.
 */
static int
map_interrupt(const void *fdt, int node, unsigned bus, unsigned dev,
              unsigned pin)
{
   int len;
   const fdt32_t *mask = fdt_getprop(fdt, node, "interrupt-map-mask", &len);
   const fdt32_t *map = fdt_getprop(fdt, node, "interrupt-map", &len);
   if (!map)
      return -1;
   const int map_cells = len / 4;

   /* The child unit address is a PCI address (3 cells), then the pin. */
   const uint32_t child[4] = {(bus << 16) | (dev << 11), 0, 0, pin};
   uint32_t key[4];
   for (int i = 0; i < 4; i++)
      key[i] = child[i] & (mask ? fdt32_to_cpu(mask[i]) : ~0u);

   for (int i = 0; i + 5 <= map_cells;) {
      const fdt32_t *e = map + i;
      const int ic = fdt_node_offset_by_phandle(fdt, fdt32_to_cpu(e[4]));
      if (ic < 0)
         return -1;
      int plen;
      const fdt32_t *pac = fdt_getprop(fdt, ic, "#address-cells", &plen);
      const fdt32_t *pic = fdt_getprop(fdt, ic, "#interrupt-cells", &plen);
      const int parent_addr = pac ? (int)fdt32_to_cpu(*pac) : 0;
      const int parent_irq = pic ? (int)fdt32_to_cpu(*pic) : 1;
      const int entry = 5 + parent_addr + parent_irq;
      if (i + entry > map_cells)
         return -1;

      bool match = true;
      for (int j = 0; j < 4; j++)
         match &= fdt32_to_cpu(e[j]) == key[j];
      if (match)
         return gic_intid(fdt, ic, e + 5 + parent_addr, parent_irq);
      i += entry;
   }
   return -1;
}

static inline uint32_t
cfg_rd32(volatile uint8_t *cfg, unsigned off)
{
   return *(volatile uint32_t *)(cfg + off);
}

static inline void
cfg_wr32(volatile uint8_t *cfg, unsigned off, uint32_t v)
{
   *(volatile uint32_t *)(cfg + off) = v;
}

/* The part of a window for the BARs of the device in slot (of 32). */
static void
window_slice(struct window *w, unsigned slot)
{
   const uint64_t size = w->size / 32;
   w->pci += slot * size;
   w->cpu += slot * size;
   w->size = size;
   w->next = w->pci;
}

static bool
alloc_bar(struct window *w, uint64_t size, uint64_t *pci)
{
   if (!w->present)
      return false;
   const uint64_t base = (w->next + size - 1) & ~(size - 1);
   if (base + size > w->pci + w->size)
      return false;
   *pci = base;
   w->next = base + size;
   return true;
}

/* Sizes the BARs and places them in the windows.  Memory decoding must be
 * off.
 */
static int
assign_bars(struct vpci *dev, struct window *mem32, struct window *mem64)
{
   volatile uint8_t *cfg = dev->ecam_cfg;

   for (unsigned i = 0; i < 6; i++) {
      const unsigned off = PCI_CFG_BAR0 + 4 * i;
      const uint32_t orig = cfg_rd32(cfg, off);
      if (orig & PCI_BAR_IO)
         continue;
      const bool is64 = orig & PCI_BAR_TYPE_64;

      /* Unimplemented BARs read back as zero. */
      cfg_wr32(cfg, off, 0xffffffff);
      uint64_t mask = cfg_rd32(cfg, off) & ~0xfull;
      if (is64) {
         cfg_wr32(cfg, off + 4, 0xffffffff);
         mask |= (uint64_t)cfg_rd32(cfg, off + 4) << 32;
      }
      if (!mask) {
         if (is64)
            i++;
         continue;
      }
      if (!is64)
         mask |= 0xffffffff00000000ull;
      const uint64_t size = ~mask + 1;

      /* 64-bit BARs go in the 64-bit window where there is one. */
      struct window *w = is64 && mem64->present ? mem64 : mem32;
      uint64_t pci;
      if (!alloc_bar(w, size, &pci) &&
          !(is64 && w != mem32 && alloc_bar(w = mem32, size, &pci))) {
         log_err("no room for BAR %u (%" PRIu64 " bytes)", i, size);
         return ENOSPC;
      }
      cfg_wr32(cfg, off, (uint32_t)pci);
      if (is64)
         cfg_wr32(cfg, off + 4, (uint32_t)(pci >> 32));

      dev->bar_phys[i] = w->cpu + (pci - w->pci);
      dev->bar_size[i] = size;
      log_info("BAR %u: %" PRIu64 " KiB at 0x%" PRIx64, i, size >> 10,
               dev->bar_phys[i]);
      if (is64)
         i++;
   }
   return 0;
}

int
ecam_open(struct vpci *dev, uint16_t vendor, uint16_t device,
          unsigned instance)
{
   void *fdt = load_fdt();
   if (!fdt) {
      log_err("no PCI server, and no device tree to find a host bridge in");
      return ENODEV;
   }

   int ret = ENODEV;
   const int node = fdt_node_offset_by_compatible(fdt, -1,
                                                  "pci-host-ecam-generic");
   if (node < 0) {
      log_err("no PCI server, and no generic ECAM host bridge in the device tree");
      goto out;
   }

   const int parent = fdt_parent_offset(fdt, node);
   const int pac = fdt_address_cells(fdt, parent);
   const int psc = fdt_size_cells(fdt, parent);
   const int csc = fdt_size_cells(fdt, node);
   int len;
   const fdt32_t *reg = fdt_getprop(fdt, node, "reg", &len);
   if (!reg || len < 4 * (pac + psc)) {
      log_err("host bridge without reg");
      goto out;
   }
   const uint64_t ecam = read_cells(reg, pac);

   unsigned bus = 0;
   const fdt32_t *bus_range = fdt_getprop(fdt, node, "bus-range", &len);
   if (bus_range && len >= 8)
      bus = fdt32_to_cpu(bus_range[0]);

   struct window mem32 = {0}, mem64 = {0};
   const fdt32_t *ranges = fdt_getprop(fdt, node, "ranges", &len);
   const int entry = 3 + pac + csc;
   for (int i = 0; ranges && (i + 1) * entry * 4 <= len; i++) {
      const fdt32_t *e = ranges + i * entry;
      const unsigned space = (fdt32_to_cpu(e[0]) >> 24) & 3;
      struct window *w = space == PCI_SPACE_MEM64   ? &mem64
                         : space == PCI_SPACE_MEM32 ? &mem32
                                                    : NULL;
      if (!w || w->present)
         continue;
      w->present = true;
      w->pci = read_cells(e + 1, 2);
      w->cpu = read_cells(e + 3, pac);
      w->size = read_cells(e + 3 + pac, csc);
      w->next = w->pci;
   }
   if (!mem32.present && !mem64.present) {
      log_err("host bridge without memory windows");
      goto out;
   }

   /* Find the device on the first bus. */
   const size_t bus_size = 1u << 20;
   volatile uint8_t *bus_cfg =
      mmap_device_memory(NULL, bus_size, PROT_READ | PROT_WRITE | PROT_NOCACHE,
                         0, ecam + ((uint64_t)bus << 20));
   if (bus_cfg == MAP_FAILED) {
      log_err("cannot map the configuration space at 0x%" PRIx64, ecam);
      goto out;
   }
   int slot = -1;
   unsigned seen = 0;
   for (unsigned d = 0; d < 32 && slot < 0; d++) {
      const uint32_t id = cfg_rd32(bus_cfg + (d << 15), PCI_CFG_VENDOR);
      if ((id & 0xffff) == vendor && (id >> 16) == device && seen++ == instance)
         slot = (int)d;
   }
   munmap_device_memory((void *)bus_cfg, bus_size);
   if (slot < 0)
      goto out;

   dev->ecam_cfg = mmap_device_memory(NULL, 4096,
                                      PROT_READ | PROT_WRITE | PROT_NOCACHE, 0,
                                      ecam + ((uint64_t)bus << 20) +
                                         ((uint64_t)slot << 15));
   if (dev->ecam_cfg == MAP_FAILED) {
      dev->ecam_cfg = NULL;
      goto out;
   }
   dev->bdf = PCI_BDF(bus, (unsigned)slot, 0);

   /* Nothing assigned the BARs (no firmware enumerates PCI before QNX on
    * "virt"), so do it with decoding off, in the device's part of the
    * windows.
    */
   window_slice(&mem32, (unsigned)slot);
   window_slice(&mem64, (unsigned)slot);
   volatile uint16_t *command = (volatile uint16_t *)(dev->ecam_cfg + PCI_CFG_COMMAND);
   *command &= ~(PCI_COMMAND_MEMORY | PCI_COMMAND_MASTER);
   ret = assign_bars(dev, &mem32, &mem64);
   if (ret)
      goto out;
   *command |= PCI_COMMAND_MEMORY | PCI_COMMAND_MASTER;

   const unsigned pin = dev->ecam_cfg[PCI_CFG_INTERRUPT_PIN];
   dev->irq = pin ? map_interrupt(fdt, node, bus, (unsigned)slot, pin) : -1;
   ret = 0;

out:
   if (ret && dev->ecam_cfg) {
      munmap_device_memory((void *)dev->ecam_cfg, 4096);
      dev->ecam_cfg = NULL;
   }
   free(fdt);
   return ret;
}

void
ecam_close(struct vpci *dev)
{
   if (dev->ecam_cfg) {
      volatile uint16_t *command =
         (volatile uint16_t *)(dev->ecam_cfg + PCI_CFG_COMMAND);
      *command &= ~PCI_COMMAND_MASTER;
      munmap_device_memory((void *)dev->ecam_cfg, 4096);
      dev->ecam_cfg = NULL;
   }
}
