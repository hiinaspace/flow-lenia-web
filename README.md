# flow-lenia-web

A wgpu/WGSL implementation of [Flow-Lenia](https://arxiv.org/abs/2212.07906)
(mass-conservative continuous cellular automata), native first, with a browser
WebGPU build planned once the sim is validated. The reference implementation is
[Thomick/FlowLenia](https://github.com/Thomick/FlowLenia) (JAX).

Status: **M1**, vanilla single-channel Flow-Lenia (one channel, k = 10
kernels), matched against the JAX reference. Multi-channel rules and rule
sampling are M2; parameter embedding (multispecies) is M3.

## Layout

- `crates/sim`: GPU core with no windowing.
  - `shaders/lenia.wgsl`: per-step passes (load, spectral multiply, growth,
    flow, reintegration-tracking transport).
  - `shaders/fft.wgsl`: shared-memory radix-2 FFT, one line per workgroup.
  - `src/rule.rs`: rule parameters and kernel construction.
  - Shaders load from `crates/sim/shaders/` at runtime for hot reload, with
    embedded fallbacks.
- `crates/viewer`: eframe/egui window. Play/step, steps per frame, brush,
  rules (reference or random), wall/torus, dt, seeds (patch, scatter), live
  total mass (f64 sum on the CPU), shader hot reload.
- `tools/golden`: uv project that dumps reference states from
  Thomick/FlowLenia (CPU JAX, pinned to the reference's 2024 versions) into
  `crates/sim/tests/golden/`.

## Run

```sh
cargo run --release -p viewer
```

Left drag paints mass, right drag erases. Keys: space play/pause, `.` step,
`r` new patch, `s` scatter, `n` random rule, `c` clear. Save any file in
`crates/sim/shaders/` and the viewer reloads it; a broken shader shows its
error in the side panel and the previous pipelines keep running.

## Checks

```sh
cargo test --release -p sim                            # ~80 s on a 780M (10k-step mass tests)
WGPU_ADAPTER_NAME=llvmpipe cargo test -p sim --test golden --test round0
cargo run --release -p sim --example snapshot -- out.png 1500 ref scatter torus
cargo run --release -p viewer -- --probe out.png 1500 scatter torus
```

- `golden`: kernels, step-1 intermediates and states to step 200 against the
  reference, wall and torus; plus whole-grid and corner-straddling cases
  (odd k = 7) that exercise the wall clamp and torus wrap.
- `mass`: relative mass drift over 10k steps at 512² (gate 1e-4; measured
  about 5e-6).
- `snapshot`: headless run to PNG. `--probe` drives the real window through a
  scripted session and saves a screenshot; it only advances while the window
  is visible.

Regenerate goldens: `cd tools/golden && uv run python dump_golden.py --ref ~/code/FlowLenia`.

## Notes from the port

- The reference loses mass at about 1.5e-7 relative per step (f32 rounding
  in its transport). The port normalizes each source cell by the sum of its
  own f32 overlap weights, divides per axis, and corrects the division with
  an FMA residual (RADV's f32 division is biased). Mass drift is then an
  unbiased random walk.
- Keep each GPU submission short: `Sim::step` splits work into ~25 ms
  submissions after single 1.6 s submissions triggered amdgpu ring resets on
  an iGPU that also drives the desktop.

Hooks: `git config core.hooksPath .githooks` (fmt + clippy; ruff + ty for
`tools/golden`).

## License

MIT
