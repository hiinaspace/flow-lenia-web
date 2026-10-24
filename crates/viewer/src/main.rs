//! Interactive viewer: steps the sim, paints with the mouse, shows total mass,
//! and hot-reloads the WGSL in `crates/sim/shaders` on save.
//!
//! `viewer --size 1024` picks the grid side (power of two, default 512).
//! `viewer --probe out.png ...` runs a scripted session (seed, play, synthetic
//! brush stroke, palette round trip), saves a window screenshot, prints a JSON
//! summary and exits.
//!
//! The window holds several environments (cultures), each its own sim with
//! its own settings and speed. The focused one fills the centre and the
//! controls act on it; the rest run in the palette panel, and the clone and
//! emit tools copy between any of them.

mod palette;

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use notify::Watcher;
use sim::{Border, Config, Mixing, Mutation, Push, PushMode, RenderMode, Rule, Sim};

fn main() -> eframe::Result {
    env_logger::init();
    let mut args = std::env::args().skip(1).peekable();
    let mut grid = 512;
    let mut probe = None;
    let mut load = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--size" => grid = args.next().and_then(|v| v.parse().ok()).unwrap_or(512),
            "--load" => load = args.next(),
            "--probe" => {
                probe = Some(Probe::parse(&mut args));
            }
            other => {
                eprintln!(
                    "usage: viewer [--size N] [--load <palette>] [--probe out.png [steps] [patch|scatter|meta] \
                     [wall|torus] [ref|<rule seed>|multi:<rule seed>]] (got {other:?})"
                );
                std::process::exit(2);
            }
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("flow-lenia")
            .with_inner_size([1440.0, 900.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "flow-lenia",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, grid, probe)?;
            if let Some(name) = load {
                app.load_palette(&name);
                eprintln!("{}", app.palette_status);
            }
            Ok(Box::new(app))
        }),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    Blank,
    /// One centred random square.
    Patch,
    /// Several random squares at random positions.
    Scatter,
    /// Whole map random (the reference's multispecies init).
    Full,
}

#[derive(Clone, Copy, PartialEq)]
enum Model {
    /// One channel, k = 10, one global rule.
    Vanilla,
    /// Three channels, k = 15 (large-map wiring), per-cell rule weights.
    Multispecies,
}

/// What a drag on the grid does.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    /// Left adds mass, right erases.
    Mass,
    /// Left attracts, right repels (a force while held).
    Push,
    /// Drags mass along with the pointer (a force while held).
    Smudge,
    /// Left paints the static force field along the stroke, right fades it.
    Flow,
    /// Right click picks the source point, left click stamps from it.
    Clone,
    /// Left click places an emitter that keeps stamping from the source;
    /// right click removes emitters under the brush.
    Emit,
    /// Left raises the local mutation rate, right lowers it.
    Mutation,
    /// Left drains the checked channels, right undoes it.
    Sink,
}

/// A point in one environment that clone stamps and emitters copy from. Live:
/// each stamp reads that environment's current state.
#[derive(Clone, Copy, PartialEq)]
struct Source {
    env: u64,
    x: f32,
    y: f32,
}

/// Stamps a `side`-wide disc from `from` every `every` steps of its own
/// environment, at a random point within `spread` of (x, y).
struct Emitter {
    from: Source,
    x: f32,
    y: f32,
    spread: f32,
    side: usize,
    every: u32,
    mass: bool,
    rules: bool,
    /// Steps until the next stamp.
    due: u32,
}

/// One simulated environment and the per-environment UI state.
struct Env {
    id: u64,
    name: String,
    sim: Sim,
    tex: egui::TextureId,
    /// 0 freezes it (a stored pattern you can still copy from).
    steps_per_frame: u32,
    model: Model,
    seed: u64,
    seed_kind: Seed,
    rule_label: String,
    rule_seed: u64,
    mass: f64,
    /// Mass at the last seed or reset; drift is measured against it.
    mass_baseline: f64,
    /// Painted field readback for the arrow overlay; `None` when stale.
    field_view: Option<Vec<[f32; 2]>>,
    /// Mutation-rate and sink overlay; `None` when stale.
    overlay: Option<egui::TextureHandle>,
    emitters: Vec<Emitter>,
}

/// Mass bookkeeping for one brush stroke (pointer down to pointer up).
struct Stroke {
    mass_before: f64,
}

struct App {
    /// The focused environment; the others wait in `others`.
    env: Env,
    others: Vec<Env>,
    next_id: u64,
    rs: RenderState,
    shader_dir: Option<PathBuf>,
    source: Option<Source>,
    adapter: String,
    playing: bool,
    brush_radius: f32,
    brush_amount: f32,
    tool: Tool,
    push_strength: f32,
    flow_strength: f32,
    /// Pointer position last frame while held, for drag direction.
    last_at: Option<(f32, f32)>,
    clone_mass: bool,
    clone_rules: bool,
    emit_spread: f32,
    emit_every: u32,
    mutation_rate: f32,
    sink_rate: f32,
    sink_mask: u32,
    show_field: bool,
    show_overlay: bool,
    new_size: u32,
    palette_name: String,
    palette_status: String,
    rng: u64,
    /// Rule-weight blocks per side for multispecies seeds.
    p_blocks: u32,
    /// Patch side as a fraction of the grid (reference example: 40/128).
    patch_frac: f32,
    scatter_count: u32,
    scatter_size: u32,
    stroke: Option<Stroke>,
    last_stroke_delta: Option<f64>,
    shader_status: Result<String, String>,
    shader_events: mpsc::Receiver<notify::Result<notify::Event>>,
    _watcher: Option<notify::RecommendedWatcher>,
    frame: u64,
    last_frame: Instant,
    steps_per_sec: f64,
    probe: Option<Probe>,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        grid: u32,
        probe: Option<Probe>,
    ) -> Result<Self, String> {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("wgpu renderer not available")?;
        let shader_dir = sim::default_shader_dir();
        let dir = shader_dir.is_dir().then_some(shader_dir);
        let mut sim = Sim::new(
            rs.device.clone(),
            rs.queue.clone(),
            grid,
            dir.clone(),
            Rule::reference_s1111(),
            Config::vanilla(&[vec![10]]),
        )?;
        let tex = register(rs, &sim);

        let (tx, shader_events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let watcher = dir.as_ref().and_then(|d| {
            let mut w = notify::recommended_watcher(move |ev| {
                let _ = tx.send(ev);
                ctx.request_repaint();
            })
            .ok()?;
            w.watch(d, notify::RecursiveMode::NonRecursive).ok()?;
            Some(w)
        });
        let shader_status = Ok(match &dir {
            Some(d) if watcher.is_some() => format!("watching {}", d.display()),
            Some(d) => format!("loaded {} (watch failed)", d.display()),
            None => "embedded shaders (no hot reload)".into(),
        });

        sim.seed_random_patch(1, 0.31);
        let mass = sim.total_mass();
        Ok(Self {
            adapter: format!(
                "{} ({:?})",
                rs.adapter.get_info().name,
                rs.adapter.get_info().backend
            ),
            env: Env {
                id: 0,
                name: "main".into(),
                sim,
                tex,
                steps_per_frame: 1,
                model: Model::Vanilla,
                seed: 1,
                seed_kind: Seed::Patch,
                rule_label: "reference s1111".into(),
                rule_seed: 0,
                mass,
                mass_baseline: mass,
                field_view: None,
                overlay: None,
                emitters: Vec::new(),
            },
            others: Vec::new(),
            next_id: 1,
            rs: rs.clone(),
            shader_dir: dir,
            source: None,
            playing: false,
            brush_radius: 12.0,
            brush_amount: 0.05,
            tool: Tool::Mass,
            push_strength: 0.5,
            flow_strength: 0.05,
            last_at: None,
            clone_mass: true,
            clone_rules: true,
            emit_spread: 24.0,
            emit_every: 200,
            mutation_rate: 0.1,
            sink_rate: 0.002,
            sink_mask: 0b111,
            show_field: true,
            show_overlay: true,
            new_size: 128,
            palette_name: "my palette".into(),
            palette_status: String::new(),
            rng: 0x9e37_79b9_7f4a_7c15,
            p_blocks: 8,
            patch_frac: 0.31,
            scatter_count: 8,
            scatter_size: 40,
            stroke: None,
            last_stroke_delta: None,
            shader_status,
            shader_events,
            _watcher: watcher,
            frame: 0,
            last_frame: Instant::now(),
            steps_per_sec: 0.0,
            probe,
        })
    }

    /// Re-seeds the state; `fresh` draws a new random seed number first.
    fn reseed(&mut self, kind: Seed, fresh: bool) {
        self.env.seed_kind = kind;
        if fresh {
            self.env.seed += 1;
        }
        match kind {
            Seed::Blank => self.env.sim.seed_blank(),
            Seed::Patch => self
                .env
                .sim
                .seed_random_patch(self.env.seed, self.patch_frac),
            Seed::Scatter => {
                self.env
                    .sim
                    .seed_scatter(self.env.seed, self.scatter_count, self.scatter_size)
            }
            Seed::Full => self.env.sim.seed_full(self.env.seed),
        }
        // Multispecies: every seed starts with a block grid of random rule
        // weights, so different regions begin as different species.
        if self.env.sim.config().embed && kind != Seed::Blank {
            self.env.sim.seed_p_blocks(self.env.seed, self.p_blocks);
        } else {
            self.env.sim.reset_p();
        }
        self.refresh_mass();
        self.env.mass_baseline = self.env.mass;
        self.last_stroke_delta = None;
    }

    /// Installs a rule and restarts from the current seed, so rules compare on
    /// the same initial condition.
    fn set_rule(&mut self, rule: Rule, label: String) {
        // The sim may reallocate its buffers, painted field included.
        self.env.field_view = None;
        self.env.overlay = None;
        let cfg = self.env.sim.config().clone();
        if let Err(e) = self.env.sim.set_model(rule, cfg) {
            self.shader_status = Err(e);
            return;
        }
        self.env.rule_label = label;
        self.reseed(self.env.seed_kind, false);
    }

    fn random_rule(&mut self) {
        self.env.rule_seed += 1;
        let k = self.env.sim.config().k();
        let rule = Rule::random(self.env.rule_seed, k);
        self.set_rule(rule, format!("random #{}", self.env.rule_seed));
    }

    /// Switches between the vanilla and multispecies models, with each one's
    /// reference defaults (wiring, transport constants, seed, colouring).
    fn set_model(&mut self, model: Model) {
        // The sim may reallocate its buffers, painted field included.
        self.env.field_view = None;
        self.env.overlay = None;
        self.env.model = model;
        let (cfg, rule, label, seed, mutation, mode) = match model {
            Model::Vanilla => (
                Config::vanilla(&[vec![10]]),
                Rule::reference_s1111(),
                "reference s1111".to_string(),
                Seed::Patch,
                Mutation::default(),
                RenderMode::Mass,
            ),
            Model::Multispecies => {
                self.env.rule_seed = self.env.rule_seed.max(1);
                (
                    Config::multispecies(&Config::large_map_matrix()),
                    Rule::random(self.env.rule_seed, 15),
                    format!("random #{}", self.env.rule_seed),
                    Seed::Full,
                    Mutation {
                        p: 0.05,
                        size: 10,
                        ..Default::default()
                    },
                    RenderMode::SpeciesPca,
                )
            }
        };
        if let Err(e) = self.env.sim.set_model(rule, cfg) {
            self.shader_status = Err(e);
            return;
        }
        self.env.sim.mutation = mutation;
        self.env.sim.render_mode = mode;
        self.env.rule_label = label;
        self.reseed(seed, false);
    }

    fn refresh_mass(&mut self) {
        self.env.mass = self.env.sim.total_mass();
    }

    fn poll_shader_changes(&mut self) {
        let mut changed = false;
        while let Ok(ev) = self.shader_events.try_recv() {
            // Reloading reads the files, which inotify reports as Access events;
            // counting those would reload forever.
            if let Ok(ev) = ev
                && (ev.kind.is_create() || ev.kind.is_modify() || ev.kind.is_remove())
            {
                changed |= ev
                    .paths
                    .iter()
                    .any(|p| p.extension().is_some_and(|e| e == "wgsl"));
            }
        }
        if changed {
            let stamp = utc_hms();
            let others: Result<(), String> = self
                .others
                .iter_mut()
                .try_for_each(|e| e.sim.reload_shaders());
            self.shader_status = match self.env.sim.reload_shaders().and(others) {
                Ok(()) => Ok(format!("reloaded at {stamp}")),
                Err(e) => Err(format!(
                    "reload failed at {stamp}, keeping previous shaders:\n{e}"
                )),
            };
            match &self.shader_status {
                Ok(s) => eprintln!("shaders: {s}"),
                Err(e) => eprintln!("shaders: {e}"),
            }
        }
    }

    /// Applies one frame of brush input at grid coordinates; `None` ends the stroke.
    fn paint(&mut self, at: Option<(f32, f32, bool)>, dt: f32) {
        match at {
            Some((x, y, erase)) => {
                if self.stroke.is_none() {
                    self.refresh_mass();
                    self.stroke = Some(Stroke {
                        mass_before: self.env.mass,
                    });
                }
                // Amount is per 1/60 s so stroke strength doesn't depend on frame rate.
                let amount = self.brush_amount * (dt * 60.0).min(4.0);
                self.env.sim.brush(
                    x,
                    y,
                    self.brush_radius,
                    if erase { -amount } else { amount },
                );
            }
            None => {
                if let Some(s) = self.stroke.take() {
                    self.refresh_mass();
                    self.last_stroke_delta = Some(self.env.mass - s.mass_before);
                    // Painting is an intentional change: re-base drift on the new total.
                    self.env.mass_baseline = self.env.mass;
                }
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("flow-lenia");
        ui.label(egui::RichText::new(&self.adapter).small());
        ui.separator();

        ui.horizontal(|ui| {
            if ui
                .button(if self.playing { "Pause" } else { "Play" })
                .clicked()
            {
                self.playing = !self.playing;
            }
            if ui.button("Step").clicked() {
                self.env.sim.step(1);
            }
        });
        ui.add(egui::Slider::new(&mut self.env.steps_per_frame, 1..=64).text("steps/frame"));
        ui.add(
            egui::Slider::new(&mut self.env.sim.color_scale, 0.1..=20.0)
                .logarithmic(true)
                .text("color scale"),
        );
        ui.separator();

        ui.horizontal_wrapped(|ui| {
            ui.label("tool");
            ui.radio_value(&mut self.tool, Tool::Mass, "mass");
            ui.radio_value(&mut self.tool, Tool::Push, "push");
            ui.radio_value(&mut self.tool, Tool::Smudge, "smudge");
            ui.radio_value(&mut self.tool, Tool::Flow, "flow");
            ui.radio_value(&mut self.tool, Tool::Clone, "clone");
            ui.radio_value(&mut self.tool, Tool::Emit, "emit");
            ui.radio_value(&mut self.tool, Tool::Mutation, "mutation");
            ui.radio_value(&mut self.tool, Tool::Sink, "sink");
        });
        ui.label(match self.tool {
            Tool::Mass => "left drag adds mass, right drag erases",
            Tool::Push => "hold left to attract, right to repel",
            Tool::Smudge => "drag to push mass along with the pointer",
            Tool::Flow => "left drag paints a static current along the stroke, right fades it",
            Tool::Clone => {
                "right click (here or on a palette culture) picks the source, left click stamps from it"
            }
            Tool::Emit => "left click places an emitter stamping from the source, right click removes",
            Tool::Mutation => "left drag raises the local mutation rate, right drag lowers it",
            Tool::Sink => "left drag drains the checked channels, right drag undoes it",
        });
        ui.add(egui::Slider::new(&mut self.brush_radius, 1.0..=64.0).text("radius"));
        match self.tool {
            Tool::Mass => {
                ui.add(
                    egui::Slider::new(&mut self.brush_amount, 0.001..=1.0)
                        .logarithmic(true)
                        .text("strength"),
                );
            }
            Tool::Push | Tool::Smudge => {
                ui.add(
                    egui::Slider::new(&mut self.push_strength, 0.01..=4.0)
                        .logarithmic(true)
                        .text("force"),
                );
            }
            Tool::Flow => {
                ui.add(
                    egui::Slider::new(&mut self.flow_strength, 0.001..=0.5)
                        .logarithmic(true)
                        .text("paint rate"),
                );
            }
            Tool::Clone | Tool::Emit => {
                ui.label(match self.source.and_then(|s| self.env_by_id(s.env)) {
                    Some(e) => format!(
                        "source: {} ({:.0}, {:.0})",
                        e.name,
                        self.source.unwrap().x,
                        self.source.unwrap().y
                    ),
                    None => "source: none (right click to pick)".into(),
                });
                ui.horizontal(|ui| {
                    ui.label("stamp");
                    ui.checkbox(&mut self.clone_mass, "mass");
                    ui.checkbox(&mut self.clone_rules, "rules (P)");
                });
                if self.tool == Tool::Emit {
                    ui.add(egui::Slider::new(&mut self.emit_spread, 0.0..=128.0).text("spread"));
                    ui.add(
                        egui::Slider::new(&mut self.emit_every, 10..=5000)
                            .logarithmic(true)
                            .text("every n steps"),
                    );
                    if ui
                        .button(format!("Remove all {} emitters", self.env.emitters.len()))
                        .clicked()
                    {
                        self.env.emitters.clear();
                    }
                }
            }
            Tool::Mutation => {
                ui.add(
                    egui::Slider::new(&mut self.mutation_rate, 0.01..=2.0)
                        .logarithmic(true)
                        .text("paint rate"),
                );
                if ui.button("Clear mutation field").clicked() {
                    self.env.sim.clear_mutation_field();
                    self.env.overlay = None;
                }
            }
            Tool::Sink => {
                ui.add(
                    egui::Slider::new(&mut self.sink_rate, 0.0001..=0.05)
                        .logarithmic(true)
                        .text("drain rate"),
                );
                ui.horizontal(|ui| {
                    ui.label("channels");
                    for c in 0..self.env.sim.config().channels {
                        let mut on = self.sink_mask & (1 << c) != 0;
                        if ui.checkbox(&mut on, format!("{c}")).changed() {
                            self.sink_mask ^= 1 << c;
                        }
                    }
                    if ui.button("Clear sinks").clicked() {
                        self.env.sim.clear_sinks();
                        self.env.overlay = None;
                    }
                });
            }
        }
        ui.checkbox(&mut self.show_overlay, "show mutation/sink overlay");
        ui.separator();

        ui.label("Forces");
        let forces = &mut self.env.sim.forces;
        ui.add(egui::Slider::new(&mut forces.gravity[1], -1.0..=1.0).text("gravity down"));
        ui.add(egui::Slider::new(&mut forces.gravity[0], -1.0..=1.0).text("gravity right"));
        ui.add(egui::Slider::new(&mut forces.pull, -1.0..=1.0).text("pull to centre"))
            .on_hover_text("a little planet; negative pushes outwards");
        ui.add(egui::Slider::new(&mut forces.momentum, 0.0..=0.95).text("momentum"))
            .on_hover_text(
                "share of last step's motion each bit of mass keeps; 0 is plain Flow-Lenia",
            );
        ui.horizontal(|ui| {
            ui.add(
                egui::Slider::new(&mut self.env.sim.forces.field_gain, 0.0..=4.0)
                    .text("field gain"),
            );
            if ui.button("Clear field").clicked() {
                self.env.sim.clear_field();
                self.env.field_view = None;
            }
        });
        let channels = self.env.sim.config().channels;
        if channels > 1 {
            ui.horizontal(|ui| {
                ui.label("field per channel");
                ui.spacing_mut().slider_width = 40.0;
                for c in 0..channels {
                    ui.add(
                        egui::DragValue::new(&mut self.env.sim.forces.channel_gain[c])
                            .speed(0.05)
                            .range(-2.0..=2.0)
                            .prefix(format!("{c}: ")),
                    );
                }
            })
            .response
            .on_hover_text(
                "multiplies the painted current per channel: opposite signs split channels apart",
            );
        }
        ui.checkbox(&mut self.show_field, "show painted field");
        let mut on = self.env.sim.particles.is_some();
        let mut every = self.env.sim.particles.unwrap_or(64);
        ui.horizontal(|ui| {
            ui.checkbox(&mut on, "particles").on_hover_text(
                "move mass as particles that carry their own genome; they snap back to cell \
                     centres every k steps (k = 1 is ordinary grid Flow-Lenia)",
            );
            if on {
                ui.add(
                    egui::Slider::new(&mut every, 1..=512)
                        .logarithmic(true)
                        .text("resample k"),
                );
            }
        });
        self.env.sim.particles = on.then_some(every);
        ui.separator();

        let mut model = self.env.model;
        ui.horizontal(|ui| {
            ui.radio_value(&mut model, Model::Vanilla, "vanilla (1 ch)");
            ui.radio_value(&mut model, Model::Multispecies, "multispecies (3 ch)");
        });
        if model != self.env.model {
            self.set_model(model);
        }
        ui.label(format!(
            "Rule: {}  (R {:.1}, k {})",
            self.env.rule_label,
            self.env.sim.rule().big_r,
            self.env.sim.rule().k()
        ));
        ui.horizontal(|ui| {
            if self.env.model == Model::Vanilla && ui.button("Reference").clicked() {
                self.set_rule(Rule::reference_s1111(), "reference s1111".into());
            }
            if ui.button("Random rule").clicked() {
                self.random_rule();
            }
        });
        let mut cfg = self.env.sim.config_mut();
        ui.horizontal(|ui| {
            ui.radio_value(cfg.border(), Border::Wall, "wall");
            ui.radio_value(cfg.border(), Border::Torus, "torus");
        });
        ui.add(egui::Slider::new(cfg.dt(), 0.02..=0.5).text("dt"));
        ui.add(
            egui::Slider::new(cfg.theta_a(), 0.25..=8.0)
                .logarithmic(true)
                .text("θ_A"),
        );
        if self.env.model == Model::Multispecies {
            let mut beta = match *cfg.mixing() {
                Mixing::Softmax(b) => b,
                Mixing::Proportional => 1.0,
            };
            ui.add(
                egui::Slider::new(&mut beta, 1.0..=1000.0)
                    .logarithmic(true)
                    .text("mixing β"),
            )
            .on_hover_text(
                "rule weights pick a source cell with probability ∝ exp(β · mass sent); \
                     1000 = the reference's beta_param (largest contributor wins), \
                     1 = its stoch_gene_wise as written (near-uniform scrambling)",
            );
            *cfg.mixing() = Mixing::Softmax(beta);
            ui.add(
                egui::Slider::new(&mut self.env.sim.mutation.p, 0.0..=0.5).text("mutation p/step"),
            );
            ui.add(
                egui::Slider::new(&mut self.env.sim.mutation.size, 2..=64).text("mutation size"),
            );
            ui.add(
                egui::Slider::new(&mut self.env.sim.mutation.gradient, -1.0..=1.0)
                    .text("mutation gradient"),
            )
            .on_hover_text("+1: calm centre, mutations at the rim; -1: the reverse");
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("show");
            ui.radio_value(&mut self.env.sim.render_mode, RenderMode::Mass, "mass");
            ui.radio_value(&mut self.env.sim.render_mode, RenderMode::Channels, "rgb")
                .on_hover_text("channels straight to R, G, B (the reference's colouring)");
            ui.radio_value(&mut self.env.sim.render_mode, RenderMode::Oklab, "channels")
                .on_hover_text("channels mixed in Oklab by mass; lightness is total mass");
            if self.env.model == Model::Multispecies {
                ui.radio_value(
                    &mut self.env.sim.render_mode,
                    RenderMode::SpeciesPca,
                    "species",
                )
                .on_hover_text("colour from P's top three principal axes; lightness is total mass");
                ui.radio_value(&mut self.env.sim.render_mode, RenderMode::Species, "hue")
                    .on_hover_text("hue from sum(P) mod 1 (the reference's colouring)");
            }
        });
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Patch").clicked() {
                self.reseed(Seed::Patch, true);
            }
            if ui.button("Scatter").clicked() {
                self.reseed(Seed::Scatter, true);
            }
            if ui
                .button("Full")
                .on_hover_text("whole map random")
                .clicked()
            {
                self.reseed(Seed::Full, true);
            }
            if ui.button("Clear").clicked() {
                self.reseed(Seed::Blank, false);
            }
            if ui
                .button("Restart")
                .on_hover_text("same seed again")
                .clicked()
            {
                self.reseed(self.env.seed_kind, false);
            }
        });
        ui.add(egui::Slider::new(&mut self.patch_frac, 0.05..=0.8).text("patch size"));
        ui.add(egui::Slider::new(&mut self.scatter_count, 1..=40).text("scatter count"));
        ui.add(egui::Slider::new(&mut self.scatter_size, 8..=128).text("scatter size"));
        if self.env.model == Model::Multispecies {
            ui.add(egui::Slider::new(&mut self.p_blocks, 1..=32).text("species blocks/side"));
        }
        ui.label(format!("seed {}", self.env.seed));
        ui.separator();

        ui.label(
            egui::RichText::new(format!("mass {:.4}", self.env.mass))
                .monospace()
                .size(18.0),
        );
        let drift = if self.env.mass_baseline != 0.0 {
            (self.env.mass - self.env.mass_baseline) / self.env.mass_baseline
        } else {
            0.0
        };
        if self.stroke.is_some() {
            ui.monospace("drift: painting…");
        } else {
            ui.monospace(format!("drift since seed/stroke {drift:+.2e}"));
        }
        if let Some(d) = self.last_stroke_delta {
            ui.monospace(format!("last stroke {d:+.4}"));
        }
        ui.monospace(format!(
            "steps {}  ({:.0}/s)",
            self.env.sim.steps, self.steps_per_sec
        ));
        ui.separator();

        match &self.shader_status {
            Ok(s) => ui.label(egui::RichText::new(s).small()),
            Err(e) => ui.label(
                egui::RichText::new(e)
                    .small()
                    .color(ui.visuals().error_fg_color),
            ),
        };
        ui.label(
            egui::RichText::new(
                "keys: space play · . step · r patch · s scatter · f full · n random rule · c clear",
            )
            .small(),
        );
    }

    fn grid_view(&mut self, ui: &mut egui::Ui, dt: f32) {
        let n = self.env.sim.n;
        let side = ui.available_width().min(ui.available_height());
        let size = egui::vec2(side, side);
        let img = egui::Image::new(egui::load::SizedTexture::new(self.env.tex, size))
            .sense(egui::Sense::click_and_drag());
        let resp = ui.add(img);
        let (primary, secondary) =
            ui.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down()));
        let at = resp
            .interact_pointer_pos()
            .filter(|_| primary || secondary)
            .map(|p| {
                let uv = (p - resp.rect.min) / resp.rect.size();
                (uv.x * n as f32, uv.y * n as f32, secondary)
            });
        if self.probe.is_none() {
            let pressed = ui.input(|i| i.pointer.any_pressed());
            self.apply_tool(at, pressed, dt);
        }
        if self.show_field && (self.tool == Tool::Flow || self.env.sim.forces.field_gain > 0.0) {
            self.draw_field(ui, resp.rect);
        }
        if self.show_overlay || matches!(self.tool, Tool::Mutation | Tool::Sink) {
            self.draw_overlay(ui, resp.rect);
        }
        self.draw_markers(ui, resp.rect, None);
    }

    /// Source point and emitters of environment `i` (`None` = focused) over
    /// its image at `rect`.
    fn draw_markers(&self, ui: &egui::Ui, rect: egui::Rect, i: Option<usize>) {
        let env = match i {
            None => &self.env,
            Some(i) => &self.others[i],
        };
        let scale = rect.width() / env.sim.n as f32;
        let at = |x: f32, y: f32| rect.min + egui::vec2(x, y) * scale;
        let painter = ui.painter_at(rect);
        let cyan = egui::Color32::from_rgb(90, 220, 255);
        if let Some(s) = self.source.filter(|s| s.env == env.id) {
            let r = (self.brush_radius * scale).max(3.0);
            painter.circle_stroke(at(s.x, s.y), r, egui::Stroke::new(1.5, cyan));
            painter.line_segment(
                [
                    at(s.x, s.y) - egui::vec2(r, 0.0),
                    at(s.x, s.y) + egui::vec2(r, 0.0),
                ],
                egui::Stroke::new(1.0, cyan),
            );
            painter.line_segment(
                [
                    at(s.x, s.y) - egui::vec2(0.0, r),
                    at(s.x, s.y) + egui::vec2(0.0, r),
                ],
                egui::Stroke::new(1.0, cyan),
            );
        }
        let amber = egui::Color32::from_rgb(255, 190, 80);
        for e in &env.emitters {
            painter.circle_stroke(
                at(e.x, e.y),
                (e.spread * scale).max(3.0),
                egui::Stroke::new(1.0, amber.gamma_multiply(0.6)),
            );
            painter.circle_filled(at(e.x, e.y), 3.0, amber);
        }
    }

    /// Tints raised mutation rates gold, lowered ones blue, and sinks red.
    fn draw_overlay(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let sim = &self.env.sim;
        let has_sinks = sim.has_sinks();
        if sim.mutation_field().is_none() && !has_sinks {
            return;
        }
        if self.env.overlay.is_none() {
            let n = sim.n as usize;
            let nn = n * n;
            let sinks = if has_sinks {
                sim.read_sinks()
            } else {
                Vec::new()
            };
            let mut px = vec![0u8; nn * 4];
            for i in 0..nn {
                let mut c = [0f32; 4];
                if let Some(f) = sim.mutation_field() {
                    let m = f[i];
                    if m > 1.0 {
                        c = [1.0, 0.8, 0.2, ((m - 1.0) / 4.0).min(1.0) * 0.5];
                    } else if m < 1.0 {
                        c = [0.3, 0.5, 1.0, (1.0 - m) * 0.45];
                    }
                }
                let sink = (0..sinks.len() / nn)
                    .map(|ch| sinks[ch * nn + i])
                    .fold(0.0f32, f32::max);
                if sink > 0.0 {
                    let a = (sink * 40.0).min(1.0) * 0.55;
                    c = [1.0, 0.15, 0.1, c[3].max(a)];
                }
                px[i * 4..i * 4 + 4].copy_from_slice(&c.map(|v| (v * 255.0) as u8));
            }
            let img = egui::ColorImage::from_rgba_unmultiplied([n, n], &px);
            self.env.overlay = Some(ui.ctx().load_texture(
                "overlay",
                img,
                egui::TextureOptions::NEAREST,
            ));
        }
        if let Some(t) = &self.env.overlay {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter_at(rect)
                .image(t.id(), rect, uv, egui::Color32::WHITE);
        }
    }

    fn new_env(&mut self, name: String, n: u32, like: Option<usize>) -> Result<Env, String> {
        let base = match like {
            None => &self.env,
            Some(i) => &self.others[i],
        };
        let mut sim = Sim::new(
            self.rs.device.clone(),
            self.rs.queue.clone(),
            n,
            self.shader_dir.clone(),
            base.sim.rule().clone(),
            base.sim.config().clone(),
        )?;
        sim.forces = base.sim.forces;
        sim.mutation = base.sim.mutation;
        sim.render_mode = base.sim.render_mode;
        sim.color_scale = base.sim.color_scale;
        sim.particles = base.sim.particles;
        let tex = register(&self.rs, &sim);
        let id = self.next_id;
        self.next_id += 1;
        Ok(Env {
            id,
            name,
            sim,
            tex,
            steps_per_frame: base.steps_per_frame.max(1),
            model: base.model,
            seed: base.seed,
            seed_kind: base.seed_kind,
            rule_label: base.rule_label.clone(),
            rule_seed: base.rule_seed,
            mass: 0.0,
            mass_baseline: 0.0,
            field_view: None,
            overlay: None,
            emitters: Vec::new(),
        })
    }

    /// A fresh culture with the focused environment's rule and settings,
    /// seeded with the whole map random.
    fn add_culture(&mut self) {
        let name = format!("culture {}", self.next_id);
        match self.new_env(name, self.new_size, None) {
            Ok(mut e) => {
                e.sim.seed_full(e.id);
                if e.sim.config().embed {
                    e.sim
                        .seed_p_blocks(e.id, (self.p_blocks * e.sim.n / self.env.sim.n).max(1));
                }
                e.mass = e.sim.total_mass();
                e.mass_baseline = e.mass;
                self.others.push(e);
            }
            Err(e) => self.palette_status = e,
        }
    }

    /// A running copy of the focused environment, state and all.
    fn fork_focused(&mut self) {
        let name = format!("{} fork", self.env.name);
        match self.new_env(name, self.env.sim.n, None) {
            Ok(mut e) => {
                if let Err(err) = e.sim.restore(&self.env.sim.snapshot()) {
                    self.palette_status = err;
                    return;
                }
                e.mass = self.env.mass;
                e.mass_baseline = e.mass;
                self.others.push(e);
            }
            Err(e) => self.palette_status = e,
        }
    }

    /// Freezes the brush-sized disc at the source into a new culture with
    /// speed 0: a stored organism to stamp from, or to set running later.
    fn freeze_source(&mut self) {
        let Some(src) = self.source else {
            self.palette_status = "no source: right click with the clone tool to pick one".into();
            return;
        };
        let side = (2.0 * self.brush_radius).round() as usize;
        let n = (side as u32 + 8).next_power_of_two().clamp(32, sim::MAX_N);
        let like = if src.env == self.env.id {
            None
        } else {
            self.others.iter().position(|e| e.id == src.env)
        };
        let name = format!("organism {}", self.next_id);
        let mut e = match self.new_env(name, n, like) {
            Ok(e) => e,
            Err(err) => {
                self.palette_status = err;
                return;
            }
        };
        e.steps_per_frame = 0;
        e.sim.seed_blank();
        e.sim.forces = sim::Forces {
            gravity: [0.0; 2],
            pull: 0.0,
            ..e.sim.forces
        };
        let c = n as f32 / 2.0;
        self.others.push(e);
        let i = self.others.len() - 1;
        self.stamp_from(src, Some(i), c, c, side, true, true);
        let e = &mut self.others[i];
        e.mass = e.sim.total_mass();
        e.mass_baseline = e.mass;
        // Stamp from the frozen copy from now on.
        self.source = Some(Source {
            env: e.id,
            x: c,
            y: c,
        });
    }

    /// Swaps `others[i]` into focus.
    fn focus(&mut self, i: usize) {
        self.paint(None, 0.0);
        self.env.sim.push = None;
        std::mem::swap(&mut self.env, &mut self.others[i]);
        self.last_at = None;
    }

    fn remove_env(&mut self, i: usize) {
        let e = self.others.remove(i);
        self.rs.renderer.write().free_texture(&e.tex);
        if self.source.is_some_and(|s| s.env == e.id) {
            self.source = None;
        }
        for env in std::iter::once(&mut self.env).chain(self.others.iter_mut()) {
            env.emitters.retain(|m| m.from.env != e.id);
        }
    }

    fn save_palette(&mut self) {
        let envs: Vec<&Env> = std::iter::once(&self.env).chain(&self.others).collect();
        let index = |id: u64| envs.iter().position(|e| e.id == id);
        let cultures = envs
            .iter()
            .map(|e| palette::SavedCulture {
                name: e.name.clone(),
                n: e.sim.n,
                steps_per_frame: e.steps_per_frame,
                multispecies: e.model == Model::Multispecies,
                rule: e.sim.rule().clone(),
                rule_label: e.rule_label.clone(),
                rule_seed: e.rule_seed,
                seed: e.seed,
                config: e.sim.config().clone(),
                forces: e.sim.forces,
                mutation: e.sim.mutation,
                render_mode: e.sim.render_mode,
                color_scale: e.sim.color_scale,
                particles: e.sim.particles,
                emitters: e
                    .emitters
                    .iter()
                    .filter_map(|m| {
                        Some(palette::SavedEmitter {
                            from: index(m.from.env)?,
                            from_x: m.from.x,
                            from_y: m.from.y,
                            x: m.x,
                            y: m.y,
                            spread: m.spread,
                            side: m.side,
                            every: m.every,
                            mass: m.mass,
                            rules: m.rules,
                        })
                    })
                    .collect(),
            })
            .collect();
        let states: Vec<_> = envs.iter().map(|e| e.sim.snapshot()).collect();
        self.palette_status = match palette::save(
            &self.palette_name,
            &palette::SavedPalette { cultures },
            &states,
        ) {
            Ok(dir) => format!("saved {} cultures to {}", states.len(), dir.display()),
            Err(e) => format!("save failed: {e}"),
        };
    }

    /// Adds a saved palette's cultures (and their emitters) to the panel.
    fn load_palette(&mut self, name: &str) {
        let (saved, states) = match palette::load(name) {
            Ok(v) => v,
            Err(e) => {
                self.palette_status = format!("load failed: {e}");
                return;
            }
        };
        let first = self.others.len();
        let mut ids = Vec::new();
        for (c, state) in saved.cultures.iter().zip(&states) {
            let built = Sim::new(
                self.rs.device.clone(),
                self.rs.queue.clone(),
                c.n,
                self.shader_dir.clone(),
                c.rule.clone(),
                c.config.clone(),
            )
            .and_then(|mut sim| {
                sim.restore(state)?;
                Ok(sim)
            });
            let mut sim = match built {
                Ok(sim) => sim,
                Err(e) => {
                    self.palette_status = format!("load failed on {}: {e}", c.name);
                    self.others.truncate(first);
                    return;
                }
            };
            sim.forces = c.forces;
            sim.mutation = c.mutation;
            sim.render_mode = c.render_mode;
            sim.color_scale = c.color_scale;
            sim.particles = c.particles;
            let tex = register(&self.rs, &sim);
            let mass = sim.total_mass();
            let id = self.next_id;
            self.next_id += 1;
            ids.push(id);
            self.others.push(Env {
                id,
                name: c.name.clone(),
                sim,
                tex,
                steps_per_frame: c.steps_per_frame,
                model: if c.multispecies {
                    Model::Multispecies
                } else {
                    Model::Vanilla
                },
                seed: c.seed,
                seed_kind: Seed::Full,
                rule_label: c.rule_label.clone(),
                rule_seed: c.rule_seed,
                mass,
                mass_baseline: mass,
                field_view: None,
                overlay: None,
                emitters: Vec::new(),
            });
        }
        for (k, c) in saved.cultures.iter().enumerate() {
            let emitters = c
                .emitters
                .iter()
                .filter(|m| m.from < ids.len())
                .map(|m| Emitter {
                    from: Source {
                        env: ids[m.from],
                        x: m.from_x,
                        y: m.from_y,
                    },
                    x: m.x,
                    y: m.y,
                    spread: m.spread,
                    side: m.side,
                    every: m.every,
                    mass: m.mass,
                    rules: m.rules,
                    due: m.every,
                })
                .collect();
            self.others[first + k].emitters = emitters;
        }
        self.palette_status = format!("loaded {} cultures from {name}", ids.len());
    }

    fn palette_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("palette");
        ui.spacing_mut().slider_width = 70.0;
        ui.horizontal(|ui| {
            ui.label("viewing");
            ui.add(egui::TextEdit::singleline(&mut self.env.name).desired_width(160.0));
        });
        ui.separator();
        let thumb = 112.0;
        let mut focus = None;
        let mut remove = None;
        let mut pick = None;
        for i in 0..self.others.len() {
            ui.horizontal(|ui| {
                let e = &self.others[i];
                let resp = ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(
                        e.tex,
                        egui::vec2(thumb, thumb),
                    ))
                    .sense(egui::Sense::click()),
                );
                if resp.clicked() {
                    focus = Some(i);
                }
                if resp.secondary_clicked()
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    let n = e.sim.n as f32;
                    let uv = (p - resp.rect.min) / resp.rect.size();
                    pick = Some(Source {
                        env: e.id,
                        x: uv.x * n,
                        y: uv.y * n,
                    });
                }
                let rect = resp.rect;
                resp.on_hover_text(
                    "click to view and edit; right click to pick the clone source here",
                );
                self.draw_markers(ui, rect, Some(i));
                ui.vertical(|ui| {
                    let e = &mut self.others[i];
                    ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(150.0));
                    ui.add(egui::Slider::new(&mut e.steps_per_frame, 0..=16).text("speed"));
                    ui.label(
                        egui::RichText::new(format!(
                            "{0}x{0} · {1}{2}",
                            e.sim.n,
                            if e.steps_per_frame == 0 {
                                "frozen"
                            } else {
                                "live"
                            },
                            if e.emitters.is_empty() {
                                String::new()
                            } else {
                                format!(" · {} emitters", e.emitters.len())
                            }
                        ))
                        .small(),
                    );
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(s) = pick {
            self.source = Some(s);
        }
        if let Some(i) = focus {
            self.focus(i);
        } else if let Some(i) = remove {
            self.remove_env(i);
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .button("Freeze source")
                .on_hover_text(
                    "store the brush-sized disc at the clone source as a frozen organism",
                )
                .clicked()
            {
                self.freeze_source();
            }
            if ui
                .button("Fork view")
                .on_hover_text("a running copy of what you're viewing")
                .clicked()
            {
                self.fork_focused();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("New culture").clicked() {
                self.add_culture();
            }
            egui::ComboBox::from_id_salt("new_size")
                .selected_text(format!("{0}x{0}", self.new_size))
                .show_ui(ui, |ui| {
                    for n in [64, 128, 256, 512] {
                        ui.selectable_value(&mut self.new_size, n, format!("{n}x{n}"));
                    }
                });
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.palette_name).desired_width(150.0));
            if ui
                .button("Save")
                .on_hover_text("saves every culture, the viewed one included")
                .clicked()
            {
                self.save_palette();
            }
        });
        let saved = palette::list();
        let mut load = None;
        egui::ComboBox::from_id_salt("load")
            .selected_text("Load (adds cultures)…")
            .show_ui(ui, |ui| {
                for name in &saved {
                    if ui.selectable_label(false, name).clicked() {
                        load = Some(name.clone());
                    }
                }
            });
        if let Some(name) = load {
            self.load_palette(&name);
        }
        ui.label(egui::RichText::new(palette::root().display().to_string()).small());
        if !self.palette_status.is_empty() {
            ui.label(egui::RichText::new(&self.palette_status).small());
        }
    }

    /// One frame of pointer input for the current tool.
    fn apply_tool(&mut self, at: Option<(f32, f32, bool)>, pressed: bool, dt: f32) {
        let drag = match (at, self.last_at) {
            (Some((x, y, _)), Some((lx, ly))) => [x - lx, y - ly],
            _ => [0.0; 2],
        };
        self.last_at = at.map(|(x, y, _)| (x, y));
        let radius = self.brush_radius;
        self.env.sim.push = None;
        match self.tool {
            Tool::Mass => self.paint(at, dt),
            Tool::Push => {
                self.env.sim.push = at.map(|(x, y, repel)| Push {
                    x,
                    y,
                    radius,
                    strength: if repel { -1.0 } else { 1.0 } * self.push_strength,
                    mode: PushMode::Point,
                    drag: [0.0; 2],
                });
            }
            Tool::Smudge => {
                self.env.sim.push = at.map(|(x, y, _)| Push {
                    x,
                    y,
                    radius,
                    strength: self.push_strength,
                    mode: PushMode::Smudge,
                    drag,
                });
            }
            Tool::Flow => {
                let Some((x, y, fade)) = at else { return };
                let rate = self.flow_strength * (dt * 60.0).min(4.0);
                let len = drag[0].hypot(drag[1]);
                if fade {
                    self.env
                        .sim
                        .paint_field(x, y, radius, -rate.min(1.0), [0.0; 2]);
                } else if len > 0.0 {
                    self.env
                        .sim
                        .paint_field(x, y, radius, rate, [drag[0] / len, drag[1] / len]);
                } else {
                    return;
                }
                self.env.field_view = None;
            }
            Tool::Clone => {
                let Some((x, y, pick)) = at.filter(|_| pressed) else {
                    return;
                };
                if pick {
                    self.source = Some(Source {
                        env: self.env.id,
                        x,
                        y,
                    });
                } else {
                    let side = (2.0 * radius).round() as usize;
                    self.stamp(None, x, y, side, self.clone_mass, self.clone_rules);
                    self.refresh_mass();
                    self.env.mass_baseline = self.env.mass;
                }
            }
            Tool::Emit => {
                let Some((x, y, remove)) = at.filter(|_| pressed) else {
                    return;
                };
                if remove {
                    self.env
                        .emitters
                        .retain(|e| (e.x - x).hypot(e.y - y) > radius.max(4.0));
                } else if let Some(from) = self.source {
                    self.env.emitters.push(Emitter {
                        from,
                        x,
                        y,
                        spread: self.emit_spread,
                        side: (2.0 * radius).round() as usize,
                        every: self.emit_every,
                        mass: self.clone_mass,
                        rules: self.clone_rules,
                        due: 0,
                    });
                } else {
                    self.palette_status = "pick a source first (clone tool, right click)".into();
                }
            }
            Tool::Mutation => {
                let Some((x, y, lower)) = at else { return };
                let rate = self.mutation_rate * (dt * 60.0).min(4.0);
                self.env
                    .sim
                    .paint_mutation(x, y, radius, if lower { -rate } else { rate });
                self.env.overlay = None;
            }
            Tool::Sink => {
                let Some((x, y, lower)) = at else { return };
                let rate = self.sink_rate * (dt * 60.0).min(4.0);
                self.env.sim.paint_sink(
                    x,
                    y,
                    radius,
                    if lower { -rate } else { rate },
                    self.sink_mask,
                );
                self.env.overlay = None;
            }
        }
    }

    fn env_by_id(&self, id: u64) -> Option<&Env> {
        if self.env.id == id {
            Some(&self.env)
        } else {
            self.others.iter().find(|e| e.id == id)
        }
    }

    /// The focused environment for `None`, else `others[i]`.
    fn env_at(&mut self, i: Option<usize>) -> &mut Env {
        match i {
            None => &mut self.env,
            Some(i) => &mut self.others[i],
        }
    }

    /// Stamps a `side`-wide disc from the source into environment `into`
    /// (`None` = focused) at (x, y). Returns whether anything was written.
    fn stamp(
        &mut self,
        into: Option<usize>,
        x: f32,
        y: f32,
        side: usize,
        mass: bool,
        rules: bool,
    ) -> bool {
        let Some(src) = self.source else {
            self.palette_status = "no source: right click with the clone tool to pick one".into();
            return false;
        };
        self.stamp_from(src, into, x, y, side, mass, rules)
    }

    #[allow(clippy::too_many_arguments)]
    fn stamp_from(
        &mut self,
        src: Source,
        into: Option<usize>,
        x: f32,
        y: f32,
        side: usize,
        mass: bool,
        rules: bool,
    ) -> bool {
        let Some(from) = self.env_by_id(src.env) else {
            return false;
        };
        let clip = from.sim.copy_region(src.x, src.y, side.max(1));
        let from_rule = from.sim.rule().clone();
        let same_rule = from_rule == *self.env_at(into).sim.rule();
        let target = self.env_at(into);
        let ok = target.sim.paste_region(&clip, x, y, mass, rules);
        self.palette_status = if !ok {
            "stamp skipped: source and target are different models".into()
        } else if rules && !same_rule {
            "stamped; note the source's global rule (kernels) differs from this one's".into()
        } else {
            String::new()
        };
        ok
    }

    /// Fires the emitters of environment `i` (`None` = focused) that came due
    /// over its last `steps` steps.
    fn tick_emitters(&mut self, i: Option<usize>, steps: u32) {
        if steps == 0 {
            return;
        }
        let mut fire = Vec::new();
        for e in self.env_at(i).emitters.iter_mut() {
            let mut left = steps;
            while left >= e.due {
                left -= e.due;
                e.due = e.every.max(1);
                fire.push((e.from, e.x, e.y, e.spread, e.side, e.mass, e.rules));
            }
            e.due -= left;
        }
        for (from, x, y, spread, side, mass, rules) in fire {
            let (dx, dy) = self.random_in_disc(spread);
            self.stamp_from(from, i, x + dx, y + dy, side, mass, rules);
        }
    }

    fn random_in_disc(&mut self, r: f32) -> (f32, f32) {
        loop {
            let mut next = || {
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 7;
                self.rng ^= self.rng << 17;
                (self.rng >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
            };
            let (x, y) = (next(), next());
            if x * x + y * y <= 1.0 {
                return (x * r, y * r);
            }
        }
    }

    /// Arrows for the painted static field, sampled on a coarse grid.
    fn draw_field(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let field = self
            .env
            .field_view
            .get_or_insert_with(|| self.env.sim.read_field());
        let n = self.env.sim.n as usize;
        let cells = 32usize;
        let step = (n / cells).max(1);
        let scale = rect.width() / n as f32;
        let painter = ui.painter_at(rect);
        let stroke = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(140));
        for cy in 0..cells {
            for cx in 0..cells {
                let (x, y) = (cx * step + step / 2, cy * step + step / 2);
                let [fx, fy] = field[y * n + x];
                let len = fx.hypot(fy);
                if len < 1e-3 {
                    continue;
                }
                let from = rect.min + egui::vec2(x as f32 + 0.5, y as f32 + 0.5) * scale;
                // Arrow length saturates at most of a sample cell.
                let reach = 0.8 * step as f32 * scale * (len / (len + 0.2));
                painter.arrow(from, egui::vec2(fx, fy) / len * reach, stroke);
            }
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (space, dot, r, c, sc, nr, full) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Period),
                i.key_pressed(egui::Key::R),
                i.key_pressed(egui::Key::C),
                i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::N),
                i.key_pressed(egui::Key::F),
            )
        });
        if full {
            self.reseed(Seed::Full, true);
        }
        if sc {
            self.reseed(Seed::Scatter, true);
        }
        if nr {
            self.random_rule();
        }
        if space {
            self.playing = !self.playing;
        }
        if dot {
            self.env.sim.step(1);
        }
        if r {
            self.reseed(Seed::Patch, true);
        }
        if c {
            self.reseed(Seed::Blank, false);
        }
    }
}

impl eframe::App for App {
    // Runs even while the window is hidden or occluded (the watcher requests a
    // repaint), so saves made with an editor in front still reload.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_shader_changes();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.frame += 1;

        self.handle_keys(&ctx);
        if let Some(mut probe) = self.probe.take() {
            probe.drive(self, &ctx, dt);
            self.probe = Some(probe);
        }

        if self.playing {
            let steps = self.env.steps_per_frame;
            self.env.sim.step(steps);
            self.tick_emitters(None, steps);
            for i in 0..self.others.len() {
                let steps = self.others[i].steps_per_frame;
                self.others[i].sim.step(steps);
                self.tick_emitters(Some(i), steps);
            }
            let rate = steps as f64 / dt.max(1e-3) as f64;
            self.steps_per_sec = 0.9 * self.steps_per_sec + 0.1 * rate;
        }
        // Read back every frame while painting so the stroke delta is live,
        // otherwise a few times a second.
        if self.stroke.is_some() || self.frame.is_multiple_of(10) {
            self.refresh_mass();
        }
        self.env.sim.render();
        for e in &mut self.others {
            e.sim.render();
        }

        egui::Panel::left("controls")
            .exact_size(320.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
            });
        egui::Panel::right("palette")
            .exact_size(300.0)
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.palette_panel(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| self.grid_view(ui, dt));
        ctx.request_repaint();
    }
}

/// Scripted session for agent checks; drives the same code paths as the UI.
/// `viewer --probe out.png [steps] [patch|scatter] [wall|torus] [ref|<rule seed>]`
struct Probe {
    out: PathBuf,
    steps: u64,
    seed: Seed,
    border: Border,
    /// `ref`, a vanilla rule seed, or `multi:<rule seed>`.
    rule: Option<String>,
    frame: u32,
    phase_start: u32,
    phase: u8,
    log: Vec<(String, f64)>,
}

impl Probe {
    fn parse(args: &mut impl Iterator<Item = String>) -> Self {
        let out = PathBuf::from(args.next().unwrap_or("probe.png".into()));
        let steps = args.next().and_then(|s| s.parse().ok()).unwrap_or(1000);
        let seed = match args.next().as_deref() {
            Some("scatter") => Seed::Scatter,
            Some("meta") | Some("full") => Seed::Full,
            _ => Seed::Patch,
        };
        let border = match args.next().as_deref() {
            Some("torus") => Border::Torus,
            _ => Border::Wall,
        };
        let rule = args.next();
        Self {
            out,
            steps,
            seed,
            border,
            rule,
            frame: 0,
            phase_start: 0,
            phase: 0,
            log: Vec::new(),
        }
    }

    fn next_phase(&mut self) {
        self.phase += 1;
        self.phase_start = self.frame;
    }

    fn drive(&mut self, app: &mut App, ctx: &egui::Context, dt: f32) {
        self.frame += 1;
        let t = self.frame - self.phase_start;
        match self.phase {
            // Configure, seed, play.
            0 if self.frame >= 3 => {
                match self.rule.as_deref() {
                    Some(r) if r.starts_with("multi:") => {
                        app.env.rule_seed = r[6..].parse::<u64>().unwrap_or(1);
                        app.set_model(Model::Multispecies);
                    }
                    Some(r) if r != "ref" => {
                        app.env.rule_seed = r.parse::<u64>().unwrap_or(1).saturating_sub(1);
                        app.random_rule();
                    }
                    _ => {}
                }
                *app.env.sim.config_mut().border() = self.border;
                app.env.seed = 41;
                app.reseed(self.seed, false);
                self.log.push(("seeded".into(), app.env.mass));
                app.env.steps_per_frame = 16;
                app.playing = true;
                self.next_phase();
            }
            1 if app.env.sim.steps >= self.steps => {
                app.playing = false;
                app.refresh_mass();
                self.log.push(("after_play".into(), app.env.mass));
                self.next_phase();
            }
            // A diagonal stroke in the upper-left.
            2 if t < 20 => {
                let f = t as f32;
                app.paint(
                    Some((60.0 + 4.0 * f, 60.0 + 2.0 * f, false)),
                    dt.max(1.0 / 60.0),
                );
            }
            2 => {
                app.paint(None, dt);
                self.log.push(("after_stroke".into(), app.env.mass));
                self.log.push((
                    "stroke_delta".into(),
                    app.last_stroke_delta.unwrap_or(f64::NAN),
                ));
                self.next_phase();
            }
            // Palette round trip: freeze a disc, fork, add a culture, stamp
            // from the frozen copy, place an emitter, save, load.
            3 => {
                let c = app.env.sim.n as f32 / 2.0;
                app.source = Some(Source {
                    env: app.env.id,
                    x: c,
                    y: c,
                });
                app.brush_radius = 16.0;
                app.freeze_source();
                app.fork_focused();
                app.new_size = 128;
                app.add_culture();
                app.refresh_mass();
                let before = app.env.mass;
                let stamped = app.stamp(None, 80.0, 80.0, 32, true, true);
                app.refresh_mass();
                self.log.push(("stamped".into(), stamped as u8 as f64));
                self.log.push(("stamp_delta".into(), app.env.mass - before));
                app.env.emitters.push(Emitter {
                    from: app.source.unwrap(),
                    x: c,
                    y: 1.5 * c,
                    spread: 20.0,
                    side: 24,
                    every: 16,
                    mass: true,
                    rules: true,
                    due: 0,
                });
                app.others[1].steps_per_frame = 4;
                app.palette_name = "probe".into();
                app.save_palette();
                self.log.push(("cultures".into(), app.others.len() as f64));
                app.load_palette("probe");
                self.log
                    .push(("after_load".into(), app.others.len() as f64));
                self.log.push((
                    "loaded_emitters".into(),
                    app.others.iter().map(|e| e.emitters.len()).sum::<usize>() as f64,
                ));
                app.playing = true;
                self.next_phase();
            }
            4 if t >= 30 => {
                app.playing = false;
                self.next_phase();
            }
            5 if t == 5 => {
                let out = self.out.clone();
                let ctx2 = ctx.clone();
                let mut summary = format!(
                    "{{\"adapter\":{:?},\"shaders\":{:?},\"rule\":{:?},\"steps\":{},\"steps_per_sec\":{:.0}",
                    app.adapter,
                    app.shader_status.clone().unwrap_or_else(|e| e),
                    app.env.rule_label,
                    app.env.sim.steps,
                    app.steps_per_sec,
                );
                for (k, v) in &self.log {
                    summary.push_str(&format!(",\"{k}\":{v}"));
                }
                summary.push('}');
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let saved = image::save_buffer(
                        &out,
                        &rgba,
                        w as u32,
                        h as u32,
                        image::ColorType::Rgba8,
                    );
                    println!("{summary}");
                    if let Err(e) = saved {
                        eprintln!("screenshot save failed: {e}");
                    }
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
            _ => {}
        }
    }
}

fn register(rs: &RenderState, sim: &Sim) -> egui::TextureId {
    rs.renderer.write().register_native_texture(
        &rs.device,
        sim.texture_view(),
        eframe::wgpu::FilterMode::Nearest,
    )
}

/// Wall-clock HH:MM:SS (UTC) without pulling in a date crate.
fn utc_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02} UTC",
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60
    )
}
