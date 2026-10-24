"""GPU throughput of the reference multispecies Flow-Lenia (Thomick/FlowLenia, JAX CUDA).

For comparison with this repo's wgpu simulator. Builds the reference's
parameter-embedding model (flowlenia_params.FlowLeniaParams) with the
large-map wiring, vmaps B independent worlds (each with its own
Rule_space.sample params and initial state) over the reference's own
`rollout_` (a jitted fori_loop over `FlowLeniaParams.__call__`), and reports
world-steps/s with compile time kept apart from steady-state time.

Usage (from tools/jaxbench):
    uv run python bench.py --out results.json            # full sweep
    uv run python bench.py --quick --out quick.json      # smoke test

When run as a script, LD_LIBRARY_PATH gets /run/opengl-driver/lib (NixOS
libcuda; the process re-execs itself if it was missing), and
XLA_PYTHON_CLIENT_PREALLOCATE defaults to false so the run doesn't grab 75%
of VRAM. Each (size, B) case runs in its own child process, so the reported
peak memory is per case and an OOM can't poison later cases.
"""

import argparse
import importlib
import json
import os
import platform
import subprocess
import sys
import time
import traceback
import types
from functools import partial
from pathlib import Path

import numpy as np

LARGE_MAP_M = [[3, 1, 1], [1, 3, 1], [1, 1, 3]]
DRIVER_LIB = "/run/opengl-driver/lib"


def ensure_env() -> None:
    """Script entry only (never on import): put NixOS's libcuda on
    LD_LIBRARY_PATH, re-exec'ing since the loader reads it only at startup,
    and default XLA_PYTHON_CLIENT_PREALLOCATE to false. Must run before jax
    is imported."""
    os.environ.setdefault("XLA_PYTHON_CLIENT_PREALLOCATE", "false")
    paths = os.environ.get("LD_LIBRARY_PATH", "").split(":")
    if os.path.isdir(DRIVER_LIB) and DRIVER_LIB not in paths:
        env = dict(os.environ)
        env["LD_LIBRARY_PATH"] = ":".join(p for p in (DRIVER_LIB, *paths) if p)
        os.execve(sys.executable, [sys.executable, *sys.argv], env)


def import_ref(ref: Path):
    """Import the reference from --ref, stubbing vizutils (moviepy etc.) as
    tools/golden/dump_golden.py does, so the model code runs unmodified."""
    sys.path.insert(0, str(ref))
    viz = types.ModuleType("flowlenia.vizutils")
    for name in ("display_fl", "VideoWriter", "img_from_flp"):
        viz.__dict__[name] = lambda *a, **k: None
    sys.modules["flowlenia.vizutils"] = viz
    fp = importlib.import_module("flowlenia.flowlenia_params")
    utils = importlib.import_module("flowlenia.utils")
    return fp, utils


def gpu_sharing_snapshot() -> dict:
    """Other compute processes / utilization on the GPU right now, so results
    taken on a shared device are flagged."""
    out = {}
    try:
        q = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=name,driver_version,utilization.gpu,memory.used,memory.total",
                "--format=csv,noheader",
            ],
            capture_output=True,
            text=True,
            timeout=10,
        )
        out["gpu"] = q.stdout.strip()
        q = subprocess.run(
            ["nvidia-smi", "--query-compute-apps=pid,process_name,used_memory", "--format=csv,noheader"],
            capture_output=True,
            text=True,
            timeout=10,
        )
        apps = [line for line in q.stdout.strip().splitlines() if line]
        mine = str(os.getpid())
        out["other_compute_apps"] = [a for a in apps if not a.startswith(mine + ",")]
    except Exception as e:  # nvidia-smi missing etc.
        out["error"] = repr(e)
    return out


def is_oom(e: BaseException) -> bool:
    s = str(e)
    return "RESOURCE_EXHAUSTED" in s or "Out of memory" in s or "out of memory" in s


class Bench:
    def __init__(self, args, fp, utils):
        import jax
        import jax.numpy as jnp
        import jax.random as jr

        self.jax, self.jnp, self.jr, self.fp = jax, jnp, jr, fp
        self.args = args
        M = np.array(LARGE_MAP_M)
        self.C, self.k = len(M), int(M.sum())
        self.c0, self.c1 = utils.conn_from_matrix(M)

    def model(self, size: int):
        fp, jr = self.fp, self.jr
        a = self.args
        # Config defaults already match: dd=5, dt=0.2, sigma=0.6, n=2,
        # theta_A=2.0, beta_param=1000. Set them explicitly anyway.
        cfg = fp.Config(
            X=size,
            Y=size,
            C=self.C,
            k=self.k,
            c0=self.c0,
            c1=self.c1,
            dd=5,
            dt=0.2,
            sigma=0.6,
            n=2,
            theta_A=2.0,
            beta_param=1000.0,
            border="torus",
            mix_rule=a.mix,
        )
        clbck = (
            partial(fp.beam_mutation, sz=a.beam_size, p=a.beam_p) if a.beam_p > 0 else None
        )
        return fp.FlowLeniaParams(cfg, callback=clbck, key=jr.key(a.seed))

    def init_worlds(self, flp, size: int, B: int, seed: int):
        """B states, each from its own Rule_space.sample and its own random
        patch (dump_golden's centred-patch recipe, scaled to size)."""
        jax, jr = self.jax, self.jr
        lo, hi = size * 44 // 128, size * 84 // 128

        def one(key):
            kp, ka = jr.split(key)
            params = flp.rule_space.sample(kp)
            s = flp.initialize(params)
            A = s.A.at[lo:hi, lo:hi, :].set(jr.uniform(ka, (hi - lo, hi - lo, self.C)))
            return s.replace(A=A)

        keys = jr.split(jr.key(seed), B)
        states = jax.jit(jax.vmap(one))(keys)
        flp.current_params = flp.default_params  # initialize() stored a tracer
        return states, jr.split(jr.key(seed + 1), B)

    def run_case(self, size: int, B: int) -> dict:
        jax = self.jax
        a = self.args
        S = a.steps
        rec = {"size": size, "B": B, "steps": S, "status": "ok"}
        flp = self.model(size)

        # One world-step per call of the reference's own step; rollout_ is its
        # fori_loop over __call__. vmap over (state, key) gives each world its
        # own params (embedded in State: fK, m, s, P) and RNG stream.
        def roll(states, keys):
            return jax.vmap(lambda s, k: flp.rollout_(s, k, steps=S))(states, keys)

        stepper = jax.jit(roll, donate_argnums=(0,))
        try:
            states, keys = self.init_worlds(flp, size, B, a.seed)
            jax.block_until_ready(states)
            state_bytes = sum(x.nbytes for x in jax.tree_util.tree_leaves(states))
            rec["state_bytes_per_world"] = state_bytes // B
            rec["mass0_per_world"] = [
                round(float(m), 3) for m in np.asarray(states.A.sum(axis=(1, 2, 3)), dtype=np.float64)
            ]

            t0 = time.perf_counter()
            compiled = stepper.lower(states, keys).compile()
            rec["compile_s"] = time.perf_counter() - t0
            # Warm-up (first execution: autotuning, allocator growth).
            t0 = time.perf_counter()
            states = compiled(states, keys)
            jax.block_until_ready(states)
            rec["warmup_s"] = time.perf_counter() - t0

            times = []
            for _ in range(a.repeats):
                t0 = time.perf_counter()
                states = compiled(states, keys)
                jax.block_until_ready(states)
                times.append(time.perf_counter() - t0)
            best = min(times)
            rec["run_s"] = times
            rec["world_steps_per_s"] = B * S / best
            rec["steps_per_s_per_world"] = S / best
            rec["world_steps_per_s_median"] = B * S / float(np.median(times))

            mass = np.asarray(states.A.sum(axis=(1, 2, 3)), dtype=np.float64)
            rec["finite"] = bool(np.isfinite(np.asarray(states.A)).all())
            rec["mass_per_world"] = [round(float(m), 3) for m in mass]
            try:
                # Each case runs in its own process, so this peak is the case's.
                stats = jax.devices()[0].memory_stats() or {}
                if "peak_bytes_in_use" in stats:
                    rec["device_peak_bytes"] = int(stats["peak_bytes_in_use"])
                    rec["peak_bytes_per_world"] = int(stats["peak_bytes_in_use"]) // B
            except Exception:
                pass
        except Exception as e:
            if is_oom(e):
                rec["status"] = "oom"
                rec["error"] = str(e).splitlines()[0][:400]
            else:
                rec["status"] = "error"
                rec["error"] = traceback.format_exc()[-2000:]
        return rec


def run_child(a, size: int, B: int) -> dict:
    """One case in a fresh process: per-case peak memory, and an OOM can't
    leave the parent's allocator fragmented."""
    cmd = [
        sys.executable, os.path.abspath(__file__), "--one-case", str(size), str(B),
        "--ref", str(a.ref), "--steps", str(a.steps), "--repeats", str(a.repeats),
        "--mix", a.mix, "--beam-p", str(a.beam_p), "--beam-size", str(a.beam_size),
        "--seed", str(a.seed),
    ]  # fmt: skip
    q = subprocess.run(cmd, capture_output=True, text=True)
    for line in reversed(q.stdout.splitlines()):
        if line.startswith("RESULT "):
            return json.loads(line[len("RESULT "):])
    tail = (q.stderr or q.stdout)[-2000:]
    status = "oom" if is_oom(Exception(tail)) else "error"
    return {"size": size, "B": B, "steps": a.steps, "status": status,
            "error": f"child exited {q.returncode}: {tail}"}  # fmt: skip


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    p.add_argument("--ref", type=Path, default=Path.home() / "code" / "FlowLenia")
    p.add_argument("--sizes", type=int, nargs="+", default=[128, 256])
    p.add_argument("--batch", "-B", type=int, nargs="+", default=[1, 4, 16, 64])
    p.add_argument("--steps", type=int, default=500, help="steps per timed call")
    p.add_argument("--repeats", type=int, default=3, help="timed calls per case (best is reported)")
    p.add_argument(
        "--mix",
        default="stoch_softmax",
        help="reference mix_rule. Default stoch_softmax: categorical over the window with "
        "logits = beta_param * mass (whole P vector), the closest working rule to our "
        "gene-wise softmax-1000 (stoch_softmax_gene_wise crashes in the reference)",
    )
    p.add_argument("--beam-p", type=float, default=0.05, help="beam_mutation p per step; 0 = no callback")
    p.add_argument("--beam-size", type=int, default=10, help="beam_mutation sz (large_map uses 10)")
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--quick", action="store_true", help="smoke test: size 128, B 1 4, 20 steps, 1 repeat")
    p.add_argument("--out", type=Path, default=Path("jaxbench_results.json"))
    p.add_argument("--one-case", type=int, nargs=2, metavar=("SIZE", "B"), help=argparse.SUPPRESS)
    a = p.parse_args()
    if a.one_case:
        fp, utils = import_ref(a.ref)
        rec = Bench(a, fp, utils).run_case(*a.one_case)
        print("RESULT " + json.dumps(rec), flush=True)
        return
    if a.quick:
        a.sizes, a.batch, a.steps, a.repeats = [128], [1, 4], 20, 1

    import jax

    fp, utils = import_ref(a.ref)
    dev = jax.devices()[0]
    print(f"jax {jax.__version__} on {dev} ({dev.platform}); mix={a.mix} beam_p={a.beam_p}", flush=True)
    result = {
        "argv": sys.argv,
        "config": {
            "sizes": a.sizes,
            "batch": a.batch,
            "steps": a.steps,
            "repeats": a.repeats,
            "mix_rule": a.mix,
            "beam_mutation": {"p": a.beam_p, "sz": a.beam_size} if a.beam_p > 0 else None,
            "M": LARGE_MAP_M,
            "C": 3,
            "k": 15,
            "border": "torus",
            "dd": 5,
            "sigma": 0.6,
            "theta_A": 2.0,
            "beta_param": 1000.0,
            "quick": a.quick,
        },
        "env": {
            "python": platform.python_version(),
            "jax": jax.__version__,
            "jaxlib": importlib.import_module("jaxlib").__version__,
            "device": str(dev),
            "platform": dev.platform,
            "XLA_PYTHON_CLIENT_PREALLOCATE": os.environ.get("XLA_PYTHON_CLIENT_PREALLOCATE"),
        },
        "gpu_before": gpu_sharing_snapshot(),
        "cases": [],
    }
    if result["gpu_before"].get("other_compute_apps"):
        print(
            f"WARNING: {len(result['gpu_before']['other_compute_apps'])} other compute process(es) "
            "on the GPU; timings are contaminated.",
            flush=True,
        )
    hdr = f"{'size':>5} {'B':>4} {'compile s':>9} {'warm s':>7} {'world-steps/s':>14} {'steps/s/world':>14} {'peakMB/wld':>10}  status"
    print(hdr, flush=True)
    for size in a.sizes:
        failed_at = None
        for B in sorted(a.batch):
            if failed_at is not None:
                result["cases"].append(
                    {"size": size, "B": B, "status": "skipped", "error": f"OOM at B={failed_at}"}
                )
                print(f"{size:>5} {B:>4} {'':>9} {'':>7} {'':>14} {'':>14} {'':>10}  skipped (OOM at B={failed_at})")
                continue
            r = run_child(a, size, B)
            result["cases"].append(r)
            if r["status"] == "oom":
                failed_at = B
            mb = r.get("peak_bytes_per_world", 0) / 2**20
            print(
                f"{size:>5} {B:>4} {r.get('compile_s', float('nan')):>9.2f} "
                f"{r.get('warmup_s', float('nan')):>7.2f} "
                f"{r.get('world_steps_per_s', float('nan')):>14.1f} "
                f"{r.get('steps_per_s_per_world', float('nan')):>14.1f} {mb:>10.1f}  {r['status']}"
                + (f": {r['error'].strip().splitlines()[-1]}" if r["status"] != "ok" else ""),
                flush=True,
            )
            a.out.parent.mkdir(parents=True, exist_ok=True)
            a.out.write_text(json.dumps(result, indent=1))
    result["gpu_after"] = gpu_sharing_snapshot()
    a.out.write_text(json.dumps(result, indent=1))
    print(f"wrote {a.out}")


if __name__ == "__main__":
    ensure_env()
    main()
