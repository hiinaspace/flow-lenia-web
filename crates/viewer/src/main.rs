//! Interactive viewer: steps the sim, paints with the mouse, shows total mass,
//! and hot-reloads the WGSL in `crates/sim/shaders` on save.
//!
//! `viewer --probe out.png` runs a scripted session (seed, play, synthetic brush
//! stroke), saves a window screenshot, prints a JSON summary and exits.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use eframe::egui;
use notify::Watcher;
use sim::{Border, Rule, Sim, Transport};

const GRID: u32 = 512;

fn main() -> eframe::Result {
    env_logger::init();
    let mut args = std::env::args().skip(1);
    let probe = match args.next().as_deref() {
        Some("--probe") => Some(Probe::parse(args)),
        Some(other) => {
            eprintln!(
                "usage: viewer [--probe out.png [steps] [patch|scatter] [wall|torus] [ref|<rule seed>]] (got {other:?})"
            );
            std::process::exit(2);
        }
        None => None,
    };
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
        Box::new(|cc| Ok(Box::new(App::new(cc, probe)?))),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    Blank,
    /// One centred random square.
    Patch,
    /// Several random squares at random positions.
    Scatter,
}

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
    seed: u64,
    seed_kind: Seed,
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
    fn new(cc: &eframe::CreationContext<'_>, probe: Option<Probe>) -> Result<Self, String> {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("wgpu renderer not available")?;
        let shader_dir = sim::default_shader_dir();
        let dir = shader_dir.is_dir().then_some(shader_dir);
        let mut sim = Sim::new(
            rs.device.clone(),
            rs.queue.clone(),
            GRID,
            dir.clone(),
            Rule::reference_s1111(),
            Transport::default(),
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
            seed: 1,
            seed_kind: Seed::Patch,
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
        }
        self.refresh_mass();
        self.mass_baseline = self.mass;
        self.last_stroke_delta = None;
    }

    /// Installs a rule and restarts from the current seed, so rules compare on
    /// the same initial condition.
    fn set_rule(&mut self, rule: Rule, label: String) {
        self.sim.set_rule(rule);
        self.rule_label = label;
        self.reseed(self.seed_kind, false);
    }

    fn random_rule(&mut self) {
        self.rule_seed += 1;
        let rule = Rule::random(self.rule_seed, 10);
        self.set_rule(rule, format!("random #{}", self.rule_seed));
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
        ui.heading("flow-lenia · M1");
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

        ui.label("Brush: left drag adds, right drag erases");
        ui.add(egui::Slider::new(&mut self.brush_radius, 1.0..=64.0).text("radius"));
        ui.add(
            egui::Slider::new(&mut self.brush_amount, 0.001..=1.0)
                .logarithmic(true)
                .text("strength"),
        );
        ui.separator();

        ui.label(format!(
            "Rule: {}  (R {:.1}, k {})",
            self.rule_label,
            self.sim.rule().big_r,
            self.sim.rule().k()
        ));
        ui.horizontal(|ui| {
            if ui.button("Reference").clicked() {
                self.set_rule(Rule::reference_s1111(), "reference s1111".into());
            }
            if ui.button("Random rule").clicked() {
                self.random_rule();
            }
        });
        let mut border = self.sim.transport.border;
        ui.horizontal(|ui| {
            ui.radio_value(&mut border, Border::Wall, "wall");
            ui.radio_value(&mut border, Border::Torus, "torus");
        });
        self.sim.transport.border = border;
        ui.add(egui::Slider::new(&mut self.sim.transport.dt, 0.02..=0.5).text("dt"));
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Patch").clicked() {
                self.reseed(Seed::Patch, true);
            }
            if ui.button("Scatter").clicked() {
                self.reseed(Seed::Scatter, true);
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
                "keys: space play · . step · r new patch · s scatter · n random rule · c clear",
            )
            .small(),
        );
    }

    fn grid_view(&mut self, ui: &mut egui::Ui, dt: f32) {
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
                (uv.x * GRID as f32, uv.y * GRID as f32, secondary)
            });
        if self.probe.is_none() {
            self.paint(at, dt);
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (space, dot, r, c, sc, nr) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Period),
                i.key_pressed(egui::Key::R),
                i.key_pressed(egui::Key::C),
                i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::N),
            )
        });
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
            .exact_size(300.0)
            .show(ui, |ui| self.controls(ui));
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
    rule: Option<u64>,
    frame: u32,
    phase_start: u32,
    phase: u8,
    log: Vec<(String, f64)>,
}

impl Probe {
    fn parse(mut args: impl Iterator<Item = String>) -> Self {
        let out = PathBuf::from(args.next().unwrap_or("probe.png".into()));
        let steps = args.next().and_then(|s| s.parse().ok()).unwrap_or(1000);
        let seed = match args.next().as_deref() {
            Some("scatter") => Seed::Scatter,
            _ => Seed::Patch,
        };
        let border = match args.next().as_deref() {
            Some("torus") => Border::Torus,
            _ => Border::Wall,
        };
        let rule = args.next().and_then(|s| s.parse().ok());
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
                app.sim.transport.border = self.border;
                if let Some(n) = self.rule {
                    app.rule_seed = n - 1;
                    app.random_rule();
                }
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
