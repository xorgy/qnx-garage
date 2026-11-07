/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screen-input: QNX Screen's input from devi-virtio-input's devices
 * (/dev/virtio-input<N>, evdev events), as a Screen input provider
 * (SCREEN_INPUT_PROVIDER_CONTEXT, screen_inject_event()): what Screen's own
 * input (io-hid) would give it from real devices.
 *
 * - keyboards: keyboard events with the key's USB scan code, its cap and
 *   symbol and the modifiers held, repeated while held.  The cap and
 *   symbol are what the key types in the host's layout where QEMU's
 *   keyboard says (virtio-keyboard's keysyms=on, which gives the host's
 *   lock state too), else a US layout's;
 * - tablets (absolute pointers) and mice: pointer events at the position,
 *   with buttons and wheels;
 * - touch screens: multitouch touch, move and release events;
 * - touchpads (two fingers, as QEMU's virtio-touchpad gives the host's
 *   touchpad gestures): their moving together scrolls (wheel events where
 *   the pointer is, both ways), and spreading or closing zooms (Ctrl and
 *   the wheel, as a pinch is elsewhere: Screen has no gestures that go
 *   on).
 *
 * Positions are of what the host's window shows of the first display: its
 * top left, of the host window's size (as devg-virtgpu says, and as
 * screen-wm keeps the display), which absolute devices span.
 *
 *   screen-input [-v] [-r DELAY,RATE]
 *
 * -r sets key repeat: after DELAY ms, RATE times a second (default 600,25;
 * 0 for none).  Runs until killed; -v logs each device and event.  Screen
 * must be running (with `input = none`, or none of its own for these
 * devices).
 */

#include <devctl.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <screen/screen.h>
#include <sys/keycodes.h>

#include "vinput_qnx.h"
#include "virtgpu_qnx.h"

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

/* ----- keys --------------------------------------------------------------- */

/* An evdev key: its USB HID usage (Screen's scan code), and its cap and
 * symbols in a US layout: unshifted (the cap too) and shifted, or a
 * special key.
 */
struct key {
   uint8_t usage;
   uint32_t cap, shifted;
   uint32_t numlock; /* keypad keys: with Num Lock on */
};

#define K(code, usage, cap, shifted) [code] = {usage, cap, shifted, 0}
#define KP(code, usage, cap, num) [code] = {usage, cap, cap, num}
#define FN(code, usage, n)                                                   \
   [code] = {usage, KEYCODE_PC_KEYS + 0xbd + (n), KEYCODE_PC_KEYS + 0xbd + (n), 0}
static const struct key keys[256] = {
   K(1, 0x29, KEYCODE_ESCAPE, KEYCODE_ESCAPE),
   K(2, 0x1e, '1', '!'), K(3, 0x1f, '2', '@'), K(4, 0x20, '3', '#'), K(5, 0x21, '4', '$'),
   K(6, 0x22, '5', '%'), K(7, 0x23, '6', '^'), K(8, 0x24, '7', '&'), K(9, 0x25, '8', '*'),
   K(10, 0x26, '9', '('), K(11, 0x27, '0', ')'), K(12, 0x2d, '-', '_'), K(13, 0x2e, '=', '+'),
   K(14, 0x2a, KEYCODE_BACKSPACE, KEYCODE_BACKSPACE), K(15, 0x2b, KEYCODE_TAB, KEYCODE_BACK_TAB),
   K(16, 0x14, 'q', 'Q'), K(17, 0x1a, 'w', 'W'), K(18, 0x08, 'e', 'E'), K(19, 0x15, 'r', 'R'),
   K(20, 0x17, 't', 'T'), K(21, 0x1c, 'y', 'Y'), K(22, 0x18, 'u', 'U'), K(23, 0x0c, 'i', 'I'),
   K(24, 0x12, 'o', 'O'), K(25, 0x13, 'p', 'P'), K(26, 0x2f, '[', '{'), K(27, 0x30, ']', '}'),
   K(28, 0x28, KEYCODE_RETURN, KEYCODE_RETURN), K(29, 0xe0, KEYCODE_LEFT_CTRL, KEYCODE_LEFT_CTRL),
   K(30, 0x04, 'a', 'A'), K(31, 0x16, 's', 'S'), K(32, 0x07, 'd', 'D'), K(33, 0x09, 'f', 'F'),
   K(34, 0x0a, 'g', 'G'), K(35, 0x0b, 'h', 'H'), K(36, 0x0d, 'j', 'J'), K(37, 0x0e, 'k', 'K'),
   K(38, 0x0f, 'l', 'L'), K(39, 0x33, ';', ':'), K(40, 0x34, '\'', '"'), K(41, 0x35, '`', '~'),
   K(42, 0xe1, KEYCODE_LEFT_SHIFT, KEYCODE_LEFT_SHIFT), K(43, 0x31, '\\', '|'),
   K(44, 0x1d, 'z', 'Z'), K(45, 0x1b, 'x', 'X'), K(46, 0x06, 'c', 'C'), K(47, 0x19, 'v', 'V'),
   K(48, 0x05, 'b', 'B'), K(49, 0x11, 'n', 'N'), K(50, 0x10, 'm', 'M'), K(51, 0x36, ',', '<'),
   K(52, 0x37, '.', '>'), K(53, 0x38, '/', '?'),
   K(54, 0xe5, KEYCODE_RIGHT_SHIFT, KEYCODE_RIGHT_SHIFT),
   K(55, 0x55, KEYCODE_KP_MULTIPLY, KEYCODE_KP_MULTIPLY),
   K(56, 0xe2, KEYCODE_LEFT_ALT, KEYCODE_LEFT_ALT), K(57, 0x2c, ' ', ' '),
   K(58, 0x39, KEYCODE_CAPS_LOCK, KEYCODE_CAPS_LOCK),
   FN(59, 0x3a, 1), FN(60, 0x3b, 2), FN(61, 0x3c, 3), FN(62, 0x3d, 4), FN(63, 0x3e, 5),
   FN(64, 0x3f, 6), FN(65, 0x40, 7), FN(66, 0x41, 8), FN(67, 0x42, 9), FN(68, 0x43, 10),
   K(69, 0x53, KEYCODE_NUM_LOCK, KEYCODE_NUM_LOCK),
   K(70, 0x47, KEYCODE_SCROLL_LOCK, KEYCODE_SCROLL_LOCK),
   KP(71, 0x5f, KEYCODE_KP_HOME, '7'), KP(72, 0x60, KEYCODE_KP_UP, '8'),
   KP(73, 0x61, KEYCODE_KP_PG_UP, '9'), K(74, 0x56, KEYCODE_KP_MINUS, KEYCODE_KP_MINUS),
   KP(75, 0x5c, KEYCODE_KP_LEFT, '4'), KP(76, 0x5d, KEYCODE_KP_FIVE, '5'),
   KP(77, 0x5e, KEYCODE_KP_RIGHT, '6'), K(78, 0x57, KEYCODE_KP_PLUS, KEYCODE_KP_PLUS),
   KP(79, 0x59, KEYCODE_KP_END, '1'), KP(80, 0x5a, KEYCODE_KP_DOWN, '2'),
   KP(81, 0x5b, KEYCODE_KP_PG_DOWN, '3'), KP(82, 0x62, KEYCODE_KP_INSERT, '0'),
   KP(83, 0x63, KEYCODE_KP_DELETE, '.'),
   K(85, 0x94, 0, 0), /* zenkaku/hankaku */
   K(86, 0x64, '\\', '|'), /* (the 102nd key) */
   FN(87, 0x44, 11), FN(88, 0x45, 12),
   K(89, 0x87, '\\', '_'), /* ro */
   K(92, 0x8a, 0, 0), K(93, 0x88, 0, 0), K(94, 0x8b, 0, 0), /* henkan, kana, muhenkan */
   K(96, 0x58, KEYCODE_KP_ENTER, KEYCODE_KP_ENTER),
   K(97, 0xe4, KEYCODE_RIGHT_CTRL, KEYCODE_RIGHT_CTRL),
   K(98, 0x54, KEYCODE_KP_DIVIDE, KEYCODE_KP_DIVIDE), K(99, 0x46, KEYCODE_PRINT, KEYCODE_SYSREQ),
   K(100, 0xe6, KEYCODE_RIGHT_ALT, KEYCODE_RIGHT_ALT),
   K(102, 0x4a, KEYCODE_HOME, KEYCODE_HOME), K(103, 0x52, KEYCODE_UP, KEYCODE_UP),
   K(104, 0x4b, KEYCODE_PG_UP, KEYCODE_PG_UP), K(105, 0x50, KEYCODE_LEFT, KEYCODE_LEFT),
   K(106, 0x4f, KEYCODE_RIGHT, KEYCODE_RIGHT), K(107, 0x4d, KEYCODE_END, KEYCODE_END),
   K(108, 0x51, KEYCODE_DOWN, KEYCODE_DOWN), K(109, 0x4e, KEYCODE_PG_DOWN, KEYCODE_PG_DOWN),
   K(110, 0x49, KEYCODE_INSERT, KEYCODE_INSERT), K(111, 0x4c, KEYCODE_DELETE, KEYCODE_DELETE),
   K(113, 0x7f, KEYCODE_MUTE, KEYCODE_MUTE), K(114, 0x81, KEYCODE_VOLUME_DOWN, KEYCODE_VOLUME_DOWN),
   K(115, 0x80, KEYCODE_VOLUME_UP, KEYCODE_VOLUME_UP), K(116, 0x66, KEYCODE_POWER, KEYCODE_POWER),
   K(117, 0x67, '=', '='), K(119, 0x48, KEYCODE_PAUSE, KEYCODE_BREAK),
   K(121, 0x85, ',', ','), /* the keypad's comma */
   K(122, 0x90, 0, 0), K(123, 0x91, 0, 0), /* hangeul, hanja */
   K(124, 0x89, '\\', '|'), /* yen */
   K(125, 0xe3, KEYCODE_LEFT_HYPER, KEYCODE_LEFT_HYPER),
   K(126, 0xe7, KEYCODE_RIGHT_HYPER, KEYCODE_RIGHT_HYPER),
   K(127, 0x65, KEYCODE_MENU, KEYCODE_MENU),
   FN(183, 0x68, 13), FN(184, 0x69, 14), FN(185, 0x6a, 15), FN(186, 0x6b, 16),
   FN(187, 0x6c, 17), FN(188, 0x6d, 18), FN(189, 0x6e, 19), FN(190, 0x6f, 20),
   FN(191, 0x70, 21), FN(192, 0x71, 22), FN(193, 0x72, 23), FN(194, 0x73, 24),
};
#undef K
#undef KP
#undef FN

/* An X11 keysym (as QEMU gives them) as Screen's symbol or cap: a
 * character's code point, or one of sys/keycodes.h's KEYCODE_*; 0 if none.
 */
static uint32_t
screen_sym(uint32_t keysym)
{
   if ((keysym >= 0x20 && keysym <= 0x7e) || (keysym >= 0xa0 && keysym <= 0xff))
      return keysym;
   if ((keysym & 0xff000000) == 0x01000000)
      return keysym & 0xffffff;
   if (keysym >= 0xffb0 && keysym <= 0xffb9) /* the keypad's digits */
      return '0' + (keysym - 0xffb0);
   switch (keysym) {
   case 0xffae: return '.'; /* KP_Decimal */
   case 0xffac: return ','; /* KP_Separator */
   case 0xff80: return ' '; /* KP_Space */
   case 0xffbd: return '='; /* KP_Equal */
   /* the keypad without Num Lock: Screen names those keys by their digits */
   case 0xff95: return KEYCODE_KP_HOME;
   case 0xff96: return KEYCODE_KP_LEFT;
   case 0xff97: return KEYCODE_KP_UP;
   case 0xff98: return KEYCODE_KP_RIGHT;
   case 0xff99: return KEYCODE_KP_DOWN;
   case 0xff9a: return KEYCODE_KP_PG_UP;
   case 0xff9b: return KEYCODE_KP_PG_DOWN;
   case 0xff9c: return KEYCODE_KP_END;
   case 0xff9d: return KEYCODE_KP_FIVE;
   case 0xff9e: return KEYCODE_KP_INSERT;
   case 0xff9f: return KEYCODE_KP_DELETE;
   case 0xffeb: return KEYCODE_LEFT_HYPER;  /* Super_L */
   case 0xffec: return KEYCODE_RIGHT_HYPER; /* Super_R */
   case 0xfe20: return KEYCODE_BACK_TAB;    /* ISO_Left_Tab */
   case 0xfe03: return KEYCODE_RIGHT_ALT;   /* ISO_Level3_Shift (AltGr) */
   case 0x1008ff11: return KEYCODE_VOLUME_DOWN;
   case 0x1008ff12: return KEYCODE_MUTE;
   case 0x1008ff13: return KEYCODE_VOLUME_UP;
   case 0x1008ff14: return KEYCODE_PLAY_PAUSE;
   case 0x1008ff15: return KEYCODE_STOP;
   case 0x1008ff2a: return KEYCODE_POWER;
   case 0x1008ff2f: return KEYCODE_SLEEP;
   }
   /* (sys/keycodes.h's are X11's of the 0xffxx block, at 0xf0xx) */
   if ((keysym & 0xffffff00) == 0xff00)
      return KEYCODE_PC_KEYS + (keysym & 0xff);
   return 0;
}

/* ----- devices ------------------------------------------------------------ */

enum kind { KEYBOARD, POINTER, MOUSE, TOUCH, TOUCHPAD };
static const char *const kind_names[] = {"keyboard", "tablet", "mouse", "touch screen", "touchpad"};

#define MAX_SLOTS 10

struct slot {
   int id; /* tracking id, or -1 */
   int x, y;
   bool began, moved;
};

struct device {
   int fd;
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
   bool moved;

   /* touch */
   int slot;
   struct slot slots[MAX_SLOTS];
   bool pair; /* touchpads: two fingers down, at centre, this far apart */
   double centre[2], spread;
   double scroll[2], zoom; /* fractions of wheel steps */
};

static bool verbose;
static screen_context_t ctx;
static screen_display_t display;
static int pointer[2]; /* where the pointer is, on the display */
static int modifiers;  /* KEYMOD_*: the keyboards' modifiers and locks */
static int sequence;
/* (an event of each kind, with all of its properties set each time) */
static screen_event_t key_ev, pointer_ev, touch_ev;

/* The display's size, and the host's window's (0 0: not said): what's
 * shown of the display is the smaller.  The watcher thread's too.
 */
static pthread_mutex_t shown_lock = PTHREAD_MUTEX_INITIALIZER;
static int display_size[2] = {1, 1};
static int host_size[2];

/* Key repeat: the key held, of which keyboard, and when it repeats next. */
static int repeat_delay_ms = 600, repeat_rate = 25;
static struct device *repeat_dev;
static int repeat_code;
static uint64_t repeat_next_ns;

static uint64_t
now_ns(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return (uint64_t)t.tv_sec * 1000000000u + t.tv_nsec;
}

static bool
config(int fd, uint8_t select, uint8_t subsel, struct vinput_qnx_config *c)
{
   *c = (struct vinput_qnx_config){.select = select, .subsel = subsel};
   return !devctl(fd, DCMD_VINPUT_CONFIG, c, sizeof(*c), NULL);
}

static bool
has(int fd, int type, int code)
{
   struct vinput_qnx_config c;
   return config(fd, VINPUT_QNX_CFG_EV_BITS, (uint8_t)type, &c) && code < c.size * 8 &&
          (c.u.bitmap[code / 8] & (1 << (code % 8)));
}

static void
axis(struct device *d, int i, int code)
{
   struct vinput_qnx_config c;
   d->min[i] = 0;
   d->max[i] = 0x7fff;
   if (config(d->fd, VINPUT_QNX_CFG_ABS_INFO, (uint8_t)code, &c) && c.size >= 8) {
      d->min[i] = (int)c.u.abs.min;
      d->max[i] = (int)c.u.abs.max;
      if (i == 0 && c.size >= 20)
         d->units_per_mm = (int)c.u.abs.res;
   }
}

static bool
open_device(const char *path, struct device *d)
{
   *d = (struct device){.fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)};
   if (d->fd < 0)
      return false;
   struct vinput_qnx_config c;
   const bool pointer_prop = config(d->fd, VINPUT_QNX_CFG_PROP_BITS, 0, &c) && c.size &&
                             (c.u.bitmap[0] & (1 << INPUT_PROP_POINTER));
   int type;
   if (has(d->fd, EV_ABS, ABS_MT_SLOT) && pointer_prop) {
      d->kind = TOUCHPAD;
      axis(d, 0, ABS_MT_POSITION_X);
      axis(d, 1, ABS_MT_POSITION_Y);
      type = SCREEN_EVENT_POINTER;
   } else if (has(d->fd, EV_ABS, ABS_MT_SLOT)) {
      d->kind = TOUCH;
      axis(d, 0, ABS_MT_POSITION_X);
      axis(d, 1, ABS_MT_POSITION_Y);
      type = SCREEN_EVENT_MTOUCH_TOUCH;
   } else if (has(d->fd, EV_ABS, ABS_X)) {
      d->kind = POINTER;
      axis(d, 0, ABS_X);
      axis(d, 1, ABS_Y);
      type = SCREEN_EVENT_POINTER;
   } else if (has(d->fd, EV_KEY, 30 /* KEY_A */)) {
      d->kind = KEYBOARD;
      d->keysyms = has(d->fd, EV_MSC, MSC_QEMU_KEYSYM);
      type = SCREEN_EVENT_KEYBOARD;
   } else if (has(d->fd, EV_REL, REL_X)) {
      d->kind = MOUSE;
      type = SCREEN_EVENT_POINTER;
   } else {
      close(d->fd);
      return false;
   }
   d->hi_res_wheel = has(d->fd, EV_REL, REL_WHEEL_HI_RES);
   for (int i = 0; i < MAX_SLOTS; i++)
      d->slots[i].id = -1;
   if (config(d->fd, VINPUT_QNX_CFG_ID_NAME, 0, &c))
      snprintf(d->name, sizeof(d->name), "%.*s", c.size, c.u.string);
   if (screen_create_device_type(&d->screen, ctx, type)) {
      fprintf(stderr, "screen-input: %s: no Screen device: %s\n", path, strerror(errno));
      d->screen = NULL;
   } else {
      screen_set_device_property_cv(d->screen, SCREEN_PROPERTY_ID_STRING,
                                    (int)strlen(d->name), d->name);
   }
   printf("screen-input: %s: %s, %s%s\n", path, d->name, kind_names[d->kind],
          d->keysyms ? " (in the host's layout)" : "");
   return true;
}

/* Takes the size of the host's window (devg-virtgpu's first display), if
 * it says; its generation of displays (generation).  Whether it answered.
 */
static bool
read_host(int fd, struct virtgpu_qnx_display_info *info, uint32_t *generation)
{
   if (devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, info, sizeof(*info), NULL))
      return false;
   *generation = info->generation;
   const struct virtgpu_qnx_display *h = &info->displays[0];
   if (info->count && (h->flags & VIRTGPU_QNX_DISPLAY_ENABLED) && h->width && h->height) {
      pthread_mutex_lock(&shown_lock);
      host_size[0] = (int)h->width;
      host_size[1] = (int)h->height;
      pthread_mutex_unlock(&shown_lock);
      if (verbose)
         printf("screen-input: the host's window is %ux%u\n", h->width, h->height);
   }
   return true;
}

/* Follows the host's window, from the generation it was at (arg). */
static void *
watch_host(void *arg)
{
   const int fd = (int)(intptr_t)arg;
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   uint32_t generation = 0;
   if (!info || !read_host(fd, info, &generation))
      return NULL;
   for (;;) {
      struct virtgpu_qnx_wait_display wait = {
         .generation = generation,
         .timeout_ns = UINT64_MAX,
      };
      const int ret = devctl(fd, DCMD_VIRTGPU_WAIT_DISPLAY, &wait, sizeof(wait), NULL);
      if ((ret && ret != ETIMEDOUT && ret != EINTR) || !read_host(fd, info, &generation))
         return NULL;
   }
}

/* The size of what's shown of the display, which absolute devices span. */
static void
shown(int size[2])
{
   int now[2];
   const bool known = !screen_get_display_property_iv(display, SCREEN_PROPERTY_SIZE, now) &&
                      now[0] > 0 && now[1] > 0;
   pthread_mutex_lock(&shown_lock);
   if (known) {
      display_size[0] = now[0];
      display_size[1] = now[1];
   }
   for (int i = 0; i < 2; i++)
      size[i] = host_size[i] > 0 && host_size[i] < display_size[i] ? host_size[i] : display_size[i];
   pthread_mutex_unlock(&shown_lock);
}

/* An absolute axis' value as a position on what's shown (of size). */
static int
scale(const struct device *d, int i, int value, const int size[2])
{
   const long range = (long)d->max[i] - d->min[i] + 1;
   long v = ((long)value - d->min[i]) * size[i] / (range > 0 ? range : 1);
   return v < 0 ? 0 : v >= size[i] ? size[i] - 1 : (int)v;
}

/* ----- events ------------------------------------------------------------- */

/* Injects ev, its kind's own properties set, as type. */
static void
inject(screen_event_t ev, const struct device *d, int type)
{
   screen_set_event_property_iv(ev, SCREEN_PROPERTY_TYPE, &type);
   /* (Screen refuses touch events of a device of ours, with EINVAL) */
   void *device = d->kind == TOUCH ? NULL : d->screen;
   screen_set_event_property_pv(ev, SCREEN_PROPERTY_DEVICE, &device);
   const int seq = ++sequence;
   screen_set_event_property_iv(ev, SCREEN_PROPERTY_SEQUENCE_ID, &seq);
   struct timespec t;
   clock_gettime(CLOCK_REALTIME, &t); /* (Screen's timestamps are realtime) */
   const long long ns = (long long)t.tv_sec * 1000000000ll + t.tv_nsec;
   screen_set_event_property_llv(ev, SCREEN_PROPERTY_TIMESTAMP, &ns);
   screen_set_event_property_iv(ev, SCREEN_PROPERTY_MODIFIERS, &modifiers);
   if (screen_inject_event(display, ev) && verbose)
      fprintf(stderr, "screen-input: screen_inject_event: %s\n", strerror(errno));
}

static void
pointer_event(const struct device *d, int wheel, int hwheel)
{
   const int flags = SCREEN_FLAG_POSITION_VALID;
   screen_set_event_property_iv(pointer_ev, SCREEN_PROPERTY_FLAGS, &flags);
   screen_set_event_property_iv(pointer_ev, SCREEN_PROPERTY_POSITION, pointer);
   screen_set_event_property_iv(pointer_ev, SCREEN_PROPERTY_BUTTONS, &d->buttons);
   screen_set_event_property_iv(pointer_ev, SCREEN_PROPERTY_MOUSE_WHEEL, &wheel);
   screen_set_event_property_iv(pointer_ev, SCREEN_PROPERTY_MOUSE_HORIZONTAL_WHEEL, &hwheel);
   inject(pointer_ev, d, SCREEN_EVENT_POINTER);
   if (verbose)
      printf("pointer (%d, %d), buttons 0x%x, wheel %d %d, modifiers 0x%x\n", pointer[0],
             pointer[1], d->buttons, wheel, hwheel, modifiers);
}

/* The modifier (KEYMOD_*) a key of that cap holds, if one. */
static int
modifier_of(uint32_t cap)
{
   switch (cap) {
   case KEYCODE_LEFT_SHIFT:
   case KEYCODE_RIGHT_SHIFT:
      return KEYMOD_SHIFT;
   case KEYCODE_LEFT_CTRL:
   case KEYCODE_RIGHT_CTRL:
      return KEYMOD_CTRL;
   case KEYCODE_LEFT_ALT:
      return KEYMOD_ALT;
   case KEYCODE_RIGHT_ALT:
      return KEYMOD_ALTGR;
   default:
      return 0;
   }
}

/* The keyboards' modifiers and locks, together. */
static void
update_modifiers(const struct device *devices, int n)
{
   int mods = 0;
   for (int i = 0; i < n; i++)
      mods |= devices[i].mods | devices[i].locks;
   modifiers = mods;
}

static void
key_inject(const struct device *d, int code, uint32_t cap, uint32_t sym, bool down, bool repeat)
{
   int flags = (down ? SCREEN_FLAG_KEY_DOWN : 0) | (repeat ? SCREEN_FLAG_KEY_REPEAT : 0) |
               SCREEN_FLAG_SCAN_VALID;
   if (cap)
      flags |= SCREEN_FLAG_CAP_VALID;
   if (sym)
      flags |= SCREEN_FLAG_SYM_VALID;
   const int scan = keys[code].usage, cap_i = (int)cap, sym_i = (int)sym;
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_FLAGS, &flags);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SCAN, &scan);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_KEY_CAP, &cap_i);
   screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SYM, &sym_i);
   inject(key_ev, d, SCREEN_EVENT_KEYBOARD);
   if (verbose)
      printf("key %d: scan 0x%02x cap 0x%x sym 0x%x %s, modifiers 0x%x\n", code, scan, cap, sym,
             repeat ? "repeat" : down ? "down" : "up", modifiers);
}

static void
key_event(struct device *d, struct device *devices, int n, int code, int value)
{
   const uint32_t keysym = d->keysym, keycap = d->keycap;
   d->keysym = d->keycap = 0;
   /* (QEMU's keys don't repeat: ours do) */
   if (code < 0 || code >= (int)ARRAY_SIZE(keys) || !keys[code].usage || value == 2)
      return;
   const struct key *k = &keys[code];
   const bool down = value != 0;
   if (!down && !(d->down[code / 8] & (1 << (code % 8))))
      return;

   /* What the key is: as the host's layout has it, where QEMU says; as
    * it was pressed, for a release.
    */
   uint32_t cap = k->cap, sym;
   if (!down) {
      cap = d->down_cap[code];
      sym = d->down_sym[code];
   } else if (d->keysyms && (keysym || keycap)) {
      if (screen_sym(keycap))
         cap = screen_sym(keycap);
      sym = screen_sym(keysym);
   } else {
      /* A US layout's: shifted (letters by Caps Lock too), or Num Lock's. */
      bool shift = modifiers & KEYMOD_SHIFT;
      if (k->cap >= 'a' && k->cap <= 'z' && (modifiers & KEYMOD_CAPS_LOCK))
         shift = !shift;
      sym = shift ? k->shifted : k->cap;
      if (k->numlock && (modifiers & KEYMOD_NUM_LOCK) && !(modifiers & KEYMOD_SHIFT))
         sym = k->numlock;
   }
   const int mod = modifier_of(cap);
   if (down) {
      d->down[code / 8] |= 1 << (code % 8);
      d->down_cap[code] = cap;
      d->down_sym[code] = sym;
   } else {
      d->down[code / 8] &= ~(1 << (code % 8));
   }

   /* The modifiers with the key's: Screen takes a key event's as what's
    * held from then on (its pointer events have them).  (Where QEMU's
    * keyboard says the locks, they follow the host's.)
    */
   if (mod)
      d->mods = down ? d->mods | mod : d->mods & ~mod;
   if (down && !d->locks_said) {
      if (cap == KEYCODE_CAPS_LOCK)
         d->locks ^= KEYMOD_CAPS_LOCK;
      else if (cap == KEYCODE_NUM_LOCK)
         d->locks ^= KEYMOD_NUM_LOCK;
      else if (cap == KEYCODE_SCROLL_LOCK)
         d->locks ^= KEYMOD_SCROLL_LOCK;
   }
   update_modifiers(devices, n);
   key_inject(d, code, cap, sym, down, false);

   /* The newest key held repeats (not a modifier or lock). */
   const bool repeats = !mod && cap != KEYCODE_CAPS_LOCK && cap != KEYCODE_NUM_LOCK &&
                        cap != KEYCODE_SCROLL_LOCK;
   if (down && repeats && repeat_rate > 0) {
      repeat_dev = d;
      repeat_code = code;
      repeat_next_ns = now_ns() + (uint64_t)repeat_delay_ms * 1000000u;
   } else if (!down && repeat_dev == d && repeat_code == code) {
      repeat_dev = NULL;
   }
}

/* Repeats the key held, if it's time; the ms until it's next (-1: none). */
static int
key_repeat(void)
{
   if (!repeat_dev)
      return -1;
   const uint64_t t = now_ns(), period = 1000000000u / (unsigned)repeat_rate;
   if (t >= repeat_next_ns) {
      const int code = repeat_code;
      key_inject(repeat_dev, code, repeat_dev->down_cap[code], repeat_dev->down_sym[code], true,
                 true);
      repeat_next_ns += period;
      if (repeat_next_ns <= t)
         repeat_next_ns = t + period;
   }
   return (int)((repeat_next_ns - t + 999999) / 1000000);
}

/* Events were lost: let go of what the keyboard held. */
static void
keys_dropped(struct device *d, struct device *devices, int n)
{
   for (int code = 0; code < (int)ARRAY_SIZE(keys); code++)
      if (d->down[code / 8] & (1 << (code % 8)))
         key_event(d, devices, n, code, 0);
   d->mods = 0;
   update_modifiers(devices, n);
}

static void
touch_event(const struct device *d, int type, int id, const struct slot *t)
{
   const int flags = SCREEN_FLAG_POSITION_VALID;
   const int position[2] = {t->x, t->y}, size[2] = {1, 1};
   const int touch_type = SCREEN_TOUCH_FINGER, pressure = 1, orientation = 0;
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_FLAGS, &flags);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_ID, &id);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_POSITION, position);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_SIZE, size);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_TYPE, &touch_type);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_PRESSURE, &pressure);
   screen_set_event_property_iv(touch_ev, SCREEN_PROPERTY_TOUCH_ORIENTATION, &orientation);
   inject(touch_ev, d, type);
   if (verbose)
      printf("touch %d: %s (%d, %d)\n", id,
             type == SCREEN_EVENT_MTOUCH_TOUCH ? "down" :
             type == SCREEN_EVENT_MTOUCH_MOVE ? "move" : "up", t->x, t->y);
}

/*
 * Screen loses the first event it's given of each device (a key's, or a
 * pointer's or touch's at 0, 0, of no size): so it's given one that means
 * nothing first.  A key's release (of no key: no scan code or symbol), the
 * pointer where it is, the release of a touch never made.
 */
static void
prime(struct device *d)
{
   const int flags = 0, none = 0;
   const struct slot nowhere = {.id = -1, .x = pointer[0], .y = pointer[1]};
   switch (d->kind) {
   case KEYBOARD:
      screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_FLAGS, &flags);
      screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SCAN, &none);
      screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_KEY_CAP, &none);
      screen_set_event_property_iv(key_ev, SCREEN_PROPERTY_SYM, &none);
      inject(key_ev, d, SCREEN_EVENT_KEYBOARD);
      break;
   case POINTER:
   case MOUSE:
   case TOUCHPAD:
      pointer_event(d, 0, 0);
      break;
   case TOUCH:
      touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, MAX_SLOTS, &nowhere);
      break;
   }
}

/* A touchpad's two fingers moving together scroll: a wheel step per this
 * many millimetres (QEMU's are its console's pixels: as many as it takes
 * for a wheel's click from the host's smooth scrolling).  Spreading or
 * closing them zooms: a step (with Ctrl) per this much of a doubling of
 * how far apart they are.
 */
#define SCROLL_MM 10.0
#define ZOOM_STEP 0.25

static void
touchpad_report(struct device *d)
{
   int down[2], n = 0;
   for (int i = 0; i < MAX_SLOTS && n < 3; i++) {
      if (d->slots[i].id >= 0) {
         if (n < 2)
            down[n] = i;
         n++;
      }
   }
   if (n != 2) {
      d->pair = false;
      return;
   }
   const struct slot *a = &d->slots[down[0]], *b = &d->slots[down[1]];
   const double units = d->units_per_mm > 0 ? d->units_per_mm : 10;
   const double centre[2] = {(a->x + b->x) / 2.0 / units, (a->y + b->y) / 2.0 / units};
   const double spread = hypot(b->x - a->x, b->y - a->y) / units;
   if (d->pair) {
      /* (a wheel step down scrolls the view down: fingers moving up) */
      d->scroll[0] += (d->centre[0] - centre[0]) / SCROLL_MM;
      d->scroll[1] += (d->centre[1] - centre[1]) / SCROLL_MM;
      if (d->spread > 0 && spread > 0)
         d->zoom += log2(spread / d->spread) / ZOOM_STEP;
      const int h = (int)d->scroll[0], v = (int)d->scroll[1], z = (int)d->zoom;
      if (z) {
         /* (spreading zooms in, as Ctrl and the wheel away from you do) */
         d->zoom -= z;
         d->scroll[0] = d->scroll[1] = 0;
         const int held = modifiers;
         modifiers |= KEYMOD_CTRL;
         pointer_event(d, -z, 0);
         modifiers = held;
      } else if (h || v) {
         d->scroll[0] -= h;
         d->scroll[1] -= v;
         pointer_event(d, v, h);
      }
   } else {
      d->scroll[0] = d->scroll[1] = d->zoom = 0;
   }
   d->pair = true;
   d->centre[0] = centre[0];
   d->centre[1] = centre[1];
   d->spread = spread;
}

static void
event(struct device *d, struct device *devices, int n, const struct vinput_qnx_event *e)
{
   const int value = (int)e->value;
   const bool dropped = e->type == EV_SYN && e->code == SYN_DROPPED;
   switch (d->kind) {
   case KEYBOARD:
      if (e->type == EV_MSC && e->code == MSC_QEMU_KEYSYM) {
         d->keysym = (uint32_t)value;
      } else if (e->type == EV_MSC && e->code == MSC_QEMU_KEYCAP) {
         d->keycap = (uint32_t)value;
      } else if (e->type == EV_KEY) {
         key_event(d, devices, n, e->code, value);
      } else if (e->type == EV_LED) {
         static const int locks[] = {[LED_NUML] = KEYMOD_NUM_LOCK,
                                     [LED_CAPSL] = KEYMOD_CAPS_LOCK,
                                     [LED_SCROLLL] = KEYMOD_SCROLL_LOCK};
         if (e->code < ARRAY_SIZE(locks)) {
            d->locks = value ? d->locks | locks[e->code] : d->locks & ~locks[e->code];
            d->locks_said = true;
            update_modifiers(devices, n);
            if (verbose)
               printf("locks: modifiers 0x%x\n", modifiers);
         }
      } else if (dropped) {
         keys_dropped(d, devices, n);
      }
      break;

   case POINTER:
   case MOUSE:
      if (e->type == EV_KEY && e->code >= BTN_LEFT && e->code <= BTN_EXTRA && value != 2) {
         /* (Screen names three; the side buttons are the bits after) */
         static const int bits[] = {SCREEN_LEFT_MOUSE_BUTTON, SCREEN_RIGHT_MOUSE_BUTTON,
                                    SCREEN_MIDDLE_MOUSE_BUTTON, 1 << 3, 1 << 4};
         const int bit = bits[e->code - BTN_LEFT];
         d->buttons = value ? d->buttons | bit : d->buttons & ~bit;
         d->moved = true;
      } else if (e->type == EV_ABS && (e->code == ABS_X || e->code == ABS_Y)) {
         int size[2];
         shown(size);
         pointer[e->code] = scale(d, e->code, value, size);
         d->moved = true;
      } else if (e->type == EV_REL) {
         switch (e->code) {
         case REL_X:
         case REL_Y: {
            int size[2];
            shown(size);
            pointer[e->code] += value;
            if (pointer[e->code] < 0)
               pointer[e->code] = 0;
            if (pointer[e->code] >= size[e->code])
               pointer[e->code] = size[e->code] - 1;
            d->moved = true;
            break;
         }
         /* (Screen's wheel: positive is a step down, as evdev's negative) */
         case REL_WHEEL:
            if (!d->hi_res_wheel)
               d->wheel -= value;
            break;
         case REL_WHEEL_HI_RES:
            d->wheel -= value / 120;
            break;
         case REL_HWHEEL:
            if (!d->hi_res_wheel)
               d->hwheel += value;
            break;
         case REL_HWHEEL_HI_RES:
            d->hwheel += value / 120;
            break;
         }
      } else if (e->type == EV_SYN && e->code == SYN_REPORT &&
                 (d->moved || d->wheel || d->hwheel)) {
         pointer_event(d, d->wheel, d->hwheel);
         d->moved = false;
         d->wheel = d->hwheel = 0;
      } else if (dropped) {
         /* Events were lost: let go of the buttons. */
         d->moved = false;
         d->wheel = d->hwheel = 0;
         if (d->buttons) {
            d->buttons = 0;
            pointer_event(d, 0, 0);
         }
      }
      break;

   case TOUCH:
   case TOUCHPAD:
      if (e->type == EV_ABS) {
         struct slot *t = &d->slots[d->slot];
         switch (e->code) {
         case ABS_MT_SLOT:
            d->slot = value < 0 ? 0 : value >= MAX_SLOTS ? MAX_SLOTS - 1 : value;
            break;
         case ABS_MT_TRACKING_ID:
            /* (a contact Screen hasn't heard of yet needs no release) */
            if (value < 0) {
               if (t->id >= 0 && d->kind == TOUCH && !t->began)
                  touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, d->slot, t);
               t->id = -1;
               t->began = false;
            } else if (t->id != value) {
               if (t->id >= 0 && d->kind == TOUCH && !t->began)
                  touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, d->slot, t);
               t->id = value;
               t->began = true;
            }
            break;
         case ABS_MT_POSITION_X:
         case ABS_MT_POSITION_Y: {
            const int i = e->code - ABS_MT_POSITION_X;
            int v = value;
            if (d->kind == TOUCH) {
               int size[2];
               shown(size);
               v = scale(d, i, value, size);
            }
            if (i == 0)
               t->x = v;
            else
               t->y = v;
            t->moved = true;
            break;
         }
         }
      } else if (e->type == EV_SYN && e->code == SYN_REPORT) {
         if (d->kind == TOUCHPAD) {
            touchpad_report(d);
         } else {
            for (int i = 0; i < MAX_SLOTS; i++) {
               struct slot *t = &d->slots[i];
               if (t->id >= 0 && t->began)
                  touch_event(d, SCREEN_EVENT_MTOUCH_TOUCH, i, t);
               else if (t->id >= 0 && t->moved)
                  touch_event(d, SCREEN_EVENT_MTOUCH_MOVE, i, t);
               t->began = t->moved = false;
            }
         }
      } else if (dropped) {
         /* Events were lost: let go of every contact. */
         for (int i = 0; i < MAX_SLOTS; i++) {
            if (d->slots[i].id >= 0 && d->kind == TOUCH && !d->slots[i].began)
               touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, i, &d->slots[i]);
            d->slots[i].id = -1;
            d->slots[i].began = d->slots[i].moved = false;
         }
         d->pair = false;
      }
      break;
   }
}

int
main(int argc, char **argv)
{
   int opt;
   while ((opt = getopt(argc, argv, "vr:")) != -1) {
      if (opt == 'v') {
         verbose = true;
      } else if (opt == 'r') {
         repeat_delay_ms = atoi(optarg);
         const char *comma = strchr(optarg, ',');
         repeat_rate = repeat_delay_ms <= 0 ? 0 : comma ? atoi(comma + 1) : repeat_rate;
      } else {
         fprintf(stderr, "usage: %s [-v] [-r DELAY,RATE]\n", argv[0]);
         return 2;
      }
   }
   setvbuf(stdout, NULL, _IOLBF, 0);

   int count = 0;
   screen_display_t displays[8];
   if (screen_create_context(&ctx, SCREEN_INPUT_PROVIDER_CONTEXT) ||
       screen_get_context_property_iv(ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &count) || count < 1 ||
       count > 8 ||
       screen_get_context_property_pv(ctx, SCREEN_PROPERTY_DISPLAYS, (void **)displays) ||
       screen_create_event(&key_ev) || screen_create_event(&pointer_ev) ||
       screen_create_event(&touch_ev)) {
      fprintf(stderr, "screen-input: no Screen (is it running?): %s\n", strerror(errno));
      return 1;
   }
   display = displays[0];
   /* (the host's window as it is now, before anything's positioned) */
   const int host = open(VIRTGPU_QNX_PATH, O_RDWR | O_CLOEXEC);
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   uint32_t generation;
   pthread_t watcher;
   if (host >= 0 && info && read_host(host, info, &generation))
      pthread_create(&watcher, NULL, watch_host, (void *)(intptr_t)host);
   else
      fprintf(stderr, "screen-input: %s: %s (positions span the display)\n", VIRTGPU_QNX_PATH,
              strerror(errno));
   free(info);
   int size[2];
   shown(size);
   pointer[0] = size[0] / 2;
   pointer[1] = size[1] / 2;

   static struct device devices[16];
   struct pollfd fds[16];
   int n = 0;
   for (int i = 0; i < 16 && n < 16; i++) {
      char path[64];
      snprintf(path, sizeof(path), "%s%d", VINPUT_QNX_PATH, i);
      if (access(path, F_OK))
         continue;
      if (open_device(path, &devices[n])) {
         fds[n] = (struct pollfd){.fd = devices[n].fd, .events = POLLIN};
         prime(&devices[n]);
         n++;
      }
   }
   if (!n) {
      fprintf(stderr, "screen-input: no devices (is devi-virtio-input running?)\n");
      return 1;
   }

   for (;;) {
      if (poll(fds, n, key_repeat()) < 0 && errno != EINTR) {
         perror("screen-input: poll");
         return 1;
      }
      for (int i = 0; i < n; i++) {
         if (!(fds[i].revents & POLLIN))
            continue;
         struct device *d = &devices[i];
         for (;;) {
            char *buf = (char *)d->pending;
            const ssize_t got = read(d->fd, buf + d->pending_bytes,
                                     sizeof(d->pending) - d->pending_bytes);
            if (got <= 0)
               break;
            const size_t bytes = d->pending_bytes + (size_t)got;
            const size_t whole = bytes / sizeof(d->pending[0]);
            for (size_t e = 0; e < whole; e++)
               event(d, devices, n, &d->pending[e]);
            d->pending_bytes = bytes % sizeof(d->pending[0]);
            memmove(buf, buf + whole * sizeof(d->pending[0]), d->pending_bytes);
         }
      }
   }
}
