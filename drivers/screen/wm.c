/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screen-wm: a window manager for QNX Screen on devg-virtgpu, so that
 * Screen follows the host window it's shown in as the direct path
 * (VK_KHR_display) does.  When the host's window changes size (or moves to
 * another monitor), devg-virtgpu's display gets a new preferred mode, and
 * Screen keeps its display's size (and its framebuffer's) as they were
 * when it started; libWFDvirtgpu shows the top left of the display, of the
 * window's size, and screen-wm, told by devg-virtgpu, resizes the windows
 * that covered what was shown to cover what is.  Screen itself isn't
 * involved: switching its mode, or attaching its display again, takes it
 * 0.1 s.  Their Vulkan swapchains report VK_SUBOPTIMAL_KHR then
 * (Mesa's VK_QNX_screen_surface), and applications make new ones of the
 * window's size; meanwhile Screen scales what they show.
 *
 *   screen-wm [-v] [-w SECONDS] [-z ms]
 *
 * Runs until killed.  -v logs what it does; -z, for testing, acts as if
 * the host's window changed size, to sizes of all sorts, every that many
 * ms.  Needs to be root (a window manager context).  It can start before
 * Screen: it waits for it up to SECONDS (default 60; 0: as long as it
 * takes), and exits with 1 if it isn't there by then; when Screen restarts,
 * it waits for the new one the same way.
 */

#include <devctl.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <screen/screen.h>

#include "service.h"
#include "virtgpu_qnx.h"

#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define MAX_DISPLAYS VIRTGPU_QNX_MAX_SCANOUTS
/* How often it looks whether Screen is still there, in ms. */
#define CHECK_MS 2000

static bool verbose;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER; /* screen-wm's state */
static screen_context_t ctx;

static struct {
   screen_display_t display;
   int size[2];  /* Screen's (as it started) */
   int shown[4]; /* what of it is shown (x, y, width, height): the top left */
   int target[2];      /* the host's window's size, to follow */
   int viewport[4];    /* its viewport as set (0x0: none set yet) */
   int viewport_buffer[2]; /* the buffer size of the window covering it then */
   int64_t reapply[2];  /* when to set it again (0: not) */
   int64_t followed_ms; /* when it last followed it */
} displays[MAX_DISPLAYS];
static int display_count;

static struct window {
   screen_window_t win;
   /*
    * Whether it covers what's shown of its display, wherever that goes: one
    * made of the display's size or of what's shown, one that first posted at
    * the display's size, and one there was already as screen-wm started (as
    * it was restarted, say: whatever size the one before left it).
    */
   bool full;
} *windows;
static int window_count, window_cap;
static int64_t started_ms; /* when it found Screen running */

static int
window_index(screen_window_t win)
{
   for (int i = 0; i < window_count; i++) {
      if (windows[i].win == win)
         return i;
   }
   return -1;
}

static int
track(screen_window_t win)
{
   const int i = window_index(win);
   if (i >= 0)
      return i;
   if (window_count == window_cap) {
      const int cap = window_cap ? window_cap * 2 : 64;
      struct window *w = realloc(windows, (size_t)cap * sizeof(*w));
      if (!w) {
         fprintf(stderr, "screen-wm: no memory for a window: it isn't managed\n");
         return -1;
      }
      windows = w;
      window_cap = cap;
   }
   windows[window_count] = (struct window){.win = win};
   return window_count++;
}

static void
untrack(screen_window_t win)
{
   const int i = window_index(win);
   if (i >= 0)
      windows[i] = windows[--window_count];
}

/*
 * A window on display d that covers what was shown of it (old), or all of
 * it (as windows are made, fullscreen), covers what is shown now.
 */
static void
fit(int d, screen_window_t win, const int old[4])
{
   const int *now = displays[d].shown;
   screen_display_t on = NULL;
   int r[4] = {0, 0, 0, 0};
   if (screen_get_window_property_pv(win, SCREEN_PROPERTY_DISPLAY, (void **)&on) ||
       (on && on != displays[d].display) ||
       screen_get_window_property_iv(win, SCREEN_PROPERTY_POSITION, r) ||
       screen_get_window_property_iv(win, SCREEN_PROPERTY_SIZE, r + 2))
      return;
   const int all[4] = {0, 0, displays[d].size[0], displays[d].size[1]};
   const int i = window_index(win);
   if (i >= 0 && (!memcmp(r, old, sizeof(r)) || !memcmp(r, all, sizeof(r))))
      windows[i].full = true;
   if (i < 0 || !windows[i].full || !memcmp(r, now, sizeof(r)))
      return;
   if (screen_set_window_property_iv(win, SCREEN_PROPERTY_POSITION, now) ||
       screen_set_window_property_iv(win, SCREEN_PROPERTY_SIZE, now + 2)) {
      if (verbose)
         fprintf(stderr, "screen-wm: a window: %s\n", strerror(errno));
      return;
   }
   if (verbose)
      printf("screen-wm: window (%d,%d) %dx%d -> (%d,%d) %dx%d\n", r[0], r[1], r[2], r[3],
             now[0], now[1], now[2], now[3]);
}

/* The windows on the display that covered what was shown of it cover what
 * is now.
 */
static void
follow(int d, const int old[4])
{
   for (int i = 0; i < window_count; i++)
      fit(d, windows[i].win, old);
}

static int64_t
now_ms(void)
{
   struct timespec t;
   clock_gettime(CLOCK_MONOTONIC, &t);
   return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static bool
set_viewport(int d, const int viewport[4])
{
   if (screen_set_display_property_iv(displays[d].display, SCREEN_PROPERTY_VIEWPORT_POSITION,
                                      (int *)viewport) ||
       screen_set_display_property_iv(displays[d].display, SCREEN_PROPERTY_VIEWPORT_SIZE,
                                      (int *)viewport + 2)) {
      static unsigned failures;
      if (log_now(&failures))
         fprintf(stderr, "screen-wm: display %d's viewport: %s (%u so far)\n", d,
                 strerror(errno), failures);
      return false;
   }
   return true;
}

/* Whether one visible window alone covers what's shown of display d, of
 * buffers that size (in buffer): what Screen shows as it is.  Must hold
 * lock.
 */
static bool
alone(int d, int buffer[2])
{
   const int *shown = displays[d].shown;
   int visible = 0;
   bool covers = false;
   buffer[0] = buffer[1] = 0;
   for (int i = 0; i < window_count; i++) {
      screen_display_t on = NULL;
      int r[4] = {0, 0, 0, 0}, vis = 0;
      if (screen_get_window_property_pv(windows[i].win, SCREEN_PROPERTY_DISPLAY, (void **)&on) ||
          (on && on != displays[d].display) ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_VISIBLE, &vis) || !vis ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_POSITION, r) ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_SIZE, r + 2) ||
          r[2] <= 0 || r[3] <= 0)
         continue;
      visible++;
      covers = !memcmp(r, shown, sizeof(r));
      if (covers)
         screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_BUFFER_SIZE, buffer);
   }
   return visible == 1 && covers && buffer[0] == shown[2] && buffer[1] == shown[3];
}

/*
 * The display's viewport.  libWFDvirtgpu runs Screen in the largest mode
 * the host's window can take, and Screen shows a window's buffers as they
 * are (no composition) only if the window covers the viewport, all of the
 * display unless set.  But Screen maps the viewport onto the whole mode,
 * what it composes too (scaled to fit, where the host wants what's shown
 * as it is, at its window's size).  So the viewport is all of the display
 * while Screen composes, and what's shown once one window alone covers
 * that, of buffers that size (Screen's to show as it is), and has shown a
 * frame of them: Screen decides whether to compose when the viewport is
 * set, by the window as it is then, and not again, and a window manager
 * hears of a window's first post only.  So 50 ms after, and again later.
 * Must hold lock.
 */
static void
update_viewport(int d)
{
   int buffer[2];
   const int all[4] = {0, 0, displays[d].size[0], displays[d].size[1]};
   const int64_t t = now_ms();
   if (!alone(d, buffer)) {
      displays[d].reapply[0] = displays[d].reapply[1] = 0;
      if (!memcmp(displays[d].viewport, all, sizeof(all)) || !set_viewport(d, all))
         return;
      memcpy(displays[d].viewport, all, sizeof(all));
      if (verbose)
         printf("screen-wm: display %d's viewport is all of it\n", d);
      return;
   }
   /* (the same window and buffers as last time, set or to be) */
   if (!memcmp(buffer, displays[d].viewport_buffer, sizeof(buffer)) &&
       (displays[d].reapply[0] || displays[d].reapply[1] ||
        !memcmp(displays[d].viewport, displays[d].shown, sizeof(displays[d].viewport))))
      return;
   memcpy(displays[d].viewport_buffer, buffer, sizeof(buffer));
   displays[d].reapply[0] = t + 50;
   displays[d].reapply[1] = t + 200;
}

/* Sets the viewports that are due to be what's shown, if one window still
 * covers that alone; whether any are still to be.  Must hold lock.
 */
static bool
reapply_viewports(void)
{
   bool pending = false;
   const int64_t t = now_ms();
   for (int d = 0; d < display_count; d++) {
      for (int k = 0; k < 2; k++) {
         if (!displays[d].reapply[k])
            continue;
         if (t < displays[d].reapply[k]) {
            pending = true;
            continue;
         }
         displays[d].reapply[k] = 0;
         int buffer[2];
         if (!alone(d, buffer) || memcmp(buffer, displays[d].viewport_buffer, sizeof(buffer))) {
            update_viewport(d);
            continue;
         }
         if (set_viewport(d, displays[d].shown)) {
            memcpy(displays[d].viewport, displays[d].shown, sizeof(displays[d].viewport));
            screen_flush_context(ctx, 0);
            if (verbose)
               printf("screen-wm: display %d's viewport is (%d,%d) %dx%d%s\n", d,
                      displays[d].shown[0], displays[d].shown[1], displays[d].shown[2],
                      displays[d].shown[3], k ? " (again)" : "");
         }
      }
   }
   return pending;
}

/*
 * Follows the size of the host's window a display is shown in: the windows
 * that covered what was shown of the display cover what is now, the top
 * left of it of the window's size (no more than all of it), which
 * libWFDvirtgpu shows.  Must hold lock.
 */
static void
follow_host(int d, int width, int height)
{
   const int now[4] = {0, 0, MIN(width, displays[d].size[0]), MIN(height, displays[d].size[1])};
   int old[4];
   memcpy(old, displays[d].shown, sizeof(old));
   if (!memcmp(now, old, sizeof(now)))
      return;
   if (verbose) {
      const int64_t t = now_ms();
      printf("screen-wm: %lld.%03lld display %d: the host's window is %dx%d, %dx%d of it shown\n",
             (long long)(t / 1000), (long long)(t % 1000), d, width, height, now[2], now[3]);
   }
   memcpy(displays[d].shown, now, sizeof(now));
   displays[d].followed_ms = now_ms();
   follow(d, old);
   update_viewport(d);
   screen_flush_context(ctx, 0);
}

/*
 * Whether the windows covering what's shown of display d have buffers of
 * its size: their applications have followed the last change.
 */
static bool
caught_up(int d)
{
   const int *shown = displays[d].shown;
   for (int i = 0; i < window_count; i++) {
      screen_display_t on = NULL;
      int r[4] = {0, 0, 0, 0}, buffer[2] = {0, 0};
      if (screen_get_window_property_pv(windows[i].win, SCREEN_PROPERTY_DISPLAY, (void **)&on) ||
          (on && on != displays[d].display) ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_POSITION, r) ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_SIZE, r + 2) ||
          memcmp(r, shown, sizeof(r)) ||
          screen_get_window_property_iv(windows[i].win, SCREEN_PROPERTY_BUFFER_SIZE, buffer))
         continue;
      if (buffer[0] && buffer[1] && (buffer[0] != shown[2] || buffer[1] != shown[3]))
         return false;
   }
   return true;
}

/*
 * The host's window can change size far faster than applications make
 * swapchains (a drag), and each change before an application has shown a
 * frame of the last one has it start again: it would show nothing until
 * the drag ends.  So, as a Wayland compositor waits for a client's ack,
 * a display follows the host's window once its windows have caught up
 * with the last change and had a frame's time to show it (or after
 * FOLLOW_MAX_MS, for applications that don't follow), to the latest size.
 */
#define FOLLOW_MIN_MS 16
#define FOLLOW_MAX_MS 100

/* Follows the host's latest sizes (target) where it's time to; whether any
 * display has a change still to follow.  Must hold lock.
 */
static bool
follow_targets(void)
{
   bool waiting = false;
   const int64_t t = now_ms();
   for (int d = 0; d < display_count; d++) {
      const int w = MIN(displays[d].target[0], displays[d].size[0]);
      const int h = MIN(displays[d].target[1], displays[d].size[1]);
      if (!w || !h || (w == displays[d].shown[2] && h == displays[d].shown[3]))
         continue;
      const int64_t since = t - displays[d].followed_ms;
      if (since >= FOLLOW_MAX_MS || (since >= FOLLOW_MIN_MS && caught_up(d)))
         follow_host(d, displays[d].target[0], displays[d].target[1]);
      else
         waiting = true;
   }
   return waiting;
}

/* Waits for devg-virtgpu's displays to change, and follows them. */
static void *
watch_host(void *arg)
{
   int fd = -1;
   unsigned failures = 0;
   struct virtgpu_qnx_display_info *info = malloc(sizeof(*info));
   while (info) {
      if (fd < 0)
         fd = open(VIRTGPU_QNX_PATH, O_RDWR | O_CLOEXEC);
      int err = fd < 0 ? errno : 0;
      if (!err)
         err = devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, info, sizeof(*info), NULL);
      if (!err) {
         pthread_mutex_lock(&lock);
         for (int d = 0; d < MAX_DISPLAYS && d < (int)info->count; d++) {
            const struct virtgpu_qnx_display *h = &info->displays[d];
            if ((h->flags & VIRTGPU_QNX_DISPLAY_ENABLED) && h->width && h->height) {
               displays[d].target[0] = (int)h->width;
               displays[d].target[1] = (int)h->height;
            }
         }
         bool waiting = follow_targets();
         waiting |= reapply_viewports();
         pthread_mutex_unlock(&lock);
         struct virtgpu_qnx_wait_display wait = {
            .generation = info->generation,
            .timeout_ns = waiting ? 4000000 : UINT64_MAX,
         };
         err = devctl(fd, DCMD_VIRTGPU_WAIT_DISPLAY, &wait, sizeof(wait), NULL);
         if (!err || err == ETIMEDOUT || err == EINTR)
            continue;
      }
      if (log_now(&failures))
         fprintf(stderr, "screen-wm: %s: %s (the host's window isn't followed)\n",
                 VIRTGPU_QNX_PATH, strerror(err));
      if (fd >= 0)
         close(fd);
      fd = -1;
      sleep(1);
   }
   return NULL;
}

/* -z: the host's window changes size every that many ms */
static void *
fake_host(void *arg)
{
   const int ms = (int)(intptr_t)arg;
   int64_t next = now_ms();
   for (unsigned n = 1;; n++) {
      pthread_mutex_lock(&lock);
      if (now_ms() >= next) {
         for (int d = 0; d < display_count; d++) {
            const int w = displays[d].size[0], h = displays[d].size[1];
            if (w < 4 || h < 4)
               continue;
            displays[d].target[0] = w / 4 + (int)((n * 7919u) % (unsigned)(w * 3 / 4));
            displays[d].target[1] = h / 4 + (int)((n * 104729u) % (unsigned)(h * 3 / 4));
         }
         next += ms;
      }
      follow_targets();
      pthread_mutex_unlock(&lock);
      usleep(MIN(ms, 4) * 1000);
   }
   return NULL;
}

/* Connects to Screen, waiting for it as long as wait_s; false (logged) if it
 * can't.  again: not the first time (Screen restarted).
 */
static bool
connect_screen(int wait_s, bool again, screen_event_t *ev)
{
   bool waited;
   if (!screen_connect("screen-wm", SCREEN_WINDOW_MANAGER_CONTEXT, wait_s, &ctx, &waited))
      return false;
   /* (windows of a Screen that just started weren't sized by a screen-wm
    * before this one) */
   started_ms = waited || again ? INT64_MIN / 2 : now_ms();

   int count = 0;
   screen_display_t *list = NULL;
   if (screen_get_context_property_iv(ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &count) || count < 1 ||
       !(list = calloc((size_t)count, sizeof(*list))) ||
       screen_get_context_property_pv(ctx, SCREEN_PROPERTY_DISPLAYS, (void **)list) ||
       screen_create_event(ev)) {
      fprintf(stderr, "screen-wm: Screen's displays: %s\n", strerror(errno));
      free(list);
      return false;
   }
   printf("screen-wm: %d display%s\n", count, count == 1 ? "" : "s");
   if (count > MAX_DISPLAYS) {
      fprintf(stderr, "screen-wm: the first %d are managed\n", MAX_DISPLAYS);
      count = MAX_DISPLAYS;
   }
   pthread_mutex_lock(&lock);
   for (int i = 0; i < count; i++) {
      /* (the host's window, if it's said already, stays as it is) */
      const int target[2] = {displays[i].target[0], displays[i].target[1]};
      memset(&displays[i], 0, sizeof(displays[i]));
      memcpy(displays[i].target, target, sizeof(target));
      displays[i].display = list[i];
      screen_get_display_property_iv(list[i], SCREEN_PROPERTY_SIZE, displays[i].size);
      displays[i].shown[2] = displays[i].size[0];
      displays[i].shown[3] = displays[i].size[1];
   }
   display_count = count;
   follow_targets();
   pthread_mutex_unlock(&lock);
   free(list);
   return true;
}

/* Screen exited: waits for the next one. */
static bool
reconnect_screen(int wait_s, screen_event_t *ev)
{
   fprintf(stderr, "screen-wm: Screen exited\n");
   pthread_mutex_lock(&lock);
   display_count = 0; /* (so that watch_host() leaves Screen alone) */
   window_count = 0;
   pthread_mutex_unlock(&lock);
   screen_destroy_event(*ev);
   screen_destroy_context(ctx);
   return connect_screen(wait_s, true, ev);
}

int
main(int argc, char **argv)
{
   int opt, fake_ms = 0, wait_s = SERVICE_WAIT_S;
   while ((opt = getopt(argc, argv, "vw:z:")) != -1) {
      if (opt == 'v') {
         verbose = true;
      } else if (opt == 'z') {
         fake_ms = atoi(optarg);
      } else if (opt == 'w') {
         wait_s = atoi(optarg);
      } else {
         fprintf(stderr, "usage: %s [-v] [-w SECONDS] [-z ms]\n", argv[0]);
         return 2;
      }
   }
   setvbuf(stdout, NULL, _IOLBF, 0);

   screen_event_t ev;
   if (!connect_screen(wait_s, false, &ev))
      return 1;
   pthread_t watcher;
   const int err = fake_ms > 0
      ? pthread_create(&watcher, NULL, fake_host, (void *)(intptr_t)fake_ms)
      : pthread_create(&watcher, NULL, watch_host, NULL);
   if (err) {
      fprintf(stderr, "screen-wm: no thread to follow the host's window: %s\n", strerror(err));
      return 1;
   }

   int64_t check = now_ms() + CHECK_MS;
   unsigned failures = 0;
   for (;;) {
      pthread_mutex_lock(&lock);
      const bool pending = reapply_viewports();
      pthread_mutex_unlock(&lock);
      const int why =
         screen_get_event(ctx, ev, pending ? 4000000 : CHECK_MS * 1000000ull) ? errno : 0;
      const bool failed = why && why != ETIMEDOUT && why != EINTR;
      if (failed || now_ms() >= check) {
         if (screen_gone()) {
            if (!reconnect_screen(wait_s, &ev))
               return 1;
            check = now_ms() + CHECK_MS;
            continue;
         }
         check = now_ms() + CHECK_MS;
      }
      if (failed) {
         if (log_now(&failures))
            fprintf(stderr, "screen-wm: screen_get_event: %s (%u so far)\n", strerror(why),
                    failures);
         usleep(100000);
      }
      if (why)
         continue;
      int type = SCREEN_EVENT_NONE;
      screen_get_event_property_iv(ev, SCREEN_PROPERTY_TYPE, &type);
      screen_window_t win = NULL;
      pthread_mutex_lock(&lock);
      switch (type) {
      case SCREEN_EVENT_CREATE:
      case SCREEN_EVENT_POST: /* (its first) */
         if (!screen_get_event_property_pv(ev, SCREEN_PROPERTY_WINDOW, (void **)&win) && win) {
            if (type == SCREEN_EVENT_CREATE) {
               const int i = track(win);
               /* (Screen tells a window manager of the windows there are
                * as it starts, at once)
                */
               if (i >= 0 && now_ms() - started_ms < 500)
                  windows[i].full = true;
               if (verbose)
                  printf("screen-wm: a window (%d)\n", window_count);
            }
            /* made of the display's size, or the size shown before */
            for (int d = 0; d < display_count; d++)
               fit(d, win, displays[d].shown);
            screen_flush_context(ctx, 0);
         }
         break;
      case SCREEN_EVENT_CLOSE:
         if (!screen_get_event_property_pv(ev, SCREEN_PROPERTY_WINDOW, (void **)&win) && win) {
            untrack(win);
            screen_destroy_window(win); /* (the window manager's handle of it) */
         }
         break;
      default:
         break;
      }
      /* (a window came, went, posted, or changed: its size, visibility) */
      if (type == SCREEN_EVENT_CREATE || type == SCREEN_EVENT_POST ||
          type == SCREEN_EVENT_CLOSE || type == SCREEN_EVENT_PROPERTY) {
         for (int d = 0; d < display_count; d++)
            update_viewport(d);
         screen_flush_context(ctx, 0);
      }
      pthread_mutex_unlock(&lock);
   }
}
