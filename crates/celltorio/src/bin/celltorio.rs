//! celltorio check | sweep | bench | still <out.png> | video <out.mp4> [scene]
//!
//! `check` runs the worked-number gates, `sweep` tries the physical channel
//! across softness settings, and `video` needs ffmpeg on the path.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

use celltorio::render::{Canvas, Style, draw};
use celltorio::scenes::{
    BeltReport, Check, add_city, belt_report, burner_city, checks, pollution_profile,
};
use celltorio::soft::Soft;
use celltorio::{Act, Channel, TPS, World};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(),
        Some("sweep") => sweep(),
        Some("bench") => bench(),
        Some("swap") => swap(),
        Some("poll") => {
            for cell in [32.0, 8.0, 2.0] {
                for (t, total, row) in pollution_profile(cell) {
                    let r: Vec<String> = row.iter().map(|v| format!("{v:.1}")).collect();
                    println!("cell {cell} t {t} total {total:.1} [{}]", r.join(", "));
                }
            }
        }
        Some("still") => still(&args[1], args.get(2).map_or(120.0, |s| s.parse().unwrap())),
        Some("video") => video(&args[1], args.get(2).map_or("baseline", String::as_str)),
        _ => eprintln!(
            "celltorio check | sweep | bench | still <out.png> [t] | video <out.mp4> [scene]"
        ),
    }
}

fn check() {
    let all: Vec<Check> = checks();
    for c in &all {
        println!(
            "{} {:<46} got {:>10.4}  want {:>10.4} +- {}",
            if c.pass() { "ok  " } else { "FAIL" },
            c.name,
            c.got,
            c.want,
            c.tol
        );
    }
    println!(
        "{} of {} pass",
        all.iter().filter(|c| c.pass()).count(),
        all.len()
    );
}

fn gates(r: &BeltReport) -> [(&'static str, bool); 5] {
    [
        ("arrival", (r.head_arrival - 10.6).abs() <= 0.5),
        ("saturated", (r.saturated as i64 - 80).abs() <= 4),
        ("released", (r.released as i64 - 15).abs() <= 2),
        ("lane", r.max_lateral <= 0.25),
        ("stall", (r.inserter_stall - 96.0).abs() <= 5.0),
    ]
}

/// Which softness settings can still carry logistics? One line of JSON per setting.
fn sweep() {
    for width in [0.0f32, 0.1, 0.25, 0.5, 1.0] {
        for stiffness in [1.0f32, 0.6, 0.3, 0.15, 0.07] {
            for drag in [1.0f32, 0.3, 0.1, 0.03] {
                let lane = 0.05;
                let r = belt_report(Some(Channel {
                    width,
                    stiffness,
                    drag,
                    lane,
                }));
                let g = gates(&r);
                println!(
                    "{}",
                    json!({"width": width, "stiffness": stiffness, "drag": drag,
                        "arrival": r.head_arrival, "saturated": r.saturated, "released": r.released,
                        "lateral": r.max_lateral, "min_gap": r.min_gap, "stall": r.inserter_stall,
                        "items": r.inserter_items, "pass": g.iter().all(|x| x.1),
                        "fails": g.iter().filter(|x| !x.1).map(|x| x.0).collect::<Vec<_>>()})
                );
            }
        }
    }
}

/// Put a physical channel on the city's copper line with everything else fixed.
fn swap() {
    let settings = [
        ("discrete", None),
        (
            "firm",
            Some(Channel {
                width: 0.0,
                stiffness: 1.0,
                drag: 1.0,
                lane: 0.05,
            }),
        ),
        (
            "in band",
            Some(Channel {
                width: 0.25,
                stiffness: 0.3,
                drag: 0.1,
                lane: 0.05,
            }),
        ),
        (
            "low drag",
            Some(Channel {
                width: 0.25,
                stiffness: 0.3,
                drag: 0.03,
                lane: 0.05,
            }),
        ),
        (
            "mushy",
            Some(Channel {
                width: 0.5,
                stiffness: 0.07,
                drag: 0.3,
                lane: 0.05,
            }),
        ),
        (
            "wide",
            Some(Channel {
                width: 1.0,
                stiffness: 1.0,
                drag: 1.0,
                lane: 0.05,
            }),
        ),
    ];
    for (name, ch) in settings {
        let mut c = burner_city(0.0, 2.0, 200_000);
        let belt = c.p.copper_belt;
        c.w.belts[belt].channel = ch;
        for _ in 0..(180.0 * TPS) as u64 {
            c.w.step();
        }
        let a = c.w.sinks[c.p.lab].taken;
        for _ in 0..(600.0 * TPS) as u64 {
            c.w.step();
        }
        let rate = (c.w.sinks[c.p.lab].taken - a) as f64 / 600.0;
        c.w.balance().unwrap();
        // Shut the lab and hold it: when does the copper smelter finally feel it?
        let shut = c.w.tick;
        c.w.sinks[c.p.lab].open = false;
        let furnaces: Vec<usize> = (0..c.w.machines.len())
            .filter(|&m| c.w.machines[m].recipe.name == "copper plate")
            .collect();
        for _ in 0..(3000.0 * TPS) as u64 {
            c.w.step();
        }
        let felt = furnaces
            .iter()
            .map(|&m| c.w.machines[m].last_fired)
            .max()
            .unwrap();
        c.w.balance().unwrap();
        println!(
            "{}",
            json!({"setting": name, "packs_per_s": rate, "held_when_full": c.w.belts[belt].items.len(),
                "smelter_stops_after_s": felt.saturating_sub(shut) as f64 / TPS})
        );
    }
}

fn bench() {
    // One crowded queue, the worst case for a physical belt: 40,000 items jammed.
    for channel in [
        None,
        Some(Channel {
            width: 0.25,
            stiffness: 0.3,
            drag: 0.1,
            lane: 0.05,
        }),
    ] {
        let mut w = World::new([104.0, 104.0]);
        let mut path = vec![];
        for row in 0..100 {
            let (x0, x1) = if row % 2 == 0 {
                (2.0, 102.0)
            } else {
                (102.0, 2.0)
            };
            path.push([x0, 2.0 + row as f32]);
            path.push([x1, 2.0 + row as f32]);
        }
        let b = w.belt(&path);
        w.belts[b].channel = channel;
        w.pack(b, celltorio::Item::Coal);
        w.belts[b].blocked = true;
        w.freeze();
        let n = w.belts[b].items.len();
        let t = Instant::now();
        for _ in 0..120 {
            w.step();
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 120.0;
        println!(
            "{}",
            json!({"queue": channel.is_some(), "items": n, "ms_per_tick": ms})
        );
    }
    for side in [1usize, 3, 10, 32] {
        let mut w = World::new([62.0 * side as f32, 36.0 * side as f32]);
        for y in 0..side {
            for x in 0..side {
                add_city(&mut w, 62.0 * x as f32, 36.0 * y as f32, 1_000_000);
            }
        }
        w.freeze();
        for _ in 0..3600 {
            w.step();
        }
        let items: usize = w.belts.iter().map(|b| b.items.len()).sum();
        let t = Instant::now();
        for _ in 0..600 {
            w.step();
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 600.0;
        let mut soft = Soft::new(&w);
        let t = Instant::now();
        for _ in 0..60 {
            soft.step(&w);
        }
        let soft_ms = t.elapsed().as_secs_f64() * 1000.0 / 60.0;
        let parts = w.machines.len() + w.inserters.len() + w.belts.len() + w.carriers.len();
        println!(
            "{}",
            json!({"cities": side * side, "entities": parts, "belt_items": items,
                "field_cells": w.field.w * w.field.h, "ms_per_tick": ms, "soft_ms_per_tick": soft_ms, "ticks_per_s": 1000.0 / ms,
                "realtime_x": 1000.0 / ms / TPS})
        );
    }
}

fn scene(name: &str) -> (World, f64, u64) {
    let mut c = burner_city(0.0, 2.0, 200_000);
    let s = TPS as u64;
    let mut at = |t: u64, a: Act| c.w.events.push((t * s, a));
    let (seconds, every) = match name {
        // Start cold, watch it fill and settle, with nothing scripted.
        "baseline" => (180.0, 2),
        // Coal drills stop, and everything burner-driven goes dark in turn.
        "coal-cut" => {
            for d in &c.p.coal_drills {
                at(120, Act::Enable(*d, false));
                at(360, Act::Enable(*d, true));
            }
            (540.0, 8)
        }
        // The lab stops taking science, and back-pressure runs up the chain.
        "lab-shut" => {
            at(120, Act::Sink(c.p.lab, false));
            at(300, Act::Sink(c.p.lab, true));
            (420.0, 8)
        }
        // The animal stops, and only the assembler it feeds starves.
        "carrier-stop" => {
            at(120, Act::Carrier(c.p.carrier, false));
            at(240, Act::Carrier(c.p.carrier, true));
            (360.0, 6)
        }
        _ => panic!("unknown scene {name}"),
    };
    (c.w, seconds, every)
}

fn hud(c: &mut Canvas, w: &World, label: &str) {
    let packs = w.sinks.first().map_or(0, |s| s.taken);
    let line = format!(
        "{label}  T={:.0}S  PACKS={packs}  POLLUTION={:.0}",
        w.tick as f64 / TPS,
        w.field.total()
    );
    c.text(7, 7, 2, &line, [0.0; 3]);
    c.text(6, 6, 2, &line, [0.95; 3]);
}

fn still(out: &str, t: f64) {
    let (mut w, _, _) = scene("baseline");
    let mut soft = Soft::new(&w);
    for _ in 0..(t * TPS) as u64 {
        w.step();
        soft.step(&w);
    }
    w.balance().unwrap();
    let mut img = image::RgbImage::new(960 * 2, 576);
    for (k, style) in [Style::Machine, Style::Organism].into_iter().enumerate() {
        let mut c = Canvas::new([60.0, 36.0], 16.0);
        draw(&mut c, &w, &soft, style);
        for (i, p) in c.rgb8().as_chunks::<3>().0.iter().enumerate() {
            img.put_pixel(
                (i % c.w + k * c.w) as u32,
                (i / c.w) as u32,
                image::Rgb([p[0], p[1], p[2]]),
            );
        }
    }
    img.save(out).unwrap();
}

/// Machine view on top, organism view below, the same trace in both.
fn video(out: &str, name: &str) {
    let (mut w, seconds, every) = scene(name);
    let mut soft = Soft::new(&w);
    let (cw, ch) = (960usize, 576usize);
    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
        ])
        .arg(format!("{cw}x{}", ch * 2))
        .args([
            "-r", "30", "-i", "-", "-c:v", "libx264", "-crf", "24", "-preset", "medium",
            "-pix_fmt", "yuv420p",
        ])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("ffmpeg");
    let pipe = ff.stdin.as_mut().unwrap();
    let mut a = Canvas::new([60.0, 36.0], 16.0);
    let mut b = Canvas::new([60.0, 36.0], 16.0);
    for t in 0..(seconds * TPS) as u64 {
        w.step();
        soft.step(&w);
        if t % every == 0 {
            draw(&mut a, &w, &soft, Style::Machine);
            hud(&mut a, &w, "MACHINE");
            draw(&mut b, &w, &soft, Style::Organism);
            hud(&mut b, &w, "ORGANISM");
            pipe.write_all(&a.rgb8()).unwrap();
            pipe.write_all(&b.rgb8()).unwrap();
        }
    }
    drop(ff.stdin.take());
    ff.wait().unwrap();
    w.balance().unwrap();
    println!(
        "{}",
        json!({"scene": name, "packs": w.sinks[0].taken, "pollution": w.field.total(), "seconds": seconds})
    );
}
