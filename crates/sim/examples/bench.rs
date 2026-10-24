//! Throughput benchmark: per-stage GPU cost and rollout throughput with
//! several sims sharing one device.
//!
//! cargo run --release -p sim --example bench -- [out.json]

use std::time::Instant;

use sim::{Config, Rule, Sim};

fn multi() -> Config {
    Config::multispecies(&Config::large_map_matrix())
}

fn main() {
    let out = std::env::args().nth(1);
    let mut report = Vec::new();
    // Per-stage costs.
    for n in [128u32, 256, 512, 1024] {
        let mut s = Sim::headless(n, None, Rule::random(1, 15), multi()).unwrap();
        s.seed_full(1);
        s.seed_p_blocks(1, 8);
        let stages = s.profile_stages(if n <= 256 { 400 } else { 100 });
        let total: f64 = stages.iter().map(|x| x.1).sum();
        println!("stages {n}^2: total {total:.3} ms/step");
        for (name, ms) in &stages {
            println!("  {name:10} {ms:.4} ms ({:.0}%)", 100.0 * ms / total);
        }
        // End-to-end step rate for comparison.
        s.seed_full(1);
        s.seed_p_blocks(1, 8);
        s.step(50);
        s.wait();
        let t = Instant::now();
        let steps = if n <= 256 { 2000 } else { 500 };
        s.step(steps);
        s.wait();
        let sps = steps as f64 / t.elapsed().as_secs_f64();
        println!("  end-to-end {sps:.0} steps/s ({:.3} ms/step)", 1e3 / sps);
        report.push(format!(
            "{{\"kind\":\"stages\",\"n\":{n},\"stage_ms\":{{{}}},\"stage_total_ms\":{total:.4},\"step_ms\":{:.4}}}",
            stages.iter().map(|(k, v)| format!("\"{k}\":{v:.5}")).collect::<Vec<_>>().join(","),
            1e3 / sps
        ));
    }
    // Rollout throughput with B sims on one device, stepped round-robin.
    let first = Sim::headless(16, None, Rule::random(1, 15), multi()).unwrap();
    let device = first.device().clone();
    let queue = first.queue().clone();
    for n in [128u32, 256] {
        for b in [1usize, 2, 4, 8, 16, 32] {
            let mut sims: Vec<Sim> = (0..b)
                .map(|i| {
                    let mut s = Sim::new(
                        device.clone(),
                        queue.clone(),
                        n,
                        None,
                        Rule::random(i as u64 + 1, 15),
                        multi(),
                    )
                    .unwrap();
                    s.seed_full(i as u64);
                    s.seed_p_blocks(i as u64, 8);
                    s
                })
                .collect();
            let steps = 1000u32;
            let chunk = 50;
            let t = Instant::now();
            for _ in 0..steps / chunk {
                for s in &mut sims {
                    s.step(chunk);
                }
            }
            sims[0].wait();
            let secs = t.elapsed().as_secs_f64();
            let world_steps = (b as u64 * steps as u64) as f64;
            let per_hour_2k = world_steps / secs * 3600.0 / 2000.0;
            println!(
                "rollouts {n}^2 B={b:2}: {:.0} world-steps/s, {per_hour_2k:.0} rollouts/h of 2000 steps",
                world_steps / secs
            );
            report.push(format!(
                "{{\"kind\":\"rollouts\",\"n\":{n},\"b\":{b},\"world_steps_per_s\":{:.1},\"rollouts_per_hour_2000\":{per_hour_2k:.0}}}",
                world_steps / secs
            ));
        }
    }
    if let Some(path) = out {
        std::fs::write(&path, format!("[{}]\n", report.join(",\n"))).unwrap();
        println!("wrote {path}");
    }
}
