#!/usr/bin/env bash
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Usage: scripts/fetch.sh [NAME...]
#
# Fetches the projects of sources.list (all, or those named) at their
# pinned revisions into work/src/NAME, and applies patches/NAME/*.patch, as
# commits.  Only the pinned commit is downloaded, not the history.  One
# already fetched with the same revision and patches is left alone; one with
# local changes is never replaced.
#
# $GARAGE_MIRROR_NAME (as GARAGE_MIRROR_QEMU=~/qemu) fetches from a local
# clone instead.
source "$(dirname "$0")/common.sh"
case "${1:-}" in -h|--help) usage; exit ;; esac
need git sha256sum

fetch() {
  local name=$1 url=$2 revision=$3 dir=$work/src/$1 stamp mirror
  local patches=()
  [ -d "$root/patches/$name" ] && patches=("$root/patches/$name"/*.patch)
  stamp=$({ echo "$revision"; cat /dev/null "${patches[@]}"; } | sha256sum | cut -d' ' -f1)
  if [ "$(cat "$dir/.git/garage-stamp" 2>/dev/null)" = "$stamp" ]; then
    echo "$name: already at ${revision:0:12} with ${#patches[@]} patches"
    return
  fi
  if [ -e "$dir" ]; then
    # (what builds left there doesn't count)
    [ -z "$(git -C "$dir" status --porcelain --untracked-files=no 2>/dev/null)" ] ||
      die "$dir has local changes: move it away, or commit and clear them"
  fi
  mirror=GARAGE_MIRROR_$(echo "$name" | tr 'a-z-' 'A-Z_')
  url=${!mirror:-$url}
  say "$name: $url at ${revision:0:12}"
  mkdir -p "$dir"
  git -C "$dir" init -q
  git -C "$dir" fetch -q --depth 1 "$url" "$revision"
  git -C "$dir" checkout -q --force --detach FETCH_HEAD
  if [ ${#patches[@]} -gt 0 ]; then
    # (committer: whoever runs this, or a placeholder; authors are the patches')
    git -C "$dir" -c "user.name=$(git config user.name || echo garage)" \
      -c "user.email=$(git config user.email || echo garage@localhost)" \
      -c commit.gpgsign=false am -q --3way "${patches[@]}" ||
      { git -C "$dir" am --abort; die "$name: a patch doesn't apply"; }
  fi
  echo "$stamp" >"$dir/.git/garage-stamp"
  echo "$name: ${#patches[@]} patches applied"
}

found=0
while read -r name url revision; do
  case "$name" in ''|'#'*) continue ;; esac
  if [ $# = 0 ] || [[ " $* " == *" $name "* ]]; then
    fetch "$name" "$url" "$revision"
    found=$((found + 1))
  fi
done <"$root/sources.list"
[ $found -gt 0 ] || die "no such project in sources.list: $*"
