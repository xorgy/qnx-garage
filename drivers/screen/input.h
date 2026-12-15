/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What screen-input's parts share: the devices and what each holds, and
 * giving Screen events.  input.c has the devices, Screen and pointers;
 * input_keys.c, keyboards; input_touch.c, touch screens and touchpads.
 */

#ifndef INPUT_H
#define INPUT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <screen/screen.h>

#include "service.h"
#include "vinput_qnx.h"

#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))

/* evdev's (linux/input-event-codes.h) */
enum {
   EV_SYN = 0,
   EV_KEY = 1,
   EV_REL = 2,
   EV_ABS = 3,
   EV_MSC = 4,
   EV_LED = 0x11,
   SYN_REPORT = 0,
   SYN_DROPPED = 3,
   REL_X = 0,
   REL_Y = 1,
   REL_HWHEEL = 6,
   REL_WHEEL = 8,
   REL_WHEEL_HI_RES = 11,
   REL_HWHEEL_HI_RES = 12,
   ABS_X = 0,
   ABS_Y = 1,
   ABS_MT_SLOT = 0x2f,
   ABS_MT_POSITION_X = 0x35,
   ABS_MT_POSITION_Y = 0x36,
   ABS_MT_TRACKING_ID = 0x39,
   LED_NUML = 0,
   LED_CAPSL = 1,
   LED_SCROLLL = 2,
   BTN_LEFT = 0x110,
   BTN_RIGHT = 0x111,
   BTN_MIDDLE = 0x112,
   BTN_SIDE = 0x113,
   BTN_EXTRA = 0x114,
   INPUT_PROP_POINTER = 0,
};

/* QEMU's keyboard with keysyms=on: what the key that follows types (X11
 * keysyms, as hw/input/virtio-input-hid.c gives them)
 */
enum {
   MSC_QEMU_KEYSYM = 6,
   MSC_QEMU_KEYCAP = 7,
};

enum kind { KEYBOARD, POINTER, MOUSE, TOUCH, TOUCHPAD };

/* Contacts a device has at once (ABS_MT_SLOT's values): as many as Screen
 * takes from an input provider (it refuses touch ids past 15, with EINVAL).
 * QEMU's devices have 11.
 */
#define MAX_SLOTS 16

struct slot {
   int id; /* tracking id, or -1 */
   int x, y;
   bool began, moved;
};

struct device {
   int fd; /* or -1: there's none of this number */
   bool unusable; /* there's one, of nothing Screen takes */
   enum kind kind;
   char name[64];
   int min[2], max[2];
   int units_per_mm; /* touchpads */
   bool hi_res_wheel;
   screen_device_t screen;
   struct vinput_qnx_event pending[64];
   size_t pending_bytes;

   /* keyboards */
   bool keysyms;            /* QEMU says what keys type (and the locks) */
   uint32_t keysym, keycap; /* what the next key types, if said */
   uint8_t down[256 / 8];   /* the keys held */
   uint32_t down_cap[256], down_sym[256]; /* what they were (for releases) */
   int mods;                /* the modifiers its keys hold (KEYMOD_*) */
   int locks;               /* its locks (KEYMOD_*_LOCK) */
   bool locks_said;         /* QEMU's said them (with a host keymap) */

   /* pointers */
   int buttons;
   int wheel, hwheel; /* this report's */
   int hi_res[2]; /* what's left of a step (120ths; vertical, horizontal) */
   bool moved;

   /* touch */
   int slot; /* or -1: one past MAX_SLOTS */
   struct slot slots[MAX_SLOTS];
   bool pair; /* touchpads: two fingers down, at center, this far apart */
   int pair_ids[2]; /* which fingers */
   double center[2], spread;
   double scroll[2], zoom; /* fractions of wheel steps */
};

extern bool verbose;
extern int pointer[2]; /* where the pointer is, on the display */
extern int modifiers;  /* KEYMOD_*: the keyboards' modifiers and locks */
/* (an event of each kind, with all of its properties set each time) */
extern screen_event_t key_ev, pointer_ev, touch_ev;

/* CLOCK_MONOTONIC */
uint64_t now_ns(void);

/* The size of what's shown of the display, which absolute devices span. */
void shown(int size[2]);
/* An absolute axis' value as a position on what's shown (of size). */
int scale(const struct device *d, int i, int value, const int size[2]);

/* Injects ev, its kind's own properties set, as type (while there's a
 * Screen to).
 */
void inject(screen_event_t ev, const struct device *d, int type);
void pointer_event(const struct device *d, int wheel, int hwheel);

/* Keyboards (input_keys.c). */
extern int repeat_delay_ms, repeat_rate;
void keyboard_event(struct device *d, struct device *devices, int n,
                    const struct vinput_qnx_event *e);
/* Repeats the key held, if it's time; the ms until it's next (-1: none). */
int key_repeat(void);

/* Touch screens and touchpads (input_touch.c). */
void contact_event(struct device *d, const struct vinput_qnx_event *e);
void touch_event(const struct device *d, int type, int id, const struct slot *t);

#endif /* INPUT_H */
