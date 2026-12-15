/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * Prints the displays devg-virtgpu reports:
 *
 *   displayinfo [-w] [-e scanout]
 *
 * -w keeps printing them whenever they change (resize the host window or
 * move it to another monitor); -e dumps a scanout's raw EDID to stdout.
 */

#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <devctl.h>

#include "virtgpu_qnx.h"

static const char *
subpixel_name(uint32_t subpixel)
{
   switch (subpixel) {
   case VIRTGPU_QNX_SUBPIXEL_HORIZONTAL_RGB: return "horizontal RGB";
   case VIRTGPU_QNX_SUBPIXEL_VERTICAL_RGB: return "vertical RGB";
   default: return "unknown";
   }
}

static void
print_info(int fd, const struct virtgpu_qnx_display_info *info)
{
   printf("generation %u, %u scanouts\n", info->generation, info->count);
   for (uint32_t i = 0; i < info->count; i++) {
      const struct virtgpu_qnx_display *d = &info->displays[i];
      if (!(d->flags & VIRTGPU_QNX_DISPLAY_ENABLED)) {
         printf("  %u: disabled\n", i);
         continue;
      }
      printf("  %u: %ux%u @ %u.%03u Hz", i, d->width, d->height,
             d->refresh_mhz / 1000, d->refresh_mhz % 1000);
      if (d->refresh_min_mhz) {
         printf(" (variable from %u.%03u Hz)", d->refresh_min_mhz / 1000,
                d->refresh_min_mhz % 1000);
      }
      printf("\n");
      if (d->flags & VIRTGPU_QNX_DISPLAY_EDID) {
         printf("     %s '%s' serial '%s', %ux%u mm", d->make, d->name,
                d->serial, d->width_mm, d->height_mm);
         if (d->width_mm && d->height_mm) {
            printf(" (%.0fx%.0f dpi)", d->width * 25.4 / d->width_mm,
                   d->height * 25.4 / d->height_mm);
         }
         printf(", subpixels %s\n", subpixel_name(d->subpixel));
      }
      struct virtgpu_qnx_scanout_formats sf = {.scanout = i};
      if (!devctl(fd, DCMD_VIRTGPU_SCANOUT_FORMATS, &sf, sizeof(sf), NULL)) {
         for (uint32_t f = 0; f < sf.count; f++) {
            const uint32_t c = sf.formats[f].fourcc;
            printf("     scanout without copies: %c%c%c%c, modifier 0x%llx\n",
                   c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff, c >> 24,
                   (unsigned long long)sf.formats[f].modifier);
         }
      }
      for (uint32_t m = 0; m < d->mode_count; m++) {
         const struct virtgpu_qnx_mode *mode = &d->modes[m];
         printf("     mode %ux%u @ %u.%03u Hz%s\n", mode->width, mode->height,
                mode->refresh_mhz / 1000, mode->refresh_mhz % 1000,
                mode->flags & VIRTGPU_QNX_MODE_PREFERRED ? " (preferred)" : "");
      }
   }
   fflush(stdout);
}

int
main(int argc, char **argv)
{
   bool watch = false;
   int edid_scanout = -1;
   int opt;
   while ((opt = getopt(argc, argv, "we:")) != -1) {
      switch (opt) {
      case 'w':
         watch = true;
         break;
      case 'e':
         edid_scanout = atoi(optarg);
         break;
      default:
         fprintf(stderr, "usage: %s [-w] [-e scanout]\n", argv[0]);
         return 2;
      }
   }

   const int fd = open(VIRTGPU_QNX_PATH, O_RDWR);
   if (fd < 0) {
      perror(VIRTGPU_QNX_PATH);
      return 1;
   }

   if (edid_scanout >= 0) {
      struct virtgpu_qnx_get_edid edid = {.scanout = edid_scanout};
      const int ret = devctl(fd, DCMD_VIRTGPU_GET_EDID, &edid, sizeof(edid), NULL);
      if (ret) {
         fprintf(stderr, "GET_EDID: %s\n", strerror(ret));
         return 1;
      }
      /* the base block and its extensions, without the device's padding */
      size_t size = edid.size < sizeof(edid.edid) ? edid.size : sizeof(edid.edid);
      if (size >= 128 && (size_t)(edid.edid[126] + 1) * 128 <= size)
         size = (size_t)(edid.edid[126] + 1) * 128;
      fwrite(edid.edid, 1, size, stdout);
      return 0;
   }

   struct virtgpu_qnx_display_info info;
   for (;;) {
      const int ret = devctl(fd, DCMD_VIRTGPU_DISPLAY_INFO, &info, sizeof(info), NULL);
      if (ret) {
         fprintf(stderr, "DISPLAY_INFO: %s\n", strerror(ret));
         return 1;
      }
      print_info(fd, &info);
      if (!watch)
         return 0;

      struct virtgpu_qnx_wait_display wait = {
         .generation = info.generation,
         .timeout_ns = UINT64_MAX,
      };
      const int wret = devctl(fd, DCMD_VIRTGPU_WAIT_DISPLAY, &wait, sizeof(wait), NULL);
      if (wret && wret != ETIMEDOUT) {
         fprintf(stderr, "WAIT_DISPLAY: %s\n", strerror(wret));
         return 1;
      }
   }
}
