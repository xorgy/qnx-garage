/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 */

#ifndef VGQ_ECAM_H
#define VGQ_ECAM_H

#include "vpci.h"

/* Finds the instance'th vendor:device on the device tree's generic ECAM
 * host bridge, maps its configuration space into dev->ecam_cfg, assigns its
 * BARs (dev->bar_phys and bar_size) and finds its legacy interrupt
 * (dev->irq).  Returns 0 or an errno value.
 */
int ecam_open(struct vpci *dev, uint16_t vendor, uint16_t device,
              unsigned instance);
void ecam_close(struct vpci *dev);

#endif
