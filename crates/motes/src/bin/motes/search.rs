//! motes search <dir> [--random] [--hours H] [--batch B] [--pilot P] [--steps S]
//!
//! MAP-Elites over world physics and environment structure (the economy is
//! frozen at its defaults, so the search can't buy liveliness with free food
//! or free motion). Each candidate is a world of random cells run for a
//! burn-in, then measured over a window. Grid: jet speed x phenotype count.
//! `--random` is the same-budget control. Every evaluation goes to
//! evals.jsonl; archive.json keeps the best per cell; thumbs/ holds renders
//! of archive entries.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use motes::{Metrics, Physics, Rng, World, render::render, score};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::arg;

const GRID: usize = 16;

/// Searched knobs: (name, lo, hi, log).
const KNOBS: [(&str, f32, f32, bool); 6] = [
    ("drag_n", 0.2, 5.0, true),
    ("drag_ratio", 0.03, 1.0, true), // drag_t / drag_n
    ("collide_k", 4.0, 60.0, true),
    ("food_diffusion", 0.0, 2.0, false),
    ("patchiness", 0.0, 1.0, false),
    ("mutation", 0.01, 0.25, true),
];

fn decode(v: &[f32]) -> Physics {
    let k = |i: usize| {
        let (_, lo, hi, log) = KNOBS[i];
        let t = v[i].clamp(0.0, 1.0);
        if log {
            (lo.ln() + (hi.ln() - lo.ln()) * t).exp()
        } else {
            lo + (hi - lo) * t
        }
    };
    let drag_n = k(0);
    Physics {
        drag_n,
        drag_t: drag_n * k(1),
        collide_k: k(2),
        food_diffusion: k(3),
        patchiness: k(4),
        mutation: k(5),
        ..Default::default()
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Eval {
    pub index: u64,
    pub origin: String,
    pub v: Vec<f32>,
    pub seed: u64,
    pub phys: Physics,
    pub metrics: Metrics,
    pub score: f32,
    pub cell: Option<(usize, usize)>,
    pub secs: f32,
}

#[derive(Serialize, Deserialize, Default)]
struct Archive {
    /// "x,y" -> (eval index, score)
    cells: HashMap<String, (u64, f32)>,
}

fn cell_of(m: &Metrics) -> Option<(usize, usize)> {
    if score(m) <= 0.0 {
        return None;
    }
    // Speed on a log scale from 0.01 to 0.5 body radii per time; phenotypes
    // on a log scale from 1 to 54 (every bin of the 3x3x3x2 key).
    let x = ((m.speed.max(0.01) / 0.01).ln() / 50f32.ln() * GRID as f32)
        .clamp(0.0, GRID as f32 - 1.0) as usize;
    let y = (m.phenotypes.max(1.0).ln() / 54f32.ln() * GRID as f32).clamp(0.0, GRID as f32 - 1.0)
        as usize;
    Some((x, y))
}

fn evaluate(index: u64, origin: &str, v: Vec<f32>, steps: u64, thumbs: &Path) -> Eval {
    let phys = decode(&v);
    let seed = 0x5eed ^ index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let t = Instant::now();
    let mut w = World::new(phys.clone(), seed, 300, None);
    for _ in 0..steps {
        w.step();
        if w.cells.is_empty() || w.cells.len() + 1 >= w.phys.max_cells {
            break;
        }
    }
    let metrics = w.measure(steps, 12);
    let s = score(&metrics);
    let cell = cell_of(&metrics);
    if s > 0.0 {
        let img = image::RgbaImage::from_raw(256, 256, render(&w, 256)).unwrap();
        let _ = img.save(thumbs.join(format!("{index}.png")));
        let _ = std::fs::write(
            thumbs.join(format!("{index}.json")),
            serde_json::to_string(&w).unwrap(),
        );
    }
    Eval {
        index,
        origin: origin.into(),
        v,
        seed,
        phys,
        metrics,
        score: s,
        cell,
        secs: t.elapsed().as_secs_f32(),
    }
}

pub fn search(args: &[String]) {
    let dir = PathBuf::from(&args[0]);
    let random_only = args.iter().any(|a| a == "--random");
    let hours: f32 = arg(args, "--hours", 1.0);
    let batch: usize = arg(args, "--batch", 16);
    let pilot: u64 = arg(args, "--pilot", 64);
    let steps: u64 = arg(args, "--steps", 6000);
    let disk_gb: f32 = arg(args, "--disk-gb", 2.0);
    let thumbs = dir.join("thumbs");
    std::fs::create_dir_all(&thumbs).unwrap();
    let mut evals: Vec<Eval> = std::fs::read_to_string(dir.join("evals.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let mut archive = Archive::default();
    for e in &evals {
        if let Some((x, y)) = e.cell {
            let k = format!("{x},{y}");
            if archive.cells.get(&k).is_none_or(|c| e.score > c.1) {
                archive.cells.insert(k, (e.index, e.score));
            }
        }
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("evals.jsonl"))
        .unwrap();
    let mut rng = Rng(0xabcd ^ evals.len() as u64 ^ (random_only as u64) << 40);
    let start = Instant::now();
    eprintln!(
        "{}: resuming at {} evals, {} cells",
        dir.display(),
        evals.len(),
        archive.cells.len()
    );
    while start.elapsed().as_secs_f32() < hours * 3600.0 {
        let base = evals.len() as u64;
        let jobs: Vec<(u64, String, Vec<f32>)> = (0..batch as u64)
            .map(|i| {
                let idx = base + i;
                if random_only || idx < pilot || archive.cells.is_empty() || rng.f32() < 0.15 {
                    (
                        idx,
                        "random".to_string(),
                        (0..KNOBS.len()).map(|_| rng.f32()).collect(),
                    )
                } else {
                    let keys: Vec<&String> = archive.cells.keys().collect();
                    let k = keys[(rng.f32() * keys.len() as f32) as usize % keys.len()];
                    let parent = &evals[archive.cells[k].0 as usize];
                    let v = parent
                        .v
                        .iter()
                        .map(|x| (x + 0.1 * rng.normal()).clamp(0.0, 1.0))
                        .collect();
                    (idx, "mutant".to_string(), v)
                }
            })
            .collect();
        let results: Vec<Eval> = jobs
            .into_par_iter()
            .map(|(i, o, v)| evaluate(i, &o, v, steps, &thumbs))
            .collect();
        for e in results {
            writeln!(out, "{}", serde_json::to_string(&e).unwrap()).unwrap();
            if !random_only && let Some((x, y)) = e.cell {
                let k = format!("{x},{y}");
                if archive.cells.get(&k).is_none_or(|c| e.score > c.1) {
                    archive.cells.insert(k, (e.index, e.score));
                }
            }
            evals.push(e);
        }
        std::fs::write(
            dir.join("archive.json"),
            serde_json::to_string(&archive).unwrap(),
        )
        .unwrap();
        let best = evals.iter().map(|e| e.score).fold(0f32, f32::max);
        let alive = evals
            .iter()
            .rev()
            .take(batch)
            .filter(|e| e.score > 0.0)
            .count();
        eprintln!(
            "[{:.2}h] {} evals, {} cells, best {best:.3}, last batch alive {alive}/{batch}, {:.1}s/batch",
            start.elapsed().as_secs_f32() / 3600.0,
            evals.len(),
            archive.cells.len(),
            evals
                .iter()
                .rev()
                .take(batch)
                .map(|e| e.secs)
                .fold(0f32, f32::max)
        );
        let used: u64 = std::fs::read_dir(&thumbs)
            .map(|d| {
                d.flatten()
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum()
            })
            .unwrap_or(0);
        if used as f32 > disk_gb * 1e9 {
            eprintln!("disk cap reached");
            break;
        }
        let _ = std::fs::write(dir.join("heartbeat"), b"");
    }
}
