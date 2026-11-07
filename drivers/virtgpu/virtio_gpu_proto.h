/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The virtio-gpu device protocol (virtio specification, section 5.7): the
 * subset devg-virtgpu uses.  All fields are little-endian, as are the
 * hosts this runs on.
 */

#ifndef VIRTIO_GPU_PROTO_H
#define VIRTIO_GPU_PROTO_H

#include <stdint.h>

#define VIRTIO_ID_GPU 16

/* Feature bits. */
#define VIRTIO_GPU_F_VIRGL 0
#define VIRTIO_GPU_F_EDID 1
#define VIRTIO_GPU_F_RESOURCE_UUID 2
#define VIRTIO_GPU_F_RESOURCE_BLOB 3
#define VIRTIO_GPU_F_CONTEXT_INIT 4
/* config.blob_alignment is valid: blob sizes and their offsets in the host
 * visible region must be multiples of it (for hosts with pages larger than
 * the guest's).
 */
#define VIRTIO_GPU_F_BLOB_ALIGNMENT 5
/* An extension of QEMU's (the venus-display patches; not in the virtio
 * spec): VIRTIO_GPU_CMD_QEMU_GET_SCANOUT_FORMATS says which buffers the
 * host shows a scanout from without copying them.
 */
#define VIRTIO_GPU_F_QEMU_SCANOUT_FORMATS 23
#define VIRTIO_GPU_CMD_QEMU_GET_SCANOUT_FORMATS 0x01ff
#define VIRTIO_GPU_RESP_OK_QEMU_SCANOUT_FORMATS 0x11ff
/* with it: a blob's layout is that of a DRM format modifier */
#define VIRTIO_GPU_CMD_QEMU_RESOURCE_MODIFIER 0x01fe
#define VIRTIO_F_VERSION_1 32

/* The shared memory region of host visible blobs. */
#define VIRTIO_GPU_SHM_ID_HOST_VISIBLE 1

enum virtio_gpu_ctrl_type {
   VIRTIO_GPU_CMD_GET_DISPLAY_INFO = 0x0100,
   VIRTIO_GPU_CMD_RESOURCE_CREATE_2D,
   VIRTIO_GPU_CMD_RESOURCE_UNREF,
   VIRTIO_GPU_CMD_SET_SCANOUT,
   VIRTIO_GPU_CMD_RESOURCE_FLUSH,
   VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D,
   VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING,
   VIRTIO_GPU_CMD_RESOURCE_DETACH_BACKING,
   VIRTIO_GPU_CMD_GET_CAPSET_INFO,
   VIRTIO_GPU_CMD_GET_CAPSET,
   VIRTIO_GPU_CMD_GET_EDID,
   VIRTIO_GPU_CMD_RESOURCE_ASSIGN_UUID,
   VIRTIO_GPU_CMD_RESOURCE_CREATE_BLOB,
   VIRTIO_GPU_CMD_SET_SCANOUT_BLOB,

   VIRTIO_GPU_CMD_CTX_CREATE = 0x0200,
   VIRTIO_GPU_CMD_CTX_DESTROY,
   VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE,
   VIRTIO_GPU_CMD_CTX_DETACH_RESOURCE,
   VIRTIO_GPU_CMD_RESOURCE_CREATE_3D,
   VIRTIO_GPU_CMD_TRANSFER_TO_HOST_3D,
   VIRTIO_GPU_CMD_TRANSFER_FROM_HOST_3D,
   VIRTIO_GPU_CMD_SUBMIT_3D,
   VIRTIO_GPU_CMD_RESOURCE_MAP_BLOB,
   VIRTIO_GPU_CMD_RESOURCE_UNMAP_BLOB,

   VIRTIO_GPU_RESP_OK_NODATA = 0x1100,
   VIRTIO_GPU_RESP_OK_DISPLAY_INFO,
   VIRTIO_GPU_RESP_OK_CAPSET_INFO,
   VIRTIO_GPU_RESP_OK_CAPSET,
   VIRTIO_GPU_RESP_OK_EDID,
   VIRTIO_GPU_RESP_OK_RESOURCE_UUID,
   VIRTIO_GPU_RESP_OK_MAP_INFO,

   VIRTIO_GPU_RESP_ERR_UNSPEC = 0x1200,
   VIRTIO_GPU_RESP_ERR_OUT_OF_MEMORY,
   VIRTIO_GPU_RESP_ERR_INVALID_SCANOUT_ID,
   VIRTIO_GPU_RESP_ERR_INVALID_RESOURCE_ID,
   VIRTIO_GPU_RESP_ERR_INVALID_CONTEXT_ID,
   VIRTIO_GPU_RESP_ERR_INVALID_PARAMETER,
};

#define VIRTIO_GPU_MAX_SCANOUTS 16

#define VIRTIO_GPU_EVENT_DISPLAY (1u << 0)

#define VIRTIO_GPU_FLAG_FENCE (1u << 0)
#define VIRTIO_GPU_FLAG_INFO_RING_IDX (1u << 1)

struct virtio_gpu_ctrl_hdr {
   uint32_t type;
   uint32_t flags;
   uint64_t fence_id;
   uint32_t ctx_id;
   uint8_t ring_idx;
   uint8_t padding[3];
};

struct virtio_gpu_rect {
   uint32_t x;
   uint32_t y;
   uint32_t width;
   uint32_t height;
};

struct virtio_gpu_resp_display_info {
   struct virtio_gpu_ctrl_hdr hdr;
   struct virtio_gpu_display_one {
      struct virtio_gpu_rect r;
      uint32_t enabled;
      uint32_t flags;
   } pmodes[VIRTIO_GPU_MAX_SCANOUTS];
};

struct virtio_gpu_get_edid {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t scanout;
   uint32_t padding;
};

struct virtio_gpu_resp_edid {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t size;
   uint32_t padding;
   uint8_t edid[1024];
};

/* With resource_id 0, turns the scanout off. */
struct virtio_gpu_set_scanout {
   struct virtio_gpu_ctrl_hdr hdr;
   struct virtio_gpu_rect r;
   uint32_t scanout_id;
   uint32_t resource_id;
};

struct virtio_gpu_resource_flush {
   struct virtio_gpu_ctrl_hdr hdr;
   struct virtio_gpu_rect r;
   uint32_t resource_id;
   uint32_t padding;
};

/* Formats, named by component order in a 32-bit little-endian word's
 * bytes from low to high address... as virtio's spec names them: B8G8R8A8
 * has blue in the lowest byte.
 */
enum virtio_gpu_formats {
   VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM = 1,
   VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM = 2,
   VIRTIO_GPU_FORMAT_A8R8G8B8_UNORM = 3,
   VIRTIO_GPU_FORMAT_X8R8G8B8_UNORM = 4,
   VIRTIO_GPU_FORMAT_R8G8B8A8_UNORM = 67,
   VIRTIO_GPU_FORMAT_X8B8G8R8_UNORM = 68,
   VIRTIO_GPU_FORMAT_A8B8G8R8_UNORM = 121,
   VIRTIO_GPU_FORMAT_R8G8B8X8_UNORM = 134,
};

struct virtio_gpu_set_scanout_blob {
   struct virtio_gpu_ctrl_hdr hdr;
   struct virtio_gpu_rect r;
   uint32_t scanout_id;
   uint32_t resource_id;
   uint32_t width;
   uint32_t height;
   uint32_t format;
   uint32_t padding;
   uint32_t strides[4];
   uint32_t offsets[4];
};

struct virtio_gpu_resource_unref {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t padding;
};

struct virtio_gpu_get_capset_info {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t capset_index;
   uint32_t padding;
};

struct virtio_gpu_resp_capset_info {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t capset_id;
   uint32_t capset_max_version;
   uint32_t capset_max_size;
   uint32_t padding;
};

struct virtio_gpu_get_capset {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t capset_id;
   uint32_t capset_version;
};

struct virtio_gpu_resp_capset {
   struct virtio_gpu_ctrl_hdr hdr;
   uint8_t capset_data[];
};

#define VIRTIO_GPU_CONTEXT_INIT_CAPSET_ID_MASK 0x000000ffu

struct virtio_gpu_ctx_create {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t nlen;
   uint32_t context_init;
   char debug_name[64];
};

struct virtio_gpu_ctx_destroy {
   struct virtio_gpu_ctrl_hdr hdr;
};

struct virtio_gpu_ctx_resource {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t padding;
};

/* Followed by size bytes of commands. */
struct virtio_gpu_cmd_submit {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t size;
   uint32_t padding;
};

#define VIRTIO_GPU_BLOB_MEM_GUEST 0x0001
#define VIRTIO_GPU_BLOB_MEM_HOST3D 0x0002
#define VIRTIO_GPU_BLOB_MEM_HOST3D_GUEST 0x0003

#define VIRTIO_GPU_BLOB_FLAG_USE_MAPPABLE 0x0001
#define VIRTIO_GPU_BLOB_FLAG_USE_SHAREABLE 0x0002
#define VIRTIO_GPU_BLOB_FLAG_USE_CROSS_DEVICE 0x0004

/* Followed by nr_entries struct virtio_gpu_mem_entry (none for HOST3D). */
struct virtio_gpu_resource_create_blob {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t blob_mem;
   uint32_t blob_flags;
   uint32_t nr_entries;
   uint64_t blob_id;
   uint64_t size;
};

struct virtio_gpu_resource_map_blob {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t padding;
   uint64_t offset;
};

#define VIRTIO_GPU_MAP_CACHE_MASK 0x0f

struct virtio_gpu_resp_map_info {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t map_info;
   uint32_t padding;
};

struct virtio_gpu_resource_unmap_blob {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t padding;
};

struct virtio_gpu_config {
   uint32_t events_read;
   uint32_t events_clear;
   uint32_t num_scanouts;
   uint32_t num_capsets;
   uint32_t blob_alignment; /* with VIRTIO_GPU_F_BLOB_ALIGNMENT */
};

struct virtio_gpu_cmd_qemu_resource_modifier {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t resource_id;
   uint32_t padding;
   uint64_t modifier;
};

struct virtio_gpu_cmd_qemu_get_scanout_formats {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t scanout;
   uint32_t padding;
};

struct virtio_gpu_resp_qemu_scanout_formats {
   struct virtio_gpu_ctrl_hdr hdr;
   uint32_t count;
   uint32_t padding;
   struct {
      uint32_t fourcc;   /* DRM_FORMAT_* */
      uint32_t padding;
      uint64_t modifier; /* DRM_FORMAT_MOD_* */
   } formats[128];       /* best first */
};

#endif /* VIRTIO_GPU_PROTO_H */
