#!/usr/bin/env python3
"""Replay a logged colony on a headless server, with no screenshots, and compare pack counts with the live run.

    replaycheck.py <run dir> [--port 27140]

Tells a drifting replay apart from a drifting client: if this matches and render.py doesn't, the
graphical client is the difference.
"""
import argparse
import json
import os
import shutil
import subprocess
import time


def stats_lines(path):
    out = []
    for line in open(path):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


ap = argparse.ArgumentParser()
ap.add_argument("run")
ap.add_argument("--port", type=int, default=27140)
ap.add_argument("--timeout", type=int, default=1800)
ap.add_argument("--speed", type=float, default=1000)
args = ap.parse_args()
run = os.path.abspath(args.run)
factorio = os.environ.get("FACTORIO", os.path.expanduser("~/.cache/factorio-dev/factorio/bin/x64/factorio"))
here = f"{run}/replaycheck"
shutil.rmtree(here, ignore_errors=True)
os.makedirs(f"{here}/data")
shutil.copytree(f"{run}/mods", f"{here}/mods")
live = {d["tick"]: (d["made"], d["used"]) for d in stats_lines(f"{run}/stats.jsonl")}
lines = ["return {ops = {"]
for line in open(f"{run}/ops.jsonl"):
    rec = json.loads(line)
    lines.append("[%d]=%s," % (rec["tick"], json.dumps(json.dumps(rec["ops"], separators=(",", ":")))))
lines.append("},check={" + "".join("[%d]=true," % t for t in live) + "},")
lines.append('speed=%g,' % args.speed + 'start=0,every=1000000000,cam="[]"}')
open(f"{here}/mods/slime_colony/replay.lua", "w").write("\n".join(lines))
open(f"{here}/config.ini", "w").write(f"[path]\nread-data=__PATH__executable__/../../data\nwrite-data={here}/data\n")
shutil.copy(f"{run}/server.json", f"{here}/server.json")
log = open(f"{here}/server.log", "w")
# a server overwrites the save it started from when it exits, so it gets a copy
shutil.copy(f"{run}/start.zip", f"{here}/start.zip")
proc = subprocess.Popen([factorio, "-c", f"{here}/config.ini", "--mod-directory", f"{here}/mods", "--start-server", f"{here}/start.zip",
                         "--server-settings", f"{here}/server.json", "--port", str(args.port + 7000)], stdout=log, stderr=log, stdin=subprocess.DEVNULL)
check = f"{here}/data/script-output/check.txt"
start = time.time()
try:
    while time.time() - start < args.timeout:
        if proc.poll() is not None:
            raise SystemExit("server exited; see replaycheck/server.log")
        if os.path.exists(check) and sum(1 for _ in open(check)) >= len(live):
            break
        time.sleep(2)
finally:
    proc.terminate()
    proc.wait()
same = 0
for line in open(check):
    tick, made, used = map(int, line.split())
    if live[tick] == (made, used):
        same += 1
    else:
        print("replay differs at", tick, "live", live[tick], "replay", (made, used))
print("headless replay matched live at", same, "of", len(live), "ticks, in %.0fs" % (time.time() - start))
