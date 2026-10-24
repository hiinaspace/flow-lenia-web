//! Headless run to PNG, for agent checks and rule surveys (no window needed).
//!
//! cargo run --release -p sim --example snapshot -- OUT.png [steps] [ref|<rule seed>] [patch|scatter] [wall|torus] [n]

use sim::{Border, Rule, Sim, Transport};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let out = arg(0).unwrap_or("snapshot.png").to_string();
    let steps: u32 = arg(1).and_then(|s| s.parse().ok()).unwrap_or(1500);
    let (rule, label) = match arg(2) {
        Some(s) if s != "ref" => {
            let seed: u64 = s.parse().expect("rule seed");
            (Rule::random(seed, 10), format!("random #{seed}"))
        }
        _ => (Rule::reference_s1111(), "reference s1111".to_string()),
    };
    let scatter = arg(3) == Some("scatter");
    let border = if arg(4) == Some("torus") {
        Border::Torus
    } else {
        Border::Wall
    };
    let n: u32 = arg(5).and_then(|s| s.parse().ok()).unwrap_or(512);

    let big_r = rule.big_r;
    let mut sim = Sim::headless(
        n,
        None,
        rule,
        Transport {
            border,
            ..Default::default()
        },
    )
    .expect("sim");
    if scatter {
        sim.seed_scatter(41, 8, 40 * n / 512);
    } else {
        sim.seed_random_patch(41, 0.31);
    }
    let m0 = sim.total_mass();
    let start = std::time::Instant::now();
    sim.step(steps);
    let m = sim.total_mass();
    let a = sim.read_mass();
    let max = a.iter().copied().fold(f32::MIN, f32::max);
    let occupied = a.iter().filter(|&&v| v > 0.05).count() as f64 / a.len() as f64;
    sim.render();
    let rgba = sim.read_rgba();
    image::save_buffer(&out, &rgba, n, n, image::ColorType::Rgba8).expect("save png");
    println!(
        "{out}: {label} (R {big_r:.1}) {border:?} {n}^2, {steps} steps in {:.1?}; \
         mass drift {:+.1e}, max cell {max:.2}, occupied {:.1}%",
        start.elapsed(),
        (m - m0) / m0,
        occupied * 100.0
    );
}
