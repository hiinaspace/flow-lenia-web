#!/usr/bin/env python3
"""Morning page for a motes night: why, findings, the most motile worlds as
dish + lineage clips, the economy stages, long-run timelapses, and the
search-vs-control result. Images are linked (multi-file artifact).

motes_gallery.py <motes dir> <out dir> --findings findings.html [--picks 6] [--steps 6000] [--bin path]
"""
import glob
import html
import json
import os
import shutil
import subprocess
import sys

root, out = sys.argv[1], sys.argv[2]


def opt(name, default):
    return type(default)(sys.argv[sys.argv.index(name) + 1]) if name in sys.argv else default


picks_n = opt('--picks', 6)
steps = opt('--steps', 6000)
HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
binary = opt('--bin', os.path.join(REPO, 'runs', 'bin', 'motes-final'))
findings = open(opt('--findings', '')).read() if '--findings' in sys.argv else ''
os.makedirs(os.path.join(out, 'clips'), exist_ok=True)


def evals(arm):
    p = os.path.join(root, 'night', arm, 'evals.jsonl')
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

# Showcase: evolved worlds ranked by measured net jet speed (from `motes measure`).
measured = []
for f in glob.glob(os.path.join(root, '*measure*.jsonl')):
    for line in open(f):
        r = json.loads(line)
        if r['metrics']['cells'] >= 20 and os.path.exists(r['world']):
            measured.append(r)
def generations(world):
    """Mean generation reached by the end of the run that produced `world`."""
    try:
        lines = open(os.path.join(os.path.dirname(world), 'trajectory.jsonl')).read().strip().splitlines()
        return json.loads(lines[-1])['generation']
    except (OSError, IndexError, ValueError):
        return 0.0


# Only worlds that actually evolved: motion in a world that ran 2-3
# generations is mostly inherited from its random starting population.
MIN_GEN = opt('--min-gen', 7.0)
measured = [r for r in measured if generations(r['world']) >= MIN_GEN]
measured.sort(key=lambda r: -r['metrics']['speed'])
seen, show = set(), []
for r in measured:
    stage = r['world'].split('/')[-3]
    if (stage, r['world']) in seen:
        continue
    seen.add((stage, r['world']))
    show.append(r)
    if len(show) >= picks_n:
        break

cards = []
for r in show:
    world = r['world']
    parts = world.split('/')
    tag = f"{parts[-3]}-{parts[-2]}".replace('.', '_')
    run_dir = os.path.join(out, 'clips', tag)
    if not os.path.exists(os.path.join(run_dir, 'world.gif')):
        subprocess.run([binary, 'run', run_dir, '--world', world, '--steps', str(steps), '--frames', '30', '--side', '320'],
                       check=True, capture_output=True)
    close = os.path.join(out, 'clips', f'{tag}-close.gif')
    if not os.path.exists(close):
        subprocess.run([binary, 'clip', world, close, '--steps', str(steps // 2), '--frames', '50', '--view', '70', '--side', '320'],
                       check=True, capture_output=True)
    m = r['metrics']
    phys = json.load(open(os.path.join(os.path.dirname(world), 'phys.in.json')))
    facts = (f"speed {m['speed']:.3f} radii/t · straightness {m['straightness']:.2f} · jets {m['jet_share']:.0%} · "
             f"{m['phenotypes']:.0f} phenotypes · {m['cells']} cells · {generations(world):.0f} generations")
    knobs = (f"growth {phys['food_growth']} · jet cost {phys['thrust_cost']} · patchiness {phys['patchiness']}"
             f" · drift {phys.get('patch_drift', 0)} · drag {phys['drag_n']}")
    rel = os.path.relpath(world, REPO)
    cards.append(f'''<article class="world">
<div class="pair"><figure><img src="clips/{tag}/world.gif" alt="Whole dish, {html.escape(tag)}"><figcaption>whole dish</figcaption></figure>
<figure><img src="clips/{tag}-close.gif" alt="Lineage close-up, {html.escape(tag)}"><figcaption>following one lineage</figcaption></figure></div>
<h3>{html.escape(parts[-3])} / {html.escape(parts[-2])}</h3>
<p class="facts">{html.escape(facts)}</p><p class="knobs">{html.escape(knobs)}</p>
<p class="cmd"><code>motes-view {html.escape(rel)}</code></p></article>''')

# Economy tables and long runs from motes_econ.py; copy the long-run GIFs.
econ_html = os.path.join(out, 'econ.html')
subprocess.run([sys.executable, os.path.join(HERE, 'motes_econ.py'), root, os.path.join(out, 'econ.json'), econ_html], check=True)
for gif in glob.glob(os.path.join(root, 'long', '*', 'world.gif')):
    name = gif.split('/')[-2]
    os.makedirs(os.path.join(out, 'long', name), exist_ok=True)
    shutil.copy(gif, os.path.join(out, 'long', name, 'world.gif'))
econ = open(econ_html).read()

page = f'''<title>Motes Night One</title>
<meta name="claude:viewport-fit-sides" content="cover">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Fraunces:opsz,wght@9..144,500&family=Public+Sans:wght@400;600&family=JetBrains+Mono:wght@400&display=swap">
<style>
/* Layout: a field notebook. The argument and findings, then specimen plates, then the data. */
:root {{ --bg:#f4f6f3; --fg:#18201b; --muted:#5a665f; --card:#ffffff; --line:#d9e0da; --accent:#2f7d5c; --warm:#b5601a;
  --display:"Fraunces", Georgia, serif; --body:"Public Sans", system-ui, sans-serif; --mono:"JetBrains Mono", ui-monospace, monospace; }}
@media (prefers-color-scheme: dark) {{ :root:not([data-theme="light"]) {{ --bg:#0f1512; --fg:#e3ebe5; --muted:#91a097; --card:#171f1b; --line:#28332d; --accent:#67c79d; --warm:#e79a52; color-scheme:dark; }} }}
:root[data-theme="dark"] {{ --bg:#0f1512; --fg:#e3ebe5; --muted:#91a097; --card:#171f1b; --line:#28332d; --accent:#67c79d; --warm:#e79a52; color-scheme:dark; }}
body {{ background:var(--bg); color:var(--fg); font:15.5px/1.6 var(--body); margin:0 auto; max-width:1180px;
  padding-block:28px 56px; padding-left:max(16px, env(safe-area-inset-left, 0px)); padding-right:max(16px, env(safe-area-inset-right, 0px)); }}
h1 {{ font:500 46px/1.05 var(--display); margin:0 0 6px; text-wrap:balance; }}
h2 {{ font:500 27px/1.2 var(--display); margin:40px 0 8px; text-wrap:balance; }}
h3 {{ font:600 15px/1.3 var(--body); margin:16px 0 6px; }}
p {{ max-width:70ch; margin:6px 0; }} .lede {{ font-size:17px; }}
.k, .facts, .knobs {{ color:var(--muted); font-size:13px; }} .knobs {{ font-family:var(--mono); font-size:12px; }}
.cols {{ display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 340px), 1fr)); gap:24px; }}
.cols > div {{ min-width:0; }}
ul {{ padding-left:20px; margin:6px 0; }} li {{ margin:4px 0; max-width:70ch; }}
.plates {{ display:grid; grid-template-columns:repeat(auto-fill, minmax(min(100%, 520px), 1fr)); gap:18px; margin-top:12px; }}
.world {{ background:var(--card); border:1px solid var(--line); border-radius:8px; padding:12px; min-width:0; }}
.pair {{ display:grid; grid-template-columns:1fr 1fr; gap:8px; }}
figure {{ margin:0; min-width:0; }} figure img {{ width:100%; max-width:100%; aspect-ratio:1; display:block; image-rendering:pixelated; background:#0b100e; border-radius:4px; }}
figcaption {{ font-size:11px; color:var(--muted); text-transform:uppercase; letter-spacing:.06em; margin-top:3px; }}
code {{ font:12px var(--mono); color:var(--muted); overflow-wrap:anywhere; }}
.tbl {{ overflow-x:auto; margin:6px 0 16px; }}
table {{ border-collapse:collapse; font-size:13px; font-variant-numeric:tabular-nums; }}
td, th {{ border-bottom:1px solid var(--line); padding:4px 12px 4px 0; text-align:left; white-space:nowrap; }}
th {{ font-weight:600; color:var(--muted); font-size:11px; text-transform:uppercase; letter-spacing:.06em; }}
td:not(:first-child) {{ font-family:var(--mono); font-size:12px; }}
.delta {{ color:var(--muted); }}
.score {{ font:12px var(--mono); color:var(--warm); }}
svg {{ color:var(--accent); display:block; }}
</style>
<h1>Motes, night one</h1>
<p class="lede">Cells built from particles: a ring of spring-linked membrane particles with an inside, moving under their own jets over a coarse food field, eating, budding mutated daughters and dying back into the dish. This is the first answer to "composite particles with pure motion and insides/outsides" instead of a conservative mass field, and a night of experiments on when motion pays.</p>
<div class="cols">
<div><h2>Why this direction</h2>
<ul>
<li>Flow-Lenia has to re-invent motion and membranes every step, because everything is a mass field. Better scoring would find nicer patterns in that field, not a different level of life.</li>
<li>Your petri-dish factory sketch and Mote both sit one level up: discrete bodies with identity and an inside, over coarse continuous fields. Mote builds them from particles and links; ALIEN shows that family can evolve when energy is conserved.</li>
<li>So: a ring of particles with area pressure is a cell; a jet (a membrane sector pushing back) is pure motion, paid from an energy store; receptors steer jets up or down a food gradient; energy has an exact ledger, checked to about 1e-8.</li>
<li>Inside is a logical compartment: the store belongs to the cell and changes only through its membrane. The field still passes under bodies; physical enclosure is the next layer.</li>
<li>Two outside reviews (Fable, Codex) shaped the scope; the record is in <code>runs/motes/NOTES.md</code>.</li>
</ul></div>
<div><h2>What the night found</h2>{findings}</div>
</div>
<h2>Most motile evolved worlds</h2>
<p class="k">Picked by measured net jet speed, among worlds that evolved at least {MIN_GEN:.0f} generations (the high-food stage 1 worlds moved faster but ran only 2–4 generations, so their motion is mostly inherited from the random start). Left: the whole 400-unit dish. Right: a camera that follows one jet-driven cell, then its daughter when it buds or dies. Orange rims are fixed jets; red organelles mark biters; brighter fill means a fuller energy store. Open any of them live with the command under it (from the repo, in nix-shell on NixOS: <code>cargo run --release -p viewer --bin motes-view -- &lt;world.json&gt;</code>).</p>
<div class="plates">{''.join(cards)}</div>
<h2>What each economy evolved</h2>
<p class="k">Each row is one world started from 300 random cells and run 300k steps with mutation on. Values are population means over the last fifth of the run, with the change from the start in brackets. Fixed jet and drive are jet strengths (0–8); chemotaxis is the receptor gain (−4 flees food, +4 seeks it); bite drains touched cells (0–2).</p>
{econ}
<h2>Search over physics</h2>
<p>MAP-Elites over drag, anisotropy, collision stiffness, food diffusion, patchiness and mutation, with the economy frozen, against a random control at the same budget. At {n_eq} worlds each, MAP-Elites covered {ce} grid cells (QD {qe:.0f}) and random {cr} (QD {qr:.0f}): no advantage. Every world survived, so these knobs barely matter; the economy and the genomes decide behaviour. That is why the rest of the night became an economy experiment.</p>
'''
with open(os.path.join(out, 'index.html'), 'w') as f:
    f.write(page)
print('wrote', os.path.join(out, 'index.html'), len(cards), 'worlds')
