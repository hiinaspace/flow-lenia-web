//! GPU simulation core: owns the grid buffers and compute pipelines, no windowing.
//!
//! Flow-Lenia ported from Thomick/FlowLenia: multi-channel vanilla
//! (`flowlenia_vanilla.py`) and parameter embedding (`flowlenia_params.py`,
//! gene-wise stochastic mixing, beam mutation). Shaders load from a directory
//! at runtime (for hot reload) and fall back to copies embedded at build time.

pub mod rule;

use std::path::{Path, PathBuf};

pub use rule::{Border, Config, Mixing, Rule};
use serde::{Deserialize, Serialize};
pub use wgpu;

pub const SHADER_NAMES: [&str; 10] = [
    "conv",
    "fft",
    "growth",
    "flow",
    "transport",
    "mutate",
    "brush",
    "render",
    "stamp",
    "particles",
];

const EMBEDDED: [(&str, &str); 10] = [
    ("conv", include_str!("../shaders/conv.wgsl")),
    ("fft", include_str!("../shaders/fft.wgsl")),
    ("growth", include_str!("../shaders/growth.wgsl")),
    ("flow", include_str!("../shaders/flow.wgsl")),
    ("transport", include_str!("../shaders/transport.wgsl")),
    ("mutate", include_str!("../shaders/mutate.wgsl")),
    ("brush", include_str!("../shaders/brush.wgsl")),
    ("render", include_str!("../shaders/render.wgsl")),
    ("stamp", include_str!("../shaders/stamp.wgsl")),
    ("particles", include_str!("../shaders/particles.wgsl")),
];

/// Directory holding the source shaders in this checkout.
pub fn default_shader_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

const WG: u32 = 8;
/// Largest grid side the shared-memory FFT supports (fft.wgsl's `sh` array).
pub const MAX_N: u32 = 2048;
/// Shader limits: growth/transport accumulate up to 4 channels; the step
/// uniform carries up to 32 mutation deltas; the mixing window is <= 11 x 11.
pub const MAX_CHANNELS: usize = 4;
pub const MAX_KERNELS: usize = 32;
pub const MAX_DD: i32 = 5;
/// render.wgsl's `Pca`: mean and three axes over MAX_KERNELS genes, plus sd.
const PCA_BYTES: u64 = (MAX_KERNELS as u64 * 4 + 4) * 4;
/// Per-step uniform entries (one per step in a submission), 256-byte aligned
/// for dynamic offsets.
const STEP_STRIDE: u64 = 256;
const MAX_BATCH: u32 = 64;

/// Beam mutation (reference `beam_mutation`): each step, with probability
/// `p`, add one N(0, 1) delta per gene to P over a random `size` x `size`
/// square. Only applies with parameter embedding.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mutation {
    pub p: f32,
    pub size: u32,
    /// Spatial rate gradient in [-1, 1]. 0 is uniform. Positive damps the
    /// centre: a square centred at radius r (of n / 2, capped at 1) is kept
    /// with probability 1 - g (1 - r), so the centre's rate is p (1 - g) and
    /// the rim's p. Negative damps the rim the same way.
    pub gradient: f32,
}

impl Default for Mutation {
    fn default() -> Self {
        Self {
            p: 0.0,
            size: 10,
            gradient: 0.0,
        }
    }
}

/// Persistent external forces, in F's units (the flow before `dt`). Vectors
/// are (x, y) in grid cells, y down.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forces {
    /// Uniform acceleration, e.g. (0, g) for gravity downwards.
    pub gravity: [f32; 2],
    /// Pull towards the grid centre (negative pushes out).
    pub pull: f32,
    /// Multiplier on the painted static field (`paint_field`).
    pub field_gain: f32,
    /// Momentum: share of last step's displacement each cell's mass keeps,
    /// in [0, 1). 0 is plain Flow-Lenia (overdamped).
    pub momentum: f32,
    /// Per-channel multiplier on the painted field: (1, -1, 0) sends
    /// channel 0 along a current, channel 1 against it, and leaves 2 alone.
    pub channel_gain: [f32; 4],
}

impl Default for Forces {
    fn default() -> Self {
        Self {
            gravity: [0.0; 2],
            pull: 0.0,
            field_gain: 1.0,
            momentum: 0.0,
            channel_gain: [1.0; 4],
        }
    }
}

/// A transient mouse force, applied on every step while set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Push {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    /// Point: towards (x, y) if positive, away if negative. Smudge: along `drag`.
    pub strength: f32,
    pub mode: PushMode,
    /// Smudge direction (x, y), cells per frame.
    pub drag: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushMode {
    Point,
    Smudge,
}

/// Everything spatial a sim holds besides its rule and config, for saving.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub n: u32,
    /// Channel-major, each row-major `n * n`.
    pub mass: Vec<f32>,
    /// Gene-major, each row-major `n * n`.
    pub p: Vec<f32>,
    /// Painted field, (x, y) per cell.
    pub field: Vec<[f32; 2]>,
    /// Sink rate per channel and cell.
    pub sink: Vec<f32>,
    pub mutation_field: Option<Vec<f32>>,
}

/// A square of state copied by `copy_region`, for `paste_region`.
#[derive(Clone, Debug)]
pub struct Clip {
    pub side: usize,
    /// Channel-major, each row-major `side * side`.
    pub mass: Vec<f32>,
    /// Gene-major, each row-major `side * side`.
    pub p: Vec<f32>,
}

/// How the render pass colours the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderMode {
    /// Total mass through viridis.
    Mass = 0,
    /// Channels as RGB.
    Channels = 1,
    /// Hue from the cell's P (species), brightness from total mass.
    Species = 2,
    /// Channels mixed in Oklab by mass, lightness from total mass.
    Oklab = 3,
    /// Colour from P's top principal axes (species), lightness from total
    /// mass.
    SpeciesPca = 4,
}

struct Pipelines {
    load: wgpu::ComputePipeline,
    spectral: wgpu::ComputePipeline,
    fft: wgpu::ComputePipeline,
    growth: wgpu::ComputePipeline,
    flow: wgpu::ComputePipeline,
    transport: wgpu::ComputePipeline,
    transport_mix: wgpu::ComputePipeline,
    mutate: wgpu::ComputePipeline,
    brush: wgpu::ComputePipeline,
    paint_field: wgpu::ComputePipeline,
    paint_sink: wgpu::ComputePipeline,
    stamp: wgpu::ComputePipeline,
    render: wgpu::ComputePipeline,
    part_resample: wgpu::ComputePipeline,
    part_advect: wgpu::ComputePipeline,
    part_mutate: wgpu::ComputePipeline,
    part_deposit: wgpu::ComputePipeline,
    part_finalize: wgpu::ComputePipeline,
    pca_stats: wgpu::ComputePipeline,
}

struct Layouts {
    conv: wgpu::BindGroupLayout,
    fft: wgpu::BindGroupLayout,
    growth: wgpu::BindGroupLayout,
    flow: wgpu::BindGroupLayout,
    transport: wgpu::BindGroupLayout,
    mutate: wgpu::BindGroupLayout,
    brush: wgpu::BindGroupLayout,
    render: wgpu::BindGroupLayout,
    stamp: wgpu::BindGroupLayout,
    particles: wgpu::BindGroupLayout,
}

/// Buffers whose size depends on the model (channels, kernels).
struct ModelBufs {
    mass: [wgpu::Buffer; 2],
    p: [wgpu::Buffer; 2],
    fa: wgpu::Buffer,
    fk: wgpu::Buffer,
    z: wgpu::Buffer,
    kp: wgpu::Buffer,
    u: wgpu::Buffer,
    disp: wgpu::Buffer,
    /// Principal axes of P for `RenderMode::SpeciesPca`, kept across frames.
    pca: wgpu::Buffer,
    /// Painted static force per cell, (row, column).
    field: wgpu::Buffer,
    /// Velocity (last displacement) per channel and cell, for momentum.
    vel: wgpu::Buffer,
    /// Mass removed per step, per channel and cell.
    sink: wgpu::Buffer,
    /// Particle backend: (pos, mass) per (channel, cell) slot, each slot's
    /// genome, and the fixed-point deposit sums.
    parts: wgpu::Buffer,
    genes: wgpu::Buffer,
    acc: wgpu::Buffer,
}

/// Bind groups. `[m]` indexes the current mass buffer, `[q]` the current P.
struct Groups {
    conv: [wgpu::BindGroup; 2],           // [m]
    growth: [wgpu::BindGroup; 2],         // [q]
    flow: [wgpu::BindGroup; 2],           // [m]
    transport: [[wgpu::BindGroup; 2]; 2], // [m][q]
    mutate: [wgpu::BindGroup; 2],         // [q]
    brush: [wgpu::BindGroup; 2],          // [m]
    brush_field: wgpu::BindGroup,
    brush_sink: wgpu::BindGroup,
    render: [[wgpu::BindGroup; 2]; 2],    // [m][q]
    particles: [[wgpu::BindGroup; 2]; 2], // [m][q]
    fft_fa: [wgpu::BindGroup; 2],         // rows, cols (forward)
    fft_fk: [wgpu::BindGroup; 2],
    fft_z: [wgpu::BindGroup; 2], // rows, cols (inverse, cols pass scales by 1/n^2)
}

pub struct Sim {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub n: u32,
    cfg: Config,
    rule: Rule,
    bufs: ModelBufs,
    cur: usize,
    pcur: usize,
    twiddle: wgpu::Buffer,
    params: wgpu::Buffer,
    step_uniform: wgpu::Buffer,
    fft_params: [wgpu::Buffer; 4], // rows fwd, cols fwd, rows inv, cols inv
    brush_params: wgpu::Buffer,
    render_params: wgpu::Buffer,
    forces_params: wgpu::Buffer,
    stamp_params: wgpu::Buffer,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    layouts: Layouts,
    pipes: Pipelines,
    groups: Groups,
    shader_dir: Option<PathBuf>,
    rng: SplitMix64,
    /// Steps taken since the last seed.
    pub steps: u64,
    /// Steps taken in total; keys the mixing RNG.
    step_counter: u64,
    /// Episode key for the mixing RNG (set by `reseed`).
    mix_key: u32,
    pub mutation: Mutation,
    pub forces: Forces,
    /// Mouse force, applied each step while `Some`.
    pub push: Option<Push>,
    /// Particle transport: `Some(k)` moves mass as particles that keep their
    /// own genome, snapping back to cell centres every k steps (k = 1 is grid
    /// Flow-Lenia's mass dynamics). `None` is grid gather transport.
    pub particles: Option<u32>,
    /// The grid changed outside a step (seed, brush, stamp): particles must
    /// resample before moving again.
    parts_dirty: bool,
    /// Steps per queue submission; `None` uses the cost heuristic (tuned so
    /// an iGPU driving a desktop never sees a long submission).
    pub steps_per_submission: Option<u32>,
    /// Whether the velocity buffer holds this run's velocities.
    vel_live: bool,
    /// Whether any sink has been painted since the last clear.
    sinks_live: bool,
    /// Painted mutation-rate multiplier per cell (row-major), CPU side since
    /// beams are placed on the CPU; `None` is uniform 1. Its max, cached.
    mutation_field: Option<Vec<f32>>,
    mutation_field_max: f32,
    /// Colormap scale: mass `1/scale` maps to full brightness.
    pub color_scale: f32,
    pub render_mode: RenderMode,
    /// Adapter description, when this Sim created its own device.
    pub adapter: String,
}

impl Sim {
    /// Creates a sim on an existing device. `n` must be a power of two in
    /// 16..=MAX_N. `shader_dir` of `None` uses only the embedded shaders.
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        n: u32,
        shader_dir: Option<PathBuf>,
        rule: Rule,
        cfg: Config,
    ) -> Result<Self, String> {
        if !n.is_power_of_two() || !(16..=MAX_N).contains(&n) {
            return Err(format!(
                "grid side {n} must be a power of two in 16..={MAX_N}"
            ));
        }
        check_model(&rule, &cfg)?;
        let uniform = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let twiddle = storage_buffer(&device, "twiddle", n as u64 / 2 * 8);
        let tw: Vec<f32> = (0..n / 2)
            .flat_map(|j| {
                let t = -2.0 * std::f64::consts::PI * j as f64 / n as f64;
                [t.cos() as f32, t.sin() as f32]
            })
            .collect();
        queue.write_buffer(&twiddle, 0, &f32_bytes(&tw));
        let params = uniform("params", 64);
        let step_uniform = uniform("step", MAX_BATCH as u64 * STEP_STRIDE);
        let fft_params = [
            uniform("fft_rows_fwd", 32),
            uniform("fft_cols_fwd", 32),
            uniform("fft_rows_inv", 32),
            uniform("fft_cols_inv", 32),
        ];
        let log2n = n.trailing_zeros();
        let inv_nn = 1.0 / (n as f32 * n as f32);
        // (line_stride, elem_stride, inverse, scale)
        let cfgs = [
            (n, 1, 0, 1.0f32),
            (1, n, 0, 1.0),
            (n, 1, 1, 1.0),
            (1, n, 1, inv_nn),
        ];
        for (buf, (ls, es, inv, scale)) in fft_params.iter().zip(cfgs) {
            queue.write_buffer(
                buf,
                0,
                &u32_bytes(&[n, log2n, ls, es, inv, scale.to_bits(), 0, 0]),
            );
        }
        let brush_params = uniform("brush_params", 32);
        let render_params = uniform("render_params", 32);
        let forces_params = uniform("forces_params", 80);
        let stamp_params = uniform("stamp_params", 32);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render"),
            size: wgpu::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let texture_view = texture.create_view(&Default::default());
        let layouts = make_layouts(&device);
        let pipes = build_pipelines(&device, &layouts, &load_sources(shader_dir.as_deref()))?;
        let bufs = alloc_model(&device, n, cfg.channels, rule.k());
        let groups = make_groups(
            &device,
            &layouts,
            &Shared {
                twiddle: &twiddle,
                params: &params,
                step: &step_uniform,
                fft_params: &fft_params,
                brush_params: &brush_params,
                render_params: &render_params,
                forces: &forces_params,
                texture_view: &texture_view,
            },
            &bufs,
        );
        let mut sim = Self {
            device,
            queue,
            n,
            cfg: cfg.clone(),
            rule: rule.clone(),
            bufs,
            cur: 0,
            pcur: 0,
            twiddle,
            params,
            step_uniform,
            fft_params,
            brush_params,
            render_params,
            forces_params,
            stamp_params,
            texture,
            texture_view,
            layouts,
            pipes,
            groups,
            shader_dir,
            rng: SplitMix64(0x5eed),
            steps: 0,
            step_counter: 0,
            mix_key: (0x5eed_u64.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as u32,
            mutation: Mutation::default(),
            forces: Forces::default(),
            push: None,
            steps_per_submission: None,
            particles: None,
            parts_dirty: true,
            vel_live: false,
            sinks_live: false,
            mutation_field: None,
            mutation_field_max: 1.0,
            color_scale: 1.0,
            render_mode: if cfg.embed {
                RenderMode::SpeciesPca
            } else {
                RenderMode::Mass
            },
            adapter: "external device".into(),
        };
        sim.set_model(rule, cfg)?;
        Ok(sim)
    }

    /// Creates its own device. Honors `WGPU_ADAPTER_NAME` (e.g. `llvmpipe`) and
    /// `WGPU_BACKEND`, so tests can pin the software adapter.
    pub fn headless(
        n: u32,
        shader_dir: Option<PathBuf>,
        rule: Rule,
        cfg: Config,
    ) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
            &instance, None,
        ))
        .map_err(|e| format!("no adapter: {e}"))?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|e| format!("no device: {e}"))?;
        let mut sim = Self::new(device, queue, n, shader_dir, rule, cfg)?;
        sim.adapter = format!("{} ({:?})", info.name, info.backend);
        Ok(sim)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn shader_dir(&self) -> Option<&Path> {
        self.shader_dir.as_deref()
    }

    pub fn rule(&self) -> &Rule {
        &self.rule
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Transport and crowding constants can change between steps; the
    /// channel wiring and `embed` go through [`Sim::set_model`].
    pub fn config_mut(&mut self) -> ConfigMut<'_> {
        ConfigMut(&mut self.cfg)
    }

    /// Installs a rule and configuration: rebuilds kernels and their spectra,
    /// and resets P to the rule's h. The mass is kept when the channel count
    /// and kernel count are unchanged, otherwise cleared.
    pub fn set_model(&mut self, rule: Rule, cfg: Config) -> Result<(), String> {
        check_model(&rule, &cfg)?;
        let k = rule.k();
        let realloc = cfg.channels != self.cfg.channels || k != self.rule.k();
        if realloc {
            self.bufs = alloc_model(&self.device, self.n, cfg.channels, k);
            self.cur = 0;
            self.pcur = 0;
            self.sinks_live = false;
            self.regroup();
        }
        self.cfg = cfg;
        let nn = self.cells();
        // Kernels go up as complex (re, 0) and are transformed in place on the GPU.
        let real = rule.kernels(self.n as usize);
        let cplx: Vec<f32> = real.iter().flat_map(|&v| [v, 0.0]).collect();
        self.queue.write_buffer(&self.bufs.fk, 0, &f32_bytes(&cplx));
        let kp: Vec<f32> = (0..k)
            .flat_map(|i| {
                let (src, dst) = self.cfg.kernels[i];
                [rule.m[i], rule.s[i], rule.h[i], (src * 8 + dst) as f32]
            })
            .collect();
        self.queue.write_buffer(&self.bufs.kp, 0, &f32_bytes(&kp));
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            self.fft(&mut pass, &self.groups.fft_fk, k as u32);
        }
        self.queue.submit([enc.finish()]);
        self.rule = rule;
        if realloc {
            self.set_mass(&vec![0.0; self.cfg.channels * nn]);
        }
        self.reset_p();
        Ok(())
    }

    /// Rebuilds all pipelines from the shader directory. On error the previous
    /// pipelines stay in place and the error text is returned.
    pub fn reload_shaders(&mut self) -> Result<(), String> {
        let sources = load_sources(self.shader_dir.as_deref());
        self.pipes = build_pipelines(&self.device, &self.layouts, &sources)?;
        Ok(())
    }

    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    fn regroup(&mut self) {
        self.groups = make_groups(
            &self.device,
            &self.layouts,
            &Shared {
                twiddle: &self.twiddle,
                params: &self.params,
                step: &self.step_uniform,
                fft_params: &self.fft_params,
                brush_params: &self.brush_params,
                render_params: &self.render_params,
                forces: &self.forces_params,
                texture_view: &self.texture_view,
            },
            &self.bufs,
        );
    }

    fn groups2d(&self) -> (u32, u32) {
        (self.n.div_ceil(WG), self.n.div_ceil(WG))
    }

    fn write_params(&self) {
        let c = &self.cfg;
        let k = self.rule.k() as u32;
        let words = [
            self.n,
            k,
            k.div_ceil(2),
            c.dd as u32,
            c.dt.to_bits(),
            c.sigma.to_bits(),
            (c.dd as f32 - c.sigma).to_bits(), // ma: flow magnitude bound
            matches!(c.border, Border::Torus) as u32,
            c.channels as u32,
            c.theta_a.to_bits(),
            c.alpha_n.to_bits(),
            c.embed as u32,
            matches!(c.mixing, Mixing::Proportional) as u32,
            match c.mixing {
                Mixing::Softmax(beta) => beta,
                Mixing::Proportional => 0.0,
            }
            .to_bits(),
            self.momentum_on() as u32,
            self.sinks_live as u32,
        ];
        self.queue.write_buffer(&self.params, 0, &u32_bytes(&words));
    }

    /// 2D FFT of `batch` grids: one dispatch for rows, one for columns.
    fn fft(&self, pass: &mut wgpu::ComputePass, groups: &[wgpu::BindGroup; 2], batch: u32) {
        pass.set_pipeline(&self.pipes.fft);
        for g in groups {
            pass.set_bind_group(0, g, &[]);
            pass.dispatch_workgroups(self.n, batch, 1);
        }
    }

    /// Steps per queue submission. On natto's iGPU (which also drives the
    /// desktop) a single ~1.6 s submission tripped amdgpu's ring timeout and
    /// reset the gfx ring; keep each submission to tens of milliseconds.
    /// Cost units per cell: k + 4 per channel (+12 for mixing), calibrated so
    /// C = 1, k = 10 at 512^2 runs 8 steps (~25 ms on a Radeon 780M).
    fn steps_per_submit(&self) -> u32 {
        if let Some(s) = self.steps_per_submission {
            return s.clamp(1, MAX_BATCH);
        }
        let per_cell = self.rule.k() + 4 * self.cfg.channels + if self.cfg.embed { 12 } else { 0 };
        let cost = (self.n as u64 * self.n as u64) * per_cell as u64;
        ((30_000_000 / cost.max(1)) as u32).clamp(1, MAX_BATCH)
    }

    /// Sizes the particle buffers for the current model, once particle
    /// transport is on.
    fn ensure_particle_bufs(&mut self) {
        let (c, k, nn) = (
            self.cfg.channels as u64,
            self.rule.k() as u64,
            self.cells() as u64,
        );
        if self.bufs.parts.size() >= c * nn * 16 {
            return;
        }
        self.bufs.parts = storage_buffer(&self.device, "parts", c * nn * 16);
        self.bufs.genes = storage_buffer(&self.device, "genes", c * nn * k * 4);
        self.bufs.acc = storage_buffer(&self.device, "acc", (c + k + 1) * nn * 4);
        self.parts_dirty = true;
        self.regroup();
    }

    /// Advances `steps` steps, split into short submissions.
    pub fn step(&mut self, steps: u32) {
        if steps == 0 {
            return;
        }
        if self.particles.is_some() {
            self.ensure_particle_bufs();
        }
        if self.momentum_on() && !self.vel_live {
            self.clear_vel();
        }
        self.vel_live = self.momentum_on();
        self.write_params();
        self.write_forces();
        let mut left = steps;
        while left > 0 {
            let batch = left.min(self.steps_per_submit());
            self.submit_steps(batch);
            left -= batch;
        }
        self.steps += steps as u64;
    }

    /// Writes the per-step uniform entries for a batch; returns, per step,
    /// the mutation square's size if that step mutates.
    fn write_step_uniforms(&mut self, batch: u32) -> Vec<Option<u32>> {
        let mut bytes = vec![0u8; (batch as u64 * STEP_STRIDE) as usize];
        let mut events = Vec::with_capacity(batch as usize);
        let k = self.rule.k();
        // Mixing randomness is keyed by (episode key, step index) only, so how
        // steps are split into submissions can't change the trajectory.
        let seed = self.mix_key;
        for b in 0..batch {
            let mut words = [0u32; 8];
            words[0] = (self.step_counter + b as u64) as u32;
            words[1] = seed;
            if let Some(every) = self.particles {
                let due = (self.step_counter + b as u64).is_multiple_of(every.max(1) as u64);
                words[5] = (due || (b == 0 && self.parts_dirty)) as u32;
            }
            let mut deltas = [0f32; MAX_KERNELS];
            let m = self.mutation;
            // A painted rate field draws candidates at its peak rate, then
            // thins them by the local multiplier (no extra draws without one).
            let boost = match self.mutation_field {
                Some(_) => self.mutation_field_max.max(1e-6),
                None => 1.0,
            };
            let mut mutate =
                self.cfg.embed && m.p > 0.0 && self.rng.next_f32() < (m.p * boost).min(1.0);
            let size = m.size.clamp(1, self.n);
            if mutate {
                // Reference: loc uniform in [0, n - size) per axis, no wrap.
                let span = (self.n - size).max(1) as f32;
                words[2] = (self.rng.next_f32() * span) as u32;
                words[3] = (self.rng.next_f32() * span) as u32;
                words[4] = size;
                // Thin the beams by where they land (no extra draws when uniform).
                let g = m.gradient.clamp(-1.0, 1.0);
                if g != 0.0 {
                    let half = self.n as f32 / 2.0;
                    let c = |w: u32| w as f32 + size as f32 / 2.0 - half;
                    let r = (c(words[2]).hypot(c(words[3])) / half).min(1.0);
                    let keep = if g > 0.0 {
                        1.0 - g * (1.0 - r)
                    } else {
                        1.0 + g * r
                    };
                    mutate = self.rng.next_f32() < keep;
                }
                if let Some(f) = &self.mutation_field {
                    let at = |w: u32| ((w + size / 2) as usize).min(self.n as usize - 1);
                    let local = f[at(words[3]) * self.n as usize + at(words[2])];
                    mutate = mutate && self.rng.next_f32() < local / boost;
                }
                if !mutate {
                    words[2..5].fill(0);
                }
            }
            if mutate {
                for d in deltas.iter_mut().take(k) {
                    *d = self.rng.next_normal();
                }
            }
            events.push(mutate.then_some(size));
            let off = (b as u64 * STEP_STRIDE) as usize;
            bytes[off..off + 32].copy_from_slice(&u32_bytes(&words));
            bytes[off + 32..off + 32 + 4 * MAX_KERNELS].copy_from_slice(&f32_bytes(&deltas));
        }
        self.queue.write_buffer(&self.step_uniform, 0, &bytes);
        events
    }

    fn submit_steps(&mut self, steps: u32) {
        let events = self.write_step_uniforms(steps);
        let (gx, gy) = self.groups2d();
        let k = self.rule.k() as u32;
        let channels = self.cfg.channels as u32;
        let embed = self.cfg.embed;
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for (b, event) in events.iter().enumerate() {
                let (m, q) = (self.cur, self.pcur);
                let dynamic = [(b as u64 * STEP_STRIDE) as u32];
                pass.set_pipeline(&self.pipes.load);
                pass.set_bind_group(0, &self.groups.conv[m], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                self.fft(&mut pass, &self.groups.fft_fa, channels);
                pass.set_pipeline(&self.pipes.spectral);
                pass.set_bind_group(0, &self.groups.conv[m], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                self.fft(&mut pass, &self.groups.fft_z, k.div_ceil(2));
                pass.set_pipeline(&self.pipes.growth);
                pass.set_bind_group(0, &self.groups.growth[q], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                pass.set_pipeline(&self.pipes.flow);
                pass.set_bind_group(0, &self.groups.flow[m], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                if self.particles.is_some() {
                    let slots = (channels * self.n * self.n).div_ceil(64);
                    pass.set_bind_group(0, &self.groups.particles[m][q], &dynamic);
                    for pipe in [&self.pipes.part_resample, &self.pipes.part_advect] {
                        pass.set_pipeline(pipe);
                        pass.dispatch_workgroups(slots, 1, 1);
                    }
                    if event.is_some() {
                        pass.set_pipeline(&self.pipes.part_mutate);
                        pass.dispatch_workgroups(slots, 1, 1);
                    }
                    pass.set_pipeline(&self.pipes.part_deposit);
                    pass.dispatch_workgroups(slots, 1, 1);
                    pass.set_pipeline(&self.pipes.part_finalize);
                    pass.dispatch_workgroups(gx, gy, 1);
                    self.cur ^= 1;
                    continue;
                }
                pass.set_pipeline(if embed {
                    &self.pipes.transport_mix
                } else {
                    &self.pipes.transport
                });
                pass.set_bind_group(0, &self.groups.transport[m][q], &dynamic);
                pass.dispatch_workgroups(gx, gy, 1);
                self.cur ^= 1;
                if embed {
                    self.pcur ^= 1;
                }
                // Reference order: the mutation callback runs after transport.
                if let Some(size) = *event {
                    pass.set_pipeline(&self.pipes.mutate);
                    pass.set_bind_group(0, &self.groups.mutate[self.pcur], &dynamic);
                    pass.dispatch_workgroups(size.div_ceil(WG), size.div_ceil(WG), 1);
                }
            }
        }
        self.queue.submit([enc.finish()]);
        self.step_counter += steps as u64;
        self.parts_dirty = false;
    }

    /// Reseeds the sim's own RNG (mutation beams and gene sampling), so
    /// replicate worlds differ in more than their initial state.
    pub fn reseed(&mut self, seed: u64) {
        self.rng = SplitMix64(seed ^ 0x5eed);
        self.mix_key = (self.rng.next_u64() >> 32) as u32;
        self.step_counter = 0;
    }

    fn momentum_on(&self) -> bool {
        self.forces.momentum > 0.0
    }

    fn clear_vel(&mut self) {
        let bytes = vec![0u8; self.cfg.channels * self.cells() * 8];
        self.queue.write_buffer(&self.bufs.vel, 0, &bytes);
    }

    /// Writes `forces` and `push` in the shader's (row, column) order.
    fn write_forces(&self) {
        let f = &self.forces;
        let half = self.n as f32 / 2.0;
        let (mode, push) = match self.push {
            None => (
                0,
                Push {
                    x: 0.0,
                    y: 0.0,
                    radius: 1.0,
                    strength: 0.0,
                    mode: PushMode::Point,
                    drag: [0.0; 2],
                },
            ),
            Some(p) => (if p.mode == PushMode::Point { 1 } else { 2 }, p),
        };
        let words = [
            f.gravity[1].to_bits(),
            f.gravity[0].to_bits(),
            half.to_bits(),
            half.to_bits(),
            f.pull.to_bits(),
            f.field_gain.to_bits(),
            f.momentum.clamp(0.0, 0.999).to_bits(),
            mode,
            push.y.to_bits(),
            push.x.to_bits(),
            push.radius.max(0.5).to_bits(),
            push.strength.to_bits(),
            push.drag[1].to_bits(),
            push.drag[0].to_bits(),
            0,
            0,
            f.channel_gain[0].to_bits(),
            f.channel_gain[1].to_bits(),
            f.channel_gain[2].to_bits(),
            f.channel_gain[3].to_bits(),
        ];
        self.queue
            .write_buffer(&self.forces_params, 0, &u32_bytes(&words));
    }

    /// Paints the static force field along (`dx`, `dy`) with the brush's
    /// falloff; negative `amount` fades it towards zero instead.
    pub fn paint_field(&mut self, cx: f32, cy: f32, radius: f32, amount: f32, dir: [f32; 2]) {
        let words = [
            self.n,
            self.cfg.channels as u32,
            cx.to_bits(),
            cy.to_bits(),
            radius.max(0.5).to_bits(),
            amount.to_bits(),
            dir[0].to_bits(),
            dir[1].to_bits(),
        ];
        self.queue
            .write_buffer(&self.brush_params, 0, &u32_bytes(&words));
        self.dispatch_one(&self.pipes.paint_field, &self.groups.brush_field);
    }

    pub fn clear_field(&mut self) {
        let bytes = vec![0u8; self.cells() * 8];
        self.queue.write_buffer(&self.bufs.field, 0, &bytes);
    }

    /// Painted static field as (x, y) per cell, row-major (blocking).
    pub fn read_field(&self) -> Vec<[f32; 2]> {
        bytes_f32(&self.read_buffer(&self.bufs.field))
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| [c[1], c[0]])
            .collect()
    }

    /// Copies the `side x side` square centred at (`cx`, `cy`), wrapping
    /// (blocking readback).
    pub fn copy_region(&self, cx: f32, cy: f32, side: usize) -> Clip {
        let n = self.n as usize;
        let side = side.clamp(1, n);
        let (m, p) = (self.read_mass(), self.read_p());
        let x0 = (cx - side as f32 / 2.0).round() as isize;
        let y0 = (cy - side as f32 / 2.0).round() as isize;
        let grab = |src: &[f32], grids: usize| {
            let mut out = vec![0f32; grids * side * side];
            for g in 0..grids {
                for y in 0..side {
                    for x in 0..side {
                        let sy = (y0 + y as isize).rem_euclid(n as isize) as usize;
                        let sx = (x0 + x as isize).rem_euclid(n as isize) as usize;
                        out[(g * side + y) * side + x] = src[(g * n + sy) * n + sx];
                    }
                }
            }
            out
        };
        Clip {
            side,
            mass: grab(&m, self.cfg.channels),
            p: grab(&p, self.rule.k()),
        }
    }

    /// Stamps `clip` centred at (`cx`, `cy`) over the disc inscribed in its
    /// square, wrapping: `mass` replaces the mass there, `rules` the P. Parts
    /// the clip lacks (another model's channel or gene count) are skipped;
    /// returns whether anything was written.
    pub fn paste_region(&mut self, clip: &Clip, cx: f32, cy: f32, mass: bool, rules: bool) -> bool {
        self.parts_dirty = true;
        let side = clip.side;
        let ss = side * side;
        let mass = mass && clip.mass.len() == self.cfg.channels * ss;
        let rules = rules && clip.p.len() == self.rule.k() * ss;
        if !(mass || rules) || side == 0 {
            return false;
        }
        let mut data = vec![0f32; (self.cfg.channels + self.rule.k()) * ss];
        if mass {
            data[..clip.mass.len()].copy_from_slice(&clip.mass);
        }
        if rules {
            data[self.cfg.channels * ss..].copy_from_slice(&clip.p);
        }
        let buf = storage_buffer(&self.device, "clip", data.len() as u64 * 4);
        self.queue.write_buffer(&buf, 0, &f32_bytes(&data));
        let x0 = (cx - side as f32 / 2.0).round() as i32;
        let y0 = (cy - side as f32 / 2.0).round() as i32;
        let words = [
            self.n,
            side as u32,
            x0 as u32,
            y0 as u32,
            self.cfg.channels as u32,
            self.rule.k() as u32,
            mass as u32,
            rules as u32,
        ];
        self.queue
            .write_buffer(&self.stamp_params, 0, &u32_bytes(&words));
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stamp"),
            layout: &self.layouts.stamp,
            entries: &[
                (0, &self.stamp_params),
                (1, &buf),
                (2, &self.bufs.mass[self.cur]),
                (3, &self.bufs.p[self.pcur]),
            ]
            .map(|(binding, b)| wgpu::BindGroupEntry {
                binding,
                resource: b.as_entire_binding(),
            }),
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipes.stamp);
            pass.set_bind_group(0, &group, &[]);
            let g = (side as u32).div_ceil(WG);
            pass.dispatch_workgroups(g, g, 1);
        }
        self.queue.submit([enc.finish()]);
        true
    }

    /// Paints the sink rate (mass removed per step, clamped to [0, 1]) in the
    /// channels set in `mask`; negative `amount` lowers it.
    pub fn paint_sink(&mut self, cx: f32, cy: f32, radius: f32, amount: f32, mask: u32) {
        let words = [
            self.n,
            self.cfg.channels as u32,
            cx.to_bits(),
            cy.to_bits(),
            radius.max(0.5).to_bits(),
            amount.to_bits(),
            mask,
            0,
        ];
        self.queue
            .write_buffer(&self.brush_params, 0, &u32_bytes(&words));
        self.dispatch_one(&self.pipes.paint_sink, &self.groups.brush_sink);
        self.sinks_live = true;
    }

    /// Whether any sink is painted (cheap; no readback).
    pub fn has_sinks(&self) -> bool {
        self.sinks_live
    }

    pub fn clear_sinks(&mut self) {
        let bytes = vec![0u8; self.cfg.channels * self.cells() * 4];
        self.queue.write_buffer(&self.bufs.sink, 0, &bytes);
        self.sinks_live = false;
    }

    /// Sink rate per channel and cell, channel-major (blocking).
    pub fn read_sinks(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.bufs.sink))
    }

    /// Scales the mutation rate by up to `amount` (positive raises, negative
    /// lowers) with the brush falloff; the multiplier stays in [0, 8].
    pub fn paint_mutation(&mut self, cx: f32, cy: f32, radius: f32, amount: f32) {
        let n = self.n as usize;
        let f = self.mutation_field.get_or_insert_with(|| vec![1.0; n * n]);
        let r = radius.max(0.5);
        let (x0, x1) = ((cx - r).floor() as isize, (cx + r).ceil() as isize);
        let (y0, y1) = ((cy - r).floor() as isize, (cy + r).ceil() as isize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let q = (dx * dx + dy * dy) / (r * r);
                if q >= 1.0 {
                    continue;
                }
                let i = y.rem_euclid(n as isize) as usize * n + x.rem_euclid(n as isize) as usize;
                f[i] = (f[i] + amount * (1.0 - q) * (1.0 - q)).clamp(0.0, 8.0);
            }
        }
        self.mutation_field_max = f.iter().copied().fold(0.0, f32::max);
    }

    pub fn clear_mutation_field(&mut self) {
        self.mutation_field = None;
        self.mutation_field_max = 1.0;
    }

    /// The painted mutation-rate multiplier, row-major, if any.
    pub fn mutation_field(&self) -> Option<&[f32]> {
        self.mutation_field.as_deref()
    }

    /// Mass, P and the painted fields (blocking readback).
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            n: self.n,
            mass: self.read_mass(),
            p: self.read_p(),
            field: self.read_field(),
            sink: self.read_sinks(),
            mutation_field: self.mutation_field.clone(),
        }
    }

    /// Restores a snapshot taken from a sim of the same size and model.
    pub fn restore(&mut self, s: &Snapshot) -> Result<(), String> {
        let nn = self.cells();
        let (c, k) = (self.cfg.channels, self.rule.k());
        if s.n != self.n || s.mass.len() != c * nn || s.p.len() != k * nn {
            return Err(format!(
                "snapshot is {0}x{0}, {1} mass and {2} P values; sim is {3}x{3} with {4} channels, k {5}",
                s.n,
                s.mass.len(),
                s.p.len(),
                self.n,
                c,
                k
            ));
        }
        self.set_mass(&s.mass);
        self.set_p(&s.p);
        if s.field.len() == nn {
            let f: Vec<f32> = s.field.iter().flat_map(|v| [v[1], v[0]]).collect();
            self.queue.write_buffer(&self.bufs.field, 0, &f32_bytes(&f));
        }
        if s.sink.len() == c * nn {
            self.queue
                .write_buffer(&self.bufs.sink, 0, &f32_bytes(&s.sink));
            self.sinks_live = s.sink.iter().any(|&v| v > 0.0);
        }
        self.mutation_field = s.mutation_field.clone().filter(|f| f.len() == nn);
        self.mutation_field_max = self
            .mutation_field
            .as_ref()
            .map_or(1.0, |f| f.iter().copied().fold(0.0, f32::max));
        Ok(())
    }

    /// Blocks until the GPU has finished all submitted work.
    pub fn wait(&self) {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll failed");
    }

    /// Wall-clock milliseconds per dispatch of each step stage, from `reps`
    /// back-to-back dispatches of that stage alone (after a warm-up). Runs
    /// stages out of order, so it scrambles the state: reseed afterwards.
    pub fn profile_stages(&mut self, reps: u32) -> Vec<(&'static str, f64)> {
        self.write_params();
        self.write_forces();
        self.write_step_uniforms(1);
        let (gx, gy) = self.groups2d();
        let (m, q) = (self.cur, self.pcur);
        let k = self.rule.k() as u32;
        let channels = self.cfg.channels as u32;
        let stages: [&'static str; 7] = [
            "load",
            "fft_fwd",
            "spectral",
            "fft_inv",
            "growth",
            "flow",
            "transport",
        ];
        let mut out = Vec::new();
        for (si, name) in stages.into_iter().enumerate() {
            let run = |sim: &Self, reps: u32| {
                let mut enc = sim.device.create_command_encoder(&Default::default());
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    for _ in 0..reps {
                        match si {
                            0 | 2 => {
                                pass.set_pipeline(if si == 0 {
                                    &sim.pipes.load
                                } else {
                                    &sim.pipes.spectral
                                });
                                pass.set_bind_group(0, &sim.groups.conv[m], &[]);
                                pass.dispatch_workgroups(gx, gy, 1);
                            }
                            1 => sim.fft(&mut pass, &sim.groups.fft_fa, channels),
                            3 => sim.fft(&mut pass, &sim.groups.fft_z, k.div_ceil(2)),
                            4 => {
                                pass.set_pipeline(&sim.pipes.growth);
                                pass.set_bind_group(0, &sim.groups.growth[q], &[]);
                                pass.dispatch_workgroups(gx, gy, 1);
                            }
                            5 => {
                                pass.set_pipeline(&sim.pipes.flow);
                                pass.set_bind_group(0, &sim.groups.flow[m], &[]);
                                pass.dispatch_workgroups(gx, gy, 1);
                            }
                            _ => {
                                pass.set_pipeline(if sim.cfg.embed {
                                    &sim.pipes.transport_mix
                                } else {
                                    &sim.pipes.transport
                                });
                                pass.set_bind_group(0, &sim.groups.transport[m][q], &[0]);
                                pass.dispatch_workgroups(gx, gy, 1);
                            }
                        }
                    }
                }
                sim.queue.submit([enc.finish()]);
                sim.wait();
            };
            run(self, 4);
            let t = std::time::Instant::now();
            run(self, reps);
            out.push((name, t.elapsed().as_secs_f64() * 1e3 / reps as f64));
        }
        out
    }

    /// Paints mass in every channel at grid coordinates (`cx` column, `cy`
    /// row); negative `amount` erases.
    pub fn brush(&mut self, cx: f32, cy: f32, radius: f32, amount: f32) {
        self.parts_dirty = true;
        let words = [
            self.n,
            self.cfg.channels as u32,
            cx.to_bits(),
            cy.to_bits(),
            radius.max(0.5).to_bits(),
            amount.to_bits(),
            0,
            0,
        ];
        self.queue
            .write_buffer(&self.brush_params, 0, &u32_bytes(&words));
        self.dispatch_one(&self.pipes.brush, &self.groups.brush[self.cur]);
    }

    /// Updates the colour texture from the current state.
    pub fn render(&mut self) {
        let words = [
            self.n,
            self.cfg.channels as u32,
            self.rule.k() as u32,
            self.render_mode as u32,
            self.color_scale.to_bits(),
            0,
            0,
            0,
        ];
        self.queue
            .write_buffer(&self.render_params, 0, &u32_bytes(&words));
        let group = &self.groups.render[self.cur][self.pcur];
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, group, &[]);
            if self.render_mode == RenderMode::SpeciesPca {
                pass.set_pipeline(&self.pipes.pca_stats);
                pass.dispatch_workgroups(1, 1, 1);
            }
            let (gx, gy) = self.groups2d();
            pass.set_pipeline(&self.pipes.render);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    fn dispatch_one(&self, pipe: &wgpu::ComputePipeline, group: &wgpu::BindGroup) {
        let (gx, gy) = self.groups2d();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    fn cells(&self) -> usize {
        (self.n * self.n) as usize
    }

    /// Replaces the state with `data` (channel-major, each row-major `n * n`).
    pub fn set_mass(&mut self, data: &[f32]) {
        self.parts_dirty = true;
        assert_eq!(data.len(), self.cfg.channels * self.cells());
        self.queue
            .write_buffer(&self.bufs.mass[self.cur], 0, &f32_bytes(data));
        self.steps = 0;
        self.clear_vel();
    }

    /// Replaces P (gene-major, each row-major `n * n`).
    pub fn set_p(&mut self, data: &[f32]) {
        self.parts_dirty = true;
        assert_eq!(data.len(), self.rule.k() * self.cells());
        self.queue
            .write_buffer(&self.bufs.p[self.pcur], 0, &f32_bytes(data));
    }

    /// P = the rule's h everywhere (a single species).
    pub fn reset_p(&mut self) {
        let nn = self.cells();
        let data: Vec<f32> = self
            .rule
            .h
            .iter()
            .flat_map(|&h| std::iter::repeat_n(h, nn))
            .collect();
        self.set_p(&data);
    }

    /// P set per block of a `blocks x blocks` grid, each block a uniform [0, 1)
    /// vector (reference `init_activation_params_grid`). Deterministic in `seed`.
    pub fn seed_p_blocks(&mut self, seed: u64, blocks: u32) {
        let (n, k) = (self.n as usize, self.rule.k());
        let blocks = (blocks as usize).clamp(1, n);
        let mut rng = SplitMix64(seed ^ 0xb10c);
        let table: Vec<f32> = (0..blocks * blocks * k).map(|_| rng.next_f32()).collect();
        let side = n.div_ceil(blocks);
        let mut data = vec![0f32; k * n * n];
        for g in 0..k {
            for y in 0..n {
                for x in 0..n {
                    let b = (y / side) * blocks + x / side;
                    data[g * n * n + y * n + x] = table[b * k + g];
                }
            }
        }
        self.set_p(&data);
    }

    pub fn seed_blank(&mut self) {
        self.set_mass(&vec![0.0; self.cfg.channels * self.cells()]);
    }

    /// Uniform [0, 1) in every cell and channel (the reference's full-map init).
    pub fn seed_full(&mut self, seed: u64) {
        let mut rng = SplitMix64(seed);
        let data: Vec<f32> = (0..self.cfg.channels * self.cells())
            .map(|_| rng.next_f32())
            .collect();
        self.set_mass(&data);
    }

    /// Uniform random values in [0, 1) over a centred square covering `frac`
    /// of each side, in every channel; zero elsewhere. Deterministic in `seed`.
    pub fn seed_random_patch(&mut self, seed: u64, frac: f32) {
        let n = self.n as usize;
        let p = (n as f32 * frac) as usize;
        let o = (n - p) / 2;
        let mut rng = SplitMix64(seed);
        let mut data = vec![0.0f32; self.cfg.channels * n * n];
        for c in 0..self.cfg.channels {
            for y in o..o + p {
                for x in o..o + p {
                    data[c * n * n + y * n + x] = rng.next_f32();
                }
            }
        }
        self.set_mass(&data);
    }

    /// `count` random patches of side `size` cells at random positions,
    /// uniform [0, 1) inside each in every channel (overlaps add).
    /// Deterministic in `seed`.
    pub fn seed_scatter(&mut self, seed: u64, count: u32, size: u32) {
        let n = self.n as usize;
        let size = (size as usize).clamp(1, n);
        let mut rng = SplitMix64(seed);
        let mut data = vec![0.0f32; self.cfg.channels * n * n];
        for _ in 0..count {
            let oy = (rng.next_f32() * (n - size) as f32) as usize;
            let ox = (rng.next_f32() * (n - size) as f32) as usize;
            for c in 0..self.cfg.channels {
                for y in oy..oy + size {
                    for x in ox..ox + size {
                        data[c * n * n + y * n + x] += rng.next_f32();
                    }
                }
            }
        }
        self.set_mass(&data);
    }

    /// Current state (blocking readback), channel-major, each row-major.
    pub fn read_mass(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.bufs.mass[self.cur]))
    }

    /// Current P (blocking readback), gene-major, each row-major.
    pub fn read_p(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.bufs.p[self.pcur]))
    }

    /// Growth field U per channel from the most recent step.
    pub fn read_u(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.bufs.u))
    }

    /// Clipped displacement `dt * F` per channel from the most recent step, as
    /// (axis 0, axis 1) pairs, channel-major.
    pub fn read_disp(&self) -> Vec<[f32; 2]> {
        bytes_f32(&self.read_buffer(&self.bufs.disp))
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1]])
            .collect()
    }

    /// Per-kernel convolutions before growth from the most recent step,
    /// kernel-major (unpacked from the paired inverse FFTs).
    pub fn read_u_raw(&self) -> Vec<f32> {
        let z = bytes_f32(&self.read_buffer(&self.bufs.z));
        let nn = self.cells();
        let k = self.rule.k();
        let mut out = vec![0f32; k * nn];
        for ki in 0..k {
            let (pair, part) = (ki / 2, ki % 2);
            for c in 0..nn {
                out[ki * nn + c] = z[(pair * nn + c) * 2 + part];
            }
        }
        out
    }

    /// Total mass over all channels, summed in f64 on the CPU so the sum's own
    /// rounding stays far below the drift being measured.
    pub fn total_mass(&self) -> f64 {
        self.read_mass().iter().map(|&v| v as f64).sum()
    }

    /// Reads the rendered texture back as tightly packed RGBA8 rows (blocking).
    pub fn read_rgba(&self) -> Vec<u8> {
        let row = self.n * 4;
        let padded =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging = self.staging((padded * self.n) as u64);
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: self.n,
                height: self.n,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        let bytes = self.map_read(&staging);
        bytes
            .chunks_exact(padded as usize)
            .flat_map(|r| r[..row as usize].iter().copied())
            .collect()
    }

    fn staging(&self, size: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn read_buffer(&self, buf: &wgpu::Buffer) -> Vec<u8> {
        let staging = self.staging(buf.size());
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(buf, 0, &staging, 0, buf.size());
        self.queue.submit([enc.finish()]);
        self.map_read(&staging)
    }

    fn map_read(&self, staging: &wgpu::Buffer) -> Vec<u8> {
        let slice = staging.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map failed"));
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll failed");
        let out = slice.get_mapped_range().expect("mapped range").to_vec();
        staging.unmap();
        out
    }
}

/// Mutable access to the [`Config`] fields that don't change buffer layout.
pub struct ConfigMut<'a>(&'a mut Config);

impl ConfigMut<'_> {
    pub fn dt(&mut self) -> &mut f32 {
        &mut self.0.dt
    }

    pub fn border(&mut self) -> &mut Border {
        &mut self.0.border
    }

    pub fn theta_a(&mut self) -> &mut f32 {
        &mut self.0.theta_a
    }

    pub fn mixing(&mut self) -> &mut Mixing {
        &mut self.0.mixing
    }
}

fn check_model(rule: &Rule, cfg: &Config) -> Result<(), String> {
    let k = rule.k();
    if cfg.k() != k {
        return Err(format!("rule has {k} kernels, wiring has {}", cfg.k()));
    }
    if !(1..=MAX_CHANNELS).contains(&cfg.channels) || k == 0 || k > MAX_KERNELS {
        return Err(format!(
            "need 1..={MAX_CHANNELS} channels and 1..={MAX_KERNELS} kernels (got {}, {k})",
            cfg.channels
        ));
    }
    if !(1..=MAX_DD).contains(&cfg.dd) {
        return Err(format!("dd must be in 1..={MAX_DD}"));
    }
    if cfg
        .kernels
        .iter()
        .any(|&(s, t)| s as usize >= cfg.channels || t as usize >= cfg.channels)
    {
        return Err("kernel wiring names a channel that doesn't exist".into());
    }
    Ok(())
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn alloc_model(device: &wgpu::Device, n: u32, channels: usize, k: usize) -> ModelBufs {
    let nn = (n * n) as u64;
    let (c, k) = (channels as u64, k as u64);
    ModelBufs {
        mass: [
            storage_buffer(device, "mass_a", c * nn * 4),
            storage_buffer(device, "mass_b", c * nn * 4),
        ],
        p: [
            storage_buffer(device, "p_a", k * nn * 4),
            storage_buffer(device, "p_b", k * nn * 4),
        ],
        fa: storage_buffer(device, "fa", c * nn * 8),
        fk: storage_buffer(device, "fk", k * nn * 8),
        z: storage_buffer(device, "z", k.div_ceil(2) * nn * 8),
        kp: storage_buffer(device, "kp", k * 16),
        u: storage_buffer(device, "u", c * nn * 4),
        disp: storage_buffer(device, "disp", c * nn * 16),
        pca: storage_buffer(device, "pca", PCA_BYTES),
        field: storage_buffer(device, "field", nn * 8),
        vel: storage_buffer(device, "vel", c * nn * 8),
        sink: storage_buffer(device, "sink", c * nn * 4),
        // Allocated on first use of particle transport (`ensure_particle_bufs`):
        // at 1024^2 multispecies the genomes alone exceed the default
        // 128 MB binding limit.
        parts: storage_buffer(device, "parts", 16),
        genes: storage_buffer(device, "genes", 16),
        acc: storage_buffer(device, "acc", 16),
    }
}

fn f32_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn u32_bytes(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn bytes_f32(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect()
}

/// Buffers that don't depend on the model.
struct Shared<'a> {
    twiddle: &'a wgpu::Buffer,
    params: &'a wgpu::Buffer,
    step: &'a wgpu::Buffer,
    fft_params: &'a [wgpu::Buffer; 4],
    brush_params: &'a wgpu::Buffer,
    render_params: &'a wgpu::Buffer,
    forces: &'a wgpu::Buffer,
    texture_view: &'a wgpu::TextureView,
}

fn make_layouts(device: &wgpu::Device) -> Layouts {
    use wgpu::{BindingType as T, BufferBindingType as B, ShaderStages};
    let buf = |ty, has_dynamic_offset| T::Buffer {
        ty,
        has_dynamic_offset,
        min_binding_size: None,
    };
    let uni = buf(B::Uniform, false);
    let step = T::Buffer {
        ty: B::Uniform,
        has_dynamic_offset: true,
        min_binding_size: std::num::NonZeroU64::new(STEP_STRIDE),
    };
    let ro = buf(B::Storage { read_only: true }, false);
    let rw = buf(B::Storage { read_only: false }, false);
    let tex = T::StorageTexture {
        access: wgpu::StorageTextureAccess::WriteOnly,
        format: wgpu::TextureFormat::Rgba8Unorm,
        view_dimension: wgpu::TextureViewDimension::D2,
    };
    // Each list must match the declarations in the named shader, in order.
    let layout = |label, types: &[T]| {
        let entries: Vec<_> = types
            .iter()
            .enumerate()
            .map(|(i, &ty)| wgpu::BindGroupLayoutEntry {
                binding: i as u32,
                visibility: ShaderStages::COMPUTE,
                ty,
                count: None,
            })
            .collect();
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        })
    };
    Layouts {
        conv: layout("conv", &[uni, ro, rw, ro, rw, ro]),
        fft: layout("fft", &[uni, ro, rw]),
        growth: layout("growth", &[uni, ro, ro, ro, rw]),
        flow: layout("flow", &[uni, ro, ro, rw, uni, ro, ro]),
        transport: layout("transport", &[uni, step, ro, rw, ro, rw, rw, ro]),
        mutate: layout("mutate", &[uni, step, rw]),
        brush: layout("brush", &[uni, rw]),
        render: layout("render", &[uni, ro, ro, tex, rw]),
        stamp: layout("stamp", &[uni, ro, rw, rw]),
        particles: layout("particles", &[uni, step, ro, ro, rw, rw, rw, rw, rw]),
    }
}

fn make_groups(device: &wgpu::Device, l: &Layouts, s: &Shared, b: &ModelBufs) -> Groups {
    fn whole(buf: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
        buf.as_entire_binding()
    }
    let step = || {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: s.step,
            offset: 0,
            size: std::num::NonZeroU64::new(STEP_STRIDE),
        })
    };
    let bg = |layout: &wgpu::BindGroupLayout, resources: Vec<wgpu::BindingResource>| {
        let entries: Vec<_> = resources
            .into_iter()
            .enumerate()
            .map(|(i, resource)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource,
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &entries,
        })
    };
    let fft = |cfgs: [usize; 2], data: &wgpu::Buffer| {
        cfgs.map(|i| {
            bg(
                &l.fft,
                vec![whole(&s.fft_params[i]), whole(s.twiddle), whole(data)],
            )
        })
    };
    Groups {
        conv: [0, 1].map(|m| {
            bg(
                &l.conv,
                vec![
                    whole(s.params),
                    whole(&b.mass[m]),
                    whole(&b.fa),
                    whole(&b.fk),
                    whole(&b.z),
                    whole(&b.kp),
                ],
            )
        }),
        growth: [0, 1].map(|q| {
            bg(
                &l.growth,
                vec![
                    whole(s.params),
                    whole(&b.z),
                    whole(&b.kp),
                    whole(&b.p[q]),
                    whole(&b.u),
                ],
            )
        }),
        flow: [0, 1].map(|m| {
            bg(
                &l.flow,
                vec![
                    whole(s.params),
                    whole(&b.mass[m]),
                    whole(&b.u),
                    whole(&b.disp),
                    whole(s.forces),
                    whole(&b.field),
                    whole(&b.vel),
                ],
            )
        }),
        transport: [0, 1].map(|m| {
            [0, 1].map(|q| {
                bg(
                    &l.transport,
                    vec![
                        whole(s.params),
                        step(),
                        whole(&b.disp),
                        whole(&b.mass[m ^ 1]),
                        whole(&b.p[q]),
                        whole(&b.p[q ^ 1]),
                        whole(&b.vel),
                        whole(&b.sink),
                    ],
                )
            })
        }),
        mutate: [0, 1].map(|q| bg(&l.mutate, vec![whole(s.params), step(), whole(&b.p[q])])),
        brush: [0, 1].map(|m| bg(&l.brush, vec![whole(s.brush_params), whole(&b.mass[m])])),
        brush_field: bg(&l.brush, vec![whole(s.brush_params), whole(&b.field)]),
        brush_sink: bg(&l.brush, vec![whole(s.brush_params), whole(&b.sink)]),
        render: [0, 1].map(|m| {
            [0, 1].map(|q| {
                bg(
                    &l.render,
                    vec![
                        whole(s.render_params),
                        whole(&b.mass[m]),
                        whole(&b.p[q]),
                        wgpu::BindingResource::TextureView(s.texture_view),
                        whole(&b.pca),
                    ],
                )
            })
        }),
        particles: [0, 1].map(|m| {
            [0, 1].map(|q| {
                bg(
                    &l.particles,
                    vec![
                        whole(s.params),
                        step(),
                        whole(&b.disp),
                        whole(&b.mass[m]),
                        whole(&b.mass[m ^ 1]),
                        whole(&b.p[q]),
                        whole(&b.parts),
                        whole(&b.genes),
                        whole(&b.acc),
                    ],
                )
            })
        }),
        fft_fa: fft([0, 1], &b.fa),
        fft_fk: fft([0, 1], &b.fk),
        fft_z: fft([2, 3], &b.z),
    }
}

fn load_sources(dir: Option<&Path>) -> Vec<(&'static str, String)> {
    EMBEDDED
        .iter()
        .map(|&(name, embedded)| {
            let from_dir =
                dir.and_then(|d| std::fs::read_to_string(d.join(format!("{name}.wgsl"))).ok());
            (name, from_dir.unwrap_or_else(|| embedded.to_string()))
        })
        .collect()
}

fn build_pipelines(
    device: &wgpu::Device,
    layouts: &Layouts,
    sources: &[(&'static str, String)],
) -> Result<Pipelines, String> {
    let src = |name: &str| {
        &sources
            .iter()
            .find(|(n, _)| *n == name)
            .expect("known shader")
            .1
    };
    let build = |name: &str, layout: &wgpu::BindGroupLayout, entries: &[&str]| {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(src(name).as_str().into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        let pipes: Vec<_> = entries
            .iter()
            .map(|entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pl),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        match pollster::block_on(scope.pop()) {
            Some(err) => Err(format!("{name}.wgsl: {err}")),
            None => Ok(pipes),
        }
    };
    let one = |name: &str, layout| -> Result<wgpu::ComputePipeline, String> {
        Ok(build(name, layout, &["main"])?.remove(0))
    };
    let mut conv = build("conv", &layouts.conv, &["load", "spectral"])?;
    let mut render = build("render", &layouts.render, &["main", "pca_stats"])?;
    let mut brush = build(
        "brush",
        &layouts.brush,
        &["main", "paint_field", "paint_sink"],
    )?;
    let mut parts = build(
        "particles",
        &layouts.particles,
        &["resample", "advect", "mutate", "deposit", "finalize"],
    )?;
    let mut transport = build(
        "transport",
        &layouts.transport,
        &["transport", "transport_mix"],
    )?;
    Ok(Pipelines {
        spectral: conv.remove(1),
        load: conv.remove(0),
        fft: one("fft", &layouts.fft)?,
        growth: one("growth", &layouts.growth)?,
        flow: one("flow", &layouts.flow)?,
        transport_mix: transport.remove(1),
        transport: transport.remove(0),
        mutate: one("mutate", &layouts.mutate)?,
        paint_sink: brush.remove(2),
        paint_field: brush.remove(1),
        brush: brush.remove(0),
        stamp: one("stamp", &layouts.stamp)?,
        part_finalize: parts.remove(4),
        part_deposit: parts.remove(3),
        part_mutate: parts.remove(2),
        part_advect: parts.remove(1),
        part_resample: parts.remove(0),
        pca_stats: render.remove(1),
        render: render.remove(0),
    })
}

pub(crate) struct SplitMix64(pub(crate) u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal via Box-Muller.
    fn next_normal(&mut self) -> f32 {
        let u1 = ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
        let u2 = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        ((-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()) as f32
    }
}
