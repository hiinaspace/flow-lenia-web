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
# Each stage of the sweep lives in its own econ* directory; key worlds as stage/name.
for stage in sorted(d for d in os.listdir(root) if d.startswith('econ') and os.path.isdir(os.path.join(root, d))):
    for name in sorted(os.listdir(os.path.join(root, stage))):
        rows = load(os.path.join(root, stage, name))
        if rows:
            phys = json.load(open(os.path.join(root, stage, name, 'phys.in.json')))
            summary['econ'][f'{stage}/{name}'] = {'start': late(rows[:3], 1.0), 'end': late(rows), 'phys': phys}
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
STAGES = {
    'econ': 'Stage 1: food growth × jet cost × patchiness, one strength gene for all jets',
    'econ-drive': 'Stage 2: same, with a separate gene for receptor-driven jets',
    'econ-drift': 'Stage 3: concentrated food patches that drift (fast regrowth)',
    'econ-sparse': 'Stage 4: drifting patches, slower regrowth, lower drag',
}
for stage, title in STAGES.items():
    names = [k for k in summary['econ'] if k.split('/')[0] == stage]
    if not names:
        continue
    rows = []
    for key in names:
        v = summary['econ'][key]
        s, e, p = v['start'], v['end'], v['phys']
        def d(k):
            return f"{e[k]:.2f} <span class='delta'>({e[k] - s[k]:+.2f})</span>"
        knobs = (f"growth {p['food_growth']} · jet cost {p['thrust_cost']} · patchiness {p['patchiness']}"
                 f"{' · drift ' + str(p.get('patch_drift', 0)) if p.get('patch_drift') else ''}"
                 f"{' · drag ' + str(p['drag_n']) if p['drag_n'] != 1.0 else ''}")
        drive = d('drive') if p.get('drive_gene') else '—'
        rows.append(f"<tr><td>{html.escape(knobs)}</td><td>{e['cells']:.0f}</td><td>{d('thrust')}</td><td>{drive}</td>"
                    f"<td>{d('chemotaxis')}</td><td>{d('bite')}</td><td>{d('radius')}</td><td>{e['generation']:.0f}</td></tr>")
    parts.append(f'<h3>{html.escape(title)}</h3><div class="tbl"><table><tr><th>World</th><th>Cells</th><th>Fixed jet</th>'
                 '<th>Drive</th><th>Chemotaxis</th><th>Bite</th><th>Radius</th><th>Gen</th></tr>' + ''.join(rows) + '</table></div>')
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
