#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Copies a QNX build of Mesa's Venus driver, and optionally the Khronos
# Vulkan loader, to a running QNX guest (as vm/run-qemu.sh makes one),
# then deploys this project's drivers, tools and tests with vm/deploy.sh.
#
#   vm/deploy-venus.sh [x86_64|aarch64] MESA_BUILDDIR [BUILDDIR]
#
# MESA_BUILDDIR (or $MESA_BUILD) is Mesa's meson build directory for the
# guest's architecture (see docs/venus.md); BUILDDIR is this project's
# (default build-ARCH).  $VULKAN_LOADER, if set, is a QNX build of the
# Khronos loader's libvulkan.so (Vulkan-Loader's
# scripts/qnx/nto/ARCH/so*/libvulkan.so), installed as libvulkan.so.1 with
# the driver's manifest in /etc/vulkan/icd.d, where it looks; without it,
# the tests can load the driver directly (VKTEST_ICD, tests/vkload.h).
# Files go to ${QNX_MESA_DIR:-/data/mesa} on the guest:
#
#   lib/libvulkan_virtio.so, icd.d/virtio_icd.json, lib/libvulkan.so.1
#
# The guest is reached as vm/deploy.sh does (QNX_SSH_PORT, QNX_SSH_KEY).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=${1:-x86_64}
case "$arch" in
  x86_64) strip=ntox86_64-strip default_port=2224 ;;
  aarch64) strip=ntoaarch64-strip default_port=2225 ;;
  *) echo "usage: $0 [x86_64|aarch64] MESA_BUILDDIR [BUILDDIR]" >&2; exit 2 ;;
esac
mesa=${2:-${MESA_BUILD:-}}
if [ -z "$mesa" ]; then
  echo "usage: $0 [x86_64|aarch64] MESA_BUILDDIR [BUILDDIR] (or set MESA_BUILD)" >&2
  exit 2
fi
driver=$mesa/src/virtio/vulkan/libvulkan_virtio.so
[ -f "$driver" ] || { echo "no $driver: build Mesa's Venus for QNX first" >&2; exit 1; }
dir=${QNX_MESA_DIR:-/data/mesa}
port=${QNX_SSH_PORT:-$default_port}
command -v $strip >/dev/null || { echo "source qnxsdp-env.sh first" >&2; exit 2; }

# (the guest's host key changes with each new image)
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
[ "${QNX_SSH_KEY:-}" ] && opts+=(-i "$QNX_SSH_KEY")
remote() { ssh "${opts[@]}" -p "$port" root@127.0.0.1 "$@"; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/lib" "$stage/icd.d"
$strip -o "$stage/lib/libvulkan_virtio.so" "$driver"
if [ "${VULKAN_LOADER:-}" ]; then
  $strip -o "$stage/lib/libvulkan.so.1" "$VULKAN_LOADER"
fi
# For a loader that reads ICD manifests (not QNX's own, which Screen's
# graphics.conf tells of drivers; see docs/venus.md).
cat >"$stage/icd.d/virtio_icd.json" <<EOF
{"file_format_version": "1.0.1",
 "ICD": {"library_path": "$dir/lib/libvulkan_virtio.so", "api_version": "1.4.335"}}
EOF

# A library in use can't be replaced on QNX: QNX Screen (vm/screen.sh)
# loads the driver; start it again after.
remote "slay -f screen >/dev/null 2>&1; mkdir -p $dir; true"
sleep 1
scp -q -r "${opts[@]}" -P "$port" "$stage"/* "root@127.0.0.1:$dir/"
remote "mkdir -p /etc/vulkan/icd.d && cp $dir/icd.d/virtio_icd.json /etc/vulkan/icd.d/"

"$root/vm/deploy.sh" "$arch" ${3:+"$3"}
echo "Venus deployed to $dir; try: LD_LIBRARY_PATH=$dir/lib ${QNX_GARAGE_DIR:-/data/garage}/bin/vktriangle"
