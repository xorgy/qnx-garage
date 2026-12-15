/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */
/* For gpu_test.c, whose device has no masks. */
#define cap_msix_unmask_irq_entry(hdl, cap, entry) PCI_ERR_OK
