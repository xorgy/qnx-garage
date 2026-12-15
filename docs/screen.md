# QNX Screen on devg-virtgpu

Screen is QNX's window system: it composites windows, or hands a window's
buffer straight to a display pipeline when it covers it ("bypass"), and
it's what QNX's own `libvulkan.so.1` finds Vulkan drivers through
(`vk-icds` in `graphics.conf`).  The aim is Screen on devg-virtgpu's
displays without losing what the direct path (Mesa's `VK_KHR_display` WSI
on devg-virtgpu) has: frames rendered on the host GPU straight into the
buffers the host's compositor scans out, paced by the host's display.

`drivers/screen/` has Screen's modules for devg-virtgpu; `vm/screen.sh`
installs Screen (from the SDP) with them and `vm/screen/graphics.conf` in a
guest, and starts it.  `tools/screentest.c` is a Screen client that draws
with the CPU and reports what Screen gives it.

## What Screen asks for

(From the SDP's documentation and the Screen DDK's headers, and, where
QNX documents nothing, from how Screen behaves: see the notes at the
end.)

- **A display driver**: a library implementing OpenWF Display
  (`WF/wfd.h`, `WF/wfdext.h`), named by `wfd-dlls` in `graphics.conf` and
  loaded into Screen by `libWFD.so`.  Ports are displays, pipelines are
  planes; Screen binds a source (made from one of its images,
  `wfdCreateSourceFromImage(struct win_image *)`) to a pipeline, commits,
  and waits for vsync with `wfdWaitForVSyncQNX`.
- **An allocation module** (`alloc-config`: `screen-<name>.so`, exporting
  `create_scrmem`): it makes Screen's buffers, as a `win_image_t` and the
  memory object (`libmemobj`) Screen shares with clients.
- **A blit module** for composition (`blit-config`, and `usage` of the
  framebuffer class: `screen-<name>.so`, exporting
  `win_blit_module_getfuncs`; the SDP has a CPU one, `screen-sw.so`, and a
  GLES2 one).
- For Vulkan, a driver that implements `VK_QNX_screen_surface` (QNX
  documents no contract for it) and, for apps that share Screen buffers
  with Vulkan, `VK_QNX_external_memory_screen_buffer`.

## The pieces

1. **Shared blobs (devg-virtgpu).**  A blob belongs to the context (open)
   that made it; Screen and its clients are different processes.
   `DCMD_VIRTGPU_EXPORT` gives a blob's token (64 bits, unguessable),
   `DCMD_VIRTGPU_IMPORT` makes the blob of a token a handle of the
   importing context (attaching the resource to its virtio-gpu context,
   as Linux's PRIME import does).
2. **A blob's file.**  An open of devg-virtgpu bound to a token
   (`DCMD_VIRTGPU_BIND`) is the blob's file, as a dma-buf is on Linux: it
   keeps the blob, and tells whoever has it the token
   (`DCMD_VIRTGPU_BOUND`).  A Screen buffer's `dvaddr` is its file, with
   `WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD`: Screen gives each client a file
   descriptor of its own for it (`dupfd`), in the `dvaddr` of the client's
   `SCREEN_PROPERTY_NATIVE_IMAGE`.  So a client that has a buffer can
   import its blob, and no one else can.
3. **Screen's buffers are Venus memory** (`libvirtgpu-screen.so`, shared by
   the two modules).  devg-virtgpu's blobs are host 3D memory, which only a
   Venus context makes, so the allocator makes exportable Vulkan images
   through Mesa's Venus driver (`dlopen`ed), and shares their memory as
   dma-bufs (`vkGetMemoryFdKHR`), which on QNX Venus makes blobs' files.
   Buffers the CPU uses are linear, in host-cached memory; those only the
   GPU and display use are in the GPU's memory, in the best layout the host
   scans out (a DRM format modifier), when Screen composites with our
   blitter (below).  With `screen-sw.so` instead, they're linear and
   host-cached too, as it reads them as the CPU does (unless
   `VIRTGPU_SCREEN_TILED=1` is in Screen's environment, for setups where
   windows always cover the display).  Screen maps each through its own
   blob of it.
4. **The allocation module** (`screen-virtgpu.so`, `alloc-config =
   virtgpu`) wraps a buffer's shared memory in a memory object and gives
   Screen the image: strides, physical address (the device's region is
   physically contiguous), the modifier, the file in `dvaddr`.
5. **The display driver** (`libWFDvirtgpu.so`) imports a source's blob into
   its context once (by the token in the image's reserved words, or else
   its file), and flips it on commit, returning once the host shows it
   (devg-virtgpu's flip wait, which QEMU's Wayland UI ties to the host
   compositor's presentation and release of the frame before): that is
   vsync, and when what the commit replaced is out of use.  Ports have the
   host's modes and EDID; the driver tells Screen
   (`WFD_EVENT_PORT_ATTACH_DETACH`) when a display comes or goes, not when
   the host's window changes size (see resizing, below).  A flip is of a
   rectangle of the buffer (`DCMD_VIRTGPU_FLIP_RECT`): what Screen shows,
   at most the host's window's size.
6. **Vulkan on Screen windows** (Mesa's `wsi_common_qnx_screen.c`; see
   `docs/venus.md`): `VK_QNX_screen_surface`'s swapchain takes the
   window's buffers (`SCREEN_USAGE_VULKAN | SCREEN_USAGE_DISPLAY`),
   imports each by its file as a dma-buf, and posts them
   (`SCREEN_DONT_BLOCK`) from a thread that waits for their rendering,
   taking them back from another (`screen_dequeue_window_render_buffer()`).
   QNX's own `libvulkan.so.1` finds Venus through `vk-icds` in
   `graphics.conf`, so the SDP's `vkcube` and `vulkaninfo` run as they are.
   `VK_QNX_external_memory_screen_buffer` (Mesa's
   `vn_qnx_screen_buffer.c`) imports any Screen buffer of ours the same
   way, as an image in the buffer's layout.
7. **Composition on the GPU** (`blit-config = virtgpu`: the blitter is in
   `screen-virtgpu.so` too, `blit.c`).  A fill or blit is a quad drawn into
   the destination buffer with the allocator's Vulkan device (dynamic
   rendering, `shaders/blit.*`): every transparency mode, scaling,
   rotation, flips and mirroring, global alpha.  Screen's flushes submit
   what it queued, its finishes wait for it; a batch acquires each buffer
   it uses from the foreign queue (clients' devices, the display) and
   releases it there.  Buffers that aren't the allocator's go to
   `screen-sw.so`, once what's queued is done.  `blittest` checks it
   outside Screen.
8. **Input** (`screen-input`, `drivers/screen/input*.c`, which
   `vm/screen.sh` starts after Screen): an input provider
   (`SCREEN_INPUT_PROVIDER_CONTEXT`, `screen_inject_event()`) for
   devi-virtio-input's devices.  Keyboards give keyboard events with USB
   scan codes, caps, symbols and modifiers, repeated while held (`-r
   DELAY,RATE`): in the host's layout, with the host's locks, where QEMU's
   virtio-keyboard gives them (`keysyms=on`), else a US one's; tablets and mice pointer events (position on the first
   display, buttons, wheels); touch screens multitouch events; touchpads'
   two fingers scroll, and pinch to zoom (Ctrl and the wheel).  Screen runs with `input = none` (no io-hid) and
   the SDP's `en_US_101` keymap.  It can start before Screen and
   devi-virtio-input, as services do at boot: it waits for each (60 s;
   `-w SECONDS`, 0 for as long as it takes), logging that it does.  It lets
   go of the keys, buttons and contacts of a device that goes away, takes
   devices as they come, and gives them to the next Screen when Screen
   restarts (looking every 2 s).

9. **Resizing** (`screen-wm`, `drivers/screen/wm.c`, which `vm/screen.sh`
   starts with Screen).  Screen keeps its display's size, and its
   framebuffers', as they were when it started, whatever mode it's set
   to (a smaller mode shows the middle of the display, cropped), and
   switching modes or attaching the display again stalls it for 0.1 s.
   So Screen's mode stays as it is: the display driver shows the top left
   of the display, of the host window's size, and `screen-wm`, a window
   manager context that waits on devg-virtgpu's displays itself
   (`DCMD_VIRTGPU_WAIT_DISPLAY`), resizes the windows that covered what
   was shown to cover what is (and windows made of the display's size,
   when they're made).  Their swapchains report `VK_SUBOPTIMAL_KHR`, and
   applications make new ones of the window's size, which Screen
   composites until then.  A display follows the host's window once the
   windows covering it have buffers of the last size and had a frame's
   time to show them (or after 0.1 s), to the latest size, as a Wayland
   compositor waits for acks: during a drag the host's window changes
   size far faster than applications make swapchains, and each change
   before one has shown a frame has it start again (it would show
   nothing until the drag ended).  Mesa's swapchains replace a window's
   buffers rather than destroying them first, so that Screen shows the
   last frame until the new swapchain posts.  `screen-wm -z MS` (sizes of
   all sorts every MS ms) and `vkdisplay -s -z FRAMES` (`tests/`) test
   this without a host window.  Like `screen-input`, it waits for Screen
   at first and when Screen restarts (60 s; `-w SECONDS`).

   Screen's display is the largest the host's window can become, so
   that it never has to be scaled up: QEMU's Wayland UI lists in the
   display's EDID a mode of the box covering each of the host's monitors
   as it is oriented (2560x2560 for a landscape and a portrait
   2560x1440), and the display driver starts Screen in the largest mode
   the display takes.  The window takes the top left of it.  Screen
   bypasses composition only for a window covering its display's
   viewport, all of the display unless set, so `screen-wm` sets the
   viewport to the window's part once one window alone covers that with
   buffers of that size, 50 ms later (Screen decides whether to compose
   when the viewport is set, by the window as it is then, and hears of
   nothing later that would make it decide again, so it is set again at
   200 ms), and to all of the display as soon as Screen would compose:
   Screen maps the viewport onto the whole mode, scaling what it composes
   to fit it, and the host takes a new size of its window with the first
   frame of that size.  The display driver flips Screen's source, clamped
   to the host's window from the top left (what Screen composes 1:1, or a
   window's buffer as it is).  It also says it scales (the host does):
   Screen maps the viewport onto the mode, so a bypassed window is scaled
   as far as Screen knows.

## Performance

A full-screen window with `SCREEN_USAGE_DISPLAY` is shown as it is: Screen
binds its buffers to the display's pipeline (bypass), and the driver flips
them, with nothing copied in the guest or on the host.  `/dev/screen/0/dpy-1`
says whether Screen bypasses composition, and if not, why.

| | direct (`VK_KHR_display`) | Screen, bypass |
|---|---|---|
| rendering | Venus, into a scanout blob | Venus (or the CPU), into the window buffer (a scanout blob) |
| to the display | flip (devctl) | `screen_post_window` to Screen, then its driver's flip |
| on the host | the compositor scans the dma-buf out | the same |
| pacing | the flip's draw (host presentation) | the same, through Screen's commit |

Measured at 1280x800 on an x86_64 guest and a 60 Hz host display
(`vkdisplay`, which renders with Venus and times frames with
`VK_KHR_present_wait`; `screentest`, which draws with the CPU):

| | frames a second | interval spread | Screen's CPU a frame |
|---|---|---|---|
| Vulkan, `VK_KHR_display` (no Screen) | 62.36 | 0.34 ms | |
| Vulkan, Screen window, bypass | 62.38 | 0.39 ms | 0.11 ms |
| Vulkan (`vkcube`), 800x600 window, composited | 62 | | 0.26 ms |
| CPU (`screentest`), bypass | 62.4 | | |
| CPU (`screentest -c`), composited | 62.5 | | |

Composited, with each blitter (`vkcube`, 600 frames, both at 60 a second):

| Screen's CPU a frame | GPU (`virtgpu`) | CPU (`sw`) |
|---|---|---|
| 800x600 window | 0.23 ms | 0.26 ms |
| 1280x799 window | 0.21 ms | 0.31 ms |

Resizing (`vkdisplay -s` in a window of QEMU's Wayland UI, its
`wayland_resized` trace: from the host compositor's configure to the
guest's first frame of that size): about 1.5 ms for one resize; a drag of
60 sizes, 16 ms apart, at most 3.6 ms each, the application making a new
swapchain (4–5 ms) for 48 of them.

The CPU blitter is quick here because the buffers it reads are
host-cached; the GPU blitter's gain is mostly that windows' buffers can be
the GPU's memory, in its layout, and that blending and scaling cost Screen
nothing more.

## Notes

What Screen expects of the modules, as it behaves (QNX documents no
allocator or WFD driver contract):

- The allocator leaves `WIN_IMAGE_FLAG_SCRMEM` out of the images it makes:
  Screen sets it, and refuses a buffer that has it already (with
  `ENOTSUP` to the client's `screen_create_window_buffers`).  Screen's own
  allocator (`screen-stdbuf.so`) also leaves `fd` -1 and `vaddr` NULL;
  Screen uses the memory object.
- `cvaddr` and `dvaddr` reach clients only as file descriptors
  (`WIN_IMAGE_SHARE_FLAG_DVADDR_AS_FD`: the client's in `dvaddr`, despite
  what `iomsg.h` says of `cvaddr`); otherwise clients see 0.  The reserved
  words of a `win_image_t` don't reach them.
- `memobj_map()` into another process fails (`ENOTSUP`) for every memory
  object; Screen shares buffers with clients by file descriptor
  (`dupfd`), and clients map them with `mmap_handle`.
- Mappings must be cached as the host's are (`virtio_gpu_resp_map_info`):
  the host maps device-local and some system memory write-combined, and
  its GPU doesn't snoop that, so the CPU's writes through a cached guest
  mapping reach the display late, as torn frames.  The allocator puts
  buffers the CPU uses in host-cached memory, and marks others
  `WIN_IMAGE_FLAG_PROT_NOCACHE` (with a write-combining memory object) so
  that Screen and its clients map them write-combined.
- Screen paces a window by when it gives buffers back: at swap interval
  1, the image a post replaces comes back once the new one is shown, also
  for posts with `SCREEN_DONT_BLOCK` and for composited windows.  At
  interval 0 it gives back the image it shows as soon as another is posted,
  while the display may still read it; Mesa's WSI uses interval 1 for
  mailbox too, keeping one image at most waiting in Screen.
- Screen commits windows of swap interval 0 with
  `WFD_TRANSITION_IMMEDIATE`, and reuses whatever a commit replaced once
  it returns: the driver waits for every flip it commits.
- Compositors may hold a window's commits back while it has yet to take
  the size they asked for (showing a snapshot), so a frame of the old
  size waits to be presented, and the guest can't flip its frame of the
  new size until it has been.  QEMU's Wayland UI gives the guest that
  frame back at the configure, and paces frames of the old size by time
  until the guest follows; without that, each resize waits for QEMU's
  100 ms draw fence timeout.
- A window manager (`SCREEN_WINDOW_MANAGER_CONTEXT`) controls windows'
  size and position: an application's setting them does nothing while
  one runs (Screen's documentation says so).
- `screen_create_window_buffers()` on a window that has buffers replaces
  them, and Screen shows the frame it had until the window posts again;
  `screen_destroy_window_buffers()` first shows a frame without the
  window.  A dequeue waiting meanwhile ends (`ENOENT`) at that post, and
  takes none of the new buffers.  Replaced by buffers of the same size,
  format and count, a window keeps the ones it has.
- Screen loads its blit module the first time it composites, after
  buffers for an application covering the display are made: the
  allocator reads `blit-config` from Screen's configuration (`screen -c`,
  through `/proc/self/cmdline`) to know that our blitter will composite,
  and so that buffers only the GPU and display use can be tiled.  Hosts
  may show linear buffers worse (missing refreshes, or compositing them
  when the cursor is over the window).
- The host scans out a different set of layouts as its compositor likes
  (a compositor's dma-buf feedback can change during a drag), so the
  allocator makes all of a window's buffers in the first one's layout:
  a swapchain's images must all be of one layout, and applications
  such as `vkcube` don't check.
- Screen keeps the display's size (`SCREEN_PROPERTY_SIZE`) and its
  framebuffers' as they were when it started; `wfdSetPortMode` to a
  smaller mode shows the middle of the display (cropped), not a smaller
  display, after a 95 ms stall, as does a detach and attach (91 ms).
  Its size property doesn't change that; its viewport
  (`SCREEN_PROPERTY_VIEWPORT_POSITION`/`_SIZE`, set from a display
  manager context) is mapped onto the whole mode, what Screen composes
  scaled to fit, and is what a window must cover to be shown as it is.
- Screen refuses (`EINVAL`) touch events that name an input device made
  with `screen_create_device_type(SCREEN_EVENT_MTOUCH_TOUCH)`; without one
  they go through.  Keyboard devices want a keymap (`keymap` in
  `graphics.conf`), else Screen logs that it has none for each new one.
- Screen loses the first event it's given of each input device, so
  `screen-input` first gives it one that means nothing.
- Screen's fill rectangles end just outside, at the bottom right (as
  exclusive bounds), whatever `blit.h` says of `win_rect`.
- Through Venus, RADV reads a vertex shader's push constant array
  indexed with `gl_VertexIndex` as its first element at every vertex; the
  blit shader uses constant indices.
- `screen-sw.so` needs `libswblit.so` (the unversioned name).  Screen
  loads modules from `LD_LIBRARY_PATH`; with `screen-debug.so` there, it
  serves its state in `/dev/screen`.
- `VIRTGPU_SCREEN_TRACE=1` in Screen's environment logs what Screen asks
  of the modules (`SCREEN_ENV=VIRTGPU_SCREEN_TRACE=1 vm/screen.sh`;
  2 for every call); `VIRTGPU_SCREEN_STATS=1`, how long its flips take,
  every 300.  Tracing slows Screen enough to change its timing.
  `screen -vv` logs clients' requests and Screen's blits to slog2.
- The modules load Venus from `VIRTGPU_SCREEN_VULKAN` (default
  `libvulkan_virtio.so`, on the library path), and use
  `VIRTGPU_SCREEN_DEVICE` (default `/dev/virtgpu0`).  Screen can start
  before devg-virtgpu: the first use of the device waits up to 10 s for it.
- What goes wrong at each buffer or frame is logged the 1st, 2nd, 4th,
  8th... time, with the count.  A batch of the blitter's that the GPU
  hasn't done in 15 s is given up: Screen goes on, without composition on
  the GPU while it hangs, and what the batch uses stays allocated.
