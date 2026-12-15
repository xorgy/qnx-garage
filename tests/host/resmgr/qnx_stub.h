/*
 * Copyright 2026 Aaron Muir Hamilton
 * SPDX-License-Identifier: ISC
 *
 * What the drivers use of QNX's headers, for their tests on the build
 * machine (run-blkinput.sh): enough to compile them, and for the tests to
 * play the kernel, libpci and the resource manager library (harness.h).
 */

#ifndef QNX_STUB_H
#define QNX_STUB_H

#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <sched.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/uio.h>

#define EOK 0
#define NOFD (-1)

/* ----- messages and interrupts -------------------------------------------- */

typedef intptr_t rcvid_t;
typedef struct iovec iov_t;
typedef uint64_t shm_handle_t;

#define SETIOV(iov, ptr, len)                                                \
   ((iov)->iov_base = (void *)(ptr), (iov)->iov_len = (len))

int MsgReply(rcvid_t rcvid, long status, const void *msg, size_t bytes);
int MsgReplyv(rcvid_t rcvid, long status, const iov_t *iov, int parts);
int MsgError(rcvid_t rcvid, int error);
int shm_open_handle(shm_handle_t handle, int flags);
int mem_offset(const void *addr, int fd, size_t length, off_t *offset,
               size_t *contig);

#define _NTO_INTR_FLAGS_END 0
#define _NTO_TIMEOUT_INTR 0
#define _NTO_TCTL_IO 0
#define ThreadCtl(cmd, data) 0
#define TimerTimeout(clock, flags, notify, ntime, otime) ((void)(ntime))
#define InterruptAttachThread(irq, flags) (-1)
#define InterruptWait(flags, reserved) (-1)
#define InterruptUnmask(irq, id) ((void)0)

/* ----- libpci -------------------------------------------------------------- */

typedef void *pci_devhdl_t;
typedef void *pci_cap_t;
typedef int pci_bdf_t;
typedef int pci_err_t;

#define PCI_ERR_OK 0
#define PCI_BUS(bdf) 0
#define PCI_DEV(bdf) 0
#define PCI_FUNC(bdf) 0
#define pci_strerror(err) ""
#define cap_msix_unmask_irq_entry(hdl, cap, entry) PCI_ERR_OK

/* ----- the resource manager library ---------------------------------------- */

#ifndef IOFUNC_ATTR_T
#define IOFUNC_ATTR_T iofunc_attr_t
#endif

struct iofunc_mount;
typedef struct {
   struct iofunc_mount *mount;
   off_t nbytes;
} iofunc_attr_t;

typedef struct {
   IOFUNC_ATTR_T *attr;
   off_t offset;
   uint32_t ioflag;
} iofunc_ocb_t;

typedef struct {
   rcvid_t rcvid;
   const uint8_t *msg; /* all of the client's message */
   size_t size;
} resmgr_context_t;

ssize_t resmgr_msgread(resmgr_context_t *ctp, void *msg, size_t size,
                       size_t offset);

#define _RESMGR_NOREPLY (-1)
#define _RESMGR_DEFAULT (-2)
#define _IO_FLAG_RD 1
#define _IO_XTYPE_MASK 0xff
#define _IO_XTYPE_NONE 0
#define _IO_XTYPE_OFFSET 2

typedef off_t off64_t;
struct _io_read {
   uint16_t type;
   uint16_t combine_len;
   uint32_t nbytes;
   uint32_t xtype;
   uint32_t nbytes_hi;
};
struct _xtype_offset {
   off_t offset;
};
typedef union {
   struct _io_read i;
} io_read_t;
typedef io_read_t io_write_t;
#define _IO_READ_GET_NBYTES(msg)                                             \
   ((msg)->i.nbytes | (uint64_t)(msg)->i.nbytes_hi << 32)
#define _IO_WRITE_GET_NBYTES(msg) _IO_READ_GET_NBYTES(msg)

struct _io_devctl {
   int dcmd;
   uint32_t nbytes;
};
struct _io_devctl_reply {
   uint32_t zero;
   uint32_t nbytes;
   int ret_val;
   int pad;
};
typedef union {
   struct _io_devctl i;
} io_devctl_t;
#define _DEVCTL_DATA(msg) ((void *)(&(msg) + 1))
#define _DCMD_MISC 5
#define __DIOF(class, cmd, type) (0x40000000 | (class) << 8 | (cmd))
#define __DIOT(class, cmd, type) (0x20000000 | (class) << 8 | (cmd))
#define __DIOTF(class, cmd, type) (0x60000000 | (class) << 8 | (cmd))

typedef struct {
   int unused;
} io_notify_t, io_pulse_t;
typedef struct {
   bool armed;
} iofunc_notify_t;
#define IOFUNC_NOTIFY_INPUT 0
#define IOFUNC_NOTIFY_INIT(nop) memset(nop, 0, sizeof(nop))
#define _NOTIFY_COND_INPUT 1
int iofunc_notify(resmgr_context_t *ctp, io_notify_t *msg,
                  iofunc_notify_t *nop, int trig, const int *counts,
                  int *armed);
void iofunc_notify_trigger(iofunc_notify_t *nop, int count, int index);
void iofunc_notify_remove(resmgr_context_t *ctp, iofunc_notify_t *nop);

#define iofunc_read_verify(ctp, msg, ocb, nonblock) EOK
#define iofunc_write_verify(ctp, msg, ocb, nonblock) EOK
#define iofunc_devctl_default(ctp, msg, ocb) _RESMGR_DEFAULT
#define iofunc_close_ocb_default(ctp, reserved, ocb) EOK

/* ----- only the drivers' main() -------------------------------------------- */

typedef struct dispatch dispatch_t;
typedef struct dispatch_context dispatch_context_t;
typedef struct thread_pool thread_pool_t;
typedef struct {
   int nparts_max, msg_max_size;
} resmgr_attr_t;
typedef struct {
   int unused;
} resmgr_connect_funcs_t;
typedef struct {
   void *read, *write, *devctl, *unblock, *notify, *close_ocb;
} resmgr_io_funcs_t;
typedef struct {
   int nfuncs;
   void *ocb_calloc, *ocb_free;
} iofunc_funcs_t;
typedef struct iofunc_mount {
   iofunc_funcs_t *funcs;
   int blocksize;
} iofunc_mount_t;
typedef struct {
   void *handle, *context_alloc, *block_func, *unblock_func, *handler_func,
      *context_free;
   int lo_water, increment, hi_water, maximum;
   const char *tid_name;
} thread_pool_attr_t;

#define _RESMGR_CONNECT_NFUNCS 0
#define _RESMGR_IO_NFUNCS 0
#define _IOFUNC_NFUNCS 0
#define _FTYPE_ANY 0
#define POOL_FLAG_EXIT_SELF 0
#define PROCMGR_DAEMON_NOCLOSE 0
#define PROCMGR_DAEMON_NODEVNULL 0
#define dispatch_create() NULL
static inline dispatch_context_t *
dispatch_context_alloc(dispatch_t *dpp)
{
   return NULL;
}
static inline dispatch_context_t *
dispatch_block(dispatch_context_t *ctp)
{
   return NULL;
}
static inline void
dispatch_handler(dispatch_context_t *ctp)
{
}
static inline void
dispatch_unblock(dispatch_context_t *ctp)
{
}
static inline void
dispatch_context_free(dispatch_context_t *ctp)
{
}
#define resmgr_attach(...) (-1)
#define iofunc_func_init(...) ((void)0)
#define iofunc_attr_init(...) ((void)0)
#define thread_pool_create(...) NULL
#define thread_pool_start(...) ((void)0)
#define procmgr_daemon(...) 0

typedef struct {
   uint64_t num_sctrs64;
   uint32_t num_sctrs, heads, tracks, cylinders, sctr_size, flags, type,
      xfer_len_max, xfer_len_optimal, xfer_len_granularity;
} cam_devinfo_t;
#define DCMD_CAM_DEVINFO 1
#define DEV_NON_ROTATING 0
#define DEV_DMA_64BIT 0
#define DEV_RDONLY 0
#define D_DIR_ACC 0

#endif /* QNX_STUB_H */
