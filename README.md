# flow-lenia-web

A wgpu/WGSL implementation of [Flow-Lenia](https://arxiv.org/abs/2212.07906)
(mass-conservative continuous cellular automata), native first, with a browser
WebGPU build planned once the sim is validated. The reference implementation is
[Thomick/FlowLenia](https://github.com/Thomick/FlowLenia) (JAX).

Status: **round 0**, the viewer loop. The step is a placeholder
mass-conserving diffusion; the Flow-Lenia passes come in M1.

## Layout

- `crates/sim`: GPU core with no windowing. WGSL in `crates/sim/shaders/`,
  loaded at runtime for hot reload, with embedded fallbacks.
- `crates/viewer`: eframe/egui window. Play/step, steps per frame, brush,
  seeds, live total mass (f64 sum on the CPU), and shader hot reload.

## Run

```sh
cargo run --release -p viewer
```

Left drag paints mass, right drag erases. Keys: space play/pause, `.` step,
`r` random patch, `c` clear. Save any file in `crates/sim/shaders/` and the
viewer reloads it; a broken shader shows its error in the side panel and the
previous pipelines keep running.

## Checks

```sh
cargo test -p sim                            # default GPU
WGPU_ADAPTER_NAME=llvmpipe cargo test -p sim # software Vulkan, no GPU needed
cargo run --release -p viewer -- --probe target/probe/round0.png
```

`--probe` drives a scripted session (seed, 240 steps, a synthetic brush
stroke), saves a window screenshot, prints a JSON summary of the mass readings
and exits.

Hooks: `git config core.hooksPath .githooks` (fmt + clippy).

## License

MIT
