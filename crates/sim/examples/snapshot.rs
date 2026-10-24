//! Headless run to PNG, for agent checks and rule surveys (no window needed).
//!
//! cargo run --release -p sim --example snapshot -- OUT.png [steps] [model] [seed] [wall|torus] [n] [mixing] [render]
//!
//! model: `ref` (vanilla C = 1, reference rule s1111), `<N>` (vanilla C = 1,
//! random rule N), or `multi:<N>` (multispecies: C = 3, k = 15, embedded P,
//! beam mutation p 0.05 size 10, random rule N).
//! seed: `patch`, `scatter`, or `meta` (full-map random mass, 8 x 8 P blocks).
//! mixing (multispecies): `prop` (proportional to mass) or `soft<beta>`.
//! render: `mass`, `rgb`, `channels` (Oklab), `species` (PCA of P), or `hue`;
//! default `species` for multispecies, else `mass`.

use sim::{Border, Config, Mixing, Mutation, RenderMode, Rule, Sim};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let out = arg(0).unwrap_or("snapshot.png").to_string();
    let steps: u32 = arg(1).and_then(|s| s.parse().ok()).unwrap_or(1500);
    let model = arg(2).unwrap_or("ref");
    let seed_kind = arg(3).unwrap_or("patch");
    let n: u32 = arg(5).and_then(|s| s.parse().ok()).unwrap_or(512);

    let (rule, mut cfg, label) = if let Some(num) = model.strip_prefix("multi:") {
        let seed: u64 = num.parse().expect("rule seed");
        let cfg = Config::multispecies(&Config::large_map_matrix());
        (Rule::random(seed, 15), cfg, format!("multispecies #{seed}"))
    } else if model == "ref" {
        (
            Rule::reference_s1111(),
            Config::vanilla(&[vec![10]]),
            "reference s1111".to_string(),
        )
    } else {
        let seed: u64 = model.parse().expect("rule seed");
        (
            Rule::random(seed, 10),
            Config::vanilla(&[vec![10]]),
            format!("random #{seed}"),
        )
    };
    match arg(6) {
        Some(m) if m.starts_with("soft") => {
            cfg.mixing = Mixing::Softmax(m[4..].parse().expect("softmax beta"));
        }
        Some("prop") => cfg.mixing = Mixing::Proportional,
        _ => {}
    }
    if let Some(b) = arg(4) {
        cfg.border = if b == "torus" {
            Border::Torus
        } else {
            Border::Wall
        };
    }
    let big_r = rule.big_r;
    let border = cfg.border;
    let embed = cfg.embed;
    let mixing = cfg.mixing;
    let mut sim = Sim::headless(n, None, rule, cfg).expect("sim");
    match seed_kind {
        "scatter" => sim.seed_scatter(41, 8, 40 * n / 512),
        "meta" => {
            sim.seed_full(41);
            sim.seed_p_blocks(41, 8);
        }
        _ => sim.seed_random_patch(41, 0.31),
    }
    if embed {
        sim.mutation = Mutation {
            p: 0.05,
            size: 10,
            ..Default::default()
        };
        sim.render_mode = RenderMode::SpeciesPca;
    }
    match arg(7) {
        Some("mass") => sim.render_mode = RenderMode::Mass,
        Some("rgb") => sim.render_mode = RenderMode::Channels,
        Some("channels") => sim.render_mode = RenderMode::Oklab,
        Some("species") => sim.render_mode = RenderMode::SpeciesPca,
        Some("hue") => sim.render_mode = RenderMode::Species,
        _ => {}
    }
    let m0 = sim.total_mass();
    let start = std::time::Instant::now();
    sim.step(steps);
    let m = sim.total_mass();
    let elapsed = start.elapsed();
    let a = sim.read_mass();
    let max = a.iter().copied().fold(f32::MIN, f32::max);
    let occupied = a.iter().filter(|&&v| v > 0.05).count() as f64 / a.len() as f64;
    sim.render();
    let rgba = sim.read_rgba();
    image::save_buffer(&out, &rgba, n, n, image::ColorType::Rgba8).expect("save png");
    println!(
        "{out}: {label} (R {big_r:.1}) {border:?} {mixing:?} {n}^2 on {}, {steps} steps in {elapsed:.1?} \
         ({:.0} steps/s); mass drift {:+.1e}, max cell {max:.2}, occupied {:.1}%",
        sim.adapter,
        steps as f64 / elapsed.as_secs_f64(),
        (m - m0) / m0,
        occupied * 100.0
    );
}
