#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/build-host.sh [CONFIGURE OPTIONS]
#
# Fetches QEMU and builds it with this project's patches, in work/qemu, with
# what the guest needs: OpenGL and virglrenderer (for Venus), the Wayland UI,
# user networking and io_uring.  The system's virglrenderer must have Venus
# (its meson option venus=true, as distributions' packages since 1.0 mostly do).
source "$(dirname "$0")/common.sh"
case "${1:-}" in -h|--help) usage; exit ;; esac
need git ninja pkg-config python3 cc
missing=()
for p in glib-2.0 pixman-1 epoxy gbm virglrenderer wayland-client wayland-protocols xkbcommon slirp liburing; do
  pkg-config --exists "$p" || missing+=("$p")
done
[ ${#missing[@]} = 0 ] || die "development files not found: ${missing[*]}"

"$root/scripts/fetch.sh" qemu
targets=x86_64-softmmu
[ "$arch" = aarch64 ] && targets+=,aarch64-softmmu
mkdir -p "$work/qemu"
cd "$work/qemu"
options="--target-list=$targets $*"
if [ "$(cat garage-options 2>/dev/null)" != "$options" ]; then
  say "configuring QEMU"
  "$work/src/qemu/configure" --target-list="$targets" --enable-kvm \
    --enable-opengl --enable-virglrenderer --enable-slirp --enable-linux-io-uring \
    --disable-docs --disable-werror "$@"
  echo "$options" >garage-options
fi
say "building QEMU"
ninja -j "$jobs"
./qemu-system-x86_64 -display help | grep -qx wayland ||
  die "QEMU built without its Wayland UI: see $work/qemu/meson-logs/meson-log.txt"
say "QEMU is $work/qemu/qemu-system-$arch"
