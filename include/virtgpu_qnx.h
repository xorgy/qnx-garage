/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The interface of devg-virtgpu, the QNX resource manager for virtio-gpu,
 * to its clients (such as Mesa's Venus driver, whose QNX port carries a
 * copy of this file).
 *
 * It covers what Linux's virtgpu DRM uAPI offers Venus, reshaped for QNX:
 *
 * - Each open() of the device is one virtio-gpu context.  It is created
 *   by DCMD_VIRTGPU_CONTEXT_INIT and destroyed, with everything it owns,
 *   on the last close.
 * - Blob resources are named by per-open handles.  A mappable blob is
 *   mapped by asking for a shared memory handle, which only the calling
 *   process can open (mmap_handle()).  Closing the blob revokes the
 *   mapping.
 * - Synchronization objects are timelines kept by the resource manager: an
 *   execbuffer can advance any number of them to a point once its fence on
 *   the ring signals, and DCMD_VIRTGPU_WAIT blocks until they reach points.
 * - Displays (scanouts) show blobs.  A context takes a scanout with its first
 *   flip and keeps it until it releases it, closes the blob shown, or goes
 *   away; the scanout is then turned off.
 *
 * Every structure has a fixed layout with naturally aligned fields.
 * devctl() returns EOK or an errno value, as usual on QNX.
 */

#ifndef VIRTGPU_QNX_H
#define VIRTGPU_QNX_H

#include <stdint.h>
#include <devctl.h>

#define VIRTGPU_QNX_PATH "/dev/virtgpu0"

/* Bumped on any incompatible change to this file. */
#define VIRTGPU_QNX_ABI_VERSION 3

/* struct virtgpu_qnx_info::features */
#define VIRTGPU_QNX_FEATURE_3D (1u << 0)           /* VIRTIO_GPU_F_VIRGL */
#define VIRTGPU_QNX_FEATURE_RESOURCE_BLOB (1u << 1)
#define VIRTGPU_QNX_FEATURE_CONTEXT_INIT (1u << 2)
#define VIRTGPU_QNX_FEATURE_HOST_VISIBLE (1u << 3) /* has a host visible region */

/* Same values as VIRTIO_GPU_BLOB_MEM_* and VIRTIO_GPU_BLOB_FLAG_*. */
#define VIRTGPU_QNX_BLOB_MEM_HOST3D 0x0002
#define VIRTGPU_QNX_BLOB_FLAG_USE_MAPPABLE 0x0001
#define VIRTGPU_QNX_BLOB_FLAG_USE_SHAREABLE 0x0002

/* Same values as VIRTIO_GPU_MAP_CACHE_*. */
#define VIRTGPU_QNX_MAP_CACHE_MASK 0x0f
#define VIRTGPU_QNX_MAP_CACHE_CACHED 0x01
#define VIRTGPU_QNX_MAP_CACHE_UNCACHED 0x02
#define VIRTGPU_QNX_MAP_CACHE_WC 0x03

/* The most rings a context can have (virtio-gpu's ring_idx is 8 bits, and
 * Linux limits it to 64).
 */
#define VIRTGPU_QNX_MAX_RINGS 64

struct virtgpu_qnx_info {
   uint32_t abi_version;
   uint32_t features;      /* VIRTGPU_QNX_FEATURE_* */
   uint64_t host_visible_size;
   uint32_t capset_mask;   /* bit n set: capset id n is available */
   uint32_t blob_alignment; /* blob sizes are rounded up to this */
   uint16_t pci_domain;
   uint8_t pci_bus;
   uint8_t pci_dev;
   uint8_t pci_func;
   uint8_t pad[3];
};

/* Reply: struct virtgpu_qnx_get_capset, then min(size, capset size)
 * bytes of the capset.  size is the buffer size on input and the capset's
 * size on output.
 */
struct virtgpu_qnx_get_capset {
   uint32_t id;
   uint32_t version;
   uint32_t size;
   uint32_t pad;
};

struct virtgpu_qnx_context_init {
   uint32_t capset_id;
   uint32_t num_rings; /* at most VIRTGPU_QNX_MAX_RINGS */
   char name[64];      /* for the host's logs; need not be terminated */
};

/* Input: this structure, then cmd_size bytes of commands that the host
 * executes in the context before creating the blob (Venus allocates the
 * memory that the blob then exports with them).  Output: the structure.
 */
struct virtgpu_qnx_create_blob {
   uint32_t blob_mem;   /* VIRTGPU_QNX_BLOB_MEM_* */
   uint32_t blob_flags; /* VIRTGPU_QNX_BLOB_FLAG_* */
   uint64_t size;
   uint64_t blob_id;
   uint32_t cmd_size;
   /* output */
   uint32_t handle;
   uint32_t res_id;
   uint32_t pad;
};

struct virtgpu_qnx_handle {
   uint32_t handle;
   uint32_t pad;
};

struct virtgpu_qnx_resource_info {
   uint32_t handle;
   /* output */
   uint32_t res_id;
   uint32_t blob_mem;
   uint32_t blob_flags;
   uint64_t size;
};

/* Maps a mappable blob into the host visible region, if it is not yet, and
 * returns a shared memory handle of it for the calling process.
 */
struct virtgpu_qnx_map {
   uint32_t handle;
   /* output */
   uint32_t map_info; /* VIRTGPU_QNX_MAP_CACHE_* */
   uint64_t size;
   uint64_t shm_handle; /* shm_handle_t, for mmap_handle() */
};

struct virtgpu_qnx_sync_create {
   uint64_t initial_value;
   /* output */
   uint32_t handle;
   uint32_t pad;
};

struct virtgpu_qnx_sync_point {
   uint32_t handle;
   uint32_t pad;
   uint64_t value;
};

/* Input: this structure, then sync_count struct virtgpu_qnx_sync_point,
 * then cmd_size bytes of commands.  The commands run on ring ring_idx; once
 * that is done, each sync is advanced to its point (unless it already is
 * past it).
 */
struct virtgpu_qnx_execbuffer {
   uint32_t ring_idx;
   uint32_t sync_count;
   uint32_t cmd_size;
   uint32_t pad;
};

/* Input: this structure, then sync_count struct virtgpu_qnx_sync_point.
 * Returns EOK once all (or with wait_any, one) of the syncs reached their
 * points, or ETIMEDOUT.
 */
struct virtgpu_qnx_wait {
   uint64_t timeout_ns; /* relative; UINT64_MAX waits forever */
   uint32_t sync_count;
   uint32_t wait_any;
};

#define VIRTGPU_QNX_MAX_SCANOUTS 16

/* struct virtgpu_qnx_display::subpixel, the layout of the subpixels of the
 * host display under the scanout's pixels.
 */
#define VIRTGPU_QNX_SUBPIXEL_UNKNOWN 0
#define VIRTGPU_QNX_SUBPIXEL_HORIZONTAL_RGB 1 /* R, G, B left to right */
#define VIRTGPU_QNX_SUBPIXEL_VERTICAL_RGB 2   /* R, G, B top to bottom */

#define VIRTGPU_QNX_MAX_MODES 16

/* struct virtgpu_qnx_mode::flags */
#define VIRTGPU_QNX_MODE_PREFERRED (1u << 0)

struct virtgpu_qnx_mode {
   uint32_t width;
   uint32_t height;
   uint32_t refresh_mhz;
   uint32_t flags; /* VIRTGPU_QNX_MODE_* */
};

/* struct virtgpu_qnx_display::flags */
#define VIRTGPU_QNX_DISPLAY_ENABLED (1u << 0) /* connected, with a mode */
#define VIRTGPU_QNX_DISPLAY_EDID (1u << 1)    /* the fields below came from an EDID */

#define VIRTGPU_QNX_MAX_SCANOUT_FORMATS 128

struct virtgpu_qnx_scanout_format {
   uint32_t fourcc;   /* DRM_FORMAT_*, e.g. 'XR24' for B8G8R8X8 */
   uint32_t pad;
   uint64_t modifier; /* DRM_FORMAT_MOD_*, 0 for linear */
};

/* A display as the host describes it now.  When the host changes it (the
 * window it is shown in is resized, or moves to another monitor), the new
 * mode becomes the preferred one, while the one before stays valid, so
 * that the guest can switch at its own pace.
 */
struct virtgpu_qnx_display {
   uint32_t flags;    /* VIRTGPU_QNX_DISPLAY_* */
   /* the preferred mode (the host window's size) */
   uint32_t width;
   uint32_t height;
   /* refresh rate of the preferred mode; 0 if unknown */
   uint32_t refresh_mhz;
   /* nonzero for a variable refresh rate display, which refreshes at any
    * rate from this to refresh_mhz
    */
   uint32_t refresh_min_mhz;
   /* physical size of the mode's area on the host; 0 if unknown */
   uint32_t width_mm;
   uint32_t height_mm;
   uint32_t subpixel; /* VIRTGPU_QNX_SUBPIXEL_* */
   char make[16];     /* PNP id, e.g. "RHT" */
   char name[16];
   char serial[16];
   /* all modes the display takes, the preferred one first */
   uint32_t mode_count;
   uint32_t pad;
   struct virtgpu_qnx_mode modes[VIRTGPU_QNX_MAX_MODES];
};

struct virtgpu_qnx_display_info {
   uint32_t count;      /* scanouts the device has */
   uint32_t generation; /* changes whenever a display changes */
   struct virtgpu_qnx_display displays[VIRTGPU_QNX_MAX_SCANOUTS];
};

/* Input: a scanout; output: the buffers the host shows on it as they are,
 * without copying them (direct scanout), when they cover the display, best
 * first; none if the host doesn't say.  They change with the generation of
 * the displays.
 */
struct virtgpu_qnx_scanout_formats {
   uint32_t scanout;
   uint32_t count;
   struct virtgpu_qnx_scanout_format formats[VIRTGPU_QNX_MAX_SCANOUT_FORMATS];
};

/* Waits until the displays change from generation (as in
 * virtgpu_qnx_display_info), or the timeout.  Returns EOK or ETIMEDOUT.
 */
struct virtgpu_qnx_wait_display {
   uint32_t generation;
   uint32_t pad;
   uint64_t timeout_ns; /* relative; UINT64_MAX waits forever */
};

/* Input: the scanout; output: its EDID (size bytes), for what
 * struct virtgpu_qnx_display does not cover.
 */
struct virtgpu_qnx_get_edid {
   uint32_t scanout;
   uint32_t size;
   uint8_t edid[1024];
};

/* Same values as VIRTIO_GPU_FORMAT_*: by bytes in memory, B8G8R8X8 has
 * blue in the first.
 */
#define VIRTGPU_QNX_FORMAT_B8G8R8X8 2
#define VIRTGPU_QNX_FORMAT_R8G8B8X8 134

/* Shows width x height pixels of a blob, starting at offset, on a scanout,
 * and flushes them.  Returns once the device shows the blob, so that the
 * one it showed before is not used any more, with seq to wait for the
 * flush with DCMD_VIRTGPU_WAIT_FLIP.  With a few flushes of the scanout
 * still unfinished, it first waits for the oldest (EINTR if the client is
 * unblocked meanwhile).
 */
struct virtgpu_qnx_flip {
   uint32_t scanout;
   uint32_t handle; /* a blob */
   uint32_t format; /* VIRTGPU_QNX_FORMAT_* */
   uint32_t width;
   uint32_t height;
   uint32_t stride;
   uint32_t offset;
   uint32_t pad;
   /* The blob's layout: DRM_FORMAT_MOD_* (0 for linear).  Others than
    * linear need the host to say it shows them (scanout_formats).
    */
   uint64_t modifier;
   /* output */
   uint64_t seq;
};

/* A flip showing a rectangle of the image (DCMD_VIRTGPU_FLIP_RECT): flip
 * describes the whole image (width and height its size, offset where it
 * starts), src the part of it shown (the scanout's size: the host scales
 * it to its window).  A flip of all of it is DCMD_VIRTGPU_FLIP.  (Hosts'
 * GPU drivers can refuse a part of an image described as an image of its
 * own: the size its memory was made for must stay.)
 */
struct virtgpu_qnx_flip_rect {
   struct virtgpu_qnx_flip flip;
   uint32_t src_x, src_y, src_w, src_h;
};

/* Returns EOK once the host has drawn the flip seq on the scanout (or a
 * later one, or the scanout was turned off), else ETIMEDOUT.  Hosts that
 * report draws pace flips to their display this way; others complete
 * flips right away.
 */
struct virtgpu_qnx_wait_flip {
   uint32_t scanout;
   /* nonzero: DCMD_VIRTGPU_CANCEL_WAIT with it ends the wait (EINTR) */
   uint32_t token;
   uint64_t seq;
   uint64_t timeout_ns; /* relative; UINT64_MAX waits forever */
};

/* Blobs shared between contexts (processes), as Linux's dma-bufs are.
 * A blob's token (DCMD_VIRTGPU_EXPORT) names its resource to other
 * contexts, which make blobs of it with DCMD_VIRTGPU_IMPORT; the resource
 * goes when the last context's blob of it is closed.  The token is the
 * same each time, and can't be guessed: whoever has it may use the blob.
 */
struct virtgpu_qnx_export {
   uint32_t handle;
   uint32_t pad;
   uint64_t token; /* output */
};

/* Input: a token.  Output: the context's blob of it (the one it has
 * already, if it has one), as DCMD_VIRTGPU_CREATE_BLOB would say.
 */
struct virtgpu_qnx_import {
   uint64_t token;
   uint32_t handle;
   uint32_t res_id;
   uint64_t size;
   uint32_t blob_flags;
   uint32_t pad;
};

/* A resource's file: an open of the device bound to an exported resource
 * (DCMD_VIRTGPU_BIND, with its token, before anything else), which keeps
 * the resource until it (and its dups) are closed, and tells whoever has
 * it (DCMD_VIRTGPU_BOUND) what the resource is and its token.  That is
 * how it can be given to another process, as a file descriptor: as QNX
 * Screen gives its clients their buffers' (WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD).
 */
struct virtgpu_qnx_bound {
   uint64_t token;
   uint64_t size;     /* output, as the rest */
   uint32_t res_id;
   uint32_t blob_flags;
   uint64_t modifier; /* the layout the device was told of it (0: linear) */
};

#define VIRTGPU_QNX_DCMD(n) (0x700 + (n))

#define DCMD_VIRTGPU_GET_INFO                                                \
   __DIOF(_DCMD_MISC, VIRTGPU_QNX_DCMD(0), struct virtgpu_qnx_info)
#define DCMD_VIRTGPU_GET_CAPSET                                              \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(1), struct virtgpu_qnx_get_capset)
#define DCMD_VIRTGPU_CONTEXT_INIT                                            \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(2), struct virtgpu_qnx_context_init)
#define DCMD_VIRTGPU_CREATE_BLOB                                             \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(3), struct virtgpu_qnx_create_blob)
#define DCMD_VIRTGPU_CLOSE                                                   \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(4), struct virtgpu_qnx_handle)
#define DCMD_VIRTGPU_RESOURCE_INFO                                           \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(5), struct virtgpu_qnx_resource_info)
#define DCMD_VIRTGPU_MAP                                                     \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(6), struct virtgpu_qnx_map)
#define DCMD_VIRTGPU_SYNC_CREATE                                             \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(7), struct virtgpu_qnx_sync_create)
#define DCMD_VIRTGPU_SYNC_DESTROY                                            \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(8), struct virtgpu_qnx_handle)
/* Reads (value output) or sets the current value; reset sets it to 0 and
 * forgets pending signals.
 */
#define DCMD_VIRTGPU_SYNC_READ                                               \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(9), struct virtgpu_qnx_sync_point)
#define DCMD_VIRTGPU_SYNC_WRITE                                              \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(10), struct virtgpu_qnx_sync_point)
#define DCMD_VIRTGPU_SYNC_RESET                                              \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(11), struct virtgpu_qnx_handle)
#define DCMD_VIRTGPU_EXECBUFFER                                              \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(12), struct virtgpu_qnx_execbuffer)
#define DCMD_VIRTGPU_WAIT                                                    \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(13), struct virtgpu_qnx_wait)
#define DCMD_VIRTGPU_DISPLAY_INFO                                            \
   __DIOF(_DCMD_MISC, VIRTGPU_QNX_DCMD(14), struct virtgpu_qnx_display_info)
#define DCMD_VIRTGPU_GET_EDID                                                \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(15), struct virtgpu_qnx_get_edid)
#define DCMD_VIRTGPU_FLIP                                                    \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(16), struct virtgpu_qnx_flip)
#define DCMD_VIRTGPU_WAIT_FLIP                                               \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(17), struct virtgpu_qnx_wait_flip)
/* Turns a scanout this context has off (handle is the scanout). */
#define DCMD_VIRTGPU_RELEASE_SCANOUT                                         \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(18), struct virtgpu_qnx_handle)
#define DCMD_VIRTGPU_WAIT_DISPLAY                                            \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(19), struct virtgpu_qnx_wait_display)
/* Ends the context's DCMD_VIRTGPU_WAIT_FLIPs with the token (the handle),
 * which return EINTR: for a swapchain that goes, whose flips nothing waits
 * for any more.
 */
#define DCMD_VIRTGPU_CANCEL_WAIT                                             \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(20), struct virtgpu_qnx_handle)
#define DCMD_VIRTGPU_SCANOUT_FORMATS                                         \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(21), struct virtgpu_qnx_scanout_formats)

#define DCMD_VIRTGPU_EXPORT                                                  \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(22), struct virtgpu_qnx_export)
#define DCMD_VIRTGPU_IMPORT                                                  \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(23), struct virtgpu_qnx_import)
#define DCMD_VIRTGPU_BIND                                                    \
   __DIOT(_DCMD_MISC, VIRTGPU_QNX_DCMD(24), struct virtgpu_qnx_bound)
#define DCMD_VIRTGPU_BOUND                                                   \
   __DIOF(_DCMD_MISC, VIRTGPU_QNX_DCMD(25), struct virtgpu_qnx_bound)
#define DCMD_VIRTGPU_FLIP_RECT                                               \
   __DIOTF(_DCMD_MISC, VIRTGPU_QNX_DCMD(26), struct virtgpu_qnx_flip_rect)

#endif /* VIRTGPU_QNX_H */
