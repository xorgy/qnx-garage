#!/usr/bin/env bash
# Runs annaiki in a QNX 8 guest of QEMU: copies target/qnx/stage there (see
# qnx/build.sh), mounts the data disk (see qnx/mkdata.sh) at /maps, and runs
# annaiki on an archive on it.
#
#   qnx/run.sh ARCHIVE [annaiki options]     e.g. qnx/run.sh michigan.akt --demo
#
# ARCHIVE is a name in the data disk's annaiki/.  The guest is one that
# qnx-garage's vm/run-qemu.sh runs (with QNX_DATA_DISK the image), with
# qnx-garage's drivers (devg-virtgpu, devi-virtio-input) deployed by its
# vm/deploy.sh and Mesa's Venus by its vm/deploy-venus.sh, in
# qnx-garage's layout on the guest:
#   QNX_MESA_DIR     Venus (default /data/mesa: lib/, icd.d/)
#   QNX_GARAGE_DIR   qnx-garage's drivers (default /data/garage: bin/)
#   QNX_SCREEN_DIR   Screen, if qnx-garage's vm/screen.sh installed it
#                    (default /data/screen)
# annaiki goes to /data/annaiki.  The guest is reached with ssh as root on
# 127.0.0.1:$QNX_SSH_PORT (default 2224, as vm/run-qemu.sh forwards it) with
# the key in $QNX_SSH_KEY if set (else ssh's own).  The SDP's devb-virtio
# is copied from $QNX_TARGET (source qnxsdp-env.sh) to mount the disk.
#
# QNX_RUN_ENV adds environment (e.g. "ANNAIKI_PAGER=512").  QNX_RUN_GPSD is
# gpsd's address (off by default); "host" is the host's own gpsd on
# 127.0.0.1:2947, which QEMU's user network shows the guest at 10.0.2.2.
# Ctrl-C stops annaiki.
#
# With Screen running, annaiki shows in a Screen window, through QNX's own
# Vulkan loader in Screen's directory (which finds Venus by Screen's
# graphics.conf); ANNAIKI_QNX_DISPLAY=direct in QNX_RUN_ENV takes the whole
# display instead.  With QNX_RUN_VBLK=1, the disk is mounted through
# qnx-garage's devv-virtio-blk and devb-loopback rather than devb-virtio,
# and the pager reads chunks from it directly (ANNAIKI_VBLK).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 1 ] || { sed -n '2,32s/^# \{0,1\}//p' "$0" >&2; exit 2; }
archive=$(printf %q "$1")
shift
port=${QNX_SSH_PORT:-2224}
stage=$(cd "$root" && realpath -m "${CARGO_TARGET_DIR:-target}")/qnx/stage
[ -x "$stage/annaiki" ] || { echo "no $stage/annaiki: run qnx/build.sh first" >&2; exit 1; }
dir=/data/annaiki
mesa=${QNX_MESA_DIR:-/data/mesa}
garage=${QNX_GARAGE_DIR:-/data/garage}
screen=${QNX_SCREEN_DIR:-/data/screen}
# The guest's host key changes with each image: don't keep it.
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
[ "${QNX_SSH_KEY:-}" ] && opts+=(-i "$QNX_SSH_KEY" -o IdentitiesOnly=yes)
remote() { ssh "${opts[@]}" -p "$port" root@127.0.0.1 "$@"; }

# A running program can't be replaced: wait for one to go.
remote "slay -f annaiki >/dev/null 2>&1; while pidin -p annaiki >/dev/null 2>&1 && [ \$(pidin -p annaiki | wc -l) -gt 1 ]; do sleep 0.2; done; mkdir -p $dir"
# Its file stays busy for a moment after it has gone.
for try in $(seq 20); do
  scp -q -r "${opts[@]}" -P "$port" "$stage/annaiki" "$stage/fonts" \
    "root@127.0.0.1:$dir/" 2>/dev/null && break
  [ "$try" -lt 20 ] || { echo "can't copy annaiki to the guest" >&2; exit 1; }
  sleep 0.25
done
# (quoted for the guest's shell, so that an option may hold spaces)
args=
[ $# -eq 0 ] || args=$(printf ' %q' "$@")
env=${QNX_RUN_ENV:-}
gpsd=${QNX_RUN_GPSD:-off}
[ "$gpsd" = host ] && gpsd=10.0.2.2:2947
if [ "${QNX_RUN_VBLK:-}" ]; then
  env="$env ANNAIKI_VBLK=/dev/vblk0"
fi
if ! remote "test -d /maps/annaiki"; then
  if [ "${QNX_RUN_VBLK:-}" ]; then
    # denyno: the pager opens the device too.
    remote "$garage/bin/devv-virtio-blk -d >/dev/null 2>&1 </dev/null && devb-loopback loopback ro,denyno,fd=/dev/vblk0 >/dev/null 2>&1 </dev/null && waitfor /dev/lo0 5 && mount -t qnx6 -o ro /dev/lo0 /maps" \
      || { echo "no data disk through devv-virtio-blk (see qnx-garage)" >&2; exit 1; }
  else
    if ! remote "test -x $dir/devb-virtio"; then
      devb=${QNX_TARGET:?source qnxsdp-env.sh first}/x86_64/sbin/devb-virtio
      scp -q "${opts[@]}" -P "$port" "$devb" "root@127.0.0.1:$dir/"
    fi
    # The data disk comes after the boot disk (hd0); QNX mounts it at any
    # path, no directory needed.
    remote "$dir/devb-virtio virtio >/dev/null 2>&1 & waitfor /dev/hd1 5 && mount -t qnx6 /dev/hd1 /maps" \
      || { echo "no data disk: start the VM with QNX_DATA_DISK (see qnx/mkdata.sh)" >&2; exit 1; }
  fi
fi
exec ssh -t "${opts[@]}" -p "$port" root@127.0.0.1 \
  "cd $dir; export LD_LIBRARY_PATH=$mesa/lib VK_DRIVER_FILES=$mesa/icd.d/virtio_icd.json; [ -e /dev/screen ] && export LD_LIBRARY_PATH=$screen:$mesa/lib; ${env:+export $env;} exec ./annaiki /maps/annaiki/$archive --gpsd $gpsd$args"
