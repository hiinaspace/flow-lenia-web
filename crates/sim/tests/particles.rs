//! Particle transport: with resampling every step it reproduces grid gather
//! transport's mass dynamics; with long-lived particles it conserves mass.

use sim::{Border, Config, Mutation, Rule, Sim};

const N: u32 = 128;

fn vanilla(border: Border) -> Sim {
    let cfg = Config {
        border,
        ..Config::vanilla(&[vec![10]])
    };
    Sim::headless(N, None, Rule::reference_s1111(), cfg).unwrap()
}

#[test]
fn resample_every_step_matches_grid_transport() {
    for border in [Border::Torus, Border::Wall] {
        let mut grid = vanilla(border);
        let mut part = vanilla(border);
        part.particles = Some(1);
        for s in [&mut grid, &mut part] {
            s.seed_random_patch(3, 0.4);
        }
        for step in 1..=20 {
            grid.step(1);
            part.step(1);
            let (a, b) = (grid.read_mass(), part.read_mass());
            let worst = a
                .iter()
                .zip(&b)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0, f32::max);
            // Fixed point is 2^-20 per deposit; chaos amplifies slowly.
            let tol = 1e-5 * (1u32 << step.min(10)) as f32;
            assert!(worst < tol, "{border:?} step {step}: max |diff| {worst}");
        }
    }
}

#[test]
fn long_lived_particles_conserve_mass() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    s.particles = Some(64);
    s.mutation = Mutation {
        p: 0.1,
        size: 10,
        ..Default::default()
    };
    s.seed_scatter(4, 10, 20);
    s.seed_p_blocks(4, 4);
    let m0 = s.total_mass();
    s.step(1000);
    let m1 = s.total_mass();
    assert!(m1.is_finite());
    assert!(((m1 - m0) / m0).abs() < 1e-5, "mass {m0} -> {m1}");
    assert!(s.read_p().iter().all(|v| v.is_finite()));
}

/// Particle buffers only exist once particle transport is on, so a
/// 1024^2 multispecies grid fits the default 128 MB binding limit.
#[test]
fn big_grid_without_particles_fits_default_limits() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(1024, None, Rule::random(7, 15), cfg).unwrap();
    s.seed_full(1);
    s.step(1);
    assert!(s.total_mass().is_finite());
}
