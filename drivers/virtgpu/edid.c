/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Reads what a display is from its EDID: the base block (VESA E-EDID 1.4)
 * for the identity, size, preferred timing, and range limits; DisplayID
 * (1.3) for preferred timings a base block cannot hold; and the VESA
 * Display Device Data Block of a CTA-861 extension for the subpixel
 * layout.
 */

#include "edid.h"

#include <string.h>

/* Adds a mode unless it is there already; the preferred one goes first. */
static void
add_mode(struct virtgpu_qnx_display *d, uint32_t width, uint32_t height,
         uint32_t refresh_mhz, bool preferred)
{
   if (!width || !height)
      return;
   for (uint32_t i = 0; i < d->mode_count; i++) {
      struct virtgpu_qnx_mode *m = &d->modes[i];
      /* the same mode, give or take rounding */
      if (m->width == width && m->height == height &&
          (m->refresh_mhz + 500) / 1000 == (refresh_mhz + 500) / 1000) {
         if (preferred && !(m->flags & VIRTGPU_QNX_MODE_PREFERRED)) {
            const struct virtgpu_qnx_mode t = *m;
            memmove(&d->modes[1], &d->modes[0], i * sizeof(*m));
            d->modes[0] = t;
            d->modes[0].flags |= VIRTGPU_QNX_MODE_PREFERRED;
            d->modes[0].refresh_mhz = refresh_mhz;
         }
         return;
      }
   }
   if (d->mode_count == VIRTGPU_QNX_MAX_MODES) {
      if (!preferred)
         return;
      d->mode_count--; /* the preferred one is worth the last's place */
   }
   const struct virtgpu_qnx_mode m = {
      .width = width,
      .height = height,
      .refresh_mhz = refresh_mhz,
      .flags = preferred ? VIRTGPU_QNX_MODE_PREFERRED : 0,
   };
   if (preferred) {
      memmove(&d->modes[1], &d->modes[0], d->mode_count * sizeof(m));
      d->modes[0] = m;
   } else {
      d->modes[d->mode_count] = m;
   }
   d->mode_count++;
}

/* Standard timings (bytes 38-53): width, aspect ratio, and rate. */
static void
add_standard_timings(const uint8_t *edid, struct virtgpu_qnx_display *d)
{
   for (unsigned i = 38; i < 54; i += 2) {
      const uint8_t b0 = edid[i], b1 = edid[i + 1];
      if ((b0 == 0x01 && b1 == 0x01) || b0 == 0x00)
         continue;
      const uint32_t width = (b0 + 31) * 8;
      uint32_t height;
      switch (b1 >> 6) {
      case 0: height = width * 10 / 16; break;
      case 1: height = width * 3 / 4; break;
      case 2: height = width * 4 / 5; break;
      default: height = width * 9 / 16; break;
      }
      add_mode(d, width, height, ((b1 & 0x3f) + 60) * 1000, false);
   }
}

/* Established timings (bytes 35-37), but for the interlaced one. */
static void
add_established_timings(const uint8_t *edid, struct virtgpu_qnx_display *d)
{
   static const struct {
      uint8_t byte, bit;
      uint16_t width, height, hz;
   } modes[] = {
      {35, 7, 720, 400, 70},  {35, 6, 720, 400, 88},  {35, 5, 640, 480, 60},
      {35, 4, 640, 480, 67},  {35, 3, 640, 480, 72},  {35, 2, 640, 480, 75},
      {35, 1, 800, 600, 56},  {35, 0, 800, 600, 60},  {36, 7, 800, 600, 72},
      {36, 6, 800, 600, 75},  {36, 5, 832, 624, 75},  {36, 3, 1024, 768, 60},
      {36, 2, 1024, 768, 70}, {36, 1, 1024, 768, 75}, {36, 0, 1280, 1024, 75},
      {37, 7, 1152, 870, 75},
   };
   for (unsigned i = 0; i < sizeof(modes) / sizeof(modes[0]); i++) {
      if (edid[modes[i].byte] & (1u << modes[i].bit))
         add_mode(d, modes[i].width, modes[i].height, modes[i].hz * 1000,
                  false);
   }
}

static bool
block_valid(const uint8_t *b)
{
   uint8_t sum = 0;
   for (unsigned i = 0; i < 128; i++)
      sum += b[i];
   return sum == 0;
}

/* Copies a descriptor string (up to 13 bytes, ended by a newline). */
static void
copy_text(char *dst, size_t size, const uint8_t *src)
{
   size_t n = 0;
   while (n < 13 && n + 1 < size && src[n] != '\n' && src[n] != '\0') {
      dst[n] = src[n] >= 0x20 && src[n] < 0x7f ? (char)src[n] : '?';
      n++;
   }
   while (n > 0 && dst[n - 1] == ' ')
      n--;
   dst[n] = '\0';
}

/* Refresh rate in mHz of a timing: clock (Hz) / (htotal * vtotal). */
static uint32_t
refresh_mhz(uint64_t clock_hz, uint32_t htotal, uint32_t vtotal)
{
   if (!htotal || !vtotal)
      return 0;
   const uint64_t total = (uint64_t)htotal * vtotal;
   return (uint32_t)((clock_hz * 1000 + total / 2) / total);
}

struct timing {
   uint32_t width;
   uint32_t height;
   uint32_t refresh_mhz;
   uint32_t width_mm;
   uint32_t height_mm;
};

/* A detailed timing descriptor of the base block (or a CTA extension). */
static bool
parse_dtd(const uint8_t *d, struct timing *t)
{
   const uint32_t clock = d[0] | (d[1] << 8); /* 10 kHz units */
   if (!clock)
      return false; /* a display descriptor */
   const uint32_t hactive = d[2] | ((d[4] & 0xf0) << 4);
   const uint32_t hblank = d[3] | ((d[4] & 0x0f) << 8);
   const uint32_t vactive = d[5] | ((d[7] & 0xf0) << 4);
   const uint32_t vblank = d[6] | ((d[7] & 0x0f) << 8);
   *t = (struct timing){
      .width = hactive,
      .height = vactive,
      .refresh_mhz =
         refresh_mhz((uint64_t)clock * 10000, hactive + hblank, vactive + vblank),
      .width_mm = d[12] | ((d[14] & 0xf0) << 4),
      .height_mm = d[13] | ((d[14] & 0x0f) << 8),
   };
   return true;
}

/* The preferred DisplayID 1.3 type I timing, if a DisplayID extension has
 * one.  Returns whether it found one.
 */
static bool
parse_displayid(const uint8_t *b, struct timing *t, uint32_t *width_mm,
                uint32_t *height_mm, struct virtgpu_qnx_display *disp)
{
   const unsigned len = b[2];
   if ((b[1] >> 4) != 1 || 5 + len > 127)
      return false;

   bool found = false;
   for (unsigned off = 5; off + 3 <= 5 + len;) {
      const uint8_t tag = b[off];
      const unsigned blen = b[off + 2];
      const uint8_t *p = b + off + 3;
      if (off + 3 + blen > 5 + len)
         break;

      if (tag == 0x01 && blen >= 12) {
         /* Display Parameters: image size in 0.1 mm */
         *width_mm = (p[0] | (p[1] << 8)) / 10;
         *height_mm = (p[2] | (p[3] << 8)) / 10;
      } else if (tag == 0x03) {
         /* Type I detailed timings, 20 bytes each */
         for (unsigned i = 0; i + 20 <= blen; i += 20) {
            const uint8_t *d = p + i;
            const uint64_t clock = (d[0] | (d[1] << 8) | (d[2] << 16)) + 1;
            const uint32_t hactive = (d[4] | (d[5] << 8)) + 1;
            const uint32_t hblank = (d[6] | (d[7] << 8)) + 1;
            const uint32_t vactive = (d[12] | (d[13] << 8)) + 1;
            const uint32_t vblank = (d[14] | (d[15] << 8)) + 1;
            const bool preferred = d[3] & 0x80;
            const uint32_t rate =
               refresh_mhz(clock * 10000, hactive + hblank, vactive + vblank);
            if (!(d[3] & 0x10)) /* not interlaced */
               add_mode(disp, hactive, vactive, rate, false);
            if (preferred || !found) {
               *t = (struct timing){
                  .width = hactive,
                  .height = vactive,
                  .refresh_mhz = rate,
               };
               found = true;
            }
         }
      }
      off += 3 + blen;
   }
   return found;
}

/* The subpixel layout of a VESA Display Device Data Block in a CTA-861
 * extension, or VIRTGPU_QNX_SUBPIXEL_UNKNOWN.
 */
static uint32_t
parse_cta_subpixel(const uint8_t *b)
{
   const unsigned end = b[2]; /* where the detailed timings start */
   if (end < 4 || end > 127)
      return VIRTGPU_QNX_SUBPIXEL_UNKNOWN;

   for (unsigned off = 4; off < end;) {
      const unsigned tag = b[off] >> 5;
      const unsigned len = b[off] & 0x1f;
      if (off + 1 + len > end)
         break;
      /* extended tag 0x02: VESA DDDB, 30 bytes after the extended tag */
      if (tag == 7 && len >= 31 && b[off + 1] == 0x02) {
         switch (b[off + 2 + 11]) {
         case 0x01: /* RGB vertical stripes */
            return VIRTGPU_QNX_SUBPIXEL_HORIZONTAL_RGB;
         case 0x02: /* RGB horizontal stripes */
            return VIRTGPU_QNX_SUBPIXEL_VERTICAL_RGB;
         default:
            return VIRTGPU_QNX_SUBPIXEL_UNKNOWN;
         }
      }
      off += 1 + len;
   }
   return VIRTGPU_QNX_SUBPIXEL_UNKNOWN;
}

bool
edid_parse(const uint8_t *edid, size_t size, struct virtgpu_qnx_display *d)
{
   static const uint8_t header[8] = {0x00, 0xff, 0xff, 0xff,
                                     0xff, 0xff, 0xff, 0x00};
   if (size < 128 || memcmp(edid, header, 8) || !block_valid(edid))
      return false;

   /* manufacturer: three letters of five bits, big-endian */
   const uint16_t mfg = (edid[8] << 8) | edid[9];
   d->make[0] = '@' + ((mfg >> 10) & 0x1f);
   d->make[1] = '@' + ((mfg >> 5) & 0x1f);
   d->make[2] = '@' + (mfg & 0x1f);
   d->make[3] = '\0';

   /* screen size in cm, refined below */
   uint32_t width_mm = edid[21] * 10, height_mm = edid[22] * 10;
   const bool continuous = edid[24] & 0x01;

   struct timing preferred = {0};
   bool have_preferred = false;
   uint32_t range_min_hz = 0, range_max_hz = 0;

   for (unsigned i = 0; i < 4; i++) {
      const uint8_t *desc = edid + 54 + 18 * i;
      struct timing t;
      if (parse_dtd(desc, &t)) {
         /* the first is the preferred timing (EDID 1.4) */
         if (!have_preferred) {
            preferred = t;
            have_preferred = true;
         }
         if (!(desc[17] & 0x80)) /* not interlaced */
            add_mode(d, t.width, t.height, t.refresh_mhz, false);
         continue;
      }
      switch (desc[3]) {
      case 0xfc:
         copy_text(d->name, sizeof(d->name), desc + 5);
         break;
      case 0xff:
         copy_text(d->serial, sizeof(d->serial), desc + 5);
         break;
      case 0xfd: {
         /* range limits, with offsets for rates of 256 Hz and more */
         const uint8_t flags = desc[4];
         range_min_hz = desc[5] + ((flags & 0x03) == 0x03 ? 255 : 0);
         range_max_hz = desc[6] + ((flags & 0x02) ? 255 : 0);
         break;
      }
      default:
         break;
      }
   }

   /* a numeric serial number, if there is no string */
   const uint32_t serial =
      edid[12] | (edid[13] << 8) | (edid[14] << 16) | ((uint32_t)edid[15] << 24);
   if (!d->serial[0] && serial) {
      char digits[11];
      int n = 0;
      for (uint32_t v = serial; v; v /= 10)
         digits[n++] = '0' + v % 10;
      for (int i = 0; i < n; i++)
         d->serial[i] = digits[n - 1 - i];
      d->serial[n] = '\0';
   }

   uint32_t subpixel = VIRTGPU_QNX_SUBPIXEL_UNKNOWN;
   const unsigned blocks = 1 + edid[126];
   for (unsigned i = 1; i < blocks && 128 * (i + 1) <= size; i++) {
      const uint8_t *b = edid + 128 * i;
      if (!block_valid(b))
         continue;
      struct timing t;
      uint32_t did_w = 0, did_h = 0;
      switch (b[0]) {
      case 0x02: /* CTA-861 */
         subpixel = parse_cta_subpixel(b);
         /* its detailed timings follow the data blocks */
         for (unsigned off = b[2]; off >= 4 && off + 18 <= 127; off += 18) {
            if (!parse_dtd(b + off, &t))
               break;
            if (!(b[off + 17] & 0x80))
               add_mode(d, t.width, t.height, t.refresh_mhz, false);
         }
         break;
      case 0x70: /* DisplayID */
         /* A DisplayID preferred timing beats the base block's, which may be
          * a lower rate one for sources that know no better.
          */
         if (parse_displayid(b, &t, &did_w, &did_h, d)) {
            if (!have_preferred || (t.width == preferred.width &&
                                    t.height == preferred.height) ||
                !preferred.width)
               preferred.refresh_mhz = t.refresh_mhz;
            if (!have_preferred) {
               preferred.width = t.width;
               preferred.height = t.height;
               have_preferred = true;
            }
         }
         if (did_w && did_h) {
            width_mm = did_w;
            height_mm = did_h;
         }
         break;
      default:
         break;
      }
   }

   /* The preferred timing's size is in mm, the base block's in cm. */
   if (preferred.width_mm && preferred.height_mm) {
      width_mm = preferred.width_mm;
      height_mm = preferred.height_mm;
   }

   if (have_preferred)
      add_mode(d, preferred.width, preferred.height, preferred.refresh_mhz,
               true);
   add_standard_timings(edid, d);
   add_established_timings(edid, d);

   d->flags |= VIRTGPU_QNX_DISPLAY_EDID;
   d->width_mm = width_mm;
   d->height_mm = height_mm;
   d->subpixel = subpixel;
   if (have_preferred && preferred.refresh_mhz)
      d->refresh_mhz = preferred.refresh_mhz;
   if (continuous && range_min_hz && range_max_hz > range_min_hz) {
      d->refresh_min_mhz = range_min_hz * 1000;
      /* without a timing's rate, the range's top */
      if (!d->refresh_mhz)
         d->refresh_mhz = range_max_hz * 1000;
   }
   return true;
}
