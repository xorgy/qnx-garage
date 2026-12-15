/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screentest: a Screen client that draws with the CPU.  Makes a window
 * (fullscreen, or WxH), describes its buffers as Screen gives them to
 * clients (SCREEN_PROPERTY_NATIVE_IMAGE: whether a buffer is one of
 * devg-virtgpu's, by the file of it Screen gives the client), then draws
 * FRAMES frames of a moving pattern, posting each, and reports what
 * posting costs.  The window's buffers are for the display
 * (SCREEN_USAGE_DISPLAY), which lets Screen show them directly (bypassing
 * composition) where they cover it; -c leaves that out, for Screen to
 * composite them.
 *
 * -u USAGE sets the buffers' usage (SCREEN_USAGE_*, in hex) instead, and
 * only describes them.  -e SECONDS then prints the input events the window
 * gets for that long; -k SECONDS keeps the window that long before it
 * goes.
 *
 *   screentest [-n FRAMES] [-s WxH] [-f rgbx8888|rgba8888|bgrx8888] [-b BUFFERS] [-c]
 *              [-u USAGE] [-e SECONDS] [-k SECONDS]
 */

#include <devctl.h>
#include <errno.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <screen/iomsg.h>
#include <screen/screen.h>

#include "virtgpu_qnx.h"

static void
die(const char *what)
{
   fprintf(stderr, "screentest: %s: %s\n", what, strerror(errno));
   exit(1);
}

static uint64_t
now_ns(void)
{
   struct timespec ts;
   clock_gettime(CLOCK_MONOTONIC, &ts);
   return (uint64_t)ts.tv_sec * 1000000000u + ts.tv_nsec;
}

int
main(int argc, char **argv)
{
   int frames = 300, w = 0, h = 0, nbuf = 2, format = SCREEN_FORMAT_RGBX8888;
   bool composite = false;
   int usage_override = 0;
   int event_seconds = 0, keep_seconds = 0;
   int opt;
   while ((opt = getopt(argc, argv, "n:s:f:b:cu:e:k:")) != -1) {
      switch (opt) {
      case 'e': event_seconds = atoi(optarg); break;
      case 'k': keep_seconds = atoi(optarg); break;
      case 'u': usage_override = (int)strtol(optarg, NULL, 16); break;
      case 'c': composite = true; break;
      case 'n': frames = atoi(optarg); break;
      case 's': sscanf(optarg, "%dx%d", &w, &h); break;
      case 'b': nbuf = atoi(optarg); break;
      case 'f':
         format = !strcmp(optarg, "rgba8888")   ? SCREEN_FORMAT_RGBA8888
                  : !strcmp(optarg, "bgrx8888") ? SCREEN_FORMAT_BGRX8888
                                                : SCREEN_FORMAT_RGBX8888;
         break;
      default:
         fprintf(stderr, "usage: %s [-n FRAMES] [-s WxH] [-f FORMAT] [-b BUFFERS] [-c] [-u USAGE] "
                 "[-e SECONDS] [-k SECONDS]\n",
                 argv[0]);
         return 2;
      }
   }
   if (nbuf < 1 || nbuf > 8) {
      fprintf(stderr, "screentest: 1 to 8 buffers\n");
      return 2;
   }

   screen_context_t ctx;
   if (screen_create_context(&ctx, SCREEN_APPLICATION_CONTEXT))
      die("screen_create_context");
   int ndisplays = 0;
   screen_get_context_property_iv(ctx, SCREEN_PROPERTY_DISPLAY_COUNT, &ndisplays);
   screen_display_t *displays = calloc(ndisplays > 0 ? (size_t)ndisplays : 1, sizeof(*displays));
   if (ndisplays < 1 || !displays ||
       screen_get_context_property_pv(ctx, SCREEN_PROPERTY_DISPLAYS, (void **)displays))
      die("no displays");
   int dsize[2];
   screen_get_display_property_iv(displays[0], SCREEN_PROPERTY_SIZE, dsize);
   if (!w) {
      w = dsize[0];
      h = dsize[1];
   }
   printf("display: %dx%d (%d displays)\n", dsize[0], dsize[1], ndisplays);

   screen_window_t win;
   if (screen_create_window(&win, ctx))
      die("screen_create_window");
   const int usage = usage_override ? usage_override
                                    : SCREEN_USAGE_WRITE | SCREEN_USAGE_NATIVE |
                                         (composite ? 0 : SCREEN_USAGE_DISPLAY);
   const int size[2] = {w, h};
   screen_set_window_property_iv(win, SCREEN_PROPERTY_USAGE, &usage);
   screen_set_window_property_iv(win, SCREEN_PROPERTY_FORMAT, &format);
   screen_set_window_property_iv(win, SCREEN_PROPERTY_BUFFER_SIZE, size);
   screen_set_window_property_iv(win, SCREEN_PROPERTY_SIZE, size);
   if (screen_create_window_buffers(win, nbuf))
      die("screen_create_window_buffers");

   screen_buffer_t bufs[8];
   if (screen_get_window_property_pv(win, SCREEN_PROPERTY_RENDER_BUFFERS, (void **)bufs))
      die("SCREEN_PROPERTY_RENDER_BUFFERS");
   for (int i = 0; i < nbuf; i++) {
      win_image_t *img = NULL;
      int stride = 0;
      void *ptr = NULL;
      screen_get_buffer_property_pv(bufs[i], SCREEN_PROPERTY_NATIVE_IMAGE, (void **)&img);
      screen_get_buffer_property_iv(bufs[i], SCREEN_PROPERTY_STRIDE, &stride);
      screen_get_buffer_property_pv(bufs[i], SCREEN_PROPERTY_POINTER, &ptr);
      printf("buffer %d: pointer %p, stride %d", i, ptr, stride);
      if (img)
         printf("; native image: %dx%d format %d usage 0x%x flags 0x%x fd %d offset %" PRId64
                " size %d paddr 0x%" PRIx64 " cvaddr 0x%" PRIxPTR " dvaddr 0x%" PRIxPTR
                " share_flags 0x%x modifier 0x%" PRIx64,
                img->width, img->height, img->format, img->usage, img->flags, img->fd,
                (int64_t)img->offset, img->size, (uint64_t)img->paddr, (uintptr_t)img->cvaddr,
                (uintptr_t)img->dvaddr, img->share_flags, img->modifier);
      /* devg-virtgpu's: the blob's file, which Screen makes the client's
       * own file descriptor, in dvaddr (see docs/screen.md) */
      struct virtgpu_qnx_bound bound;
      if (img && (img->share_flags & WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD) &&
          !devctl((int)(intptr_t)img->dvaddr, DCMD_VIRTGPU_BOUND, &bound, sizeof(bound), NULL))
         printf("; devg-virtgpu's resource %u (token %016" PRIx64 ", %" PRIu64 " bytes, modifier 0x%" PRIx64 ")",
                bound.res_id, bound.token, bound.size, bound.modifier);
      printf("\n");
   }

   if (usage_override)
      frames = event_seconds ? 1 : 0;
   uint64_t draw = 0, post = 0, worst = 0;
   const uint64_t start = now_ns();
   for (int f = 0; f < frames; f++) {
      screen_buffer_t b[8];
      screen_get_window_property_pv(win, SCREEN_PROPERTY_RENDER_BUFFERS, (void **)b);
      void *ptr;
      int stride;
      screen_get_buffer_property_pv(b[0], SCREEN_PROPERTY_POINTER, &ptr);
      screen_get_buffer_property_iv(b[0], SCREEN_PROPERTY_STRIDE, &stride);
      const uint64_t t0 = now_ns();
      for (int y = 0; y < h; y++) {
         uint32_t *row = (uint32_t *)((uint8_t *)ptr + (size_t)y * stride);
         const uint32_t g = (uint32_t)((y + f * 4) & 0xff) << 8;
         for (int x = 0; x < w; x++)
            row[x] = 0xff000000u | (uint32_t)((x + f * 4) & 0xff) << 16 | g | (uint32_t)(f & 0xff);
      }
      const uint64_t t1 = now_ns();
      const int rect[4] = {0, 0, w, h};
      if (screen_post_window(win, b[0], 1, rect, 0))
         die("screen_post_window");
      const uint64_t t2 = now_ns();
      draw += t1 - t0;
      post += t2 - t1;
      if (t2 - t1 > worst)
         worst = t2 - t1;
   }
   const double secs = (now_ns() - start) / 1e9;
   if (frames > 0)
      printf("%d frames of %dx%d in %.2f s: %.1f frames/s; drawing %.2f ms, posting %.3f ms a "
             "frame (worst %.2f ms)\n",
             frames, w, h, secs, frames / secs, draw / 1e6 / frames, post / 1e6 / frames,
             worst / 1e6);
   if (event_seconds) {
      /* Focus: the window gets input. */
      screen_event_t ev;
      screen_create_event(&ev);
      const uint64_t until = now_ns() + (uint64_t)event_seconds * 1000000000u;
      while (now_ns() < until) {
         if (screen_get_event(ctx, ev, 100000000))
            break;
         int type = SCREEN_EVENT_NONE;
         screen_get_event_property_iv(ev, SCREEN_PROPERTY_TYPE, &type);
         int pos[2] = {0, 0}, src[2] = {0, 0}, size[2] = {0, 0}, buttons = 0, wheel = 0,
             hwheel = 0, sym = 0, cap = 0, scan = 0, flags = 0, id = 0, mods = 0;
         screen_get_event_property_iv(ev, SCREEN_PROPERTY_FLAGS, &flags);
         screen_get_event_property_iv(ev, SCREEN_PROPERTY_MODIFIERS, &mods);
         switch (type) {
         case SCREEN_EVENT_NONE:
            break;
         case SCREEN_EVENT_KEYBOARD:
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_SYM, &sym);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_KEY_CAP, &cap);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_SCAN, &scan);
            printf("keyboard: %s%s sym 0x%x cap 0x%x scan 0x%x flags 0x%x modifiers 0x%x\n",
                   flags & SCREEN_FLAG_KEY_DOWN ? "down" : "up",
                   flags & SCREEN_FLAG_KEY_REPEAT ? " (repeat)" : "", sym, cap, scan, flags, mods);
            break;
         /* (the positions as Screen gives them: of the event, of the buffer
          * when flags has SCREEN_FLAG_SOURCE_POSITION_VALID)
          */
         case SCREEN_EVENT_POINTER:
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_POSITION, pos);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_SOURCE_POSITION, src);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_BUTTONS, &buttons);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_MOUSE_WHEEL, &wheel);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_MOUSE_HORIZONTAL_WHEEL, &hwheel);
            printf("pointer: (%d, %d) source (%d, %d) buttons 0x%x wheel %d %d flags 0x%x "
                   "modifiers 0x%x\n",
                   pos[0], pos[1], src[0], src[1], buttons, wheel, hwheel, flags, mods);
            break;
         case SCREEN_EVENT_MTOUCH_TOUCH:
         case SCREEN_EVENT_MTOUCH_MOVE:
         case SCREEN_EVENT_MTOUCH_RELEASE:
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_POSITION, pos);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_SOURCE_POSITION, src);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_SIZE, size);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_TOUCH_ID, &id);
            screen_get_event_property_iv(ev, SCREEN_PROPERTY_BUTTONS, &buttons);
            printf("touch %d: %s (%d, %d) source (%d, %d) size %dx%d buttons 0x%x flags 0x%x\n",
                   id,
                   type == SCREEN_EVENT_MTOUCH_TOUCH  ? "down"
                   : type == SCREEN_EVENT_MTOUCH_MOVE ? "move"
                                                      : "up",
                   pos[0], pos[1], src[0], src[1], size[0], size[1], buttons, flags);
            break;
         default:
            printf("event %d\n", type);
            break;
         }
         fflush(stdout);
      }
   }
   if (keep_seconds > 0)
      sleep((unsigned)keep_seconds);
   screen_destroy_window(win);
   screen_destroy_context(ctx);
   return 0;
}
