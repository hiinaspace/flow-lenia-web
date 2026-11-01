//! Drivers for constructor cells. They sit outside the sim: each reads the world
//! and hands back `Orders`, so a keyboard or an outside AI can take the same seat.

use crate::sprawl::colony::{AUTOMATION, LAB_COST};
use crate::sprawl::slag::PIT_COST;
use crate::sprawl::{Craft, KINDS, Orders, Sprawl};
use crate::{Class, ITEMS, Item, N_ITEMS, Stock};

pub trait Brain: Send {
    fn think(&mut self, s: &Sprawl, me: usize) -> Orders;
    fn name(&self) -> &'static str;
}

/// A world and whoever is steering its cells. No brain means the cell obeys only
/// what's sent to `Sprawl::command`.
pub struct Colony {
    pub s: Sprawl,
    pub brains: Vec<Option<Box<dyn Brain>>>,
}

impl Colony {
    pub fn step(&mut self) {
        self.s.step();
        if self.s.tick.is_multiple_of(30) {
            for i in 0..self.brains.len() {
                if let Some(b) = self.brains[i].as_mut() {
                    let o = b.think(&self.s, i);
                    self.s.command(i, &o);
                }
            }
        }
    }
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn is_ore(item: Item) -> bool {
    matches!(item, Item::IronOre | Item::CopperOre | Item::Coal)
}

fn missing(inv: &Stock, cost: &[(Item, u32)]) -> Stock {
    let mut out = [0; N_ITEMS];
    for (it, n) in cost {
        out[*it as usize] = n.saturating_sub(inv[*it as usize]);
    }
    out
}

/// Nearest patch with something left, by what the whole map shows.
fn patch_of(s: &Sprawl, p: [f32; 2], item: Item) -> Option<[f32; 2]> {
    s.patches
        .iter()
        .filter(|q| q.item == item && q.amount > 0)
        .min_by(|a, b| dist(a.pos, p).total_cmp(&dist(b.pos, p)))
        .map(|q| q.pos)
}

fn maker_of(s: &Sprawl, p: [f32; 2], item: Item) -> Option<[f32; 2]> {
    s.orgs
        .iter()
        .filter(|o| o.k().recipe.output.0 == item)
        .min_by(|a, b| dist(a.pos, p).total_cmp(&dist(b.pos, p)))
        .map(|o| o.pos)
}

/// Fill in orders that gather what's still missing: ore by hand, the rest by
/// standing near who makes it and asking for it.
pub(crate) fn forage(s: &Sprawl, me: usize, need: &Stock, o: &mut Orders) {
    let p = s.players[me].p;
    for it in ITEMS {
        if need[it as usize] > 0 && !is_ore(it) {
            o.wants[it as usize] = need[it as usize];
        }
    }
    let first = ITEMS.iter().copied().find(|it| need[*it as usize] > 0);
    let Some(item) = first else {
        return;
    };
    if is_ore(item) {
        o.go = patch_of(s, p, item);
        o.mine = Some(item);
    } else if let Some(q) = maker_of(s, p, item) {
        let d = dist(q, p).max(1.0);
        // Close enough to catch what it spits, not on top of it.
        o.go = Some([
            q[0] + (p[0] - q[0]) / d * 4.0,
            q[1] + (p[1] - q[1]) / d * 4.0,
        ]);
    }
}

/// Sees the whole map and works down a build order, as a speedrunner would.
#[derive(Default)]
pub struct Planner;

impl Planner {
    /// Build order for the first minutes: (kind, how many).
    const OPENING: [(usize, u32); 5] = [(0, 2), (1, 2), (2, 1), (3, 2), (4, 1)];

    fn hand_science(s: &Sprawl, me: usize, o: &mut Orders) {
        let pl = &s.players[me];
        let (inv, p) = (&pl.inv, pl.p);
        // `lab_working` is always true without diegetic research, so this is labs[0] there.
        let lab = (0..s.labs.len())
            .find(|l| s.lab_working(*l))
            .map_or(s.labs[0].pos, |l| s.labs[l].pos);
        let red = inv[Item::Red as usize];
        let made =
            red + s.research.packs + s.motes.iter().filter(|m| m.item == Item::Red).count() as u32;
        let left = s.research.cost().saturating_sub(made);
        if left == 0 || red >= 3 {
            o.go = Some([lab[0] + 4.0, lab[1]]);
            if dist(p, lab) < 8.0 {
                o.drop.push((Item::Red, red));
            }
            return;
        }
        let gears = inv[Item::Gear as usize];
        let (iron, copper) = (
            inv[Item::IronPlate as usize],
            inv[Item::CopperPlate as usize],
        );
        if pl.craft.is_empty() {
            if gears >= 1 && copper >= 1 {
                o.craft.push(Craft::Science);
            } else if iron >= 2 && gears < left {
                o.craft.push(Craft::Gear);
            }
        }
        let mut need = [0; N_ITEMS];
        need[Item::CopperPlate as usize] = left.saturating_sub(copper).min(5);
        need[Item::IronPlate as usize] = (2 * left.saturating_sub(gears))
            .saturating_sub(iron)
            .min(10);
        forage(s, me, &need, o);
    }

    fn build(s: &Sprawl, me: usize, kind: usize, o: &mut Orders) {
        let pl = &s.players[me];
        let need = missing(&pl.inv, KINDS[kind].cost);
        if need.iter().all(|n| *n == 0) {
            if pl.craft.is_empty() {
                o.craft.push(Craft::Spore(kind, s.site_for(kind)));
            }
        } else {
            forage(s, me, &need, o);
        }
    }

    fn build_lab(s: &Sprawl, me: usize, o: &mut Orders) {
        let pl = &s.players[me];
        let need = missing(&pl.inv, LAB_COST);
        if need.iter().all(|n| *n == 0) {
            if pl.craft.is_empty() {
                o.craft.push(Craft::Lab(Self::lab_site(s, pl.p)));
            }
            return;
        }
        // Gears by hand if there are no gear cells yet.
        let gears = need[Item::Gear as usize];
        let has_makers = s.orgs.iter().any(|q| q.k().recipe.output.0 == Item::Gear);
        if gears > 0 && !has_makers {
            let mut n = [0; N_ITEMS];
            n[Item::CopperPlate as usize] = need[Item::CopperPlate as usize];
            let plates = pl.inv[Item::IronPlate as usize];
            n[Item::IronPlate as usize] = (2 * gears).saturating_sub(plates);
            if plates >= 2 && pl.craft.is_empty() {
                o.craft.push(Craft::Gear);
            }
            forage(s, me, &n, o);
        } else {
            forage(s, me, &need, o);
        }
    }

    /// Clear of everyone else, near the middle of what's there.
    fn lab_site(s: &Sprawl, p: [f32; 2]) -> [f32; 2] {
        let mut best = p;
        let mut score = f32::MIN;
        for a in 0..16 {
            for r in [6.0f32, 12.0, 18.0] {
                let ang = a as f32 / 16.0 * std::f32::consts::TAU;
                let q = [p[0] + ang.cos() * r, p[1] + ang.sin() * r];
                if q[0] < 5.0 || q[1] < 5.0 || q[0] > s.size[0] - 5.0 || q[1] > s.size[1] - 5.0 {
                    continue;
                }
                let room = s
                    .orgs
                    .iter()
                    .map(|o| dist(o.pos, q))
                    .chain(s.labs.iter().map(|l| dist(l.pos, q)))
                    .fold(30.0, f32::min);
                let v = room.min(8.0 + s.lab_moat())
                    - 0.02 * dist(q, [s.size[0] / 2.0, s.size[1] / 2.0]);
                if v > score {
                    score = v;
                    best = q;
                }
            }
        }
        best
    }
}

impl Brain for Planner {
    fn name(&self) -> &'static str {
        "planner"
    }

    fn think(&mut self, s: &Sprawl, me: usize) -> Orders {
        let mut o = Orders::default();
        let mut c = s.counts();
        for seed in &s.seeds {
            c[seed.kind] += 1;
        }
        for (kind, n) in Self::OPENING {
            if c[kind] < n {
                Self::build(s, me, kind, &mut o);
                return o;
            }
        }
        let labs = (0..s.labs.len()).filter(|l| s.lab_working(*l)).count();
        if labs == 0 {
            Self::build_lab(s, me, &mut o);
            return o;
        }
        // Stopped furnaces come before everything, and one pit per so much queue.
        let (stopped, lying) = s.slag_backed_up();
        if stopped > 0 && s.pits.is_empty() || lying > 25 * s.pits.len() && s.pits.len() < 8 {
            let pl = &s.players[me];
            let need = missing(&pl.inv, PIT_COST);
            if need.iter().all(|n| *n == 0) {
                if pl.craft.is_empty() {
                    o.craft.push(Craft::Pit(s.pit_site()));
                }
            } else {
                forage(s, me, &need, &mut o);
            }
            return o;
        }
        if !s.research.has(AUTOMATION) {
            Self::hand_science(s, me, &mut o);
            return o;
        }
        for kind in [5, 6] {
            if c[kind] == 0 {
                Self::build(s, me, kind, &mut o);
                return o;
            }
        }
        // Packs waiting at the door mean the labs are what's short.
        let waiting = s
            .motes
            .iter()
            .filter(|m| m.item == Item::Red && m.idle > 120)
            .count();
        if waiting > 4 * labs && labs < 24 {
            Self::build_lab(s, me, &mut o);
            return o;
        }
        if let Some(kind) = s.shortage() {
            Self::build(s, me, kind, &mut o);
        }
        o
    }
}

/// Knows only what a cell could sense: what's within reach of its body, ore it
/// can smell, and the gradients in the item maps. It runs and tumbles when it has
/// nothing to follow, and plants wherever it happens to be.
pub struct Chemotaxis {
    heading: f32,
    rng: u32,
}

impl Chemotaxis {
    const SENSE: f32 = 40.0;
    const SMELL: f32 = 70.0;

    pub fn new(seed: u32) -> Self {
        Self {
            heading: seed as f32,
            rng: seed.wrapping_mul(2654435761) | 1,
        }
    }

    fn roll(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Move along a direction if there is one, and tumble if not.
    fn drift(&mut self, s: &Sprawl, p: [f32; 2], dir: Option<[f32; 2]>) -> [f32; 2] {
        let d = dir.unwrap_or_else(|| {
            if self.roll() < 0.08 {
                self.heading = self.roll() * std::f32::consts::TAU;
            }
            let wall = [
                (s.size[0] / 2.0 - p[0]) / s.size[0],
                (s.size[1] / 2.0 - p[1]) / s.size[1],
            ];
            [self.heading.cos() + wall[0], self.heading.sin() + wall[1]]
        });
        [p[0] + d[0] * 6.0, p[1] + d[1] * 6.0]
    }

    fn smell(s: &Sprawl, p: [f32; 2], item: Item) -> Option<[f32; 2]> {
        s.patches
            .iter()
            .filter(|q| q.item == item && q.amount > 0 && dist(q.pos, p) < Self::SMELL)
            .min_by(|a, b| dist(a.pos, p).total_cmp(&dist(b.pos, p)))
            .map(|q| {
                let l = dist(q.pos, p).max(0.5);
                [(q.pos[0] - p[0]) / l, (q.pos[1] - p[1]) / l]
            })
    }

    fn forage(&mut self, s: &Sprawl, p: [f32; 2], item: Item, n: u32, o: &mut Orders) {
        if is_ore(item) {
            let on = s
                .patches
                .iter()
                .any(|q| q.item == item && q.amount > 0 && dist(q.pos, p) < q.radius * 0.8);
            o.mine = Some(item);
            o.go = if on {
                None
            } else {
                Some(self.drift(s, p, Self::smell(s, p, item)))
            };
        } else {
            o.wants[item as usize] = n;
            o.go = Some(self.drift(s, p, s.scent(item, p)));
        }
    }
}

impl Brain for Chemotaxis {
    fn name(&self) -> &'static str {
        "chemotaxis"
    }

    fn think(&mut self, s: &Sprawl, me: usize) -> Orders {
        let mut o = Orders::default();
        let pl = &s.players[me];
        let (p, inv) = (pl.p, pl.inv);
        let mut near = [0u32; 7];
        for q in s.orgs.iter().filter(|q| dist(q.pos, p) < Self::SENSE) {
            near[q.kind] += 1;
        }
        for q in s.seeds.iter().filter(|q| dist(q.p, p) < Self::SENSE) {
            near[q.kind] += 1;
        }
        let lab_near = s.labs.iter().any(|l| dist(l.pos, p) < Self::SENSE);
        // Packs in hand go to whoever is pulling them, or are put down if a lab is close.
        let red = inv[Item::Red as usize];
        if red > 0 {
            if lab_near {
                o.drop.push((Item::Red, red));
            }
            o.go = Some(self.drift(s, p, s.scent_of_need(Item::Red, p)));
            return o;
        }
        // What's missing around here decides the next hunger.
        let on_ore = |item: Item| {
            s.patches
                .iter()
                .any(|q| q.item == item && q.amount > 0 && dist(q.pos, p) < q.radius * 1.2)
        };
        let mut wish: Option<usize> = None;
        for kind in 0..KINDS.len() {
            if !s.kind_open(kind) || near[kind] > 0 {
                continue;
            }
            let k = &KINDS[kind];
            // A drill is only worth planting on its own ore; a machine only near inputs.
            let ok = match k.class {
                Class::Drill => on_ore(k.recipe.output.0),
                _ => k
                    .recipe
                    .inputs
                    .iter()
                    .all(|(it, _)| s.scent(*it, p).is_some()),
            };
            if ok {
                wish = Some(kind);
                break;
            }
        }
        if let Some(kind) = wish {
            let need = missing(&inv, KINDS[kind].cost);
            if need.iter().all(|n| *n == 0) {
                if pl.craft.is_empty() {
                    o.craft.push(Craft::Spore(kind, p));
                }
            } else {
                let it = ITEMS.into_iter().find(|it| need[*it as usize] > 0).unwrap();
                self.forage(s, p, it, need[it as usize], &mut o);
            }
            return o;
        }
        // Nothing to plant here. Make a lab or packs if the parts are in hand, and
        // otherwise pull in plates, or wander off for ore that's not around yet.
        let (iron, copper, gears) = (
            inv[Item::IronPlate as usize],
            inv[Item::CopperPlate as usize],
            inv[Item::Gear as usize],
        );
        if pl.craft.is_empty() {
            if !lab_near && gears >= 5 && copper >= 5 {
                o.craft.push(Craft::Lab(p));
            } else if lab_near && gears >= 1 && copper >= 1 && !s.research.has(AUTOMATION) {
                o.craft.push(Craft::Science);
            } else if iron >= 2 && gears < 12 {
                o.craft.push(Craft::Gear);
            }
        }
        if s.scent(Item::IronPlate, p).is_some() && iron + 2 * gears < 24 {
            o.wants[Item::IronPlate as usize] = 4;
            o.wants[Item::CopperPlate as usize] = 3u32.saturating_sub(copper);
            o.go = Some(self.drift(s, p, s.scent(Item::IronPlate, p)));
            return o;
        }
        if s.scent(Item::CopperPlate, p).is_some() && copper < 12 {
            o.wants[Item::CopperPlate as usize] = 4;
            o.go = Some(self.drift(s, p, s.scent(Item::CopperPlate, p)));
            return o;
        }
        o.go = Some(self.drift(s, p, None));
        o
    }
}
