/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What devg-virtgpu reads from a display's EDID.
 */

#ifndef VGQ_EDID_H
#define VGQ_EDID_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "virtgpu_qnx.h"

/* Fills the EDID-derived fields of display (make, name, serial, physical
 * size, refresh rates, subpixel layout) and returns whether the EDID was
 * valid.  Fields the EDID does not give are left as they are.
 */
bool edid_parse(const uint8_t *edid, size_t size,
                struct virtgpu_qnx_display *display);

#endif
