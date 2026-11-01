//! celltorio check | sweep | bench | still <out.png> | video <out.mp4> [scene]
//!
//! `check` runs the worked-number gates, `sweep` tries the physical channel
//! across softness settings, and `video` needs ffmpeg on the path.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

use celltorio::brain::{Brain, Chemotaxis, Colony, Planner};
use celltorio::render::{Canvas, Style, draw};
use celltorio::scenes::{
    BeltReport, Check, add_city, belt_report, burner_city, checks, pollution_profile,
};
use celltorio::soft::Soft;
use celltorio::sprawl::{Sprawl, TECHS, big_garden, frontier, garden};
use celltorio::sprawl_draw::{Backdrop, draw as draw_sprawl};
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
        Some("sprawl") => sprawl(&args[1..]),
        Some("video") => video(&args[1], args.get(2).map_or("baseline", String::as_str)),
        _ => eprintln!(
            "celltorio check | sweep | bench | still <out.png> [t] | video <out.mp4> [scene]"
        ),
    }
}

/// sprawl run <seconds> [seed] | still <out.png> <seconds> [seed] | video <out.mp4> <scene> [seed]
fn sprawl(args: &[String]) {
    let seed = |i: usize| args.get(i).map_or(1, |s| s.parse().unwrap());
    let make = if std::env::var_os("SPRAWL_BIG").is_some() {
        big_garden
    } else {
        garden
    };
    match args.first().map(String::as_str) {
        Some("run") => {
            let mut s = make(seed(2));
            let seconds: u64 = args[1].parse().unwrap();
            let mut last = 0;
            let t0 = Instant::now();
            for t in 1..=seconds * TPS as u64 {
                s.step();
                if t % (30 * TPS as u64) == 0 {
                    s.balance().unwrap();
                    let taken = s.labs[0].taken;
                    println!(
                        "{}",
                        json!({"t": t / TPS as u64, "counts": s.counts(), "seeds": s.seeds.len(), "tips": s.tips.len(),
                            "motes": s.motes.len(), "packs_per_s": (taken - last) as f64 / 30.0, "taken": taken,
                            "vein": s.vein_length(0.06), "mst": s.mst(), "ms_per_tick": t0.elapsed().as_secs_f64() * 1000.0 / t as f64})
                    );
                    last = taken;
                }
            }
            println!(
                "{}",
                json!({"clog": s.tally.deaths_clog, "starve": s.tally.deaths_starve, "empty": s.tally.deaths_empty,
                    "births": s.tally.births, "seeds_lost": s.tally.seeds_lost, "rotted": s.tally.rotted})
            );
        }
        Some("still") => {
            let mut s = make(seed(3));
            let seconds: u64 = args[2].parse().unwrap();
            for _ in 0..seconds * TPS as u64 {
                s.step();
            }
            let mut c = Canvas::new(s.size, 14.0);
            let bg = Backdrop::new(&c);
            draw_sprawl(&mut c, &bg, &s);
            image::save_buffer(
                &args[1],
                &c.rgb8(),
                c.w as u32,
                c.h as u32,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        }
        Some("check") => sprawl_check(),
        Some("frontier") => sprawl_frontier(&args[1..]),
        Some("belts") => sprawl_belts(&args[1..]),
        // sprawl tune <dir> <generations> <candidates> <seeds each> <threads>
        Some("tune") => celltorio::tune::search(
            &args[1],
            args[2].parse().unwrap(),
            args[3].parse().unwrap(),
            args[4].parse().unwrap(),
            args[5].parse().unwrap(),
        ),
        // sprawl compare <settings.json> <out.jsonl> <first seed> <seeds> <threads> <seconds>
        Some("compare") => celltorio::tune::compare(
            &args[1],
            &args[2],
            args[3].parse().unwrap(),
            args[4].parse().unwrap(),
            args[5].parse().unwrap(),
            args[6].parse().unwrap(),
        ),
        Some("fixture") => {
            for hold in [false, true] {
                println!("{}", celltorio::sprawl::fixture::hold_fixture(hold));
            }
        }
        Some("lanes") => sprawl_lanes(args[1].parse().unwrap()),
        Some("video") => sprawl_video(&args[1], &args[2], seed(3)),
        _ => eprintln!("sprawl run | still | video"),
    }
}

fn colony(who: &str, seed: u64) -> Colony {
    let mut s = frontier(seed);
    if let Ok(file) = std::env::var("SPRAWL_PARAMS") {
        let text = std::fs::read_to_string(file).unwrap();
        s.params = celltorio::tune::from_json(&serde_json::from_str(&text).unwrap());
    }
    if let Ok(text) = std::env::var("SPRAWL_LAB") {
        s.enable_labs(celltorio::sprawl::labs::LabConfig::parse(&text), seed);
    }
    if std::env::var_os("SPRAWL_NO_KILLERS").is_some() {
        s.params.waste_per_30s = u32::MAX;
    }
    if let Ok(name) = std::env::var("SPRAWL_BITERS") {
        let setting = celltorio::sprawl::biters::Setting::named(&name).expect("biter setting");
        s.add_nests(setting, seed);
    }
    let mut brains: Vec<Option<Box<dyn Brain>>> = vec![];
    if who.starts_with("trunks") || who.starts_with("tunnels") {
        s.add_player([100.0, 60.0], "planner");
        brains.push(Some(celltorio::brain_belts::fit(&mut s, who)));
    }
    if who == "planner" || who == "both" {
        s.add_player([100.0, 60.0], "planner");
        brains.push(Some(Box::new(Planner)));
    }
    if who == "chemotaxis" || who == "both" {
        s.add_player([96.0, 64.0], "chemotaxis");
        brains.push(Some(Box::new(Chemotaxis::new(seed as u32 + 7))));
    }
    Colony { s, brains }
}

fn colony_line(s: &Sprawl, last_taken: u64, every: u64) -> serde_json::Value {
    let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
    let rot: u32 = s.tally.rotted.iter().sum();
    let made: u32 = s.tally.created.iter().sum();
    json!({"t": s.tick / TPS as u64, "counts": s.counts(), "labs": s.labs.len(), "seeds": s.seeds.len(), "killers": s.killers.len(),
        "motes": s.motes.len(), "packs_per_s": (taken - last_taken) as f64 / every as f64, "taken": taken,
        "rot": rot as f64 / made.max(1) as f64, "killed": s.tally.deaths_killed.iter().sum::<u32>(), "casts": s.casts.iter().sum::<u32>(),
        "tech": s.research.log.iter().map(|(t, i)| format!("{}@{}", TECHS[*i].name, t / TPS as u64)).collect::<Vec<_>>()})
}

/// One colony, a line every 30 s and every machine biters killed at the end. With no
/// nests it still reports the pollution where the nests would stand.
fn biter_run(seconds: u64, name: &str, seed: u64) {
    use celltorio::sprawl::biters::{SITES, Setting, correlation};
    let mut c = colony("planner", seed);
    if let Some(setting) = Setting::named(name) {
        c.s.add_nests(setting, seed);
    }
    let mut last_trail: Vec<f32> = vec![];
    for t in 1..=seconds * TPS as u64 {
        c.step();
        if t % (30 * TPS as u64) != 0 {
            continue;
        }
        let s = &c.s;
        s.balance().unwrap();
        // Stills to look at without rendering a whole video.
        if let Ok(dir) = std::env::var("SPRAWL_STILLS")
            && t % (150 * TPS as u64) == 0
        {
            let mut canvas = Canvas::new(s.size, 8.0);
            let bg = Backdrop::new(&canvas);
            draw_sprawl(&mut canvas, &bg, s);
            image::save_buffer(
                format!("{dir}/{name}_s{seed}_t{:04}.png", t / TPS as u64),
                &canvas.rgb8(),
                canvas.w as u32,
                canvas.h as u32,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        }
        let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
        let mut line = json!({"seed": seed, "set": name, "t": t / TPS as u64, "taken": taken,
            "orgs": s.orgs.len(), "labs": s.labs.len(), "counts": s.counts(), "motes": s.motes.len(),
            "field": s.pollution.total(), "emitted": s.pollution.emitted,
            "at_sites": SITES.map(|p| s.pollution.sample(p)),
            "clog": s.tally.deaths_clog.iter().sum::<u32>(),
            "starve": s.tally.deaths_starve.iter().sum::<u32>(),
            "tech": s.research.log.len()});
        if let Some(b) = &s.biters {
            line["spawned"] = json!(b.spawned);
            line["alive"] = json!(b.units.len());
            line["marching"] = json!(b.marching());
            line["lost"] = json!(b.deaths.len());
            line["bitten"] = json!(b.bitten);
            line["spent"] = json!(b.spent);
            line["gave_up"] = json!(b.gave_up);
            line["shot"] = json!(b.shot);
            line["guards_cast"] = json!(b.guards_cast);
            line["raids"] = json!(b.raids);
            line["absorbed"] = json!(b.absorbed);
            line["hurt"] = json!(b.hurt.len());
            line["fed"] = json!(b.nests.iter().map(|n| n.fed).collect::<Vec<_>>());
            if t % (300 * TPS as u64) == 0 {
                line["trail_top"] = json!(b.trail_top());
                if !last_trail.is_empty() {
                    line["trail_corr"] = json!(correlation(&last_trail, &b.trail));
                }
                last_trail.clone_from(&b.trail);
            }
        }
        println!("{line}");
    }
    if let Some(b) = &c.s.biters {
        let deaths: Vec<_> = b
            .deaths
            .iter()
            .map(|d| json!({"t": d.tick / TPS as u64, "kind": d.kind, "p": d.p, "nest": d.nest, "rank": d.rank}))
            .collect();
        println!("{}", json!({"seed": seed, "set": name, "deaths": deaths}));
    }
}

/// sprawl frontier run <seconds> <planner|chemotaxis|both> <first seed> <how many>
/// sprawl frontier video <out.mp4> <seconds> <who> <seed>
fn sprawl_frontier(args: &[String]) {
    match args[0].as_str() {
        "run" => {
            let seconds: u64 = args[1].parse().unwrap();
            let who = args[2].as_str();
            let first: u64 = args[3].parse().unwrap();
            let n: u64 = args[4].parse().unwrap();
            std::thread::scope(|scope| {
                for seed in first..first + n {
                    scope.spawn(move || {
                        let mut c = colony(who, seed);
                        let every = 60;
                        let mut last = 0;
                        let t0 = Instant::now();
                        for t in 1..=seconds * TPS as u64 {
                            c.step();
                            if t % (every * 5 * TPS as u64) == 0 || t == seconds * TPS as u64 {
                                c.s.balance().unwrap();
                                let mut line = colony_line(&c.s, last, every * 5);
                                line["seed"] = json!(seed);
                                if let Some(lab) = c.s.lab_json() {
                                    line["lab"] = lab;
                                }
                                line["ms"] = json!(t0.elapsed().as_secs_f64() * 1000.0 / t as f64);
                                println!("{line}");
                                last = c.s.labs.iter().map(|l| l.taken).sum();
                            }
                        }
                    });
                }
            });
        }
        "still" => {
            let (out, seconds, who, seed) = (
                &args[1],
                args[2].parse::<u64>().unwrap(),
                &args[3],
                args[4].parse().unwrap(),
            );
            let mut k = colony(who, seed);
            for _ in 0..seconds * TPS as u64 {
                k.step();
            }
            let mut c = Canvas::new(k.s.size, 14.0);
            let bg = Backdrop::new(&c);
            draw_sprawl(&mut c, &bg, &k.s);
            image::save_buffer(
                out,
                &c.rgb8(),
                c.w as u32,
                c.h as u32,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        }
        "video" => {
            let (out, seconds, who, seed) = (
                &args[1],
                args[2].parse::<u64>().unwrap(),
                &args[3],
                args[4].parse().unwrap(),
            );
            let mut k = colony(who, seed);
            let mut c = Canvas::new(k.s.size, 12.0);
            let bg = Backdrop::new(&c);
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
                .arg(format!("{}x{}", c.w, c.h))
                .args([
                    "-r", "30", "-i", "-", "-c:v", "libx264", "-crf", "23", "-preset", "medium",
                    "-pix_fmt", "yuv420p",
                ])
                .arg(out)
                .stdin(Stdio::piped())
                .spawn()
                .expect("ffmpeg");
            let pipe = ff.stdin.as_mut().unwrap();
            for t in 0..seconds * TPS as u64 {
                k.step();
                if t % 40 == 0 {
                    draw_sprawl(&mut c, &bg, &k.s);
                    let s = &k.s;
                    let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
                    let doing = TECHS[s.research.at].name.to_uppercase();
                    let mut line = format!(
                        "T={}S  PACKS={taken}  LABS={}  CELLS={}  RESEARCH={} {}/{}  KILLED={}",
                        t / TPS as u64,
                        s.labs.len(),
                        s.orgs.len(),
                        doing,
                        s.research.packs,
                        s.research.cost(),
                        s.tally.deaths_killed.iter().sum::<u32>()
                    );
                    if let Some(b) = &s.biters {
                        line += &format!("  BITERS={}  LOST={}", b.units.len(), b.deaths.len());
                    }
                    c.text(7, 7, 2, &line, [0.0; 3]);
                    c.text(6, 6, 2, &line, [0.95; 3]);
                    if let Some(hud) = s.lab_hud() {
                        c.text(7, 25, 2, &hud, [0.0; 3]);
                        c.text(6, 24, 2, &hud, [0.95; 3]);
                    }
                    pipe.write_all(&c.rgb8()).unwrap();
                }
            }
            drop(ff.stdin.take());
            ff.wait().unwrap();
        }
        // sprawl frontier biters <seconds> <off|setting> <first seed> <how many>
        "biters" => {
            let seconds: u64 = args[1].parse().unwrap();
            let name = args[2].as_str();
            let first: u64 = args[3].parse().unwrap();
            let n: u64 = args[4].parse().unwrap();
            std::thread::scope(|scope| {
                for seed in first..first + n {
                    scope.spawn(move || biter_run(seconds, name, seed));
                }
            });
        }
        _ => eprintln!("sprawl frontier run | video | biters"),
    }
}

fn save_png(s: &Sprawl, out: &str) {
    let mut c = Canvas::new(s.size, 14.0);
    let bg = Backdrop::new(&c);
    draw_sprawl(&mut c, &bg, s);
    image::save_buffer(
        out,
        &c.rgb8(),
        c.w as u32,
        c.h as u32,
        image::ExtendedColorType::Rgb8,
    )
    .unwrap();
}

/// sprawl belts <seconds> <planner|trunks|trunks-thin|trunks-only|tunnels|tunnels-thin|tunnels-only> <first seed> <how many> <dir>
/// One line per seed with the same measures whichever way items get around, plus
/// stills at 20 and 40 min.
fn sprawl_belts(args: &[String]) {
    let seconds: u64 = args[0].parse().unwrap();
    let who = args[1].as_str();
    let first: u64 = args[2].parse().unwrap();
    let n: u64 = args[3].parse().unwrap();
    let dir = args[4].as_str();
    std::thread::scope(|scope| {
        for seed in first..first + n {
            scope.spawn(move || {
                let mut c = colony(who, seed);
                let tps = TPS as u64;
                let taken = |s: &Sprawl| -> u64 { s.labs.iter().map(|l| l.taken).sum() };
                let made = |s: &Sprawl| -> u64 { s.tally.created.iter().map(|v| *v as u64).sum() };
                let (from, to) = (seconds * 3 / 4, seconds);
                let mut mark = (0, 0, 0, 0, 0);
                let (mut motes, mut samples) = (0.0, 0.0);
                let mut trace = vec![];
                for t in 1..=seconds * tps {
                    c.step();
                    if !t.is_multiple_of(tps) {
                        continue;
                    }
                    let sec = t / tps;
                    if sec == from {
                        mark = (taken(&c.s), made(&c.s), c.s.belts.ate, c.s.belts.ate_age, c.s.belts.plates_spent);
                    }
                    if sec > from && sec.is_multiple_of(60) {
                        motes += c.s.motes.len() as f64;
                        samples += 1.0;
                    }
                    if sec.is_multiple_of(300) {
                        trace.push(taken(&c.s));
                    }
                    if sec == 1200 || sec == 2400 {
                        save_png(&c.s, &format!("{dir}/{who}_s{seed}_{sec}.png"));
                    }
                }
                c.s.balance().unwrap();
                let s = &mut c.s;
                let span = (to - from) as f64;
                let rate = (made(s) - mark.1) as f64 / span;
                let lanes = s.lanes();
                let look = s.look(0.06);
                let rot: u32 = s.tally.rotted.iter().sum();
                let plates = s.tally.created[celltorio::Item::IronPlate as usize];
                let deaths: u32 = s.tally.deaths_clog.iter().chain(&s.tally.deaths_starve).sum();
                println!(
                    "{}",
                    json!({"who": who, "seed": seed,
                        "packs_per_s": (taken(s) - mark.0) as f64 / span,
                        "packs_trace_5min": trace,
                        "residence_s": motes / f64::max(samples, 1.0) / rate.max(1e-6),
                        "ate_age_s": (s.belts.ate_age - mark.3) as f64 / (s.belts.ate - mark.2).max(1) as f64 / TPS,
                        "vein": s.vein_length(0.06), "mst": s.mst(), "vein_over_mst": s.vein_length(0.06) / s.mst().max(1.0),
                        "width": look.width, "width_busy": look.width_busy,
                        "mixed_blobs": look.mixed_blobs, "mixed_tiles": look.mixed_tiles,
                        "purity": lanes.purity, "alongside": lanes.alongside, "overlap": lanes.overlap,
                        "axis": look.axis, "on_trunk": look.on_trunk,
                        "tiles": s.belts.tiles_laid, "routes": s.belts.routes, "crossings": s.belts.crossings, "tunnels": s.belts.pairs.len(),
                        "plates_spent": s.belts.plates_spent, "plates_made": plates,
                        "plates_spent_last": s.belts.plates_spent - mark.4,
                        "rot": rot as f64 / made(s).max(1) as f64, "motes": s.motes.len(),
                        "counts": s.counts(), "labs": s.labs.len(), "deaths": deaths, "seeds_lost": s.tally.seeds_lost.iter().sum::<u32>(),
                        "techs": s.research.log.iter().map(|(t, i)| format!("{}@{}", TECHS[*i].name, t / tps)).collect::<Vec<_>>()})
                );
            });
        }
    });
}

/// The same colonies with streams ignoring each other and repelling each other.
fn sprawl_lanes(seconds: u64) {
    let runs: Vec<(u64, bool)> = (1..=4)
        .flat_map(|seed| [(seed, false), (seed, true)])
        .collect();
    std::thread::scope(|scope| {
        for (seed, sorted) in runs {
            scope.spawn(move || {
                let mut s = big_garden(seed);
                if !sorted {
                    s.params.crowd = 0.0;
                    s.params.stick = 0.0;
                    s.params.ridge = 0.8;
                }
                let t0 = Instant::now();
                let (mut taken_at, last) = (0, seconds * TPS as u64);
                for t in 1..=last {
                    s.step();
                    if t == last - 300 * TPS as u64 {
                        taken_at = s.labs[0].taken;
                    }
                }
                s.balance().unwrap();
                let l = s.lanes();
                let rot: u64 = s.tally.rotted.iter().map(|v| *v as u64).sum();
                let made: u64 = s.tally.created.iter().map(|v| *v as u64).sum();
                println!(
                    "{}",
                    json!({"seed": seed, "sorted": sorted, "purity": l.purity, "alongside": l.alongside,
                        "overlap": l.overlap, "packs_per_s": (s.labs[0].taken - taken_at) as f64 / 300.0,
                        "machines": s.orgs.len(), "motes": s.motes.len(), "rot": rot as f64 / made as f64,
                        "ms_per_tick": t0.elapsed().as_secs_f64() * 1000.0 / last as f64})
                );
            });
        }
    });
}

/// What happens to a grown colony, when, and how long to keep filming.
fn sprawl_scene(name: &str, s: &mut Sprawl, t: u64) -> u64 {
    match name {
        "grow" => {}
        // The lab goes and a new one opens across the map: veins should follow.
        "lab-move" => {
            if t == 1800 {
                s.labs[0].open = false;
                s.lab([60.0, 30.0], 30);
            }
        }
        // The lab shuts for five minutes; clogging should run back up the chain.
        "lab-shut" => {
            if t == 1800 {
                s.labs[0].open = false;
            }
            if t == 2100 {
                s.labs[0].open = true;
            }
        }
        // The nearest iron runs out.
        "iron-out" => {
            if t == 1800 {
                s.patches[3].amount = 0;
            }
        }
        _ => panic!("unknown scene {name}"),
    }
    if name == "grow" { 2400 } else { 3000 }
}

/// Several seeds of the grown colony, then each disturbance on two seeds. Parallel,
/// as each is independent.
fn sprawl_check() {
    let tps = TPS as u64;
    let names = [
        "coal drill",
        "iron drill",
        "copper drill",
        "iron furnace",
        "copper furnace",
        "gear",
        "science",
    ];
    let grown = |seed: u64| -> String {
        let mut s = big_garden(seed);
        let (mut mark, mut held) = (0, vec![]);
        for t in 1..=2400 * tps {
            s.step();
            if t == 2100 * tps {
                mark = s.labs[0].taken;
            }
            if t > 2100 * tps && t % (30 * tps) == 0 {
                held.push(s.counts());
            }
        }
        s.balance().unwrap();
        let rate = (s.labs[0].taken - mark) as f64 / 300.0;
        let ideal = celltorio::sprawl::ideal(rate);
        let made: u64 = s.tally.created.iter().map(|v| *v as u64).sum();
        let rot: u64 = s.tally.rotted.iter().map(|v| *v as u64).sum();
        let mut out = format!(
            "seed {seed}: {rate:.2} packs/s, {} machines, vein {:.0} / MST {:.0} = {:.2}, items rotted {:.1}% of made, {} on the ground\n",
            s.orgs.len(),
            s.vein_length(0.06),
            s.mst(),
            s.vein_length(0.06) / s.mst(),
            100.0 * rot as f64 / made as f64,
            s.motes.len()
        );
        for (k, name) in names.iter().enumerate() {
            let mean = held.iter().map(|c| c[k] as f64).sum::<f64>() / held.len() as f64;
            out += &format!(
                "    {name:<15} {mean:>5.1} vs {:>5.1} ideal at this rate\n",
                ideal[k]
            );
        }
        out
    };
    let disturbed = |scene: &str, seed: u64| -> String {
        let mut s = big_garden(seed);
        let seconds = sprawl_scene(scene, &mut s, 0);
        let mut last = 0;
        let mut out = String::new();
        for t in 0..seconds * tps {
            if t % tps == 0 {
                sprawl_scene(scene, &mut s, t / tps);
            }
            s.step();
            if t > 0 && t % (120 * tps) == 0 {
                let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
                if t / tps >= 1680 {
                    let d = s.tally.deaths_clog.iter().sum::<u32>();
                    let e = s.tally.deaths_starve.iter().sum::<u32>()
                        + s.tally.deaths_empty.iter().sum::<u32>();
                    out += &format!(
                        "{scene} seed {seed} t={} {:.2} packs/s {:?} clog deaths {d} starve/empty {e} vein {:.0} items {}\n",
                        t / tps,
                        (taken - last) as f64 / 120.0,
                        s.counts(),
                        s.vein_length(0.06),
                        s.motes.len()
                    );
                }
                last = taken;
            }
        }
        s.balance().unwrap();
        out
    };
    std::thread::scope(|sc| {
        let a: Vec<_> = (1..=6u64)
            .map(|seed| sc.spawn(move || grown(seed)))
            .collect();
        let b: Vec<_> = ["lab-move", "lab-shut", "iron-out"]
            .iter()
            .flat_map(|name| [1u64, 2].map(|seed| (*name, seed)))
            .map(|(name, seed)| sc.spawn(move || disturbed(name, seed)))
            .collect();
        for h in a.into_iter().chain(b) {
            print!("{}", h.join().unwrap());
        }
    });
}

fn sprawl_video(out: &str, name: &str, seed: u64) {
    let mut s = big_garden(seed);
    let seconds = sprawl_scene(name, &mut s, 0);
    let mut c = Canvas::new(s.size, 8.0);
    let bg = Backdrop::new(&c);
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
        .arg(format!("{}x{}", c.w, c.h))
        .args([
            "-r", "30", "-i", "-", "-c:v", "libx264", "-crf", "23", "-preset", "medium",
            "-pix_fmt", "yuv420p",
        ])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("ffmpeg");
    let pipe = ff.stdin.as_mut().unwrap();
    // 20x realtime: 40 minutes becomes two.
    let every = 40;
    let mut last = 0u64;
    for t in 0..seconds * TPS as u64 {
        if t % TPS as u64 == 0 {
            sprawl_scene(name, &mut s, t / TPS as u64);
        }
        s.step();
        if t % every == 0 {
            draw_sprawl(&mut c, &bg, &s);
            let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
            let cn = s.counts();
            let line = format!(
                "T={}S  PACKS={taken}  DRILLS={}  FURNACES={}  GEARS={}  SCIENCE={}  ITEMS={}",
                t / TPS as u64,
                cn[0] + cn[1] + cn[2],
                cn[3] + cn[4],
                cn[5],
                cn[6],
                s.motes.len()
            );
            c.text(7, 7, 2, &line, [0.0; 3]);
            c.text(6, 6, 2, &line, [0.95; 3]);
            pipe.write_all(&c.rgb8()).unwrap();
        }
        if t % (60 * TPS as u64) == 0 {
            let taken: u64 = s.labs.iter().map(|l| l.taken).sum();
            println!(
                "{}",
                json!({"t": t / TPS as u64, "counts": s.counts(), "motes": s.motes.len(), "per_s": (taken - last) as f64 / 60.0, "vein": s.vein_length(0.06), "mst": s.mst()})
            );
            last = taken;
        }
    }
    drop(ff.stdin.take());
    ff.wait().unwrap();
    s.balance().unwrap();
    println!(
        "{}",
        json!({"clog": s.tally.deaths_clog, "starve": s.tally.deaths_starve, "empty": s.tally.deaths_empty, "births": s.tally.births, "seeds_lost": s.tally.seeds_lost, "rotted": s.tally.rotted})
    );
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
