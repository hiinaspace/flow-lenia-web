//! Overnight search driver. One process runs one arm (model class + method)
//! into its own directory, appending every evaluation to `evals.jsonl` and
//! keeping an archive it can resume from after a crash.
//!
//! search <dir> <arm> [--hours H] [--n N] [--steps S] [--disk-gb G] [--pilot P]
//!
//! Arms: `vanilla`, `multi`, `forces` (multi with momentum/gravity/pull
//! switches). Method: `--random` for the same-budget random-search control,
//! otherwise MAP-Elites over (activity, compressibility) seeded by a random
//! pilot. Every candidate is identified by (genome hash, seed), so any entry
//! can be re-run exactly (`search replay`).

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use search::eval::{Lab, Protocol, Rollout};
use search::genome::{Family, Genome, seed_for};
use serde::{Deserialize, Serialize};

const GRID: usize = 20;

#[derive(Clone, Copy, PartialEq)]
enum Arm {
    Vanilla,
    Multi,
    Forces,
}

impl Arm {
    fn family(self) -> Family {
        match self {
            Arm::Vanilla => Family::Vanilla,
            _ => Family::Multi,
        }
    }

    /// Clamp a genome vector to the arm's subspace.
    fn constrain(self, v: &mut [f32]) {
        let d = v.len();
        if self != Arm::Forces {
            // Switch genes (last three) off.
            for x in &mut v[d - 3..] {
                *x = 0.3;
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    hash: String,
    seed_index: u64,
    seed: u64,
    origin: String,
    score: f32,
    cell: Option<(usize, usize)>,
    secs: f32,
    #[serde(flatten)]
    rollout: Rollout,
    /// Mean score over replicate seeds, once re-evaluated.
    replicate_score: Option<f32>,
}

#[derive(Serialize, Deserialize, Default)]
struct Archive {
    /// cell -> (hash, score, seed)
    cells: HashMap<String, (String, f32, u64)>,
    /// Descriptor ranges for the two grid axes, fixed from the pilot's 2nd
    /// and 98th percentiles.
    ranges: Option<[[f32; 2]; 2]>,
}

/// Grid axes: activity over hundreds of steps, and compressibility of the
/// coarse field (structure vs texture).
const AXES: [usize; 2] = [3, 4];

struct Run {
    dir: PathBuf,
    arm: Arm,
    proto: Protocol,
    lab: Lab,
    evals: std::fs::File,
    archive: Archive,
    genomes: HashMap<String, Genome>,
    rng: u64,
    count: u64,
    disk_cap: u64,
}

fn cell_of(desc: &[f32], ranges: &[[f32; 2]; 2]) -> (usize, usize) {
    let f = |v: f32, r: [f32; 2]| {
        let t = (v - r[0]) / (r[1] - r[0]).max(1e-6);
        (t.clamp(0.0, 0.9999) * GRID as f32) as usize
    };
    (f(desc[AXES[0]], ranges[0]), f(desc[AXES[1]], ranges[1]))
}

impl Run {
    fn next_f32(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    fn normal(&mut self) -> f32 {
        let u1 = self.next_f32().max(1e-7);
        let u2 = self.next_f32();
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    }

    fn random_genome(&mut self) -> Genome {
        let fam = self.arm.family();
        let mut v: Vec<f32> = (0..Genome::dims(fam)).map(|_| self.next_f32()).collect();
        self.arm.constrain(&mut v);
        Genome::from_vec(fam, &v)
    }

    fn mutate(&mut self, g: &Genome) -> Genome {
        let fam = self.arm.family();
        let mut v = g.to_vec();
        if self.next_f32() < 0.5 {
            // Sparse, larger steps.
            for x in v.iter_mut() {
                if self.next_f32() < 0.08 {
                    *x = (*x + 0.15 * self.normal()).clamp(0.0, 1.0);
                }
            }
        } else {
            // Dense, small steps.
            for x in v.iter_mut() {
                *x = (*x + 0.02 * self.normal()).clamp(0.0, 1.0);
            }
        }
        self.arm.constrain(&mut v);
        Genome::from_vec(fam, &v)
    }

    fn disk_used(&self) -> u64 {
        fn walk(p: &Path) -> u64 {
            std::fs::read_dir(p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    let m = e.metadata().unwrap();
                    if m.is_dir() { walk(&e.path()) } else { m.len() }
                })
                .sum()
        }
        walk(&self.dir)
    }

    fn save_genome(&mut self, g: &Genome) -> String {
        let h = g.hash();
        if !self.genomes.contains_key(&h) {
            let path = self.dir.join("genomes").join(format!("{h}.json"));
            std::fs::write(path, serde_json::to_string(g).unwrap()).unwrap();
            self.genomes.insert(h.clone(), g.clone());
        }
        h
    }

    fn evaluate(&mut self, g: &Genome, origin: &str, insert: bool) -> Result<Entry, String> {
        let hash = self.save_genome(g);
        let seed_index = self.count;
        let seed = seed_for("main", seed_index);
        self.count += 1;
        let t = Instant::now();
        let rollout = self.lab.rollout(g, seed, &self.proto)?;
        let secs = t.elapsed().as_secs_f32();
        let cell = match (&self.archive.ranges, rollout.metrics.blew_up) {
            (Some(r), false) => Some(cell_of(&rollout.descriptor, r)),
            _ => None,
        };
        let mut entry = Entry {
            hash: hash.clone(),
            seed_index,
            seed,
            origin: origin.into(),
            score: rollout.score,
            cell,
            secs,
            rollout,
            replicate_score: None,
        };
        if insert && let Some((x, y)) = cell {
            self.offer(format!("{x},{y}"), &hash, entry.score, seed, Some(g));
        } else if !insert && entry.score > 0.2 && self.next_f32() < 0.1 {
            // Random arm: keep a sample of decent thumbnails for comparison.
            self.thumbnail(g, &hash, seed);
        }
        writeln!(self.evals, "{}", serde_json::to_string(&entry).unwrap()).unwrap();
        entry.cell = cell;
        Ok(entry)
    }

    /// Puts (hash, seed) in `key` if it beats the incumbent. With `g` set the
    /// sim still holds that rollout's final state, so it's thumbnailed now;
    /// otherwise it's re-run first.
    /// Liveness for the supervisor during phases that write no evaluations.
    fn heartbeat(&self) {
        let _ = std::fs::write(self.dir.join("heartbeat"), b"");
    }

    fn offer(&mut self, key: String, hash: &str, score: f32, seed: u64, g: Option<&Genome>) {
        self.heartbeat();
        // Ties win half the time: neutral drift keeps a saturated cell
        // exploring instead of freezing on its first occupant.
        let coin = self.next_f32() < 0.5;
        let better = self
            .archive
            .cells
            .get(&key)
            .is_none_or(|c| score > c.1 || (score == c.1 && coin));
        if !better || score <= 0.0 {
            return;
        }
        self.archive
            .cells
            .insert(key, (hash.to_string(), score, seed));
        let g = match g {
            Some(g) => g.clone(),
            None => {
                let g = self.genomes[hash].clone();
                if self.lab.rollout(&g, seed, &self.proto).is_err() {
                    return;
                }
                g
            }
        };
        self.thumbnail(&g, hash, seed);
    }

    /// After the pilot: fix the grid ranges from the pilot's descriptors and
    /// insert the pilot's candidates.
    fn calibrate(&mut self) {
        // (hash, seed, score, descriptor) of every finished evaluation.
        let live: Vec<(String, u64, f32, Vec<f32>)> =
            std::fs::read_to_string(self.dir.join("evals.jsonl"))
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|v| v["metrics"]["blew_up"] == false)
                .filter_map(|v| {
                    Some((
                        v["hash"].as_str()?.to_string(),
                        v["seed"].as_u64()?,
                        v["score"].as_f64()? as f32,
                        serde_json::from_value(v["descriptor"].clone()).ok()?,
                    ))
                })
                .collect();
        if live.is_empty() {
            eprintln!("calibrate: no finished evaluations parsed");
            return;
        }
        let mut ranges = [[0f32; 2]; 2];
        for (a, &axis) in AXES.iter().enumerate() {
            let mut v: Vec<f32> = live.iter().map(|e| e.3[axis]).collect();
            v.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let q = |p: f32| v[((v.len() - 1) as f32 * p) as usize];
            ranges[a] = [q(0.02), q(0.98)];
        }
        eprintln!("calibrated grid ranges {ranges:?}");
        self.archive.ranges = Some(ranges);
        for (hash, seed, score, desc) in live {
            let (x, y) = cell_of(&desc, &ranges);
            self.offer(format!("{x},{y}"), &hash, score, seed, None);
        }
        self.save_archive();
    }

    fn thumbnail(&mut self, g: &Genome, hash: &str, seed: u64) {
        let n = self.proto.n;
        let rgba = self.lab.render(g, n);
        let img = image::RgbaImage::from_raw(n, n, rgba).unwrap();
        let small = image::imageops::resize(&img, 128, 128, image::imageops::FilterType::Triangle);
        let path = self
            .dir
            .join("thumbs")
            .join(format!("{hash}_{seed:016x}.png"));
        small.save(path).unwrap();
    }

    fn save_archive(&self) {
        let tmp = self.dir.join("archive.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&self.archive).unwrap()).unwrap();
        std::fs::rename(tmp, self.dir.join("archive.json")).unwrap();
    }

    /// Mean score over 3 fresh seeds for each archive elite not yet replicated.
    fn replicate(&mut self, done: &mut HashMap<String, f32>) -> Result<(), String> {
        let elites: Vec<(String, String)> = self
            .archive
            .cells
            .iter()
            .filter(|(_, (h, _, _))| !done.contains_key(h))
            .map(|(k, (h, _, _))| (k.clone(), h.clone()))
            .collect();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("replicates.jsonl"))
            .unwrap();
        for (key, h) in elites {
            let g = self.genomes[&h].clone();
            let mut scores = Vec::new();
            self.heartbeat();
            for r in 0..3 {
                let seed = seed_for(&format!("rep-{h}"), r);
                scores.push(self.lab.rollout(&g, seed, &self.proto)?.score);
            }
            scores.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mean = scores.iter().sum::<f32>() / 3.0;
            // Keep the lower of the original and the replicate mean: a lucky
            // seed shouldn't hold a cell.
            if let Some(cell) = self.archive.cells.get_mut(&key) {
                cell.1 = cell.1.min(mean);
            }
            done.insert(h.clone(), mean);
            writeln!(
                f,
                "{}",
                serde_json::json!({"hash": h, "cell": key, "scores": scores, "mean": mean})
            )
            .unwrap();
        }
        Ok(())
    }
}

fn arg<T: std::str::FromStr>(args: &[String], name: &str, default: T) -> T {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("replay") {
        return replay(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("export") {
        return export(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("assay") {
        return assay(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("census") {
        return census_cmd(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("dispstat") {
        return dispstat(&args[1..]);
    }
    let dir = PathBuf::from(args.first().expect("usage: search <dir> <arm> ..."));
    let arm = match args.get(1).map(String::as_str) {
        Some("vanilla") => Arm::Vanilla,
        Some("multi") => Arm::Multi,
        Some("forces") => Arm::Forces,
        other => panic!("unknown arm {other:?}"),
    };
    let random_only = args.iter().any(|a| a == "--random");
    let hours: f32 = arg(&args, "--hours", 1.0);
    let pilot: u64 = arg(&args, "--pilot", 300);
    let proto = Protocol {
        n: arg(&args, "--n", 256),
        steps: arg(&args, "--steps", 1500),
        checkpoints: 6,
        blocks: 4,
        particles: args
            .iter()
            .position(|a| a == "--particles")
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse().ok()),
        objective: args
            .iter()
            .position(|a| a == "--objective")
            .and_then(|i| args.get(i + 1))
            .cloned(),
    };
    let disk_cap = (arg::<f32>(&args, "--disk-gb", 3.0) * 1e9) as u64;
    for sub in ["genomes", "thumbs"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(
        dir.join("run.json"),
        serde_json::json!({
            "args": args,
            "git": std::process::Command::new("git").args(["rev-parse", "HEAD"]).output().ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
            "protocol": proto,
        })
        .to_string(),
    )
    .unwrap();

    // Resume: reload genomes, archive and the evaluation count.
    let mut genomes = HashMap::new();
    for e in std::fs::read_dir(dir.join("genomes")).unwrap().flatten() {
        if let Ok(g) = serde_json::from_str::<Genome>(&std::fs::read_to_string(e.path()).unwrap()) {
            genomes.insert(g.hash(), g);
        }
    }
    let archive: Archive = std::fs::read_to_string(dir.join("archive.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let count = std::fs::File::open(dir.join("evals.jsonl"))
        .map(|f| std::io::BufReader::new(f).lines().count() as u64)
        .unwrap_or(0);
    let evals = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("evals.jsonl"))
        .unwrap();
    let lab = Lab::new().expect("gpu");
    let mut run = Run {
        rng: 0x1234_5678_9abc_def0 ^ count.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (arm as u64),
        dir: dir.clone(),
        arm,
        proto,
        lab,
        evals,
        archive,
        genomes,
        count,
        disk_cap,
    };
    eprintln!(
        "{}: arm {:?} on {}, resuming at {} evals, {} cells",
        dir.display(),
        args[1],
        run.lab.adapter(),
        run.count,
        run.archive.cells.len()
    );

    // Warm start: another arm's elites are evaluated first, as the pilot.
    let mut queue: Vec<Genome> = Vec::new();
    if let Some(src) = args
        .iter()
        .position(|a| a == "--seed-from")
        .and_then(|i| args.get(i + 1))
        && run.count == 0
    {
        let src = PathBuf::from(src);
        let a: Archive =
            serde_json::from_str(&std::fs::read_to_string(src.join("archive.json")).unwrap())
                .unwrap();
        let mut cells: Vec<(String, f32, u64)> = a.cells.into_values().collect();
        cells.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap());
        for (h, _, _) in cells.into_iter().take(pilot as usize) {
            if let Ok(t) = std::fs::read_to_string(src.join("genomes").join(format!("{h}.json")))
                && let Ok(g) = serde_json::from_str::<Genome>(&t)
                && g.family == run.arm.family()
            {
                queue.push(g);
            }
        }
        eprintln!("seeded {} genomes from {}", queue.len(), src.display());
    }
    let start = Instant::now();
    let deadline = hours * 3600.0;
    // Elites already replicated in an earlier run of this arm.
    let mut replicated: HashMap<String, f32> =
        std::fs::read_to_string(dir.join("replicates.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| Some((v["hash"].as_str()?.to_string(), v["mean"].as_f64()? as f32)))
            .collect();
    let mut last_report = Instant::now();
    let mut since = 0u64;
    let mut best = 0f32;
    while start.elapsed().as_secs_f32() < deadline {
        if !random_only && run.archive.ranges.is_none() && run.count >= pilot {
            run.calibrate();
        }
        let (g, origin) = if let Some(g) = queue.pop() {
            (g, "seeded")
        } else if random_only
            || run.archive.ranges.is_none()
            || run.archive.cells.is_empty()
            || run.next_f32() < 0.1
        {
            (run.random_genome(), "random")
        } else {
            let keys: Vec<String> = run.archive.cells.keys().cloned().collect();
            let pick = keys[(run.next_f32() * keys.len() as f32) as usize % keys.len()].clone();
            let parent = run.genomes[&run.archive.cells[&pick].0].clone();
            (run.mutate(&parent), "mutant")
        };
        match run.evaluate(&g, origin, !random_only) {
            Ok(e) => {
                best = best.max(e.score);
                since += 1;
            }
            Err(err) => eprintln!("eval failed: {err}"),
        }
        if !random_only && run.count.is_multiple_of(500) && run.count >= pilot {
            if let Err(e) = run.replicate(&mut replicated) {
                eprintln!("replicate failed: {e}");
            }
            run.save_archive();
        }
        if last_report.elapsed().as_secs() >= 60 {
            run.save_archive();
            let used = run.disk_used();
            eprintln!(
                "[{:.2}h] {} evals ({:.1}/s), {} cells, best {:.3}, {:.2} GB",
                start.elapsed().as_secs_f32() / 3600.0,
                run.count,
                since as f32 / last_report.elapsed().as_secs_f32(),
                run.archive.cells.len(),
                best,
                used as f64 / 1e9
            );
            since = 0;
            last_report = Instant::now();
            if used > run.disk_cap {
                eprintln!("disk cap reached; stopping");
                break;
            }
        }
    }
    run.save_archive();
}

/// search replay <dir> <hash> <seed-hex> <out.png> [steps] [n]
fn replay(args: &[String]) {
    let dir = PathBuf::from(&args[0]);
    let hash = &args[1];
    let seed = u64::from_str_radix(&args[2], 16).unwrap();
    let out = &args[3];
    let g: Genome = serde_json::from_str(
        &std::fs::read_to_string(dir.join("genomes").join(format!("{hash}.json"))).unwrap(),
    )
    .unwrap();
    let mut proto: Protocol = serde_json::from_value(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(dir.join("run.json")).unwrap(),
        )
        .unwrap()["protocol"]
            .clone(),
    )
    .unwrap();
    if let Some(s) = args.get(4).and_then(|v| v.parse().ok()) {
        proto.steps = s;
    }
    if let Some(n) = args.get(5).and_then(|v| v.parse().ok()) {
        proto.n = n;
    }
    let mut lab = Lab::new().unwrap();
    let r = lab.rollout(&g, seed, &proto).unwrap();
    let rgba = lab.render(&g, proto.n);
    image::save_buffer(out, &rgba, proto.n, proto.n, image::ColorType::Rgba8).unwrap();
    println!("{}", serde_json::to_string(&r).unwrap());
}

#[derive(Deserialize)]
struct Pick {
    dir: PathBuf,
    hash: String,
    /// Hex seed, as in thumbnail names.
    seed: String,
    label: String,
}

/// search export <picks.json> <outdir> <palette-name> [--steps S] [--frames F]
///
/// Re-runs each pick from its seed at the search's own grid size, writes a
/// GIF and a final PNG to <outdir>, and saves every final state as a culture
/// in the viewer's palette format (~/.local/share/flow-lenia/palettes).
fn export(args: &[String]) {
    let picks: Vec<Pick> =
        serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let out = PathBuf::from(&args[1]);
    let palette = &args[2];
    let steps: u32 = arg(args, "--steps", 3000);
    let frames: u32 = arg(args, "--frames", 30);
    let gif_side: u32 = arg(args, "--side", 256);
    std::fs::create_dir_all(&out).unwrap();
    let pal_dir = palette_root().join(palette);
    std::fs::create_dir_all(&pal_dir).unwrap();
    let mut lab = Lab::new().unwrap();
    let mut cultures = Vec::new();
    let mut index = Vec::new();
    for (i, pick) in picks.iter().enumerate() {
        let g: Genome = serde_json::from_str(
            &std::fs::read_to_string(pick.dir.join("genomes").join(format!("{}.json", pick.hash)))
                .unwrap(),
        )
        .unwrap();
        let proto: Protocol = serde_json::from_value(
            serde_json::from_str::<serde_json::Value>(
                &std::fs::read_to_string(pick.dir.join("run.json")).unwrap(),
            )
            .unwrap()["protocol"]
                .clone(),
        )
        .unwrap();
        let seed = u64::from_str_radix(&pick.seed, 16).unwrap();
        let n = proto.n;
        let render_mode = if g.family == Family::Multi {
            sim::RenderMode::SpeciesPca
        } else {
            sim::RenderMode::Mass
        };
        lab.seed(&g, n, seed, &proto).unwrap();
        let gif_path = out.join(format!("{:02}_{}.gif", i, pick.label));
        let file = std::fs::File::create(&gif_path).unwrap();
        let mut enc = image::codecs::gif::GifEncoder::new_with_speed(file, 10);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        let side = gif_side.min(n);
        for _ in 0..frames {
            lab.sim(&g, n).unwrap().step(steps / frames);
            let rgba = lab.render(&g, n);
            let img = image::RgbaImage::from_raw(n, n, rgba).unwrap();
            let small =
                image::imageops::resize(&img, side, side, image::imageops::FilterType::Triangle);
            enc.encode_frame(image::Frame::from_parts(
                small,
                0,
                0,
                image::Delay::from_numer_denom_ms(120, 1),
            ))
            .unwrap();
        }
        drop(enc);
        let rgba = lab.render(&g, n);
        image::save_buffer(
            out.join(format!("{:02}_{}.png", i, pick.label)),
            &rgba,
            n,
            n,
            image::ColorType::Rgba8,
        )
        .unwrap();
        let s = lab.sim(&g, n).unwrap();
        let snap = s.snapshot();
        let field: Vec<f32> = snap.field.iter().flatten().copied().collect();
        write_arrays(
            &pal_dir.join(format!("{i}.bin")),
            &[
                &snap.mass,
                &snap.p,
                &field,
                &snap.sink,
                snap.mutation_field.as_deref().unwrap_or(&[]),
            ],
        );
        cultures.push(serde_json::json!({
            "name": pick.label,
            "n": n,
            "steps_per_frame": 4,
            "multispecies": g.family == Family::Multi,
            "rule": g.rule,
            "rule_label": format!("search {}", pick.hash),
            "rule_seed": 0,
            "seed": seed,
            "config": g.config(),
            "forces": g.forces(),
            "mutation": g.mutation(),
            "render_mode": render_mode,
            "color_scale": 1.0,
            "emitters": [],
            "particles": proto.particles,
        }));
        index.push(serde_json::json!({
            "label": pick.label, "hash": pick.hash, "seed": pick.seed,
            "dir": pick.dir, "gif": gif_path.file_name().unwrap().to_string_lossy(),
            "genome": g,
        }));
        eprintln!("exported {} ({}/{})", pick.label, i + 1, picks.len());
    }
    std::fs::write(
        pal_dir.join("palette.json"),
        serde_json::to_string_pretty(&serde_json::json!({ "cultures": cultures })).unwrap(),
    )
    .unwrap();
    std::fs::write(
        out.join("index.json"),
        serde_json::to_string_pretty(&index).unwrap(),
    )
    .unwrap();
    eprintln!("palette written to {}", pal_dir.display());
}

/// Same location and layout as the viewer's palette module.
fn palette_root() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("flow-lenia").join("palettes")
}

fn write_arrays(path: &Path, arrays: &[&[f32]]) {
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    for a in arrays {
        out.write_all(&(a.len() as u64).to_le_bytes()).unwrap();
        for v in *a {
            out.write_all(&v.to_le_bytes()).unwrap();
        }
    }
}

/// search assay <picks.json> <outdir> [--steps 30000] [--samples 60]
///
/// Long-run evolution assay: re-runs each pick from its seed with mutation
/// on for many steps, sampling a timelapse GIF and MODES-style curves over
/// mass-weighted genome bins: effective species, turnover between samples,
/// and novelty (bins never occupied before).
fn assay(args: &[String]) {
    let picks: Vec<Pick> =
        serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let out = PathBuf::from(&args[1]);
    let steps: u32 = arg(args, "--steps", 30000);
    let samples: u32 = arg(args, "--samples", 60);
    std::fs::create_dir_all(&out).unwrap();
    let mut lab = Lab::new().unwrap();
    let mut index = Vec::new();
    for (i, pick) in picks.iter().enumerate() {
        let g: Genome = serde_json::from_str(
            &std::fs::read_to_string(pick.dir.join("genomes").join(format!("{}.json", pick.hash)))
                .unwrap(),
        )
        .unwrap();
        if g.family != Family::Multi {
            continue;
        }
        let proto: Protocol = serde_json::from_value(
            serde_json::from_str::<serde_json::Value>(
                &std::fs::read_to_string(pick.dir.join("run.json")).unwrap(),
            )
            .unwrap()["protocol"]
                .clone(),
        )
        .unwrap();
        let seed = u64::from_str_radix(&pick.seed, 16).unwrap();
        let n = proto.n;
        let nn = (n * n) as usize;
        lab.seed(&g, n, seed, &proto).unwrap();
        let gif_path = out.join(format!("{:02}_{}_assay.gif", i, pick.label));
        let mut enc = image::codecs::gif::GifEncoder::new_with_speed(
            std::fs::File::create(&gif_path).unwrap(),
            10,
        );
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        let mut seen = [false; 125];
        let mut prev: Option<Vec<f32>> = None;
        let mut curve = Vec::new();
        let m0 = lab.sim(&g, n).unwrap().total_mass();
        for k in 0..samples {
            let s = lab.sim(&g, n).unwrap();
            s.step(steps / samples);
            let m = s.read_mass();
            let channels = s.config().channels;
            let mut t = vec![0f32; nn];
            for c in 0..channels {
                for j in 0..nn {
                    t[j] += m[c * nn + j];
                }
            }
            let bins = search::eval::p_bins(&s.read_p(), &t, s.rule().k(), nn);
            let total: f32 = bins.iter().sum();
            let mut new = 0;
            for (b, &w) in bins.iter().enumerate() {
                if w > 0.01 * total && !seen[b] {
                    seen[b] = true;
                    new += 1;
                }
            }
            let turnover = prev
                .as_ref()
                .map_or(0.0, |p| search::eval::jaccard(p, &bins));
            curve.push(serde_json::json!({
                "step": (k + 1) * (steps / samples),
                "species": search::eval::effective(&bins),
                "turnover": turnover,
                "new_bins": new,
                "seen_bins": seen.iter().filter(|&&x| x).count(),
                "mass": s.total_mass() / m0,
            }));
            prev = Some(bins);
            let rgba = lab.render(&g, n);
            let img = image::RgbaImage::from_raw(n, n, rgba).unwrap();
            let small =
                image::imageops::resize(&img, 192, 192, image::imageops::FilterType::Triangle);
            enc.encode_frame(image::Frame::from_parts(
                small,
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
        }
        drop(enc);
        index.push(serde_json::json!({
            "label": pick.label, "hash": pick.hash, "seed": pick.seed,
            "gif": gif_path.file_name().unwrap().to_string_lossy(), "curve": curve,
        }));
        eprintln!("assayed {} ({}/{})", pick.label, i + 1, picks.len());
    }
    std::fs::write(
        out.join("assay.json"),
        serde_json::to_string_pretty(&index).unwrap(),
    )
    .unwrap();
}

/// search census <arm dir> <outdir> [--top K] [--window 200] [--frames 11]
///
/// Re-runs the top K archive elites, watches each world for a short window,
/// segments it into bodies and counts body codes across worlds (Catagolue
/// style). Writes census.json and one cropped PNG per code.
fn census_cmd(args: &[String]) {
    let dir = PathBuf::from(&args[0]);
    let out = PathBuf::from(&args[1]);
    let top: usize = arg(args, "--top", 10_000);
    let window: u32 = arg(args, "--window", 200);
    let nframes: u32 = arg(args, "--frames", 11);
    std::fs::create_dir_all(out.join("crops")).unwrap();
    let archive: Archive =
        serde_json::from_str(&std::fs::read_to_string(dir.join("archive.json")).unwrap()).unwrap();
    let proto: Protocol = serde_json::from_value(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(dir.join("run.json")).unwrap(),
        )
        .unwrap()["protocol"]
            .clone(),
    )
    .unwrap();
    let mut elites: Vec<(String, f32, u64)> = archive.cells.values().cloned().collect();
    elites.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    elites.truncate(top);
    let mut lab = Lab::new().unwrap();
    let n = proto.n as usize;
    // code -> (count, worlds, example, speeds)
    let mut table: std::collections::BTreeMap<
        String,
        (
            u32,
            std::collections::BTreeSet<String>,
            serde_json::Value,
            Vec<f32>,
        ),
    > = Default::default();
    for (i, (hash, _score, seed)) in elites.iter().enumerate() {
        let g: Genome = serde_json::from_str(
            &std::fs::read_to_string(dir.join("genomes").join(format!("{hash}.json"))).unwrap(),
        )
        .unwrap();
        if lab.rollout(&g, *seed, &proto).is_err() {
            continue;
        }
        let mut frames = Vec::new();
        let dt = window / (nframes - 1).max(1);
        let s = lab.sim(&g, proto.n).unwrap();
        frames.push(s.read_mass());
        for _ in 1..nframes {
            s.step(dt);
            frames.push(s.read_mass());
        }
        let channels = s.config().channels;
        let bodies = search::census::census(&frames, channels, n, dt);
        let mut image = None;
        for b in bodies {
            let entry = table
                .entry(b.code.clone())
                .or_insert_with(|| (0, Default::default(), serde_json::Value::Null, vec![]));
            entry.0 += 1;
            entry.1.insert(hash.clone());
            if b.speed.is_finite() {
                entry.3.push(b.speed);
            }
            if entry.2.is_null() {
                // Crop a square around the body from the scoring render.
                let rgba = image.get_or_insert_with(|| lab.render(&g, proto.n)).clone();
                let img = image::RgbaImage::from_raw(proto.n, proto.n, rgba).unwrap();
                let half = ((b.gyradius * 3.0).max(12.0) as i32).min(n as i32 / 2);
                let side = (2 * half) as u32;
                let mut crop = image::RgbaImage::new(side, side);
                for y in 0..side {
                    for x in 0..side {
                        let sx = (b.at[0] as i32 - half + x as i32).rem_euclid(n as i32) as u32;
                        let sy = (b.at[1] as i32 - half + y as i32).rem_euclid(n as i32) as u32;
                        crop.put_pixel(x, y, *img.get_pixel(sx, sy));
                    }
                }
                let crop =
                    image::imageops::resize(&crop, 96, 96, image::imageops::FilterType::Nearest);
                let name = format!("{}.png", b.code);
                crop.save(out.join("crops").join(&name)).unwrap();
                entry.2 = serde_json::json!({"hash": hash, "seed": format!("{seed:016x}"), "at": b.at,
                    "mass": b.mass, "gyradius": b.gyradius, "symmetry": b.symmetry, "crop": name});
            }
        }
        if i % 20 == 0 {
            eprintln!("census {}/{}: {} codes", i + 1, elites.len(), table.len());
        }
    }
    let mut rows: Vec<serde_json::Value> = table
        .into_iter()
        .map(|(code, (count, worlds, example, speeds))| {
            let speed = if speeds.is_empty() { f32::NAN } else { speeds.iter().sum::<f32>() / speeds.len() as f32 };
            serde_json::json!({"code": code, "count": count, "worlds": worlds.len(), "mean_speed": speed, "example": example})
        })
        .collect();
    rows.sort_by(|a, b| b["worlds"].as_u64().cmp(&a["worlds"].as_u64()));
    std::fs::write(
        out.join("census.json"),
        serde_json::to_string_pretty(&rows).unwrap(),
    )
    .unwrap();
    eprintln!("{} codes from {} worlds", rows.len(), elites.len());
}

/// search dispstat <arm dir> [--top K]: largest |displacement| per elite over
/// 50 steps after its rollout, to see how wide the transport window needs to be.
fn dispstat(args: &[String]) {
    let dir = PathBuf::from(&args[0]);
    let top: usize = arg(args, "--top", 40);
    let archive: Archive =
        serde_json::from_str(&std::fs::read_to_string(dir.join("archive.json")).unwrap()).unwrap();
    let proto: Protocol = serde_json::from_value(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(dir.join("run.json")).unwrap(),
        )
        .unwrap()["protocol"]
            .clone(),
    )
    .unwrap();
    let mut elites: Vec<(String, f32, u64)> = archive.cells.values().cloned().collect();
    elites.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    elites.truncate(top);
    let mut lab = Lab::new().unwrap();
    let mut maxes = Vec::new();
    for (hash, _, seed) in &elites {
        let g: Genome = serde_json::from_str(
            &std::fs::read_to_string(dir.join("genomes").join(format!("{hash}.json"))).unwrap(),
        )
        .unwrap();
        lab.rollout(&g, *seed, &proto).unwrap();
        let s = lab.sim(&g, proto.n).unwrap();
        let mut m = 0f32;
        for _ in 0..5 {
            s.step(10);
            for d in s.read_disp() {
                m = m.max(d[0].abs()).max(d[1].abs());
            }
        }
        maxes.push(m);
    }
    maxes.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f32| maxes[((maxes.len() - 1) as f32 * p) as usize];
    println!(
        "max |d| over {} elites: p50 {:.3} p90 {:.3} max {:.3}",
        maxes.len(),
        q(0.5),
        q(0.9),
        q(1.0)
    );
}
