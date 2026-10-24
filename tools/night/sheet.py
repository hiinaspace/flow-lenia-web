#!/usr/bin/env python3
"""Contact sheet of an arm's archive: top elites by score, then a sample from
the middle. Usage: sheet.py <arm dir> <out.png> [n_top] [n_mid]"""
import json, os, subprocess, sys
d, out = sys.argv[1], sys.argv[2]
top = int(sys.argv[3]) if len(sys.argv) > 3 else 32
mid = int(sys.argv[4]) if len(sys.argv) > 4 else 8
a = json.load(open(os.path.join(d, 'archive.json')))
cells = sorted(a['cells'].items(), key=lambda kv: -kv[1][1])
sel = cells[:top] + cells[len(cells)//2:len(cells)//2 + mid]
paths = [p for k, (h, sc, seed) in sel if os.path.exists(p := os.path.join(d, 'thumbs', f'{h}_{seed:016x}.png'))]
print(len(cells), 'cells; scores', [round(c[1][1], 2) for c in sel][:12], '...')
subprocess.run(['nix-shell', '-p', 'imagemagick', '--run',
                'montage ' + ' '.join(paths) + f' -tile 8x -geometry 128x128+2+2 -background gray20 {out}'], check=True)
