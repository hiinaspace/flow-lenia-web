//! GPU simulation core: owns the grid buffers and compute pipelines, no windowing.
//!
//! Vanilla single-channel Flow-Lenia (M1), ported from Thomick/FlowLenia's
//! `flowlenia_vanilla.py`. Shaders load from a directory at runtime (for hot
//! reload) and fall back to copies embedded at build time.

pub mod rule;

use std::path::{Path, PathBuf};

pub use rule::{Border, Rule, Transport};

pub const SHADER_NAMES: [&str; 4] = ["lenia", "fft", "brush", "render"];

const EMBEDDED: [(&str, &str); 4] = [
    ("lenia", include_str!("../shaders/lenia.wgsl")),
    ("fft", include_str!("../shaders/fft.wgsl")),
    ("brush", include_str!("../shaders/brush.wgsl")),
    ("render", include_str!("../shaders/render.wgsl")),
];

const LENIA_ENTRIES: [&str; 5] = ["load", "spectral", "growth", "flow", "transport"];

/// Directory holding the source shaders in this checkout.
pub fn default_shader_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

const WG: u32 = 8;
/// Largest grid side the shared-memory FFT supports (fft.wgsl's `sh` array).
pub const MAX_N: u32 = 2048;

struct Pipelines {
    load: wgpu::ComputePipeline,
    spectral: wgpu::ComputePipeline,
    growth: wgpu::ComputePipeline,
    flow: wgpu::ComputePipeline,
    transport: wgpu::ComputePipeline,
    fft: wgpu::ComputePipeline,
    brush: wgpu::ComputePipeline,
    render: wgpu::ComputePipeline,
}

/// Bind groups indexed by the current mass buffer where it matters.
struct Groups {
    lenia: [wgpu::BindGroup; 2],
    brush: [wgpu::BindGroup; 2],
    render: [wgpu::BindGroup; 2],
    fft_fa: [wgpu::BindGroup; 2], // rows, cols (forward)
    fft_fk: [wgpu::BindGroup; 2],
    fft_z: [wgpu::BindGroup; 2], // rows, cols (inverse, cols pass scales by 1/n^2)
}

struct Layouts {
    lenia: wgpu::BindGroupLayout,
    fft: wgpu::BindGroupLayout,
    brush: wgpu::BindGroupLayout,
    render: wgpu::BindGroupLayout,
}

/// Buffers whose size depends on the kernel count.
struct KernelBufs {
    k: u32,
    fk: wgpu::Buffer,
    z: wgpu::Buffer,
    kp: wgpu::Buffer,
}

pub struct Sim {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub n: u32,
    mass: [wgpu::Buffer; 2],
    cur: usize,
    fa: wgpu::Buffer,
    u: wgpu::Buffer,
    disp: wgpu::Buffer,
    twiddle: wgpu::Buffer,
    kbufs: KernelBufs,
    params: wgpu::Buffer,
    fft_params: [wgpu::Buffer; 4], // rows fwd, cols fwd, rows inv, cols inv
    brush_params: wgpu::Buffer,
    render_params: wgpu::Buffer,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    layouts: Layouts,
    pipes: Pipelines,
    groups: Groups,
    shader_dir: Option<PathBuf>,
    rule: Rule,
    pub transport: Transport,
    /// Steps taken since the last seed.
    pub steps: u64,
    /// Colormap scale: mass `1/scale` maps to the top of the colormap.
    pub color_scale: f32,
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
        transport: Transport,
    ) -> Result<Self, String> {
        if !n.is_power_of_two() || !(16..=MAX_N).contains(&n) {
            return Err(format!(
                "grid side {n} must be a power of two in 16..={MAX_N}"
            ));
        }
        let nn = (n * n) as u64;
        let storage = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 48,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let mass = [storage("mass_a", nn * 4), storage("mass_b", nn * 4)];
        let fa = storage("fa", nn * 8);
        let u = storage("u", nn * 4);
        let disp = storage("disp", nn * 16);
        let twiddle = storage("twiddle", n as u64 / 2 * 8);
        let tw: Vec<f32> = (0..n / 2)
            .flat_map(|j| {
                let t = -2.0 * std::f64::consts::PI * j as f64 / n as f64;
                [t.cos() as f32, t.sin() as f32]
            })
            .collect();
        queue.write_buffer(&twiddle, 0, &f32_bytes(&tw));
        let kbufs = alloc_kernel_bufs(&device, n, rule.k() as u32);
        let params = uniform("params");
        let fft_params = [
            uniform("fft_rows_fwd"),
            uniform("fft_cols_fwd"),
            uniform("fft_rows_inv"),
            uniform("fft_cols_inv"),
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
        let brush_params = uniform("brush_params");
        let render_params = uniform("render_params");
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
        let res = Resources {
            mass: &mass,
            fa: &fa,
            u: &u,
            disp: &disp,
            twiddle: &twiddle,
            kbufs: &kbufs,
            params: &params,
            fft_params: &fft_params,
            brush_params: &brush_params,
            render_params: &render_params,
            texture_view: &texture_view,
        };
        let groups = make_groups(&device, &layouts, &res);
        let mut sim = Self {
            device,
            queue,
            n,
            mass,
            cur: 0,
            fa,
            u,
            disp,
            twiddle,
            kbufs,
            params,
            fft_params,
            brush_params,
            render_params,
            texture,
            texture_view,
            layouts,
            pipes,
            groups,
            shader_dir,
            rule: rule.clone(),
            transport,
            steps: 0,
            color_scale: 1.0,
        };
        sim.set_rule(rule);
        Ok(sim)
    }

    /// Creates its own device. Honors `WGPU_ADAPTER_NAME` (e.g. `llvmpipe`) and
    /// `WGPU_BACKEND`, so tests can pin the software adapter.
    pub fn headless(
        n: u32,
        shader_dir: Option<PathBuf>,
        rule: Rule,
        transport: Transport,
    ) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
            &instance, None,
        ))
        .map_err(|e| format!("no adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|e| format!("no device: {e}"))?;
        Self::new(device, queue, n, shader_dir, rule, transport)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn shader_dir(&self) -> Option<&Path> {
        self.shader_dir.as_deref()
    }

    pub fn rule(&self) -> &Rule {
        &self.rule
    }

    /// Installs a rule: rebuilds kernels and their spectra. The state is kept.
    pub fn set_rule(&mut self, rule: Rule) {
        let k = rule.k() as u32;
        if k != self.kbufs.k {
            self.kbufs = alloc_kernel_bufs(&self.device, self.n, k);
            self.regroup();
        }
        // Kernels go up as complex (re, 0) and are transformed in place on the GPU.
        let real = rule.kernels(self.n as usize);
        let cplx: Vec<f32> = real.iter().flat_map(|&v| [v, 0.0]).collect();
        self.queue
            .write_buffer(&self.kbufs.fk, 0, &f32_bytes(&cplx));
        let kp: Vec<f32> = (0..rule.k())
            .flat_map(|i| [rule.m[i], rule.s[i], rule.h[i], 0.0])
            .collect();
        self.queue.write_buffer(&self.kbufs.kp, 0, &f32_bytes(&kp));
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            self.fft(&mut pass, &self.groups.fft_fk, k);
        }
        self.queue.submit([enc.finish()]);
        self.rule = rule;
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
        let res = Resources {
            mass: &self.mass,
            fa: &self.fa,
            u: &self.u,
            disp: &self.disp,
            twiddle: &self.twiddle,
            kbufs: &self.kbufs,
            params: &self.params,
            fft_params: &self.fft_params,
            brush_params: &self.brush_params,
            render_params: &self.render_params,
            texture_view: &self.texture_view,
        };
        self.groups = make_groups(&self.device, &self.layouts, &res);
    }

    fn groups2d(&self) -> (u32, u32) {
        (self.n.div_ceil(WG), self.n.div_ceil(WG))
    }

    fn write_params(&self) {
        let t = &self.transport;
        let k = self.kbufs.k;
        let words = [
            self.n,
            k,
            k.div_ceil(2),
            t.dd as u32,
            t.dt.to_bits(),
            t.sigma.to_bits(),
            (t.dd as f32 - t.sigma).to_bits(), // ma: flow magnitude bound
            matches!(t.border, Border::Torus) as u32,
            self.color_scale.to_bits(),
            0,
            0,
            0,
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
    fn steps_per_submit(&self) -> u32 {
        ((1u32 << 21) / (self.n * self.n)).max(1)
    }

    /// Advances `steps` steps, split into short submissions.
    pub fn step(&mut self, steps: u32) {
        if steps == 0 {
            return;
        }
        self.write_params();
        let mut left = steps;
        while left > 0 {
            let batch = left.min(self.steps_per_submit());
            self.submit_steps(batch);
            left -= batch;
        }
        self.steps += steps as u64;
    }

    fn submit_steps(&mut self, steps: u32) {
        let (gx, gy) = self.groups2d();
        let npairs = self.kbufs.k.div_ceil(2);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for _ in 0..steps {
                let lenia = &self.groups.lenia[self.cur];
                pass.set_pipeline(&self.pipes.load);
                pass.set_bind_group(0, lenia, &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                self.fft(&mut pass, &self.groups.fft_fa, 1);
                pass.set_pipeline(&self.pipes.spectral);
                pass.set_bind_group(0, lenia, &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                self.fft(&mut pass, &self.groups.fft_z, npairs);
                for pipe in [&self.pipes.growth, &self.pipes.flow, &self.pipes.transport] {
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0, lenia, &[]);
                    pass.dispatch_workgroups(gx, gy, 1);
                }
                self.cur ^= 1;
            }
        }
        self.queue.submit([enc.finish()]);
    }

    /// Paints mass at grid coordinates (`cx` column, `cy` row); negative
    /// `amount` erases.
    pub fn brush(&mut self, cx: f32, cy: f32, radius: f32, amount: f32) {
        let words = [
            self.n,
            self.n,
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

    /// Updates the colormapped texture from the current state.
    pub fn render(&mut self) {
        let words = [self.n, self.n, self.color_scale.to_bits(), 0];
        self.queue
            .write_buffer(&self.render_params, 0, &u32_bytes(&words));
        self.dispatch_one(&self.pipes.render, &self.groups.render[self.cur]);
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

    /// Replaces the state with `data` (row-major, `n * n`).
    pub fn set_mass(&mut self, data: &[f32]) {
        assert_eq!(data.len(), (self.n * self.n) as usize);
        self.queue
            .write_buffer(&self.mass[self.cur], 0, &f32_bytes(data));
        self.steps = 0;
    }

    pub fn seed_blank(&mut self) {
        self.set_mass(&vec![0.0; (self.n * self.n) as usize]);
    }

    /// Uniform random values in [0, 1) over a centred square covering `frac`
    /// of each side; zero elsewhere. Deterministic in `seed`.
    pub fn seed_random_patch(&mut self, seed: u64, frac: f32) {
        let n = self.n as usize;
        let p = (n as f32 * frac) as usize;
        let o = (n - p) / 2;
        let mut rng = SplitMix64(seed);
        let mut data = vec![0.0f32; n * n];
        for y in o..o + p {
            for x in o..o + p {
                data[y * n + x] = rng.next_f32();
            }
        }
        self.set_mass(&data);
    }

    /// `count` random patches of side `size` cells at random positions,
    /// uniform [0, 1) inside each (overlaps add). Deterministic in `seed`.
    pub fn seed_scatter(&mut self, seed: u64, count: u32, size: u32) {
        let n = self.n as usize;
        let size = (size as usize).clamp(1, n);
        let mut rng = SplitMix64(seed);
        let mut data = vec![0.0f32; n * n];
        for _ in 0..count {
            let oy = (rng.next_f32() * (n - size) as f32) as usize;
            let ox = (rng.next_f32() * (n - size) as f32) as usize;
            for y in oy..oy + size {
                for x in ox..ox + size {
                    data[y * n + x] += rng.next_f32();
                }
            }
        }
        self.set_mass(&data);
    }

    /// Current state (blocking readback), row-major `n * n`.
    pub fn read_mass(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.mass[self.cur]))
    }

    /// Growth field U from the most recent step.
    pub fn read_u(&self) -> Vec<f32> {
        bytes_f32(&self.read_buffer(&self.u))
    }

    /// Clipped displacement `dt * F` from the most recent step, as
    /// (axis 0, axis 1) pairs.
    pub fn read_disp(&self) -> Vec<[f32; 2]> {
        bytes_f32(&self.read_buffer(&self.disp))
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1]])
            .collect()
    }

    /// Per-kernel convolutions before growth from the most recent step,
    /// kernel-major (unpacked from the paired inverse FFTs).
    pub fn read_u_raw(&self) -> Vec<f32> {
        let z = bytes_f32(&self.read_buffer(&self.kbufs.z));
        let nn = (self.n * self.n) as usize;
        let k = self.kbufs.k as usize;
        let mut out = vec![0f32; k * nn];
        for ki in 0..k {
            let (pair, part) = (ki / 2, ki % 2);
            for c in 0..nn {
                out[ki * nn + c] = z[(pair * nn + c) * 2 + part];
            }
        }
        out
    }

    /// Total mass, summed in f64 on the CPU so the sum's own rounding stays far
    /// below the drift being measured.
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

fn alloc_kernel_bufs(device: &wgpu::Device, n: u32, k: u32) -> KernelBufs {
    let nn = (n * n) as u64;
    let storage = |label, size: u64| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(16),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    KernelBufs {
        k,
        fk: storage("fk", k as u64 * nn * 8),
        z: storage("z", k.div_ceil(2) as u64 * nn * 8),
        kp: storage("kp", k as u64 * 16),
    }
}

struct Resources<'a> {
    mass: &'a [wgpu::Buffer; 2],
    fa: &'a wgpu::Buffer,
    u: &'a wgpu::Buffer,
    disp: &'a wgpu::Buffer,
    twiddle: &'a wgpu::Buffer,
    kbufs: &'a KernelBufs,
    params: &'a wgpu::Buffer,
    fft_params: &'a [wgpu::Buffer; 4],
    brush_params: &'a wgpu::Buffer,
    render_params: &'a wgpu::Buffer,
    texture_view: &'a wgpu::TextureView,
}

fn make_layouts(device: &wgpu::Device) -> Layouts {
    use wgpu::{BindingType as T, BufferBindingType as B, ShaderStages};
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let buf = |ty| T::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let uni = buf(B::Uniform);
    let ro = buf(B::Storage { read_only: true });
    let rw = buf(B::Storage { read_only: false });
    let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries,
        })
    };
    Layouts {
        // Must match the declarations in lenia.wgsl.
        lenia: layout(
            "lenia",
            &[
                entry(0, uni),
                entry(1, ro),
                entry(2, rw),
                entry(3, ro),
                entry(4, rw),
                entry(5, ro),
                entry(6, rw),
                entry(7, rw),
                entry(8, rw),
            ],
        ),
        fft: layout("fft", &[entry(0, uni), entry(1, ro), entry(2, rw)]),
        brush: layout("brush", &[entry(0, uni), entry(1, rw)]),
        render: layout(
            "render",
            &[
                entry(0, uni),
                entry(1, ro),
                entry(
                    2,
                    T::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                ),
            ],
        ),
    }
}

fn make_groups(device: &wgpu::Device, l: &Layouts, r: &Resources) -> Groups {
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
    fn b(buf: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
        buf.as_entire_binding()
    }
    let lenia = [0, 1].map(|c| {
        bg(
            &l.lenia,
            vec![
                b(r.params),
                b(&r.mass[c]),
                b(r.fa),
                b(&r.kbufs.fk),
                b(&r.kbufs.z),
                b(&r.kbufs.kp),
                b(r.u),
                b(r.disp),
                b(&r.mass[c ^ 1]),
            ],
        )
    });
    let brush = [0, 1].map(|c| bg(&l.brush, vec![b(r.brush_params), b(&r.mass[c])]));
    let render = [0, 1].map(|c| {
        bg(
            &l.render,
            vec![
                b(r.render_params),
                b(&r.mass[c]),
                wgpu::BindingResource::TextureView(r.texture_view),
            ],
        )
    });
    let fft = |cfgs: [usize; 2], data: &wgpu::Buffer| {
        cfgs.map(|i| bg(&l.fft, vec![b(&r.fft_params[i]), b(r.twiddle), b(data)]))
    };
    Groups {
        lenia,
        brush,
        render,
        fft_fa: fft([0, 1], r.fa),
        fft_fk: fft([0, 1], &r.kbufs.fk),
        fft_z: fft([2, 3], &r.kbufs.z),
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
    let pipeline_layout = |bgl: &wgpu::BindGroupLayout| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(bgl)],
            immediate_size: 0,
        })
    };
    let build = |name: &str, layout: &wgpu::BindGroupLayout, entries: &[&str]| {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(src(name).as_str().into()),
        });
        let pl = pipeline_layout(layout);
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
    let [load, spectral, growth, flow, transport]: [wgpu::ComputePipeline; 5] =
        build("lenia", &layouts.lenia, &LENIA_ENTRIES)?
            .try_into()
            .map_err(|_| "lenia pipeline count".to_string())?;
    let one = |name: &str, layout| -> Result<wgpu::ComputePipeline, String> {
        Ok(build(name, layout, &["main"])?.remove(0))
    };
    Ok(Pipelines {
        load,
        spectral,
        growth,
        flow,
        transport,
        fft: one("fft", &layouts.fft)?,
        brush: one("brush", &layouts.brush)?,
        render: one("render", &layouts.render)?,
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
}
