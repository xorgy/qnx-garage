#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Installs QNX Screen (from the SDP) with this project's display driver,
# allocator and blitter in a running guest (as vm/run-qemu.sh makes one,
# with devg-virtgpu and Venus deployed by vm/deploy-venus.sh), and
# (re)starts it.
#
#   vm/screen.sh [x86_64|aarch64] [BUILDDIR]
#
# Files go to ${QNX_SCREEN_DIR:-/data/screen}: Screen, its libraries and
# modules (from the SDP at $QNX_TARGET, which qnxsdp-env.sh sets), ours,
# and graphics.conf (vm/screen/graphics.conf, naming Venus in
# ${QNX_MESA_DIR:-/data/mesa}).  Screen logs to its slog2 buffer and to
# screen.log there.  QNX_SCREEN_ENV is more of its environment (as
# VIRTGPU_SCREEN_TRACE=1, to log what Screen asks of our modules).
# screen-wm then makes Screen follow the host window (screen-wm.log;
# QNX_SCREEN_WM=0 leaves it out, QNX_SCREEN_WM_OPTS are its options), and
# screen-input gives Screen the devices of devi-virtio-input (if it runs;
# QNX_SCREEN_INPUT=0 leaves it out), logging to screen-input.log.  The
# guest is reached as vm/deploy.sh does (QNX_SSH_PORT, QNX_SSH_KEY).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=${1:-x86_64}
case "$arch" in
  x86_64) strip=ntox86_64-strip default_port=2224 qarch=x86_64 ;;
  aarch64) strip=ntoaarch64-strip default_port=2225 qarch=aarch64le ;;
  *) echo "usage: $0 [x86_64|aarch64] [BUILDDIR]" >&2; exit 2 ;;
esac
build=${2:-$root/build-$arch}
dir=${QNX_SCREEN_DIR:-/data/screen}
mesa=${QNX_MESA_DIR:-/data/mesa}
port=${QNX_SSH_PORT:-$default_port}
command -v $strip >/dev/null && [ "${QNX_TARGET:-}" ] ||
  { echo "source qnxsdp-env.sh first" >&2; exit 2; }
target=$QNX_TARGET/$qarch

# (the guest's host key changes with each new image)
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
[ "${QNX_SSH_KEY:-}" ] && opts+=(-i "$QNX_SSH_KEY")
remote() { ssh "${opts[@]}" -p "$port" root@127.0.0.1 "$@"; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
# Screen and what it loads from the SDP.
cp "$target/sbin/screen" "$stage/"
for lib in usr/lib/libscreen.so.1 usr/lib/libWFD.so.1 usr/lib/libswblit.so lib/libscrmem.so.1 \
           lib/libmemobj.so.1 usr/lib/libswblit.so.1 lib/dll/screen-sw.so lib/dll/screen-stdbuf.so lib/dll/screen-debug.so \
           usr/lib/libvulkan.so.1; do
  [ -e "$target/$lib" ] && cp -L "$target/$lib" "$stage/"
done
# Ours.
for lib in libvirtgpu-screen.so libWFDvirtgpu.so screen-virtgpu.so; do
  $strip -o "$stage/$lib" "$build/$lib"
done
sed -e "s|/data/mesa/|$mesa/|g" -e "s|/data/screen/|$dir/|g" \
  "$root/vm/screen/graphics.conf" >"$stage/graphics.conf"
mkdir "$stage/keyboard"
cp "$target/../usr/share/keyboard/en_US_101.kbd" "$stage/keyboard/"
for t in screentest blittest screen-input screen-wm; do
  $strip -o "$stage/$t" "$build/$t"
done

remote "slay -f screen-wm screen-input screen >/dev/null 2>&1; mkdir -p $dir; true"
sleep 1
scp -q -r "${opts[@]}" -P "$port" "$stage"/* "root@127.0.0.1:$dir/"
remote "cd $dir; ${QNX_SCREEN_ENV:-} LD_LIBRARY_PATH=$dir:$mesa/lib VIRTGPU_SCREEN_VULKAN=$mesa/lib/libvulkan_virtio.so \
  ./screen -c $dir/graphics.conf >$dir/screen.log 2>&1 </dev/null & sleep 3; \
  if pidin -p screen >/dev/null 2>&1 && [ \$(pidin -p screen | wc -l) -gt 1 ]; then echo 'screen: running'; else echo 'screen: failed' >&2; fi; \
  cat $dir/screen.log; slog2info -b screen 2>/dev/null | tail -20"
# Screen following the host window.
if [ "${QNX_SCREEN_WM:-1}" != 0 ]; then
  remote "cd $dir; LD_LIBRARY_PATH=$dir ./screen-wm ${QNX_SCREEN_WM_OPTS:-} >$dir/screen-wm.log 2>&1 </dev/null & sleep 1; cat $dir/screen-wm.log"
fi
if [ "${QNX_SCREEN_INPUT:-1}" != 0 ]; then
  remote "cd $dir; if ls /dev/virtio-input0 >/dev/null 2>&1; then \
    LD_LIBRARY_PATH=$dir ./screen-input >$dir/screen-input.log 2>&1 </dev/null & sleep 1; \
    cat $dir/screen-input.log; fi"
fi
