#!/bin/sh
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Builds and runs, on the build machine, the tests of devg-virtgpu's parts
# that need no QNX:
#
#   tests/host/run-virtgpu.sh
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
flags="-std=gnu11 -g -O1 -Wall -Wextra -fsanitize=address,undefined -fno-sanitize-recover=all"
flags="$flags -I$top/tests/host/stub -I$top/include -I$top/lib/virtio -I$top/drivers/virtgpu"

${CC:-cc} $flags -o "$out/virtq" "$top/tests/host/virtq_test.c" "$top/lib/virtio/virtq.c"
"$out/virtq"
${CC:-cc} $flags -o "$out/edid" "$top/tests/host/edid_test.c" "$top/drivers/virtgpu/edid.c"
"$out/edid"
