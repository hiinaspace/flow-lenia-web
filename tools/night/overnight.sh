#!/usr/bin/env bash
# Supervises one search arm until the deadline (epoch seconds): adopts an
# already-running search for the same directory, restarts on crash, and
# kills a run whose evals.jsonl, replicates.jsonl and heartbeat have all been quiet for
# 15 minutes (elite replication writes only the latter; calibration and
# replication also touch heartbeat). Each (re)start gets a fresh 15 minutes.
set -u
bin=$1; dir=$2; arm=$3; deadline=$4; shift 4
mkdir -p "$dir"
newest() {
  local t=0 f m
  for f in "$dir/evals.jsonl" "$dir/replicates.jsonl" "$dir/heartbeat"; do
    [ -f "$f" ] && m=$(stat -c %Y "$f") && [ "$m" -gt "$t" ] && t=$m
  done
  # A process gets the full grace period from its own start.
  [ "${started:-0}" -gt "$t" ] && t=$started
  echo "$t"
}
while [ "$(date +%s)" -lt "$deadline" ]; do
  started=$(date +%s)
  pid=$(ps -eo pid,args | awk -v d="$dir" '$2 ~ /search/ && $3 == d {print $1; exit}')
  if [ -z "$pid" ]; then
    left=$(( deadline - $(date +%s) ))
    hours=$(python3 -c "print(max(0.01, $left/3600))")
    "$bin" "$dir" "$arm" --hours "$hours" "$@" >>"$dir/log.txt" 2>&1 &
    pid=$!
    echo "$(date) started $pid" >>"$dir/log.txt"
  else
    echo "$(date) adopted $pid" >>"$dir/log.txt"
  fi
  while kill -0 "$pid" 2>/dev/null; do
    sleep 60
    if [ $(( $(date +%s) - $(newest) )) -gt 900 ]; then
      echo "$(date) stalled; killing $pid" >>"$dir/log.txt"
      kill -9 "$pid"
    fi
  done
  echo "$(date) $pid ended" >>"$dir/log.txt"
  # A clean finish (deadline reached) leaves nothing to restart.
  [ "$(date +%s)" -ge "$deadline" ] && break
  tail -1 "$dir/log.txt" | grep -q "disk cap" && break
  sleep 10
done
