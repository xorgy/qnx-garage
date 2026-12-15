# Patches

Series for the projects in `sources.list`, as `git format-patch` writes
them; `scripts/fetch.sh` applies them with `git am`.  Each patch says what it
does and why.  They carry the license of the project, and of each file,
they change:

| | series | license |
|---|---|---|
| `qemu/` | `ui/wayland`: a native Wayland display; virtio-gpu: presentation fences, EDIDs of the host's window, blob alignment, and fixes to fences and resets; virtio-input: a touchpad, keysyms and lock state; tests | GPL-2.0-or-later, and as each file says |
| `mesa/` | Venus on devg-virtgpu; `VK_KHR_display`, `VK_QNX_screen_surface` and `VK_QNX_external_memory_screen_buffer` on QNX | MIT |
| `vulkan-loader/` | the QNX build's list of sources | Apache-2.0 |

`vulkan-headers` in `sources.list` is the loader's own dependency, unchanged.
