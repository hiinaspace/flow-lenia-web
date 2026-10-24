//! Interactive viewer: steps the sim, paints with the mouse, shows total mass,
//! and hot-reloads the WGSL in `crates/sim/shaders` on save.
//!
//! `viewer --size 1024` picks the grid side (power of two, default 512).
//! `viewer --probe out.png ...` runs a scripted session (seed, play, synthetic
//! brush stroke), saves a window screenshot, prints a JSON summary and exits.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use eframe::egui;
use notify::Watcher;
use sim::{Border, Clip, Config, Mixing, Mutation, Push, PushMode, RenderMode, Rule, Sim};

fn main() -> eframe::Result {
    env_logger::init();
    let mut args = std::env::args().skip(1).peekable();
    let mut grid = 512;
    let mut probe = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--size" => grid = args.next().and_then(|v| v.parse().ok()).unwrap_or(512),
            "--probe" => {
                probe = Some(Probe::parse(&mut args));
            }
            other => {
                eprintln!(
                    "usage: viewer [--size N] [--probe out.png [steps] [patch|scatter|meta] \
                     [wall|torus] [ref|<rule seed>|multi:<rule seed>]] (got {other:?})"
                );
                std::process::exit(2);
            }
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("flow-lenia")
            .with_inner_size([1120.0, 820.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "flow-lenia",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, grid, probe)?))),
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
    /// Right click copies a region into the current slot, left click stamps it.
    Clone,
}

const CLONE_SLOTS: usize = 6;

/// Mass bookkeeping for one brush stroke (pointer down to pointer up).
struct Stroke {
    mass_before: f64,
}

struct App {
    sim: Sim,
    tex: egui::TextureId,
    adapter: String,
    playing: bool,
    steps_per_frame: u32,
    brush_radius: f32,
    brush_amount: f32,
    tool: Tool,
    push_strength: f32,
    flow_strength: f32,
    /// Pointer position last frame while held, for drag direction.
    last_at: Option<(f32, f32)>,
    clips: [Option<Clip>; CLONE_SLOTS],
    clip_slot: usize,
    clone_mass: bool,
    clone_rules: bool,
    show_field: bool,
    /// Painted field readback for the overlay; `None` when stale.
    field_view: Option<Vec<[f32; 2]>>,
    model: Model,
    seed: u64,
    seed_kind: Seed,
    /// Rule-weight blocks per side for multispecies seeds.
    p_blocks: u32,
    /// Patch side as a fraction of the grid (reference example: 40/128).
    patch_frac: f32,
    scatter_count: u32,
    scatter_size: u32,
    rule_label: String,
    rule_seed: u64,
    mass: f64,
    /// Mass at the last seed or reset; drift is measured against it.
    mass_baseline: f64,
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
        let tex = rs.renderer.write().register_native_texture(
            &rs.device,
            sim.texture_view(),
            eframe::wgpu::FilterMode::Nearest,
        );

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
            sim,
            tex,
            playing: false,
            steps_per_frame: 1,
            brush_radius: 12.0,
            brush_amount: 0.05,
            tool: Tool::Mass,
            push_strength: 0.5,
            flow_strength: 0.05,
            last_at: None,
            clips: Default::default(),
            clip_slot: 0,
            clone_mass: true,
            clone_rules: true,
            show_field: true,
            field_view: None,
            model: Model::Vanilla,
            seed: 1,
            seed_kind: Seed::Patch,
            p_blocks: 8,
            patch_frac: 0.31,
            scatter_count: 8,
            scatter_size: 40,
            rule_label: "reference s1111".into(),
            rule_seed: 0,
            mass,
            mass_baseline: mass,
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
        self.seed_kind = kind;
        if fresh {
            self.seed += 1;
        }
        match kind {
            Seed::Blank => self.sim.seed_blank(),
            Seed::Patch => self.sim.seed_random_patch(self.seed, self.patch_frac),
            Seed::Scatter => {
                self.sim
                    .seed_scatter(self.seed, self.scatter_count, self.scatter_size)
            }
            Seed::Full => self.sim.seed_full(self.seed),
        }
        // Multispecies: every seed starts with a block grid of random rule
        // weights, so different regions begin as different species.
        if self.sim.config().embed && kind != Seed::Blank {
            self.sim.seed_p_blocks(self.seed, self.p_blocks);
        } else {
            self.sim.reset_p();
        }
        self.refresh_mass();
        self.mass_baseline = self.mass;
        self.last_stroke_delta = None;
    }

    /// Installs a rule and restarts from the current seed, so rules compare on
    /// the same initial condition.
    fn set_rule(&mut self, rule: Rule, label: String) {
        // The sim may reallocate its buffers, painted field included.
        self.field_view = None;
        let cfg = self.sim.config().clone();
        if let Err(e) = self.sim.set_model(rule, cfg) {
            self.shader_status = Err(e);
            return;
        }
        self.rule_label = label;
        self.reseed(self.seed_kind, false);
    }

    fn random_rule(&mut self) {
        self.rule_seed += 1;
        let k = self.sim.config().k();
        let rule = Rule::random(self.rule_seed, k);
        self.set_rule(rule, format!("random #{}", self.rule_seed));
    }

    /// Switches between the vanilla and multispecies models, with each one's
    /// reference defaults (wiring, transport constants, seed, colouring).
    fn set_model(&mut self, model: Model) {
        // The sim may reallocate its buffers, painted field included.
        self.field_view = None;
        self.model = model;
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
                self.rule_seed = self.rule_seed.max(1);
                (
                    Config::multispecies(&Config::large_map_matrix()),
                    Rule::random(self.rule_seed, 15),
                    format!("random #{}", self.rule_seed),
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
        if let Err(e) = self.sim.set_model(rule, cfg) {
            self.shader_status = Err(e);
            return;
        }
        self.sim.mutation = mutation;
        self.sim.render_mode = mode;
        self.rule_label = label;
        self.reseed(seed, false);
    }

    fn refresh_mass(&mut self) {
        self.mass = self.sim.total_mass();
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
            self.shader_status = match self.sim.reload_shaders() {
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
                        mass_before: self.mass,
                    });
                }
                // Amount is per 1/60 s so stroke strength doesn't depend on frame rate.
                let amount = self.brush_amount * (dt * 60.0).min(4.0);
                self.sim.brush(
                    x,
                    y,
                    self.brush_radius,
                    if erase { -amount } else { amount },
                );
            }
            None => {
                if let Some(s) = self.stroke.take() {
                    self.refresh_mass();
                    self.last_stroke_delta = Some(self.mass - s.mass_before);
                    // Painting is an intentional change: re-base drift on the new total.
                    self.mass_baseline = self.mass;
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
                self.sim.step(1);
            }
        });
        ui.add(egui::Slider::new(&mut self.steps_per_frame, 1..=64).text("steps/frame"));
        ui.add(
            egui::Slider::new(&mut self.sim.color_scale, 0.1..=20.0)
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
        });
        ui.label(match self.tool {
            Tool::Mass => "left drag adds mass, right drag erases",
            Tool::Push => "hold left to attract, right to repel",
            Tool::Smudge => "drag to push mass along with the pointer",
            Tool::Flow => "left drag paints a static current along the stroke, right fades it",
            Tool::Clone => "right click copies a disc into the slot, left click stamps it",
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
            Tool::Clone => {
                ui.horizontal(|ui| {
                    ui.label("slot");
                    for i in 0..CLONE_SLOTS {
                        let label = if self.clips[i].is_some() {
                            format!("{}*", i + 1)
                        } else {
                            format!("{}", i + 1)
                        };
                        ui.selectable_value(&mut self.clip_slot, i, label);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("stamp");
                    ui.checkbox(&mut self.clone_mass, "mass");
                    if self.model == Model::Multispecies {
                        ui.checkbox(&mut self.clone_rules, "rules (P)");
                    }
                });
            }
        }
        ui.separator();

        ui.label("Forces");
        let forces = &mut self.sim.forces;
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
                egui::Slider::new(&mut self.sim.forces.field_gain, 0.0..=4.0).text("field gain"),
            );
            if ui.button("Clear field").clicked() {
                self.sim.clear_field();
                self.field_view = None;
            }
        });
        ui.checkbox(&mut self.show_field, "show painted field");
        ui.separator();

        let mut model = self.model;
        ui.horizontal(|ui| {
            ui.radio_value(&mut model, Model::Vanilla, "vanilla (1 ch)");
            ui.radio_value(&mut model, Model::Multispecies, "multispecies (3 ch)");
        });
        if model != self.model {
            self.set_model(model);
        }
        ui.label(format!(
            "Rule: {}  (R {:.1}, k {})",
            self.rule_label,
            self.sim.rule().big_r,
            self.sim.rule().k()
        ));
        ui.horizontal(|ui| {
            if self.model == Model::Vanilla && ui.button("Reference").clicked() {
                self.set_rule(Rule::reference_s1111(), "reference s1111".into());
            }
            if ui.button("Random rule").clicked() {
                self.random_rule();
            }
        });
        let mut cfg = self.sim.config_mut();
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
        if self.model == Model::Multispecies {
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
            ui.add(egui::Slider::new(&mut self.sim.mutation.p, 0.0..=0.5).text("mutation p/step"));
            ui.add(egui::Slider::new(&mut self.sim.mutation.size, 2..=64).text("mutation size"));
            ui.add(
                egui::Slider::new(&mut self.sim.mutation.gradient, -1.0..=1.0)
                    .text("mutation gradient"),
            )
            .on_hover_text("+1: calm centre, mutations at the rim; -1: the reverse");
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("show");
            ui.radio_value(&mut self.sim.render_mode, RenderMode::Mass, "mass");
            ui.radio_value(&mut self.sim.render_mode, RenderMode::Channels, "rgb")
                .on_hover_text("channels straight to R, G, B (the reference's colouring)");
            ui.radio_value(&mut self.sim.render_mode, RenderMode::Oklab, "channels")
                .on_hover_text("channels mixed in Oklab by mass; lightness is total mass");
            if self.model == Model::Multispecies {
                ui.radio_value(&mut self.sim.render_mode, RenderMode::SpeciesPca, "species")
                    .on_hover_text(
                        "colour from P's top three principal axes; lightness is total mass",
                    );
                ui.radio_value(&mut self.sim.render_mode, RenderMode::Species, "hue")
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
                self.reseed(self.seed_kind, false);
            }
        });
        ui.add(egui::Slider::new(&mut self.patch_frac, 0.05..=0.8).text("patch size"));
        ui.add(egui::Slider::new(&mut self.scatter_count, 1..=40).text("scatter count"));
        ui.add(egui::Slider::new(&mut self.scatter_size, 8..=128).text("scatter size"));
        if self.model == Model::Multispecies {
            ui.add(egui::Slider::new(&mut self.p_blocks, 1..=32).text("species blocks/side"));
        }
        ui.label(format!("seed {}", self.seed));
        ui.separator();

        ui.label(
            egui::RichText::new(format!("mass {:.4}", self.mass))
                .monospace()
                .size(18.0),
        );
        let drift = if self.mass_baseline != 0.0 {
            (self.mass - self.mass_baseline) / self.mass_baseline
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
            self.sim.steps, self.steps_per_sec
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
        let n = self.sim.n;
        let side = ui.available_width().min(ui.available_height());
        let size = egui::vec2(side, side);
        let img = egui::Image::new(egui::load::SizedTexture::new(self.tex, size))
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
        if self.show_field && (self.tool == Tool::Flow || self.sim.forces.field_gain > 0.0) {
            self.draw_field(ui, resp.rect);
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
        self.sim.push = None;
        match self.tool {
            Tool::Mass => self.paint(at, dt),
            Tool::Push => {
                self.sim.push = at.map(|(x, y, repel)| Push {
                    x,
                    y,
                    radius,
                    strength: if repel { -1.0 } else { 1.0 } * self.push_strength,
                    mode: PushMode::Point,
                    drag: [0.0; 2],
                });
            }
            Tool::Smudge => {
                self.sim.push = at.map(|(x, y, _)| Push {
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
                    self.sim.paint_field(x, y, radius, -rate.min(1.0), [0.0; 2]);
                } else if len > 0.0 {
                    self.sim
                        .paint_field(x, y, radius, rate, [drag[0] / len, drag[1] / len]);
                } else {
                    return;
                }
                self.field_view = None;
            }
            Tool::Clone => {
                let Some((x, y, copy)) = at.filter(|_| pressed) else {
                    return;
                };
                let side = (2.0 * radius).round() as usize;
                if copy {
                    self.clips[self.clip_slot] = Some(self.sim.copy_region(x, y, side));
                } else if let Some(clip) = &self.clips[self.clip_slot] {
                    let rules = self.clone_rules && self.model == Model::Multispecies;
                    self.sim.paste_region(clip, x, y, self.clone_mass, rules);
                    self.refresh_mass();
                    self.mass_baseline = self.mass;
                }
            }
        }
    }

    /// Arrows for the painted static field, sampled on a coarse grid.
    fn draw_field(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let field = self.field_view.get_or_insert_with(|| self.sim.read_field());
        let n = self.sim.n as usize;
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
            self.sim.step(1);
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
            self.sim.step(self.steps_per_frame);
            let rate = self.steps_per_frame as f64 / dt.max(1e-3) as f64;
            self.steps_per_sec = 0.9 * self.steps_per_sec + 0.1 * rate;
        }
        // Read back every frame while painting so the stroke delta is live,
        // otherwise a few times a second.
        if self.stroke.is_some() || self.frame.is_multiple_of(10) {
            self.refresh_mass();
        }
        self.sim.render();

        egui::Panel::left("controls")
            .exact_size(320.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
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
                        app.rule_seed = r[6..].parse::<u64>().unwrap_or(1);
                        app.set_model(Model::Multispecies);
                    }
                    Some(r) if r != "ref" => {
                        app.rule_seed = r.parse::<u64>().unwrap_or(1).saturating_sub(1);
                        app.random_rule();
                    }
                    _ => {}
                }
                *app.sim.config_mut().border() = self.border;
                app.seed = 41;
                app.reseed(self.seed, false);
                self.log.push(("seeded".into(), app.mass));
                app.steps_per_frame = 16;
                app.playing = true;
                self.next_phase();
            }
            1 if app.sim.steps >= self.steps => {
                app.playing = false;
                app.refresh_mass();
                self.log.push(("after_play".into(), app.mass));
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
                self.log.push(("after_stroke".into(), app.mass));
                self.log.push((
                    "stroke_delta".into(),
                    app.last_stroke_delta.unwrap_or(f64::NAN),
                ));
                self.next_phase();
            }
            3 if t == 5 => {
                let out = self.out.clone();
                let ctx2 = ctx.clone();
                let mut summary = format!(
                    "{{\"adapter\":{:?},\"shaders\":{:?},\"rule\":{:?},\"steps\":{},\"steps_per_sec\":{:.0}",
                    app.adapter,
                    app.shader_status.clone().unwrap_or_else(|e| e),
                    app.rule_label,
                    app.sim.steps,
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
