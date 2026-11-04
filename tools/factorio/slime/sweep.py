#!/usr/bin/env python3
"""Run every variant on the same seeds, a few colonies at a time, each on its own server.

    sweep.py <out dir> [--seeds 1-8] [--minutes 60] [--jobs 12] [--only a,b]
"""
import argparse
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
VARIANTS = {
    "base": ("loops.py", []),
    "nohop": ("loops.py", ["--hop", "0"]),
    "still": ("loops.py", ["--writhe", "0"]),
    "writhe": ("loops.py", ["--writhe", "0.5"]),
    "immortal": ("loops.py", ["--die", "0"]),
    "tunnel": ("loops.py", ["--tunnel", "3"]),
    "align": ("loops.py", ["--align", "3"]),
    "split": ("loops.py", ["--splitter", "3", "--align", "3"]),
    "reverse": ("loops.py", ["--reverse", "1"]),
    "pinch": ("loops.py", ["--pinch", "250"]),
    "tier": ("loops.py", ["--tier", "1"]),
    "chest": ("loops.py", ["--chest", "5"]),
    "far": ("loops.py", ["--home-dist", "120", "--radius", "300"]),
    "tight": ("loops.py", ["--budget", "100", "--income", "0.15"]),
    "lean": ("loops.py", ["--fill", "0.2"]),
    "calm": ("loops.py", ["--writhe", "0.5", "--calm", "1"]),
    "hypha": ("brain.py", []),
    # sweep 2 (Nauvis, after the space platform): the dilution fix, feeder lines, steam power
    "void": ("loops.py", ["--dilute", "20"]),
    "void-feed": ("loops.py", ["--dilute", "20", "--feeders", "1"]),
    "void-feed-wobble": ("loops.py", ["--dilute", "20", "--feeders", "1", "--feeder-wobble", "3"]),
    "steam": ("steam.py", ["--dilute", "20"]),
    "steam-feed": ("steam.py", ["--dilute", "20", "--feeders", "1"]),
    "steam-feed-wobble": ("steam.py", ["--dilute", "20", "--feeders", "1", "--feeder-wobble", "3"]),
    "steam-feed-tier": ("steam.py", ["--dilute", "20", "--feeders", "1", "--tier", "1"]),
    # sweep 2, stage 2: fixes from the stage-1 review, and their ablations
    "void-feed-room": ("loops.py", ["--dilute", "20", "--feeders", "1", "--room-seek", "1"]),
    "steam-fix": ("steam.py", ["--dilute", "20", "--coal-sizing", "1", "--stop-dark", "1", "--rescue", "10"]),
    "steam-feed-fix": ("steam.py", ["--dilute", "20", "--feeders", "1", "--coal-sizing", "1", "--stop-dark", "1", "--rescue", "10"]),
    "steam-feed-rescue": ("steam.py", ["--dilute", "20", "--feeders", "1", "--rescue", "10"]),
    "steam-feed-size": ("steam.py", ["--dilute", "20", "--feeders", "1", "--coal-sizing", "1", "--stop-dark", "1"]),
    # the belt budget: S's balance between tidy and sprawling, on the fixed steam-feed colony
    "steam-feed-fix-tidy": ("steam.py", ["--dilute", "20", "--feeders", "1", "--coal-sizing", "1", "--stop-dark", "1", "--rescue", "10",
                                         "--income", "0.25"]),
    "steam-feed-fix-sprawl": ("steam.py", ["--dilute", "20", "--feeders", "1", "--coal-sizing", "1", "--stop-dark", "1", "--rescue", "10",
                                           "--income", "1.0"]),
    # sweep 3: a biter swarm builds the colony by hand (swarm.py), against the same brain with free belts
    "swarm": ("swarm.py", []),
    "swarm-nospore": ("swarm.py", ["--spores", "0"]),
    "swarm-kit": ("swarm.py", ["--kit", "200"]),
    "swarm-big": ("swarm.py", ["--biters", "10", "--biter-cap", "16"]),
    "swarm-still": ("swarm.py", ["--writhe", "0"]),
    "swarm-deep": ("swarm.py", ["--backlog", "150"]),
    "swarm-shallow": ("swarm.py", ["--backlog", "25"]),
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--seeds", default="1-8")
    ap.add_argument("--minutes", type=float, default=60)
    ap.add_argument("--jobs", type=int, default=12)
    ap.add_argument("--only", default="")
    ap.add_argument("--extra", default="", help="flags added to every run, space separated")
    args = ap.parse_args()
    lo, hi = map(int, args.seeds.split("-"))
    names = args.only.split(",") if args.only else list(VARIANTS)
    queue = [(n, s) for s in range(lo, hi + 1) for n in names]
    running, free = [], list(range(args.jobs))
    tries = {}
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
    while queue or running:
        for job in list(running):
            if job["proc"].poll() is not None:
                pid = open(job["dir"] + "/server.pid").read().strip()
                subprocess.run(["kill", pid], stderr=subprocess.DEVNULL)
                # the server saves on exit and holds its ports until it's gone; a slot is only free after that
                for _ in range(600):
                    if subprocess.run(["kill", "-0", pid], stderr=subprocess.DEVNULL).returncode != 0:
                        break
                    time.sleep(0.5)
                running.remove(job)
                free.append(job["slot"])
                print(time.strftime("%H:%M"), "done", job["name"], job["seed"], "rc", job["proc"].returncode, flush=True)
        while queue and free:
            name, seed = queue.pop(0)
            slot = free.pop()
            run = os.path.join(os.path.abspath(args.out), name, str(seed))
            if os.path.exists(run + "/brain.out") and "\"tick\"" in open(run + "/brain.out").read()[-4000:]:
                free.append(slot)
                continue  # finished in an earlier sweep
            os.makedirs(run, exist_ok=True)
            subprocess.run([HERE + "/run.sh", run, str(seed), str(20 + slot)], check=True)
            for _ in range(120):
                log = open(run + "/server.log").read() if os.path.exists(run + "/server.log") else ""
                if "Starting RCON" in log or "Goodbye" in log:
                    break
                time.sleep(0.5)
            if "Starting RCON" not in log:
                print(time.strftime("%H:%M"), "server failed", name, seed, "slot", slot, flush=True)
                tries[(name, seed)] = tries.get((name, seed), 0) + 1
                if tries[(name, seed)] < 3:
                    queue.append((name, seed))  # try again later, on another slot
                free.insert(0, slot)  # this slot goes to the back of the line
                continue
            script, extra = VARIANTS[name]
            cmd = [sys.executable, "-I", "-u", os.path.join(HERE, script), run, "--seed", str(seed), "--minutes", str(args.minutes),
                   "--port", str(27015 + 20 + slot)] + extra + args.extra.split()
            out = open(run + "/brain.out", "w")
            proc = subprocess.Popen(["timeout", "2400"] + cmd, stdout=out, stderr=subprocess.STDOUT, env=env)
            running.append({"proc": proc, "dir": run, "slot": slot, "name": name, "seed": seed})
        time.sleep(5)


if __name__ == "__main__":
    main()
