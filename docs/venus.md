# Venus on devg-virtgpu

Mesa's Venus Vulkan driver runs in a QNX SDP 8.0 guest (x86_64 or
aarch64) on QEMU, with the host's GPU through virtio-gpu, on
devg-virtgpu:

```
QNX guest                                      Linux host
┌───────────────────────────────┐              ┌──────────────────────────┐
│ Vulkan app                    │              │ QEMU virtio-gpu-gl-pci   │
│  └ libvulkan_virtio.so        │   virtio-gpu │  └ virglrenderer (Venus) │
│     (vn_renderer_qnx.c)       │  ──────────▶ │     └ host Vulkan driver │
│      │ devctl, shm handles    │  PCI, MSI-X, │                          │
│  └ devg-virtgpu (resmgr)      │  hostmem BAR │                          │
└───────────────────────────────┘              └──────────────────────────┘
```

Mesa's side (with a copy of `include/virtgpu_qnx.h`):

- `src/virtio/vulkan/vn_renderer_qnx.c`: Venus's backend for devg-virtgpu.
- `src/vulkan/wsi/wsi_common_qnx_display.c`: `VK_KHR_display` on
  devg-virtgpu's scanouts.
- `src/vulkan/wsi/wsi_common_qnx_screen.c`: `VK_QNX_screen_surface`, for
  windows of QNX Screen on devg-virtgpu (`docs/screen.md`).
- `src/virtio/vulkan/vn_qnx_screen_buffer.c`:
  `VK_QNX_external_memory_screen_buffer`.

## Building Mesa

With this project's cross files and `sdp.ini` (README.md); on QNX,
Mesa's defaults are Venus and no window system platforms:

```sh
source SDP/qnxsdp-env.sh
opts="-Dbuildtype=debugoptimized -Dllvm=disabled -Dglx=disabled -Degl=disabled
  -Dgles1=disabled -Dgles2=disabled -Dopengl=false -Dvalgrind=disabled
  -Dlibunwind=disabled -Dlmsensors=disabled -Dzstd=disabled"
cd MESA
meson setup build-qnx --cross-file GARAGE/sdp.ini --cross-file GARAGE/cross/x86_64-qnx800.ini $opts
ninja -C build-qnx   # src/virtio/vulkan/libvulkan_virtio.so
```

(`cross/aarch64-qnx800.ini` for aarch64.)  `vm/deploy-venus.sh x86_64
MESA/build-qnx` copies the driver to the guest, with its ICD manifest,
then this project's drivers, tools and tests.

## Testing

The tests (`tests/`, built with the rest) load the Vulkan loader
(`libvulkan.so.1`), or, with `VKTEST_ICD` set to the driver's path, the
driver itself (`tests/vkload.h`).  In the guest:

```sh
export LD_LIBRARY_PATH=/data/mesa/lib
/data/garage/bin/vksmoke                    # devices, then a 1M-invocation compute check
/data/garage/bin/vktriangle /tmp/tri.ppm    # renders and checks a triangle
/data/garage/bin/vkdisplay -t 10            # an animation through VK_KHR_display
/data/garage/bin/vkdisplay -s -t 10         # the same in a Screen window (vm/screen.sh)
/data/garage/bin/vkscreenbuf                # VK_QNX_external_memory_screen_buffer (Screen)
```

`vkdisplay` prints each second the frame rate and the spread of the
intervals at which frames were shown (with `VK_KHR_present_wait`), and
follows the display's preferred mode as the host's window changes.  `-m`
presents in mailbox mode, `-n` asks for more swapchain images, `-r N`
makes the swapchain again every N frames and times that, and with `-s`,
`-z N` resizes its window every N frames as a drag of the host's window
would.

## The display

Each virtio-gpu scanout is a `VK_KHR_display` display with one plane;
its modes come from the host's EDID, the preferred one first.  An
application picks a mode, makes a surface on the plane and a swapchain
(FIFO or mailbox, B8G8R8A8 or R8G8B8A8, two or more images), and
presents.  Images are blitted to a linear buffer that the host scans out
directly (no copy on the host), or rendered where the host shows them
(below).  A thread per swapchain flips each image
as soon as its blit is done and waits for the host to draw it, which is
the vblank: with QEMU's Wayland UI (README.md), frames follow the
presentation of the monitor the host's window is on, at its variable
refresh rate where it has one; with stock QEMU, the thread paces itself to
the mode's refresh rate.  Under TCG (aarch64 on an x86 host), use three
images or more at high refresh rates: two leave the emulated CPU too
little time per frame.  `VK_KHR_present_wait` reports when frames are
shown.

### Direct scanout

With QEMU's Wayland UI, the guest also learns which buffers the
compositor can put on a plane as they are (its linux-dmabuf scanout
tranches, `DCMD_VIRTGPU_SCANOUT_FORMATS`), and the WSI lists the formats
whose scanout buffers qualify first.  Where the host scans out a tiled
layout (a DRM format modifier) the GPU renders to, swapchain images are
made in it and flipped as they are, without the blit.  With the window
full screen, frames then go from the guest's scanout buffer to the display engine with
nothing composited (QEMU's `-trace wayland_presented` shows `zero copy
1`).

### Scanout buffer pools

Scanout buffers are the costly part of a swapchain (the host allocates
and exports each); the WSI keeps those of destroyed swapchains for the
next ones, so that following a resize takes a new swapchain about 0.5 ms
to make and the old one 0.7 ms to go.

### Display changes

When the host window is resized or moves to another monitor, the
display's preferred mode changes and swapchains of another size return
`VK_SUBOPTIMAL_KHR`.  An application that makes its new swapchain before
destroying the old one keeps the old one's last frame on the display until
the new one replaces it (`tests/vkdisplay.c` does).  Only one process
shows on a display at a time; others get `VK_ERROR_SURFACE_LOST_KHR`.

## Screen windows

With QNX Screen running on devg-virtgpu (`drivers/screen/`, started by
`vm/screen.sh`, whose `graphics.conf` names Venus in `vk-icds`),
applications draw in Screen windows through `VK_QNX_screen_surface`, with
QNX's own loader: the SDP's `vkcube` works as it is.  A swapchain's
images are the window's own buffers, which Screen's allocator makes as
Venus memory: the WSI imports each by the file descriptor Screen gives the
client (a dma-buf, which on QNX is a file of devg-virtgpu's blob), so the
application renders into what Screen shows.  The window is for the
display (`SCREEN_USAGE_DISPLAY`): where it covers it, Screen flips its
buffers straight to the scanout, with no copies; elsewhere Screen
composites it.

Screen takes no fences, so a thread per swapchain posts each image once
its rendering is done, and another takes images back as Screen releases
them (`screen_dequeue_window_render_buffer()`).  FIFO posts every image;
mailbox keeps one at most waiting in Screen, giving back what newer
presents replace.  `vkdisplay -s` runs in a Screen window:

| 1280x800, x86_64 guest, 60 Hz host display | frames a second | interval spread |
|---|---|---|
| `VK_KHR_display`, FIFO | 62.36 | 0.34 ms |
| Screen window (bypass), FIFO | 62.38 | 0.39 ms |

Screen's own CPU time is 0.1 ms a frame when it flips a window's buffers,
about 0.2 ms when it composites one (on the host's GPU, with
`screen-virtgpu.so`'s blitter).

`VK_QNX_external_memory_screen_buffer` imports any Screen buffer of
devg-virtgpu's (`vkGetScreenBufferPropertiesQNX`,
`VkImportScreenBufferInfoQNX`) by the same file descriptor; an image for
one is made when its (dedicated) memory is, in the buffer's layout.
`vkscreenbuf` tests it.  `WSI_SCREEN_DEBUG=1` describes swapchains and
counts what was posted.

## Using it from an application

QNX's own `libvulkan.so.1` finds drivers only through a running Screen
server (`/dev/screen/.config`, from `vk-icds` in Screen's
`graphics.conf`); it ignores `VK_DRIVER_FILES`.  Without Screen, use the
Khronos Vulkan-Loader instead, which on QNX finds drivers the way it does
on Linux (`VK_DRIVER_FILES`, `$XDG_*`, `$HOME/.local/share/vulkan/icd.d`,
`/etc/vulkan/icd.d`).  It builds for QNX with
`make -C scripts/qnx/nto/x86_64` (or `aarch64`), once
`scripts/qnx/common.mk`'s list of sources matches what the loader's
`loader/CMakeLists.txt` builds (as of 1.4.367 it lists a file the loader
no longer has).

`vm/deploy-venus.sh` installs it (`VULKAN_LOADER=` the
`libvulkan.so` that build made) as `/data/mesa/lib/libvulkan.so.1`, and
the driver's manifest in `/etc/vulkan/icd.d`, so applications only need
`LD_LIBRARY_PATH=/data/mesa/lib` (or the loader copied to `/usr/lib`).
Rust's `ash::Entry::load()` and QNX's `vulkaninfo` work unchanged.

To do without a loader, `dlopen()` `libvulkan_virtio.so` and use its
`vk_icdGetInstanceProcAddr` (as `tests/vkload.h` does with `VKTEST_ICD`).

## Limitations

- No `VK_EXT_display_control` or `VK_EXT_display_surface_counter`.
- Screen buffers are imported as images (dedicated), not as buffers, and
  only in RGB formats (no YUV external formats).
- External memory is dma-bufs as devg-virtgpu's blob files
  (`VK_EXT_external_memory_dma_buf`), which other processes (or other
  drivers of devg-virtgpu) import; no external sync (QNX has no sync
  files).
- Tested on x86_64 (KVM) and aarch64 (TCG) guests on an x86_64 Linux host
  with 4 KiB pages.  Hosts with larger pages are handled (by
  devg-virtgpu, and by Venus making memories that can become blobs that
  large) but haven't been tried.
