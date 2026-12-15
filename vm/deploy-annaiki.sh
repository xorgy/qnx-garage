#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Copies annaiki, as scripts/build-guest.sh annaiki builds it, to a running
# x86_64 QNX guest that has an image of scripts/build-image.sh's, and starts
# it again.
#
#   vm/deploy-annaiki.sh [ANNAIKI OPTIONS]
#
# Options replace those that the image was made with (but for the map
# archive, which stays), from now on: e.g. --scale 2 --theme night.  The
# guest is reached as vm/guest.sh says (QNX_SSH_PORT, QNX_SSH_KEY).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
case "${1:-}" in -h|--help) sed -n '5,14s/^# \{0,1\}//p' "$0"; exit ;; esac
arch=x86_64
stage=${GARAGE_WORK:-$root/work}/annaiki/qnx/stage
[ -x "$stage/annaiki" ] || { echo "no $stage/annaiki: scripts/build-guest.sh annaiki builds it" >&2; exit 1; }
source "$root/vm/guest.sh"

guest "test -f /data/annaiki/args" ||
  { echo "no annaiki on this guest's image: scripts/build-image.sh puts it there" >&2; exit 1; }
guest "/data/garage/services.sh stop app"
guest_copy "$stage" /data/annaiki
if [ $# -gt 0 ]; then
  # (the arguments are split at spaces there: none may hold one)
  guest "read -r archive rest </data/annaiki/args; echo \"\$archive $*\" >/data/annaiki/args"
fi
guest "sync; /data/garage/services.sh start app"
