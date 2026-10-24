"""DINOv2 embeddings of an arm's archive thumbnails, and a visually diverse
pick list by farthest-point sampling among the better-scoring elites.

uv run python embed.py <arm dir> <k> > picks.json
(needs LD_LIBRARY_PATH=/run/opengl-driver/lib on NixOS)

Prints JSON: [{"hash", "seed", "score", "cell", "novelty"}...], where novelty
is the mean cosine distance to the 5 nearest other elites. Embeddings are
also cached in <arm dir>/dino.npz. These are for ordering a gallery, not for
steering the search.
"""

import json
import os
import sys

import numpy as np
import torch
from PIL import Image
from transformers import AutoImageProcessor, AutoModel

arm_dir, k = sys.argv[1], int(sys.argv[2])
archive = json.load(open(os.path.join(arm_dir, "archive.json")))
items = []
for cell, (h, score, seed) in archive["cells"].items():
    path = os.path.join(arm_dir, "thumbs", f"{h}_{seed:016x}.png")
    if os.path.exists(path):
        items.append(dict(hash=h, seed=seed, score=score, cell=cell, path=path))

proc = AutoImageProcessor.from_pretrained("facebook/dinov2-small")
model = AutoModel.from_pretrained("facebook/dinov2-small").cuda().eval()
embs = []
with torch.no_grad():
    for i in range(0, len(items), 64):
        imgs = [Image.open(it["path"]).convert("RGB") for it in items[i : i + 64]]
        out = model(**proc(images=imgs, return_tensors="pt").to("cuda"))
        # CLS token plus mean patch token, L2-normalised.
        e = torch.cat([out.last_hidden_state[:, 0], out.last_hidden_state[:, 1:].mean(1)], 1)
        embs.append(torch.nn.functional.normalize(e, dim=1).cpu().numpy())
E = np.concatenate(embs) if embs else np.zeros((0, 768))
np.savez(os.path.join(arm_dir, "dino.npz"), emb=E, hash=[it["hash"] for it in items])

D = 1.0 - E @ E.T
np.fill_diagonal(D, np.inf)
for i, it in enumerate(items):
    near = np.sort(D[i])[:5]
    it["novelty"] = float(near[np.isfinite(near)].mean()) if len(items) > 1 else 0.0

# Farthest-point sampling over elites scoring at least the archive median,
# starting from the best.
scores = np.array([it["score"] for it in items])
pool = [i for i in range(len(items)) if scores[i] >= np.median(scores)]
picked = [max(pool, key=lambda i: scores[i])] if pool else []
np.fill_diagonal(D, 0.0)
while len(picked) < min(k, len(pool)):
    rest = [i for i in pool if i not in picked]
    picked.append(max(rest, key=lambda i: D[i, picked].min()))
print(json.dumps([{key: items[i][key] for key in ("hash", "seed", "score", "cell", "novelty")} for i in picked]))
