#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/build-guest.sh [drivers] [mesa] [loader] [annaiki]
#
# Cross-builds what runs in the guest (all of it, or the parts named) for
# QNX 8, with the SDP whose qnxsdp-env.sh has been sourced:
#
#   drivers   this project's drivers, Screen modules, tools and tests
#             (work/build-ARCH)
#   mesa      Mesa's Venus Vulkan driver (work/mesa-ARCH)
#   loader    the Khronos Vulkan loader (in work/src/vulkan-loader)
#   annaiki   the map application in annaiki/ (work/annaiki; x86_64 only)
source "$(dirname "$0")/common.sh"
case "${1:-}" in -h|--help) usage; exit ;; esac
need git meson ninja make glslc python3
need_sdp
parts=("$@")
[ ${#parts[@]} -gt 0 ] || parts=(drivers mesa loader annaiki)

mkdir -p "$work"
printf "[constants]\nqnx_target = '%s'\n" "$QNX_TARGET" >"$work/sdp.ini"
cross=(--cross-file "$work/sdp.ini" --cross-file "$root/cross/$arch-qnx800.ini")

# setup BUILDDIR SOURCEDIR OPTIONS...: meson setup, once.
setup() {
  local build=$1 source=$2
  shift 2
  [ -f "$build/build.ninja" ] || meson setup "$build" "$source" "${cross[@]}" "$@"
}

for part in "${parts[@]}"; do
  say "$part ($arch)"
  case "$part" in
    drivers)
      setup "$work/build-$arch" "$root"
      ninja -C "$work/build-$arch" -j "$jobs"
      ;;
    mesa)
      "$root/scripts/fetch.sh" mesa
      setup "$work/mesa-$arch" "$work/src/mesa" \
        -Dbuildtype=release -Db_ndebug=true -Dllvm=disabled -Dglx=disabled -Degl=disabled \
        -Dgles1=disabled -Dgles2=disabled -Dopengl=false -Dvalgrind=disabled \
        -Dlibunwind=disabled -Dlmsensors=disabled -Dzstd=disabled
      ninja -C "$work/mesa-$arch" -j "$jobs"
      ;;
    loader)
      "$root/scripts/fetch.sh" vulkan-loader vulkan-headers
      mkdir -p "$work/src/vulkan-loader/external"
      ln -sfn "$work/src/vulkan-headers" "$work/src/vulkan-loader/external/Vulkan-Headers"
      make -C "$work/src/vulkan-loader/scripts/qnx/nto/$arch" -j "$jobs"
      ;;
    annaiki)
      [ "$arch" = x86_64 ] || { echo "annaiki: x86_64 only, skipped"; continue; }
      need cargo rustup
      toolchain=${ANNAIKI_QNX_TOOLCHAIN:-nightly-2026-10-30}
      sysroot=$(rustc "+$toolchain" --print sysroot 2>/dev/null) &&
        [ -f "$sysroot/lib/rustlib/src/rust/library/Cargo.lock" ] ||
        die "no Rust $toolchain with rust-src: rustup toolchain install $toolchain --component rust-src"
      export ANNAIKI_QNX_TOOLCHAIN=$toolchain
      CARGO_TARGET_DIR="$work/annaiki" "$root/annaiki/qnx/build.sh" -j "$jobs"
      ;;
    *) die "no such part: $part (drivers, mesa, loader, annaiki)" ;;
  esac
done
