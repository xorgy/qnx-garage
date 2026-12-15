# qnx-garage

**GPU-accelerated Vulkan, QNX Screen, input and fast disks for QNX 8.0
guests of QEMU**, with a QEMU that puts the guest's frames on your desktop
without copying them, and a navigation application to show for it.

![annaiki, a map application, in a QNX Screen window in QEMU](docs/images/annaiki.jpg)

<sub>Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright), ODbL.</sub>

QNX's [prebuilt images](https://www.qnx.com/developers/docs/qnxeverywhere/com.qnx.doc.target_images/topic/qsti_qemu/additional_specs.html)
for QEMU accelerate OpenGL, through virgl.  There is no Vulkan, and an image
made from the SDP with `mkqnximage` has a serial console only: the package
its `--graphics` option asks for isn't among those the QNX Software Center
offered us.  This project gives such an image Vulkan and a display, from
drivers whose source is all here:

| | in the guest | what it gives QNX |
|---|---|---|
| **devg-virtgpu** | `/dev/virtgpu0` | a virtio-gpu driver: Vulkan contexts on the host's GPU, shared buffers, displays |
| **Screen modules** | in QNX Screen | a display driver (OpenWF Display), buffer allocator and GPU blitter, so that Screen and its applications run unmodified, their buffers shown without copies |
| **devi-virtio-input** | `/dev/virtio-input*` | keyboard, pointer, multi-touch and touchpad, for Screen or any reader |
| **devv-virtio-blk** | `/dev/vblk*` | a disk driver: 2 to 7 times `devb-virtio`'s throughput for raw reads of 64 KiB to 1 MiB |
| **Venus for QNX** | `libvulkan_virtio.so` | Mesa's Vulkan driver: Vulkan 1.4 on the host's GPU, in Screen windows or on the bare display |

and on the host, a series of patches to QEMU: a native Wayland display that
hands the guest's buffers to the compositor and paces the guest by when they
were shown, variable refresh rates included.

[annaiki](annaiki/), a map renderer and navigator in Rust and Vulkan, runs on
all of it.  Its source is here too, whole.

## Quick start

On Linux with KVM and a Vulkan driver, with QNX SDP 8.0 installed:

```sh
source ~/qnx800/qnxsdp-env.sh     # your SDP
scripts/build-host.sh             # QEMU, patched
scripts/build-guest.sh            # the drivers, Venus, the Vulkan loader, annaiki
scripts/build-image.sh            # a QNX image with them all on it
scripts/run.sh                    # boots it in a window
```

The map comes up by itself some ten seconds after the window: drag, scroll,
pinch, or search for a place and go there.  `Ctrl-Alt-F` is full screen.

Everything fetched and built goes to `work/`, some 6 GB.  On a 32-thread
machine the builds take about five minutes.

To check it all without a window, as CI would:

```console
$ scripts/check.sh
ok    boots to ssh
ok    the services start by themselves
ok    Vulkan: devices, and a million-invocation compute check (vksmoke)
ok    Vulkan: a triangle, rendered and checked (vktriangle)
ok    shared blobs and blob files (blobshare)
ok    the display's modes (displayinfo)
ok    a Vulkan swapchain in a Screen window (vkdisplay -s)
ok    Screen buffers in Vulkan (vkscreenbuf)
ok    Screen's GPU blitter (blittest)
ok    a disk's bytes, and 64 KiB reads (devv-virtio-blk)
ok    a key from the host
ok    input, Screen and annaiki restarted
ok    a key from the host, after that
ok    the same services, after all that
ok    no core dumps
all passed
```

`tests/host/run-virtgpu.sh` and `tests/host/run-blkinput.sh` test the
drivers on the build machine, against stand-ins for QNX and the device, with
sanitizers: no guest, and no GPU.

### annaiki by itself

`scripts/build-guest.sh annaiki` builds only the application, from `annaiki/`,
and `vm/deploy-annaiki.sh` puts it in the running guest.  It also runs on
Linux, with the map in `maps/`:

```sh
zstd -d maps/stjohns.ak?.zst
cd annaiki && cargo run --release -p annaiki -- ../maps/stjohns.akt
```

[docs/annaiki.md](docs/annaiki.md) has both in full: what they need, options,
tests, and other maps.

### The running guest

`scripts/run.sh ssh` gives a shell in the guest, `scripts/run.sh log` what its
services say, and `scripts/run.sh stop` ends it.

## Requirements

| | |
|---|---|
| QNX | SDP 8.0 (free for non-commercial use with [QNX Everywhere](https://www.qnx.com/developers/qnx-everywhere/)) |
| target | QEMU: x86_64 under KVM, or aarch64 (`virt`; tested emulated, on x86_64), without annaiki |
| toolchain | the SDP's gcc 12.2.0 (`ntox86_64-gcc`, and `qcc`); for annaiki, Rust `nightly-2026-10-30` with `rust-src` |
| host | Linux, x86_64, KVM (`/dev/kvm`), a Wayland compositor, and a GPU whose Vulkan driver [Venus supports](https://docs.mesa3d.org/drivers/venus.html) (RADV, ANV, NVIDIA 570 and later, ...) |

From the QNX Software Center, besides `com.qnx.qnx800` itself:
`com.qnx.qnx800.target.screen.base` (Screen),
`com.qnx.qnx800.target.screen.ddk` (the headers that its modules build with),
`com.qnx.qnx800.target.drivers.libfdt`,
`com.qnx.qnx800.target.input.keyboard` and
`com.qnx.qnx800.target.net.openSSH`.

For Rust: `rustup toolchain install nightly-2026-10-30 --component rust-src`.

Host packages, beyond a C compiler, make, git and Python 3:

- Arch: `meson ninja pkgconf python-mako python-yaml python-packaging glib2 pixman libepoxy mesa virglrenderer wayland
  wayland-protocols libxkbcommon libslirp liburing shaderc zstd openssh
  fontconfig noto-fonts`
- Debian, Ubuntu: `meson ninja-build pkg-config python3-venv python3-mako
  python3-yaml python3-packaging flex bison
  libglib2.0-dev libpixman-1-dev libepoxy-dev libgbm-dev
  libvirglrenderer-dev libwayland-dev wayland-protocols libxkbcommon-dev
  libslirp-dev liburing-dev glslc zstd openssh-client fontconfig
  fonts-noto-core`

Mesa needs Meson 1.7 or later: where the distribution's is older (Ubuntu
24.04, Debian 12), `pipx install meson`.  virglrenderer must be built with
Venus.  `scripts/build-host.sh` and the
others say what they miss.

## How it fits together

```
 QNX 8.0 guest                                    Linux host
┌──────────────────────────────────────┐         ┌──────────────────────────────┐
│ annaiki, vkcube, ...                 │         │ QEMU (patches/qemu)          │
│   │ Vulkan        │ screen_*()       │         │                              │
│ Venus (Mesa)    QNX Screen           │         │  virtio-gpu ─ virglrenderer ─┼─▶ GPU
│   │               │ WFD, allocator,  │         │     │ dma-bufs, fences       │
│   │               │ blitter (ours)   │         │     ▼                        │
│ devg-virtgpu ◀────┘                  │◀───────▶│  ui/wayland ─────────────────┼─▶ compositor
│ devi-virtio-input ─▶ screen-input    │◀────────│  virtio-input ◀──────────────┼── your input
│ devv-virtio-blk                      │◀───────▶│  virtio-blk                  │
└──────────────────────────────────────┘         └──────────────────────────────┘
```

A frame's life: annaiki renders with Venus into a buffer that Screen's
allocator made, which is memory of the host's GPU.  Screen flips it: our
display driver tells devg-virtgpu, devg-virtgpu tells the device, and QEMU
gives that same buffer to the compositor as a dma-buf.  When the compositor
has shown it, the fence comes back the same way, and that is the guest's
vblank.

Where things are:

| | |
|---|---|
| `drivers/virtgpu/` | devg-virtgpu, the GPU resource manager |
| `drivers/screen/` | Screen's display driver (`wfd.c`), allocator (`alloc.c`) and blitter (`blit.c`); `screen-input` and `screen-wm` |
| `drivers/input/`, `drivers/blk/` | devi-virtio-input, devv-virtio-blk |
| `lib/virtio/` | the virtio 1.x PCI transport they share: MSI-X through the PCI server, or ECAM from the device tree without one |
| `include/` | their interfaces to clients |
| `patches/` | our changes to QEMU, Mesa and the Vulkan loader, for the revisions in `sources.list` |
| `annaiki/` | the application; its QNX port is `annaiki/qnx/`, `annaiki/crates/pager`, `annaiki/crates/tcache` and `annaiki/crates/viewer/src/qnx*.rs` |
| `tests/`, `tools/` | what `scripts/check.sh` runs, and benchmarks |
| `scripts/`, `vm/` | building, the image, running |

More to read:

- [docs/codelab/](docs/codelab/README.md): **write a QNX 8 device driver, with
  no board**, step by step
- [docs/drivers.md](docs/drivers.md): the drivers, their interfaces, and
  devv-virtio-blk against `devb-virtio`
- [docs/screen.md](docs/screen.md): what Screen asks of a display driver and
  an allocator, which its documentation says little of
- [docs/venus.md](docs/venus.md): Vulkan on QNX: displays, Screen windows,
  direct scanout
- [docs/qnx-notes.md](docs/qnx-notes.md): notes on QNX 8 for driver writers
- [docs/annaiki.md](docs/annaiki.md): building and running annaiki, on QNX and
  on Linux
- [docs/building.md](docs/building.md): working on one part at a time, and
  every setting
- [docs/provenance.md](docs/provenance.md): what's new here, and what it
  builds on

## License

ISC ([LICENSE](LICENSE)), except:

- in `annaiki/` (ISC too), with their own licenses,
  `annaiki/patches/libloading` (ISC) and `annaiki/patches/memmap2` (MIT or
  Apache-2.0); and, under Apache-2.0
  (`annaiki/patches/memmap2/LICENSE-APACHE` has its text), the test data in
  `annaiki/crates/pluscode`, from Google's
  [Open Location Code](https://github.com/google/open-location-code), and
  what `annaiki/crates/kokoro` ports of
  [misaki](https://github.com/hexgrad/misaki)
- `patches/`: each the license of the project it changes: QEMU
  GPL-2.0-or-later, Mesa MIT, the Vulkan loader Apache-2.0
- `maps/`: OpenStreetMap data, © OpenStreetMap contributors, ODbL, with
  lettering from the Roadgeek fonts, MIT (`maps/README.md`)

QNX, and QNX Screen, are BlackBerry's and aren't here: the image is made from
your own SDP, and its license doesn't let you pass the image on.  This project
isn't affiliated with BlackBerry.
