#!/bin/sh
# What the pure-Rust Whisper (crate annaiki-whisper) reads: a Whisper model
# from OpenAI's releases as Hugging Face keeps them (its config, weights as
# safetensors, and tokenizer), each in a directory of its own named for it
# under $ANNAIKI_WHISPER, else ~/.local/share/annaiki/whisper. Models named
# on the command line (turbo, small, base, large-v3), else turbo; what's
# there already is kept.
set -eu
DIR=${ANNAIKI_WHISPER:-$HOME/.local/share/annaiki/whisper}
get() {
	[ -s "$2" ] || { curl -fsSL -o "$2.part" "$1" && mv "$2.part" "$2"; }
}
for model in ${*:-turbo}; do
	case $model in
	turbo) repo=whisper-large-v3-turbo rev=41f01f3fe87f28c78e2fbf8b568835947dd65ed9 ;;
	large-v3) repo=whisper-large-v3 rev=06f233fe06e710322aca913c1bc4249a0d71fce1 ;;
	small) repo=whisper-small rev=973afd24965f72e36ca33b3055d56a652f456b4d ;;
	base) repo=whisper-base rev=e37978b90ca9030d5170a5c07aadb050351a65bb ;;
	*) echo "fetch.sh: no model $model (turbo, large-v3, small, base)" >&2; exit 2 ;;
	esac
	mkdir -p "$DIR/$model"
	for f in config.json tokenizer.json model.safetensors; do
		get "https://huggingface.co/openai/$repo/resolve/$rev/$f" "$DIR/$model/$f"
	done
	echo "Whisper's $model is in $DIR/$model"
done
