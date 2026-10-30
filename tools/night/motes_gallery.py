#!/usr/bin/env python3
"""Morning page for a motes search: why this direction, search vs control,
and the top worlds as whole-dish and lineage close-up clips.

motes_gallery.py <night dir> <out dir> [--picks 8] [--steps 6000] [--bin path]
Images are linked (multi-file artifact), not inlined.
"""
import html
import json
import os
import subprocess
import sys

night, out = sys.argv[1], sys.argv[2]


def opt(name, default):
    return type(default)(sys.argv[sys.argv.index(name) + 1]) if name in sys.argv else default


picks_n = opt('--picks', 8)
steps = opt('--steps', 6000)
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
binary = opt('--bin', os.path.join(ROOT, 'runs', 'bin', 'motes-night2b'))
os.makedirs(os.path.join(out, 'clips'), exist_ok=True)


def evals(arm):
    p = os.path.join(night, arm, 'evals.jsonl')
    return [json.loads(l) for l in open(p) if l.strip()] if os.path.exists(p) else []


def qd(rows):
    best = {}
    for r in rows:
        if r['cell'] is not None and r['score'] > 0:
            k = tuple(r['cell'])
            best[k] = max(best.get(k, 0), r['score'])
    return len(best), sum(best.values())


elites, random = evals('elites'), evals('random')
n_eq = min(len(elites), len(random))
(ce, qe), (cr, qr) = qd(elites[:n_eq]), qd(random[:n_eq])

# Diverse picks: best per 4x4 block of the 16x16 grid, best first.
blocks, picks = set(), []
for r in sorted(elites, key=lambda r: -r['score']):
    if r['cell'] is None:
        continue
    b = (r['cell'][0] // 4, r['cell'][1] // 4)
    if b in blocks or not os.path.exists(os.path.join(night, 'elites', 'thumbs', f"{r['index']}.json")):
        continue
    blocks.add(b)
    picks.append(('elites', r))
    if len(picks) >= picks_n:
        break
for r in sorted(random, key=lambda r: -r['score'])[:2]:
    if os.path.exists(os.path.join(night, 'random', 'thumbs', f"{r['index']}.json")):
        picks.append(('random', r))

cards = []
for arm, r in picks:
    world = os.path.join(night, arm, 'thumbs', f"{r['index']}.json")
    tag = f"{arm}-{r['index']}"
    run_dir = os.path.join(out, 'clips', tag)
    if not os.path.exists(os.path.join(run_dir, 'world.gif')):
        subprocess.run([binary, 'run', run_dir, '--world', world, '--steps', str(steps), '--frames', '30', '--side', '320'],
                       check=True, capture_output=True)
    close = os.path.join(out, 'clips', f'{tag}-close.gif')
    if not os.path.exists(close):
        subprocess.run([binary, 'clip', world, close, '--steps', str(steps // 2), '--frames', '50', '--view', '70', '--side', '320'],
                       check=True, capture_output=True)
    m, p = r['metrics'], r['phys']
    facts = (f"speed {m['speed']:.3f} radii/t · straightness {m['straightness']:.2f} · jets {m['jet_share']:.0%} · "
             f"{m['phenotypes']:.0f} phenotypes · births/cell {m['births']:.1f} · {m['generations']:.1f} gen/1000t · {m['cells']} cells")
    knobs = (f"drag ⟂ {p['drag_n']:.2f} ∥ {p['drag_t']:.2f} · collide {p['collide_k']:.0f} · "
             f"diffusion {p['food_diffusion']:.2f} · patchiness {p['patchiness']:.2f} · mutation {p['mutation']:.3f}")
    label = 'Random control' if arm == 'random' else f"Cell {r['cell'][0]},{r['cell'][1]}"
    cards.append(f'''<article class="world">
<div class="pair"><figure><img src="clips/{tag}/world.gif" alt="Whole dish, world {r['index']}"><figcaption>whole dish</figcaption></figure>
<figure><img src="clips/{tag}-close.gif" alt="Lineage close-up, world {r['index']}"><figcaption>following one lineage</figcaption></figure></div>
<h3>{html.escape(label)} <span class="score">score {r['score']:.2f}</span></h3>
<p class="facts">{html.escape(facts)}</p><p class="knobs">{html.escape(knobs)}</p>
<p class="cmd"><code>motes-view runs/motes/night/{arm}/thumbs/{r['index']}.json</code></p></article>''')

page = f'''<title>Motes Night One</title>
<meta name="claude:viewport-fit-sides" content="cover">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Fraunces:opsz,wght@9..144,500&family=Public+Sans:wght@400;600&family=JetBrains+Mono:wght@400&display=swap">
<style>
/* Layout: a field notebook. A short argument, then specimen plates: dish + close-up per world. */
:root {{ --bg:#f4f6f3; --fg:#18201b; --muted:#5a665f; --card:#ffffff; --line:#d9e0da; --accent:#2f7d5c; --warm:#c06a1e;
  --display:"Fraunces", Georgia, serif; --body:"Public Sans", system-ui, sans-serif; --mono:"JetBrains Mono", ui-monospace, monospace; }}
@media (prefers-color-scheme: dark) {{ :root:not([data-theme="light"]) {{ --bg:#0f1512; --fg:#e3ebe5; --muted:#91a097; --card:#171f1b; --line:#28332d; --accent:#67c79d; --warm:#e79a52; color-scheme:dark; }} }}
:root[data-theme="dark"] {{ --bg:#0f1512; --fg:#e3ebe5; --muted:#91a097; --card:#171f1b; --line:#28332d; --accent:#67c79d; --warm:#e79a52; color-scheme:dark; }}
body {{ background:var(--bg); color:var(--fg); font:15.5px/1.6 var(--body); margin:0 auto; max-width:1180px;
  padding-block:28px 56px; padding-left:max(16px, env(safe-area-inset-left, 0px)); padding-right:max(16px, env(safe-area-inset-right, 0px)); }}
h1 {{ font:500 46px/1.05 var(--display); margin:0 0 6px; text-wrap:balance; }}
h2 {{ font:500 26px/1.2 var(--display); margin:36px 0 8px; text-wrap:balance; }}
h3 {{ font:600 15px/1.3 var(--body); margin:10px 0 2px; display:flex; gap:10px; align-items:baseline; flex-wrap:wrap; }}
p {{ max-width:68ch; margin:6px 0; }} .lede {{ font-size:17px; }}
.k, .facts, .knobs {{ color:var(--muted); font-size:13px; }} .knobs {{ font-family:var(--mono); font-size:12px; }}
.score {{ font:12px var(--mono); color:var(--warm); }}
.cols {{ display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 320px), 1fr)); gap:20px; }}
.cols > div {{ min-width:0; }}
ul {{ padding-left:20px; margin:6px 0; }} li {{ margin:3px 0; max-width:68ch; }}
.stat {{ font-variant-numeric:tabular-nums; font-family:var(--mono); }}
.plates {{ display:grid; grid-template-columns:repeat(auto-fill, minmax(min(100%, 520px), 1fr)); gap:18px; margin-top:12px; }}
.world {{ background:var(--card); border:1px solid var(--line); border-radius:8px; padding:12px; min-width:0; }}
.pair {{ display:grid; grid-template-columns:1fr 1fr; gap:8px; }}
figure {{ margin:0; min-width:0; }} figure img {{ width:100%; max-width:100%; aspect-ratio:1; display:block; image-rendering:pixelated; background:#0b100e; border-radius:4px; }}
figcaption {{ font-size:11px; color:var(--muted); text-transform:uppercase; letter-spacing:.06em; margin-top:3px; }}
code {{ font:12px var(--mono); color:var(--muted); overflow-wrap:anywhere; }}
.cmd {{ margin-top:4px; }}
</style>
<h1>Motes, night one</h1>
<p class="lede">Cells built from particles: a membrane ring with an inside, moving under their own jets over a coarse food field, eating, budding mutated daughters, and dying back into the dish. This is a first answer to "composite particles with pure motion and insides/outsides" instead of a conservative mass field.</p>
<div class="cols">
<div><h2>Why this direction</h2>
<ul>
<li>Flow-Lenia has to re-invent motion and membranes every step, because everything is a mass field. Better scoring would find nicer patterns in that field, not a different level of life.</li>
<li>Your petri-dish factory sketch and Mote both sit one level up: discrete bodies with identity and an inside, coarse continuous fields underneath. Mote builds them from particles and links; ALIEN shows that family can evolve if energy is conserved.</li>
<li>So: a ring of spring-linked particles with area pressure is a cell; a jet (a membrane sector pushing back) is pure motion, paid from an energy store; scale-free receptors steer jets up or down a food gradient; energy has an exact ledger.</li>
<li>Inside is a logical compartment: the store belongs to the cell and changes only through its membrane. The field still passes under bodies; physical enclosure is the next layer, not this one.</li>
</ul></div>
<div><h2>What ran</h2>
<ul>
<li>CPU, 16 threads, about 800 worlds per hour per arm. Each world: 300 random cells, 6000 steps burn-in, 6000 measured.</li>
<li>MAP-Elites over physics and environment only (drag and its anisotropy, collision stiffness, food diffusion and patchiness, mutation). The economy is frozen, so the search can't buy life with free food.</li>
<li>Score: alive and not at the population cap, births and deaths, cells moving under their own jets in fairly straight runs, several phenotypes, bodies that keep their shape.</li>
<li class="stat">At {n_eq} worlds each: MAP-Elites {ce} grid cells (QD {qe:.0f}) vs random {cr} (QD {qr:.0f}).</li>
</ul>
<p class="k">Full reasoning and the review record: <code>reports/Composite particles direction.md</code> and <code>runs/motes/NOTES.md</code> on sayu. Open the live viewer: <code>nix-shell --run 'cargo run --release -p viewer --bin motes-view -- --archive runs/motes/night/elites'</code>.</p></div>
</div>
<h2>Worlds</h2>
<p class="k">Left: the whole 400-unit dish. Right: a camera that follows one jet-driven cell, then its daughter when it buds or dies. Orange rims are active jets; red organelles mark biters; brighter fill means a fuller energy store.</p>
<div class="plates">{''.join(cards)}</div>
'''
with open(os.path.join(out, 'index.html'), 'w') as f:
    f.write(page)
print('wrote', os.path.join(out, 'index.html'), len(cards), 'worlds;', 'qd', (ce, round(qe)), (cr, round(qr)), 'at', n_eq)
