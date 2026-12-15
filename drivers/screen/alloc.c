/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * screen-virtgpu.so: Screen's allocator (alloc-config = virtgpu), making
 * its buffers as devg-virtgpu blobs of Vulkan (Venus) images, which the
 * display shows directly and Screen's Vulkan clients render to directly
 * (see virtgpu_screen.h).
 */

#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <memobj/handles.h>
#include <memobj/wrap.h>
#include <screen/iomsg.h>
#include <screen/private/scrmem.h>
#include <screen/private/scrmem_create.h>
#include <screen/screen.h>

#include "virtgpu_screen.h"

#define EXPORT __attribute__((visibility("default")))

/* What a buffer keeps: its image, and the win_image_t Screen has of it. */
struct buffer {
   win_image_t img;
   struct vgs_image vgs;
};

static void
destroy_buffer(struct scrmem *scrmem, void *arg)
{
   struct buffer *b = arg;
   memobj_close(scrmem_get_memobj(scrmem));
   vgs_image_destroy(&b->vgs);
   free(b);
}

static int
make_buffer(int width, int height, int format, int usage, const uint64_t *layout,
            uint64_t *chosen, struct scrmem **out)
{
   struct buffer *b = calloc(1, sizeof(*b));
   if (!b)
      return ENOMEM;
   int err = vgs_image_create_in(width, height, format, usage, layout, &b->vgs);
   if (err) {
      free(b);
      return err;
   }

   win_image_t *img = &b->img;
   *img = (win_image_t){
      .width = width,
      .height = height,
      .format = format,
      .usage = usage,
      /* not WIN_IMAGE_FLAG_SCRMEM, which Screen sets (and refuses
       * buffers that have it, with ENOTSUP) */
      .flags = (b->vgs.phys_contig ? WIN_IMAGE_FLAG_PHYS_CONTIG : 0) |
               /* for clients to map it as we do */
               (b->vgs.cached ? 0 : WIN_IMAGE_FLAG_PROT_NOCACHE),
      .fd = -1, /* Screen has the memory as the scrmem's memobj */
      .offset = (off64_t)b->vgs.offset,
      .size = (int)b->vgs.size,
      .padding = 0,
      .paddr = (off64_t)b->vgs.paddr,
      .strides = {(int)b->vgs.stride, (int)b->vgs.stride},
      .vaddr = (uint8_t *)b->vgs.vaddr + b->vgs.offset,
      /* the blob's file, which Screen gives each client (its own file
       * descriptor of it, in the client's dvaddr) */
      .dvaddr = (void *)(intptr_t)b->vgs.file,
      .share_flags = WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD,
      .modifier = b->vgs.modifier,
   };
   vgs_set_image_token(img, b->vgs.token);
   *chosen = b->vgs.modifier;

   struct memobj_wrap_attr *wrap = NULL;
   struct memobj *memobj = NULL;
   struct scrmem_attr *attr = NULL;
   err = memobj_wrap_attr_create(&wrap);
   if (!err) {
      memobj_wrap_attr_set_size(wrap, (size_t)b->vgs.size);
      /* By its shared memory (not our mapping, which memobj takes
       * instead of it): Screen shares that with its clients. */
      memobj_wrap_attr_set_fd_and_offset(wrap, b->vgs.fd, 0);
      if (!b->vgs.cached)
         memobj_wrap_attr_set_cache_mode(wrap, MEMOBJ_CACHE_MODE_WRITE_COMBINE);
      err = memobj_create_wrapped(&memobj, wrap);
      memobj_wrap_attr_destroy(wrap);
      if (err)
         vgs_log_some("memobj_create_wrapped: %s", strerror(err));
   }
   if (!err) {
      err = scrmem_attr_create(&attr);
   }
   if (!err) {
      scrmem_attr_set_win_image(attr, img);
      scrmem_attr_set_memobj(attr, memobj);
      scrmem_attr_set_destructor(attr, destroy_buffer, b);
      err = scrmem_create(out, attr);
      scrmem_attr_destroy(attr);
      if (err)
         vgs_log_some("scrmem_create: %s", strerror(err));
   }
   vgs_trace("  buffer: %s; token %016" PRIx64 ", fd %d, offset %" PRId64 ", size %d, stride %d, "
             "modifier 0x%" PRIx64 ", flags 0x%x, vaddr %p, paddr 0x%" PRIx64,
             err ? strerror(err) : "made", b->vgs.token, img->fd, (int64_t)img->offset, img->size,
             img->strides[0], img->modifier, img->flags, img->vaddr, (uint64_t)img->paddr);
   if (err) {
      vgs_log_some("a buffer for Screen (%dx%d, format %d): %s", width, height, format,
                   strerror(err));
      if (memobj)
         memobj_close(memobj);
      vgs_image_destroy(&b->vgs);
      free(b);
   }
   return err;
}

EXPORT int
create_scrmem(int width, int height, int format, int usage, size_t count,
              struct scrmem **scrmem)
{
   vgs_trace("create_scrmem(%dx%d, format %d, usage 0x%x, %zu)", width, height, format, usage,
             count);
   /*
    * A window's buffers are all of one layout (which its clients, Vulkan's
    * swapchains, need): the first's, the best there is as it's made.  What
    * the host scans out changes as its compositor likes (while a window is
    * resized, say), so not again for each.
    */
   uint64_t modifier = 0;
   for (size_t i = 0; i < count; i++) {
      const int err = make_buffer(width, height, format, usage, i ? &modifier : NULL,
                                  &modifier, &scrmem[i]);
      if (err) {
         while (i)
            scrmem_close(scrmem[--i]);
         return err;
      }
   }
   return 0;
}
