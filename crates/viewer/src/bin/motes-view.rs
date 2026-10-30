//! Viewer for motes worlds: composite cells (membrane rings with an inside)
//! moving by their own jets over a coarse food field.
//!
//! motes-view [world.json | --archive <search dir>] [--probe out.png]
//!
//! With --archive, Prev/Next step through the search's best worlds (each
//! re-run live from its saved state). Click a cell to inspect it; tick
//! "follow" to track it. Left drag paints food.

use std::path::{Path, PathBuf};

use eframe::egui;
use motes::{GENE_RANGES, Physics, World};

fn main() -> eframe::Result {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let probe = args
        .iter()
        .position(|a| a == "--probe")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let archive = args
        .iter()
        .position(|a| a == "--archive")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let file = args
        .iter()
        .find(|a| a.ends_with(".json"))
        .map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("motes")
            .with_inner_size([1280.0, 900.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "motes",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(file, archive, probe)))),
    )
}

/// One entry of a search archive: eval index, score, and its saved world.
struct Entry {
    index: u64,
    score: f32,
    path: PathBuf,
}

struct App {
    world: World,
    title: String,
    playing: bool,
    steps_per_frame: u32,
    selected: Option<u64>,
    follow: bool,
    brush: f32,
    entries: Vec<Entry>,
    at: usize,
    field_tex: Option<egui::TextureHandle>,
    probe: Option<(PathBuf, u32)>,
    status: String,
}

fn load_entries(dir: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let text = std::fs::read_to_string(dir.join("archive.json")).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    if let Some(cells) = v["cells"].as_object() {
        for c in cells.values() {
            let index = c[0].as_u64().unwrap_or(0);
            let score = c[1].as_f64().unwrap_or(0.0) as f32;
            let path = dir.join("thumbs").join(format!("{index}.json"));
            if path.exists() {
                out.push(Entry { index, score, path });
            }
        }
    }
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
    out
}

impl App {
    fn new(file: Option<PathBuf>, archive: Option<PathBuf>, probe: Option<PathBuf>) -> Self {
        let entries = archive.as_deref().map(load_entries).unwrap_or_default();
        let mut app = Self {
            world: World::new(Physics::default(), 1, 300, None),
            title: "fresh world, default physics".into(),
            playing: true,
            steps_per_frame: 4,
            selected: None,
            follow: false,
            brush: 0.5,
            entries,
            at: 0,
            field_tex: None,
            probe: probe.map(|p| (p, 0)),
            status: String::new(),
        };
        if let Some(f) = file {
            app.load(&f, f.display().to_string());
        } else if !app.entries.is_empty() {
            app.load_entry(0);
        }
        app
    }

    fn load(&mut self, path: &Path, title: String) {
        match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<World>(&t).map_err(|e| e.to_string()))
        {
            Ok(w) => {
                self.world = w;
                self.title = title;
                self.selected = None;
                self.status.clear();
            }
            Err(e) => self.status = format!("couldn't load {}: {e}", path.display()),
        }
    }

    fn load_entry(&mut self, i: usize) {
        if let Some(e) = self.entries.get(i) {
            let (path, title) = (
                e.path.clone(),
                format!(
                    "archive #{} of {} (eval {}, score {:.2})",
                    i + 1,
                    self.entries.len(),
                    e.index,
                    e.score
                ),
            );
            self.at = i;
            self.load(&path, title);
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("motes");
        ui.label(egui::RichText::new(&self.title).small());
        ui.horizontal(|ui| {
            if ui
                .button(if self.playing { "Pause" } else { "Play" })
                .clicked()
            {
                self.playing = !self.playing;
            }
            if ui.button("Step").clicked() {
                self.world.step();
            }
        });
        ui.add(egui::Slider::new(&mut self.steps_per_frame, 1..=40).text("steps/frame"));
        if !self.entries.is_empty() {
            ui.horizontal(|ui| {
                if ui.button("◀ Prev").clicked() && self.at > 0 {
                    self.load_entry(self.at - 1);
                }
                if ui.button("Next ▶").clicked() && self.at + 1 < self.entries.len() {
                    self.load_entry(self.at + 1);
                }
                if ui.button("Reload").clicked() {
                    self.load_entry(self.at);
                }
            });
        }
        ui.add(egui::Slider::new(&mut self.brush, 0.0..=3.0).text("food brush"));
        ui.separator();
        let w = &self.world;
        ui.monospace(format!(
            "t {:.0}  cells {}\nbirths {}  deaths {}\nenergy {:.0}  grown {:.0}  heat {:.0}",
            w.time,
            w.cells.len(),
            w.ledger.births,
            w.ledger.deaths,
            w.total_energy(),
            w.ledger.grown,
            w.ledger.heat
        ));
        let p = &w.phys;
        ui.label(egui::RichText::new(format!(
            "drag n {:.2} / t {:.2}, collide {:.0}, diffusion {:.2}, patchiness {:.2}, mutation {:.3}",
            p.drag_n, p.drag_t, p.collide_k, p.food_diffusion, p.patchiness, p.mutation
        ))
        .small());
        ui.separator();
        match self
            .selected
            .and_then(|id| self.world.cells.iter().find(|c| c.id == id))
        {
            Some(c) => {
                ui.label(
                    egui::RichText::new(format!(
                        "cell {}  (parent {}, generation {})",
                        c.id, c.parent, c.generation
                    ))
                    .strong(),
                );
                ui.monospace(format!(
                    "energy {:.2}\nage {:.0}  size {:.0}%\narea {:.0} / rest {:.0}\nparticles {}",
                    c.energy,
                    c.age,
                    c.grow * 100.0,
                    c.area(w.phys.size),
                    c.rest_area(),
                    c.pos.len()
                ));
                egui::Grid::new("genes").striped(true).show(ui, |ui| {
                    for (i, (name, _, _)) in GENE_RANGES.iter().enumerate() {
                        ui.label(*name);
                        ui.monospace(format!("{:.2}", c.genome.get(i)));
                        ui.end_row();
                    }
                });
                ui.checkbox(&mut self.follow, "follow");
            }
            None => {
                ui.label("Click a cell to inspect it.");
                self.selected = None;
            }
        }
        if !self.status.is_empty() {
            ui.label(egui::RichText::new(&self.status).color(ui.visuals().error_fg_color));
        }
        ui.separator();
        ui.label(
            egui::RichText::new(
                "Each cell is a ring of particles held by springs and pressure: its inside. \
                 Orange rim = active jet (it pushes the cell the other way). Dots inside are \
                 organelles; red ones bite neighbours. Brighter fill = fuller energy store; \
                 at its threshold the cell buds a mutated daughter.",
            )
            .small(),
        );
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let side = ui.available_width().min(ui.available_height());
        let (resp, painter) =
            ui.allocate_painter(egui::vec2(side, side), egui::Sense::click_and_drag());
        let rect = resp.rect;
        let w = &self.world;
        let size = w.phys.size;
        let g = w.phys.grid;
        let scale = side / size;
        // Field texture.
        let maxcap = w.cap.iter().cloned().fold(1e-6, f32::max);
        let px: Vec<egui::Color32> = w
            .food
            .iter()
            .map(|&f| {
                let t = (f / maxcap).clamp(0.0, 1.0);
                egui::Color32::from_rgb(
                    (10.0 + 56.0 * t) as u8,
                    (18.0 + 76.0 * t) as u8,
                    (20.0 + 15.0 * t) as u8,
                )
            })
            .collect();
        let img = egui::ColorImage {
            size: [g, g],
            pixels: px,
            source_size: egui::vec2(g as f32, g as f32),
        };
        let tex = match &mut self.field_tex {
            Some(t) => {
                t.set(img, egui::TextureOptions::NEAREST);
                t.clone()
            }
            None => {
                let t = ui
                    .ctx()
                    .load_texture("field", img, egui::TextureOptions::NEAREST);
                self.field_tex = Some(t.clone());
                t
            }
        };
        // Camera: whole world, or centred on the followed cell.
        let mut offset = [0.0f32, 0.0];
        if self.follow
            && let Some(c) = self
                .selected
                .and_then(|id| w.cells.iter().find(|c| c.id == id))
        {
            let cen = c.centroid(size);
            offset = [cen[0] - size / 2.0, cen[1] - size / 2.0];
        }
        let uv0 = egui::pos2(offset[0] / size, offset[1] / size);
        let uv = egui::Rect::from_min_max(uv0, uv0 + egui::vec2(1.0, 1.0));
        // Wrapping texture sample isn't available, so draw up to 4 tiles.
        for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let r = egui::Rect::from_min_size(
                rect.min + egui::vec2((dx - uv0.x.fract()) * side, (dy - uv0.y.fract()) * side),
                egui::vec2(side, side),
            );
            painter.with_clip_rect(rect).image(
                tex.id(),
                r,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        let _ = uv;
        let to_screen = |p: [f32; 2]| {
            let x = (p[0] - offset[0]).rem_euclid(size);
            let y = (p[1] - offset[1]).rem_euclid(size);
            rect.min + egui::vec2(x * scale, y * scale)
        };
        let wrapd = |d: f32| d - size * (d / size).round();
        let painter = painter.with_clip_rect(rect);
        for c in &w.cells {
            let m = c.genome.n_mem();
            let base = to_screen(c.pos[0]);
            let pts: Vec<egui::Pos2> = c
                .pos
                .iter()
                .map(|q| {
                    base + egui::vec2(
                        wrapd(q[0] - c.pos[0][0]) * scale,
                        wrapd(q[1] - c.pos[0][1]) * scale,
                    )
                })
                .collect();
            let cen = pts[..m]
                .iter()
                .fold(egui::Vec2::ZERO, |a, p| a + p.to_vec2())
                / m as f32;
            let cen = egui::pos2(cen.x, cen.y);
            let hue = c.genome.get(14);
            let cost = c.pos.len() as f64 * w.phys.body_cost as f64;
            let full = (c.energy / (c.genome.get(12) as f64 * cost)).clamp(0.0, 1.0) as f32;
            let fill = egui::ecolor::Hsva::new(hue, 0.55, 0.3 + 0.45 * full, 0.85);
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(cen, fill.into());
            for p in &pts[..m] {
                mesh.colored_vertex(*p, fill.into());
            }
            for i in 0..m as u32 {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % m as u32);
            }
            painter.add(egui::Shape::mesh(mesh));
            let thrust = c.genome.get(5);
            let jet = c.genome.get(6) * std::f32::consts::TAU;
            let rim: egui::Color32 = egui::ecolor::Hsva::new(hue, 0.35, 0.95, 1.0).into();
            let selected = self.selected == Some(c.id);
            for i in 0..m {
                let ang = std::f32::consts::TAU * i as f32 / m as f32;
                let jw = (ang - jet).cos().max(0.0).powi(4) * (thrust / 8.0);
                let col = if selected {
                    egui::Color32::WHITE
                } else if jw > 0.2 {
                    egui::Color32::from_rgb(255, 190, 80)
                } else {
                    rim
                };
                painter.line_segment(
                    [pts[i], pts[(i + 1) % m]],
                    egui::Stroke::new(if selected { 2.0 } else { 1.0 }, col),
                );
            }
            let bite = c.genome.get(13);
            for p in &pts[m..] {
                let col = if bite > 1.0 {
                    egui::Color32::from_rgb(240, 80, 80)
                } else {
                    egui::ecolor::Hsva::new(hue + 0.5, 0.4, 1.0, 1.0).into()
                };
                painter.circle_filled(*p, (0.6 * scale).max(1.5), col);
            }
        }
        // Click selects the nearest cell; drag paints food.
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let wp = [
                (pos.x - rect.min.x) / scale + offset[0],
                (pos.y - rect.min.y) / scale + offset[1],
            ];
            self.selected = w
                .cells
                .iter()
                .map(|c| {
                    let cen = c.centroid(size);
                    (c.id, wrapd(cen[0] - wp[0]).hypot(wrapd(cen[1] - wp[1])))
                })
                .filter(|(_, d)| *d < 15.0)
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                .map(|(id, _)| id);
        } else if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let wx = ((pos.x - rect.min.x) / scale + offset[0]).rem_euclid(size);
            let wy = ((pos.y - rect.min.y) / scale + offset[1]).rem_euclid(size);
            let fx = (wx / size * g as f32) as usize % g;
            let fy = (wy / size * g as f32) as usize % g;
            let add = self.brush * 0.05;
            let i = fy * g + fx;
            self.world.food[i] += add;
            self.world.ledger.grown += (add * self.world.cell_area()) as f64;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.playing {
            for _ in 0..self.steps_per_frame {
                self.world.step();
            }
        }
        egui::Panel::left("controls")
            .exact_size(300.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| self.draw(ui));
        if let Some((path, frames)) = &mut self.probe {
            *frames += 1;
            if *frames == 120 {
                let out = path.clone();
                let ctx2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let _ = image::save_buffer(
                        &out,
                        &rgba,
                        w as u32,
                        h as u32,
                        image::ColorType::Rgba8,
                    );
                    ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
        ctx.request_repaint();
    }
}
