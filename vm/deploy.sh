#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Copies the drivers, tools and tests to a running QNX guest (as
# vm/run-qemu.sh makes one) and (re)starts devg-virtgpu and
# devi-virtio-input there.
#
#   vm/deploy.sh [x86_64|aarch64] [BUILDDIR]
#
# BUILDDIR is the meson build directory (default build-ARCH; see
# README.md).  The guest is reached with ssh as root on
# 127.0.0.1:$QNX_SSH_PORT (default 2224 for x86_64, 2225 for aarch64),
# with the key in $QNX_SSH_KEY if set (else ssh's own).  Files go to
# ${QNX_GARAGE_DIR:-/data/garage}/bin on the guest.  DEVG_VIRTGPU_OPTS
# adds options for devg-virtgpu.  devv-virtio-blk isn't started: it takes
# a virtio-blk device devb-virtio would otherwise (see README.md).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=${1:-x86_64}
case "$arch" in
  x86_64) strip=ntox86_64-strip default_port=2224 ;;
  aarch64) strip=ntoaarch64-strip default_port=2225 ;;
  *) echo "usage: $0 [x86_64|aarch64] [BUILDDIR]" >&2; exit 2 ;;
esac
build=${2:-$root/build-$arch}
dir=${QNX_GARAGE_DIR:-/data/garage}
port=${QNX_SSH_PORT:-$default_port}
command -v $strip >/dev/null || { echo "source qnxsdp-env.sh first" >&2; exit 2; }

# (the guest's host key changes with each new image)
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
[ "${QNX_SSH_KEY:-}" ] && opts+=(-i "$QNX_SSH_KEY")
remote() { ssh "${opts[@]}" -p "$port" root@127.0.0.1 "$@"; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/bin"
for t in devg-virtgpu devi-virtio-input devv-virtio-blk displayinfo readbench mapbench qsample \
         blobshare screentest vksmoke vktriangle vkdisplay vkscreenbuf; do
  $strip -o "$stage/bin/$t" "$build/$t"
done

# A running executable can't be replaced on QNX.
remote "slay -f screen devg-virtgpu devi-virtio-input >/dev/null 2>&1; mkdir -p $dir; true"
sleep 1
scp -q -r "${opts[@]}" -P "$port" "$stage/bin" "root@127.0.0.1:$dir/"
remote "$dir/bin/devg-virtgpu -d -v ${DEVG_VIRTGPU_OPTS:-} >$dir/devg-virtgpu.log 2>&1 </dev/null; status=\$?; sleep 1; cat $dir/devg-virtgpu.log; exit \$status" \
  || { echo "devg-virtgpu failed to start" >&2; exit 1; }
# It exits at once if the guest has no virtio-input devices.
remote "$dir/bin/devi-virtio-input -d -v >$dir/devi-virtio-input.log 2>&1 </dev/null; sleep 1; cat $dir/devi-virtio-input.log" || true
echo "deployed to $dir/bin"
