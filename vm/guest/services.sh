#!/bin/sh
# Copyright 2026 Aaron Muir Hamilton
# SPDX-License-Identifier: ISC
#
# Starts and stops this project's services in the guest:
#
#   services.sh boot                 all of them, as the image boots
#   services.sh start SERVICE...     in this order: gpu input screen app
#   services.sh stop [SERVICE...]    (all of them by default)
#   services.sh status
#
#   gpu      devg-virtgpu
#   input    devi-virtio-input
#   screen   QNX Screen, with screen-wm and screen-input
#   app      annaiki, with the arguments in /data/annaiki/args
#
# Each logs to /data/garage/log.  Starting one that runs does nothing.
# DEVG_VIRTGPU_OPTS, SCREEN_WM_OPTS and SCREEN_ENV (as
# "VIRTGPU_SCREEN_TRACE=1") add options and environment.
garage=/data/garage
mesa=/data/mesa
screen=/data/screen
annaiki=/data/annaiki
log=$garage/log
mkdir -p $log

running() { [ "$(pidin -p "$1" 2>/dev/null | wc -l)" -gt 1 ]; }

# gone NAME: ends it, and waits for it to be gone (its executable can't be
# replaced, nor its device taken again, before).
gone() {
  running "$1" || return 0
  slay -f "$1" >/dev/null 2>&1
  n=0
  while running "$1"; do
    n=$((n + 1))
    [ $n = 50 ] && slay -f -s KILL "$1" >/dev/null 2>&1
    [ $n = 100 ] && { echo "$1: still running after 10 s" >&2; return 1; }
    sleep 0.1
  done
}

# up NAME PATH: waits for PATH, which NAME makes when it's ready.
up() {
  waitfor "$2" 15 >/dev/null 2>&1 && { echo "$1: up"; return 0; }
  echo "$1: no $2 after 15 s; its log:" >&2
  cat "$log/$1.log" >&2
  return 1
}

start_gpu() {
  running devg-virtgpu && return 0
  $garage/bin/devg-virtgpu -d -v $DEVG_VIRTGPU_OPTS >$log/devg-virtgpu.log 2>&1 </dev/null
  up devg-virtgpu /dev/virtgpu0 || return 1
  # where the Khronos loader looks for drivers
  if [ -f $mesa/icd.d/virtio_icd.json ]; then
    mkdir -p /etc/vulkan/icd.d && cp $mesa/icd.d/virtio_icd.json /etc/vulkan/icd.d/
  fi
}

start_input() {
  running devi-virtio-input && return 0
  $garage/bin/devi-virtio-input -d -v >$log/devi-virtio-input.log 2>&1 </dev/null
  # (it exits at once without devices)
  running devi-virtio-input || { echo "devi-virtio-input: no devices"; return 1; }
  up devi-virtio-input /dev/virtio-input0
}

start_screen() {
  [ -x $screen/screen ] || { echo "screen: not installed" >&2; return 1; }
  cd $screen || return 1
  if ! running screen; then
    env $SCREEN_ENV LD_LIBRARY_PATH=$screen:$mesa/lib VIRTGPU_SCREEN_VULKAN=$mesa/lib/libvulkan_virtio.so \
      ./screen -c $screen/graphics.conf >$log/screen.log 2>&1 </dev/null &
    up screen /dev/screen || return 1
  fi
  # (these wait for what they need, and outlive it: they may be up already)
  if ! running screen-wm; then
    LD_LIBRARY_PATH=$screen ./screen-wm $SCREEN_WM_OPTS >$log/screen-wm.log 2>&1 </dev/null &
  fi
  if ! running screen-input; then
    LD_LIBRARY_PATH=$screen ./screen-input >$log/screen-input.log 2>&1 </dev/null &
  fi
}

# With Screen, annaiki loads QNX's own Vulkan loader, which finds Venus by
# Screen's graphics.conf; without, the Khronos one.
start_app() {
  running annaiki && return 0
  [ -x $annaiki/annaiki ] || { echo "annaiki: not installed"; return 0; }
  cd $annaiki || return 1
  libraries=$mesa/lib
  [ -e /dev/screen ] && libraries=$screen:$mesa/lib
  env $ANNAIKI_ENV LD_LIBRARY_PATH=$libraries VK_DRIVER_FILES=$mesa/icd.d/virtio_icd.json \
    ./annaiki $(cat args) >$log/annaiki.log 2>&1 </dev/null &
  sleep 2
  running annaiki && { echo "annaiki: up"; return 0; }
  echo "annaiki: exited; its log:" >&2
  cat $log/annaiki.log >&2
  return 1
}

stop_gpu() { gone devg-virtgpu; }
stop_input() { gone devi-virtio-input; }
stop_screen() { gone screen-input; gone screen-wm; gone screen; }
stop_app() { gone annaiki; }

what=$1
[ $# -gt 0 ] && shift
case "$what" in
  boot)
    # Each needs the one before, except input.
    start_gpu || exit 1
    start_input
    start_screen || exit 1
    start_app
    ;;
  start)
    for s in gpu input screen app; do
      case " $* " in *" $s "*) start_$s || exit 1 ;; esac
    done
    ;;
  stop)
    for s in app screen input gpu; do
      case " ${*:-app screen input gpu} " in *" $s "*) stop_$s ;; esac
    done
    ;;
  status)
    for p in devg-virtgpu devi-virtio-input screen screen-wm screen-input annaiki; do
      if running $p; then echo "$p: running"; else echo "$p: not running"; fi
    done
    ;;
  *) echo "usage: services.sh boot | start SERVICE... | stop [SERVICE...] | status" >&2; exit 2 ;;
esac
