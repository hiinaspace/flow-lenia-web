//! What a search candidate is: a model family, its global rule, and the
//! model-level switches (forces, momentum, mixing, mutation). Every genome
//! maps to and from a vector in [0, 1]^d, so generic optimisers can drive it.

use serde::{Deserialize, Serialize};
use sim::{Config, Forces, Mixing, Mutation, Rule};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Family {
    /// One channel, k = 10, one global rule.
    Vanilla,
    /// Three channels, k = 15 large-map wiring, per-cell rule weights P.
    Multi,
}

impl Family {
    pub fn k(self) -> usize {
        match self {
            Family::Vanilla => 10,
            Family::Multi => 15,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Genome {
    pub family: Family,
    pub rule: Rule,
    pub theta_a: f32,
    pub dt: f32,
    /// Softmax mixing beta (multispecies only).
    pub beta: f32,
    pub mutation_p: f32,
    /// Momentum retained per step; 0 is plain Flow-Lenia.
    pub momentum: f32,
    /// Downward gravity (negative is up).
    pub gravity: f32,
    /// Pull to the centre (negative pushes out).
    pub pull: f32,
    /// Share of the area covered by the random initial patches; 1 is the
    /// reference's full-map seed.
    #[serde(default = "full")]
    pub fill: f32,
}

fn full() -> f32 {
    1.0
}

/// (lo, hi, log scale). Rule ranges follow `Rule::random`.
const KNOBS: [(f32, f32, bool); 8] = [
    (0.03, 1.0, true),   // fill
    (0.5, 6.0, true),    // theta_a
    (0.05, 0.4, false),  // dt
    (1.0, 1000.0, true), // beta
    (0.0, 0.2, false),   // mutation_p
    (0.0, 0.9, false),   // momentum (switch)
    (-0.4, 0.4, false),  // gravity (switch)
    (-0.3, 0.6, false),  // pull (switch)
];

/// Switch genes: values below this are off (0); above, they rescale over the range.
const SWITCH: f32 = 0.6;

fn lerp(lo: f32, hi: f32, log: bool, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if log {
        (lo.ln() + (hi.ln() - lo.ln()) * t).exp()
    } else {
        lo + (hi - lo) * t
    }
}

fn unlerp(lo: f32, hi: f32, log: bool, v: f32) -> f32 {
    let t = if log {
        (v.max(lo).ln() - lo.ln()) / (hi.ln() - lo.ln())
    } else {
        (v - lo) / (hi - lo)
    };
    t.clamp(0.0, 1.0)
}

fn switch_decode(lo: f32, hi: f32, t: f32) -> f32 {
    if t < SWITCH {
        0.0
    } else {
        lerp(lo, hi, false, (t - SWITCH) / (1.0 - SWITCH))
    }
}

fn switch_encode(lo: f32, hi: f32, v: f32) -> f32 {
    if v == 0.0 {
        SWITCH / 2.0
    } else {
        SWITCH + (1.0 - SWITCH) * unlerp(lo, hi, false, v)
    }
}

impl Genome {
    /// The reference-style random rule, plus defaults for the switches.
    pub fn random(family: Family, seed: u64) -> Self {
        Self {
            family,
            rule: Rule::random(seed, family.k()),
            theta_a: if family == Family::Multi { 2.0 } else { 1.0 },
            dt: 0.2,
            beta: 1000.0,
            mutation_p: if family == Family::Multi { 0.05 } else { 0.0 },
            momentum: 0.0,
            gravity: 0.0,
            pull: 0.0,
            fill: 1.0,
        }
    }

    pub fn dims(family: Family) -> usize {
        1 + family.k() * 13 + KNOBS.len()
    }

    pub fn to_vec(&self) -> Vec<f32> {
        let r = &self.rule;
        let mut v = vec![unlerp(2.0, 25.0, false, r.big_r)];
        for i in 0..r.k() {
            v.push(unlerp(0.2, 1.0, false, r.r[i]));
            v.push(unlerp(0.05, 0.5, false, r.m[i]));
            v.push(unlerp(0.001, 0.18, false, r.s[i]));
            v.push(unlerp(0.01, 1.0, false, r.h[i]));
            for j in 0..3 {
                v.push(unlerp(0.0, 1.0, false, r.a[i][j]));
                v.push(unlerp(0.001, 1.0, false, r.b[i][j]));
                v.push(unlerp(0.01, 0.5, false, r.w[i][j]));
            }
        }
        let vals = [
            self.fill,
            self.theta_a,
            self.dt,
            self.beta,
            self.mutation_p,
            self.momentum,
            self.gravity,
            self.pull,
        ];
        for (i, (&(lo, hi, log), &x)) in KNOBS.iter().zip(&vals).enumerate() {
            v.push(if i >= 5 {
                switch_encode(lo, hi, x)
            } else {
                unlerp(lo, hi, log, x)
            });
        }
        v
    }

    pub fn from_vec(family: Family, v: &[f32]) -> Self {
        assert_eq!(v.len(), Self::dims(family));
        let k = family.k();
        let mut it = v.iter().copied();
        let mut next = || it.next().unwrap();
        let big_r = lerp(2.0, 25.0, false, next());
        let mut rule = Rule {
            big_r,
            r: vec![],
            m: vec![],
            s: vec![],
            h: vec![],
            a: vec![],
            b: vec![],
            w: vec![],
        };
        for _ in 0..k {
            rule.r.push(lerp(0.2, 1.0, false, next()));
            rule.m.push(lerp(0.05, 0.5, false, next()));
            rule.s.push(lerp(0.001, 0.18, false, next()));
            rule.h.push(lerp(0.01, 1.0, false, next()));
            let (mut a, mut b, mut w) = ([0f32; 3], [0f32; 3], [0f32; 3]);
            for j in 0..3 {
                a[j] = lerp(0.0, 1.0, false, next());
                b[j] = lerp(0.001, 1.0, false, next());
                w[j] = lerp(0.01, 0.5, false, next());
            }
            rule.a.push(a);
            rule.b.push(b);
            rule.w.push(w);
        }
        let mut knob = |i: usize| {
            let (lo, hi, log) = KNOBS[i];
            let t = next();
            if i >= 5 {
                switch_decode(lo, hi, t)
            } else {
                lerp(lo, hi, log, t)
            }
        };
        let fill = knob(0);
        Self {
            family,
            rule,
            fill,
            theta_a: knob(1),
            dt: knob(2),
            beta: knob(3),
            mutation_p: knob(4),
            momentum: knob(5),
            gravity: knob(6),
            pull: knob(7),
        }
    }

    pub fn config(&self) -> Config {
        let mut cfg = match self.family {
            Family::Vanilla => Config::vanilla(&[vec![10]]),
            Family::Multi => Config {
                mixing: Mixing::Softmax(self.beta),
                ..Config::multispecies(&Config::large_map_matrix())
            },
        };
        cfg.theta_a = self.theta_a;
        cfg.dt = self.dt;
        cfg.border = sim::Border::Torus;
        cfg
    }

    pub fn forces(&self) -> Forces {
        Forces {
            gravity: [0.0, self.gravity],
            pull: self.pull,
            momentum: self.momentum,
            ..Default::default()
        }
    }

    pub fn mutation(&self) -> Mutation {
        Mutation {
            p: if self.family == Family::Multi {
                self.mutation_p
            } else {
                0.0
            },
            size: 10,
            ..Default::default()
        }
    }

    /// Short stable id: FNV-1a of the JSON encoding.
    pub fn hash(&self) -> String {
        let json = serde_json::to_string(self).unwrap();
        format!("{:016x}", fnv1a(json.as_bytes()))
    }
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Seed for replicate `i` of stream `stream` (Catagolue-style: a hit is
/// stored as (genome hash, stream, index), never as a state).
pub fn seed_for(stream: &str, i: u64) -> u64 {
    fnv1a(format!("{stream}#{i}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_round_trip() {
        for family in [Family::Vanilla, Family::Multi] {
            let mut g = Genome::random(family, 3);
            g.momentum = 0.5;
            g.gravity = 0.0;
            g.pull = -0.1;
            let v = g.to_vec();
            assert_eq!(v.len(), Genome::dims(family));
            let back = Genome::from_vec(family, &v);
            let v2 = back.to_vec();
            for (a, b) in v.iter().zip(&v2) {
                assert!((a - b).abs() < 1e-4, "{a} vs {b}");
            }
            assert_eq!(back.gravity, 0.0);
            assert!((back.momentum - 0.5).abs() < 1e-4);
        }
    }
}
