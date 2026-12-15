#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/run.sh [window|headless|stop|ssh|log] [ARGUMENTS]
#
#   window     (the default) boots the image scripts/build-image.sh made, in
#              a window of the Wayland compositor: annaiki shows as soon as
#              it's up, some seconds later.  Ctrl-Alt-F toggles full screen;
#              closing the window stops the VM.
#   headless   boots it without a window, in the background
#   stop       stops it
#   ssh        a shell in the guest, or a command there
#   log        what the guest's services have logged
#
# The QEMU is scripts/build-host.sh's.  vm/run-qemu.sh has the VM's details,
# and its variables (QNX_DISPLAY, QNX_QEMU_ARGS, ...) work here too.
source "$(dirname "$0")/common.sh"
case "$arch" in x86_64) port=${QNX_SSH_PORT:-2224} ;; aarch64) port=${QNX_SSH_PORT:-2225} ;; esac
key=${GARAGE_SSH_KEY:-$work/id_ed25519}
guest() {
  ssh -i "$key" -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
    -o ConnectTimeout=5 -p "$port" root@127.0.0.1 "$@"
}
running() { [ -f "$vm/qemu.pid" ] && kill -0 "$(cat "$vm/qemu.pid")" 2>/dev/null; }

what=${1:-window}
[ $# -gt 0 ] && shift
case "$what" in
  window|headless)
    running && die "already running (pid $(cat "$vm/qemu.pid"))"
    [ -f "$vm/output/disk-qemu" ] || die "no image: scripts/build-image.sh makes it"
    export QNX_VM=$vm QNX_QEMU_DIR=${QNX_QEMU_DIR:-$work/qemu} QNX_SSH_PORT=$port
    [ -x "$QNX_QEMU_DIR/qemu-system-$arch" ] || die "no QEMU: scripts/build-host.sh builds it"
    if [ "$what" = window ]; then
      [ "${WAYLAND_DISPLAY:-}" ] || [ "${QNX_DISPLAY:-}" ] ||
        die "no Wayland compositor here: run headless, or set QNX_DISPLAY=gtk,gl=on (for a QEMU built with GTK 3)"
      export QNX_DISPLAY=${QNX_DISPLAY:-wayland,gl=on} QNX_FOREGROUND=1
    fi
    exec "$root/vm/run-qemu.sh" "$arch" "$@"
    ;;
  stop)
    running || { echo "not running"; exit 0; }
    # the guest's filesystems first
    guest "/data/garage/services.sh stop; sync" >/dev/null 2>&1 || true
    pid=$(cat "$vm/qemu.pid")
    kill "$pid"
    for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || exit 0; sleep 0.1; done
    die "QEMU (pid $pid) is still there"
    ;;
  ssh) guest "$@" ;;
  log) guest "cd /data/garage/log && tail -n ${1:-40} *.log" ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
