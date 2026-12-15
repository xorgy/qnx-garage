# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Reaching a running guest, for vm/deploy*.sh and vm/screen.sh (sourced by
# them, with $arch): ssh as root on 127.0.0.1:$QNX_SSH_PORT (default 2224
# for x86_64, 2225 for aarch64), with the key in $QNX_SSH_KEY if set (else
# ssh's own).
case "$arch" in
  x86_64) guest_port=${QNX_SSH_PORT:-2224} ;;
  aarch64) guest_port=${QNX_SSH_PORT:-2225} ;;
esac
# (the guest's host key changes with each new image)
guest_opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
[ "${QNX_SSH_KEY:-}" ] && guest_opts+=(-i "$QNX_SSH_KEY" -o IdentitiesOnly=yes)
guest() { ssh "${guest_opts[@]}" -p "$guest_port" root@127.0.0.1 "$@"; }

# guest_copy DIR TO: DIR's contents, into TO there.
guest_copy() {
  guest "mkdir -p $2"
  scp -q -r "${guest_opts[@]}" -P "$guest_port" "$1"/* "root@127.0.0.1:$2/"
}
