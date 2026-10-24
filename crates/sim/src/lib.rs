//! GPU simulation core: owns the grid buffers and compute pipelines, no windowing.
//!
//! Round 0 runs a placeholder mass-conserving diffusion step; the Flow-Lenia
//! passes replace `step.wgsl` in M1. Shaders load from a directory at runtime
//! (for hot reload) and fall back to copies embedded at build time.

use std::path::{Path, PathBuf};

pub const SHADER_NAMES: [&str; 3] = ["step", "brush", "render"];

const EMBEDDED: [(&str, &str); 3] = [
    ("step", include_str!("../shaders/step.wgsl")),
    ("brush", include_str!("../shaders/brush.wgsl")),
    ("render", include_str!("../shaders/render.wgsl")),
];

/// Directory holding the source shaders in this checkout.
pub fn default_shader_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

const WG: u32 = 8;

struct Pipelines {
    step: wgpu::ComputePipeline,
    brush: wgpu::ComputePipeline,
    render: wgpu::ComputePipeline,
    // Indexed by the buffer that is read (step: src) or touched (brush, render).
    step_bg: [wgpu::BindGroup; 2],
    brush_bg: [wgpu::BindGroup; 2],
    render_bg: [wgpu::BindGroup; 2],
}

pub struct Sim {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub width: u32,
    pub height: u32,
    bufs: [wgpu::Buffer; 2],
    cur: usize,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    step_params: wgpu::Buffer,
    brush_params: wgpu::Buffer,
    render_params: wgpu::Buffer,
    pipes: Pipelines,
    shader_dir: Option<PathBuf>,
    /// Steps taken since the last seed.
    pub steps: u64,
    /// Diffusion rate for the placeholder step; stable for k <= 0.25.
    pub diffusion: f32,
    /// Colormap scale: mass `1/scale` maps to the top of the colormap.
    pub color_scale: f32,
}

impl Sim {
    /// Creates a sim on an existing device. `shader_dir` of `None` uses only the
    /// embedded shaders.
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        width: u32,
        height: u32,
        shader_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let n = (width * height) as u64;
        let mk_buf = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: n * 4,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let bufs = [mk_buf("mass_a"), mk_buf("mass_b")];
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render"),
            size: wgpu::Extent3d {
                width,
                height,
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
        let mk_uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let step_params = mk_uniform("step_params");
        let brush_params = mk_uniform("brush_params");
        let render_params = mk_uniform("render_params");
        let sources = load_sources(shader_dir.as_deref());
        let pipes = build_pipelines(
            &device,
            &sources,
            &bufs,
            &texture_view,
            [&step_params, &brush_params, &render_params],
        )?;
        Ok(Self {
            device,
            queue,
            width,
            height,
            bufs,
            cur: 0,
            texture,
            texture_view,
            step_params,
            brush_params,
            render_params,
            pipes,
            shader_dir,
            steps: 0,
            diffusion: 0.1,
            color_scale: 1.0,
        })
    }

    /// Creates its own device. Honors `WGPU_ADAPTER_NAME` (e.g. `llvmpipe`) and
    /// `WGPU_BACKEND`, so tests can pin the software adapter.
    pub fn headless(width: u32, height: u32, shader_dir: Option<PathBuf>) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
            &instance, None,
        ))
        .map_err(|e| format!("no adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|e| format!("no device: {e}"))?;
        Self::new(device, queue, width, height, shader_dir)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn shader_dir(&self) -> Option<&Path> {
        self.shader_dir.as_deref()
    }

    /// Rebuilds all pipelines from the shader directory. On error the previous
    /// pipelines stay in place and the error text is returned.
    pub fn reload_shaders(&mut self) -> Result<(), String> {
        let sources = load_sources(self.shader_dir.as_deref());
        self.pipes = build_pipelines(
            &self.device,
            &sources,
            &self.bufs,
            &self.texture_view,
            [&self.step_params, &self.brush_params, &self.render_params],
        )?;
        Ok(())
    }

    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    fn groups(&self) -> (u32, u32) {
        (self.width.div_ceil(WG), self.height.div_ceil(WG))
    }

    fn write_params(&self, buf: &wgpu::Buffer, words: [u32; 8]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.queue.write_buffer(buf, 0, &bytes);
    }

    /// Advances `n` steps in one submission.
    pub fn step(&mut self, n: u32) {
        if n == 0 {
            return;
        }
        self.write_params(
            &self.step_params,
            [
                self.width,
                self.height,
                self.diffusion.to_bits(),
                0,
                0,
                0,
                0,
                0,
            ],
        );
        let (gx, gy) = self.groups();
        let mut enc = self.device.create_command_encoder(&Default::default());
        for _ in 0..n {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipes.step);
            pass.set_bind_group(0, &self.pipes.step_bg[self.cur], &[]);
            pass.dispatch_workgroups(gx, gy, 1);
            drop(pass);
            self.cur ^= 1;
        }
        self.queue.submit([enc.finish()]);
        self.steps += n as u64;
    }

    /// Paints mass at grid coordinates (`cx`, `cy`); negative `amount` erases.
    pub fn brush(&mut self, cx: f32, cy: f32, radius: f32, amount: f32) {
        self.write_params(
            &self.brush_params,
            [
                self.width,
                self.height,
                cx.to_bits(),
                cy.to_bits(),
                radius.max(0.5).to_bits(),
                amount.to_bits(),
                0,
                0,
            ],
        );
        let (gx, gy) = self.groups();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipes.brush);
            pass.set_bind_group(0, &self.pipes.brush_bg[self.cur], &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    /// Updates the colormapped texture from the current state.
    pub fn render(&mut self) {
        self.write_params(
            &self.render_params,
            [
                self.width,
                self.height,
                self.color_scale.to_bits(),
                0,
                0,
                0,
                0,
                0,
            ],
        );
        let (gx, gy) = self.groups();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipes.render);
            pass.set_bind_group(0, &self.pipes.render_bg[self.cur], &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    /// Replaces the state with `data` (row-major, `width * height`).
    pub fn set_mass(&mut self, data: &[f32]) {
        assert_eq!(data.len(), (self.width * self.height) as usize);
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.queue.write_buffer(&self.bufs[self.cur], 0, &bytes);
        self.steps = 0;
    }

    pub fn seed_blank(&mut self) {
        self.set_mass(&vec![0.0; (self.width * self.height) as usize]);
    }

    /// Uniform random values in [0, 1) over a centered square covering `frac`
    /// of each side; zero elsewhere. Deterministic in `seed`.
    pub fn seed_random_patch(&mut self, seed: u64, frac: f32) {
        let (w, h) = (self.width as usize, self.height as usize);
        let (pw, ph) = ((w as f32 * frac) as usize, (h as f32 * frac) as usize);
        let (x0, y0) = ((w - pw) / 2, (h - ph) / 2);
        let mut rng = SplitMix64(seed);
        let mut data = vec![0.0f32; w * h];
        for y in y0..y0 + ph {
            for x in x0..x0 + pw {
                data[y * w + x] = rng.next_f32();
            }
        }
        self.set_mass(&data);
    }

    /// Reads the current state back to the CPU (blocking).
    pub fn read_mass(&self) -> Vec<f32> {
        let size = (self.width * self.height) as u64 * 4;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mass_readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.bufs[self.cur], 0, &staging, 0, size);
        self.queue.submit([enc.finish()]);
        let bytes = self.map_read(&staging);
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect()
    }

    /// Total mass, summed in f64 on the CPU so the sum's own rounding stays far
    /// below the drift being measured.
    pub fn total_mass(&self) -> f64 {
        self.read_mass().iter().map(|&v| v as f64).sum()
    }

    /// Reads the rendered texture back as tightly packed RGBA8 rows (blocking).
    pub fn read_rgba(&self) -> Vec<u8> {
        let row = self.width * 4;
        let padded =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rgba_readback"),
            size: (padded * self.height) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
                width: self.width,
                height: self.height,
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
    sources: &[(&'static str, String)],
    bufs: &[wgpu::Buffer; 2],
    texture_view: &wgpu::TextureView,
    [step_p, brush_p, render_p]: [&wgpu::Buffer; 3],
) -> Result<Pipelines, String> {
    let mut built = Vec::new();
    for (name, src) in sources {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(src.as_str().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(name),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(format!("{name}.wgsl: {err}"));
        }
        built.push(pipeline);
    }
    let [step, brush, render]: [wgpu::ComputePipeline; 3] = built
        .try_into()
        .map_err(|_| "shader count mismatch".to_string())?;

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let bg = |pipe: &wgpu::ComputePipeline, entries: &[wgpu::BindGroupEntry]| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries,
        })
    };
    let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
    let step_bg = [0, 1].map(|i| {
        bg(
            &step,
            &[
                entry(0, step_p.as_entire_binding()),
                entry(1, bufs[i].as_entire_binding()),
                entry(2, bufs[i ^ 1].as_entire_binding()),
            ],
        )
    });
    let brush_bg = [0, 1].map(|i| {
        bg(
            &brush,
            &[
                entry(0, brush_p.as_entire_binding()),
                entry(1, bufs[i].as_entire_binding()),
            ],
        )
    });
    let render_bg = [0, 1].map(|i| {
        bg(
            &render,
            &[
                entry(0, render_p.as_entire_binding()),
                entry(1, bufs[i].as_entire_binding()),
                entry(2, wgpu::BindingResource::TextureView(texture_view)),
            ],
        )
    });
    if let Some(err) = pollster::block_on(scope.pop()) {
        // Usually a binding mismatch after editing a shader's declarations.
        return Err(format!("bind groups: {err}"));
    }
    Ok(Pipelines {
        step,
        brush,
        render,
        step_bg,
        brush_bg,
        render_bg,
    })
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}
