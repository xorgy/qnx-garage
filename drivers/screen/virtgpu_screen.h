/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What Screen's modules for devg-virtgpu share in Screen's process
 * (libvirtgpu-screen.so): the connection to devg-virtgpu, the blobs of
 * Screen's buffers there by token, and a Vulkan (Venus) device that makes
 * the buffers.  See docs/screen.md.
 *
 * A Screen buffer is an exportable Vulkan image, its memory a blob of
 * devg-virtgpu's.  The memory's dma-buf (vkGetMemoryFdKHR) is, on QNX, the
 * blob's file (DCMD_VIRTGPU_BIND); Screen maps the memory through its own
 * blob of it, by its token.  The image's dvaddr is the file, with
 * WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD, which Screen gives each client as a
 * file descriptor of its own (in the client's dvaddr), for it to import as
 * a dma-buf (Mesa's Venus asks it for the token, DCMD_VIRTGPU_BOUND).  The
 * token is in the image's first reserved words too, for our modules in
 * Screen.
 */

#ifndef VIRTGPU_SCREEN_H
#define VIRTGPU_SCREEN_H

#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#include <screen/iomsg.h> /* win_image_t */

#include "virtgpu_qnx.h"

/* Where in a win_image_t of ours the token is, for Screen's modules: its
 * first two reserved words (reserved_904).
 */
static inline uint64_t
vgs_image_token(const win_image_t *img)
{
   uint64_t token;
   memcpy(&token, img->reserved_904, sizeof(token));
   return token;
}

static inline void
vgs_set_image_token(win_image_t *img, uint64_t token)
{
   memcpy(img->reserved_904, &token, sizeof(token));
}

/* Starts the connection to devg-virtgpu (once; the first time, waiting some
 * seconds for it to start); 0 or an errno value.
 */
int vgs_init(void);
int vgs_fd(void);

/* The token of a resource's file (as a buffer's dvaddr).  0 or an errno. */
int vgs_file_token(int file, uint64_t *token);

/* The connection's blob of a token, imported the first time: counted, and
 * closed with the last vgs_blob_put().  0 or an errno value.
 */
int vgs_blob_get(uint64_t token, uint32_t *handle);
void vgs_blob_put(uint64_t token);

/* The displays as devg-virtgpu has them now. */
int vgs_display_info(struct virtgpu_qnx_display_info *info);
int vgs_scanout_formats(uint32_t scanout,
                        struct virtgpu_qnx_scanout_formats *formats);

/* The DRM fourcc of a Screen format (0 if none), and its bytes a pixel. */
uint32_t vgs_fourcc(int screen_format);
unsigned vgs_bpp(int screen_format);

struct vgs_image {
   uint64_t token;
   uint32_t handle;  /* the connection's blob of it */
   uint64_t size;
   uint64_t offset;  /* of the image in the memory */
   uint32_t stride;
   uint64_t modifier;
   int fd;           /* shared memory over the memory (mapped), or -1 */
   int file;         /* the memory's dma-buf: the blob's file, or -1 */
   void *vaddr;      /* Screen's mapping of it, or NULL */
   uint64_t map_size;
   bool cached;      /* mapped cached (else write-combined: as the host has it) */
   bool phys_contig;
   uint64_t paddr;
   uint32_t width, height;
   uint32_t vk_format; /* VkFormat */
   /* the allocator's */
   uint64_t vk_image;
   uint64_t vk_memory;
};

/* Makes a buffer for Screen: tiled for the display and the GPU when only
 * they use it (the best layout the host scans out directly that the GPU
 * renders to), linear and mapped when the CPU does too.  0 or an errno.
 */
int vgs_image_create(int width, int height, int screen_format, int usage,
                     struct vgs_image *img);
/* The same, in that layout (a DRM format modifier), as another of a set
 * (NULL: the best there is now).
 */
int vgs_image_create_in(int width, int height, int screen_format, int usage,
                        const uint64_t *modifier, struct vgs_image *img);
void vgs_image_destroy(struct vgs_image *img);

/* A buffer of ours, by token (the allocator's image, while it lasts). */
const struct vgs_image *vgs_image_find(uint64_t token);
/* Called as an image goes, before its Vulkan image does: the blitter's
 * (blit.c), to stop using it.  False if the GPU may use it still (it hangs):
 * the Vulkan image and its memory are then left as they are.
 */
extern bool (*vgs_image_release_hook)(const struct vgs_image *img);
/* Set while Screen's blitter is ours (blit.c): buffers only the GPU and
 * display use go in the GPU's memory, in the best layout for it.
 */
extern bool vgs_gpu_blitter;

/* The Vulkan device the buffers are made with (started if need be). */
#include <vulkan/vulkan.h>
struct vgs_vk {
   VkInstance instance;
   VkPhysicalDevice physical;
   VkDevice device;
   uint32_t queue_family; /* of its one queue (graphics) */
   bool dynamic_rendering;
   PFN_vkGetInstanceProcAddr get_instance_proc_addr;
   PFN_vkGetDeviceProcAddr get_device_proc_addr;
};
bool vgs_vk_get(struct vgs_vk *out);

#define vgs_log(fmt, ...)                                                    \
   fprintf(stderr, "virtgpu-screen: " fmt "\n", ##__VA_ARGS__)

/* The same, of what can go wrong at each frame or buffer: the 1st, 2nd, 4th,
 * 8th... time there.
 */
#define vgs_log_some(fmt, ...)                                               \
   do {                                                                      \
      static unsigned times;                                                 \
      const unsigned n = __atomic_add_fetch(&times, 1, __ATOMIC_RELAXED);    \
      if (!(n & (n - 1)))                                                    \
         vgs_log(fmt " (%u so far)", ##__VA_ARGS__, n);                      \
   } while (0)

/* What Screen asks of the modules, logged if VIRTGPU_SCREEN_TRACE is set;
 * and every so often, how flips go, if VIRTGPU_SCREEN_STATS is.
 */
extern bool vgs_tracing, vgs_stats;
extern int vgs_trace_level; /* VIRTGPU_SCREEN_TRACE: 2 for every call */
double vgs_trace_ms(void); /* CLOCK_MONOTONIC, as other processes' logs */
#define vgs_trace(fmt, ...)                                                  \
   do {                                                                      \
      if (vgs_tracing)                                                       \
         vgs_log("%9.3f " fmt, vgs_trace_ms(), ##__VA_ARGS__);               \
   } while (0)
#define vgs_trace_detail(fmt, ...)                                           \
   do {                                                                      \
      if (vgs_trace_level >= 2)                                              \
         vgs_log("%9.3f " fmt, vgs_trace_ms(), ##__VA_ARGS__);               \
   } while (0)

#endif /* VIRTGPU_SCREEN_H */
