//! Soft presentation: sprung bodies driven by what the logistics did. It reads
//! the world and never writes to it, so both views show one identical trace.

use crate::{Carrier, Class, Status, TPS, World};

pub struct Ring {
    pub centre: [f32; 2],
    pub p: Vec<[f32; 2]>,
    v: Vec<[f32; 2]>,
    rest: Vec<[f32; 2]>,
}

impl Ring {
    fn new(centre: [f32; 2], radius: f32, lobes: u32, lobe: f32, n: usize) -> Self {
        let rest: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let r = radius * (1.0 + lobe * (a * lobes as f32).cos());
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        let p = rest
            .iter()
            .map(|r| [centre[0] + r[0], centre[1] + r[1]])
            .collect();
        Self {
            centre,
            p,
            v: vec![[0.0; 2]; n],
            rest,
        }
    }

    fn step(&mut self, breathe: f32, kick: f32) {
        let n = self.p.len();
        let old = self.p.clone();
        for i in 0..n {
            let (a, b) = (old[(i + n - 1) % n], old[(i + 1) % n]);
            let want = [
                self.centre[0] + self.rest[i][0] * (1.0 + breathe),
                self.centre[1] + self.rest[i][1] * (1.0 + breathe),
            ];
            for k in 0..2 {
                let neighbours = 0.5 * (a[k] + b[k]) - old[i][k];
                let f = 0.05 * (want[k] - old[i][k]) + 0.12 * neighbours;
                self.v[i][k] = (self.v[i][k] + f) * 0.86;
                self.v[i][k] += kick * self.rest[i][k];
                self.p[i][k] = old[i][k] + self.v[i][k];
            }
        }
    }
}

/// A two-lobed animal: the head follows the carrier and the tail is sprung on.
pub struct Critter {
    pub head: [f32; 2],
    pub tail: [f32; 2],
    v: [f32; 2],
}

pub struct Soft {
    pub machines: Vec<Ring>,
    pub sinks: Vec<Ring>,
    pub critters: Vec<Critter>,
    pub elbows: Vec<[f32; 2]>,
    fired: Vec<u64>,
    taken: Vec<u64>,
}

fn body(class: Class, centre: [f32; 2]) -> Ring {
    match class {
        Class::Drill => Ring::new(centre, 1.0, 5, 0.16, 24),
        Class::Furnace => Ring::new(centre, 1.05, 2, 0.05, 24),
        Class::Assembler => Ring::new(centre, 1.7, 3, 0.12, 32),
    }
}

impl Soft {
    pub fn new(w: &World) -> Self {
        Self {
            machines: w.machines.iter().map(|m| body(m.class, m.pos)).collect(),
            sinks: w
                .sinks
                .iter()
                .map(|s| Ring::new(s.pos, s.size * 0.75, 6, 0.1, 40))
                .collect(),
            critters: w.carriers.iter().map(new_critter).collect(),
            elbows: w
                .inserters
                .iter()
                .map(|i| [0.5 * (i.a[0] + i.b[0]), 0.5 * (i.a[1] + i.b[1])])
                .collect(),
            fired: vec![0; w.machines.len()],
            taken: vec![0; w.sinks.len()],
        }
    }

    pub fn step(&mut self, w: &World) {
        let t = w.tick as f32 / TPS as f32;
        for (i, m) in w.machines.iter().enumerate() {
            let kick = if m.fired != self.fired[i] { 0.09 } else { 0.0 };
            self.fired[i] = m.fired;
            let hum = if m.status == Status::Working {
                0.035 * (t * 5.0 + i as f32 * 1.7).sin() + 0.05 * m.fraction()
            } else {
                -0.05
            };
            self.machines[i].step(hum, kick);
        }
        for (i, s) in w.sinks.iter().enumerate() {
            let kick = if s.taken != self.taken[i] { 0.04 } else { 0.0 };
            self.taken[i] = s.taken;
            self.sinks[i].step(0.02 * (t * 1.3).sin(), kick);
        }
        for (i, c) in w.carriers.iter().enumerate() {
            let cr = &mut self.critters[i];
            cr.head = c.pos();
            let d = [cr.head[0] - cr.tail[0], cr.head[1] - cr.tail[1]];
            let l = d[0].hypot(d[1]).max(1e-3);
            for (k, dk) in d.iter().enumerate() {
                cr.v[k] = (cr.v[k] + 0.07 * (l - 0.9) * dk / l) * 0.8;
                cr.tail[k] += cr.v[k];
            }
        }
        for (i, ins) in w.inserters.iter().enumerate() {
            let r = ins.reach();
            let hand = [
                ins.a[0] + (ins.b[0] - ins.a[0]) * r,
                ins.a[1] + (ins.b[1] - ins.a[1]) * r,
            ];
            let mid = [0.5 * (ins.a[0] + ins.b[0]), 0.5 * (ins.a[1] + ins.b[1])];
            let want = [0.5 * (mid[0] + hand[0]), 0.5 * (mid[1] + hand[1])];
            for (e, w) in self.elbows[i].iter_mut().zip(want) {
                *e += (w - *e) * 0.12;
            }
        }
    }
}

fn new_critter(c: &Carrier) -> Critter {
    Critter {
        head: c.a,
        tail: [c.a[0] - 0.9, c.a[1]],
        v: [0.0; 2],
    }
}
