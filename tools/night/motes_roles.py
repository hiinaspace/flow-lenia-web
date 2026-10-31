#!/usr/bin/env python3
"""Summarise seeded-role runs: did each invader establish, did each resident hold?

motes_roles.py <roles dir>   e.g. runs/motes/stage0/roles
Each pair is read over the last quarter of its trajectory, after a 30k burn-in
and 20 rare invaders. An invader "takes" above 40 cells, a resident "holds" above 40.
"""
import json
import os
import sys

root = sys.argv[1]
for cond in sorted(os.listdir(root)):
    pairs = {}
    mix = []
    for run in sorted(os.listdir(os.path.join(root, cond))):
        p = os.path.join(root, cond, run, 'trajectory.jsonl')
        if not os.path.exists(p):
            continue
        rows = [json.loads(line) for line in open(p)]
        if not rows:
            continue
        tail = rows[len(rows) * 3 // 4:]
        mean = {k: sum(r['counts'][k] for r in tail) / len(tail) for k in rows[-1]['counts']}
        last = rows[-1]
        if run.startswith('mix'):
            mix.append((run, {k: round(v) for k, v in mean.items()}, last['step'], last['kills'], last['deaths'], last['bitten'], last['grazed']))
            continue
        a, b, seed = run.split('-')
        pairs.setdefault((a, b), []).append((seed, mean[a], mean[b], last['step'], last['cells'], last['kills'], last['deaths'], last['bitten'], last['grazed']))
    print(f'== {cond}')
    for (a, b), runs in sorted(pairs.items()):
        take = sum(r[2] > 40 for r in runs)
        hold = sum(r[1] > 40 for r in runs)
        print(f'  {a:6s} resident, {b:6s} invades: invader takes {take}/{len(runs)}, resident holds {hold}/{len(runs)}; '
              f'resident {[round(r[1]) for r in runs]} invader {[round(r[2]) for r in runs]} '
              f'kills/deaths {[f"{r[5]}/{r[6]}" for r in runs]} short {[r[3] for r in runs if r[3] < 110000]}')
    for run, counts, step, kills, deaths, bt, gz in mix:
        print(f'  three-way {run}: {counts} at step {step}, kills {kills}/{deaths}, bite share {bt / (bt + gz + 1e-9):.2f}')
