//! Search for the settings that make a frontier colony act like a Factorio base:
//! machine counts in the recipe's ratios, research at a known tempo, little waste,
//! and no ground full of items. A noisy, slow objective with no gradient, so this is
//! the cross-entropy method: sample, keep the best quarter, narrow around them.

use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use crate::TPS;
use crate::brain::{Brain, Colony, Planner};
use crate::sprawl::colony::{KILLERS, LOGISTICS, SPORES};
use crate::sprawl::{Params, frontier, ideal};

pub struct Knob {
    pub name: &'static str,
    pub low: f64,
    pub high: f64,
    pub log: bool,
    pub get: fn(&Params) -> f64,
    pub set: fn(&mut Params, f64),
}

macro_rules! knob {
    ($f:ident, $low:expr, $high:expr, $log:expr, $t:ty) => {
        Knob {
            name: stringify!($f),
            low: $low,
            high: $high,
            log: $log,
            get: |p| p.$f as f64,
            set: |p, v| p.$f = v.round_to::<$t>(),
        }
    };
}

trait RoundTo {
    fn round_to<T: FromF64>(self) -> T;
}
impl RoundTo for f64 {
    fn round_to<T: FromF64>(self) -> T {
        T::from_f64(self)
    }
}
trait FromF64 {
    fn from_f64(v: f64) -> Self;
}
impl FromF64 for f32 {
    fn from_f64(v: f64) -> Self {
        v as f32
    }
}
impl FromF64 for u32 {
    fn from_f64(v: f64) -> Self {
        v.round() as u32
    }
}
impl FromF64 for usize {
    fn from_f64(v: f64) -> Self {
        v.round() as usize
    }
}

pub fn knobs() -> Vec<Knob> {
    vec![
        knob!(ground, 0.05, 0.4, true, f32),
        knob!(half, 0.03, 0.5, true, f32),
        knob!(deposit, 2e-4, 5e-3, true, f32),
        knob!(decay, 0.002, 0.03, true, f32),
        knob!(decay_flat, 3e-4, 0.008, true, f32),
        knob!(tube_max, 0.8, 3.0, false, f32),
        knob!(blur, 0.003, 0.05, true, f32),
        knob!(tips_max, 20.0, 200.0, true, usize),
        knob!(tip_lay, 0.003, 0.03, true, f32),
        knob!(tip_fork, 0.001, 0.01, true, f32),
        knob!(clog_die, 30.0, 600.0, true, u32),
        knob!(starve_die, 30.0, 600.0, true, u32),
        knob!(grace, 60.0, 600.0, true, u32),
        knob!(bud_every, 30.0, 400.0, true, u32),
        knob!(kin_radius, 5.0, 25.0, false, f32),
        knob!(glut, 1.0, 24.0, true, usize),
        knob!(kin_max, 2.0, 16.0, false, usize),
        knob!(seed_fuel, 60.0, 400.0, true, f32),
        knob!(rot, 60.0, 900.0, true, u32),
        knob!(crowd, 0.0, 8.0, false, f32),
        knob!(stick, 0.0, 2.0, false, f32),
        knob!(ridge, 0.0, 1.5, false, f32),
        knob!(gap_own, 0.2, 0.4, false, f32),
        knob!(gap_other, 0.25, 0.6, false, f32),
        knob!(lane, 0.1, 1.0, true, f32),
        knob!(save_every, 1.0, 8.0, false, u32),
        knob!(drill_keep, 2.0, 12.0, false, u32),
        knob!(site_t, 10.0, 80.0, true, f32),
        knob!(waste_per_30s, 5.0, 60.0, true, u32),
    ]
}

fn to_unit(k: &Knob, v: f64) -> f64 {
    let u = if k.log {
        (v.ln() - k.low.ln()) / (k.high.ln() - k.low.ln())
    } else {
        (v - k.low) / (k.high - k.low)
    };
    u.clamp(0.0, 1.0)
}

fn from_unit(k: &Knob, u: f64) -> f64 {
    if k.log {
        (k.low.ln() + u * (k.high.ln() - k.low.ln())).exp()
    } else {
        k.low + u * (k.high - k.low)
    }
}

pub fn base() -> Params {
    Params {
        seed_fuel: 180.0,
        ..Params::default()
    }
}

fn params_of(ks: &[Knob], unit: &[f64]) -> Params {
    let mut p = base();
    for (k, u) in ks.iter().zip(unit) {
        (k.set)(&mut p, from_unit(k, *u));
    }
    p
}

/// Packs a second we'd like to see, as a plausible early-game science rate. It sets
/// the scale of the factory, the way Factorio's science multiplier does.
const WANT_PACKS: f64 = 2.0;
/// Automation by 8 min, and the first four techs by 25 min: a relaxed human pace
/// rather than a speedrun. Authored, not measured from the game.
const WANT_AUTOMATION: f64 = 480.0;
const WANT_TECHS: f64 = 1500.0;
/// Seconds an item should spend on the ground between being made and being used.
const WANT_RESIDENCE: f64 = 45.0;
const WANT_NETWORK: f64 = 1.5;
/// Science phase ends, then the starter iron runs out.
const STEADY_FROM: u64 = 1800;
const IRON_OUT: u64 = 2400;
const HORIZON: u64 = 2700;

#[derive(Clone, Debug, Default)]
pub struct Terms {
    pub packs: f64,
    pub after: f64,
    pub shape: f64,
    pub automation: f64,
    pub techs: f64,
    pub rot: f64,
    pub residence: f64,
    pub network: f64,
    pub purity: f64,
    pub alongside: f64,
    pub counts: [f64; 7],
    pub ms: f64,
}

impl Terms {
    /// Each part is zero when it's on target. Logs, so being twice wrong costs the
    /// same in any term.
    pub fn parts(&self) -> [(&'static str, f64); 9] {
        let over = |v: f64, want: f64| (v.max(1e-3) / want).ln().max(0.0);
        [
            ("throughput", 2.0 * over(WANT_PACKS, self.packs.max(0.02))),
            ("shape", self.shape),
            ("automation", 0.5 * over(self.automation, WANT_AUTOMATION)),
            ("techs", 0.5 * over(self.techs, WANT_TECHS)),
            ("rot", 2.0 * self.rot),
            ("residence", 0.5 * over(self.residence, WANT_RESIDENCE)),
            (
                "recovery",
                0.5 * over(self.packs.max(0.02), self.after.max(0.02)),
            ),
            ("network", 0.5 * over(self.network, WANT_NETWORK)),
            (
                "lanes",
                0.5 * (1.0 - self.purity) + 0.25 * (1.0 - self.alongside),
            ),
        ]
    }
    pub fn cost(&self) -> f64 {
        self.parts().iter().map(|p| p.1).sum()
    }
}

/// One colony, driven by the planner, the whole way through.
pub fn play(params: &Params, seed: u64) -> Terms {
    play_for(params, seed, HORIZON)
}

/// The same, watched for longer after the starter iron is gone.
pub fn play_for(params: &Params, seed: u64, horizon: u64) -> Terms {
    let t0 = std::time::Instant::now();
    let mut s = frontier(seed);
    s.params = params.clone();
    let brain: Box<dyn Brain> = Box::new(Planner);
    s.add_player([100.0, 60.0], "planner");
    let mut c = Colony {
        s,
        brains: vec![Some(brain)],
    };
    let tps = TPS as u64;
    let taken = |c: &Colony| -> u64 { c.s.labs.iter().map(|l| l.taken).sum() };
    let (mut counts, mut samples, mut motes) = ([0.0; 7], 0.0, 0.0);
    let (mut at_steady, mut at_out, mut at_settled) = (0, 0, 0);
    let (mut made_steady, mut made_out) = (0u64, 0u64);
    let mut t = Terms {
        automation: 2.0 * HORIZON as f64,
        techs: 2.0 * HORIZON as f64,
        ..Default::default()
    };
    let made = |c: &Colony| -> u64 { c.s.tally.created.iter().map(|v| *v as u64).sum() };
    for tick in 1..=horizon * tps {
        c.step();
        if !tick.is_multiple_of(tps) {
            continue;
        }
        let sec = tick / tps;
        let r = &c.s.research;
        if r.log.len() == 1 && t.automation > HORIZON as f64 {
            t.automation = r.log[0].0 as f64 / TPS;
        }
        if t.techs > HORIZON as f64 && r.has(SPORES) && r.has(KILLERS) && r.has(LOGISTICS) {
            t.techs = sec as f64;
        }
        // Nothing is going to come of a colony this far behind.
        if sec == 1500 && r.log.is_empty() {
            break;
        }
        if sec == STEADY_FROM {
            at_steady = taken(&c);
            made_steady = made(&c);
        }
        if sec > STEADY_FROM && sec <= IRON_OUT && sec.is_multiple_of(60) {
            for (a, b) in counts.iter_mut().zip(c.s.counts()) {
                *a += b as f64;
            }
            motes += c.s.motes.len() as f64;
            samples += 1.0;
        }
        if sec == IRON_OUT {
            at_out = taken(&c);
            made_out = made(&c);
            let l = c.s.lanes();
            t.purity = l.purity as f64;
            t.alongside = l.alongside as f64;
            t.network = c.s.vein_length(0.06) as f64 / c.s.mst().max(1.0) as f64;
            c.s.patches[0].amount = 0;
        }
        if sec == IRON_OUT + 120 {
            at_settled = taken(&c);
        }
    }
    let span = (IRON_OUT - STEADY_FROM) as f64;
    t.packs = at_out.saturating_sub(at_steady) as f64 / span;
    t.after = taken(&c).saturating_sub(at_settled) as f64 / (horizon - IRON_OUT - 120) as f64;
    for (a, b) in t.counts.iter_mut().zip(counts) {
        *a = b / f64::max(samples, 1.0);
    }
    let want = ideal(t.packs.max(0.02));
    t.shape = t
        .counts
        .iter()
        .zip(want)
        .map(|(c, w)| ((c + 1.0) / (w + 1.0)).ln().abs())
        .sum::<f64>()
        / 7.0;
    let rate = made_out.saturating_sub(made_steady) as f64 / span;
    t.residence = if rate > 0.0 {
        motes / f64::max(samples, 1.0) / rate
    } else {
        1e4
    };
    if samples == 0.0 {
        t.network = 10.0;
    }
    let rot: u64 = c.s.tally.rotted.iter().map(|v| *v as u64).sum();
    t.rot = rot as f64 / made(&c).max(1) as f64;
    c.s.balance().expect("ledger");
    t.ms = t0.elapsed().as_secs_f64() * 1000.0 / c.s.tick as f64;
    t
}

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (a, b) = (self.unit().max(1e-12), self.unit());
        (-2.0 * a.ln()).sqrt() * (b * std::f64::consts::TAU).cos()
    }
}

/// Every (candidate, seed), on a fixed number of threads, in whatever order they finish.
fn play_all(cands: &[Params], seeds: &[u64], threads: usize) -> Vec<Vec<Option<Terms>>> {
    play_all_for(cands, seeds, threads, HORIZON)
}

fn play_all_for(
    cands: &[Params],
    seeds: &[u64],
    threads: usize,
    horizon: u64,
) -> Vec<Vec<Option<Terms>>> {
    let jobs: Vec<(usize, u64)> = (0..cands.len())
        .flat_map(|c| seeds.iter().map(move |s| (c, *s)))
        .collect();
    let next = AtomicUsize::new(0);
    let out = Mutex::new(vec![vec![None; seeds.len()]; cands.len()]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some((c, seed)) = jobs.get(i).copied() else {
                        break;
                    };
                    // A setting extreme enough to panic is a bad setting; keep searching.
                    let t =
                        catch_unwind(AssertUnwindSafe(|| play_for(&cands[c], seed, horizon))).ok();
                    let at = seeds.iter().position(|s| *s == seed).unwrap();
                    out.lock().unwrap()[c][at] = t;
                }
            });
        }
    });
    out.into_inner().unwrap()
}

const CRASHED: f64 = 50.0;

/// Reward the typical colony and punish the worst one, since one that collapses is
/// a worse result than its average shows.
fn judge(terms: &[Option<Terms>]) -> f64 {
    let costs: Vec<f64> = terms
        .iter()
        .map(|t| t.as_ref().map_or(CRASHED, Terms::cost))
        .collect();
    let mean = costs.iter().sum::<f64>() / costs.len() as f64;
    let worst = costs.iter().copied().fold(f64::MIN, f64::max);
    mean + 0.5 * (worst - mean)
}

fn report(terms: &[Option<Terms>]) -> serde_json::Value {
    let list: Vec<serde_json::Value> = terms
        .iter()
        .map(|t| match t {
            None => json!({"crashed": true}),
            Some(t) => {
                let parts: serde_json::Map<String, serde_json::Value> = t
                    .parts()
                    .iter()
                    .map(|(k, v)| (k.to_string(), json!(v)))
                    .collect();
                json!({"cost": t.cost(), "packs": t.packs, "after": t.after, "automation": t.automation,
                    "techs": t.techs, "rot": t.rot, "residence": t.residence, "network": t.network,
                    "purity": t.purity, "alongside": t.alongside, "shape": t.shape,
                    "counts": t.counts, "ms": t.ms, "parts": parts})
            }
        })
        .collect();
    json!(list)
}

/// Settings from a `{"knob": value}` object, such as the search writes to its log.
pub fn from_json(v: &serde_json::Value) -> Params {
    let mut p = base();
    for k in knobs() {
        if let Some(x) = v[k.name].as_f64() {
            (k.set)(&mut p, x);
        }
    }
    if let Some(x) = v["rot_age"].as_u64() {
        p.rot_age = x as u32;
    }
    if let Some(x) = v["mouth"].as_u64() {
        p.mouth = x as usize;
    }
    if let Some(x) = v["cap"].as_f64() {
        p.cap = x as f32;
    }
    if let Some(x) = v["short_rule"].as_u64() {
        p.short_rule = x as u32;
    }
    if let Some(x) = v["slag_every"].as_u64() {
        p.slag_every = x as u32;
    }
    if let Some(x) = v["bud_util"].as_f64() {
        p.bud_util = x as f32;
    }
    p
}

/// Play named settings from a `{"name": {"knob": value}}` file on the same fresh seeds.
pub fn compare(file: &str, out: &str, first: u64, n: u64, threads: usize, horizon: u64) {
    let all: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let cands: Vec<Params> = all.values().map(from_json).collect();
    let seeds: Vec<u64> = (first..first + n).collect();
    let results = play_all_for(&cands, &seeds, threads, horizon);
    let mut log = std::fs::File::create(out).unwrap();
    for (name, r) in all.keys().zip(&results) {
        let line = json!({"name": name, "cost": judge(r), "seeds": seeds, "runs": report(r)});
        writeln!(log, "{line}").unwrap();
        println!("{name}: {:.2}", judge(r));
    }
}

fn values(ks: &[Knob], p: &Params) -> serde_json::Value {
    let m: serde_json::Map<String, serde_json::Value> = ks
        .iter()
        .map(|k| (k.name.to_string(), json!((k.get)(p))))
        .collect();
    serde_json::Value::Object(m)
}

/// Run the whole search. Everything goes to `<dir>/log.jsonl` as it happens.
pub fn search(dir: &str, gens: usize, lambda: usize, seeds_per: usize, threads: usize) {
    std::fs::create_dir_all(dir).unwrap();
    let mut log = std::fs::File::create(format!("{dir}/log.jsonl")).unwrap();
    let ks = knobs();
    let start = base();
    let mut mean: Vec<f64> = ks.iter().map(|k| to_unit(k, (k.get)(&start))).collect();
    let mut sigma = vec![0.25; ks.len()];
    let mut rng = Rng(0x2545F4914F6CDD1D);
    let mut pool: Vec<(f64, Vec<f64>)> = vec![];
    for gen_no in 0..gens {
        let mut units: Vec<Vec<f64>> = (0..lambda)
            .map(|_| {
                mean.iter()
                    .zip(&sigma)
                    .map(|(m, s)| (m + s * rng.normal()).clamp(0.0, 1.0))
                    .collect()
            })
            .collect();
        // Keeps a yardstick in every generation, as each one plays different seeds.
        units[0] = ks.iter().map(|k| to_unit(k, (k.get)(&start))).collect();
        if gen_no > 0 {
            units[1] = mean.clone();
        }
        let cands: Vec<Params> = units.iter().map(|u| params_of(&ks, u)).collect();
        let seeds: Vec<u64> = (0..seeds_per as u64)
            .map(|i| 1000 + gen_no as u64 * 10 + i)
            .collect();
        let results = play_all(&cands, &seeds, threads);
        let mut scored: Vec<(f64, usize)> = results
            .iter()
            .enumerate()
            .map(|(i, r)| (judge(r), i))
            .collect();
        for (c, i) in &scored {
            let line = json!({"gen": gen_no, "cand": i, "yardstick": *i == 0, "cost": c,
                "params": values(&ks, &cands[*i]), "unit": units[*i], "seeds": seeds, "runs": report(&results[*i])});
            writeln!(log, "{line}").unwrap();
            pool.push((*c, units[*i].clone()));
        }
        log.flush().unwrap();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = (lambda / 4).max(2);
        let elite = &scored[..n];
        for d in 0..ks.len() {
            let m = elite.iter().map(|e| units[e.1][d]).sum::<f64>() / n as f64;
            let v = elite
                .iter()
                .map(|e| (units[e.1][d] - m).powi(2))
                .sum::<f64>()
                / n as f64;
            mean[d] = 0.7 * m + 0.3 * mean[d];
            sigma[d] = (0.7 * v + 0.3 * sigma[d] * sigma[d]).sqrt().max(0.05);
        }
        println!(
            "gen {gen_no}: best {:.2}, yardstick {:.2}, median {:.2}, mean sigma {:.3}",
            scored[0].0,
            judge(&results[0]),
            scored[scored.len() / 2].0,
            sigma.iter().sum::<f64>() / sigma.len() as f64
        );
    }

    // The best scores above are partly luck: replay the leaders on seeds none of them saw.
    pool.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut finalists: Vec<Vec<f64>> = pool.iter().take(5).map(|p| p.1.clone()).collect();
    finalists.push(mean.clone());
    let cands: Vec<Params> = finalists.iter().map(|u| params_of(&ks, u)).collect();
    let seeds = [101, 102, 103, 104];
    let results = play_all(&cands, &seeds, threads);
    let mut best = (f64::MAX, 0);
    for (i, r) in results.iter().enumerate() {
        let c = judge(r);
        let line =
            json!({"final": i, "cost": c, "params": values(&ks, &cands[i]), "runs": report(r)});
        writeln!(log, "{line}").unwrap();
        println!("finalist {i}: {c:.2}");
        if c < best.0 {
            best = (c, i);
        }
    }
    log.flush().unwrap();

    // And only the winner and the starting point on seeds the choice never touched.
    let held = [201, 202, 203, 204, 205, 206];
    let pair = [start.clone(), cands[best.1].clone()];
    let results = play_all(&pair, &held, threads);
    for (name, r, p) in [
        ("start", &results[0], &pair[0]),
        ("best", &results[1], &pair[1]),
    ] {
        let line = json!({"held_out": name, "cost": judge(r), "params": values(&ks, p), "runs": report(r)});
        writeln!(log, "{line}").unwrap();
        println!("held out {name}: {:.2}", judge(r));
    }
}
