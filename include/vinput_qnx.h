/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The interface of devi-virtio-input, the QNX resource manager for
 * virtio-input devices (QEMU's virtio-keyboard, virtio-tablet,
 * virtio-multitouch and so on), to its clients.
 *
 * Each device is VINPUT_QNX_PATH followed by its number, in the order the
 * devices are found.  As with Linux's evdev, which virtio-input carries:
 *
 * - read() returns whole struct vinput_qnx_event, oldest first: each open
 *   gets every event from the time it opened.  Without O_NONBLOCK, read()
 *   blocks until there is one; with it, it fails with EAGAIN.
 * - An open that falls too far behind loses the oldest events, and reads
 *   an event of type 0 (EV_SYN), code 3 (SYN_DROPPED) where they were
 *   (the device may send one too, if it ran out of buffers).  The events
 *   after it may start within a report: ignore those up to the next
 *   EV_SYN, SYN_REPORT.  What was held before (keys, buttons, touches) may
 *   have been released since, and nothing here says: take it as released.
 * - poll() and select() say when there are events to read.
 * - DCMD_VINPUT_CONFIG reads the device's configuration (its name, which
 *   events it sends, the ranges of its axes).
 */

#ifndef VINPUT_QNX_H
#define VINPUT_QNX_H

#include <stdint.h>

#include <devctl.h>

#define VINPUT_QNX_PATH "/dev/virtio-input"

/* As virtio-input has it: Linux's input event, little endian. */
struct vinput_qnx_event {
   uint16_t type;
   uint16_t code;
   uint32_t value;
};

/* struct vinput_qnx_config::select (with subsel) */
#define VINPUT_QNX_CFG_ID_NAME 0x01   /* the name, a string */
#define VINPUT_QNX_CFG_ID_SERIAL 0x02 /* a string */
#define VINPUT_QNX_CFG_ID_DEVIDS 0x03 /* bustype, vendor, product, version */
#define VINPUT_QNX_CFG_PROP_BITS 0x10 /* INPUT_PROP_*, a bitmap */
#define VINPUT_QNX_CFG_EV_BITS 0x11   /* the codes of event type subsel */
#define VINPUT_QNX_CFG_ABS_INFO 0x12  /* absolute axis subsel */

/* Input: select and subsel; output: size bytes of u (none: not there).
 * The layout of virtio-input's configuration space.
 */
struct vinput_qnx_config {
   uint8_t select;
   uint8_t subsel;
   uint8_t size;
   uint8_t reserved[5];
   union {
      char string[128];
      uint8_t bitmap[128];
      struct {
         uint32_t min;
         uint32_t max;
         uint32_t fuzz;
         uint32_t flat;
         uint32_t res;
      } abs;
      struct {
         uint16_t bustype;
         uint16_t vendor;
         uint16_t product;
         uint16_t version;
      } ids;
   } u;
};

#define DCMD_VINPUT_CONFIG                                                   \
   __DIOTF(_DCMD_MISC, 0x780, struct vinput_qnx_config)

#endif /* VINPUT_QNX_H */
