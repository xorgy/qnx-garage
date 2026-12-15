#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/build-image.sh [ARCHIVE]
#
# Makes a bootable QNX 8 image with everything scripts/build-guest.sh built
# on it, in work/vm-ARCH: QNX from the SDP whose qnxsdp-env.sh has been
# sourced (with its mkqnximage), the drivers, Venus, QNX Screen, and annaiki
# with the map ARCHIVE (an .akt file, and the .akr and .aks beside it, each
# perhaps compressed, .zst; default maps/stjohns.akt).  The image starts them all as it boots
# (vm/guest/services.sh): run it with scripts/run.sh.
#
# The image has QNX's own files, which its license doesn't let you pass on:
# share this script, not the image.
#
# ssh: root, with the key in $GARAGE_SSH_KEY (default work/id_ed25519, made
# here if need be).  An image already there is replaced.
source "$(dirname "$0")/common.sh"
case "${1:-}" in -h|--help) usage; exit ;; esac
need_sdp
need mkqnximage ssh-keygen zstd
archive=$(realpath -m "${1:-$root/maps/stjohns.akt}")
archive=${archive%.zst}
key=${GARAGE_SSH_KEY:-$work/id_ed25519}
if [ -f "$vm/qemu.pid" ] && kill -0 "$(cat "$vm/qemu.pid")" 2>/dev/null; then
  die "the VM is running: stop it first (scripts/run.sh stop)"
fi
[ -f "$key" ] || ssh-keygen -q -t ed25519 -N '' -C garage -f "$key"

source "$root/vm/stage.sh"
stage=$work/stage-$arch
rm -rf "$stage"
mkdir -p "$stage"
say "staging"
stage_garage "$stage/garage" "$work/build-$arch"
stage_mesa "$stage/mesa" "$work/mesa-$arch" "$work/src/vulkan-loader"
stage_screen "$stage/screen" "$work/build-$arch"
if [ -x "$work/annaiki/qnx/stage/annaiki" ] && [ "$arch" = x86_64 ]; then
  [ -f "$archive" ] || [ -f "$archive.zst" ] || die "no map archive $archive (see maps/README.md)"
  mkdir -p "$stage/annaiki/maps"
  cp -r "$work/annaiki/qnx/stage/." "$stage/annaiki/"
  for f in "${archive%.akt}".ak[trs]; do
    if [ -f "$f" ]; then cp "$f" "$stage/annaiki/maps/"; fi
  done
  for f in "${archive%.akt}".ak[trs].zst; do
    if [ -f "$f" ]; then zstd -q -d "$f" -o "$stage/annaiki/maps/$(basename "${f%.zst}")"; fi
  done
  echo "/data/annaiki/maps/$(basename "$archive") ${ANNAIKI_ARGS:---scale 1.5}" >"$stage/annaiki/args"
else
  echo "no annaiki for $arch: the image starts Screen only"
fi
du -sh "$stage"/*

# mkqnximage's additions: our files on the data partition, and their start.
extra=$work/mkqnximage-$arch
rm -rf "$extra"
mkdir -p "$extra/snippets"
{
  echo "[uid=0 gid=0 dperms=755 perms=755]"
  for d in "$stage"/*; do echo "$(basename "$d")=$d"; done
  echo "[uid=0 gid=0 dperms=755 perms=644]"
} >"$extra/snippets/data_files.garage"
echo "/data/garage/services.sh boot >/data/garage/log/boot.log 2>&1 </dev/null &" \
  >"$extra/snippets/post_start.garage"
# OpenSSH 10's sshd runs sshd-auth, by this path, for each connection; the
# SDP has it, but its mkqnximage doesn't put it on the image.
if [ -f "$stage_sdp/usr/libexec/sshd-auth" ]; then
  echo "[perms=555] bin/sshd-auth=usr/libexec/sshd-auth" >"$extra/snippets/system_files.garage"
  echo "[type=link] /usr/libexec/sshd-auth=/system/bin/sshd-auth" >"$extra/snippets/ifs_files.garage"
fi

say "mkqnximage"
rm -rf "$vm"
mkdir -p "$vm"
cd "$vm"
mkqnximage --noprompt --type=qemu --arch="${arch/aarch64/aarch64le}" --hostname=qnx-garage \
  --ssh-ident="$key.pub" --data-size=512 --data-inodes=4000 --sys-size=20 \
  --extra-dirs="$extra" --build
[ -f output/ifs.bin ] && [ -f output/disk-qemu ] || die "mkqnximage made no image: see $vm"
say "image in $vm: run it with scripts/run.sh"
