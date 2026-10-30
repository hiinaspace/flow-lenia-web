//! motes run <out-dir> [--seed S] [--cells N] [--steps S] [--frames F] [--side PX] [--phys file.json]
//!
//! Runs one world headless and writes a GIF, the final PNG, the world as
//! JSON, and a stats line per frame.

use std::path::PathBuf;
use std::time::Instant;

use motes::{Physics, World, render::render};

mod search;

pub fn arg<T: std::str::FromStr>(args: &[String], name: &str, default: T) -> T {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("search") => search::search(&args[1..]),
        _ => eprintln!(
            "usage: motes run <out-dir> [--seed S] [--cells N] [--steps S] [--frames F] [--side PX] [--phys file.json]"
        ),
    }
}

fn run(args: &[String]) {
    let out = PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out).unwrap();
    let phys: Physics = args
        .iter()
        .position(|a| a == "--phys")
        .and_then(|i| args.get(i + 1))
        .map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap())
        .unwrap_or_default();
    let seed: u64 = arg(args, "--seed", 1);
    let cells: usize = arg(args, "--cells", 200);
    let steps: u64 = arg(args, "--steps", 20000);
    let frames: u64 = arg(args, "--frames", 40);
    let side: usize = arg(args, "--side", 400);
    let mut w = World::new(phys, seed, cells, None);
    let gif = std::fs::File::create(out.join("world.gif")).unwrap();
    let mut enc = image::codecs::gif::GifEncoder::new_with_speed(gif, 10);
    enc.set_repeat(image::codecs::gif::Repeat::Infinite)
        .unwrap();
    let t0 = Instant::now();
    let e0 = w.total_energy();
    let every = (steps / frames).max(1);
    let mut stats = String::new();
    while w.steps < steps {
        w.step();
        if w.steps % every == 0 {
            let line = format!(
                "{{\"step\":{},\"cells\":{},\"births\":{},\"deaths\":{},\"energy\":{:.1},\"grown\":{:.1},\"heat\":{:.1},\"secs\":{:.1}}}",
                w.steps,
                w.cells.len(),
                w.ledger.births,
                w.ledger.deaths,
                w.total_energy(),
                w.ledger.grown,
                w.ledger.heat,
                t0.elapsed().as_secs_f32()
            );
            eprintln!("{line}");
            stats += &line;
            stats.push('\n');
            let img =
                image::RgbaImage::from_raw(side as u32, side as u32, render(&w, side)).unwrap();
            enc.encode_frame(image::Frame::from_parts(
                img,
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
            if w.cells.is_empty() {
                break;
            }
        }
    }
    drop(enc);
    let img = image::RgbaImage::from_raw(side as u32, side as u32, render(&w, side)).unwrap();
    img.save(out.join("final.png")).unwrap();
    std::fs::write(out.join("stats.jsonl"), stats).unwrap();
    std::fs::write(out.join("world.json"), serde_json::to_string(&w).unwrap()).unwrap();
    let e1 = w.total_energy();
    eprintln!(
        "done: {} steps in {:.1}s, energy {e0:.1} -> {e1:.1}, ledger residual {:.2e}",
        w.steps,
        t0.elapsed().as_secs_f32(),
        (e0 + w.ledger.grown - w.ledger.heat - e1) / e0
    );
}
