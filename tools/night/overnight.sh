#!/usr/bin/env bash
# Supervises one search arm: restarts on crash or a 10-minute stall in
# evals.jsonl, until the deadline (epoch seconds).
set -u
bin=$1; dir=$2; arm=$3; deadline=$4; shift 4
mkdir -p "$dir"
while [ "$(date +%s)" -lt "$deadline" ]; do
  left=$(( deadline - $(date +%s) ))
  hours=$(python3 -c "print(max(0.01, $left/3600))")
  "$bin" "$dir" "$arm" --hours "$hours" "$@" >>"$dir/log.txt" 2>&1 &
  pid=$!
  while kill -0 $pid 2>/dev/null; do
    sleep 60
    if [ -f "$dir/evals.jsonl" ] && [ $(( $(date +%s) - $(stat -c %Y "$dir/evals.jsonl") )) -gt 600 ]; then
      echo "$(date) stalled; killing $pid" >>"$dir/log.txt"
      kill -9 $pid
    fi
  done
  wait $pid; code=$?
  echo "$(date) exited $code" >>"$dir/log.txt"
  [ $code -eq 0 ] && break
  sleep 10
done
