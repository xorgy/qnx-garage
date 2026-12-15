#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Boots a QNX 8 image (from mkqnximage) in QEMU with the devices this
# repository's drivers serve: a virtio-gpu with 3D (Venus, for Vulkan),
# virtio input devices, and optionally a virtio-blk data disk.
#
#   QNX_VM=DIR vm/run-qemu.sh [x86_64|aarch64]
#
# Then vm/deploy.sh puts the drivers in the guest.
#
# The VM lives in $QNX_VM: the directory mkqnximage made the image in
# (output/ifs.bin and output/disk-qemu, which the guest writes to).  If
# QNX_BASE_VM is set and $QNX_VM has no image yet, the image is first
# copied there from $QNX_BASE_VM (a reflink where the filesystem allows),
# so that the original stays as it was.
#
# The guest's ssh is forwarded to 127.0.0.1:$QNX_SSH_PORT (default 2224
# for x86_64, 2225 for aarch64).  The console goes to $QNX_VM/console.log.
# Stop with
#   kill $(cat $QNX_VM/qemu.pid)
#
# x86_64 runs under KVM.  aarch64 is emulated (TCG) on the Arm "virt"
# machine; its image has no PCI server, which the drivers cope with (see
# lib/virtio/ecam.c).
#
# Rendering happens on the host's GPU through virglrenderer's Venus
# renderer.  The display is headless (egl-headless) by default; set
# QNX_DISPLAY to show the virtio-gpu scanout in a window: "wayland,gl=on"
# for QEMU's native Wayland UI (frames go to the compositor without
# copies, paced by when it presents them; see README.md for the QEMU that
# has it), or "gtk,gl=on".  QNX_FOREGROUND=1 keeps QEMU in the
# foreground, and QNX_QEMU_ARGS adds arguments.  QNX_HOSTMEM is the size
# of the host visible region for blobs (default 1G).
#
# Input goes to a virtio keyboard (saying what keys type in the host's
# layout, where QEMU can), tablet (an absolute pointer), multi-touch screen
# and touchpad, which devi-virtio-input serves in the guest (QNX_INPUT=0
# leaves them out).  QEMU's monitor listens on $QNX_VM/monitor.sock (e.g.
# for screendump), and QMP on $QNX_VM/qmp.sock (e.g. for input-send-event;
# see vm/qmp-input.py).
#
# QNX_DATA_DISK names a raw disk image to attach as a second disk, on
# virtio-blk (x86_64 only: the guest's devb-virtio needs a PCI server),
# e.g. a qnx6 filesystem for an application's data, for devb-virtio or
# devv-virtio-blk.
#
# QEMU (qemu-system-ARCH) comes from $QNX_QEMU_DIR if set, else from
# $PATH.  The QEMU described in README.md paces presentation to the host's
# display, describes that display to the guest, and tells it the host's
# page size; stock QEMU works, without those.
set -euo pipefail
arch=${1:-x86_64}
case "$arch" in
  x86_64) default_port=2224 ;;
  aarch64) default_port=2225 ;;
  *) echo "usage: QNX_VM=DIR $0 [x86_64|aarch64]" >&2; exit 2 ;;
esac
if [ -z "${QNX_VM:-}" ]; then
  echo "set QNX_VM to the VM's directory (where mkqnximage made output/)" >&2
  exit 2
fi
vm=$(cd "$QNX_VM" && pwd)
port=${QNX_SSH_PORT:-$default_port}
display=${QNX_DISPLAY:-egl-headless}
qemu_dir=${QNX_QEMU_DIR:-}

if [ ! -e "$vm/output/disk-qemu" ] && [ "${QNX_BASE_VM:-}" ]; then
  echo "copying the image from $QNX_BASE_VM to $vm"
  mkdir -p "$vm/output"
  cp --reflink=auto "$QNX_BASE_VM/output/ifs.bin" "$QNX_BASE_VM/output/disk-qemu" "$vm/output/"
fi
if [ ! -e "$vm/output/ifs.bin" ] || [ ! -e "$vm/output/disk-qemu" ]; then
  echo "$vm has no output/ifs.bin and output/disk-qemu (see README.md)" >&2
  exit 1
fi

# Venus needs blob resources and a host visible region to map them in.
gpu="virtio-gpu-gl-pci,blob=true,venus=true,hostmem=${QNX_HOSTMEM:-1G}"

cd "$vm"
case "$arch" in
  x86_64)
    qemu=${qemu_dir:+$qemu_dir/}qemu-system-x86_64
    args=(
      -enable-kvm -cpu host -smp 4 -m 2G
      # the virtio-gpu is the only display (QNX's console is serial)
      -vga none
      -kernel output/ifs.bin
      # the flat image itself: QEMU adds a line to a VMDK descriptor each
      # time it opens it, until the descriptor overflows and loses its disk
      -drive file=output/disk-qemu,format=raw,if=ide,id=drv0
      -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:$port-:22"
      -device virtio-net-pci,netdev=net0
      -object rng-random,filename=/dev/urandom,id=rng0 -device virtio-rng-pci,rng=rng0
    )
    ;;
  aarch64)
    qemu=${qemu_dir:+$qemu_dir/}qemu-system-aarch64
    # The virtio-mmio devices must stay in this order: QEMU hands out the
    # transports from the top down, and the image expects the disk in the
    # last one (smem=0xa003e00).
    args=(
      -machine virt -cpu cortex-a76 -smp 4 -m 2G
      -kernel output/ifs.bin
      -drive file=output/disk-qemu,format=raw,if=none,id=drv0 -device virtio-blk-device,drive=drv0
      -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:$port-:22"
      -device virtio-net-device,netdev=net0
      -object rng-random,filename=/dev/urandom,id=rng0 -device virtio-rng-device,rng=rng0
    )
    ;;
esac
args+=(-device "$gpu" -display "$display" -serial file:console.log)
args+=(-monitor "unix:$vm/monitor.sock,server,nowait"
       -qmp "unix:$vm/qmp.sock,server,nowait")
if [ "${QNX_DATA_DISK:-}" ] && [ "$arch" = x86_64 ]; then
  # on an I/O thread of its own (not QEMU's main loop, which the display
  # keeps busy), through io_uring
  args+=(-object iothread,id=dataio
         -drive "file=$QNX_DATA_DISK,if=none,id=data,format=raw,aio=io_uring"
         -device virtio-blk-pci,drive=data,iothread=dataio)
fi
if [ "${QNX_INPUT:-1}" != 0 ]; then
  # The keyboard says what keys type in the host's layout, and its lock
  # state, where QEMU can (keysyms=on): screen-input gives Screen those.
  keyboard=virtio-keyboard-pci
  if "$qemu" -device virtio-keyboard-pci,help 2>/dev/null | grep -q 'keysyms='; then
    keyboard+=,keysyms=on
  fi
  args+=(-device "$keyboard" -device virtio-tablet-pci
         -device virtio-multitouch-pci)
  # The host touchpad's gestures (two-finger scrolls, pinches), where
  # QEMU has a virtio-touchpad.
  if "$qemu" -device help 2>/dev/null | grep -q '"virtio-touchpad-pci"'; then
    args+=(-device virtio-touchpad-pci)
  fi
fi
# more arguments for QEMU, e.g. "-trace wayland_*"
read -r -a extra <<<"${QNX_QEMU_ARGS:-}" || true
args+=("${extra[@]}" -pidfile qemu.pid)

if [ "${QNX_FOREGROUND:-}" ]; then
  exec "$qemu" "${args[@]}"
fi
exec "$qemu" "${args[@]}" -daemonize
