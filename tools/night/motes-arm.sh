#!/usr/bin/env bash
# Supervises one motes search arm until the deadline (epoch seconds):
# restarts on crash, kills a run whose heartbeat is quiet for 15 minutes.
# usage: motes-arm.sh <motes binary> <dir> <deadline> [search args...]
set -u
bin=$1; dir=$2; deadline=$3; shift 3
mkdir -p "$dir"
while [ "$(date +%s)" -lt "$deadline" ]; do
  left=$(( deadline - $(date +%s) ))
  hours=$(python3 -c "print(max(0.01, $left/3600))")
  started=$(date +%s)
  "$bin" search "$dir" --hours "$hours" "$@" >>"$dir/log.txt" 2>&1 &
  pid=$!
  echo "$(date) started $pid" >>"$dir/log.txt"
  while kill -0 "$pid" 2>/dev/null; do
    sleep 60
    hb=$started
    [ -f "$dir/heartbeat" ] && hb=$(( $(stat -c %Y "$dir/heartbeat") > started ? $(stat -c %Y "$dir/heartbeat") : started ))
    if [ $(( $(date +%s) - hb )) -gt 900 ]; then
      echo "$(date) stalled; killing $pid" >>"$dir/log.txt"
      kill -9 "$pid"
    fi
  done
  wait "$pid"; code=$?
  echo "$(date) $pid exited $code" >>"$dir/log.txt"
  [ "$(date +%s)" -ge "$deadline" ] && break
  grep -q "disk cap" "$dir/log.txt" && break
  sleep 10
done
