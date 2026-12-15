# Building and running by hand

`README.md` has the short way (`scripts/`).  This is what those scripts do,
for working on one part at a time.

## The drivers alone

Source the SDP's environment, tell meson where its target directory is
(a cross file of one constant, ahead of the architecture's), and build:

```sh
source SDP/qnxsdp-env.sh
printf "[constants]\nqnx_target = '%s'\n" "$QNX_TARGET" > sdp.ini
meson setup build-x86_64 --cross-file sdp.ini --cross-file cross/x86_64-qnx800.ini
ninja -C build-x86_64
```

(`cross/aarch64-qnx800.ini` for aarch64.)  Mesa's Venus driver builds with
the same cross files (`docs/venus.md`).

## Replacing parts of a running guest

With the guest up (`scripts/run.sh`), these rebuild and replace without
making the image again:

```sh
export QNX_SSH_KEY=$PWD/work/id_ed25519
scripts/build-guest.sh drivers && vm/deploy.sh   # drivers, tools and tests
scripts/build-guest.sh mesa && vm/deploy-venus.sh
vm/screen.sh                                     # Screen and its modules
scripts/build-guest.sh annaiki && vm/deploy-annaiki.sh   # (docs/annaiki.md)
scripts/run.sh ssh /data/garage/services.sh start app
```

`vm/guest/services.sh` (in the guest, `/data/garage/services.sh`) starts and
stops each service; the image runs it as it boots.

## Settings

The scripts take these from the environment:

| | for | default |
|---|---|---|
| `GARAGE_WORK` | everything fetched and built (some 6 GB) | `work/` |
| `GARAGE_ARCH` | the guest's architecture, `x86_64` or `aarch64` (`vm/*.sh` take it as their first argument) | `x86_64` |
| `GARAGE_JOBS` | parallel compile jobs | all CPUs |
| `GARAGE_SSH_KEY` | the key for the guest's root | `work/id_ed25519`, made if need be |
| `GARAGE_MIRROR_QEMU`, `_MESA`, ... | a local clone to fetch from | `sources.list`'s URL |
| `ANNAIKI_ARGS` | annaiki's options on the image | `--scale 1.5` |
| `QNX_VM` | the VM's directory (`vm/run-qemu.sh`, `vm/qmp-input.py`) | `scripts/run.sh` sets it |
| `QNX_QEMU_DIR` | where `qemu-system-ARCH` is | `work/qemu` from `scripts/run.sh`, else `$PATH` |
| `QNX_DISPLAY` | QEMU's `-display` | `wayland,gl=on` in a window, else `egl-headless` |
| `QNX_SSH_PORT` | the host port forwarded to the guest's ssh | 2224 (x86_64), 2225 (aarch64) |
| `QNX_SSH_KEY` | the ssh key `vm/*.sh` use | ssh's own |

The scripts' header comments have the rest (`QNX_DATA_DISK`, `QNX_INPUT`,
`QNX_QEMU_ARGS`, `DEVG_VIRTGPU_OPTS`, ...).

## Stock QEMU

The guest side also runs on an unmodified QEMU 9.2 or newer built with
OpenGL and virglrenderer (`QNX_QEMU_DIR=/usr/bin QNX_DISPLAY=gtk,gl=on
scripts/run.sh`), without what the patches add: frames paced by the host's
display, zero copies to the compositor, EDIDs that describe the window,
the touchpad, and the host's page size.  GTK 3 also paces its drawing by
itself, falling back to 60 Hz when the compositor refreshes variably.

## Without a window

`vm/qmp-input.py` drags, taps, pinches, scrolls and types through QMP
(positions are in the display's size, `-g`):

```sh
QNX_VM=work/vm-x86_64 vm/qmp-input.py -g 1920x1080 tap 300 64 sleep 500 type lansing
```

## aarch64

`GARAGE_ARCH=aarch64` builds and runs the drivers, Venus and Screen on
QEMU's `virt` machine.  On an x86 host it's emulated (TCG), and slow;
annaiki is x86_64 only.  `GARAGE_ARCH=aarch64 scripts/check.sh` passes there
too, in a minute or so.
