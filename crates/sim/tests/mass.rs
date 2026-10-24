//! Mass conservation of the full Flow-Lenia step (gate: relative drift < 1e-4
//! over 10k steps at 512^2). The reference itself drifts about -1.5e-7
//! relative per step (f32 cancellation); the port divides per source by its
//! own footprint weight sum with corrected division, which leaves only
//! unbiased rounding at sigma = 0.65 (a random walk). Mixing and mutation
//! move P, not mass.

use sim::{Border, Config, Mutation, Rule, Sim};

fn golden_rule() -> Rule {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/wall_s1111/manifest.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn drift(label: &str, mut s: Sim, steps: u32) -> f64 {
    let m0 = s.total_mass();
    let mut worst = 0f64;
    let chunk = 500;
    let start = std::time::Instant::now();
    for _ in 0..steps / chunk {
        s.step(chunk);
        let d = (s.total_mass() - m0) / m0;
        worst = worst.max(d.abs());
    }
    let m = s.total_mass();
    let mx = s.read_mass().iter().copied().fold(f32::MIN, f32::max);
    println!(
        "{label} {}^2 on {}: {steps} steps in {:.1?}, mass {m0:.6} -> {m:.6}, \
         final drift {:+.2e}, worst {worst:.2e}, max cell {mx:.3}",
        s.n,
        s.adapter,
        start.elapsed(),
        (m - m0) / m0
    );
    assert!(m.is_finite() && mx.is_finite(), "non-finite state");
    worst
}

fn vanilla(border: Border) -> Sim {
    let cfg = Config {
        border,
        ..Config::vanilla(&[vec![10]])
    };
    let mut s = Sim::headless(512, None, golden_rule(), cfg).unwrap();
    s.seed_random_patch(3, 0.3);
    s
}

#[test]
fn mass_drift_10k_steps_wall() {
    let worst = drift("vanilla wall", vanilla(Border::Wall), 10_000);
    assert!(worst < 1e-5, "relative drift {worst:e}");
}

#[test]
fn mass_drift_10k_steps_torus() {
    let worst = drift("vanilla torus", vanilla(Border::Torus), 10_000);
    assert!(worst < 1e-5, "relative drift {worst:e}");
}

#[test]
fn mass_drift_10k_steps_multispecies() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(512, None, Rule::random(7, 15), cfg).unwrap();
    s.seed_full(3);
    s.seed_p_blocks(3, 8);
    s.mutation = Mutation {
        p: 0.05,
        size: 10,
        ..Default::default()
    };
    let worst = drift("multispecies torus", s, 10_000);
    // sigma = 0.6 leaves a small systematic loss (~4e-9 per step, ~4e-5 over
    // 10k): nearly every source divides by the same constant 2 sigma = 1.2,
    // and correctly rounded f32 division by 6/5 lands on few ulp residues, so
    // the errors don't cancel. The reference drifts ~40x faster. Exact
    // conservation would need fixed-point transport.
    assert!(worst < 1e-4, "relative drift {worst:e}");
}
