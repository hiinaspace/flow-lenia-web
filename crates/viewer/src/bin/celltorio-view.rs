//! Live view of the celltorio burner city. Simulation time is a fixed 60 ticks a
//! second times the chosen speed, whatever the frame rate. Buttons change the
//! world; clicks show what a machine holds.
//!
//! celltorio-view [--probe out.png]

use std::path::PathBuf;

use celltorio::render::{Canvas, Style, draw};
use celltorio::scenes::{City, burner_city};
use celltorio::soft::Soft;
use celltorio::{Act, ITEMS, TPS};
use eframe::egui;

fn main() -> eframe::Result {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let probe = args
        .iter()
        .position(|a| a == "--probe")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("celltorio")
            .with_inner_size([1320.0, 640.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "celltorio",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(probe)))),
    )
}

struct App {
    city: City,
    soft: Soft,
    canvas: Canvas,
    style: Style,
    speed: f64,
    playing: bool,
    owed: f64,
    texture: Option<egui::TextureHandle>,
    selected: Option<usize>,
    rates: Vec<(u64, u64)>,
    lab_open: bool,
    coal_on: bool,
    carrier_on: bool,
    iron_full: bool,
    probe: Option<PathBuf>,
}

fn fresh() -> (City, Soft) {
    let city = burner_city(0.0, 2.0, 200_000);
    let soft = Soft::new(&city.w);
    (city, soft)
}

impl App {
    fn new(probe: Option<PathBuf>) -> Self {
        let (city, soft) = fresh();
        Self {
            city,
            soft,
            canvas: Canvas::new([60.0, 36.0], 16.0),
            style: Style::Organism,
            speed: 1.0,
            playing: true,
            owed: 0.0,
            texture: None,
            selected: None,
            rates: vec![],
            lab_open: true,
            coal_on: true,
            carrier_on: true,
            iron_full: true,
            probe,
        }
    }

    fn step(&mut self) {
        self.city.w.step();
        self.soft.step(&self.city.w);
        let (t, n) = (self.city.w.tick, self.city.w.sinks[self.city.p.lab].taken);
        if t.is_multiple_of(60) {
            self.rates.push((t, n));
            if self.rates.len() > 60 {
                self.rates.remove(0);
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let w = &self.city.w;
        ui.heading("Burner city");
        ui.label(format!("t = {:.0} s", w.tick as f64 / TPS));
        let rate = match (self.rates.first(), self.rates.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) as f64 / ((b.0 - a.0) as f64 / TPS),
            _ => 0.0,
        };
        ui.label(format!(
            "science: {} packs, {rate:.2}/s",
            w.sinks[self.city.p.lab].taken
        ));
        ui.label(format!(
            "pollution: {:.0} held, {:.0} absorbed",
            w.field.total(),
            w.field.absorbed
        ));
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.style, Style::Organism, "organism");
            ui.selectable_value(&mut self.style, Style::Machine, "machine");
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.playing, "run");
            for s in [0.25, 1.0, 4.0, 16.0] {
                ui.selectable_value(&mut self.speed, s, format!("{s}x"));
            }
        });
        if ui.button("restart").clicked() {
            (self.city, self.soft) = fresh();
            self.rates.clear();
            (self.lab_open, self.coal_on, self.carrier_on, self.iron_full) =
                (true, true, true, true);
        }
        ui.separator();
        ui.label("Change the world");
        if ui
            .checkbox(&mut self.lab_open, "lab takes science")
            .changed()
        {
            self.city.w.apply(Act::Sink(self.city.p.lab, self.lab_open));
        }
        if ui.checkbox(&mut self.coal_on, "coal drills on").changed() {
            for d in self.city.p.coal_drills.clone() {
                self.city.w.apply(Act::Enable(d, self.coal_on));
            }
        }
        if ui.checkbox(&mut self.carrier_on, "carrier moves").changed() {
            self.city
                .w
                .apply(Act::Carrier(self.city.p.carrier, self.carrier_on));
        }
        if ui.checkbox(&mut self.iron_full, "iron drills on").changed() {
            for d in self.city.p.iron_drills.clone() {
                self.city.w.apply(Act::Enable(d, self.iron_full));
            }
        }
        ui.separator();
        match self.selected {
            Some(i) => {
                let m = &self.city.w.machines[i];
                ui.strong(m.recipe.name);
                ui.label(format!("{:?}, {} made", m.status, m.fired));
                ui.label(format!("progress {:.0}%", m.fraction() * 100.0));
                for it in ITEMS {
                    if m.input[it as usize] > 0 {
                        ui.label(format!("in: {} {it:?}", m.input[it as usize]));
                    }
                }
                ui.label(format!("out: {} {:?}", m.output, m.recipe.output.0));
                if let Some(b) = &m.burner {
                    ui.label(format!("fuel: {} coal, {:.1} MJ", b.fuel, b.energy / 1e6));
                }
            }
            None => {
                ui.label("Click a machine to see what it holds.");
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.playing {
            self.owed += ctx.input(|i| i.stable_dt).min(0.1) as f64 * TPS * self.speed;
            while self.owed >= 1.0 {
                self.step();
                self.owed -= 1.0;
            }
        }
        egui::Panel::left("controls")
            .exact_size(250.0)
            .show(ui, |ui| self.controls(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            draw(&mut self.canvas, &self.city.w, &self.soft, self.style);
            let rgb = self.canvas.rgb8();
            let img = egui::ColorImage::from_rgb([self.canvas.w, self.canvas.h], &rgb);
            let tex = self.texture.get_or_insert_with(|| {
                ctx.load_texture("city", img.clone(), egui::TextureOptions::LINEAR)
            });
            tex.set(img, egui::TextureOptions::LINEAR);
            let avail = ui.available_size();
            let scale = (avail.x / self.canvas.w as f32).min(avail.y / self.canvas.h as f32);
            let size = egui::vec2(self.canvas.w as f32 * scale, self.canvas.h as f32 * scale);
            let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
            ui.painter().image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if resp.clicked()
                && let Some(p) = resp.interact_pointer_pos()
            {
                let world = [
                    (p.x - rect.min.x) / scale / 16.0,
                    (p.y - rect.min.y) / scale / 16.0,
                ];
                self.selected = self.city.w.machines.iter().position(|m| {
                    (m.pos[0] - world[0]).abs() < m.size / 2.0
                        && (m.pos[1] - world[1]).abs() < m.size / 2.0
                });
            }
        });
        if let Some(path) = self.probe.take() {
            let img = image::RgbImage::from_raw(
                self.canvas.w as u32,
                self.canvas.h as u32,
                self.canvas.rgb8(),
            )
            .unwrap();
            img.save(path).unwrap();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}
