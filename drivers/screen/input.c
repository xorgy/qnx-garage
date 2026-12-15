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

#include "input.h"
#include "virtgpu_qnx.h"

/* ----- devices ------------------------------------------------------------ */

static const char *const kind_names[] = {"keyboard", "tablet", "mouse", "touch screen", "touchpad"};

bool verbose;
static screen_context_t ctx;
static screen_display_t display;
int pointer[2]; /* where the pointer is, on the display */
int modifiers;  /* KEYMOD_*: the keyboards' modifiers and locks */
static int sequence;
/* (an event of each kind, with all of its properties set each time) */
screen_event_t key_ev, pointer_ev, touch_ev;

/* The display's size, and the host's window's (0 0: not said): what's
 * shown of the display is the smaller.  The watcher thread's too.
 */
static pthread_mutex_t shown_lock = PTHREAD_MUTEX_INITIALIZER;
static int display_size[2] = {1, 1};
static int host_size[2];

uint64_t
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
void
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
int
scale(const struct device *d, int i, int value, const int size[2])
{
   const long range = (long)d->max[i] - d->min[i] + 1;
   long v = ((long)value - d->min[i]) * size[i] / (range > 0 ? range : 1);
   return v < 0 ? 0 : v >= size[i] ? size[i] - 1 : (int)v;
}

/* ----- events ------------------------------------------------------------- */

/* Injects ev, its kind's own properties set, as type. */
void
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

void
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

static void
event(struct device *d, struct device *devices, int n, const struct vinput_qnx_event *e)
{
   const int value = (int)e->value;
   const bool dropped = e->type == EV_SYN && e->code == SYN_DROPPED;
   switch (d->kind) {
   case KEYBOARD:
      keyboard_event(d, devices, n, e);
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
      contact_event(d, e);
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
