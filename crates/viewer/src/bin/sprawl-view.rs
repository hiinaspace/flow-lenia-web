//! Live view of a sprawl: machines from seeds, veins from traffic. Simulation time
//! is a fixed 60 ticks a second times the chosen speed, whatever the frame rate.
//!
//! sprawl-view [--probe out.png] [--seed n] [--small]

use std::path::PathBuf;

use celltorio::render::Canvas;
use celltorio::sprawl::{KINDS, Sprawl, big_garden, garden};
use celltorio::sprawl_draw::{Backdrop, draw};
use celltorio::{ITEMS, Item, TPS};
use eframe::egui;

fn main() -> eframe::Result {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let probe = value("--probe").map(PathBuf::from);
    let seed = value("--seed").map_or(1, |s| s.parse().unwrap());
    let small = args.iter().any(|a| a == "--small");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("sprawl")
            .with_inner_size([1500.0, 860.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "sprawl",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(probe, seed, small)))),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Inspect,
    Seed(usize),
    Lab,
    Cut,
}

struct App {
    s: Sprawl,
    seed: u64,
    small: bool,
    canvas: Canvas,
    bg: Backdrop,
    scale: f32,
    speed: f64,
    playing: bool,
    owed: f64,
    texture: Option<egui::TextureHandle>,
    tool: Tool,
    selected: Option<[f32; 2]>,
    rates: Vec<(u64, u64)>,
    probe: Option<PathBuf>,
}

fn fresh(seed: u64, small: bool) -> Sprawl {
    if small {
        garden(seed)
    } else {
        big_garden(seed)
    }
}

impl App {
    fn new(probe: Option<PathBuf>, seed: u64, small: bool) -> Self {
        let s = fresh(seed, small);
        let scale = if small { 12.0 } else { 7.0 };
        let canvas = Canvas::new(s.size, scale);
        let bg = Backdrop::new(&canvas);
        Self {
            s,
            seed,
            small,
            canvas,
            bg,
            scale,
            speed: 8.0,
            playing: true,
            owed: 0.0,
            texture: None,
            tool: Tool::Inspect,
            selected: None,
            rates: vec![],
            probe,
        }
    }

    fn taken(&self) -> u64 {
        self.s.labs.iter().map(|l| l.taken).sum()
    }

    fn step(&mut self) {
        self.s.step();
        if self.s.tick.is_multiple_of(60) {
            let n = self.taken();
            self.rates.push((self.s.tick, n));
            if self.rates.len() > 60 {
                self.rates.remove(0);
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("Sprawl");
        ui.label(format!("t = {:.0} s", self.s.tick as f64 / TPS));
        let rate = match (self.rates.first(), self.rates.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) as f64 / ((b.0 - a.0) as f64 / TPS),
            _ => 0.0,
        };
        ui.label(format!("science: {} packs, {rate:.2}/s", self.taken()));
        ui.label(format!(
            "{} machines, {} seeds, {} items, {} tips",
            self.s.orgs.len(),
            self.s.seeds.len(),
            self.s.motes.len(),
            self.s.tips.len()
        ));
        let counts = self.s.counts();
        for (k, kind) in KINDS.iter().enumerate() {
            ui.label(format!("  {}: {}", kind.recipe.name, counts[k]));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.playing, "run");
            for s in [1.0, 8.0, 32.0] {
                ui.selectable_value(&mut self.speed, s, format!("{s}x"));
            }
        });
        if ui.button("restart").clicked() {
            self.s = fresh(self.seed, self.small);
            self.rates.clear();
        }
        ui.separator();
        ui.label("Change the world");
        for i in 0..self.s.labs.len() {
            ui.checkbox(&mut self.s.labs[i].open, format!("lab {i} takes science"));
        }
        for i in 0..self.s.patches.len() {
            let p = &self.s.patches[i];
            if p.amount > 0
                && ui
                    .button(format!("exhaust {:?} patch {i}", p.item))
                    .clicked()
            {
                self.s.patches[i].amount = 0;
            }
        }
        ui.separator();
        ui.label("Click on the ground to");
        ui.selectable_value(&mut self.tool, Tool::Inspect, "inspect a machine");
        ui.selectable_value(&mut self.tool, Tool::Cut, "cut veins (drag)");
        ui.selectable_value(&mut self.tool, Tool::Lab, "open a lab");
        for (k, kind) in KINDS.iter().enumerate() {
            ui.selectable_value(
                &mut self.tool,
                Tool::Seed(k),
                format!("drop a {} seed", kind.recipe.name),
            );
        }
        ui.separator();
        let at = self.selected;
        let found = at.and_then(|p| {
            self.s
                .orgs
                .iter()
                .find(|o| (o.pos[0] - p[0]).hypot(o.pos[1] - p[1]) < o.k().size / 2.0 + 0.5)
        });
        match found {
            Some(o) => {
                ui.strong(o.k().recipe.name);
                ui.label(format!(
                    "{:?}, {} made, age {} s",
                    o.status,
                    o.fired,
                    o.age / 60
                ));
                ui.label(format!(
                    "clog {} s, starve {} s",
                    o.clog / 60,
                    o.starve / 60
                ));
                for it in ITEMS {
                    let (a, l) = (o.input[it as usize], o.larder[it as usize]);
                    if a + l > 0 {
                        ui.label(format!("{it:?}: {a} in, {l} saved"));
                    }
                }
                ui.label(format!("out: {} {:?}", o.output, o.k().recipe.output.0));
                if o.burns_fuel() {
                    ui.label(format!(
                        "fuel: {} {:?}, {:.1} MJ",
                        o.fuel,
                        Item::Coal,
                        o.energy / 1e6
                    ));
                }
            }
            None => {
                ui.label("Nothing selected.");
            }
        }
    }

    fn apply(&mut self, world: [f32; 2], clicked: bool) {
        match self.tool {
            Tool::Cut => self.s.cut(world, 1.5),
            Tool::Inspect if clicked => self.selected = Some(world),
            Tool::Lab if clicked => {
                self.s.lab(world, 30);
            }
            Tool::Seed(k) if clicked => {
                self.s.lay_seed(k, world, [0; celltorio::N_ITEMS]);
            }
            _ => {}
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
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui))
            });
        egui::CentralPanel::default().show(ui, |ui| {
            draw(&mut self.canvas, &self.bg, &self.s);
            let rgb = self.canvas.rgb8();
            let img = egui::ColorImage::from_rgb([self.canvas.w, self.canvas.h], &rgb);
            let tex = self.texture.get_or_insert_with(|| {
                ctx.load_texture("sprawl", img.clone(), egui::TextureOptions::LINEAR)
            });
            tex.set(img, egui::TextureOptions::LINEAR);
            let avail = ui.available_size();
            let scale = (avail.x / self.canvas.w as f32).min(avail.y / self.canvas.h as f32);
            let size = egui::vec2(self.canvas.w as f32 * scale, self.canvas.h as f32 * scale);
            let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            ui.painter().image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if (resp.clicked() || resp.dragged())
                && let Some(p) = resp.interact_pointer_pos()
            {
                let world = [
                    (p.x - rect.min.x) / scale / self.scale,
                    (p.y - rect.min.y) / scale / self.scale,
                ];
                self.apply(world, resp.clicked());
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
