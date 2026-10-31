//! motes roles <out-dir> --resident plant,grazer --invader biter [--phys file.json]
//!     [--seed S] [--cells N] [--rare N] [--burn S] [--steps S] [--every K]
//!
//! Do hand-made roles coexist, with evolution off? Residents settle for
//! `--burn` steps, then `--rare` invaders arrive, and role counts are logged.
//! Mutation is forced to zero; only the neutral hue still drifts.

use std::io::Write;
use std::path::PathBuf;

use motes::{GENES, Genome, Physics, World};

use crate::arg;

/// n_mem, radius, n_int, stiffness, pressure, thrust, jet_dir, chemotaxis,
/// muscle amp, freq, waves, uptake, divide_at, bite, hue, drive.
const ROLES: [(&str, [f32; GENES]); 3] = [
    (
        "plant",
        [
            20.0, 9.0, 2.0, 15.0, 3.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.5, 4.0, 0.0, 0.33, 0.0,
        ],
    ),
    (
        "grazer",
        [
            8.0, 4.0, 0.0, 15.0, 3.0, 0.0, 0.0, 3.0, 0.0, 1.0, 0.0, 1.5, 2.0, 0.0, 0.6, 5.0,
        ],
    ),
    (
        "biter",
        [
            10.0, 6.0, 1.0, 15.0, 3.0, 0.0, 0.0, 3.0, 0.0, 1.0, 0.0, 0.4, 2.5, 2.0, 0.0, 5.0,
        ],
    ),
];

fn genome(name: &str) -> Genome {
    let (_, v) = ROLES
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("unknown role {name}"));
    Genome::from_values(v)
}

/// Which role a cell belongs to, ignoring the drifting hue.
fn role_of(g: &Genome) -> &'static str {
    ROLES
        .iter()
        .min_by(|a, b| {
            let d =
                |(_, v): &(&str, [f32; GENES])| (g.get(1) - v[1]).abs() + (g.get(13) - v[13]).abs();
            d(a).partial_cmp(&d(b)).unwrap()
        })
        .unwrap()
        .0
}

fn drop_in(w: &mut World, name: &str, n: usize) {
    for _ in 0..n {
        let g = genome(name);
        let at = [w.rng.f32() * w.phys.size, w.rng.f32() * w.phys.size];
        let energy = g.n_particles() as f64 * w.phys.body_cost as f64;
        w.spawn(g, at, 1.0, energy, 0, 0);
    }
}

pub fn roles(args: &[String]) {
    let out = PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out).unwrap();
    let mut phys: Physics = args
        .iter()
        .position(|a| a == "--phys")
        .and_then(|i| args.get(i + 1))
        .map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap())
        .unwrap_or_default();
    phys.mutation = 0.0;
    let seed: u64 = arg(args, "--seed", 1);
    let cells: usize = arg(args, "--cells", 150);
    let rare: usize = arg(args, "--rare", 20);
    let burn: u64 = arg(args, "--burn", 30_000);
    let steps: u64 = arg(args, "--steps", 110_000);
    let every: u64 = arg(args, "--every", 2000);
    let resident = arg(args, "--resident", "plant".to_string());
    let invader = arg(args, "--invader", String::new());
    let residents: Vec<&str> = resident.split(',').collect();
    let invaders: Vec<&str> = invader.split(',').filter(|s| !s.is_empty()).collect();

    let mut w = World::new(phys, seed, 0, None);
    // A lean start, so the dish doesn't boom into the population cap on its
    // initial stock before anything has competed.
    for f in &mut w.food {
        *f *= 0.1;
    }
    for r in &residents {
        drop_in(&mut w, r, cells / residents.len());
    }
    let mut traj = std::fs::File::create(out.join("trajectory.jsonl")).unwrap();
    while w.steps < steps && !w.cells.is_empty() {
        w.step();
        if w.steps == burn {
            for i in &invaders {
                drop_in(&mut w, i, rare);
            }
        }
        if w.steps.is_multiple_of(every) {
            let mut counts = serde_json::Map::new();
            for (name, _) in &ROLES {
                let n = w
                    .cells
                    .iter()
                    .filter(|c| role_of(&c.genome) == *name)
                    .count();
                counts.insert(name.to_string(), n.into());
            }
            let line = serde_json::json!({
                "step": w.steps, "cells": w.cells.len(), "counts": counts,
                "food": w.food.iter().sum::<f32>() / w.food.len() as f32,
                "grazed": w.ledger.grazed, "bitten": w.ledger.bitten,
                "births": w.ledger.births, "deaths": w.ledger.deaths, "kills": w.ledger.kills,
            });
            writeln!(traj, "{line}").unwrap();
        }
    }
    std::fs::write(out.join("final.json"), serde_json::to_string(&w).unwrap()).unwrap();
}
