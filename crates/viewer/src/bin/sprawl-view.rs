//! Live view of a sprawl: machines from seeds, veins from traffic. Simulation time
//! is a fixed 60 ticks a second times the chosen speed, whatever the frame rate.
//!
//! sprawl-view [--probe out.png] [--seed n] [--small] [--garden] [--brain planner|chemotaxis|both|keys]
//!
//! By default it starts on open ground with one constructor cell. With `keys`
//! you steer it: WASD moves, E mines the ore underfoot, Q calls plates and gears
//! to you, G and R craft a gear or a pack, F puts down packs, and the click tools
//! cast spores and labs out of what you carry.

use std::path::PathBuf;

use celltorio::brain::{Brain, Chemotaxis, Colony, Planner};
use celltorio::render::Canvas;
use celltorio::sprawl::colony::LAB_COST;
use celltorio::sprawl::{Craft, KINDS, Orders, TECHS, big_garden, frontier, garden};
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
    let start = if small {
        Start::Small
    } else if args.iter().any(|a| a == "--garden") {
        Start::Garden
    } else {
        Start::Frontier(value("--brain").map_or("planner".into(), |b| b.clone()))
    };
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
        Box::new(move |_cc| Ok(Box::new(App::new(probe, seed, start)))),
    )
}

#[derive(Clone)]
enum Start {
    Small,
    Garden,
    Frontier(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Inspect,
    Seed(usize),
    Lab,
    Cut,
}

struct App {
    c: Colony,
    seed: u64,
    start: Start,
    keys: bool,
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

fn fresh(seed: u64, start: &Start) -> Colony {
    let mut brains: Vec<Option<Box<dyn Brain>>> = vec![];
    let mut s = match start {
        Start::Small => garden(seed),
        Start::Garden => big_garden(seed),
        Start::Frontier(_) => frontier(seed),
    };
    if let Start::Frontier(who) = start {
        let who = who.as_str();
        if who == "planner" || who == "both" {
            s.add_player([100.0, 60.0], "planner");
            brains.push(Some(Box::new(Planner)));
        }
        if who == "chemotaxis" || who == "both" {
            s.add_player([96.0, 64.0], "chemotaxis");
            brains.push(Some(Box::new(Chemotaxis::new(seed as u32 + 7))));
        }
        if who == "keys" {
            s.add_player([100.0, 60.0], "you");
            brains.push(None);
        }
    }
    Colony { s, brains }
}

impl App {
    fn new(probe: Option<PathBuf>, seed: u64, start: Start) -> Self {
        let c = fresh(seed, &start);
        let scale = if matches!(start, Start::Small) {
            12.0
        } else {
            10.0
        };
        let canvas = Canvas::new(c.s.size, scale);
        let bg = Backdrop::new(&canvas);
        let keys = matches!(&start, Start::Frontier(w) if w == "keys");
        Self {
            c,
            seed,
            start,
            keys,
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
        self.c.s.labs.iter().map(|l| l.taken).sum()
    }

    fn step(&mut self) {
        self.c.step();
        if self.c.s.tick.is_multiple_of(60) {
            let n = self.taken();
            self.rates.push((self.c.s.tick, n));
            if self.rates.len() > 60 {
                self.rates.remove(0);
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("Sprawl");
        ui.label(format!("t = {:.0} s", self.c.s.tick as f64 / TPS));
        let rate = match (self.rates.first(), self.rates.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) as f64 / ((b.0 - a.0) as f64 / TPS),
            _ => 0.0,
        };
        ui.label(format!("science: {} packs, {rate:.2}/s", self.taken()));
        ui.label(format!(
            "{} machines, {} seeds, {} items, {} tips",
            self.c.s.orgs.len(),
            self.c.s.seeds.len(),
            self.c.s.motes.len(),
            self.c.s.tips.len()
        ));
        let counts = self.c.s.counts();
        for (k, kind) in KINDS.iter().enumerate() {
            ui.label(format!("  {}: {}", kind.recipe.name, counts[k]));
        }
        ui.separator();
        self.research_panel(ui);
        ui.separator();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.playing, "run");
            for s in [1.0, 8.0, 32.0] {
                ui.selectable_value(&mut self.speed, s, format!("{s}x"));
            }
        });
        if ui.button("restart").clicked() {
            self.c = fresh(self.seed, &self.start);
            self.rates.clear();
        }
        ui.separator();
        ui.label("Change the world");
        for i in 0..self.c.s.labs.len() {
            ui.checkbox(&mut self.c.s.labs[i].open, format!("lab {i} takes science"));
        }
        for i in 0..self.c.s.patches.len() {
            let p = &self.c.s.patches[i];
            if p.amount > 0
                && ui
                    .button(format!("exhaust {:?} patch {i}", p.item))
                    .clicked()
            {
                self.c.s.patches[i].amount = 0;
            }
        }
        ui.separator();
        ui.label("Click on the ground to");
        ui.selectable_value(&mut self.tool, Tool::Inspect, "inspect a machine");
        ui.selectable_value(&mut self.tool, Tool::Cut, "cut veins (drag)");
        let lab_cost: u32 = LAB_COST.iter().map(|(_, n)| *n).sum();
        ui.selectable_value(
            &mut self.tool,
            Tool::Lab,
            format!("open a lab ({lab_cost} parts with a cell)"),
        );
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
            self.c
                .s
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

    fn research_panel(&self, ui: &mut egui::Ui) {
        let s = &self.c.s;
        if !s.research.on {
            return;
        }
        ui.strong("Research");
        ui.label(format!(
            "{}: {}/{} packs",
            TECHS[s.research.at].name,
            s.research.packs,
            s.research.cost()
        ));
        ui.label(TECHS[s.research.at].says);
        for (t, i) in &s.research.log {
            ui.small(format!("{:.0} s  {}", *t as f64 / TPS, TECHS[*i].name));
        }
        let killed: u32 = s.tally.deaths_killed.iter().sum();
        let casts: u32 = s.casts.iter().sum();
        ui.label(format!(
            "lab spores {casts}, killers out {}, killed {killed}",
            s.killers.len()
        ));
        for (i, p) in s.players.iter().enumerate() {
            let held: Vec<String> = ITEMS
                .iter()
                .filter(|it| p.inv[**it as usize] > 0)
                .map(|it| format!("{} {it:?}", p.inv[*it as usize]))
                .collect();
            let brain = self.c.brains[i].as_ref().map_or("keys", |b| b.name());
            ui.label(format!("cell {i} ({brain}): {}", held.join(", ")));
            if let Some(job) = p.craft.front() {
                ui.small(format!("crafting {job:?}"));
            }
        }
    }

    /// Keys steer the cell; asking for items only lasts while Q is held, as the whole
    /// factory turns towards whoever is asking.
    fn keyboard(&mut self, ctx: &egui::Context) {
        if !self.keys || self.c.s.players.is_empty() {
            return;
        }
        let down = |k: egui::Key| ctx.input(|i| i.key_down(k));
        let hit = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
        let (w, a, s, d, e) = (
            down(egui::Key::W),
            down(egui::Key::A),
            down(egui::Key::S),
            down(egui::Key::D),
            down(egui::Key::E),
        );
        let p = self.c.s.players[0].p;
        let dir = [
            d as i32 as f32 - a as i32 as f32,
            s as i32 as f32 - w as i32 as f32,
        ];
        let mut o = Orders {
            go: (dir != [0.0; 2]).then(|| [p[0] + dir[0] * 6.0, p[1] + dir[1] * 6.0]),
            ..Default::default()
        };
        if e {
            o.mine = self
                .c
                .s
                .patches
                .iter()
                .find(|q| q.amount > 0 && (q.pos[0] - p[0]).hypot(q.pos[1] - p[1]) < q.radius)
                .map(|q| q.item);
        }
        if down(egui::Key::Q) {
            for it in [Item::IronPlate, Item::CopperPlate, Item::Gear, Item::Red] {
                o.wants[it as usize] = 10;
            }
        }
        if hit(egui::Key::G) {
            o.craft.push(Craft::Gear);
        }
        if hit(egui::Key::R) {
            o.craft.push(Craft::Science);
        }
        if hit(egui::Key::F) {
            o.drop.push((Item::Red, 10));
        }
        self.c.s.command(0, &o);
    }

    fn cast(&mut self, o: &Orders) {
        self.c.s.command(0, o);
    }

    fn apply(&mut self, world: [f32; 2], clicked: bool) {
        match self.tool {
            Tool::Cut => self.c.s.cut(world, 1.5),
            Tool::Inspect if clicked => self.selected = Some(world),
            Tool::Lab if clicked => {
                if self.keys {
                    let o = Orders {
                        craft: vec![Craft::Lab(world)],
                        ..Default::default()
                    };
                    self.cast(&o);
                } else {
                    self.c.s.lab(world, 30);
                }
            }
            Tool::Seed(k) if clicked => {
                // With a cell of your own, spores come out of its inventory.
                if self.keys {
                    let o = Orders {
                        go: None,
                        craft: vec![Craft::Spore(k, world)],
                        ..Default::default()
                    };
                    self.cast(&o);
                } else {
                    self.c.s.lay_seed(k, world, [0; celltorio::N_ITEMS]);
                }
            }
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.keyboard(&ctx);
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
            draw(&mut self.canvas, &self.bg, &self.c.s);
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
