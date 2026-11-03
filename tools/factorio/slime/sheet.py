#!/usr/bin/env python3
"""A blinded contact sheet: the last frame of chosen seeds for each cell, cells shuffled and named by letter.

    sheet.py <sweep runs dir> <out dir> --cells a,b,c --seeds 1,2,3 [--blind-seed 7]

Writes sheet.jpg (rows are seeds, columns are letters) and key.txt (letter -> cell), so the look can be
judged before knowing which cell is which.
"""
import argparse
import os
import random
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ap = argparse.ArgumentParser()
ap.add_argument("runs")
ap.add_argument("out")
ap.add_argument("--cells", required=True)
ap.add_argument("--seeds", required=True)
ap.add_argument("--blind-seed", type=int, default=7)
args = ap.parse_args()
cells, seeds = args.cells.split(","), args.seeds.split(",")
order = cells[:]
random.Random(args.blind_seed).shuffle(order)
letters = {c: chr(ord("A") + i) for i, c in enumerate(order)}
os.makedirs(args.out, exist_ok=True)
tiles = []
for seed in seeds:
    for cell in order:
        run = os.path.join(args.runs, cell, seed)
        still = os.path.join(args.out, f"{letters[cell]}-{seed}.jpg")
        if not os.path.exists(still):
            r = subprocess.run([sys.executable, "-I", os.path.join(HERE, "render.py"), run, still, "--still", "--speed", "64"],
                               capture_output=True, text=True)
            if r.returncode != 0 or not os.path.exists(still):
                print("no still for", cell, seed, r.stdout[-300:], r.stderr[-300:])
                continue
        tiles.append((still, f"{letters[cell]} seed {seed}"))
open(os.path.join(args.out, "key.txt"), "w").write("".join(f"{letters[c]} {c}\n" for c in cells))
cmd = "montage " + " ".join(f"-label '{label}' '{path}'" for path, label in tiles)
cmd += f" -tile {len(order)}x -geometry 640x360+4+4 -pointsize 22 -background '#222' -fill white '{os.path.join(args.out, 'sheet.jpg')}'"
subprocess.run(["nix-shell", "-p", "imagemagick", "--run", cmd], check=True)
print("sheet", os.path.join(args.out, "sheet.jpg"), "key", os.path.join(args.out, "key.txt"))
