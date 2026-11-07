# qnx-garage

Drivers and tools for QNX SDP 8.0 guests (x86_64 or aarch64) of QEMU,
for what QNX doesn't ship or ships slowly: 3D graphics and displays,
input, and fast disk reads.

| | serves | for |
|---|---|---|
| `drivers/virtgpu/`: **devg-virtgpu** | `/dev/virtgpu0` | virtio-gpu: 3D contexts (Venus, for Vulkan), blob resources, scanouts |
| `drivers/input/`: **devi-virtio-input** | `/dev/virtio-input<N>` | virtio-input: keyboards, tablets, touch screens, touchpads, as evdev events |
| `drivers/blk/`: **devv-virtio-blk** | `/dev/vblk<N>` | virtio-blk: a disk's bytes, at the device's speed |
| `drivers/screen/`: **QNX Screen modules** | (in Screen) | Screen on devg-virtgpu's displays: its buffers as host GPU memory, shown without copies |

Their interfaces to clients are in `include/` (`virtgpu_qnx.h`,
`vinput_qnx.h`, `vblk_qnx.h`); they share a virtio 1.x PCI transport
(`lib/virtio/`).  `vm/` runs a QNX VM in QEMU with the devices and deploys
the drivers to it; `tools/` has a display information tool, tests of the
drivers and benchmarks; `tests/` has Vulkan tests.

devg-virtgpu's client is Mesa's Venus driver, built for QNX: Vulkan on
the host's GPU, and `VK_KHR_display` on devg-virtgpu's scanouts (see
`docs/venus.md`).  QNX's window system, Screen, runs on devg-virtgpu with
the modules in `drivers/screen/` (see `docs/screen.md`), and Venus draws
in its windows too.

## Host requirements

QEMU 9.2 or newer with `virtio-gpu-gl-pci,venus=on` (tested: 11.1), and
virglrenderer built with Venus (tested: 1.3), on a host with a Vulkan
driver.

QEMU with the venus-display patch series adds what the drivers make use
of and stock QEMU lacks (give `vm/run-qemu.sh` its build directory in
`QNX_QEMU_DIR`):

- `-display wayland`, a native Wayland UI.  The guest's frames are host
  dma-bufs and go to the compositor as they are: no copy in QEMU, no GL
  or toolkit in between, and the compositor can scan them out directly.
  A flip's fence signals once the compositor has presented the frame and
  released the one before, so the guest presents in step with the monitor
  the window is on, variable refresh included.  It forwards the host's
  pointer, keyboard, touch screen and touchpad gestures.
- EDIDs that describe the window: its size in device pixels and in
  millimeters on its monitor, the monitor's exact refresh rate, subpixel
  layout, and variable refresh range, and, after a change, the previous
  mode, which stays valid while the new one is preferred.  Changes reach
  the guest within 100 ms.
- The buffers the compositor scans out as they are (its linux-dmabuf
  scanout tranches, `VIRTIO_GPU_F_QEMU_SCANOUT_FORMATS`), and flips of
  tiled buffers.
- `VIRTIO_GPU_F_BLOB_ALIGNMENT`: the device says the host's page size.
- `virtio-keyboard-pci,keysyms=on`: what each key types in the host's
  layout, and the host's lock state.
- `virtio-touchpad-pci`: the host touchpad's two-finger scrolls and
  pinches, as two fingers making them on a touchpad; and buttons routed to
  the device whose motion they go with (a tablet's to the tablet, a
  touch's to the touch screen).

## Building

Source the SDP's environment, tell meson where its target directory is
(a cross file of one constant, ahead of the architecture's), and build;
glslc and Python 3 are needed on the host.

```sh
source SDP/qnxsdp-env.sh
printf "[constants]\nqnx_target = '%s'\n" "$QNX_TARGET" > sdp.ini
meson setup build-x86_64 --cross-file sdp.ini --cross-file cross/x86_64-qnx800.ini
meson setup build-aarch64 --cross-file sdp.ini --cross-file cross/aarch64-qnx800.ini
ninja -C build-x86_64 && ninja -C build-aarch64
```

For Vulkan, build Mesa's Venus driver for QNX with the same cross files
(`docs/venus.md`).

## Running

The VM is an image made by the SDP's mkqnximage, in a directory of its
own, with the public half of an ssh key for root:

```sh
mkdir qnx-x86_64 && cd qnx-x86_64
mkqnximage --type=qemu --arch=x86_64 --cpu=4 --ram=2G --data-size=1024 \
  --ssh-ident=$HOME/.ssh/id_ed25519.pub
```

(`--arch=aarch64le` for aarch64.)  Then, with the SDP's environment:

```sh
export QNX_VM=/path/to/qnx-x86_64
vm/run-qemu.sh x86_64                 # boots it
vm/deploy-venus.sh x86_64 MESA_BUILD  # Venus to /data/mesa, the drivers and tests to /data/garage/bin
ssh -p 2224 root@127.0.0.1            # 2225 for aarch64
/data/garage/bin/displayinfo -w       # in the guest: the displays, as they change
```

`vm/deploy.sh x86_64` deploys this project's drivers, tools and tests
alone.  The scripts take these settings from the environment:

| | for | default |
|---|---|---|
| `QNX_VM` | the VM's directory (`run-qemu.sh`, `qmp-input.py`) | none: needed |
| `QNX_BASE_VM` | an image to copy into `QNX_VM` first, if it has none | none |
| `QNX_QEMU_DIR` | where `qemu-system-ARCH` is | `$PATH` |
| `QNX_DISPLAY` | QEMU's `-display` | `egl-headless` |
| `QNX_SSH_PORT` | the host port forwarded to the guest's ssh | 2224 (x86_64), 2225 (aarch64) |
| `QNX_SSH_KEY` | the ssh key for the guest's root | ssh's own |
| `QNX_GARAGE_DIR`, `QNX_MESA_DIR`, `QNX_SCREEN_DIR` | where things go in the guest | `/data/garage`, `/data/mesa`, `/data/screen` |
| `MESA_BUILD`, `VULKAN_LOADER` | Mesa's build directory, a QNX build of the Khronos loader (`deploy-venus.sh`) | none |

The scripts' comments have the rest (`QNX_DATA_DISK`, `QNX_INPUT`,
`QNX_QEMU_ARGS`, `DEVG_VIRTGPU_OPTS`, ...).

To see the display, run the VM in a window on the Wayland compositor:
`QNX_DISPLAY=wayland,gl=on vm/run-qemu.sh x86_64` (or `aarch64`).
Ctrl-Alt-F toggles full screen.  `gtk,gl=on` works too, but GTK 3 paces
its drawing by itself, falling back to 60 Hz when the compositor refreshes
variably.  Without a window, `vm/qmp-input.py` drags, taps, pinches,
scrolls and types through QMP, and takes screendumps:

```sh
vm/qmp-input.py drag 800 500 400 300 pinch 640 400 100 400 type hello
```

## devg-virtgpu

A virtio-gpu resource manager for 3D: contexts (one per open), blob
resources mapped into the client through shared memory handles, the host
visible region, synchronization timelines, and the scanouts (flips, their
pacing to the host's display, EDIDs, display changes).  QNX's own
virtio-gpu stack (`drm-virtio`) isn't generally available and only carries
virgl (GL).  See `include/virtgpu_qnx.h`.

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
disk's bytes: `read()`/`pread()` at any offset, `write()` of whole
sectors, `fstat()` for the size.  It uses every queue the device has, each
on its own MSI-X vector and interrupt thread, which replies to the client
when the device is done; a read's data is copied once, in the reply.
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

devb-virtio costs about 50 us more a request and about 1.1 us more a
KiB: a request is about as long as the device takes (the host's few us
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

## Screen

QNX Screen (from the SDP) on devg-virtgpu: `libWFDvirtgpu.so`, its display
driver (`wfd-dlls`), shows Screen's buffers on devg-virtgpu's scanouts;
`screen-virtgpu.so`, its allocator (`alloc-config = virtgpu`), makes them
as Venus (host GPU) memory that the display shows and Screen's clients
render to directly, sharing each with clients as a file of devg-virtgpu's
(`DCMD_VIRTGPU_BIND`), and composites on the host's GPU (`blit-config =
virtgpu`).  A window covering the display is flipped as it is; others are
composited.  `screen-input` gives Screen devi-virtio-input's keyboards,
pointers, touch screens and touchpads, and `screen-wm` makes Screen follow
the host's window.  `vm/screen.sh` installs and starts Screen in a guest,
with `vm/screen/graphics.conf`; `screentest` draws in a window (and with
`-e`, prints the input it gets).  `docs/screen.md` has the design,
measurements, and what Screen expects of the modules (QNX documents little
of it).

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

## Notes on QNX 8

For whoever writes drivers like these:

- `MAP_PHYS | MAP_ANON` (physically contiguous memory for DMA) needs
  `MAP_SHARED`.
- libpci needs `ThreadCtl(_NTO_TCTL_IO)` on x86, and
  `PCI_CAP_MODULE_DIR=/proc/boot` on mkqnximage images (its capability
  modules, for MSI-X, are there).  MSI-X table entries start masked, the
  function mask notwithstanding (`cap_msix_unmask_irq_entry()`), and the
  PCI server gives all of a device's vectors or none.
- QEMU's legacy INTx interrupts lose edges: poll as well.
- `rcvid_t` is 64 bits wide: an `int` loses replies and unblocks.
- A running executable can't be replaced (copy it after it exits).
- The root of an IFS boot is read only, but filesystems mount at any path
  without a directory there.
- qnx6 gives back a deleted file's blocks at its next snapshot (`sync`).
- `mmap()` of a file reads all of it first: there are no lazy file
  mappings.  `mmap(MAP_FIXED)` costs some 60 us, `mprotect()` 24 (Linux:
  3 and 0.4); reserving address space (`PROT_NONE`, `MAP_LAZY`) is free.
- libc's `malloc()` takes some 50 ns more than glibc's for small blocks
  (a thread cache in front of it brings that to 6); `memcpy()` is as fast
  as glibc's for large copies, some three times as slow for a few KiB.

## License

MIT (`LICENSE`).
