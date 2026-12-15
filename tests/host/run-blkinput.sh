#!/bin/sh
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Builds and runs, on the build machine, the tests of devv-virtio-blk and
# devi-virtio-input: their own sources, with QNX's calls and the device
# played by tests/host/resmgr/.
#
#   tests/host/run-blkinput.sh
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

# Each of QNX's headers is the one that has all the stubs.
mkdir -p "$out/include/sys" "$out/include/pci"
for h in sys/neutrino sys/procmgr sys/dispatch sys/iofunc sys/cam_device \
         sys/dcmd_cam pci/pci pci/cap_msix devctl; do
  echo '#include "qnx_stub.h"' >"$out/include/$h.h"
done

flags="-std=gnu11 -D_GNU_SOURCE -g -O1 -Wall -Wno-unused -pthread"
flags="$flags -I$out/include -I$top/tests/host/resmgr -I$top -I$top/include -I$top/lib/virtio"
asan="-fsanitize=address,undefined -fno-sanitize-recover=all"

${CC:-cc} $flags $asan -o "$out/blk" "$top/tests/host/resmgr/blk_test.c" "$top/lib/virtio/virtq.c"
# block size, most bytes a segment (0: any), physical pages (0: in order,
# 1: scattered), queue size, how the device fails at the end
while read -r args; do
  echo "blk $args"
  timeout 60 "$out/blk" $args 2>"$out/log" || { cat "$out/log"; exit 1; }
done <<EOF
512 0 0 256 reset
512 0 1 256 broken
4096 0 1 128 reset
4096 3000 0 64 broken
512 65536 1 64 reset
512 0 0 8 broken
EOF

for san in "$asan" "-fsanitize=thread -Wno-tsan"; do
  echo "input $san"
  ${CC:-cc} $flags $san -o "$out/input" "$top/tests/host/resmgr/input_test.c" "$top/lib/virtio/virtq.c"
  timeout 60 "$out/input" 2>"$out/log" || { cat "$out/log"; exit 1; }
done
echo "blkinput: ok"
