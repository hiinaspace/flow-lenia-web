#!/usr/bin/env python3
"""Structure of saved motes worlds: is a dish crowded, uniform, or varied?

motes_panel.py <world.json>...   prints one JSON line per world.

Fields: cells, area (covered fraction), clark_evans (1 random, 2.15 hexagonal),
vmr (variance/mean of quadrat counts, <1 regular), empty (empty quadrat share),
touching (share of cells with a foreign particle within contact range),
radius percentiles, pinned (share of cells within 5% of a gene bound, for each
gene that piles up), radius_modes and bite_modes (peaks in a 12-bin histogram),
starved (share of cells holding under 5% of a body's cost), bite_share
(bitten / (bitten + grazed), lifetime).
Needs only the standard library, and is O(n * neighbours) via a bucket grid.
"""
import json
import math
import sys

GENE = {'n_mem': (0, 6, 20), 'radius': (1, 3, 9), 'uptake': (11, 0.2, 3), 'divide_at': (12, 1.5, 6),
        'bite': (13, 0, 2), 'drive': (15, 0, 8), 'chemotaxis': (7, -4, 4)}
REACH = 2.0


def gene(c, name):
    i, lo, hi = GENE[name]
    g = c['genome']['g']
    v = g[i] if i < len(g) else 0.0
    return lo + (hi - lo) * max(0.0, min(1.0, v))


def wrap(d, s):
    return d - s * round(d / s)


def centroid(c, size, m):
    p0 = c['pos'][0]
    x = sum(wrap(q[0] - p0[0], size) for q in c['pos'][:m]) / m
    y = sum(wrap(q[1] - p0[1], size) for q in c['pos'][:m]) / m
    return ((p0[0] + x) % size, (p0[1] + y) % size)


def area(c, size, m):
    p0 = c['pos'][0]
    r = [(wrap(q[0] - p0[0], size), wrap(q[1] - p0[1], size)) for q in c['pos'][:m]]
    return abs(sum(r[i][0] * r[(i + 1) % m][1] - r[(i + 1) % m][0] * r[i][1] for i in range(m))) / 2


def modes(values, lo, hi, bins=12):
    h = [0] * bins
    for v in values:
        h[min(bins - 1, int((v - lo) / (hi - lo + 1e-9) * bins))] += 1
    floor = 0.05 * len(values)
    return sum(1 for i, n in enumerate(h)
               if n > floor and n >= (h[i - 1] if i else 0) and n > (h[i + 1] if i < bins - 1 else 0))


def panel(path):
    w = json.load(open(path))
    size = w['phys']['size']
    cells = w['cells']
    if not cells:
        return {'world': path, 'cells': 0}
    ms = [round(gene(c, 'n_mem')) for c in cells]
    cen = [centroid(c, size, m) for c, m in zip(cells, ms)]
    n = len(cells)
    covered = sum(area(c, size, m) for c, m in zip(cells, ms)) / (size * size)

    # Nearest-neighbour centroid distance (Clark-Evans) on a bucket grid.
    nb = max(1, int(math.sqrt(n)))
    buckets = {}
    for i, (x, y) in enumerate(cen):
        buckets.setdefault((int(x / size * nb) % nb, int(y / size * nb) % nb), []).append(i)
    total = 0.0
    for i, (x, y) in enumerate(cen):
        best = size
        bx, by = int(x / size * nb) % nb, int(y / size * nb) % nb
        for ring in range(nb):
            for dx in range(-ring, ring + 1):
                for dy in range(-ring, ring + 1):
                    if max(abs(dx), abs(dy)) != ring:
                        continue
                    for j in buckets.get(((bx + dx) % nb, (by + dy) % nb), []):
                        if j != i:
                            best = min(best, math.hypot(wrap(x - cen[j][0], size), wrap(y - cen[j][1], size)))
            if best < ring * size / nb:
                break
        total += best
    ce = (total / n) / (0.5 * size / math.sqrt(n))

    # Quadrats of about one expected-cell-pair footprint per cell.
    q = 32
    counts = [0] * (q * q)
    for x, y in cen:
        counts[int(y / size * q) % q * q + int(x / size * q) % q] += 1
    mean = n / (q * q)
    var = sum((k - mean) ** 2 for k in counts) / (q * q)

    # Contact: any foreign particle within reach.
    nbp = int(size / REACH)
    grid = {}
    for ci, c in enumerate(cells):
        for p in c['pos']:
            grid.setdefault((int(p[0] / size * nbp) % nbp, int(p[1] / size * nbp) % nbp), []).append((ci, p))
    touching = 0
    for ci, c in enumerate(cells):
        found = False
        for p in c['pos']:
            bx, by = int(p[0] / size * nbp) % nbp, int(p[1] / size * nbp) % nbp
            for dx in (-1, 0, 1):
                for dy in (-1, 0, 1):
                    for cj, r in grid.get(((bx + dx) % nbp, (by + dy) % nbp), []):
                        if cj != ci and math.hypot(wrap(p[0] - r[0], size), wrap(p[1] - r[1], size)) < REACH:
                            found = True
            if found:
                break
        touching += found

    pinned = {}
    for name, (_, lo, hi) in GENE.items():
        vs = [gene(c, name) for c in cells]
        band = 0.05 * (hi - lo)
        at_lo = sum(v <= lo + band for v in vs) / n
        at_hi = sum(v >= hi - band for v in vs) / n
        if max(at_lo, at_hi) > 0.25:
            pinned[name] = {'low': round(at_lo, 2), 'high': round(at_hi, 2)}
    rad = sorted(gene(c, 'radius') for c in cells)
    pct = lambda p: round(rad[int((n - 1) * p)], 2)
    costs = [len(c['pos']) * w['phys']['body_cost'] for c in cells]
    led = w['ledger']
    gz, bt = led.get('grazed', 0.0), led.get('bitten', 0.0)
    return {
        'world': path, 'step': w['steps'], 'cells': n, 'area': round(covered, 3),
        'clark_evans': round(ce, 2), 'vmr': round(var / mean, 2),
        'empty': round(sum(k == 0 for k in counts) / (q * q), 3),
        'touching': round(touching / n, 3),
        'radius': [pct(.05), pct(.5), pct(.95)],
        'radius_modes': modes(rad, 3, 9),
        'bite_modes': modes([gene(c, 'bite') for c in cells], 0, 2),
        'bite_mean': round(sum(gene(c, 'bite') for c in cells) / n, 2),
        'uptake_mean': round(sum(gene(c, 'uptake') for c in cells) / n, 2),
        'chemo_mean': round(sum(gene(c, 'chemotaxis') for c in cells) / n, 2),
        'drive_mean': round(sum(gene(c, 'drive') for c in cells) / n, 2),
        'pinned': pinned,
        'starved': round(sum(c['energy'] < 0.05 * k for c, k in zip(cells, costs)) / n, 3),
        'bite_share': round(bt / (bt + gz), 3) if bt + gz else None,
        'births': led['births'], 'deaths': led['deaths'], 'kills': led.get('kills', 0),
    }


for p in sys.argv[1:]:
    print(json.dumps(panel(p)), flush=True)
