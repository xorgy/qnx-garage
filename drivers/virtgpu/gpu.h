/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The virtio-gpu device, its contexts, and their blobs and syncs.  One
 * mutex guards all of it; blocking operations sleep on condition variables
 * with it released.
 */

#ifndef VGQ_GPU_H
#define VGQ_GPU_H

#include <stdbool.h>
#include <stdint.h>
#include <sys/neutrino.h>
#include <sys/types.h>

#include "virtgpu_qnx.h"

struct gpu_ctx;

/* Brings up the instance'th virtio-gpu.  Blobs are aligned as the device
 * asks, or, if it doesn't say, to default_alignment (a power of two at
 * least the page size).  Returns 0 or an errno value.
 */
int gpu_init(unsigned instance, uint32_t default_alignment);
/* Resets the device, so that it writes to no memory of this process any
 * more, which is about to exit.
 */
void gpu_stop(void);

void gpu_get_info(struct virtgpu_qnx_info *info);
/* Copies up to size bytes of the capset into data and returns its size, or
 * a negative errno value.
 */
int gpu_get_capset(uint32_t id, uint32_t version, void *data, uint32_t size);

/* Contexts belong to one open() of the device by process pid.  A context
 * is created on open and initialized (created on the device) once.
 */
struct gpu_ctx *gpu_ctx_create(pid_t pid);
void gpu_ctx_destroy(struct gpu_ctx *ctx);
int gpu_ctx_init(struct gpu_ctx *ctx, const struct virtgpu_qnx_context_init *args);

/* The command buffers are read with read(cookie, dst, size, offset), so
 * they can go straight from the client into device memory.  offset is
 * relative to the start of the commands.
 */
typedef int (*gpu_read_fn)(void *cookie, void *dst, size_t size, size_t offset);

int gpu_create_blob(struct gpu_ctx *ctx, struct virtgpu_qnx_create_blob *args,
                    gpu_read_fn read, void *cookie);
int gpu_close(struct gpu_ctx *ctx, uint32_t handle);
int gpu_export(struct gpu_ctx *ctx, struct virtgpu_qnx_export *args);
int gpu_import(struct gpu_ctx *ctx, struct virtgpu_qnx_import *args);
int gpu_bind(struct gpu_ctx *ctx, const struct virtgpu_qnx_bound *args);
int gpu_bound(struct gpu_ctx *ctx, struct virtgpu_qnx_bound *args);
int gpu_resource_info(struct gpu_ctx *ctx,
                      struct virtgpu_qnx_resource_info *args);
int gpu_map(struct gpu_ctx *ctx, struct virtgpu_qnx_map *args);

int gpu_sync_create(struct gpu_ctx *ctx, struct virtgpu_qnx_sync_create *args);
int gpu_sync_destroy(struct gpu_ctx *ctx, uint32_t handle);
int gpu_sync_read(struct gpu_ctx *ctx, struct virtgpu_qnx_sync_point *point);
int gpu_sync_write(struct gpu_ctx *ctx,
                   const struct virtgpu_qnx_sync_point *point);
int gpu_sync_reset(struct gpu_ctx *ctx, uint32_t handle);

int gpu_execbuffer(struct gpu_ctx *ctx,
                   const struct virtgpu_qnx_execbuffer *args,
                   const struct virtgpu_qnx_sync_point *points,
                   gpu_read_fn read, void *cookie);

/* Each wait occupies a thread of the resource manager, which needs others
 * for what ends the waits: at most this many requests wait at once, and of
 * one context at most GPU_MAX_CTX_WAITERS.  More fail with EAGAIN.
 */
#define GPU_MAX_WAITERS 192
#define GPU_MAX_CTX_WAITERS 96

/* A wait of one client request, so that it can be cancelled when the client
 * is unblocked (signalled or killed).  The caller sets rcvid.
 */
struct gpu_waiter {
   struct gpu_waiter *next;
   rcvid_t rcvid;
   bool cancelled;
   struct gpu_ctx *ctx; /* NULL if it isn't of a context's */
   uint32_t token;      /* for DCMD_VIRTGPU_CANCEL_WAIT */
};

int gpu_wait(struct gpu_ctx *ctx, const struct virtgpu_qnx_wait *args,
             const struct virtgpu_qnx_sync_point *points,
             struct gpu_waiter *waiter);
/* Cancels the wait of the request rcvid, if it is waiting.  Returns whether
 * it was.
 */
bool gpu_cancel_wait(rcvid_t rcvid);

int gpu_display_info(struct virtgpu_qnx_display_info *info);
int gpu_get_edid(struct virtgpu_qnx_get_edid *args);
int gpu_scanout_formats(struct virtgpu_qnx_scanout_formats *args);
int gpu_wait_display(const struct virtgpu_qnx_wait_display *args,
                     struct gpu_waiter *waiter);
int gpu_flip(struct gpu_ctx *ctx, struct virtgpu_qnx_flip *args,
             const struct virtgpu_qnx_flip_rect *rect,
             struct gpu_waiter *waiter);
int gpu_wait_flip(struct gpu_ctx *ctx, const struct virtgpu_qnx_wait_flip *args,
                  struct gpu_waiter *waiter);
int gpu_release_scanout(struct gpu_ctx *ctx, uint32_t scanout);
/* Ends the context's flip waits with the token. */
void gpu_cancel_flip_waits(struct gpu_ctx *ctx, uint32_t token);

#endif /* VGQ_GPU_H */
