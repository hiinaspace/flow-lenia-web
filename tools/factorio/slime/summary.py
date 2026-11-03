#!/usr/bin/env python3
"""Table of a sweep: one row per variant, medians over seeds.

    summary.py <sweep dir>
"""
import json
import os
import statistics
import sys

root = sys.argv[1]
rows = []
for name in sorted(os.listdir(root)):
    runs = []
    for seed in sorted(os.listdir(os.path.join(root, name)), key=int):
        path = os.path.join(root, name, seed, "stats.jsonl")
        if not os.path.exists(path):
            continue
        stats = []
        for line in open(path):
            try:
                stats.append(json.loads(line))
            except ValueError:
                pass  # older runs appended a final line through a second handle and could tear it
        last = stats[-1]
        minutes = float(os.environ.get("MINUTES", 60))
        if last["tick"] < 3600 * (minutes - 1) or "game_broken" not in last:
            runs.append(None)
            continue
        before = [s for s in stats if s["tick"] <= last["tick"] - 72000]
        recent = (last["used"] - before[-1]["used"]) if before else last["used"]
        first = next((s["tick"] / 3600 for s in stats if s["used"] > 0), None)
        c = last["counts"]
        motion = sum(c.get(k, 0) for k in ("bulge", "unbulge", "hop", "tunnel", "tide", "turn_cycle", "turn_shortcut", "turn_across", "reverse", "valve_open"))
        runs.append({"used": last["used"], "recent": recent, "alive": recent > 0, "first": first, "belts": last["belts"],
                     "machines": sum(last["machines"].values()), "ground": last["ground"], "motion": motion,
                     "failed": c.get("failed_ops", 0) - c.get("fail_spit", 0), "broken": last.get("game_broken", 0),
                     "mix": statistics.mean(last.get("mix_bits") or [0]), "lines": last.get("lines", 0),
                     "line_share": last.get("line_tiles", 0) / max(1, last.get("line_tiles", 0) + last["belts"]),
                     "plants": last.get("plants", 0), "poles": last.get("poles", 0),
                     "fed": last.get("plates_fed", 0) / max(1, last.get("plates_fed", 0) + last.get("plates_loop", 0)),
                     "ore": statistics.mean(s.get("ore_on_loops", 0) for s in stats[-4:])})
    done = [r for r in runs if r]
    if not done:
        continue
    med = lambda k: statistics.median(r[k] for r in done)
    firsts = [r["first"] for r in done if r["first"] is not None]
    rows.append((name, len(done), med("used"), min(r["used"] for r in done), max(r["used"] for r in done),
                 sum(r["alive"] for r in done), statistics.median(firsts) if firsts else None, med("belts"), med("machines"),
                 med("ground"), med("motion"), sum(r["failed"] for r in done), [r["used"] for r in done],
                 med("mix"), med("line_share"), med("lines"), med("plants"), med("poles"), sum(1 for r in done if r["broken"]), med("fed"), med("ore")))
print("| Variant | Runs | Packs median | Min-max | Alive | First pack, min | Belts | Machines | Ground items | Motion ops | Failed ops "
      "| Loop mix, bits | Line share | Lines | Plates via lines | Ore share on loops | Plants | Poles | Broken runs | Per seed |")
print("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|---|")
for r in sorted(rows, key=lambda r: -r[2]):
    first = "%.0f" % r[6] if r[6] is not None else "-"
    print("| %s | %d | %.0f | %d-%d | %d | %s | %.0f | %.0f | %.0f | %.0f | %d | %.2f | %.2f | %.0f | %.2f | %.2f | %.0f | %.0f | %d | %s |"
          % (r[0], r[1], r[2], r[3], r[4], r[5], first, r[7], r[8], r[9], r[10], r[11], r[13], r[14], r[15], r[19], r[20], r[16], r[17], r[18], r[12]))
