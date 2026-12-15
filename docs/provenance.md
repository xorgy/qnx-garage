# What's new here, and what it builds on

Everything in this repository outside `annaiki/`, `maps/` and what the
table below names was written for it, starting on November 5, 2026.

| | what it is | new work |
|---|---|---|
| `drivers/`, `lib/`, `include/`, `tools/`, `tests/`, `vm/`, `scripts/` | QNX drivers, Screen modules, tools, tests, image and run scripts | all of it |
| `patches/qemu/` | [QEMU](https://gitlab.com/qemu-project/qemu) | a native Wayland UI, virtio-touchpad, EDIDs of the host's window, and fixes to virtio-gpu and virtio-input |
| `patches/mesa/` | [Mesa](https://gitlab.freedesktop.org/mesa/mesa) | a QNX backend for its Venus driver, and presentation to displays and Screen windows |
| `patches/vulkan-loader/` | [the Khronos Vulkan loader](https://github.com/KhronosGroup/Vulkan-Loader) | its QNX build, fixed |
| `annaiki/` | a map renderer and navigator by the same author, begun in October 2026 for Linux | its QNX port: `annaiki/qnx/`, `annaiki/crates/pager`, `annaiki/crates/tcache`, `annaiki/crates/viewer/src/qnx*.rs`, and the QNX changes in `annaiki/patches/`, copies of two released crates, libloading and memmap2 (its `README.md` says what was changed) |
| `maps/` | [OpenStreetMap](https://www.openstreetmap.org/copyright) data, processed | the data is OpenStreetMap contributors' |

The upstream projects are fetched from their own repositories, at the
revisions in `sources.list`; only the patches are here.  From the QNX SDP
come QNX itself, QNX Screen (the server, its client library and its Vulkan
loader) and `mkqnximage`; none of their files are in this repository.
