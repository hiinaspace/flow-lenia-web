//! Celltorio greybox: hand-authored early-Factorio logistics, off-grid and
//! deterministic, with no reproduction or randomness.
//!
//! Every item is owned by exactly one inventory, belt, hand or carrier, and the
//! ledger checks that against what was mined, crafted, burned and sunk. Numbers
//! come from Factorio 2.1 base data. Bodies and colour live in `soft` and
//! `render`, which read the world and can't change it.

pub mod brain;
pub mod brain_belts;
pub mod render;
pub mod scenes;
pub mod soft;
pub mod sprawl;
pub mod sprawl_draw;
pub mod tune;

pub const TPS: f64 = 60.0;
pub const N_ITEMS: usize = 8;
/// Belt speed in tiles per tick, and the gap between item centres on one lane.
pub const BELT_SPEED: f32 = 0.03125;
pub const GAP: f32 = 0.25;
const COAL_J: f64 = 4e6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    IronOre,
    CopperOre,
    Coal,
    IronPlate,
    CopperPlate,
    Gear,
    Red,
    Slag,
}

pub const ITEMS: [Item; N_ITEMS] = [
    Item::IronOre,
    Item::CopperOre,
    Item::Coal,
    Item::IronPlate,
    Item::CopperPlate,
    Item::Gear,
    Item::Red,
    Item::Slag,
];

pub type Stock = [u32; N_ITEMS];

pub struct Recipe {
    pub name: &'static str,
    pub seconds: f64,
    pub inputs: &'static [(Item, u32)],
    pub output: (Item, u32),
}

pub const MINE_IRON: Recipe = Recipe {
    name: "mine iron",
    seconds: 1.0,
    inputs: &[],
    output: (Item::IronOre, 1),
};
pub const MINE_COPPER: Recipe = Recipe {
    name: "mine copper",
    seconds: 1.0,
    inputs: &[],
    output: (Item::CopperOre, 1),
};
pub const MINE_COAL: Recipe = Recipe {
    name: "mine coal",
    seconds: 1.0,
    inputs: &[],
    output: (Item::Coal, 1),
};
pub const IRON_PLATE: Recipe = Recipe {
    name: "iron plate",
    seconds: 3.2,
    inputs: &[(Item::IronOre, 1)],
    output: (Item::IronPlate, 1),
};
pub const COPPER_PLATE: Recipe = Recipe {
    name: "copper plate",
    seconds: 3.2,
    inputs: &[(Item::CopperOre, 1)],
    output: (Item::CopperPlate, 1),
};
pub const GEAR: Recipe = Recipe {
    name: "gear",
    seconds: 0.5,
    inputs: &[(Item::IronPlate, 2)],
    output: (Item::Gear, 1),
};
pub const RED_SCIENCE: Recipe = Recipe {
    name: "red science",
    seconds: 5.0,
    inputs: &[(Item::CopperPlate, 1), (Item::Gear, 1)],
    output: (Item::Red, 1),
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Working,
    NoInput,
    OutputFull,
    NoFuel,
    Disabled,
    Depleted,
}

#[derive(Clone, Debug)]
pub struct Burner {
    pub watts: f64,
    pub energy: f64,
    pub fuel: u32,
    pub fuel_limit: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Class {
    Drill,
    Furnace,
    Assembler,
}

pub struct Machine {
    pub class: Class,
    pub pos: [f32; 2],
    pub size: f32,
    pub recipe: &'static Recipe,
    pub speed: f64,
    pub input: Stock,
    pub output: u32,
    /// Recipe ticks done on the current batch, at speed 1.
    pub progress: f64,
    pub running: bool,
    pub burner: Option<Burner>,
    pub electric_w: f64,
    pub emit_per_min: f64,
    pub patch: Option<usize>,
    /// Where a drill drops its output directly.
    pub drop: Option<Port>,
    pub enabled: bool,
    pub status: Status,
    pub fired: u64,
    pub last_fired: u64,
    pub working_ticks: u64,
}

impl Machine {
    fn input_limit(&self, item: Item) -> u32 {
        self.recipe
            .inputs
            .iter()
            .find(|(i, _)| *i == item)
            .map_or(0, |(_, n)| 2 * n)
    }
    /// Measured in the real game (runs/factorio/rigs): a blocked furnace keeps
    /// going to a full stack, while assemblers stop within a few items.
    fn output_limit(&self) -> u32 {
        match self.class {
            Class::Furnace => 100,
            Class::Assembler if self.recipe.seconds < 1.0 => 3,
            Class::Assembler => 4,
            Class::Drill => self.recipe.output.1,
        }
    }
    fn fuel_wanted(&self) -> bool {
        self.burner.as_ref().is_some_and(|b| b.fuel < b.fuel_limit)
    }
    pub fn fraction(&self) -> f32 {
        (self.progress / (self.recipe.seconds * TPS)) as f32
    }
}

pub struct Patch {
    pub pos: [f32; 2],
    pub radius: f32,
    pub item: Item,
    pub amount: u32,
    pub start: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct BeltItem {
    pub item: Item,
    pub s: f32,
    pub n: f32,
    pub v: f32,
    prev: f32,
}

/// A belt whose items are 2D discs in a prescribed flow. Softness is real here:
/// discs overlap, lag, and slide sideways, so this can fail to hold its count.
#[derive(Clone, Copy, Debug)]
pub struct Channel {
    /// Free lateral room in tiles, from the lane centre to each side times two.
    pub width: f32,
    /// Fraction of an overlap the rear disc gives up per tick.
    pub stiffness: f32,
    /// Fraction of the flow velocity difference closed per tick.
    pub drag: f32,
    /// Lateral pull to the centreline, per tick.
    pub lane: f32,
}

pub struct Belt {
    pub path: Vec<[f32; 2]>,
    pub len: f32,
    /// Sorted head first.
    pub items: Vec<BeltItem>,
    pub next: Option<usize>,
    pub end: Option<Port>,
    pub blocked: bool,
    /// A loader at the tail: an infinite source.
    pub feed: Option<Item>,
    pub channel: Option<Channel>,
    drops: u32,
}

impl Belt {
    pub fn stop(&self) -> f32 {
        self.len - GAP / 2.0
    }
    pub fn at(&self, s: f32, n: f32) -> [f32; 2] {
        let mut left = s.max(0.0);
        for w in self.path.windows(2) {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if left <= l {
                let t = left / l;
                return [
                    w[0][0] + d[0] * t - n * d[1] / l,
                    w[0][1] + d[1] * t + n * d[0] / l,
                ];
            }
            left -= l;
        }
        *self.path.last().unwrap()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Port {
    Machine(usize),
    Chest(usize),
    Belt(usize, f32),
    Sink(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Swing {
    Idle,
    Out(u32),
    Wait,
    Back(u32),
}

pub struct Inserter {
    pub from: Port,
    pub to: Port,
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub half: u32,
    pub swing: Swing,
    pub held: Option<Item>,
    pub filter: Option<Item>,
    pub enabled: bool,
    pub moved: u64,
}

impl Inserter {
    /// Hand position from 0 at the pickup to 1 at the drop.
    pub fn reach(&self) -> f32 {
        match self.swing {
            Swing::Idle => 0.0,
            Swing::Wait => 1.0,
            Swing::Out(t) => 1.0 - t as f32 / self.half as f32,
            Swing::Back(t) => t as f32 / self.half as f32,
        }
    }
}

pub struct Chest {
    pub pos: [f32; 2],
    pub stock: Stock,
    pub infinite: bool,
    pub limit: u32,
}

pub struct Sink {
    pub pos: [f32; 2],
    pub size: f32,
    pub open: bool,
    pub taken: u64,
    pub last_taken: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Trip {
    Load(u32),
    Go(u32),
    Unload(u32),
    Back(u32),
}

/// An authored motile organism with real pickups and deliveries. Its controller
/// is plain shuttling, but items only arrive when it does.
pub struct Carrier {
    pub from: Port,
    pub to: Port,
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub cap: usize,
    pub travel: u32,
    pub held: Vec<Item>,
    pub trip: Trip,
    pub enabled: bool,
    pub delivered: u64,
}

impl Carrier {
    pub fn pos(&self) -> [f32; 2] {
        let f = match self.trip {
            Trip::Load(_) => 0.0,
            Trip::Unload(_) => 1.0,
            Trip::Go(t) => 1.0 - t as f32 / self.travel as f32,
            Trip::Back(t) => t as f32 / self.travel as f32,
        };
        let f = f * f * (3.0 - 2.0 * f);
        [
            self.a[0] + (self.b[0] - self.a[0]) * f,
            self.a[1] + (self.b[1] - self.a[1]) * f,
        ]
    }
}

/// Pollution on 2-tile cells. Factorio's chunk rule is 2% per second to each
/// neighbour above 15 units, so D = 0.02 * 32^2 = 20.48 tiles^2/s; at 60 Hz and
/// dx = 2 that's a stable r = 0.085. Edges are open, as the world goes on.
pub struct Field {
    pub cell: f32,
    pub w: usize,
    pub h: usize,
    pub margin: f32,
    pub v: Vec<f64>,
    scratch: Vec<f64>,
    pub emitted: f64,
    pub absorbed: f64,
    pub escaped: f64,
}

pub const CELL: f32 = 2.0;
/// Grass absorption, PU per second per tile.
const GRASS_ABSORB: f64 = 0.000018;

impl Field {
    pub fn new(size: [f32; 2], margin: f32) -> Self {
        Self::with_cell(size, margin, CELL)
    }
    pub fn with_cell(size: [f32; 2], margin: f32, cell: f32) -> Self {
        let w = ((size[0] + 2.0 * margin) / cell).ceil() as usize;
        let h = ((size[1] + 2.0 * margin) / cell).ceil() as usize;
        Self {
            cell,
            w,
            h,
            margin,
            v: vec![0.0; w * h],
            scratch: vec![0.0; w * h],
            emitted: 0.0,
            absorbed: 0.0,
            escaped: 0.0,
        }
    }
    fn index(&self, p: [f32; 2]) -> Option<usize> {
        let x = ((p[0] + self.margin) / self.cell).floor();
        let y = ((p[1] + self.margin) / self.cell).floor();
        (x >= 0.0 && y >= 0.0 && (x as usize) < self.w && (y as usize) < self.h)
            .then(|| y as usize * self.w + x as usize)
    }
    pub fn sample(&self, p: [f32; 2]) -> f64 {
        let x = ((p[0] + self.margin) / self.cell - 0.5).clamp(0.0, self.w as f32 - 1.001);
        let y = ((p[1] + self.margin) / self.cell - 0.5).clamp(0.0, self.h as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = ((x - ix as f32) as f64, (y - iy as f32) as f64);
        let g = |a: usize, b: usize| self.v[b * self.w + a];
        (g(ix, iy) * (1.0 - fx) + g(ix + 1, iy) * fx) * (1.0 - fy)
            + (g(ix, iy + 1) * (1.0 - fx) + g(ix + 1, iy + 1) * fx) * fy
    }
    pub fn total(&self) -> f64 {
        self.v.iter().sum()
    }
    pub fn emit(&mut self, p: [f32; 2], amount: f64) {
        self.emitted += amount;
        match self.index(p) {
            Some(i) => self.v[i] += amount,
            None => self.escaped += amount,
        }
    }
    pub fn step(&mut self) {
        let (w, h) = (self.w, self.h);
        let area = self.cell as f64 * self.cell as f64;
        let (rate, floor, absorb) = (
            20.48 / TPS / area,
            15.0 * area / (32.0 * 32.0),
            GRASS_ABSORB * area / TPS,
        );
        self.scratch.copy_from_slice(&self.v);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let v = self.v[i];
                if v <= 0.0 {
                    continue;
                }
                let gone = v.min(absorb);
                self.scratch[i] -= gone;
                self.absorbed += gone;
                if v <= floor {
                    continue;
                }
                // Only the excess over the floor moves: matches the game's chunk profile.
                let give = (v - gone - floor).max(0.0) * rate;
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    self.scratch[i] -= give;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        self.scratch[ny as usize * w + nx as usize] += give;
                    } else {
                        self.escaped += give;
                    }
                }
            }
        }
        std::mem::swap(&mut self.v, &mut self.scratch);
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Act {
    Block(usize, bool),
    Sink(usize, bool),
    Enable(usize, bool),
    Supply(f64),
    Speed(usize, f64),
    Carrier(usize, bool),
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Ledger {
    pub initial: Stock,
    pub created: Stock,
    pub consumed: Stock,
}

pub struct World {
    pub size: [f32; 2],
    pub tick: u64,
    pub machines: Vec<Machine>,
    pub patches: Vec<Patch>,
    pub belts: Vec<Belt>,
    pub inserters: Vec<Inserter>,
    pub chests: Vec<Chest>,
    pub sinks: Vec<Sink>,
    pub carriers: Vec<Carrier>,
    pub field: Field,
    pub events: Vec<(u64, Act)>,
    pub supply_w: f64,
    pub satisfaction: f64,
    pub ledger: Ledger,
    order: Vec<usize>,
}

impl World {
    pub fn new(size: [f32; 2]) -> Self {
        Self {
            size,
            tick: 0,
            machines: vec![],
            patches: vec![],
            belts: vec![],
            inserters: vec![],
            chests: vec![],
            sinks: vec![],
            carriers: vec![],
            field: Field::new(size, 32.0),
            events: vec![],
            supply_w: 1e12,
            satisfaction: 1.0,
            ledger: Ledger::default(),
            order: vec![],
        }
    }

    pub fn patch(&mut self, pos: [f32; 2], radius: f32, item: Item, amount: u32) -> usize {
        self.patches.push(Patch {
            pos,
            radius,
            item,
            amount,
            start: amount,
        });
        self.patches.len() - 1
    }

    pub fn machine(
        &mut self,
        class: Class,
        pos: [f32; 2],
        recipe: &'static Recipe,
        speed: f64,
    ) -> usize {
        let size = match class {
            Class::Drill | Class::Furnace => 2.0,
            Class::Assembler => 3.0,
        };
        let emit_per_min = match class {
            Class::Drill => 10.0,
            Class::Furnace => 2.0,
            Class::Assembler => 4.0,
        };
        self.machines.push(Machine {
            class,
            pos,
            size,
            recipe,
            speed,
            input: [0; N_ITEMS],
            output: 0,
            progress: 0.0,
            running: false,
            burner: None,
            electric_w: 0.0,
            emit_per_min,
            patch: None,
            drop: None,
            enabled: true,
            status: Status::NoInput,
            fired: 0,
            last_fired: 0,
            working_ticks: 0,
        });
        self.machines.len() - 1
    }

    /// A burner drill: 0.25 mining speed, 150 kW, 12 PU/min.
    pub fn burner_drill(&mut self, pos: [f32; 2], patch: usize, drop: Port, fuel: u32) -> usize {
        let recipe = match self.patches[patch].item {
            Item::IronOre => &MINE_IRON,
            Item::CopperOre => &MINE_COPPER,
            _ => &MINE_COAL,
        };
        let m = self.machine(Class::Drill, pos, recipe, 0.25);
        let d = &mut self.machines[m];
        d.patch = Some(patch);
        d.drop = Some(drop);
        d.emit_per_min = 12.0;
        d.burner = Some(Burner {
            watts: 150e3,
            energy: 0.0,
            fuel,
            fuel_limit: 2,
        });
        m
    }

    /// A stone furnace: speed 1, 90 kW, 2 PU/min.
    pub fn furnace(&mut self, pos: [f32; 2], recipe: &'static Recipe, fuel: u32) -> usize {
        let m = self.machine(Class::Furnace, pos, recipe, 1.0);
        self.machines[m].burner = Some(Burner {
            watts: 90e3,
            energy: 0.0,
            fuel,
            fuel_limit: 2,
        });
        m
    }

    pub fn belt(&mut self, path: &[[f32; 2]]) -> usize {
        let len = path
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        self.belts.push(Belt {
            path: path.to_vec(),
            len,
            items: vec![],
            next: None,
            end: None,
            blocked: false,
            feed: None,
            channel: None,
            drops: 0,
        });
        self.order.clear();
        self.belts.len() - 1
    }

    pub fn chest(&mut self, pos: [f32; 2], stock: &[(Item, u32)], infinite: bool) -> usize {
        let mut s = [0; N_ITEMS];
        for (i, n) in stock {
            s[*i as usize] = *n;
        }
        self.chests.push(Chest {
            pos,
            stock: s,
            infinite,
            limit: 48,
        });
        self.chests.len() - 1
    }

    pub fn sink(&mut self, pos: [f32; 2], size: f32) -> usize {
        self.sinks.push(Sink {
            pos,
            size,
            open: true,
            taken: 0,
            last_taken: 0,
        });
        self.sinks.len() - 1
    }

    pub fn port_pos(&self, p: Port) -> [f32; 2] {
        match p {
            Port::Machine(i) => self.machines[i].pos,
            Port::Chest(i) => self.chests[i].pos,
            Port::Sink(i) => self.sinks[i].pos,
            Port::Belt(i, s) => self.belts[i].at(s, 0.0),
        }
    }

    /// An inserter: 72-tick round trip, 0.83 items/s, picks what the target wants.
    pub fn inserter(&mut self, from: Port, to: Port) -> usize {
        let (a, b) = (self.port_pos(from), self.port_pos(to));
        self.inserters.push(Inserter {
            from,
            to,
            a,
            b,
            half: 36,
            swing: Swing::Idle,
            held: None,
            filter: None,
            enabled: true,
            moved: 0,
        });
        self.inserters.len() - 1
    }

    pub fn carrier(&mut self, from: Port, to: Port, travel: u32, cap: usize) -> usize {
        let (a, b) = (self.port_pos(from), self.port_pos(to));
        self.carriers.push(Carrier {
            from,
            to,
            a,
            b,
            cap,
            travel,
            held: vec![],
            trip: Trip::Load(0),
            enabled: true,
            delivered: 0,
        });
        self.carriers.len() - 1
    }

    /// Jam a belt solid, head at its end, for scale tests.
    pub fn pack(&mut self, b: usize, item: Item) {
        let belt = &mut self.belts[b];
        let mut s = belt.stop();
        while s >= 0.0 {
            belt.items.push(BeltItem {
                item,
                s,
                n: 0.0,
                v: 0.0,
                prev: s,
            });
            s -= GAP;
        }
    }

    pub fn stock(&self) -> Stock {
        let mut s = [0u32; N_ITEMS];
        for m in &self.machines {
            for (a, b) in s.iter_mut().zip(m.input.iter()) {
                *a += b;
            }
            s[m.recipe.output.0 as usize] += m.output;
            if let Some(b) = &m.burner {
                s[Item::Coal as usize] += b.fuel;
            }
        }
        for b in &self.belts {
            for it in &b.items {
                s[it.item as usize] += 1;
            }
        }
        for i in &self.inserters {
            if let Some(it) = i.held {
                s[it as usize] += 1;
            }
        }
        for c in &self.carriers {
            for it in &c.held {
                s[*it as usize] += 1;
            }
        }
        for c in self.chests.iter().filter(|c| !c.infinite) {
            for (a, b) in s.iter_mut().zip(c.stock.iter()) {
                *a += b;
            }
        }
        s
    }

    /// Call after building, before the first step.
    pub fn freeze(&mut self) {
        self.ledger.initial = self.stock();
        self.schedule();
    }

    /// Every item accounted for: stock = initial + created - consumed.
    pub fn balance(&self) -> Result<(), String> {
        let s = self.stock();
        for (i, item) in ITEMS.iter().enumerate() {
            let want = self.ledger.initial[i] as i64 + self.ledger.created[i] as i64
                - self.ledger.consumed[i] as i64;
            if want != s[i] as i64 {
                return Err(format!("{item:?}: stock {} but ledger says {want}", s[i]));
            }
        }
        Ok(())
    }

    fn schedule(&mut self) {
        // Downstream belts move first, so a compressed queue crosses a joint
        // without opening a gap.
        let n = self.belts.len();
        let mut depth = vec![0usize; n];
        for (i, d) in depth.iter_mut().enumerate() {
            let mut b = self.belts[i].next;
            while let Some(j) = b {
                *d += 1;
                assert!(*d <= n, "belt cycle");
                b = self.belts[j].next;
            }
        }
        self.order = (0..n).collect();
        self.order.sort_by_key(|&i| depth[i]);
    }

    fn wants(&self, to: Port, item: Item) -> bool {
        match to {
            Port::Machine(m) => {
                // A machine with full output takes no more ingredients, as in the game.
                let m = &self.machines[m];
                (m.output < m.output_limit() && m.input[item as usize] < m.input_limit(item))
                    || (item == Item::Coal && m.fuel_wanted())
            }
            Port::Chest(c) => {
                let c = &self.chests[c];
                c.infinite || c.stock.iter().sum::<u32>() < c.limit
            }
            Port::Belt(..) => true,
            Port::Sink(s) => self.sinks[s].open,
        }
    }

    fn give(&mut self, to: Port, item: Item) -> bool {
        if !self.wants(to, item) {
            return false;
        }
        match to {
            Port::Machine(i) => {
                let m = &mut self.machines[i];
                if m.input_limit(item) > 0 && m.input[item as usize] < m.input_limit(item) {
                    m.input[item as usize] += 1;
                } else {
                    m.burner.as_mut().unwrap().fuel += 1;
                }
                true
            }
            Port::Chest(c) => {
                let c = &mut self.chests[c];
                if c.infinite {
                    self.ledger.consumed[item as usize] += 1;
                } else {
                    c.stock[item as usize] += 1;
                }
                true
            }
            Port::Belt(b, s) => self.admit(b, s, item),
            Port::Sink(i) => {
                self.sinks[i].taken += 1;
                self.sinks[i].last_taken = self.tick;
                self.ledger.consumed[item as usize] += 1;
                true
            }
        }
    }

    fn admit(&mut self, b: usize, s: f32, item: Item) -> bool {
        let belt = &mut self.belts[b];
        let s = s.clamp(0.0, belt.stop());
        let n = belt.channel.map_or(0.0, |c| {
            // An inserter never lands on the same spot twice: deterministic scatter.
            belt.drops += 1;
            ((belt.drops as f32 * 0.618_034).fract() - 0.5) * c.width
        });
        if belt
            .items
            .iter()
            .any(|it| (it.s - s).abs() < GAP - 1e-4 && (it.n - n).abs() < GAP - 1e-4)
        {
            return false;
        }
        let at = belt.items.partition_point(|it| it.s > s);
        belt.items.insert(
            at,
            BeltItem {
                item,
                s,
                n,
                v: 0.0,
                prev: s,
            },
        );
        true
    }

    /// Remove what `pred` accepts from a port, if it has any.
    fn take(&mut self, from: Port, pred: impl Fn(&Self, Item) -> bool) -> Option<Item> {
        match from {
            Port::Machine(i) => {
                let item = self.machines[i].recipe.output.0;
                (self.machines[i].output > 0 && pred(self, item)).then(|| {
                    self.machines[i].output -= 1;
                    item
                })
            }
            Port::Chest(c) => {
                let item = (0..N_ITEMS)
                    .map(|i| ITEMS[i])
                    .find(|i| self.chests[c].stock[*i as usize] > 0 && pred(self, *i))?;
                if self.chests[c].infinite {
                    self.ledger.created[item as usize] += 1;
                } else {
                    self.chests[c].stock[item as usize] -= 1;
                }
                Some(item)
            }
            Port::Belt(b, s) => {
                let at = self.belts[b]
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| (it.s - s).abs() <= GAP && pred(self, it.item))
                    .min_by(|x, y| (x.1.s - s).abs().total_cmp(&(y.1.s - s).abs()))
                    .map(|(i, _)| i)?;
                Some(self.belts[b].items.remove(at).item)
            }
            Port::Sink(_) => None,
        }
    }

    pub fn step(&mut self) {
        if self.order.len() != self.belts.len() {
            self.schedule();
        }
        self.tick += 1;
        self.run_events();
        for k in 0..self.order.len() {
            let b = self.order[k];
            if self.belts[b].channel.is_some() {
                self.step_channel(b);
            } else {
                self.step_belt(b);
            }
            self.feed(b);
        }
        self.step_machines();
        for i in 0..self.inserters.len() {
            self.step_inserter(i);
        }
        for c in 0..self.carriers.len() {
            self.step_carrier(c);
        }
        self.field.step();
    }

    fn run_events(&mut self) {
        let now = self.tick;
        let acts: Vec<Act> = self
            .events
            .iter()
            .filter(|e| e.0 == now)
            .map(|e| e.1)
            .collect();
        for a in acts {
            self.apply(a);
        }
    }

    pub fn apply(&mut self, a: Act) {
        match a {
            Act::Block(b, on) => self.belts[b].blocked = on,
            Act::Sink(s, on) => self.sinks[s].open = on,
            Act::Enable(m, on) => self.machines[m].enabled = on,
            Act::Supply(w) => self.supply_w = w,
            Act::Speed(m, f) => self.machines[m].speed = f,
            Act::Carrier(c, on) => self.carriers[c].enabled = on,
        }
    }

    fn feed(&mut self, b: usize) {
        if let Some(item) = self.belts[b].feed
            && self.admit(b, 0.0, item)
        {
            self.ledger.created[item as usize] += 1;
        }
    }

    fn exit(&mut self, b: usize, item: Item) -> bool {
        if self.belts[b].blocked {
            return false;
        }
        if let Some(n) = self.belts[b].next {
            return self.admit(n, 0.0, item);
        }
        match self.belts[b].end {
            Some(p) => self.give(p, item),
            None => false,
        }
    }

    fn step_belt(&mut self, b: usize) {
        let stop = self.belts[b].stop();
        let mut limit = stop;
        let mut i = 0;
        while i < self.belts[b].items.len() {
            let it = self.belts[b].items[i];
            let s = it.s + BELT_SPEED;
            if i == 0 && s >= stop && self.exit(b, it.item) {
                self.belts[b].items.remove(0);
                continue;
            }
            let new = s.min(limit).max(it.s);
            let moved = new - it.s;
            let cell = &mut self.belts[b].items[i];
            cell.s = new;
            cell.v = moved;
            limit = new - GAP;
            i += 1;
        }
    }

    fn step_channel(&mut self, b: usize) {
        let c = self.belts[b].channel.unwrap();
        let stop = self.belts[b].stop();
        for it in self.belts[b].items.iter_mut() {
            it.prev = it.s;
            it.v += (BELT_SPEED - it.v) * c.drag;
            it.s += it.v;
            it.n *= 1.0 - c.lane;
        }
        self.belts[b].items.sort_by(|x, y| y.s.total_cmp(&x.s));
        while let Some(it) = self.belts[b].items.first().copied() {
            if it.s >= stop && self.exit(b, it.item) {
                self.belts[b].items.remove(0);
            } else {
                break;
            }
        }
        // One sweep from the head: a stopped disc pushes back on the one behind.
        let items = &mut self.belts[b].items;
        for i in 0..items.len() {
            let mut me = items[i];
            if me.s > stop {
                me.s = stop;
            }
            for front in &items[i.saturating_sub(4)..i] {
                let (ds, dn) = (front.s - me.s, front.n - me.n);
                let dist = ds.hypot(dn);
                if dist < GAP {
                    let over = (GAP - dist) * c.stiffness;
                    let (us, un) = if dist > 1e-5 {
                        (ds / dist, dn / dist)
                    } else {
                        (1.0, 0.0)
                    };
                    me.s -= over * us;
                    me.n -= over * un;
                }
            }
            me.n = me.n.clamp(-c.width / 2.0, c.width / 2.0);
            me.s = me.s.max(0.0);
            me.v = (me.s - me.prev).max(0.0);
            items[i] = me;
        }
    }

    fn step_machines(&mut self) {
        let demand: f64 = self
            .machines
            .iter()
            .filter(|m| m.running && m.enabled)
            .map(|m| m.electric_w)
            .sum();
        self.satisfaction = if demand > 0.0 {
            (self.supply_w / demand).min(1.0)
        } else {
            1.0
        };
        let sat = self.satisfaction;
        for i in 0..self.machines.len() {
            self.step_machine(i, sat);
        }
    }

    fn try_start(&mut self, i: usize) -> Status {
        let m = &self.machines[i];
        if m.output + m.recipe.output.1 > m.output_limit() {
            return Status::OutputFull;
        }
        if m.recipe
            .inputs
            .iter()
            .any(|(it, n)| m.input[*it as usize] < *n)
        {
            return Status::NoInput;
        }
        if let Some(p) = m.patch {
            if self.patches[p].amount == 0 {
                return Status::Depleted;
            }
            self.patches[p].amount -= 1;
        }
        let m = &mut self.machines[i];
        for (it, n) in m.recipe.inputs {
            m.input[*it as usize] -= n;
            self.ledger.consumed[*it as usize] += n;
        }
        m.running = true;
        Status::Working
    }

    fn step_machine(&mut self, i: usize, sat: f64) {
        if let Some(d) = self.machines[i].drop
            && self.machines[i].output > 0
        {
            let item = self.machines[i].recipe.output.0;
            if self.give(d, item) {
                self.machines[i].output -= 1;
            }
        }
        if !self.machines[i].enabled {
            self.machines[i].status = Status::Disabled;
            return;
        }
        if !self.machines[i].running {
            let s = self.try_start(i);
            self.machines[i].status = s;
            if s != Status::Working {
                return;
            }
        }
        let tick = self.tick;
        let m = &mut self.machines[i];
        if let Some(b) = &mut m.burner {
            let need = b.watts / TPS;
            if b.energy < need {
                if b.fuel == 0 {
                    m.status = Status::NoFuel;
                    return;
                }
                b.fuel -= 1;
                b.energy += COAL_J;
                self.ledger.consumed[Item::Coal as usize] += 1;
            }
            b.energy -= need;
        }
        m.status = Status::Working;
        m.working_ticks += 1;
        let factor = if m.electric_w > 0.0 { sat } else { 1.0 };
        m.progress += m.speed * factor;
        let (pos, emit, need) = (
            m.pos,
            m.emit_per_min / 3600.0 * factor,
            m.recipe.seconds * TPS,
        );
        self.field.emit(pos, emit);
        let m = &mut self.machines[i];
        if m.progress >= need {
            m.progress -= need;
            m.output += m.recipe.output.1;
            m.running = false;
            m.fired += 1;
            m.last_fired = tick;
            self.ledger.created[m.recipe.output.0 as usize] += m.recipe.output.1;
            if self.try_start(i) != Status::Working {
                self.machines[i].progress = 0.0;
            }
        }
    }

    fn step_inserter(&mut self, i: usize) {
        if !self.inserters[i].enabled {
            return;
        }
        let half = self.inserters[i].half;
        match self.inserters[i].swing {
            Swing::Back(t) if t > 1 => self.inserters[i].swing = Swing::Back(t - 1),
            Swing::Back(_) | Swing::Idle => {
                self.inserters[i].swing = Swing::Idle;
                let (from, to, filter) = (
                    self.inserters[i].from,
                    self.inserters[i].to,
                    self.inserters[i].filter,
                );
                let got = self.take(from, |w, it| {
                    filter.is_none_or(|f| f == it) && w.wants(to, it)
                });
                if let Some(item) = got {
                    self.inserters[i].held = Some(item);
                    self.inserters[i].swing = Swing::Out(half);
                }
            }
            Swing::Out(t) if t > 1 => self.inserters[i].swing = Swing::Out(t - 1),
            Swing::Out(_) | Swing::Wait => {
                let (to, item) = (self.inserters[i].to, self.inserters[i].held.unwrap());
                if self.give(to, item) {
                    let ins = &mut self.inserters[i];
                    ins.held = None;
                    ins.moved += 1;
                    ins.swing = Swing::Back(half);
                } else {
                    self.inserters[i].swing = Swing::Wait;
                }
            }
        }
    }

    fn step_carrier(&mut self, c: usize) {
        if !self.carriers[c].enabled {
            return;
        }
        let travel = self.carriers[c].travel;
        match self.carriers[c].trip {
            Trip::Load(t) => {
                let (from, cap, n) = (
                    self.carriers[c].from,
                    self.carriers[c].cap,
                    self.carriers[c].held.len(),
                );
                if t % 30 == 29 && n < cap {
                    let to = self.carriers[c].to;
                    if let Some(item) = self.take(from, |w, it| w.carrier_takes(to, it)) {
                        self.carriers[c].held.push(item);
                    }
                }
                let n = self.carriers[c].held.len();
                self.carriers[c].trip = if n == cap || (n > 0 && t >= 120) {
                    Trip::Go(travel)
                } else {
                    Trip::Load(t + 1)
                };
            }
            Trip::Go(t) if t > 1 => self.carriers[c].trip = Trip::Go(t - 1),
            Trip::Go(_) => self.carriers[c].trip = Trip::Unload(0),
            Trip::Unload(t) => {
                if t % 30 == 29
                    && let Some(&item) = self.carriers[c].held.last()
                    && self.give(self.carriers[c].to, item)
                {
                    self.carriers[c].held.pop();
                    self.carriers[c].delivered += 1;
                }
                self.carriers[c].trip = if self.carriers[c].held.is_empty() {
                    Trip::Back(travel)
                } else {
                    Trip::Unload(t + 1)
                };
            }
            Trip::Back(t) if t > 1 => self.carriers[c].trip = Trip::Back(t - 1),
            Trip::Back(_) => self.carriers[c].trip = Trip::Load(0),
        }
    }

    /// What a carrier will pick up: only items its target ever uses.
    fn carrier_takes(&self, to: Port, item: Item) -> bool {
        match to {
            Port::Machine(m) => self.machines[m].input_limit(item) > 0,
            _ => true,
        }
    }
}
