#!/usr/bin/env bash
# Builds annaiki for QNX 8 (x86_64-pc-qnx) and stages it with its fonts in
# target/qnx/stage, for qnx/run.sh ($CARGO_TARGET_DIR/qnx/stage, where that's
# set: set it for qnx/run.sh too).
#
#   qnx/build.sh [cargo build options]
#
# Needs a nightly Rust with rust-src (std is built for the target) and the
# QNX SDP (source qnxsdp-env.sh).  QNX has no font service, so annaiki
# reads the fonts beside it, in their files' name order, the first the
# interface's face.  ANNAIKI_QNX_FONTS lists the font files, in that order;
# by default they're the host's Noto Sans (regular to bold) and Noto Sans
# CJK JP (or Noto Sans JP), as fontconfig finds them.  ANNAIKI_QNX_TOOLCHAIN
# names another toolchain than rustup's "nightly".
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
command -v qcc >/dev/null || { echo "source qnxsdp-env.sh first" >&2; exit 2; }
export CC_x86_64_pc_qnx=qcc CFLAGS_x86_64_pc_qnx=-Vgcc_ntox86_64
export CXX_x86_64_pc_qnx=q++ CXXFLAGS_x86_64_pc_qnx=-Vgcc_ntox86_64_cxx
export AR_x86_64_pc_qnx=ntox86_64-ar
target=${CARGO_TARGET_DIR:-target}/qnx
toolchain=${ANNAIKI_QNX_TOOLCHAIN:-nightly}
# (sources' paths go in panics' messages: not this machine's)
export CARGO_TARGET_X86_64_PC_QNX_RUSTFLAGS="${CARGO_TARGET_X86_64_PC_QNX_RUSTFLAGS:-} \
--remap-path-prefix=$root=annaiki --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo \
--remap-path-prefix=$(rustc "+$toolchain" --print sysroot)=rust"
CARGO_TARGET_DIR=$target cargo "+$toolchain" build --release --target x86_64-pc-qnx \
  -Z build-std=std,panic_abort -p annaiki "$@"
stage=$target/stage
rm -rf "$stage/fonts"
mkdir -p "$stage/fonts"
ntox86_64-strip -o "$stage/annaiki" "$target/x86_64-pc-qnx/release/annaiki"
if [ "${ANNAIKI_QNX_FONTS:-}" ]; then
  read -ra fonts <<<"$ANNAIKI_QNX_FONTS"
else
  # (fontconfig's weights 80 to 200: regular, medium, semibold, bold)
  find_font() { fc-list -f '%{file}\n' "$1:slant=0" 2>/dev/null | sort | head -n1; }
  readarray -t fonts < <({
    for w in 80 100 180 200; do find_font "Noto Sans:width=100:weight=$w"; done
    cjk=$(find_font "Noto Sans CJK JP:weight=80")
    echo "${cjk:-$(find_font "Noto Sans JP:weight=80")}"
  } | awk 'NF && !seen[$0]++')
fi
[ ${#fonts[@]} -gt 0 ] || echo "no fonts found (set ANNAIKI_QNX_FONTS): annaiki will show no text" >&2
i=0
for f in "${fonts[@]}"; do
  cp "$f" "$stage/fonts/$(printf %02d $i)-$(basename "$f")"
  i=$((i + 1))
done
ls -la "$stage" "$stage/fonts"
