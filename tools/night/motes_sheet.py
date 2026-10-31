#!/usr/bin/env python3
"""Label-and-tile PNGs into one contact sheet: motes_sheet.py <out.png> <cols> <label=path>..."""
import sys
from PIL import Image, ImageDraw
out, cols = sys.argv[1], int(sys.argv[2])
items = [a.split('=', 1) for a in sys.argv[3:]]
ims = [Image.open(p).convert('RGB') for _, p in items]
w, h = ims[0].size
rows = (len(ims) + cols - 1) // cols
sheet = Image.new('RGB', (cols * (w + 8) + 8, rows * (h + 30) + 8), (20, 20, 22))
d = ImageDraw.Draw(sheet)
for i, ((label, _), im) in enumerate(zip(items, ims)):
    x, y = 8 + (i % cols) * (w + 8), 8 + (i // cols) * (h + 30)
    d.text((x + 2, y + 6), label, fill=(235, 235, 235), font_size=16)
    sheet.paste(im.resize((w, h)), (x, y + 26))
sheet.save(out)
