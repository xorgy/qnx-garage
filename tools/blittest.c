/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * blittest: tests screen-virtgpu.so's blitter (Screen's composition on the
 * GPU) outside Screen.  Makes buffers with the allocator's library
 * (libvirtgpu-screen.so) the CPU can read, draws a pattern in one, and
 * checks what fills and blits (copies, scaled, rotated, flipped, blended)
 * leave in another.  Exits 0 if all of them hold.
 *
 *   blittest [path of screen-virtgpu.so]
 */

#include <dlfcn.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <screen/blit.h>
#include <screen/screen.h>

#include "virtgpu_screen.h"

static win_blit_module_t mod;
static win_blit_ctx_t ctx;
static int failures;

struct buf {
   struct vgs_image vgs;
   win_image_t img;
   win_handle_t h;
};

static void
make(struct buf *b, int w, int h, int format)
{
   if (vgs_image_create(w, h, format, SCREEN_USAGE_READ | SCREEN_USAGE_WRITE, &b->vgs)) {
      fprintf(stderr, "blittest: no buffer\n");
      exit(1);
   }
   b->img = (win_image_t){
      .width = w,
      .height = h,
      .format = format,
      .usage = SCREEN_USAGE_READ | SCREEN_USAGE_WRITE,
      .strides = {(int)b->vgs.stride, (int)b->vgs.stride},
      .vaddr = (uint8_t *)b->vgs.vaddr + b->vgs.offset,
      .size = (int)b->vgs.size,
   };
   vgs_set_image_token(&b->img, b->vgs.token);
   b->h = mod.funcs.alloc(ctx, &b->img);
   if (!b->h) {
      fprintf(stderr, "blittest: the blitter took no buffer\n");
      exit(1);
   }
}

static uint32_t *
px(struct buf *b, int x, int y)
{
   return (uint32_t *)((uint8_t *)b->img.vaddr + (size_t)y * b->img.strides[0]) + x;
}

static void
expect(const char *what, struct buf *b, int x, int y, uint32_t want, int tolerance)
{
   const uint32_t got = *px(b, x, y);
   bool ok = true;
   for (int s = 0; s < 32; s += 8) {
      const int d = (int)((got >> s) & 0xff) - (int)((want >> s) & 0xff);
      ok &= abs(d) <= tolerance;
   }
   if (!ok) {
      printf("  %s: (%d,%d) is %08x, not %08x\n", what, x, y, got, want);
      failures++;
   }
}

/* The source's pattern: x in red, y in green, opaque. */
static uint32_t
pattern(int x, int y)
{
   return 0xff000000u | (uint32_t)(x & 0xff) << 16 | (uint32_t)(y & 0xff) << 8 | 0x40;
}

int
main(int argc, char **argv)
{
   void *lib = dlopen(argc > 1 ? argv[1] : "screen-virtgpu.so", RTLD_NOW);
   void (*getfuncs)(win_blit_module_t *) =
      lib ? (void (*)(win_blit_module_t *))dlsym(lib, "win_blit_module_getfuncs") : NULL;
   if (!getfuncs) {
      fprintf(stderr, "blittest: %s\n", dlerror());
      return 1;
   }
   getfuncs(&mod);
   if (mod.funcs.ctx_init(&ctx)) {
      fprintf(stderr, "blittest: no blitter\n");
      return 1;
   }

   struct buf src, dst;
   make(&src, 64, 32, SCREEN_FORMAT_RGBA8888);
   make(&dst, 128, 128, SCREEN_FORMAT_RGBA8888);
   for (int y = 0; y < 32; y++)
      for (int x = 0; x < 64; x++)
         *px(&src, x, y) = pattern(x, y);

   /* fill */
   const win_rect_t all = {0, 0, 128, 128};
   mod.funcs.fill(ctx, dst.h, &all, 0xff102030, 255);
   mod.funcs.finish(ctx);
   expect("fill", &dst, 0, 0, 0xff102030, 0);
   expect("fill", &dst, 127, 127, 0xff102030, 0);

   /* a copy */
   win_blit_t b = {.sx = 0, .sy = 0, .sw = 64, .sh = 32, .dx = 10, .dy = 20, .dw = 64, .dh = 32,
                   .transp = SCREEN_TRANSPARENCY_NONE, .global_alpha = 255};
   mod.funcs.blit(ctx, src.h, dst.h, &b);
   mod.funcs.finish(ctx);
   expect("copy", &dst, 10, 20, pattern(0, 0), 0);
   expect("copy", &dst, 10 + 63, 20 + 31, pattern(63, 31), 0);
   expect("copy", &dst, 10 + 5, 20 + 7, pattern(5, 7), 0);
   expect("copy, around it", &dst, 9, 20, 0xff102030, 0);
   expect("copy, around it", &dst, 74, 52, 0xff102030, 0);

   /* rotated 90 degrees clockwise: the source's bottom left is the top left */
   mod.funcs.fill(ctx, dst.h, &all, 0xff000000, 255);
   b = (win_blit_t){.sw = 64, .sh = 32, .dw = 32, .dh = 64, .transp = SCREEN_TRANSPARENCY_NONE,
                    .global_alpha = 255, .rotation = 90};
   mod.funcs.blit(ctx, src.h, dst.h, &b);
   mod.funcs.finish(ctx);
   expect("rotated", &dst, 0, 0, pattern(0, 31), 0);
   expect("rotated", &dst, 31, 0, pattern(0, 0), 0);
   expect("rotated", &dst, 31, 63, pattern(63, 0), 0);

   /* flipped and mirrored */
   b = (win_blit_t){.sw = 64, .sh = 32, .dw = 64, .dh = 32, .transp = SCREEN_TRANSPARENCY_NONE,
                    .global_alpha = 255, .flip = 1, .mirror = 1};
   mod.funcs.blit(ctx, src.h, dst.h, &b);
   mod.funcs.finish(ctx);
   expect("flipped and mirrored", &dst, 0, 0, pattern(63, 31), 0);
   expect("flipped and mirrored", &dst, 63, 31, pattern(0, 0), 0);

   /* scaled twice up (linear filtering, so inside a texel's area) */
   b = (win_blit_t){.sw = 64, .sh = 32, .dw = 128, .dh = 64, .transp = SCREEN_TRANSPARENCY_NONE,
                    .global_alpha = 255};
   mod.funcs.blit(ctx, src.h, dst.h, &b);
   mod.funcs.finish(ctx);
   expect("scaled", &dst, 0, 0, pattern(0, 0), 1);
   expect("scaled", &dst, 127, 63, pattern(63, 31), 1);

   /* half transparent over white: halfway */
   mod.funcs.fill(ctx, dst.h, &all, 0xffffffff, 255);
   b = (win_blit_t){.sw = 64, .sh = 32, .dw = 64, .dh = 32,
                    .transp = SCREEN_TRANSPARENCY_SOURCE_OVER, .global_alpha = 128};
   mod.funcs.blit(ctx, src.h, dst.h, &b);
   mod.funcs.finish(ctx);
   const uint32_t p = pattern(32, 16);
   const uint32_t half = 0xff000000u | (((((p >> 16) & 0xff) + 255) / 2) << 16) |
                         (((((p >> 8) & 0xff) + 255) / 2) << 8) | (((p & 0xff) + 255) / 2);
   expect("blended", &dst, 32, 16, half, 2);

   /* a fill blended: half black over white */
   const win_rect_t corner = {100, 100, 110, 110}; /* (to 109, 109) */
   mod.funcs.fill(ctx, dst.h, &corner, 0xff000000, 128);
   mod.funcs.finish(ctx);
   expect("fill blended", &dst, 105, 105, 0xff7f7f7f, 2);

   /* a window on a display's framebuffer, as Screen composites it: a fill
    * of all of it, then the window's buffer at the top left
    */
   struct buf win, fb;
   make(&win, 2320, 480, SCREEN_FORMAT_RGBA8888);
   make(&fb, 2560, 1440, SCREEN_FORMAT_RGBA8888);
   for (int y = 0; y < 480; y++)
      for (int x = 0; x < 2320; x++)
         *px(&win, x, y) = pattern(x, y);
   const win_rect_t screen = {0, 0, 2560, 1440};
   for (int frame = 0; frame < 3; frame++) {
      mod.funcs.fill(ctx, fb.h, &screen, 0xff000000, 255);
      b = (win_blit_t){.sw = 2320, .sh = 480, .dw = 2320, .dh = 480,
                       .transp = SCREEN_TRANSPARENCY_NONE, .global_alpha = 255};
      mod.funcs.blit(ctx, win.h, fb.h, &b);
      mod.funcs.flush(ctx);
   }
   mod.funcs.finish(ctx);
   expect("window", &fb, 0, 0, pattern(0, 0), 0);
   expect("window", &fb, 2319, 479, pattern(2319, 479), 0);
   expect("window, beside it", &fb, 2320, 0, 0xff000000, 0);
   expect("window, below it", &fb, 1280, 720, 0xff000000, 0);

   printf("%s\n", failures ? "FAILED" : "ok");
   return failures ? 1 : 0;
}
