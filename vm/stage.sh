# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Stages what a guest gets, for scripts/build-image.sh (which puts it on the
# image) and vm/deploy*.sh and vm/screen.sh (which copy it to a running
# guest).  Sourced by them, with $root (this repository), $arch, and the
# SDP's environment.  Where things go on the guest:
#
#   /data/garage   the drivers, tools and tests (bin/), services.sh, logs (log/)
#   /data/mesa     Venus, its ICD manifest, and the Khronos Vulkan loader
#   /data/screen   QNX Screen, its modules (the SDP's and ours), graphics.conf

case "$arch" in
  x86_64) stage_strip=ntox86_64-strip stage_sdp=${QNX_TARGET:-}/x86_64 ;;
  aarch64) stage_strip=ntoaarch64-strip stage_sdp=${QNX_TARGET:-}/aarch64le ;;
esac

# stage_garage DIR BUILDDIR
stage_garage() {
  local dir=$1 build=$2 t
  mkdir -p "$dir/bin" "$dir/log"
  for t in devg-virtgpu devi-virtio-input devv-virtio-blk displayinfo readbench mapbench qsample \
           blobshare screentest vksmoke vktriangle vkdisplay vkscreenbuf; do
    $stage_strip -o "$dir/bin/$t" "$build/$t"
  done
  cp "$root/vm/guest/services.sh" "$dir/"
  chmod +x "$dir/services.sh"
}

# stage_mesa DIR MESA_BUILDDIR [LOADER]: LOADER is the Khronos loader's
# source tree, built for QNX there, or a libvulkan.so.
stage_mesa() {
  local dir=$1 build=$2 loader=${3:-}
  local driver=$build/src/virtio/vulkan/libvulkan_virtio.so
  [ -f "$driver" ] || { echo "no $driver: build Mesa's Venus for QNX first" >&2; return 1; }
  mkdir -p "$dir/lib" "$dir/icd.d"
  $stage_strip -o "$dir/lib/libvulkan_virtio.so" "$driver"
  if [ -d "$loader" ]; then
    loader=$(find "$loader/scripts/qnx/nto/$arch" -name libvulkan.so -type f | head -n 1)
    [ "$loader" ] || { echo "the Vulkan loader isn't built for $arch" >&2; return 1; }
  fi
  if [ "$loader" ]; then
    $stage_strip -o "$dir/lib/libvulkan.so.1" "$loader"
  fi
  cat >"$dir/icd.d/virtio_icd.json" <<EOF
{"file_format_version": "1.0.1",
 "ICD": {"library_path": "/data/mesa/lib/libvulkan_virtio.so", "api_version": "1.4.335"}}
EOF
}

# stage_screen DIR BUILDDIR: Screen and what it loads, from the SDP, with
# this project's display driver, allocator, input and window manager.
stage_screen() {
  local dir=$1 build=$2 lib t
  mkdir -p "$dir/keyboard"
  [ -f "$stage_sdp/sbin/screen" ] ||
    { echo "no $stage_sdp/sbin/screen: the SDP needs its Screen package" >&2; return 1; }
  cp "$stage_sdp/sbin/screen" "$dir/"
  for lib in usr/lib/libscreen.so.1 usr/lib/libWFD.so.1 usr/lib/libswblit.so lib/libscrmem.so.1 \
             lib/libmemobj.so.1 usr/lib/libswblit.so.1 lib/dll/screen-sw.so lib/dll/screen-stdbuf.so \
             lib/dll/screen-debug.so usr/lib/libvulkan.so.1; do
    if [ -e "$stage_sdp/$lib" ]; then cp -L "$stage_sdp/$lib" "$dir/"; fi
  done
  for lib in libvirtgpu-screen.so libWFDvirtgpu.so screen-virtgpu.so; do
    $stage_strip -o "$dir/$lib" "$build/$lib"
  done
  for t in screentest blittest screen-input screen-wm; do
    $stage_strip -o "$dir/$t" "$build/$t"
  done
  cp "$root/vm/screen/graphics.conf" "$dir/"
  cp "$QNX_TARGET/usr/share/keyboard/en_US_101.kbd" "$dir/keyboard/"
}
