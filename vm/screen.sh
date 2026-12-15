#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Installs QNX Screen (from the SDP) with this project's display driver,
# allocator and blitter in a running guest (as vm/run-qemu.sh makes one,
# with devg-virtgpu and Venus deployed by vm/deploy-venus.sh), in
# /data/screen, and (re)starts it with screen-wm, which makes it follow the
# host window, and screen-input, which gives it devi-virtio-input's devices.
#
#   vm/screen.sh [x86_64|aarch64] [BUILDDIR]
#
# Screen logs to its slog2 buffer, and all three to /data/garage/log.
# SCREEN_ENV is more of Screen's environment (as VIRTGPU_SCREEN_TRACE=1, to
# log what it asks of our modules), SCREEN_WM_OPTS are screen-wm's options.
# The guest is reached as vm/guest.sh says (QNX_SSH_PORT, QNX_SSH_KEY).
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
stage_screen "$stage" "$build"
guest "/data/garage/services.sh stop app screen"
guest_copy "$stage" /data/screen
guest "SCREEN_ENV='${SCREEN_ENV:-}' SCREEN_WM_OPTS='${SCREEN_WM_OPTS:-}' /data/garage/services.sh start screen; \
  sleep 1; cd /data/garage/log && cat screen.log screen-wm.log screen-input.log; slog2info -b screen 2>/dev/null | tail -20"
