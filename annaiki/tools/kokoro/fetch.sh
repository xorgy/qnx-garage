#!/bin/sh
# What the viewer's Kokoro voice (crate annaiki-kokoro, Linux) reads: the
# Kokoro-82M v1.0 model as ONNX, a woman's and a man's voice for each
# language it speaks, misaki's English lexicons and Japanese word list, and
# vibrato's IPADIC for Japanese readings. Into $ANNAIKI_KOKORO, else
# ~/.local/share/annaiki/kokoro; what's there already is kept.
set -eu
DIR=${ANNAIKI_KOKORO:-$HOME/.local/share/annaiki/kokoro}
ONNX=https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231
KOKORO=https://huggingface.co/hexgrad/Kokoro-82M/resolve/f3ff3571791e39611d31c381e3a41a3af07b4987
MISAKI=https://raw.githubusercontent.com/hexgrad/misaki/fba1236595f2d2bf21d414ba6e57d25256afada3/misaki/data
IPADIC=https://github.com/daac-tools/vibrato/releases/download/v0.5.0/ipadic-mecab-2_7_0.tar.xz
VOICES="af_heart am_michael bf_emma bm_george jf_alpha jm_kumo zf_xiaobei zm_yunxi ef_dora em_alex ff_siwis if_sara im_nicola pf_dora pm_alex"

mkdir -p "$DIR/voices"
get() {
	[ -s "$2" ] || { curl -fsSL -o "$2.part" "$1" && mv "$2.part" "$2"; }
}
get "$ONNX/onnx/model.onnx" "$DIR/model.onnx"
get "$KOKORO/config.json" "$DIR/config.json"
for v in $VOICES; do
	get "$ONNX/voices/$v.bin" "$DIR/voices/$v.bin"
done
for f in us_gold.json us_silver.json gb_gold.json gb_silver.json ja_words.txt; do
	get "$MISAKI/$f" "$DIR/$f"
done
if [ ! -s "$DIR/ipadic.dic.zst" ]; then
	curl -fsSL "$IPADIC" | tar xJ -O ipadic-mecab-2_7_0/system.dic.zst > "$DIR/ipadic.dic.zst.part"
	mv "$DIR/ipadic.dic.zst.part" "$DIR/ipadic.dic.zst"
fi
echo "Kokoro's files are in $DIR"
