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
use sim::Sim;

const GRID: u32 = 512;

fn main() -> eframe::Result {
    env_logger::init();
    let mut args = std::env::args().skip(1);
    let probe = match args.next().as_deref() {
        Some("--probe") => Some(PathBuf::from(args.next().unwrap_or("probe.png".into()))),
        Some(other) => {
            eprintln!("usage: viewer [--probe out.png] (got {other:?})");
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
    fn new(cc: &eframe::CreationContext<'_>, probe: Option<PathBuf>) -> Result<Self, String> {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("wgpu renderer not available")?;
        let shader_dir = sim::default_shader_dir();
        let dir = shader_dir.is_dir().then_some(shader_dir);
        let mut sim = Sim::new(rs.device.clone(), rs.queue.clone(), GRID, GRID, dir.clone())?;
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

        sim.seed_random_patch(1, 0.25);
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
            probe: probe.map(Probe::new),
        })
    }

    fn reseed(&mut self, random: bool) {
        if random {
            self.seed += 1;
            self.sim.seed_random_patch(self.seed, 0.25);
        } else {
            self.sim.seed_blank();
        }
        self.refresh_mass();
        self.mass_baseline = self.mass;
        self.last_stroke_delta = None;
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
        ui.heading("flow-lenia · round 0");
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
        ui.add(egui::Slider::new(&mut self.sim.diffusion, 0.0..=0.25).text("diffusion k"));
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

        ui.horizontal(|ui| {
            if ui.button("Random patch").clicked() {
                self.reseed(true);
            }
            if ui.button("Clear").clicked() {
                self.reseed(false);
            }
        });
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
        ui.label(egui::RichText::new("keys: space play · . step · r random · c clear").small());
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
        let (space, dot, r, c) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Period),
                i.key_pressed(egui::Key::R),
                i.key_pressed(egui::Key::C),
            )
        });
        if space {
            self.playing = !self.playing;
        }
        if dot {
            self.sim.step(1);
        }
        if r {
            self.reseed(true);
        }
        if c {
            self.reseed(false);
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
struct Probe {
    out: PathBuf,
    frame: u32,
    log: Vec<(String, f64)>,
}

impl Probe {
    fn new(out: PathBuf) -> Self {
        Self {
            out,
            frame: 0,
            log: Vec::new(),
        }
    }

    fn drive(&mut self, app: &mut App, ctx: &egui::Context, dt: f32) {
        self.frame += 1;
        match self.frame {
            3 => {
                app.seed = 41;
                app.reseed(true);
                self.log.push(("seeded".into(), app.mass));
                app.steps_per_frame = 8;
                app.playing = true;
            }
            33 => {
                app.playing = false;
                app.refresh_mass();
                self.log.push(("after_240_steps".into(), app.mass));
            }
            34..=53 => {
                // A diagonal stroke in the upper-left, away from the seed patch.
                let t = (self.frame - 34) as f32;
                app.paint(
                    Some((80.0 + 4.0 * t, 80.0 + 2.0 * t, false)),
                    dt.max(1.0 / 60.0),
                );
            }
            54 => {
                app.paint(None, dt);
                self.log.push(("after_stroke".into(), app.mass));
                self.log.push((
                    "stroke_delta".into(),
                    app.last_stroke_delta.unwrap_or(f64::NAN),
                ));
            }
            60 => {
                let out = self.out.clone();
                let ctx2 = ctx.clone();
                let mut summary = format!(
                    "{{\"adapter\":{:?},\"shaders\":{:?},\"steps\":{}",
                    app.adapter,
                    app.shader_status.clone().unwrap_or_else(|e| e),
                    app.sim.steps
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
