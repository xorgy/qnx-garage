#!/usr/bin/env bash
# Makes a QNX Power-Safe (qnx6) filesystem image holding map data, for a
# QNX guest's data disk: annaiki/ in it has the files given (an archive and
# the routing and search files beside it).
#
#   qnx/mkdata.sh IMAGE SIZE FILE...      e.g. qnx/mkdata.sh data.img 4G ~/maps/michigan.ak?
#
# SIZE is the filesystem's (and so the disk's) size; the image file is
# that large.  Needs the QNX SDP (source qnxsdp-env.sh).  With qnx/run.sh,
# give the image to qnx-garage's vm/run-qemu.sh as QNX_DATA_DISK.
set -euo pipefail
[ $# -ge 3 ] || { sed -n '2,10s/^# \{0,1\}//p' "$0" >&2; exit 2; }
image=$1 size=$2
shift 2
command -v mkqnx6fsimg >/dev/null || { echo "source qnxsdp-env.sh first" >&2; exit 2; }
case "$size" in
  *[Gg]) bytes=$(( ${size%?} << 30 )) ;;
  *[Mm]) bytes=$(( ${size%?} << 20 )) ;;
  *) bytes=$size ;;
esac
build=$(mktemp)
trap 'rm -f "$build"' EXIT
{
  echo "[num_sectors=$(( bytes / 512 ))]"
  echo "[uid=0 gid=0 perms=0644 dperms=0755]"
  for f in "$@"; do
    echo "annaiki/$(basename "$f")=$(realpath "$f")"
  done
} >"$build"
mkqnx6fsimg "$build" "$image"
ls -la "$image"
