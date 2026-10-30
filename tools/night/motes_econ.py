#!/usr/bin/env python3
"""Summarise motes evolve runs: what each economy evolved, and gene
trajectories for the long runs. Writes summary.json and an HTML fragment.

motes_econ.py <motes dir> <out.json> <out.html>
"""
import html
import json
import os
import sys

root, out_json, out_html = sys.argv[1], sys.argv[2], sys.argv[3]
GENES = ['thrust', 'drive', 'chemotaxis', 'bite', 'radius', 'n_mem', 'uptake', 'divide_at', 'muscle_amp']


def load(d):
    p = os.path.join(d, 'trajectory.jsonl')
    if not os.path.exists(p):
        return []
    rows = []
    for line in open(p):
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    return rows


def late(rows, frac=0.2):
    """Means over the last `frac` of a trajectory."""
    tail = rows[int(len(rows) * (1 - frac)):] or rows[-1:]
    g = {k: sum(r['genes'].get(k, [0.0])[0] for r in tail) / len(tail) for k in GENES}
    g['cells'] = sum(r['cells'] for r in tail) / len(tail)
    g['turnover'] = sum(r['births'] for r in tail) / max(1, sum(r['cells'] for r in tail))
    g['hue_bins'] = sum(r['hue_bins'] for r in tail) / len(tail)
    g['generation'] = tail[-1]['generation']
    g['step'] = tail[-1]['step']
    return g


summary = {'econ': {}, 'long': {}}
econ_dir = os.path.join(root, 'econ')
for name in sorted(os.listdir(econ_dir)) if os.path.isdir(econ_dir) else []:
    rows = load(os.path.join(econ_dir, name))
    if rows:
        summary['econ'][name] = {'start': late(rows[:3], 1.0), 'end': late(rows)}
long_dir = os.path.join(root, 'long')
for name in sorted(os.listdir(long_dir)) if os.path.isdir(long_dir) else []:
    rows = load(os.path.join(long_dir, name))
    if rows:
        summary['long'][name] = {
            'steps': [r['step'] for r in rows],
            'cells': [r['cells'] for r in rows],
            'genes': {k: [r['genes'].get(k, [0.0])[0] for r in rows] for k in GENES},
            'hue_bins': [r['hue_bins'] for r in rows],
        }
json.dump(summary, open(out_json, 'w'))


def spark(vals, w=220, h=36):
    if not vals:
        return ''
    lo, hi = min(vals), max(vals)
    span = (hi - lo) or 1
    pts = ' '.join(f'{i * w / max(1, len(vals) - 1):.1f},{h - 3 - (v - lo) / span * (h - 6):.1f}' for i, v in enumerate(vals))
    return (f'<svg viewBox="0 0 {w} {h}" width="100%" preserveAspectRatio="none" role="img">'
            f'<polyline points="{pts}" fill="none" stroke="currentColor" stroke-width="1.5"/></svg>')


parts = []
if summary['econ']:
    rows = []
    for name, v in summary['econ'].items():
        g, t, p = name.split('_')
        s, e = v['start'], v['end']
        def d(k, fmt='{:.2f}'):
            return f"{fmt.format(e[k])} <span class='delta'>({e[k] - s[k]:+.2f})</span>"
        rows.append(f"<tr><td>{g[1:]}</td><td>{t[1:]}</td><td>{p[1:]}</td><td>{e['cells']:.0f}</td>"
                    f"<td>{d('thrust')}</td><td>{d('chemotaxis')}</td><td>{d('bite')}</td><td>{d('radius')}</td>"
                    f"<td>{e['generation']:.0f}</td></tr>")
    parts.append('<h2>What each economy evolved</h2><p class="k">Each row is one world started from 300 random cells and run '
                 '300k steps with mutation on. Values are population means over the last fifth of the run, with the change '
                 'from the start in brackets. Thrust is jet strength (0–8), chemotaxis the receptor gain (−4 avoids food, +4 '
                 'seeks it), bite the energy drained from touched cells (0–2), radius the body size.</p>'
                 '<div class="tbl"><table><tr><th>Food growth</th><th>Jet cost</th><th>Patchiness</th><th>Cells</th>'
                 '<th>Thrust</th><th>Chemotaxis</th><th>Bite</th><th>Radius</th><th>Generations</th></tr>'
                 + ''.join(rows) + '</table></div>')
if summary['long']:
    cards = []
    for name, v in summary['long'].items():
        lines = ''.join(f"<div class='k'>{html.escape(k)}: {v['genes'][k][0]:.2f} → {v['genes'][k][-1]:.2f}</div>{spark(v['genes'][k])}"
                        for k in ['thrust', 'chemotaxis', 'bite', 'radius'])
        cards.append(f"<article class='world'><h3>{html.escape(name)} <span class='score'>{v['steps'][-1]:,} steps</span></h3>"
                     f"<figure><img src='long/{html.escape(name)}/world.gif' alt='{html.escape(name)} timelapse'></figure>"
                     f"<div class='k'>cells: {v['cells'][-1]}</div>{spark(v['cells'])}{lines}</article>")
    parts.append('<h2>Long runs</h2><p class="k">Three worlds run for up to a million steps. The timelapse covers the whole run; '
                 'the lines are population means of each gene over time.</p><div class="plates">' + ''.join(cards) + '</div>')
open(out_html, 'w').write('\n'.join(parts))
print('econ', len(summary['econ']), 'long', len(summary['long']))
