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
 *   screen-input [-v] [-r DELAY,RATE] [-w SECONDS]
 *
 * -r sets key repeat: after DELAY ms, RATE times a second (default 600,25;
 * 0 for none).  Runs until killed; -v logs each device and event.  Screen
 * must run with `input = none`, or none of its own for these devices.
 *
 * It can start before Screen and the devices' driver: it waits for each up
 * to SECONDS (default 60; 0: as long as it takes), and exits with 1 if it
 * isn't there by then.  Devices that go away (their driver exited) are let
 * go of, whatever they held, and taken again once they're back, as new ones
 * are; when Screen restarts, it waits for the new one, as at first.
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

/* Devices, by the number in their path (devi-virtio-input has 16). */
#define MAX_DEVICES 32
/* How often it looks for devices that came or went, and whether Screen is
 * still there: while it has devices, and while it has none.
 */
#define CHECK_MS 2000
#define CHECK_NONE_MS 250

/* ----- devices ------------------------------------------------------------ */

static const char *const kind_names[] = {"keyboard", "tablet", "mouse", "touch screen", "touchpad"};

bool verbose;
static struct device devices[MAX_DEVICES];
static screen_context_t ctx;
static bool connected; /* to Screen: events go nowhere while not */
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

/* Makes Screen's device for d. */
static void
make_screen_device(struct device *d)
{
   const int type = d->kind == KEYBOARD ? SCREEN_EVENT_KEYBOARD :
                    d->kind == TOUCH ? SCREEN_EVENT_MTOUCH_TOUCH : SCREEN_EVENT_POINTER;
   if (screen_create_device_type(&d->screen, ctx, type)) {
      fprintf(stderr, "screen-input: %s: no Screen device: %s\n", d->name, strerror(errno));
      d->screen = NULL;
   } else {
      screen_set_device_property_cv(d->screen, SCREEN_PROPERTY_ID_STRING,
                                    (int)strlen(d->name), d->name);
   }
}

static bool
open_device(const char *path, struct device *d)
{
   *d = (struct device){.fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)};
   if (d->fd < 0) {
      static unsigned failures;
      if (log_now(&failures))
         fprintf(stderr, "screen-input: %s: %s (%u so far)\n", path, strerror(errno), failures);
      return false;
   }
   struct vinput_qnx_config c;
   const bool pointer_prop = config(d->fd, VINPUT_QNX_CFG_PROP_BITS, 0, &c) && c.size &&
                             (c.u.bitmap[0] & (1 << INPUT_PROP_POINTER));
   if (has(d->fd, EV_ABS, ABS_MT_SLOT)) {
      d->kind = pointer_prop ? TOUCHPAD : TOUCH;
      axis(d, 0, ABS_MT_POSITION_X);
      axis(d, 1, ABS_MT_POSITION_Y);
   } else if (has(d->fd, EV_ABS, ABS_X)) {
      d->kind = POINTER;
      axis(d, 0, ABS_X);
      axis(d, 1, ABS_Y);
   } else if (has(d->fd, EV_KEY, 30 /* KEY_A */)) {
      d->kind = KEYBOARD;
      d->keysyms = has(d->fd, EV_MSC, MSC_QEMU_KEYSYM);
   } else if (has(d->fd, EV_REL, REL_X)) {
      d->kind = MOUSE;
   } else {
      printf("screen-input: %s: nothing Screen takes\n", path);
      close(d->fd);
      *d = (struct device){.fd = -1, .unusable = true};
      return false;
   }
   d->hi_res_wheel = has(d->fd, EV_REL, REL_WHEEL_HI_RES);
   for (int i = 0; i < MAX_SLOTS; i++)
      d->slots[i].id = -1;
   if (config(d->fd, VINPUT_QNX_CFG_ID_NAME, 0, &c))
      snprintf(d->name, sizeof(d->name), "%.*s",
               c.size < sizeof(c.u.string) ? c.size : (int)sizeof(c.u.string), c.u.string);
   make_screen_device(d);
   printf("screen-input: %s: %s, %s%s\n", path, d->name, kind_names[d->kind],
          d->keysyms ? " (in the host's layout)" : "");
   return true;
}

/* Takes the size of the host's window (devg-virtgpu's first display), if
 * it says; its generation of displays (generation).  0 or an errno value.
 */
static int
read_host(int fd, struct virtgpu_qnx_display_info *info, uint32_t *generation)
{
   const int err = devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, info, sizeof(*info), NULL);
   if (err)
      return err;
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
   return 0;
}

/* Follows the host's window, by an open of devg-virtgpu (arg; -1: none
 * yet), opening it again as need be.  Positions meanwhile are of the size
 * it said last, or of all of the display.
 */
static void *
watch_host(void *arg)
{
   int fd = (int)(intptr_t)arg;
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   uint32_t generation = 0;
   unsigned failures = 0;
   while (info) {
      if (fd < 0)
         fd = open(VIRTGPU_QNX_PATH, O_RDWR | O_CLOEXEC);
      int err = fd < 0 ? errno : 0;
      if (!err)
         err = read_host(fd, info, &generation);
      if (!err) {
         struct virtgpu_qnx_wait_display wait = {
            .generation = generation,
            .timeout_ns = UINT64_MAX,
         };
         err = devctl(fd, DCMD_VIRTGPU_WAIT_DISPLAY, &wait, sizeof(wait), NULL);
         if (!err || err == ETIMEDOUT || err == EINTR)
            continue;
      }
      if (log_now(&failures))
         fprintf(stderr, "screen-input: %s: %s (the host's window isn't followed)\n",
                 VIRTGPU_QNX_PATH, strerror(err));
      if (fd >= 0)
         close(fd);
      fd = -1;
      sleep(1);
   }
   return NULL;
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
   if (!connected)
      return;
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
   if (screen_inject_event(display, ev)) {
      const int err = errno;
      static unsigned refused;
      if (screen_gone())
         connected = false;
      else if (log_now(&refused))
         fprintf(stderr, "screen-input: %s: Screen refused an event of type %d: %s (%u so far)\n",
                 d->name, type, strerror(err), refused);
   }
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
 * pointer where it is, the release of a touch never made (of no contact yet,
 * as it's done before the device's events are read).
 */
#define PRIME_TOUCH_ID 10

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
      touch_event(d, SCREEN_EVENT_MTOUCH_RELEASE, PRIME_TOUCH_ID, &nowhere);
      break;
   }
}

static void
event(struct device *d, const struct vinput_qnx_event *e)
{
   const int value = (int)e->value;
   const bool dropped = e->type == EV_SYN && e->code == SYN_DROPPED;
   switch (d->kind) {
   case KEYBOARD:
      keyboard_event(d, devices, MAX_DEVICES, e);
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
            const long to = (long)pointer[e->code] + value;
            pointer[e->code] = to < 0 ? 0 : to >= size[e->code] ? size[e->code] - 1 : (int)to;
            d->moved = true;
            break;
         }
         /* (Screen's wheel: positive is a step down, as evdev's negative) */
         case REL_WHEEL:
            if (!d->hi_res_wheel)
               d->wheel -= value;
            break;
         case REL_WHEEL_HI_RES:
            d->hi_res[0] += value % 120;
            d->wheel -= value / 120 + d->hi_res[0] / 120;
            d->hi_res[0] %= 120;
            break;
         case REL_HWHEEL:
            if (!d->hi_res_wheel)
               d->hwheel += value;
            break;
         case REL_HWHEEL_HI_RES:
            d->hi_res[1] += value % 120;
            d->hwheel += value / 120 + d->hi_res[1] / 120;
            d->hi_res[1] %= 120;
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

/* ----- devices that come and go, and Screen ------------------------------- */

/* Lets go of what the device holds (as when its events were lost): keys,
 * buttons, contacts.
 */
static void
let_go(struct device *d)
{
   static const struct vinput_qnx_event dropped = {.type = EV_SYN, .code = SYN_DROPPED};
   event(d, &dropped);
}

/* Takes the device's events, all there are within reason (so that the others
 * get their turn); false if it went away.
 */
static bool
read_device(struct device *d)
{
   for (int reads = 0; reads < 64; reads++) {
      char *buf = (char *)d->pending;
      const ssize_t got =
         read(d->fd, buf + d->pending_bytes, sizeof(d->pending) - d->pending_bytes);
      if (got < 0 && errno == EINTR)
         continue;
      if (got <= 0)
         return got < 0 && errno == EAGAIN;
      const size_t bytes = d->pending_bytes + (size_t)got;
      const size_t whole = bytes / sizeof(d->pending[0]);
      for (size_t e = 0; e < whole; e++)
         event(d, &d->pending[e]);
      d->pending_bytes = bytes % sizeof(d->pending[0]);
      memmove(buf, buf + whole * sizeof(d->pending[0]), d->pending_bytes);
   }
   return true;
}

static void
lose_device(struct device *d)
{
   printf("screen-input: %s%d: %s went away\n", VINPUT_QNX_PATH, (int)(d - devices), d->name);
   let_go(d);
   if (d->screen)
      screen_destroy_device(d->screen);
   close(d->fd);
   *d = (struct device){.fd = -1};
   /* (their driver's next run may number them otherwise) */
   for (int i = 0; i < MAX_DEVICES; i++)
      devices[i].unusable = false;
}

/* Takes the devices that came; how many there are. */
static int
find_devices(void)
{
   int n = 0;
   for (int i = 0; i < MAX_DEVICES; i++) {
      struct device *d = &devices[i];
      if (d->fd < 0) {
         char path[64];
         snprintf(path, sizeof(path), "%s%d", VINPUT_QNX_PATH, i);
         if (access(path, F_OK)) {
            d->unusable = false;
            continue;
         }
         if (d->unusable || !open_device(path, d))
            continue;
         prime(d);
      }
      n++;
   }
   return n;
}

/* Connects to Screen, waiting for it as long as wait_s; false (logged) if it
 * can't.
 */
static bool
connect_screen(int wait_s)
{
   if (!screen_connect("screen-input", SCREEN_INPUT_PROVIDER_CONTEXT, wait_s, &ctx, NULL))
      return false;
   int count = 0;
   screen_display_t *displays = NULL;
   if (screen_get_context_property_iv(ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &count) || count < 1 ||
       !(displays = calloc((size_t)count, sizeof(*displays))) ||
       screen_get_context_property_pv(ctx, SCREEN_PROPERTY_DISPLAYS, (void **)displays) ||
       screen_create_event(&key_ev) || screen_create_event(&pointer_ev) ||
       screen_create_event(&touch_ev)) {
      fprintf(stderr, "screen-input: Screen's displays: %s\n", strerror(errno));
      free(displays);
      return false;
   }
   display = displays[0];
   free(displays);
   connected = true;
   return true;
}

/* Screen exited: waits for the next one, and gives it the devices as they are
 * then, holding nothing.  What they did meanwhile was for no one.
 */
static bool
reconnect_screen(int wait_s)
{
   fprintf(stderr, "screen-input: Screen exited\n");
   connected = false;
   for (int i = 0; i < MAX_DEVICES; i++) {
      struct device *d = &devices[i];
      if (d->fd >= 0 && d->screen)
         screen_destroy_device(d->screen);
      d->screen = NULL;
   }
   screen_destroy_event(key_ev);
   screen_destroy_event(pointer_ev);
   screen_destroy_event(touch_ev);
   screen_destroy_context(ctx);
   if (!connect_screen(wait_s))
      return false;

   connected = false;
   for (int i = 0; i < MAX_DEVICES; i++) {
      struct device *d = &devices[i];
      if (d->fd < 0)
         continue;
      if (!read_device(d)) {
         lose_device(d);
         continue;
      }
      let_go(d);
      make_screen_device(d);
   }
   connected = true;
   for (int i = 0; i < MAX_DEVICES; i++)
      if (devices[i].fd >= 0)
         prime(&devices[i]);
   printf("screen-input: Screen is back\n");
   return true;
}

int
main(int argc, char **argv)
{
   int opt, wait_s = SERVICE_WAIT_S;
   while ((opt = getopt(argc, argv, "vr:w:")) != -1) {
      if (opt == 'v') {
         verbose = true;
      } else if (opt == 'r') {
         repeat_delay_ms = atoi(optarg);
         const char *comma = strchr(optarg, ',');
         repeat_rate = repeat_delay_ms <= 0 ? 0 : comma ? atoi(comma + 1) : repeat_rate;
      } else if (opt == 'w') {
         wait_s = atoi(optarg);
      } else {
         fprintf(stderr, "usage: %s [-v] [-r DELAY,RATE] [-w SECONDS]\n", argv[0]);
         return 2;
      }
   }
   setvbuf(stdout, NULL, _IOLBF, 0);

   for (int i = 0; i < MAX_DEVICES; i++)
      devices[i].fd = -1;
   if (!connect_screen(wait_s))
      return 1;
   /* (the host's window as it is now, before anything's positioned) */
   const int host = open(VIRTGPU_QNX_PATH, O_RDWR | O_CLOEXEC);
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   uint32_t generation;
   if (host >= 0 && info)
      read_host(host, info, &generation);
   free(info);
   pthread_t watcher;
   const int err = pthread_create(&watcher, NULL, watch_host, (void *)(intptr_t)host);
   if (err)
      fprintf(stderr, "screen-input: no thread to follow the host's window: %s\n", strerror(err));
   int size[2];
   shown(size);
   pointer[0] = size[0] / 2;
   pointer[1] = size[1] / 2;

   const uint64_t started = now_ns();
   uint64_t check = 0; /* when to look for what came and went */
   bool had = false;
   unsigned failures = 0;
   for (;;) {
      if (now_ns() >= check) {
         /* (a device whose driver exited says nothing more: reading it
          * fails) */
         for (int i = 0; i < MAX_DEVICES; i++)
            if (devices[i].fd >= 0 && !read_device(&devices[i]))
               lose_device(&devices[i]);
         const bool some = find_devices() > 0;
         if (some) {
            had = true;
         } else if (!had && wait_s > 0 && now_ns() - started >= wait_s * 1000000000ull) {
            fprintf(stderr, "screen-input: no devices in %d s (is devi-virtio-input running?)\n",
                    wait_s);
            return 1;
         } else if (!had && !check) {
            fprintf(stderr, "screen-input: waiting for devices\n");
         }
         if (screen_gone())
            connected = false;
         check = now_ns() + (some ? CHECK_MS : CHECK_NONE_MS) * 1000000ull;
      }
      const int repeat_ms = key_repeat();
      if (!connected) {
         if (!reconnect_screen(wait_s))
            return 1;
         continue;
      }

      struct pollfd fds[MAX_DEVICES];
      struct device *polled[MAX_DEVICES];
      nfds_t n = 0;
      for (int i = 0; i < MAX_DEVICES; i++) {
         if (devices[i].fd >= 0) {
            polled[n] = &devices[i];
            fds[n++] = (struct pollfd){.fd = devices[i].fd, .events = POLLIN};
         }
      }
      const uint64_t t = now_ns();
      const int check_ms = t < check ? (int)((check - t + 999999) / 1000000) : 0;
      const int ready =
         poll(fds, n, repeat_ms >= 0 && repeat_ms < check_ms ? repeat_ms : check_ms);
      if (ready < 0 && errno != EINTR) {
         /* (one of them went away, maybe: reading it says) */
         if (log_now(&failures))
            fprintf(stderr, "screen-input: poll: %s (%u so far)\n", strerror(errno), failures);
         usleep(100000);
         check = 0;
      }
      for (nfds_t i = 0; ready > 0 && i < n; i++) {
         const bool broken = fds[i].revents && !(fds[i].revents & POLLIN);
         if (fds[i].revents && (!read_device(polled[i]) || broken))
            lose_device(polled[i]);
      }
   }
}
