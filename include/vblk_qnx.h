/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * The interface of devv-virtio-blk, a QNX resource manager for virtio-blk
 * devices that serves each as a file of its bytes, VBLK_QNX_PATH followed
 * by its number: an alternative to devb-virtio (io-blk) for measuring
 * what the device can do, and for clients that want its speed.
 *
 * - read(), pread(), write() and pwrite() do up to VBLK_QNX_MAX_TRANSFER
 *   bytes a call, or less where the device takes less at once or ends:
 *   as with any file, what they return says how much, and the rest takes
 *   another call.  Reads take any offset and length, and return 0 at the
 *   end; writes take whole blocks (EINVAL otherwise), and fail with ENOSPC
 *   at the end.  fstat() gives the size.
 * - Each call is one request to the device, on one of its queues, and its
 *   data is copied once (in the reply, from the request's buffer).  Calls
 *   from several threads run at once, up to the queues' depth.  A write
 *   that has returned is on stable storage.
 * - DCMD_VBLK_ATTACH shares a client's memory (a shared memory object)
 *   with the driver, and DCMD_VBLK_READ reads sectors straight into it:
 *   the device writes them there, without copies.
 *
 * There is no cache: devb-loopback can put io-blk and a filesystem on top
 * (devb-loopback loopback fd=/dev/vblk0 ...).
 */

#ifndef VBLK_QNX_H
#define VBLK_QNX_H

#include <stdint.h>

#include <devctl.h>
#include <sys/mman.h>

#define VBLK_QNX_PATH "/dev/vblk"

/* Bytes a read or write takes at once. */
#define VBLK_QNX_MAX_TRANSFER (1u << 20)

struct vblk_qnx_info {
   uint64_t sectors;     /* of 512 bytes */
   uint32_t block_size;  /* bytes, at least 512: writes and DCMD_VBLK_READ
                          * are of whole blocks */
   uint32_t queues;      /* queues in use */
   uint32_t queue_depth; /* requests each takes at once */
   uint32_t read_only;
   int32_t pid;          /* the driver's, for shm_create_handle() */
   uint32_t pad;
};

/* Input: a handle of the client's shared memory object for the driver
 * (shm_create_handle() for the driver's pid, from DCMD_VBLK_INFO), and
 * how much of it to share (all of it resident: touch it first).  Output:
 * an id for DCMD_VBLK_READ.  The memory stays shared until the open is
 * closed, and must keep its pages until then: don't shrink the object
 * (SHMCTL_SEAL makes sure).  Fails with EBADF if the open can't read.
 */
struct vblk_qnx_attach {
   shm_handle_t handle;
   uint64_t size;
   uint32_t id; /* output */
   uint32_t pad;
};

/* Reads count sectors (VBLK_QNX_MAX_TRANSFER bytes at most) from sector
 * into the attached memory id at offset (a multiple of 512), and returns
 * once they are there.  Fails with E2BIG if the memory there is of more
 * physically contiguous pieces than the device takes at once (254, with a
 * queue of 256): read less, or allocate it contiguous.
 */
struct vblk_qnx_read {
   uint32_t id;
   uint32_t count;
   uint64_t offset;
   uint64_t sector;
};

#define DCMD_VBLK_INFO __DIOF(_DCMD_MISC, 0x790, struct vblk_qnx_info)
#define DCMD_VBLK_ATTACH __DIOTF(_DCMD_MISC, 0x791, struct vblk_qnx_attach)
#define DCMD_VBLK_READ __DIOT(_DCMD_MISC, 0x792, struct vblk_qnx_read)

#endif /* VBLK_QNX_H */
