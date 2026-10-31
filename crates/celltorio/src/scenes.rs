//! Authored scenes: unit scenes that each isolate one phenomenon, with a number
//! worked out by hand from the recipes, and the burner city that combines them.

use crate::*;

pub struct Check {
    pub name: String,
    pub got: f64,
    pub want: f64,
    pub tol: f64,
}

impl Check {
    pub fn new(name: &str, got: f64, want: f64, tol: f64) -> Self {
        Self {
            name: name.into(),
            got,
            want,
            tol,
        }
    }
    pub fn pass(&self) -> bool {
        (self.got - self.want).abs() <= self.tol
    }
}

fn run(w: &mut World, seconds: f64) {
    for _ in 0..(seconds * TPS) as u64 {
        w.step();
    }
    w.balance().expect("ledger");
}

/// Straight 1-lane belt fed by a loader at the tail.
pub fn fill(len: f32, channel: Option<Channel>) -> World {
    let mut w = World::new([len + 4.0, 6.0]);
    let b = w.belt(&[[2.0, 3.0], [2.0 + len, 3.0]]);
    w.belts[b].feed = Some(Item::IronPlate);
    w.belts[b].channel = channel;
    w.freeze();
    w
}

/// What a belt backend does: fill, saturation, release through a blockage,
/// and how a slow feed backs up.
pub struct BeltReport {
    pub head_arrival: f64,
    pub saturated: usize,
    pub max_lateral: f32,
    pub min_gap: f32,
    pub released: u64,
    pub inserter_stall: f64,
    pub inserter_items: usize,
}

pub fn belt_report(channel: Option<Channel>) -> BeltReport {
    let mut w = fill(20.0, channel);
    let mut head_arrival = 0.0;
    let mut max_lateral = 0.0f32;
    for t in 0..(40.0 * TPS) as u64 {
        w.step();
        let b = &w.belts[0];
        if head_arrival == 0.0 && b.items.first().is_some_and(|i| i.s >= b.stop() - 1e-3) {
            head_arrival = t as f64 / TPS;
        }
        for it in &b.items {
            max_lateral = max_lateral.max(it.n.abs());
        }
    }
    let b = &w.belts[0];
    let saturated = b.items.len();
    let mut min_gap = f32::MAX;
    for (i, a) in b.items.iter().enumerate() {
        for c in &b.items[i + 1..(i + 5).min(b.items.len())] {
            min_gap = min_gap.min((a.s - c.s).hypot(a.n - c.n));
        }
    }

    // Release a saturated belt into a sink for 2 s.
    let mut w = fill(30.0, channel);
    let s = w.sink([33.0, 3.0], 1.0);
    w.belts[0].end = Some(Port::Sink(s));
    w.belts[0].blocked = true;
    run(&mut w, 40.0);
    w.belts[0].feed = None;
    w.belts[0].blocked = false;
    run(&mut w, 2.0);
    w.belts[0].blocked = true;
    let released = w.sinks[s].taken;

    // A single inserter feeding a dead-end belt: how long until it's stuck?
    let mut w = World::new([24.0, 6.0]);
    let b = w.belt(&[[2.0, 3.0], [22.0, 3.0]]);
    w.belts[b].channel = channel;
    let c = w.chest([1.0, 3.0], &[(Item::IronPlate, 1)], true);
    let ins = w.inserter(Port::Chest(c), Port::Belt(b, 0.0));
    w.freeze();
    let mut inserter_stall = 0.0;
    let mut moved = 0;
    for t in 0..(200.0 * TPS) as u64 {
        w.step();
        if w.inserters[ins].moved != moved {
            moved = w.inserters[ins].moved;
            inserter_stall = t as f64 / TPS;
        }
    }
    let inserter_items = w.belts[b].items.len();
    BeltReport {
        head_arrival,
        saturated,
        max_lateral,
        min_gap,
        released,
        inserter_stall,
        inserter_items,
    }
}

fn electric_drill(w: &mut World, pos: [f32; 2], patch: usize, drop: Port) -> usize {
    let m = w.machine(Class::Drill, pos, &MINE_IRON, 0.5);
    w.machines[m].patch = Some(patch);
    w.machines[m].drop = Some(drop);
    w.machines[m].electric_w = 90e3;
    w.machines[m].emit_per_min = 10.0;
    m
}

/// U3: drills, a belt, furnaces, chests; the same layout as the rig in real Factorio.
pub fn ratio(drills: usize, furnaces: usize) -> (World, usize) {
    let mut w = World::new([30.0, 12.0]);
    let p = w.patch([3.0, 2.0], 4.0, Item::IronOre, 1_000_000);
    let b = w.belt(&[[0.0, 6.0], [22.0, 6.0]]);
    let s = w.sink([24.0, 10.0], 2.0);
    for i in 0..drills {
        let x = 1.0 + 3.0 * i as f32;
        electric_drill(&mut w, [x, 3.0], p, Port::Belt(b, x));
    }
    for i in 0..furnaces {
        let x = 11.0 + 4.0 * i as f32;
        let f = w.machine(Class::Furnace, [x, 9.0], &IRON_PLATE, 1.0);
        w.inserter(Port::Belt(b, x), Port::Machine(f));
        w.inserter(Port::Machine(f), Port::Sink(s));
    }
    w.freeze();
    (w, s)
}

/// Astra's chain: two furnaces, gears, red science, a sink; fuel and power free.
pub struct Chain {
    pub w: World,
    pub iron: usize,
    pub copper_in: usize,
    pub science: usize,
    pub sink: usize,
}

pub fn chain() -> Chain {
    let mut w = World::new([40.0, 16.0]);
    let iron_ore = w.chest([2.0, 4.0], &[(Item::IronOre, 1)], true);
    let copper_ore = w.chest([2.0, 12.0], &[(Item::CopperOre, 1)], true);
    let iron = w.machine(Class::Furnace, [8.0, 4.0], &IRON_PLATE, 1.0);
    let copper = w.machine(Class::Furnace, [8.0, 12.0], &COPPER_PLATE, 1.0);
    let gear = w.machine(Class::Assembler, [16.0, 4.0], &GEAR, 0.5);
    let science = w.machine(Class::Assembler, [24.0, 8.0], &RED_SCIENCE, 0.5);
    let sink = w.sink([32.0, 8.0], 2.0);
    w.inserter(Port::Chest(iron_ore), Port::Machine(iron));
    let copper_in = w.inserter(Port::Chest(copper_ore), Port::Machine(copper));
    w.inserter(Port::Machine(iron), Port::Machine(gear));
    w.inserter(Port::Machine(gear), Port::Machine(science));
    w.inserter(Port::Machine(copper), Port::Machine(science));
    w.inserter(Port::Machine(science), Port::Sink(sink));
    w.freeze();
    Chain {
        w,
        iron,
        copper_in,
        science,
        sink,
    }
}

fn rate_over(w: &mut World, sink: usize, warm: f64, span: f64) -> f64 {
    run(w, warm);
    let a = w.sinks[sink].taken;
    run(w, span);
    (w.sinks[sink].taken - a) as f64 / span
}

/// All numeric checks on the discrete engine, each with its hand-worked answer.
pub fn checks() -> Vec<Check> {
    let mut out = vec![];
    let r = belt_report(None);
    out.push(Check::new(
        "U1 head reaches end of 20-tile belt, s",
        r.head_arrival,
        19.875 / 1.875,
        0.1,
    ));
    out.push(Check::new(
        "U1 saturated items on 20 tiles, one lane",
        r.saturated as f64,
        80.0,
        0.0,
    ));
    out.push(Check::new(
        "U2 released in 2 s, one lane at 7.5/s",
        r.released as f64,
        15.0,
        1.0,
    ));
    out.push(Check::new(
        "U2b inserter-fed belt stalls after, s",
        r.inserter_stall,
        80.0 * 1.2,
        2.5,
    ));

    let (mut w, s) = ratio(1, 2);
    out.push(Check::new(
        "U3 1 drill, 2 furnaces: plates/s",
        rate_over(&mut w, s, 60.0, 200.0),
        0.5,
        0.015,
    ));
    let util = w.machines[1..3]
        .iter()
        .map(|m| m.working_ticks as f64 / w.tick as f64)
        .sum::<f64>()
        / 2.0;
    out.push(Check::new("U3 mean furnace utilisation", util, 0.8, 0.05));
    let (mut w, s) = ratio(2, 1);
    out.push(Check::new(
        "U3 2 drills, 1 furnace: plates/s",
        rate_over(&mut w, s, 60.0, 200.0),
        0.3125,
        0.01,
    ));
    run(&mut w, 100.0);
    out.push(Check::new(
        "U3 belt backed up, real game holds 83",
        w.belts[0].items.len() as f64,
        83.0,
        6.0,
    ));

    // U4: burner drill with 10 coal into a furnace, no resupply.
    let mut w = World::new([20.0, 8.0]);
    let p = w.patch([3.0, 3.0], 3.0, Item::IronOre, 100_000);
    let f = w.furnace([8.0, 3.0], &IRON_PLATE, 10);
    w.machines[f].burner.as_mut().unwrap().fuel_limit = 10;
    let d = w.burner_drill([3.0, 3.0], p, Port::Machine(f), 10);
    let s = w.sink([14.0, 3.0], 2.0);
    w.inserter(Port::Machine(f), Port::Sink(s));
    w.freeze();
    let mut died = 0.0;
    for t in 0..(400.0 * TPS) as u64 {
        w.step();
        if died == 0.0 && w.machines[d].status == Status::NoFuel {
            died = t as f64 / TPS;
        }
    }
    w.balance().expect("ledger");
    out.push(Check::new(
        "U4 burner drill out of 10 coal at, s",
        died,
        10.0 * 4e6 / 150e3,
        1.0,
    ));
    out.push(Check::new(
        "U4 plates from that coal",
        w.sinks[s].taken as f64,
        10.0 * 4e6 / 150e3 * 0.25,
        2.0,
    ));

    // U5: ore patch of 200 under one electric drill.
    let mut w = World::new([20.0, 8.0]);
    let p = w.patch([3.0, 3.0], 3.0, Item::IronOre, 200);
    let s = w.sink([14.0, 3.0], 2.0);
    let d = electric_drill(&mut w, [3.0, 3.0], p, Port::Sink(s));
    w.freeze();
    let mut gone = 0.0;
    for t in 0..(450.0 * TPS) as u64 {
        w.step();
        if gone == 0.0 && w.machines[d].status == Status::Depleted {
            gone = t as f64 / TPS;
        }
    }
    out.push(Check::new("U5 200 ore depleted at, s", gone, 400.0, 1.0));
    out.push(Check::new(
        "U5 all 200 delivered",
        w.sinks[s].taken as f64,
        200.0,
        0.0,
    ));

    // U6: one gear assembler feeding five science assemblers over a belt.
    let mut w = World::new([40.0, 16.0]);
    let plates = w.chest([2.0, 3.0], &[(Item::IronPlate, 1)], true);
    let cu = w.chest([20.0, 14.0], &[(Item::CopperPlate, 1)], true);
    let gear = w.machine(Class::Assembler, [6.0, 3.0], &GEAR, 0.5);
    w.inserter(Port::Chest(plates), Port::Machine(gear));
    w.inserter(Port::Chest(plates), Port::Machine(gear));
    let b = w.belt(&[[9.0, 6.0], [34.0, 6.0]]);
    w.inserter(Port::Machine(gear), Port::Belt(b, 0.5));
    let sink = w.sink([37.0, 3.0], 2.0);
    let mut sci = vec![];
    for i in 0..5 {
        let x = 11.0 + 4.5 * i as f32;
        let m = w.machine(Class::Assembler, [x, 9.5], &RED_SCIENCE, 0.5);
        w.inserter(Port::Belt(b, x - 9.0), Port::Machine(m));
        w.inserter(Port::Chest(cu), Port::Machine(m));
        w.inserter(Port::Machine(m), Port::Sink(sink));
        sci.push(m);
    }
    w.freeze();
    // Measure after the belt has filled: filling takes every gear it can make.
    run(&mut w, 300.0);
    let (t0, w0) = (w.tick, w.machines[gear].working_ticks);
    out.push(Check::new(
        "U6 packs/s from 5 assemblers",
        rate_over(&mut w, sink, 0.0, 300.0),
        0.5,
        0.015,
    ));
    let util = (w.machines[gear].working_ticks - w0) as f64 / (w.tick - t0) as f64;
    out.push(Check::new("U6 gear assembler utilisation", util, 0.5, 0.05));
    let fired: u64 = sci.iter().map(|m| w.machines[*m].fired).sum();
    out.push(Check::new(
        "U6 reactions fired vs packs delivered",
        fired as f64,
        w.sinks[sink].taken as f64,
        10.0,
    ));

    // Chain: rate limitation, back-pressure, supply interruption.
    let mut c = chain();
    let settle = 60.0;
    let base = rate_over(&mut c.w, c.sink, settle, 1280.0) * 1280.0;
    out.push(Check::new("chain: packs in 1280 s", base, 128.0, 2.0));
    let mut c = chain();
    c.w.machines[c.iron].speed = 0.5;
    let halved = rate_over(&mut c.w, c.sink, settle, 1280.0) * 1280.0;
    out.push(Check::new(
        "chain: iron furnace at half speed",
        halved,
        100.0,
        2.0,
    ));

    let mut c = chain();
    run(&mut c.w, 60.0);
    c.w.sinks[c.sink].open = false;
    run(&mut c.w, 900.0);
    let before = c.w.machines[c.science].fired;
    let stock = c.w.stock().iter().sum::<u32>();
    run(&mut c.w, 120.0);
    out.push(Check::new(
        "chain: sink shut, no more reactions",
        (c.w.machines[c.science].fired - before) as f64,
        0.0,
        0.0,
    ));
    out.push(Check::new(
        "chain: sink shut, stock bounded",
        (c.w.stock().iter().sum::<u32>() - stock) as f64,
        0.0,
        0.0,
    ));
    c.w.sinks[c.sink].open = true;
    out.push(Check::new(
        "chain: reopened, rate recovers",
        rate_over(&mut c.w, c.sink, 30.0, 200.0),
        0.1,
        0.005,
    ));

    let mut c = chain();
    run(&mut c.w, 60.0);
    c.w.inserters[c.copper_in].enabled = false;
    run(&mut c.w, 1200.0);
    let st = c.w.machines[c.science].status;
    out.push(Check::new(
        "chain: copper cut starves science",
        (st == Status::NoInput) as u32 as f64,
        1.0,
        0.0,
    ));
    c.w.inserters[c.copper_in].enabled = true;
    out.push(Check::new(
        "chain: copper back, rate recovers",
        rate_over(&mut c.w, c.sink, 60.0, 200.0),
        0.1,
        0.005,
    ));

    // Power: half the demand gives half the speed, for everything on the network.
    let (mut w, s) = ratio(1, 2);
    w.machines[0].electric_w = 90e3;
    w.supply_w = 45e3;
    out.push(Check::new(
        "low power: drill at half supply, plates/s",
        rate_over(&mut w, s, 60.0, 200.0),
        0.25,
        0.01,
    ));

    // The field: everything emitted is held, absorbed or gone.
    let mut city = burner_city(0.0, 2.0, 5000);
    run(&mut city.w, 240.0);
    let f = &city.w.field;
    out.push(Check::new(
        "field: emission accounted for",
        f.emitted - f.total() - f.absorbed - f.escaped,
        0.0,
        1e-6,
    ));
    out.push(Check::new(
        "city: packs/s at steady state",
        rate_over(&mut city.w, city.p.lab, 0.0, 300.0),
        0.4,
        0.02,
    ));
    out.extend(real_game());
    out
}

/// The same rigs measured in Factorio 2.1.24 (runs/factorio/rigs, one sample per
/// second). Tolerances say how close we are, not how close we'd like to be.
pub fn real_game() -> Vec<Check> {
    let mut out = vec![];
    let packs_at = |c: &mut Chain, t: f64| {
        let left = t - c.w.tick as f64 / TPS;
        run(&mut c.w, left);
        c.w.sinks[c.sink].taken as f64
    };
    let mut c = chain();
    out.push(Check::new(
        "real: chain packs by 60 s",
        packs_at(&mut c, 60.0),
        4.0,
        1.0,
    ));
    out.push(Check::new(
        "real: chain packs by 1340 s",
        packs_at(&mut c, 1340.0),
        132.0,
        2.0,
    ));
    let f = c.w.machines[c.iron].fired as f64 / 1340.0;
    out.push(Check::new(
        "real: iron furnace runs ahead, fills to 100, /s avg",
        f,
        0.28,
        0.02,
    ));

    // Lab shut at 60 s, watched to the end of the run.
    let mut c = chain();
    run(&mut c.w, 60.0);
    c.w.sinks[c.sink].open = false;
    run(&mut c.w, 1200.0);
    out.push(Check::new(
        "real: science fired before stopping",
        c.w.machines[c.science].fired as f64,
        8.0,
        1.0,
    ));
    out.push(Check::new(
        "real: iron furnace stock when blocked",
        c.w.machines[c.iron].output as f64,
        100.0,
        0.0,
    ));
    let total = c.w.machines[c.iron].fired as f64;
    out.push(Check::new(
        "real: iron plates made before blocked",
        total,
        122.0,
        6.0,
    ));

    // Copper cut at 180 s: the furnace's buffered plates carry on.
    let mut c = chain();
    run(&mut c.w, 180.0);
    let inbuf = c.w.machines[1].output;
    c.w.inserters[c.copper_in].enabled = false;
    let mut last = 0.0;
    let mut fired = c.w.machines[c.science].fired;
    for t in 0..(180.0 * TPS) as u64 {
        c.w.step();
        if c.w.machines[c.science].fired != fired {
            fired = c.w.machines[c.science].fired;
            last = t as f64 / TPS;
        }
    }
    out.push(Check::new(
        "real: copper plate stock at the cut",
        inbuf as f64,
        35.0,
        3.0,
    ));
    out.push(Check::new(
        "real: science still firing at +175 s",
        last,
        175.0,
        11.0,
    ));

    let (mut w, s) = ratio(1, 2);
    run(&mut w, 300.0);
    out.push(Check::new(
        "real: 1 drill 2 furnaces, plates by 300 s",
        w.sinks[s].taken as f64,
        143.0,
        4.0,
    ));
    let first = w.inserters[1].moved as f64;
    out.push(Check::new(
        "real: first furnace takes more",
        first,
        91.0,
        4.0,
    ));
    let (mut w, s) = ratio(2, 1);
    run(&mut w, 300.0);
    out.push(Check::new(
        "real: 2 drills 1 furnace, plates by 300 s",
        w.sinks[s].taken as f64,
        91.0,
        3.0,
    ));

    let r = belt_report(None);
    out.push(Check::new(
        "real: 2 s release, one lane",
        r.released as f64,
        15.0,
        1.0,
    ));
    out.push(Check::new(
        "real: inserter-fed belt stuck at, s",
        r.inserter_stall,
        91.0,
        5.0,
    ));
    out.push(Check::new(
        "real: inserter-fed belt holds",
        r.inserter_items as f64,
        79.0,
        1.0,
    ));
    out
}

/// A 100 PU/min point source on grass, reported as chunk totals along a line.
pub fn pollution_profile(cell: f32) -> Vec<(u64, f64, Vec<f64>)> {
    let span = 13.0 * 32.0;
    let mut f = Field::with_cell([span, span], 0.0, cell);
    let mut out = vec![];
    let source = [span / 2.0, span / 2.0];
    for t in 0..=(1800.0 * TPS) as u64 {
        if t % 60 == 0 {
            f.emit(source, 100.0 / 60.0);
        }
        f.step();
        if t % 18000 == 0 && t > 0 {
            let row = (0..13)
                .map(|cx| {
                    let per = (32.0 / cell) as usize;
                    let (x0, y0) = (cx * per, 6 * per);
                    (0..per)
                        .map(|a| (0..per).map(|b| f.v[(y0 + a) * f.w + x0 + b]).sum::<f64>())
                        .sum()
                })
                .collect();
            out.push((t / 60, f.total(), row));
        }
    }
    out
}

/// The burner city: coal feeds every drill and furnace, plates go to gears and
/// science, and a carrier hauls copper to the last assembler. 60x34 tiles, the
/// size of a Factorio title-screen view at zoom 1.
pub struct City {
    pub w: World,
    pub p: CityParts,
}

pub struct CityParts {
    pub lab: usize,
    pub coal_drills: Vec<usize>,
    pub iron_drills: Vec<usize>,
    pub copper_belt: usize,
    pub carrier: usize,
    pub science: Vec<usize>,
}

pub fn burner_city(ox: f32, oy: f32, ore: u32) -> City {
    let mut w = World::new([60.0 + ox, 34.0 + oy]);
    let p = add_city(&mut w, ox, oy, ore);
    w.freeze();
    City { w, p }
}

pub fn add_city(w: &mut World, ox: f32, oy: f32, ore: u32) -> CityParts {
    let p = |x: f32, y: f32| [x + ox, y + oy];
    let coal_patch = w.patch(p(6.5, 17.0), 6.0, Item::Coal, ore);
    let iron_patch = w.patch(p(21.0, 21.0), 11.0, Item::IronOre, ore);
    let copper_patch = w.patch(p(16.0, 13.0), 7.0, Item::CopperOre, ore);

    let coal = w.belt(&[p(2.0, 17.0), p(33.0, 17.0)]);
    let s = |x: f32| x - 2.0;

    let mut coal_drills = vec![];
    for (x, y) in [(5.0, 15.0), (9.0, 15.0), (7.0, 19.0)] {
        let d = w.burner_drill(p(x, y), coal_patch, Port::Belt(coal, s(x)), 1);
        coal_drills.push(d);
        w.inserter(Port::Belt(coal, s(x) + 1.0), Port::Machine(d));
    }

    let iron_belt = w.belt(&[p(10.0, 23.0), p(39.0, 23.0)]);
    let mut iron_drills = vec![];
    for x0 in [12.0, 17.0, 22.0, 27.0] {
        let f = w.furnace(p(x0 + 2.2, 20.0), &IRON_PLATE, 1);
        let d = w.burner_drill(p(x0, 20.0), iron_patch, Port::Machine(f), 1);
        iron_drills.push(d);
        w.inserter(Port::Belt(coal, s(x0)), Port::Machine(d));
        w.inserter(Port::Belt(coal, s(x0 + 2.2)), Port::Machine(f));
        w.inserter(Port::Machine(f), Port::Belt(iron_belt, x0 + 2.2 - 10.0));
    }

    let copper_belt = w.belt(&[p(10.0, 10.0), p(53.5, 10.0)]);
    for x0 in [12.0, 17.0] {
        let f = w.furnace(p(x0 + 2.2, 14.0), &COPPER_PLATE, 1);
        let d = w.burner_drill(p(x0, 14.0), copper_patch, Port::Machine(f), 1);
        w.inserter(Port::Belt(coal, s(x0)), Port::Machine(d));
        w.inserter(Port::Belt(coal, s(x0 + 2.2)), Port::Machine(f));
        w.inserter(Port::Machine(f), Port::Belt(copper_belt, x0 + 2.2 - 10.0));
    }

    // Gears: two plate inserters, since one (0.83/s) can't quite feed 0.8/s plus slack.
    let gear = w.machine(Class::Assembler, p(37.0, 19.5), &GEAR, 0.5);
    w.inserter(Port::Belt(iron_belt, 26.0), Port::Machine(gear));
    w.inserter(Port::Belt(iron_belt, 28.5), Port::Machine(gear));
    let gear_belt = w.belt(&[p(39.5, 17.0), p(59.5, 17.0)]);
    w.inserter(Port::Machine(gear), Port::Belt(gear_belt, 0.5));

    let sci_belt = w.belt(&[p(42.0, 21.0), p(55.0, 21.0)]);
    let lab = w.sink(p(57.5, 21.0), 3.0);
    w.belts[sci_belt].end = Some(Port::Sink(lab));

    let mut science = vec![];
    for x in [42.5, 47.0, 51.5, 56.0] {
        let m = w.machine(Class::Assembler, p(x, 13.5), &RED_SCIENCE, 0.5);
        science.push(m);
        w.inserter(Port::Belt(gear_belt, x - 39.5), Port::Machine(m));
        if x < 55.0 {
            w.inserter(Port::Belt(copper_belt, x - 10.0), Port::Machine(m));
        }
        // A long inserter, reaching over the gear belt: faster, about 1.2 items/s.
        let out = (x - 42.0).clamp(0.5, 12.5);
        let i = w.inserter(Port::Machine(m), Port::Belt(sci_belt, out));
        w.inserters[i].half = 25;
    }

    // The carrier hauls copper from a depot to the last assembler, which has no belt.
    let depot = w.chest(p(32.0, 6.5), &[], false);
    w.chests[depot].limit = 12;
    w.inserter(Port::Belt(copper_belt, 22.0), Port::Chest(depot));
    let last = *science.last().unwrap();
    let carrier = w.carrier(Port::Chest(depot), Port::Machine(last), 240, 2);

    CityParts {
        lab,
        coal_drills,
        iron_drills,
        copper_belt,
        carrier,
        science,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discrete_engine_meets_every_worked_number() {
        let bad: Vec<String> = checks()
            .iter()
            .filter(|c| !c.pass())
            .map(|c| format!("{}: got {}, want {} +- {}", c.name, c.got, c.want, c.tol))
            .collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn stiff_narrow_channel_matches_the_rigid_belt() {
        let hard = Channel {
            width: 0.0,
            stiffness: 1.0,
            drag: 1.0,
            lane: 1.0,
        };
        let (a, b) = (belt_report(None), belt_report(Some(hard)));
        assert_eq!(a.saturated, b.saturated);
        assert_eq!(a.released, b.released);
        assert!((a.head_arrival - b.head_arrival).abs() < 0.1);
        assert!((a.inserter_stall - b.inserter_stall).abs() < 2.0);
    }

    #[test]
    fn runs_are_deterministic() {
        let go = || {
            let mut c = burner_city(0.0, 2.0, 5000);
            run(&mut c.w, 200.0);
            (
                c.w.ledger.created,
                c.w.ledger.consumed,
                c.w.field.total().to_bits(),
            )
        };
        assert_eq!(go(), go());
    }
}
