/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Tests drivers/virtgpu/edid.c on the build machine: EDIDs made here, then
 * damaged ones, for the sanitizers to find what reads or writes out of
 * bounds (run-virtgpu.sh).
 */

#include "edid.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(c)                                                             \
   do {                                                                      \
      if (!(c)) {                                                            \
         fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c);             \
         exit(1);                                                            \
      }                                                                      \
   } while (0)

static void
fix_sum(uint8_t *block)
{
   uint8_t sum = 0;
   for (unsigned i = 0; i < 127; i++)
      sum += block[i];
   block[127] = (uint8_t)-sum;
}

static void
dtd(uint8_t *d, uint32_t clock_10khz, uint32_t w, uint32_t hblank, uint32_t h,
    uint32_t vblank, uint32_t w_mm, uint32_t h_mm)
{
   d[0] = (uint8_t)clock_10khz;
   d[1] = (uint8_t)(clock_10khz >> 8);
   d[2] = (uint8_t)w;
   d[3] = (uint8_t)hblank;
   d[4] = (uint8_t)((w >> 8) << 4 | hblank >> 8);
   d[5] = (uint8_t)h;
   d[6] = (uint8_t)vblank;
   d[7] = (uint8_t)((h >> 8) << 4 | vblank >> 8);
   d[12] = (uint8_t)w_mm;
   d[13] = (uint8_t)h_mm;
   d[14] = (uint8_t)((w_mm >> 8) << 4 | h_mm >> 8);
}

/* A 1920x1080 at 60 Hz display with a range of 48 to 144 Hz. */
static void
make_base(uint8_t *e)
{
   memset(e, 0, 128);
   memset(e + 1, 0xff, 6);
   e[8] = 0x49; /* "RHT" */
   e[9] = 0x14;
   e[12] = 42;
   e[18] = 1;
   e[19] = 4;
   e[21] = 60;
   e[22] = 34;
   e[24] = 0x01;
   memset(e + 38, 0x01, 16);
   dtd(e + 54, 14850, 1920, 280, 1080, 45, 598, 336);
   e[72 + 3] = 0xfc;
   memcpy(e + 72 + 5, "Display\n     ", 13);
   e[90 + 3] = 0xfd;
   e[90 + 5] = 48;
   e[90 + 6] = 144;
   e[108 + 3] = 0x10;
   fix_sum(e);
}

static void
test_base(void)
{
   uint8_t e[128];
   make_base(e);
   struct virtgpu_qnx_display d = {0};
   CHECK(edid_parse(e, sizeof(e), &d));
   CHECK(d.flags & VIRTGPU_QNX_DISPLAY_EDID);
   CHECK(!strcmp(d.make, "RHT") && !strcmp(d.name, "Display") &&
         !strcmp(d.serial, "42"));
   CHECK(d.width_mm == 598 && d.height_mm == 336);
   CHECK(d.refresh_mhz == 60000 && d.refresh_min_mhz == 48000);
   CHECK(d.mode_count == 1 && d.modes[0].width == 1920 &&
         d.modes[0].height == 1080 &&
         d.modes[0].flags == VIRTGPU_QNX_MODE_PREFERRED);

   e[20]++;
   CHECK(!edid_parse(e, sizeof(e), &d)); /* checksum */
   make_base(e);
   CHECK(!edid_parse(e, sizeof(e) - 1, &d));
}

/* A DisplayID extension of more timings than modes are kept, the last of
 * them preferred, over a base block without any.
 */
static void
test_many_modes(void)
{
   uint8_t e[1024] = {0};
   make_base(e);
   memset(e + 54, 0, 18);
   e[126] = 4;
   fix_sum(e);
   for (unsigned b = 1; b <= 4; b++) {
      uint8_t *x = e + 128 * b;
      x[0] = 0x70;
      x[1] = 0x13;
      x[2] = 3 + 5 * 20;
      x[5] = 0x03;
      x[7] = 5 * 20;
      for (unsigned i = 0; i < 5; i++) {
         uint8_t *t = x + 8 + 20 * i;
         const unsigned w = 1000 + 10 * (5 * b + i);
         t[1] = 0x40; /* 163.85 MHz */
         t[4] = (uint8_t)(w - 1);
         t[5] = (uint8_t)((w - 1) >> 8);
         t[12] = (uint8_t)(999 & 0xff);
         t[13] = 999 >> 8;
      }
      if (b == 1)
         x[8 + 20 * 4 + 3] = 0x80;
      fix_sum(x);
   }
   struct virtgpu_qnx_display d = {0};
   CHECK(edid_parse(e, 128 * 5, &d));
   CHECK(d.mode_count == VIRTGPU_QNX_MAX_MODES);
   CHECK(d.modes[0].width == 1090 &&
         (d.modes[0].flags & VIRTGPU_QNX_MODE_PREFERRED));
}

/* CTA extensions fill the modes before a DisplayID one names the preferred
 * timing.
 */
static void
test_late_preferred(void)
{
   uint8_t e[640] = {0};
   make_base(e);
   memset(e + 54, 0, 18);
   e[126] = 4;
   fix_sum(e);
   for (unsigned b = 1; b <= 3; b++) {
      uint8_t *x = e + 128 * b;
      x[0] = 0x02;
      x[1] = 3;
      x[2] = 4;
      for (unsigned i = 0; i < 6; i++)
         dtd(x + 4 + 18 * i, 7425, 1000 + 10 * (6 * b + i), 100, 720, 30, 0, 0);
      fix_sum(x);
   }
   uint8_t *x = e + 128 * 4;
   x[0] = 0x70;
   x[1] = 0x13;
   x[2] = 3 + 20;
   x[5] = 0x03;
   x[7] = 20;
   x[8 + 1] = 0x40;
   x[8 + 3] = 0x80;
   x[8 + 4] = 2559 & 0xff;
   x[8 + 5] = 2559 >> 8;
   x[8 + 12] = 1439 & 0xff;
   x[8 + 13] = 1439 >> 8;
   fix_sum(x);

   struct virtgpu_qnx_display d = {0};
   CHECK(edid_parse(e, sizeof(e), &d));
   CHECK(d.mode_count == VIRTGPU_QNX_MAX_MODES);
   CHECK(d.modes[0].width == 2560 && d.modes[0].height == 1440 &&
         (d.modes[0].flags & VIRTGPU_QNX_MODE_PREFERRED));
   CHECK(d.modes[1].width == 1060);
}

/* Random extension blocks, with valid checksums and block tags. */
static void
test_damaged(void)
{
   srand(1);
   for (unsigned n = 0; n < 200000; n++) {
      const size_t size = 128 * (size_t)(1 + rand() % 4);
      uint8_t *e = malloc(size);
      CHECK(e);
      make_base(e);
      for (unsigned i = 0; i < 8; i++)
         e[8 + rand() % 119] = (uint8_t)rand();
      e[126] = (uint8_t)rand();
      fix_sum(e);
      for (size_t b = 128; b < size; b += 128) {
         for (unsigned i = 0; i < 128; i++)
            e[b + i] = (uint8_t)(rand() >> 8);
         e[b] = rand() & 1 ? 0x70 : 0x02;
         if (rand() & 1)
            e[b + 1] = 0x13;
         fix_sum(e + b);
      }
      struct virtgpu_qnx_display d = {0};
      CHECK(edid_parse(e, size, &d));
      CHECK(d.mode_count <= VIRTGPU_QNX_MAX_MODES);
      CHECK(memchr(d.name, 0, sizeof(d.name)) &&
            memchr(d.serial, 0, sizeof(d.serial)));
      for (unsigned i = 0; i < d.mode_count; i++)
         CHECK(d.modes[i].width && d.modes[i].height);
      free(e);
   }
}

int
main(void)
{
   test_base();
   test_many_modes();
   test_late_preferred();
   test_damaged();
   puts("edid: ok");
   return 0;
}
