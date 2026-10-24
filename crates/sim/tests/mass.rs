//! Mass conservation of the full Flow-Lenia step (M1 gate: relative drift
//! < 1e-4 over 10k steps at 512^2). The reference itself drifts about
//! -1.5e-7 relative per step (f32 cancellation); the port divides per source
//! by its own footprint weight sum with corrected division, which leaves only
//! unbiased rounding (a random walk).

use sim::{Border, Rule, Sim, Transport};

fn golden_rule() -> Rule {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/wall_s1111/manifest.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn drift(border: Border, n: u32, steps: u32) -> f64 {
    let t = Transport {
        border,
        ..Default::default()
    };
    let mut s = Sim::headless(n, None, golden_rule(), t).unwrap();
    s.seed_random_patch(3, 0.3);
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
        "{border:?} {n}^2: {steps} steps in {:.1?}, mass {m0:.6} -> {m:.6}, \
         final drift {:+.2e}, worst {worst:.2e}, max cell {mx:.3}",
        start.elapsed(),
        (m - m0) / m0
    );
    assert!(m.is_finite() && mx.is_finite(), "non-finite state");
    worst
}

#[test]
fn mass_drift_10k_steps_wall() {
    let worst = drift(Border::Wall, 512, 10_000);
    assert!(worst < 1e-5, "relative drift {worst:e}");
}

#[test]
fn mass_drift_10k_steps_torus() {
    let worst = drift(Border::Torus, 512, 10_000);
    assert!(worst < 1e-5, "relative drift {worst:e}");
}
