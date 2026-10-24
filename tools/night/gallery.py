#!/usr/bin/env python3
"""Morning gallery: pick diverse elites per arm, export GIFs and palettes,
and write a self-contained HTML page (GIFs inlined as data URIs).

gallery.py <night dir> <out dir> [--per-arm 10] [--steps 3000] [--frames 24]
"""
import base64, json, os, subprocess, sys, html, statistics

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
night, out = sys.argv[1], sys.argv[2]
def opt(name, default):
    return type(default)(sys.argv[sys.argv.index(name) + 1]) if name in sys.argv else default
per_arm = opt('--per-arm', 8)
steps = opt('--steps', 3000)
frames = opt('--frames', 16)
os.makedirs(out, exist_ok=True)

ARMS = {
    'vanilla': ('Vanilla Flow-Lenia', 'One channel, k = 10, one global rule. MAP-Elites over the rule and fill.'),
    'multi': ('Multispecies', 'Three channels, k = 15, per-cell genomes P with mutation. MAP-Elites over the rule, fill, dt, theta_A, mixing beta and mutation rate.'),
    'forces': ('Multispecies + forces', 'As multispecies, plus momentum, gravity and pull to the centre as searchable switches.'),
    'evo': ('Stage 2: evolving worlds', 'Multispecies again, warm-started from the multispecies archive, run 4000 steps per candidate and scored for several coexisting species with sustained genome turnover (the evo objective).'),
    'particles': ('Multispecies on particles', 'As multispecies, but mass moves as genome-carrying particles that resample to cell centres every 64 steps.'),
    'multi-random': ('Random control', 'Same model class and budget as multispecies, random genomes only: what the search is measured against.'),
}

def bin_for(arm):
    d = os.path.join(ROOT, 'runs', 'bin')
    # The particles build has `export` and runs both substrates (the protocol
    # in each arm's run.json says which).
    return os.path.join(d, max((f for f in os.listdir(d) if f.startswith('search-particles')),
                                key=lambda f: os.path.getmtime(os.path.join(d, f))))

def evals(arm_dir):
    with open(os.path.join(arm_dir, 'evals.jsonl')) as f:
        return [json.loads(l) for l in f if l.strip()]

def picks_for(arm, arm_dir):
    if arm == 'multi-random':
        rows = [r for r in evals(arm_dir) if not r['metrics']['blew_up']]
        rows.sort(key=lambda r: -r['score'])
        seen, out_ = set(), []
        for r in rows:
            if r['hash'] in seen:
                continue
            seen.add(r['hash'])
            out_.append((r['hash'], r['seed'], r['score'], None))
            if len(out_) >= per_arm:
                break
        return out_
    if '--fm' in sys.argv:
        # Visually diverse picks: farthest-point sampling in DINOv2 space.
        fm = os.path.join(ROOT, 'tools', 'fm')
        env = dict(os.environ, LD_LIBRARY_PATH='/run/opengl-driver/lib')
        r = subprocess.run(['uv', 'run', 'python', 'embed.py', os.path.abspath(arm_dir), str(per_arm)],
                           cwd=fm, env=env, capture_output=True, text=True)
        if r.returncode == 0:
            return [(p['hash'], p['seed'], p['score'], p['cell']) for p in json.loads(r.stdout)]
        print('fm picks failed, falling back:', r.stderr[-500:], file=sys.stderr)
    a = json.load(open(os.path.join(arm_dir, 'archive.json')))
    cells = sorted(a['cells'].items(), key=lambda kv: -kv[1][1])
    # Diversity: at most one pick per 5x5 block of the 20x20 grid, best first.
    blocks, out_ = set(), []
    for key, (h, score, seed) in cells:
        x, y = map(int, key.split(','))
        b = (x // 5, y // 5)
        if b in blocks:
            continue
        blocks.add(b)
        out_.append((h, seed, score, key))
        if len(out_) >= per_arm:
            break
    return out_

def spark(vals, label, w=200, h=28):
    """Inline SVG sparkline with its label and last value."""
    if not vals:
        return ''
    lo, hi = min(vals), max(vals)
    span = (hi - lo) or 1
    pts = ' '.join(f'{i * w / max(1, len(vals) - 1):.1f},{h - 2 - (v - lo) / span * (h - 4):.1f}' for i, v in enumerate(vals))
    return (f'<div class="k">{html.escape(label)}: {vals[-1]:.2f} (min {lo:.2f}, max {hi:.2f})</div>'
            f'<svg width="100%" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><polyline points="{pts}" fill="none" stroke="currentColor" stroke-width="1.5"/></svg>')

def b64(path):
    with open(path, 'rb') as f:
        return base64.b64encode(f.read()).decode()


def src(path, mime):
    """Image source: a path relative to the page with --link (for a
    multi-file artifact), else an inline data URI."""
    if '--link' in sys.argv:
        return os.path.relpath(path, out)
    return f'data:{mime};base64,{b64(path)}'

sections, summary = [], []
for arm, (title, blurb) in ARMS.items():
    arm_dir = os.path.join(night, arm)
    if not os.path.exists(os.path.join(arm_dir, 'evals.jsonl')):
        continue
    rows = evals(arm_dir)
    scores = [r['score'] for r in rows]
    cells = 0
    if os.path.exists(os.path.join(arm_dir, 'archive.json')):
        cells = len(json.load(open(os.path.join(arm_dir, 'archive.json')))['cells'])
    top = sorted(scores)[-20:] if scores else [0]
    summary.append(dict(arm=arm, title=title, evals=len(rows), cells=cells,
                        median=statistics.median(scores) if scores else 0,
                        top20=statistics.mean(top), best=max(scores) if scores else 0))
    pick_json = os.path.join(out, f'{arm}-picks.json')
    if '--reuse' in sys.argv and os.path.exists(pick_json):
        saved = json.load(open(pick_json))
        sc = {r['hash']: r['score'] for r in rows}
        cellof = {}
        if os.path.exists(os.path.join(arm_dir, 'archive.json')):
            for k, (h, _, _) in json.load(open(os.path.join(arm_dir, 'archive.json')))['cells'].items():
                cellof[h] = k
        picks = [(p['hash'], int(p['seed'], 16), sc.get(p['hash'], 0), cellof.get(p['hash'])) for p in saved]
    else:
        picks = picks_for(arm, arm_dir)
    pick_json = os.path.join(out, f'{arm}-picks.json')
    json.dump([dict(dir=os.path.abspath(arm_dir), hash=h, seed=f'{s:016x}', label=f'{arm}-{i:02d}')
               for i, (h, s, sc, k) in enumerate(picks)], open(pick_json, 'w'))
    exp = os.path.join(out, arm)
    if not ('--reuse' in sys.argv and os.path.exists(os.path.join(exp, 'index.json'))):
      subprocess.run([bin_for(arm), 'export', pick_json, exp, f'overnight-{arm}',
                    '--steps', str(steps), '--frames', str(frames), '--side', str(opt('--side', 192))], check=True)
    index = json.load(open(os.path.join(exp, 'index.json')))
    cards = []
    for item, (h, s, sc, key) in zip(index, picks):
        g = item['genome']
        knobs = f"R {g['rule']['R']:.1f} · fill {g.get('fill', 1):.2f} · dt {g['dt']:.2f} · θ_A {g['theta_a']:.2f}"
        if g['family'] == 'Multi':
            knobs += f" · β {g['beta']:.0f} · mut {g['mutation_p']:.3f}"
        sw = [f"{n} {g[n]:+.2f}" for n in ('momentum', 'gravity', 'pull') if g[n] != 0]
        if sw:
            knobs += ' · ' + ' · '.join(sw)
        cards.append(f'''<figure><img src="{src(os.path.join(exp, item['gif']), 'image/gif')}" alt="{html.escape(item['label'])}">
<figcaption><b>{html.escape(item['label'])}</b> score {sc:.2f}{' · cell ' + key if key else ''}<br><span class="k">{html.escape(knobs)}</span><br><code>{h} {s:016x}</code></figcaption></figure>''')
    assay_html = ''
    if arm in ('multi', 'evo', 'forces', 'particles') and '--no-assay' not in sys.argv:
        apicks = os.path.join(out, f'{arm}-assay-picks.json')
        json.dump(json.load(open(pick_json))[:opt('--assays', 4)], open(apicks, 'w'))
        adir = os.path.join(out, arm + '-assay')
        if not ('--reuse' in sys.argv and os.path.exists(os.path.join(adir, 'assay.json'))):
          subprocess.run([bin_for(arm), 'assay', apicks, adir, '--steps', str(opt('--assay-steps', 30000)),
                        '--samples', '30'], check=True)
        acards = []
        for it in json.load(open(os.path.join(adir, 'assay.json'))):
            c = it['curve']
            acards.append(f'''<figure><img src="{src(os.path.join(adir, it['gif']), 'image/gif')}" alt="{html.escape(it['label'])} timelapse">
<figcaption><b>{html.escape(it['label'])}</b> · {c[-1]['step']} steps<br>{spark([x['species'] for x in c], 'effective species')}{spark([x['seen_bins'] for x in c], 'genome bins ever seen')}{spark([x['turnover'] for x in c], 'turnover')}</figcaption></figure>''')
        assay_html = f'''<h3>Long-run evolution assays</h3><p class="k">Mutation on, {opt('--assay-steps', 30000)} steps. Curves are over mass-weighted genome bins: effective species, bins ever occupied (novelty), and turnover between samples.</p><div class="grid">{''.join(acards)}</div>'''
    census_html = ''
    if arm != 'multi-random' and '--no-census' not in sys.argv:
        cdir = os.path.join(out, arm + '-census')
        if not ('--reuse' in sys.argv and os.path.exists(os.path.join(cdir, 'census.json'))):
          subprocess.run([bin_for(arm), 'census', os.path.abspath(arm_dir), cdir, '--top', str(opt('--census-top', 60))],
                       check=True)
        crows = json.load(open(os.path.join(cdir, 'census.json')))
        moving = [r for r in crows if r['code'].startswith('G')]
        show = (moving[:8] + [r for r in crows if not r['code'].startswith('G')])[:16]
        ccards = ''.join(f'''<figure class="sm"><img src="{src(os.path.join(cdir, 'crops', r['example']['crop']), 'image/png')}" alt="{html.escape(r['code'])}">
<figcaption><b>{html.escape(r['code'])}</b><br>{r['count']} bodies in {r['worlds']} worlds{f" · {r['mean_speed']:.3f} c/step" if r['mean_speed'] is not None else ''}</figcaption></figure>''' for r in show)
        kinds = {k: sum(r['count'] for r in crows if r['code'].startswith(k)) for k in 'SPGZ'}
        census_html = f'''<h3>Census</h3><p class="k">{len(crows)} body codes in the top {opt('--census-top', 60)} worlds. Bodies by class: {kinds['S']} static, {kinds['P']} pulsing, {kinds['G']} gliding, {kinds['Z']} unsettled. Code: class, rotational symmetry order, log2 mass, log2 size{', dominant channel' if arm != 'vanilla' else ''}. Gliders first.</p><div class="grid sm">{ccards}</div>'''
    sections.append(f'''<section><h2>{html.escape(title)}</h2><p>{html.escape(blurb)}</p>
<p class="k">{len(rows)} evaluations · {cells} archive cells · palette <code>overnight-{arm}</code></p>
<div class="grid">{''.join(cards)}</div>{assay_html}{census_html}</section>''')

def qd(arm_dir, ranges, limit):
    """Coverage and QD-score of the first `limit` evaluations of an arm on a
    20x20 grid with the given ranges (axes: descriptor[3], descriptor[4])."""
    best = {}
    for r in evals(arm_dir)[:limit]:
        if r['metrics']['blew_up'] or r['score'] <= 0:
            continue
        d = r['descriptor']
        cell = tuple(min(19, max(0, int((d[a] - lo) / max(hi - lo, 1e-6) * 20))) for a, (lo, hi) in zip((3, 4), ranges))
        best[cell] = max(best.get(cell, 0), r['score'])
    return len(best), sum(best.values())

qd_html = ''
mdir, rdir = os.path.join(night, 'multi'), os.path.join(night, 'multi-random')
if os.path.exists(os.path.join(mdir, 'archive.json')) and os.path.exists(os.path.join(rdir, 'evals.jsonl')):
    ranges = json.load(open(os.path.join(mdir, 'archive.json')))['ranges']
    n_eq = min(len(evals(mdir)), len(evals(rdir)))
    (cm, qm), (cr, qr) = qd(mdir, ranges, n_eq), qd(rdir, ranges, n_eq)
    qd_html = (f'<p>Search vs random control, at {n_eq} evaluations each, on the multispecies grid: MAP-Elites covers {cm} cells '
               f'(QD-score {qm:.0f}), random covers {cr} (QD-score {qr:.0f}). QD-score is the sum over cells of the best score.</p>')

rows_html = ''.join(f"<tr><td>{html.escape(s['title'])}</td><td>{s['evals']}</td><td>{s['cells']}</td><td>{s['median']:.2f}</td><td>{s['top20']:.2f}</td><td>{s['best']:.2f}</td></tr>" for s in summary)
page = f'''<title>Overnight Flow-Lenia Search</title>
<meta name="claude:viewport-fit-sides" content="cover">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Sans:wght@400;600&family=IBM+Plex+Mono:wght@400;500&family=Instrument+Serif&display=swap">
<style>
/* Layout: a lab plate log. One column of arms, each a strip of specimen cards; numbers in mono. */
:root {{ --bg:#f6f7f5; --fg:#17201c; --muted:#5d6a63; --card:#ffffff; --line:#dbe1dc; --accent:#1f7a63;
  --display:"Instrument Serif", Georgia, serif; --body:"IBM Plex Sans", system-ui, sans-serif; --mono:"IBM Plex Mono", ui-monospace, monospace; }}
@media (prefers-color-scheme: dark) {{ :root:not([data-theme="light"]) {{ --bg:#0f1412; --fg:#e4ebe7; --muted:#93a39a; --card:#18201c; --line:#2a3530; --accent:#5cc9a7; color-scheme:dark; }} }}
:root[data-theme="dark"] {{ --bg:#0f1412; --fg:#e4ebe7; --muted:#93a39a; --card:#18201c; --line:#2a3530; --accent:#5cc9a7; color-scheme:dark; }}
body {{ background:var(--bg); color:var(--fg); font:15px/1.55 var(--body); margin:0 auto; max-width:1200px;
  padding-block:28px 48px; padding-left:max(16px, env(safe-area-inset-left, 0px)); padding-right:max(16px, env(safe-area-inset-right, 0px)); }}
h1 {{ font:400 44px/1.05 var(--display); margin:0 0 8px; text-wrap:balance; }}
h2 {{ font:400 30px/1.15 var(--display); margin:40px 0 4px; text-wrap:balance; border-top:1px solid var(--line); padding-top:20px; }}
h3 {{ font:600 13px/1.3 var(--body); text-transform:uppercase; letter-spacing:.08em; color:var(--accent); margin:24px 0 6px; }}
p {{ max-width:70ch; margin:6px 0; }} .k {{ color:var(--muted); font-size:13px; }}
.grid {{ display:grid; grid-template-columns:repeat(auto-fill, minmax(min(100%, 220px), 1fr)); gap:12px; }}
.grid.sm {{ grid-template-columns:repeat(auto-fill, minmax(120px, 1fr)); }}
figure {{ margin:0; background:var(--card); border:1px solid var(--line); border-radius:6px; overflow:hidden; min-width:0; }}
figure img {{ width:100%; max-width:100%; display:block; image-rendering:pixelated; background:#000; aspect-ratio:1; }}
figcaption {{ padding:8px 10px; font-size:13px; overflow-wrap:anywhere; }}
code {{ font:11px var(--mono); color:var(--muted); }}
.tbl {{ overflow-x:auto; margin:12px 0; }}
table {{ border-collapse:collapse; font-size:14px; font-variant-numeric:tabular-nums; }}
td, th {{ border-bottom:1px solid var(--line); padding:5px 16px 5px 0; text-align:left; white-space:nowrap; }}
th {{ font-weight:600; color:var(--muted); font-size:12px; text-transform:uppercase; letter-spacing:.06em; }}
td:not(:first-child) {{ font-family:var(--mono); font-size:13px; }}
svg {{ color:var(--accent); display:block; }}
</style>
<h1>Overnight Flow-Lenia search</h1>
<p class="k">Each arm searched its own model class at 256², 1500 steps per candidate (4000 for stage 2), for four hours on one RTX 4090. Scores are the cheap lifelike score: patchy at creature scale, concentrated, active but coherent over 20 steps, several bodies, and (multispecies) several species with turnover. They are not a judgement of taste. Each clip is a fresh rerun from (genome, seed) for {steps} steps. Load any arm in the viewer with <code>viewer --load overnight-&lt;arm&gt;</code>.</p>
{qd_html}
<div class="tbl"><table><tr><th>Arm</th><th>Evaluations</th><th>Archive cells</th><th>Median score</th><th>Mean of top 20</th><th>Best</th></tr>{rows_html}</table></div>
{''.join(sections)}'''
with open(os.path.join(out, 'index.html'), 'w') as f:
    f.write(page)
print('wrote', os.path.join(out, 'index.html'), os.path.getsize(os.path.join(out, 'index.html')) // 1024, 'KB')
