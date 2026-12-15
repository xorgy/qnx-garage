/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What devg-virtgpu's gpu.c uses of QNX, for gpu_test.c, which defines it.
 */

#ifndef STUB_NEUTRINO_H
#define STUB_NEUTRINO_H

#include <stdint.h>
#include <sys/mman.h>
#include <sys/types.h>

typedef long rcvid_t;
typedef int shm_handle_t;

struct _msg_info {
   int flags;
};
#define _NTO_MI_UNBLOCK_REQ 0x100
int MsgInfo(rcvid_t rcvid, struct _msg_info *info);

#define _NTO_INTR_FLAGS_END 1
#define _NTO_TIMEOUT_INTR 2
int InterruptAttachThread(int irq, unsigned flags);
int InterruptWait(int flags, const uint64_t *timeout);
int InterruptUnmask(int irq, int id);
int TimerTimeout(int clock, int flags, const void *event,
                 const uint64_t *timeout, uint64_t *left);

#define SHM_ANON ((const char *)1)
#define SHMCTL_PHYS 1
#define SHMCTL_REVOCABLE 2
#define shm_open stub_shm_open
int stub_shm_open(const char *name, int oflag, int mode);
int shm_ctl(int fd, int flags, uint64_t paddr, uint64_t size);
int shm_create_handle(int fd, pid_t pid, int flags, shm_handle_t *handle,
                      int options);
int shm_revoke(int fd, pid_t pid);

#endif
