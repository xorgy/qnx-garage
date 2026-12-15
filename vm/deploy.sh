#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Copies this project's drivers, tools and tests to a running QNX guest (as
# vm/run-qemu.sh makes one), in /data/garage, and (re)starts devg-virtgpu
# and devi-virtio-input there.
#
#   vm/deploy.sh [x86_64|aarch64] [BUILDDIR]
#
# BUILDDIR is the meson build directory (default work/build-ARCH, where
# scripts/build-guest.sh builds).  The guest is reached as vm/guest.sh says
# (QNX_SSH_PORT, QNX_SSH_KEY).  DEVG_VIRTGPU_OPTS adds options for
# devg-virtgpu.  What ran on them (Screen, annaiki) is stopped: start it
# again with vm/screen.sh, or /data/garage/services.sh in the guest.
# devv-virtio-blk isn't started: it takes a virtio-blk device devb-virtio
# would otherwise (see README.md).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=${1:-x86_64}
case "$arch" in
  x86_64|aarch64) ;;
  *) echo "usage: $0 [x86_64|aarch64] [BUILDDIR]" >&2; exit 2 ;;
esac
build=${2:-${GARAGE_WORK:-$root/work}/build-$arch}
[ "${QNX_TARGET:-}" ] || { echo "source qnxsdp-env.sh first" >&2; exit 2; }
source "$root/vm/stage.sh"
source "$root/vm/guest.sh"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
stage_garage "$stage" "$build"
# (by the script just staged: the guest may not have one yet)
guest "sh -s stop" <"$root/vm/guest/services.sh"
guest_copy "$stage" /data/garage
guest "DEVG_VIRTGPU_OPTS='${DEVG_VIRTGPU_OPTS:-}' /data/garage/services.sh start gpu && cat /data/garage/log/devg-virtgpu.log"
# It exits at once if the guest has no virtio-input devices.
guest "/data/garage/services.sh start input; cat /data/garage/log/devi-virtio-input.log" || true
echo "deployed to /data/garage"
