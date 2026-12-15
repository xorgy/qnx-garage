# The drivers

Each driver is a QNX resource manager with its own client interface in
`include/`; they share a virtio 1.x PCI transport (`lib/virtio/`).

## devg-virtgpu

A virtio-gpu resource manager for 3D: contexts (one per open), blob
resources mapped into the client through shared memory handles, the host
visible region, synchronization timelines, and the scanouts (flips, their
pacing to the host's display, EDIDs, display changes).  QNX's own
virtio-gpu stack (`drm-virtio`, in its prebuilt QEMU images) carries virgl
(OpenGL), not Vulkan.  See `include/virtgpu_qnx.h`.

### Without a PCI server

mkqnximage's aarch64 images have no PCI server (QNX has no PCI hardware
module for `virt` in the SDP).  Without `/dev/pci`, the drivers find the
generic ECAM host bridge in the device tree that startup left in memory,
assign the device's BARs from the bridge's windows themselves, and take its
legacy interrupt from the bridge's `interrupt-map`.  Each device's BARs go
in a part of the windows of its own (by its slot), so that the drivers of
several devices on the bridge can run side by side; nothing else may
manage the bridge.  With a PCI server, they go through libpci and use
MSI-X where the server supports it.

### Host page size

The host maps each blob into the host visible region in its own pages.
When those are larger than the guest's (16 KiB on Apple silicon, 64 KiB on
some Arm servers), blob sizes and offsets that are only multiples of 4 KiB
make the mapping fail, which can take the VMM down.  devg-virtgpu aligns
both to what the device asks for with `VIRTIO_GPU_F_BLOB_ALIGNMENT`; if the
device doesn't say (stock QEMU doesn't), to 64 KiB, which is right for 4,
16, and 64 KiB host pages.  On a host known to use 4 KiB pages, `-a 4096`
saves up to 60 KiB of host memory and host visible region per blob
(`DEVG_VIRTGPU_OPTS="-a 4096" vm/deploy.sh ...`).

## devi-virtio-input

`vm/run-qemu.sh` gives the guest a virtio keyboard, tablet and
multi-touch screen, and, where QEMU has one, a touchpad, which
devi-virtio-input serves as `/dev/virtio-input0` to `3`.  Like Linux's
evdev devices, each `read()` returns whole `struct vinput_qnx_event`
(Linux's type, code and value), every open gets all events from its
opening (one that falls behind reads `SYN_DROPPED`), and `poll()` works;
`DCMD_VINPUT_CONFIG` reads the device's configuration (name, event bits,
axis ranges).  See `include/vinput_qnx.h`.

## devv-virtio-blk

A virtio-blk resource manager without io-blk, to measure what a virtio
disk can do on QNX and to read at that speed.  `/dev/vblk<N>` is the
disk's bytes: `read()`/`pread()` at any offset, `write()` of the disk's
whole logical blocks (512 bytes mostly), `fstat()` for the size.  It uses
the device's queues (up to 8, or `-q`), each on its own MSI-X vector and
interrupt thread, which replies to the client when the device is done (on
one interrupt and thread, where there's no PCI server); a read's data is
copied once, in the reply.
`DCMD_VBLK_ATTACH` and `DCMD_VBLK_READ` read into a client's shared memory
with no copy at all.  For a filesystem on top, run io-blk on it through
devb-loopback:

```sh
devv-virtio-blk -d                                            # /dev/vblk0
devb-loopback loopback ro,denyno,fd=/dev/vblk0 blk cache=64m  # /dev/lo0
mount -t qnx6 -o ro /dev/lo0 /data2
```

It takes the device devb-virtio would: run one or the other.
(`denyno` lets other clients open `/dev/vblk0` beside devb-loopback, to
read files' blocks directly.)  See `include/vblk_qnx.h`.  (devb-loopback
needs `stat()`'s `st_blksize` or `DCMD_CAM_DEVINFO` for the sector size;
devv-virtio-blk gives both.)

### Against devb-virtio

QNX 8 x86_64 guest under KVM, QEMU 11.1 (virtio-blk-pci on an I/O
thread, io_uring, 4 queues), a 120 GiB disk image whose blocks read are in
the host's page cache: random reads from a fixed seed (`tools/readbench`).

| raw device, one reader | devv-virtio-blk `/dev/vblk0` | devb-virtio `/dev/hd1` |
|---|---|---|
| 4 KiB | 58 us | 109 us |
| 64 KiB | 59 us (1.1 GB/s) | 127 us (0.51 GB/s) |
| 256 KiB | 80 us (3.3 GB/s) | 343 us (0.77 GB/s) |
| 1 MiB | 164 us (6.4 GB/s) | 1248 us (0.84 GB/s) |
| 64 KiB, four readers | 105 us each, 2.5 GB/s in all | 214 us each, 1.2 GB/s in all |

devb-virtio costs about 50 us more for a small request, and about 1 us
more a KiB for large ones: a request is about as long as the device takes (the host's few us
and the round trip) plus the one copy, at most, in devv-virtio-blk.

Through a filesystem (qnx6, io-blk's cache cold for each run) both cost
more, the same for either driver beneath: a random read of a large file
takes two or three device reads in a row (the file's block map, then the
data), and io-blk adds its own time to each.

| qnx6 file, one reader | io-blk on devv-virtio-blk (devb-loopback) | devb-virtio |
|---|---|---|
| 4 KiB | 232 us | 270 us |
| 64 KiB | 174 us | 193 us |
| 256 KiB | 273 us | 407 us |

A client wanting the device's speed can find a file's blocks with
`DCMD_FSYS_MAP_OFFSET` and read them from the device directly, into its
own memory with `DCMD_VBLK_READ`.

## Tools and tests

- `displayinfo [-w]`: devg-virtgpu's displays, their modes and scanout
  formats (and with `-w`, as they change).
- `blobshare`: tests devg-virtgpu's shared blobs and blob files.
- `blittest`: tests Screen's GPU blitter outside Screen.
- `screentest [-n FRAMES] [-c]`: a Screen client drawing with the CPU,
  which reports how Screen gives it its buffers and what posting costs.
- `vksmoke`, `vktriangle`, `vkdisplay`, `vkscreenbuf` (`tests/`): Vulkan
  on Venus, from compute to the display and Screen (`docs/venus.md`).
- `readbench FILE SIZE COUNT [SPAN]`: random reads' latency.
- `mapbench [GIB [N]]`: what a user-space pager's `mmap()` and
  `mprotect()` calls cost.
- `qsample PID TID PERIOD_US SECONDS`: samples a thread's state, instruction
  pointer and stack (stopping the process for each through procfs, as a
  debugger does), for a profile: QNX has no sampling profiler to hand.
