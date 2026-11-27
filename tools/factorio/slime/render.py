#!/usr/bin/env python3
"""Replay a logged colony in the graphical client and encode a video.

    render.py <run dir> <out.mp4> [--seconds 90] [--fps 24] [--until-minutes M]

The client is single-player, so a slow frame only slows capture. Holds the GPU lock while it runs.
"""
import argparse
import json
import math
import os
import shutil
import subprocess
import time

ap = argparse.ArgumentParser()
ap.add_argument("run")
ap.add_argument("out")
ap.add_argument("--seconds", type=float, default=90)
ap.add_argument("--fps", type=int, default=24)
ap.add_argument("--until-minutes", type=float, default=None)
ap.add_argument("--still", action="store_true", help="one frame at the end, for checking")
ap.add_argument("--timeout", type=int, default=3000)
ap.add_argument("--speed", type=float, default=16)
ap.add_argument("--desktop", action="store_true", help="show the client window on the desktop instead of a private headless Weston")
ap.add_argument("--close", type=float, nargs=2, metavar=("FROM", "TO"), help="game minutes: stay on the busiest patch, zoomed in")
args = ap.parse_args()
run = os.path.abspath(args.run)
WESTON = os.environ.get("WESTON", os.path.expanduser("~/.cache/factorio-dev/weston/bin/weston"))
factorio = os.environ.get("FACTORIO", os.path.expanduser("~/.cache/factorio-dev/factorio/bin/x64/factorio"))

ops = [json.loads(line) for line in open(f"{run}/ops.jsonl")]
last_tick = ops[-1]["tick"]


def stats_lines(path):
    """Stats records, skipping a final line torn by older runs."""
    out = []
    for line in open(path):
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


for rec in stats_lines(f"{run}/stats.jsonl"):
    last_tick = max(last_tick, rec["tick"])
end = int(args.until_minutes * 3600) if args.until_minutes else last_tick

# Camera: the box of everything built so far, eased, never zooming back in.
points = []
for rec in ops:
    for op in rec["ops"]:
        if op[0] in ("b", "u", "i"):
            points.append((rec["tick"], op[2], op[3]))
        elif op[0] == "m":
            points.append((rec["tick"], op[3], op[4]))
points.sort()
frames = max(1, int(args.seconds * args.fps))
every = max(1, end // frames)
cam, i = [], 0
x0 = y0 = 1e9
x1 = y1 = -1e9
cx = cy = zoom = None
for f in range(frames + 1):
    t = f * every
    while i < len(points) and points[i][0] <= t + 600:
        _, x, y = points[i]
        x0, y0, x1, y1 = min(x0, x), min(y0, y), max(x1, x), max(y1, y)
        i += 1
    if x0 > x1:
        cam.append([0, 0, 1])
        continue
    tx, ty = (x0 + x1) / 2, (y0 + y1) / 2
    # 32 px per tile at zoom 1
    tz = min(1920 / 32 / (x1 - x0 + 24), 1080 / 32 / (y1 - y0 + 24), 1.0)
    if zoom is None:
        cx, cy, zoom = tx, ty, tz
    k = min(1, 8 * every / 3600 / max(1, end / 3600 / 10))
    cx, cy, zoom = cx + (tx - cx) * k, cy + (ty - cy) * k, min(zoom, zoom + (tz - zoom) * k)
    cam.append([round(cx, 1), round(cy, 1), round(zoom, 3)])
start_frame = 0
if args.close:
    t0, t1 = int(args.close[0] * 3600), int(args.close[1] * 3600)
    where = {}
    heat = {}
    for rec in ops:
        for op in rec["ops"]:
            if op[0] in ("b", "u", "i"):
                where[op[1]] = (op[2], op[3])
            if op[0] == "d" and t0 <= rec["tick"] <= t1 and op[1] in where:
                x, y = where[op[1]]
                cell = (int(x // 16), int(y // 9))
                heat[cell] = heat.get(cell, 0) + 1
    cell = max(heat, key=heat.get)
    every = max(1, (t1 - t0) // frames)
    start_frame = t0 // every
    cam = [[cell[0] * 16 + 8, cell[1] * 9 + 4.5, 1.0]] * (frames + 1)
    end = t1
    print("close on", cell[0] * 16 + 8, cell[1] * 9 + 4.5, "with", heat[cell], "turns")
if args.still:
    every = end
    cam = [[0, 0, 1], cam[-1]]
    frames = 1

mods = f"{run}/render/mods"
shutil.rmtree(f"{run}/render", ignore_errors=True)
os.makedirs(f"{run}/render/data")
shutil.copytree(f"{run}/mods", mods)  # the run's own copy of the mod, as it was when it ran
lines = ["return {ops = {"]
for rec in ops:
    if rec["tick"] <= end:
        lines.append("[%d]=%s," % (rec["tick"], json.dumps(json.dumps(rec["ops"], separators=(",", ":")))))
lines.append("},check={")
for rec in stats_lines(f"{run}/stats.jsonl"):
    lines.append("[%d]=true," % rec["tick"])
lines.append("},")
lines.append("speed=%g,start=%d,every=%d,cam=%s}" % (args.speed, start_frame, every, json.dumps(json.dumps(cam, separators=(",", ":")))))
open(f"{mods}/slime_colony/replay.lua", "w").write("\n".join(lines))
open(f"{run}/render/config.ini", "w").write(f"[path]\nread-data=__PATH__executable__/../../data\nwrite-data={run}/render/data\n[other]\nautosave-interval=0\n")

libs = subprocess.run("nix-shell -p libx11 libxext libxcursor libxinerama libxrandr libxi libxrender libxfixes libGL libxkbcommon wayland alsa-lib "
                      "--run 'echo $NIX_LDFLAGS'", shell=True, capture_output=True, text=True).stdout
ld = ":".join(p[2:] for p in libs.split() if p.startswith("-L"))
env = dict(os.environ, SDL_AUDIODRIVER="dummy", LD_LIBRARY_PATH=ld)
weston = None
if not args.desktop:
    # A private headless Weston on the real GPU keeps the client's window off S's desktop.
    if not os.path.exists(WESTON):
        subprocess.run(["nix", "build", "nixpkgs#weston", "-o", os.path.dirname(os.path.dirname(WESTON))], check=True)
    xdg = f"{run}/render/xdg"
    os.makedirs(xdg, mode=0o700)
    wenv = {k: v for k, v in env.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    wenv["XDG_RUNTIME_DIR"] = xdg
    weston = subprocess.Popen([WESTON, "--backend=headless", "--renderer=gl", "--socket=wayland-factorio", "--width=1280", "--height=720",
                               "--idle-time=0"], env=wenv, stdout=open(f"{run}/render/weston.log", "w"), stderr=subprocess.STDOUT,
                              stdin=subprocess.DEVNULL)
    for _ in range(50):
        if os.path.exists(f"{xdg}/wayland-factorio"):
            break
        time.sleep(0.2)
    else:
        raise SystemExit("headless weston did not start; see render/weston.log")
    env = dict(wenv, WAYLAND_DISPLAY="wayland-factorio", SDL_VIDEODRIVER="wayland")
log = open(f"{run}/render/client.log", "w")
proc = subprocess.Popen(["flock", "-w", "600", os.environ.get("GPU_LOCK", "/tmp/gpu.lock"), factorio, "-c", f"{run}/render/config.ini", "--mod-directory", mods,
                         "--load-game", f"{run}/start.zip", "--disable-audio", "--window-size", "1280x720"], env=env, stdout=log, stderr=log)
output = f"{run}/render/data/script-output"
start = time.time()
try:
    while time.time() - start < args.timeout and not os.path.exists(f"{output}/done.txt"):
        if proc.poll() is not None:
            raise SystemExit("client exited; see render/client.log")
        time.sleep(2)
finally:
    subprocess.run(["pkill", "-P", str(proc.pid)])
    proc.terminate()
    proc.wait()
    if weston:
        weston.terminate()
        weston.wait()
pics = sorted(os.listdir(f"{output}/frames"))
live = {d["tick"]: (d["made"], d["used"]) for d in stats_lines(f"{run}/stats.jsonl")}
same = 0
for line in open(f"{output}/check.txt"):
    tick, made, used = map(int, line.split())
    if live[tick] == (made, used):
        same += 1
    else:
        print("replay differs at", tick, "live", live[tick], "replay", (made, used))
print("replay matched live at", same, "of", len(live), "ticks")
print("frames", len(pics), "in %.0fs" % (time.time() - start))
if args.still:
    shutil.copy(f"{output}/frames/{pics[-1]}", args.out)
else:
    subprocess.run(["nix-shell", "-p", "ffmpeg", "--run", f"ffmpeg -y -loglevel error -framerate {args.fps} -pattern_type glob -i '{output}/frames/*.jpg' "
                    f"-vf scale=1920:-2 -c:v libx264 -pix_fmt yuv420p -crf 23 '{args.out}'"], check=True)
shutil.rmtree(f"{output}/frames")
