# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# What the scripts here share.  $GARAGE_WORK (default work/ in this
# repository, which git ignores) holds everything they fetch and build.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(realpath -m "${GARAGE_WORK:-$root/work}")
jobs=${GARAGE_JOBS:-$(nproc)}

say() { printf '\n==> %s\n' "$*"; }
die() { printf '%s: %s\n' "$(basename "$0")" "$*" >&2; exit 1; }
usage() { sed -n '/^# Usage/,/^[^#]/s/^# \{0,1\}//p' "$0"; }

# need COMMAND...: all of these, or say which are missing.
need() {
  local missing=() c
  for c in "$@"; do command -v "$c" >/dev/null || missing+=("$c"); done
  [ ${#missing[@]} = 0 ] || die "not found: ${missing[*]} (see README.md, Requirements)"
}

need_sdp() {
  [ "${QNX_TARGET:-}" ] && [ "${QNX_HOST:-}" ] && command -v qcc >/dev/null ||
    die "source the QNX SDP's qnxsdp-env.sh first"
}

# The guest's architecture: $GARAGE_ARCH.
arch=${GARAGE_ARCH:-x86_64}
case "$arch" in
  x86_64) qnx_arch=x86_64 qnx_tools=ntox86_64 ;;
  aarch64) qnx_arch=aarch64le qnx_tools=ntoaarch64 ;;
  *) die "GARAGE_ARCH is x86_64 or aarch64" ;;
esac
vm=$work/vm-$arch
