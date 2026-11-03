#!/usr/bin/env python3
"""Seed-by-seed comparison of sweep cells against their controls.

    paired.py <sweep runs dir> cell:control [cell:control ...]

For each pair: seeds better/same/worse in packs, the median difference, and the per-seed differences.
"""
import json
import os
import statistics
import sys


def final(root, cell, seed):
    path = os.path.join(root, cell, str(seed), "stats.jsonl")
    if not os.path.exists(path):
        return None
    last = None
    for line in open(path):
        try:
            last = json.loads(line)
        except ValueError:
            pass
    return last if last and "game_broken" in last else None


root = sys.argv[1]
print("| Cell | Control | Better | Same | Worse | Median difference | Per-seed difference |")
print("|---|---|--:|--:|--:|--:|---|")
for pair in sys.argv[2:]:
    cell, ctrl = pair.split(":")
    seeds = sorted(set(os.listdir(os.path.join(root, cell))) & set(os.listdir(os.path.join(root, ctrl))), key=int)
    diffs = []
    for s in seeds:
        a, b = final(root, cell, s), final(root, ctrl, s)
        if a and b:
            diffs.append(a["used"] - b["used"])
    if not diffs:
        continue
    print("| %s | %s | %d | %d | %d | %+.0f | %s |" % (cell, ctrl, sum(d > 0 for d in diffs), sum(d == 0 for d in diffs),
                                                     sum(d < 0 for d in diffs), statistics.median(diffs), diffs))
