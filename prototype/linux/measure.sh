#!/usr/bin/env bash
# Runs the prototype under Sway without a screen and prints what it costs.
# measure.sh <prototype> <video> <seconds> <WxH> <picture folder> <mode:fit>...
set -u
bin=$1 video=$2 secs=$3 size=$4 pics=$5; shift 5
run=$(mktemp -d); export XDG_RUNTIME_DIR=$run; chmod 700 "$run"
printf 'output HEADLESS-1 resolution %s\noutput * bg #a02020 solid_color\n' "$size" > "$run/conf"
env -u WAYLAND_DISPLAY -u DISPLAY WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
  WLR_RENDERER=pixman sway -c "$run/conf" > "$run/sway.log" 2>&1 & sway=$!
for _ in $(seq 50); do [ -S "$run/wayland-1" ] && break; sleep 0.1; done
sleep 0.5; export WAYLAND_DISPLAY=wayland-1
ticks() { awk '{print $14+$15}' "/proc/$1/stat"; }
for m in "$@"; do
  "$bin" "${m%:*}" "${m#*:}" "$video" > "$run/out" 2>&1 & p=$!
  sleep 4
  if ! kill -0 $p 2>/dev/null; then echo "$m: ended early"; tail -5 "$run/out"; continue; fi
  a=$(ticks $p); b=$(ticks $sway); sleep "$secs"; c=$(ticks $p); d=$(ticks $sway)
  grim "$pics/${m/:/-}.png"
  awk -v m="$m" -v cpu=$((c-a)) -v sw=$((d-b)) -v s="$secs" '/^Pss:/{p=$2}/^Private_/{u+=$2}/^Pss_Shmem/{h=$2}
    END{printf "%-15s %5.1f MB (own %5.1f, shared frames %5.1f)  cpu %5.1f%%  sway %5.1f%%\n",m,p/1024,u/1024,h/1024,cpu/s,sw/s}' "/proc/$p/smaps_rollup"
  tail -1 "$run/out"; grep renderer "$run/out"
  kill $p; wait $p 2>/dev/null
done
kill $sway; wait $sway 2>/dev/null; rm -r "$run"
