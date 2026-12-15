/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What vpci.h and gpu.c use of QNX's libpci, for gpu_test.c.
 */

#ifndef STUB_PCI_H
#define STUB_PCI_H

#include <stdint.h>

typedef uint32_t pci_bdf_t;
typedef void *pci_devhdl_t;
typedef void *pci_cap_t;
typedef int pci_err_t;
#define PCI_ERR_OK 0
#define PCI_BUS(bdf) ((bdf) >> 8)
#define PCI_DEV(bdf) (((bdf) >> 3) & 0x1f)
#define PCI_FUNC(bdf) ((bdf)&7)
#define pci_strerror(err) "error"

#endif
