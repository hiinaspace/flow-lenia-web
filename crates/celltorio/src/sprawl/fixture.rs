//! A small test of holding items back: more drills than one furnace can take, down
//! one corridor. Close the furnace, reopen it, and check the jam reaches the drills,
//! nothing is lost and work resumes.

use serde_json::json;

use super::*;

pub fn hold_fixture(hold: bool) -> serde_json::Value {
    let mut p = Params::tuned();
    p.clog_die = 100_000;
    p.starve_die = 100_000;
    p.bud_every = 100_000;
    if hold {
        p.rot = 100_000;
        p.rot_age = 100_000;
        p.mouth = 3;
        p.cap = 2.0;
    }
    let mut s = Sprawl::new([80.0, 24.0], p, 5);
    s.patch([10.0, 12.0], 8.0, Item::IronOre, 100_000);
    let seed = |kind, p| Seed {
        kind,
        p,
        v: [0.0; 2],
        fuel: 0.0,
        cargo: [0; N_ITEMS],
        stage: Stage::Crawl,
        phase: 0.0,
        genes: Default::default(),
    };
    for (x, y) in [
        (6.0, 8.0),
        (10.0, 8.0),
        (14.0, 8.0),
        (6.0, 16.0),
        (10.0, 16.0),
        (14.0, 16.0),
    ] {
        s.root(seed(1, [x, y]));
    }
    s.root(seed(3, [70.0, 12.0]));
    let cell = |x: f32, y: f32| (y / CELL) as usize * s.w + (x / CELL) as usize;
    let lane: Vec<usize> = (0..120)
        .map(|i| cell(10.0 + i as f32 * 0.5, 12.0))
        .collect();
    for c in lane {
        s.tube[c] = 1.0;
    }
    let tps = TPS as u64;
    let phases = [("open", 600), ("closed", 900), ("reopened", 1500)];
    let mut out = vec![];
    let (mut from, mut fired_from) = (0, 0);
    for (name, until) in phases {
        let (mut peak, mut stalled, mut n) = (0, 0, 0);
        for t in from * tps..until * tps {
            s.step();
            for o in &mut s.orgs {
                o.energy = 1e12;
                if name != "closed" && o.k().class == Class::Furnace {
                    s.tally.consumed[Item::IronPlate as usize] += o.output;
                    o.output = 0;
                }
            }
            if t >= (until - 60) * tps {
                peak = peak.max(s.motes.len());
                let drills = s.orgs.iter().filter(|o| o.k().class == Class::Drill);
                stalled += drills.filter(|o| o.status == Status::OutputFull).count();
                n += 6;
            }
        }
        s.balance().unwrap();
        let fired: u64 = s.orgs.iter().filter(|o| o.kind == 3).map(|o| o.fired).sum();
        let rot: u32 = s.tally.rotted.iter().sum();
        out.push(json!({"phase": name, "plates_per_s": (fired - fired_from) as f64 / (until - from) as f64,
            "ground_end": peak, "drills_stalled": stalled as f64 / n as f64, "rotted": rot,
            "machines": s.orgs.len()}));
        from = until;
        fired_from = fired;
    }
    json!({"hold": hold, "phases": out})
}
