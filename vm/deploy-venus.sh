#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Copies a QNX build of Mesa's Venus driver, and optionally the Khronos
# Vulkan loader, to a running QNX guest (as vm/run-qemu.sh makes one), in
# /data/mesa, then deploys this project's drivers with vm/deploy.sh.
#
#   vm/deploy-venus.sh [x86_64|aarch64] [MESA_BUILDDIR] [BUILDDIR]
#
# MESA_BUILDDIR is Mesa's meson build directory for the guest's architecture
# (default work/mesa-ARCH; see docs/venus.md); BUILDDIR is this project's.
# $VULKAN_LOADER, if set, is the Khronos loader's source tree built for QNX,
# or its libvulkan.so; without it, the tests can load the driver directly
# (VKTEST_ICD, tests/vkload.h).  The guest is reached as vm/guest.sh says.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=${1:-x86_64}
case "$arch" in
  x86_64|aarch64) ;;
  *) echo "usage: $0 [x86_64|aarch64] [MESA_BUILDDIR] [BUILDDIR]" >&2; exit 2 ;;
esac
mesa=${2:-${GARAGE_WORK:-$root/work}/mesa-$arch}
[ "${QNX_TARGET:-}" ] || { echo "source qnxsdp-env.sh first" >&2; exit 2; }
source "$root/vm/stage.sh"
source "$root/vm/guest.sh"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
stage_mesa "$stage" "$mesa" "${VULKAN_LOADER:-}"
# A library in use can't be replaced on QNX: Screen and annaiki load the driver.
guest "sh -s stop app screen" <"$root/vm/guest/services.sh"
guest_copy "$stage" /data/mesa
"$root/vm/deploy.sh" "$arch" ${3:+"$3"}
echo "Venus deployed to /data/mesa; try: LD_LIBRARY_PATH=/data/mesa/lib /data/garage/bin/vktriangle"
