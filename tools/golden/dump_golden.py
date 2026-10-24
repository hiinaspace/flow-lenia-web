"""Dump golden states from the reference Flow-Lenia (Thomick/FlowLenia, JAX on CPU).

Writes raw little-endian f32 arrays plus a JSON manifest per case into
crates/sim/tests/golden/<case>/. Arrays are row-major with shape [X, Y] (or
[X, Y, n] where noted), matching the reference's (X, Y, C) layout with C = 1.

Usage: uv run python dump_golden.py [--ref ~/code/FlowLenia]
"""

import argparse
import json
import sys
import types
from pathlib import Path

import numpy as np

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "crates" / "sim" / "tests" / "golden"
CENTRE_STEPS = [1, 2, 10, 50, 100, 200]
EDGE_STEPS = [1, 2, 5, 20, 50]


def import_reference(ref: Path):
    sys.path.insert(0, str(ref))
    # flowlenia_vanilla imports vizutils only for display; it drags in moviepy,
    # pandas and matplotlib. Stub it so the algorithm code runs unmodified.
    viz = types.ModuleType("flowlenia.vizutils")
    viz.__dict__["display_fl"] = lambda *a, **k: None
    sys.modules["flowlenia.vizutils"] = viz
    import jax.numpy as jnp
    import jax.random as jr

    # Resolved at runtime from --ref, which ty cannot see.
    from flowlenia import flowlenia_vanilla as fv  # ty: ignore[unresolved-import]
    from flowlenia.utils import (  # ty: ignore[unresolved-import]
        conn_from_matrix,
        get_kernels,
        growth,
        sobel,
    )

    return jnp, jr, fv, conn_from_matrix, get_kernels, growth, sobel


def write(d: Path, name: str, arr) -> dict:
    a = np.asarray(arr, dtype="<f4")
    a.tofile(d / f"{name}.f32")
    return {"file": f"{name}.f32", "shape": list(a.shape)}


def dump_case(
    ref_mods,
    case: str,
    seed: int,
    border: str,
    size: int,
    k: int,
    init: str = "patch",
    save_steps: list[int] = CENTRE_STEPS,
) -> None:
    """init: "patch" (example_fl.py's centred square), "full" (whole grid
    uniform, so edge cells carry mass and A ~ 1 occurs), or "corner" (a blob
    centred on (0, 0) that straddles both edges)."""
    jnp, jr, fv, conn_from_matrix, get_kernels, growth, sobel = ref_mods
    c0, c1 = conn_from_matrix(np.array([[k]]))
    cfg = fv.Config(X=size, Y=size, C=1, k=k, c0=c0, c1=c1, border=border)
    fl = fv.FlowLenia(cfg, key=jr.key(seed))

    _, key_a = jr.split(jr.key(seed))
    lo, hi = size * 44 // 128, size * 84 // 128
    s = fl.initialize()
    if init == "patch":
        # Same recipe as examples/example_fl.py, scaled to size.
        a0 = s.A.at[lo:hi, lo:hi, :].set(jr.uniform(key_a, (hi - lo, hi - lo, 1)))
    elif init == "full":
        a0 = jr.uniform(key_a, (size, size, 1))
    else:
        blob = s.A.at[:40, :40, :].set(jr.uniform(key_a, (40, 40, 1), minval=0.5, maxval=1.0))
        a0 = jnp.roll(blob, (-20, -20), axis=(0, 1))
    s = s.replace(A=a0)

    d = OUT / case
    d.mkdir(parents=True, exist_ok=True)
    arrays = {"A0": write(d, "A0", a0[:, :, 0])}

    # Step-1 intermediates, recomputed with the reference's own helpers and the
    # same expressions as FlowLenia.__call__ (debug aid for the port).
    fA = jnp.fft.fft2(a0, axes=(0, 1))
    u_raw = jnp.real(jnp.fft.ifft2(s.fK * fA[:, :, cfg.c0], axes=(0, 1)))
    u = (growth(u_raw, fl.m, fl.s) * fl.h)[:, :, cfg.c1[0]].sum(axis=-1, keepdims=True)
    nabla_u = sobel(u)
    nabla_a = sobel(a0.sum(axis=-1, keepdims=True))
    alpha = jnp.clip((a0[:, :, None, :] / cfg.C) ** 2, 0.0, 1.0)
    flow = nabla_u * (1 - alpha) - nabla_a * alpha
    arrays["step1_U_raw"] = write(d, "step1_U_raw", u_raw)  # [X, Y, k] pre-growth
    arrays["step1_U"] = write(d, "step1_U", u[:, :, 0])
    arrays["step1_F"] = write(d, "step1_F", flow[:, :, :, 0])  # [X, Y, 2]
    params = {"R": fl.R, "r": fl.r, "a": fl.a, "b": fl.b, "w": fl.w}
    kernels = get_kernels(size, size, k, params)  # real-space, centered, normalized
    arrays["kernels"] = write(d, "kernels", kernels)  # [X, Y, k]

    _, states = fl.rollout(s, steps=max(save_steps) + 1)
    for t in save_steps:
        # rollout's scan emits the state *before* each step: states.A[t] is after t steps.
        arrays[f"A{t}"] = write(d, f"A{t}", states.A[t][:, :, 0])

    mass = {str(t): float(np.asarray(states.A[t], dtype=np.float64).sum()) for t in save_steps}
    manifest = {
        "case": case,
        "seed": seed,
        "size": size,
        "C": 1,
        "k": k,
        "border": border,
        "init": init,
        "save_steps": save_steps,
        "dt": cfg.dt,
        "sigma": cfg.sigma,
        "dd": cfg.dd,
        "R": float(fl.R),
        "r": np.asarray(fl.r).tolist(),
        "m": np.asarray(fl.m).tolist(),
        "s": np.asarray(fl.s).tolist(),
        "h": np.asarray(fl.h).tolist(),
        "a": np.asarray(fl.a).tolist(),
        "b": np.asarray(fl.b).tolist(),
        "w": np.asarray(fl.w).tolist(),
        "init_patch": [lo, hi],
        "mass_A0": float(np.asarray(a0, dtype=np.float64).sum()),
        "mass": mass,
        "arrays": arrays,
    }
    (d / "manifest.json").write_text(json.dumps(manifest, indent=1))
    print(f"{case}: R={float(fl.R):.3f} mass0={manifest['mass_A0']:.4f} mass={mass}")


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--ref", type=Path, default=Path.home() / "code" / "FlowLenia")
    args = p.parse_args()
    mods = import_reference(args.ref)
    dump_case(mods, "wall_s1111", seed=1111, border="wall", size=128, k=10)
    dump_case(mods, "torus_s1111", seed=1111, border="torus", size=128, k=10)
    # Border coverage (wall clamp, torus wrap) and odd k, from the M1 check.
    for border in ("wall", "torus"):
        for init in ("full", "corner"):
            dump_case(
                mods,
                f"{border}_{init}_s5",
                seed=5,
                border=border,
                size=128,
                k=7,
                init=init,
                save_steps=EDGE_STEPS,
            )


if __name__ == "__main__":
    main()
