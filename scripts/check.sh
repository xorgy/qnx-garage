#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/check.sh
#
# Boots the image without a window and checks, in the guest, that the
# drivers and everything on them work: the services came up by themselves,
# Vulkan computes and renders, buffers are shared, Screen shows frames,
# a disk reads right, a key typed on the host's side reaches the guest,
# services restart, and all of them still run at the end, with nothing
# dumped.  Then stops the VM.
# Prints a line for each, and exits 1 if any failed (with what it said).
source "$(dirname "$0")/common.sh"
case "${1:-}" in -h|--help) usage; exit ;; esac
run=$root/scripts/run.sh
guest() { timeout 60 "$run" ssh "$@"; }
out=$(mktemp)
failed=0
check() {
  local name=$1
  shift
  if "$@" >"$out" 2>&1; then
    printf 'ok    %s\n' "$name"
  else
    printf 'FAIL  %s\n' "$name"
    sed 's/^/        /' "$out" | tail -n 25
    failed=$((failed + 1))
  fi
}

# a disk for devv-virtio-blk: 64 MiB that can't be guessed
disk=$work/check-disk
head -c $((64 << 20)) /dev/urandom >"$disk"

QNX_DATA_DISK=$disk "$run" headless
trap '"$run" stop || true; rm -f "$out" "$out.key" "$disk"' EXIT

ssh_up() {
  for _ in $(seq 120); do guest true 2>/dev/null && return; sleep 0.5; done
  tail -n 20 "$vm/console.log"
  return 1
}
services_up() {
  local want=(devg-virtgpu devi-virtio-input screen screen-wm screen-input) p status
  [ -f "$work/stage-$arch/annaiki/annaiki" ] && want+=(annaiki)
  for _ in $(seq 40); do
    status=$(guest /data/garage/services.sh status)
    for p in "${want[@]}"; do grep -qx "$p: running" <<<"$status" || continue 2; done
    return 0
  done
  echo "$status"
  guest "cat /data/garage/log/*.log"
  return 1
}
vulkan="export LD_LIBRARY_PATH=/data/mesa/lib VK_DRIVER_FILES=/data/mesa/icd.d/virtio_icd.json"
screen="export LD_LIBRARY_PATH=/data/screen:/data/mesa/lib"
# A key from the host's side of the virtio keyboard, as a reader of its
# device gets it: one event (struct vinput_qnx_event).
typed() {
  local reader bytes
  timeout 10 "$run" ssh "dd if=/dev/virtio-input0 bs=8 count=1 2>/dev/null | wc -c" >"$out.key" </dev/null &
  reader=$!
  sleep 2
  QNX_VM=$vm python3 "$root/vm/qmp-input.py" key shift
  wait $reader || { echo "nothing read in 8 s"; return 1; }
  bytes=$(tr -dc 0-9 <"$out.key")
  echo "read $bytes bytes"
  [ "$bytes" -gt 0 ]
}

# The disk's bytes through devv-virtio-blk, against what the host wrote.
disk_reads() {
  local want got
  want=$(cksum <"$disk" | cut -d' ' -f1)
  guest "/data/garage/bin/devv-virtio-blk -d >/data/garage/log/devv-virtio-blk.log 2>&1 </dev/null; waitfor /dev/vblk0 10 ||
    { cat /data/garage/log/devv-virtio-blk.log; exit 1; }" || return 1
  got=$(guest "cksum </dev/vblk0" | cut -d' ' -f1)
  echo "cksum $got, want $want"
  [ "$got" = "$want" ] || return 1
  guest "/data/garage/bin/readbench /dev/vblk0 65536 2000; s=\$?; slay -f devv-virtio-blk >/dev/null; exit \$s"
}
# Services that go away and come back under those that use them.
restarts() {
  guest "/data/garage/services.sh stop input && /data/garage/services.sh start input" || return 1
  # all that Screen has, from nothing
  guest "/data/garage/services.sh stop app screen && /data/garage/services.sh start screen app" || return 1
  # Screen alone, as if it had crashed: the others find the next one
  guest "/data/garage/services.sh stop app; slay -f screen; sleep 1; /data/garage/services.sh start screen app" || return 1
  sleep 3
  guest "grep -q 'Screen is back' /data/garage/log/screen-input.log || { cat /data/garage/log/screen-input.log; exit 1; }
    [ \$(pidin -p screen-input -f a | sort -u | wc -l) = 2 ] || { echo 'more than one screen-input'; exit 1; }"
}

check "boots to ssh" ssh_up
[ $failed = 0 ] || exit 1
check "the services start by themselves" services_up
check "Vulkan: devices, and a million-invocation compute check (vksmoke)" guest "$vulkan; /data/garage/bin/vksmoke"
check "Vulkan: a triangle, rendered and checked (vktriangle)" guest "$vulkan; /data/garage/bin/vktriangle /tmp/triangle.ppm"
check "shared blobs and blob files (blobshare)" guest /data/garage/bin/blobshare
check "the display's modes (displayinfo)" guest /data/garage/bin/displayinfo
check "a Vulkan swapchain in a Screen window (vkdisplay -s)" guest "$screen; /data/garage/bin/vkdisplay -s -t 3"
check "Screen buffers in Vulkan (vkscreenbuf)" guest "$screen; /data/garage/bin/vkscreenbuf"
check "Screen's GPU blitter (blittest)" guest "$screen; cd /data/screen && ./blittest"
check "a disk's bytes, and 64 KiB reads (devv-virtio-blk)" disk_reads
check "a key from the host" typed
check "input, Screen and annaiki restarted" restarts
check "a key from the host, after that" typed
check "the same services, after all that" services_up
check "no core dumps" guest "! ls /data/var/dumper/* 2>/dev/null"

[ $failed = 0 ] && echo "all passed" || { echo "$failed failed"; exit 1; }
