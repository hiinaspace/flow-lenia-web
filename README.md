# flow-lenia-web

A wgpu/WGSL implementation of [Flow-Lenia](https://arxiv.org/abs/2212.07906)
(mass-conservative continuous cellular automata), native first, with a browser
WebGPU build planned once the sim is validated. The reference implementation is
[Thomick/FlowLenia](https://github.com/Thomick/FlowLenia) (JAX).

Status: **M2**. Two models, both matched against the JAX reference:

- **vanilla**: one global rule, any channel wiring (C <= 4).
- **multispecies** (parameter embedding, `flowlenia_params.py`): each cell
  carries its own kernel weights P, which travel with its mass. Each gene is
  inherited from one source cell by softmax sampling on the mass it sends.
  Beam mutation perturbs P in random squares, and seeds start with a block grid
  of random rule weights. Three channels, k = 15 (the large-map wiring).

Next: directed rule search.

## Layout

- `crates/sim`: GPU core with no windowing. Per-step passes, one shader each
  in `shaders/`: `conv` (load + spectral multiply), `fft` (shared-memory
  radix-2, one line per workgroup), `growth`, `flow`, `transport` (gather
  reintegration tracking; `transport_mix` also samples P), `mutate`; plus
  `brush`, `stamp` and `render`; `particles` is an alternative transport
  (`Sim::particles = Some(k)`): genome-carrying particles that resample to
  cell centres every k steps. Shaders load from `crates/sim/shaders/` at runtime
  for hot reload, with embedded fallbacks. `src/rule.rs` holds rules,
  kernels, wiring and model configs.
- `crates/viewer`: eframe/egui window. Play/step, steps per frame, brush,
  model (vanilla / multispecies), rules (reference or random), wall/torus,
  dt, θ_A, mixing β, mutation, seeds (patch, scatter, full map, species
  blocks), render (mass; channels as raw RGB or mixed in Oklab; species by
  PCA of P or the reference hue), live total mass, shader hot
  reload. `--size N` picks the grid. Tools: mass brush, push (attract /
  repel), smudge, flow (paint a static current, shown as arrows), clone
  (right click picks a live source point in any environment, left click
  stamps mass, rules or both), emit (a source that keeps stamping at random
  spots in a region), and painted mutation-rate and per-channel sink fields.
  Forces: gravity, pull to the centre (a little planet), the painted field's
  gain, and momentum. A mutation gradient calms the centre or the rim.
- Palette (right panel): more environments ("cultures"), each its own sim
  with its own rule, settings and speed. Click one to view and edit it with
  the same controls; speed 0 freezes it as a stored organism (Freeze source
  makes one from the clone source). Fork view copies the current one. Save
  writes every culture, emitters included, to
  `~/.local/share/flow-lenia/palettes/<name>/`; Load adds a saved palette's
  cultures. State is raw f32, so a 512² culture is ~20 MB.
- `crates/search`: rule/model search, census, assays and export (see Search).
- `tools/golden`: uv project that dumps reference states from
  Thomick/FlowLenia (CPU JAX, pinned to the reference's 2024 versions) into
  `crates/sim/tests/golden/`, plus each case's float64 self-divergence.

## Run

```sh
cargo run --release -p viewer            # natto; add --size 1024 on a big GPU
```

Left drag paints mass, right drag erases. Keys: space play/pause, `.` step,
`r` patch, `s` scatter, `f` full map, `n` random rule, `c` clear. Save any
file in `crates/sim/shaders/` and the viewer reloads it; a broken shader
shows its error in the side panel and the previous pipelines keep running.

On NixOS (sayu): `nix-shell --run 'cargo run --release -p viewer'`.
`shell.nix` puts `/run/opengl-driver/lib` on the library path; without it
wgpu silently falls back to llvmpipe on the CPU.

## Search

`crates/search` searches over rules and model switches. A genome is a model family (vanilla C=1, or multispecies C=3 with per-cell P), the global rule, an initial-fill fraction, dt, θ_A, mixing β, mutation rate, and switch genes for momentum, gravity and pull. It maps to and from [0, 1]^d. Every evaluation is (genome hash, seed). Episodes are reproducible: `Sim::reseed` keys both RNGs, and chunking doesn't change trajectories.

- **Metrics** run on a 64² coarse field (creature scale):
  - coefficient of variation;
  - share of cells holding 90% of the mass;
  - activity over hundreds of steps, and coherence over the last 20;
  - compressibility;
  - bodies, and their median size;
  - effective species and genome-bin turnover (multispecies).

  The lifelike score gates on these. `--objective evo` adds a species × turnover reward.
- **Arms**: `search <dir> <vanilla|multi|forces> [--random] [--particles K] [--objective evo] [--seed-from <dir>] [--hours H] [--n N] [--steps S] [--pilot P] [--disk-gb G]`.
  - Each arm runs a random pilot.
  - It then fixes a 20×20 MAP-Elites grid (activity × compressibility) from the pilot's percentiles.
  - It mutates elites, replicating them on 3 fresh seeds and keeping the lower score.
  - Ties replace the incumbent half the time (neutral drift).
  - Thumbnails are saved for insertions only, and the run stops at the disk cap.
  - `--random` is the same-budget control.
  - The output goes in `evals.jsonl`, `archive.json`, `replicates.jsonl`, `genomes/` and `thumbs/`, and a restarted arm resumes from them.
- **Tools**: `search replay`, `export` (GIFs + a palette loadable with `viewer --load NAME`), `assay` (long-run evolution timelapse with species / novelty / turnover curves), `census` (Catagolue-style body codes: S static, P pulsing, G glider, Z unsettled, with symmetry order, mass and size bins), and `dispstat`.
- **`tools/night/`**:
  - `overnight.sh` supervises an arm. It adopts or restarts it, and kills it after a 15-minute stall.
  - `sheet.py` makes contact sheets.
  - `gallery.py` builds a one-page gallery. With `--fm` it picks visually diverse elites using DINOv2 (`tools/fm`, needs `LD_LIBRARY_PATH=/run/opengl-driver/lib`).
- **Throughput** on the 4090 (multispecies, 256², 1500 steps, metrics included): ~2.8 evaluations/s for one process. Several processes share the GPU without much total gain.

## Checks

```sh
cargo test --release -p sim       # ~25 s on a 4090, minutes on a 780M
WGPU_ADAPTER_NAME=llvmpipe cargo test -p sim --test golden --test round0
cargo run --release -p sim --example snapshot -- out.png 3000 multi:1 full torus 512
cargo run --release -p viewer -- --probe out.png 1500 full torus multi:1
```

- `golden`: kernels, step-1 intermediates and trajectories against the
  reference: one channel (wall, torus, edge-touching, odd k), three channels,
  and parameter embedding. Trajectory bounds scale with how far the
  reference's own float64 rerun drifts from its f32 run at that step; the
  3-channel rules are chaotic enough that neither is predictable by step 50.
- `colour`: Oklab channel mixing (pure channel saturated, equal parts grey,
  lightness tracks mass); PCA species colouring separates species, holds
  still across frames, and stays grey for a monoculture.
- `forces`: gravity and pull move mass the right way and conserve it;
  momentum speeds a falling blob up and lets it coast; the painted field,
  mouse push and smudge act locally; clone stamps copy mass and P
  separately; a mutation gradient of 1 spares the centre; sinks drain only
  their channels; a painted mutation field steers beams; stamps wrap and
  snapshots round-trip.
- `particles`: particle transport resampled every step matches grid
  transport (20 steps, both borders); long-lived particles conserve mass.
- `mixing`: gene values are selected, never blended; reference softmax with
  no mass is uniform over the window; beam mutation shifts one square.
- `mass`: relative drift over 10k steps at 512² (gate 1e-4).
- `snapshot`: headless run to PNG. `--probe` drives the real window through a
  scripted session and saves a screenshot; it only advances while the window
  is visible.
- Tests run serially (`.cargo/config.toml`): in parallel, each with its own
  device, they hung on NVIDIA.

Regenerate goldens: `cd tools/golden && uv run python dump_golden.py --ref ~/code/FlowLenia`.

## Notes from the port

- Motion runs ~1.5x the nominal displacement for small moves. With sigma
  0.65 the reintegration box is 1.3 cells wide but each cell's overlap is
  capped at 1, which skews moved mass forward (d = 0.1 moves the centroid
  ~0.154). This is the reference's transport, not the forces; momentum
  carries the nominal displacement.
- Mass: the reference loses about 1.5e-7 relative per step. The port
  normalizes each source by the sum of its own f32 overlap weights, dividing
  per axis with FMA-corrected division (RADV's f32 division is biased).
  Drift at σ = 0.65 is then unbiased (about 5e-6 over 10k steps). At σ = 0.6
  (multispecies) a small bias remains, about -4e-5 over 10k steps. Nearly
  every cell divides by the same 1.2, and f32 division by 6/5 lands on few
  rounding residues. Exact conservation would need fixed-point transport.
- Mixing: the reference's `stoch_gene_wise` crashes at 2cd3acd (a size-1 axis
  breaks a transpose). Its evident intent, sampling with probability ∝
  exp(mass sent), scrambles P into per-cell noise once mass is about 1 per
  cell. So does sampling ∝ mass. Its softmax variants' `beta_param` of 1000
  keeps species coherent, and is the default here.
- Keep each GPU submission short: `Sim::step` splits work into roughly 25 ms
  submissions. Single 1.6 s submissions triggered amdgpu ring resets on an
  iGPU that also drives the desktop.

Hooks: `git config core.hooksPath .githooks` (fmt + clippy; ruff + ty for
`tools/golden`).

## License

MIT
