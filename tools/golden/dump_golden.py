"""Dump golden states from the reference Flow-Lenia (Thomick/FlowLenia, JAX on CPU).

Writes raw little-endian f32 arrays plus a JSON manifest per case into
crates/sim/tests/golden/<case>/. Arrays keep the reference's channel-last
layout: A is [X, Y, C], P is [X, Y, k], F is [X, Y, 2, C] (for C = 1 these are
byte-identical to [X, Y] and [X, Y, 2]).

Usage: uv run python dump_golden.py [--ref ~/code/FlowLenia]
"""

import argparse
import importlib
import json
import sys
import types
from pathlib import Path

import numpy as np

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "crates" / "sim" / "tests" / "golden"
CENTRE_STEPS = [1, 2, 10, 50, 100, 200]
EDGE_STEPS = [1, 2, 5, 20, 50]
# examples/example_fl.py and experiments/large_map/exp_large_map.py
EXAMPLE_M = [[3, 1, 0], [0, 3, 1], [1, 0, 3]]
LARGE_MAP_M = [[3, 1, 1], [1, 3, 1], [1, 1, 3]]


class Ref:
    """The reference modules, imported from --ref at runtime."""

    def __init__(self, ref: Path):
        sys.path.insert(0, str(ref))
        # The model modules import vizutils only for display/video; it drags in
        # moviepy, pandas and matplotlib. Stub it so the algorithm code runs
        # unmodified.
        viz = types.ModuleType("flowlenia.vizutils")
        for name in ("display_fl", "VideoWriter", "img_from_flp"):
            viz.__dict__[name] = lambda *a, **k: None
        sys.modules["flowlenia.vizutils"] = viz
        import jax.numpy as jnp
        import jax.random as jr

        # Resolved at runtime from --ref, which static tools cannot see.
        environments = importlib.import_module("flowlenia.environments")
        utils = importlib.import_module("flowlenia.utils")
        fp = importlib.import_module("flowlenia.flowlenia_params")
        fv = importlib.import_module("flowlenia.flowlenia_vanilla")

        self.jnp, self.jr, self.fv, self.fp, self.env, self.utils = (
            jnp,
            jr,
            fv,
            fp,
            environments,
            utils,
        )


def write(d: Path, name: str, arr) -> dict:
    a = np.asarray(arr, dtype="<f4")
    a.tofile(d / f"{name}.f32")
    return {"file": f"{name}.f32", "shape": list(a.shape)}


def rule_fields(R, r, m, s, h, a, b, w) -> dict:
    return {
        "R": float(R),
        "r": np.asarray(r).tolist(),
        "m": np.asarray(m).tolist(),
        "s": np.asarray(s).tolist(),
        "h": np.asarray(h).tolist(),
        "a": np.asarray(a).tolist(),
        "b": np.asarray(b).tolist(),
        "w": np.asarray(w).tolist(),
    }


def step1_flow(ref: Ref, a0, u, theta_a: float, n: int):
    """F = sobel(U) (1 - alpha) - sobel(sum A) alpha, as in both models."""
    jnp, sobel = ref.jnp, ref.utils.sobel
    alpha = jnp.clip((a0[:, :, None, :] / theta_a) ** n, 0.0, 1.0)
    return sobel(u) * (1 - alpha) - sobel(a0.sum(axis=-1, keepdims=True)) * alpha


def dump_vanilla(
    ref: Ref,
    case: str,
    seed: int,
    border: str,
    size: int,
    M: list[list[int]],
    init: str = "patch",
    save_steps: list[int] = CENTRE_STEPS,
) -> None:
    """Vanilla FlowLenia. init: "patch" (example_fl.py's centred square),
    "full" (whole grid uniform, so edge cells carry mass and A ~ 1 occurs), or
    "corner" (a blob centred on (0, 0) that straddles both edges)."""
    jnp, jr, fv, utils = ref.jnp, ref.jr, ref.fv, ref.utils
    C, k = len(M), int(np.sum(M))
    c0, c1 = utils.conn_from_matrix(np.array(M))
    cfg = fv.Config(X=size, Y=size, C=C, k=k, c0=c0, c1=c1, border=border)
    fl = fv.FlowLenia(cfg, key=jr.key(seed))

    _, key_a = jr.split(jr.key(seed))
    lo, hi = size * 44 // 128, size * 84 // 128
    s = fl.initialize()
    if init == "patch":
        # Same recipe as examples/example_fl.py, scaled to size.
        a0 = s.A.at[lo:hi, lo:hi, :].set(jr.uniform(key_a, (hi - lo, hi - lo, C)))
    elif init == "full":
        a0 = jr.uniform(key_a, (size, size, C))
    else:
        blob = s.A.at[:40, :40, :].set(jr.uniform(key_a, (40, 40, C), minval=0.5, maxval=1.0))
        a0 = jnp.roll(blob, (-20, -20), axis=(0, 1))
    s = s.replace(A=a0)

    d = OUT / case
    d.mkdir(parents=True, exist_ok=True)
    arrays = {"A0": write(d, "A0", a0)}

    # Step-1 intermediates, recomputed with the reference's own helpers and the
    # same expressions as FlowLenia.__call__ (debug aid for the port).
    fA = jnp.fft.fft2(a0, axes=(0, 1))
    u_raw = jnp.real(jnp.fft.ifft2(s.fK * fA[:, :, cfg.c0], axes=(0, 1)))
    gu = utils.growth(u_raw, fl.m, fl.s) * fl.h
    u = jnp.dstack([gu[:, :, cfg.c1[c]].sum(axis=-1) for c in range(C)])
    arrays["step1_U_raw"] = write(d, "step1_U_raw", u_raw)  # [X, Y, k] pre-growth
    arrays["step1_U"] = write(d, "step1_U", u)
    arrays["step1_F"] = write(d, "step1_F", step1_flow(ref, a0, u, float(C), 2))
    params = {"R": fl.R, "r": fl.r, "a": fl.a, "b": fl.b, "w": fl.w}
    kernels = utils.get_kernels(size, size, k, params)  # real-space, centred, normalized
    arrays["kernels"] = write(d, "kernels", kernels)  # [X, Y, k]

    _, states = fl.rollout(s, steps=max(save_steps) + 1)
    for t in save_steps:
        # Vanilla rollout's scan emits the state *before* each step.
        arrays[f"A{t}"] = write(d, f"A{t}", states.A[t])

    mass = {str(t): float(np.asarray(states.A[t], dtype=np.float64).sum()) for t in save_steps}
    manifest = {
        "model": "vanilla",
        "case": case,
        "seed": seed,
        "size": size,
        "C": C,
        "k": k,
        "M": M,
        "c0": [int(x) for x in c0],
        "c1": [[int(x) for x in row] for row in c1],
        "border": border,
        "init": init,
        "save_steps": save_steps,
        "dt": cfg.dt,
        "sigma": cfg.sigma,
        "dd": cfg.dd,
        "theta_A": float(C),
        "n": 2,
        **rule_fields(fl.R, fl.r, fl.m, fl.s, fl.h, fl.a, fl.b, fl.w),
        "mass_A0": float(np.asarray(a0, dtype=np.float64).sum()),
        "mass": mass,
        "arrays": arrays,
    }
    (d / "manifest.json").write_text(json.dumps(manifest, indent=1))
    print(f"{case}: R={float(fl.R):.3f} mass0={manifest['mass_A0']:.4f} mass={mass}")


def dump_params(
    ref: Ref,
    case: str,
    seed: int,
    size: int,
    M: list[list[int]],
    init: str,
    save_steps: list[int],
) -> None:
    """Parameter-embedding FlowLenia (flowlenia_params.py), torus, no
    mutation callback.

    init "blocks": environments.init_activation_params_grid with an empty mask
    (whole map random, P set per block): only step 1 is deterministic, since
    mixing samples from JAX's RNG afterwards. init "const": a centred random
    patch with P = h everywhere, so mixing can only pick equal values and the
    whole trajectory is deterministic.
    """
    jnp, jr, fp, utils = ref.jnp, ref.jr, ref.fp, ref.utils
    C, k = len(M), int(np.sum(M))
    c0, c1 = utils.conn_from_matrix(np.array(M))
    # stoch_gene_wise crashes in the reference at 2cd3acd (its gene-wise
    # categorical keeps a size-1 axis, so the transpose in
    # _apply_stochastic_mixing gets a 5-D array). The A values compared here
    # don't depend on the mixing rule, so use the working whole-vector "stoch".
    cfg = fp.Config(X=size, Y=size, C=C, k=k, c0=c0, c1=c1, mix_rule="stoch")
    flp = fp.FlowLeniaParams(cfg, key=jr.key(seed))
    prm = flp.default_params
    if init == "blocks":
        s = ref.env.init_activation_params_grid(
            flp, jr.key(seed), init_mask=jnp.zeros((size, size)), n_clusters=4
        )
    else:
        s = flp.initialize()
        _, key_a = jr.split(jr.key(seed))
        lo, hi = size * 44 // 128, size * 84 // 128
        s = s.replace(A=s.A.at[lo:hi, lo:hi, :].set(jr.uniform(key_a, (hi - lo, hi - lo, C))))
    a0, p0 = s.A, s.P

    d = OUT / case
    d.mkdir(parents=True, exist_ok=True)
    arrays = {"A0": write(d, "A0", a0), "P0": write(d, "P0", p0)}

    fA = jnp.fft.fft2(a0, axes=(0, 1))
    u_raw = jnp.real(jnp.fft.ifft2(s.fK * fA[:, :, cfg.c0], axes=(0, 1)))
    gu = utils.growth(u_raw, s.m, s.s) * p0
    u = jnp.dstack([gu[:, :, cfg.c1[c]].sum(axis=-1) for c in range(C)])
    arrays["step1_U"] = write(d, "step1_U", u)
    arrays["step1_F"] = write(d, "step1_F", step1_flow(ref, a0, u, cfg.theta_A, cfg.n))

    _, states = flp.rollout(s, jr.key(seed + 1), steps=max(save_steps))
    for t in save_steps:
        # Params rollout's scan emits the state *after* each step.
        arrays[f"A{t}"] = write(d, f"A{t}", states.A[t - 1])
    if init == "const":
        drift = float(jnp.abs(states.P[-1] - p0).max())
        assert drift == 0.0, f"P changed under constant-P init: {drift}"

    mass = {str(t): float(np.asarray(states.A[t - 1], dtype=np.float64).sum()) for t in save_steps}
    manifest = {
        "model": "params",
        "case": case,
        "seed": seed,
        "size": size,
        "C": C,
        "k": k,
        "M": M,
        "c0": [int(x) for x in c0],
        "c1": [[int(x) for x in row] for row in c1],
        "border": cfg.border,
        "mix_rule": cfg.mix_rule,
        "init": init,
        "save_steps": save_steps,
        "deterministic_steps": save_steps if init == "const" else [1],
        "dt": cfg.dt,
        "sigma": cfg.sigma,
        "dd": cfg.dd,
        "theta_A": cfg.theta_A,
        "n": cfg.n,
        **rule_fields(prm.R, prm.r, prm.m, prm.s, prm.h, prm.a, prm.b, prm.w),
        "mass_A0": float(np.asarray(a0, dtype=np.float64).sum()),
        "mass": mass,
        "arrays": arrays,
    }
    (d / "manifest.json").write_text(json.dumps(manifest, indent=1))
    print(f"{case}: R={float(prm.R):.3f} mass0={manifest['mass_A0']:.4f} mass={mass}")


def add_f64_divergence(ref: Ref, case: str) -> None:
    """Rerun a dumped case in float64 from the same A0 and rule, and record
    max|A_f64 - A_f32| / max|A_f32| per saved step: how predictable the
    reference is from its own f32 run. Tests bound the port by this."""
    from jax.experimental import enable_x64

    jnp, jr, utils = ref.jnp, ref.jr, ref.utils
    d = OUT / case
    m = json.loads((d / "manifest.json").read_text())
    X, C, k = m["size"], m["C"], m["k"]
    c0, c1 = utils.conn_from_matrix(np.array(m["M"]))
    names = ["R", "r", "m", "s", "h", "a", "b", "w"]

    def load(name, planes):
        return np.fromfile(d / f"{name}.f32", dtype="<f4").reshape(X, X, planes)

    with enable_x64():
        a0 = jnp.asarray(load("A0", C), dtype=jnp.float64)
        f64 = {n: jnp.asarray(m[n], dtype=jnp.float64) for n in names}
        steps = m["save_steps"]
        if m["model"] == "vanilla":
            cfg = ref.fv.Config(X=X, Y=X, C=C, k=k, c0=c0, c1=c1, border=m["border"])
            fl = ref.fv.FlowLenia(cfg, key=jr.key(m["seed"]))
            for n in names:
                setattr(fl, n, f64[n])
            s = fl.initialize().replace(A=a0)
            _, states = fl.rollout(s, steps=max(steps) + 1)
            at = {t: np.asarray(states.A[t]) for t in steps}
        else:
            cfg = ref.fp.Config(X=X, Y=X, C=C, k=k, c0=c0, c1=c1, mix_rule="stoch")
            flp = ref.fp.FlowLeniaParams(cfg, key=jr.key(m["seed"]))
            s = flp.initialize(ref.fp.Params(**f64))
            p0 = jnp.asarray(load("P0", k), dtype=jnp.float64)
            s = s.replace(A=a0, P=p0, Pmix=p0)
            _, states = flp.rollout(s, jr.key(m["seed"] + 1), steps=max(steps))
            at = {t: np.asarray(states.A[t - 1]) for t in steps}
    div = {}
    for t in steps:
        want = load(f"A{t}", C).astype(np.float64)
        div[str(t)] = float(np.abs(at[t] - want).max() / np.abs(want).max())
    m["f64_divergence"] = div
    (d / "manifest.json").write_text(json.dumps(m, indent=1))
    print(f"  {case} f64 vs f32: " + ", ".join(f"A{t} {v:.1e}" for t, v in div.items()))


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--ref", type=Path, default=Path.home() / "code" / "FlowLenia")
    args = p.parse_args()
    ref = Ref(args.ref)
    dump_vanilla(ref, "wall_s1111", seed=1111, border="wall", size=128, M=[[10]])
    dump_vanilla(ref, "torus_s1111", seed=1111, border="torus", size=128, M=[[10]])
    # Border coverage (wall clamp, torus wrap) and odd k, from the M1 check.
    for border in ("wall", "torus"):
        for init in ("full", "corner"):
            dump_vanilla(
                ref,
                f"{border}_{init}_s5",
                seed=5,
                border=border,
                size=128,
                M=[[7]],
                init=init,
                save_steps=EDGE_STEPS,
            )
    # Multi-channel vanilla: examples/example_fl.py's configuration.
    dump_vanilla(ref, "c3_wall_s1111", seed=1111, border="wall", size=128, M=EXAMPLE_M)
    # Parameter embedding, large-map connection matrix.
    dump_params(
        ref,
        "params_blocks_s7",
        seed=7,
        size=128,
        M=LARGE_MAP_M,
        init="blocks",
        save_steps=[1, 2, 10],
    )
    dump_params(
        ref,
        "params_const_s7",
        seed=7,
        size=128,
        M=LARGE_MAP_M,
        init="const",
        save_steps=[1, 2, 10, 50, 100],
    )
    for case in sorted(p.name for p in OUT.iterdir() if p.is_dir()):
        add_f64_divergence(ref, case)


if __name__ == "__main__":
    main()
