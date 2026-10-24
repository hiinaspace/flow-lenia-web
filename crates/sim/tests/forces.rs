//! External forces, momentum, the painted field, mouse pushes, clone stamps
//! and the mutation gradient.

use sim::{Border, Config, Forces, Mixing, Mutation, Push, PushMode, Rule, Sim};

const N: u32 = 128;
const NN: usize = (N * N) as usize;

/// One channel with all kernel weights zero: U = 0, so mass only feels its
/// own density repulsion plus the external forces.
fn inert(border: Border) -> Sim {
    let mut rule = Rule::random(3, 10);
    rule.h.iter_mut().for_each(|h| *h = 0.0);
    let cfg = Config {
        border,
        ..Config::vanilla(&[vec![10]])
    };
    Sim::headless(N, None, rule, cfg).unwrap()
}

/// A smooth low-density blob (alpha ~ 0, so repulsion barely acts).
fn blob(s: &mut Sim, cx: f32, cy: f32, r: f32) {
    let mut m = vec![0f32; NN];
    for y in 0..N as usize {
        for x in 0..N as usize {
            let q = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)) / (r * r);
            if q < 1.0 {
                m[y * N as usize + x] = 0.2 * (1.0 - q) * (1.0 - q);
            }
        }
    }
    s.set_mass(&m);
}

/// Mass-weighted centre (x, y), no wrapping (keep blobs away from the edge).
fn centre(s: &Sim) -> (f64, f64) {
    let m = s.read_mass();
    let (mut w, mut x, mut y) = (0.0, 0.0, 0.0);
    for (i, &v) in m.iter().enumerate() {
        let v = v as f64;
        w += v;
        x += v * ((i % N as usize) as f64 + 0.5);
        y += v * ((i / N as usize) as f64 + 0.5);
    }
    (x / w, y / w)
}

fn mean_radius(s: &Sim, cx: f64, cy: f64) -> f64 {
    let m = s.read_mass();
    let (mut w, mut r) = (0.0, 0.0);
    for (i, &v) in m.iter().enumerate() {
        let (x, y) = ((i % N as usize) as f64 + 0.5, (i / N as usize) as f64 + 0.5);
        w += v as f64;
        r += v as f64 * (x - cx).hypot(y - cy);
    }
    r / w
}

#[test]
fn gravity_moves_mass_down_and_conserves_it() {
    let mut s = inert(Border::Torus);
    blob(&mut s, 64.0, 40.0, 12.0);
    let m0 = s.total_mass();
    s.forces.gravity = [0.0, 0.5];
    s.step(40);
    let (x, y) = centre(&s);
    // dt 0.2 * 0.5 = 0.1 cells per step of displacement. The centroid moves
    // ~1.5x that: with sigma 0.65 the reintegration box (1.3 wide) has its
    // per-cell overlap capped at 1, which skews small moves forward.
    assert!(y > 44.0 && y < 48.0, "centre y {y}");
    assert!((x - 64.0).abs() < 0.05, "centre x {x}");
    assert!(((s.total_mass() - m0) / m0).abs() < 1e-5);
}

#[test]
fn pull_gathers_mass_towards_the_centre() {
    let mut s = inert(Border::Wall);
    let mut m = vec![0.05f32; NN];
    m.iter_mut().step_by(7).for_each(|v| *v = 0.1);
    s.set_mass(&m);
    let before = mean_radius(&s, 64.0, 64.0);
    s.forces.pull = 1.0;
    s.step(100);
    let after = mean_radius(&s, 64.0, 64.0);
    assert!(after < before * 0.85, "mean radius {before} -> {after}");
}

/// Momentum carries velocity with the mass: under the same force the blob
/// speeds up towards dt F / (1 - m), and it coasts once the force stops.
#[test]
fn momentum_accelerates_and_coasts() {
    let run = |momentum: f32| {
        let mut s = inert(Border::Torus);
        blob(&mut s, 64.0, 30.0, 12.0);
        let m0 = s.total_mass();
        s.forces = Forces {
            gravity: [0.0, 0.2],
            momentum,
            ..Default::default()
        };
        s.step(30);
        let (_, y1) = centre(&s);
        s.forces.gravity = [0.0; 2];
        s.step(10);
        let (_, y2) = centre(&s);
        assert!(
            ((s.total_mass() - m0) / m0).abs() < 1e-5,
            "momentum {momentum}"
        );
        (y1 - 30.0, y2 - y1)
    };
    let (fall0, coast0) = run(0.0);
    let (fall, coast) = run(0.5);
    assert!(fall0 > 1.2 && fall0 < 2.4, "plain fall {fall0}");
    assert!(fall > 1.6 * fall0, "momentum fall {fall} vs {fall0}");
    assert!(coast0.abs() < 0.05, "plain flow stops: {coast0}");
    // Retaining half per step, the coast sums to about one step of velocity.
    assert!(coast > 0.08, "momentum coasts: {coast}");
}

#[test]
fn painted_field_pushes_and_clears() {
    let mut s = inert(Border::Torus);
    blob(&mut s, 50.0, 64.0, 10.0);
    s.paint_field(50.0, 64.0, 30.0, 1.0, [0.5, 0.0]);
    let f = s.read_field();
    let at = f[64 * N as usize + 50];
    assert!((at[0] - 0.5).abs() < 0.01 && at[1].abs() < 1e-6, "{at:?}");
    s.step(20);
    let (x, _) = centre(&s);
    assert!(x > 51.5, "centre x {x}");
    // Fading with a full-strength negative stroke zeroes the middle.
    s.paint_field(50.0, 64.0, 30.0, -1.0, [0.0, 0.0]);
    let faded = s.read_field()[64 * N as usize + 50];
    assert!(faded[0].abs() < 1e-3, "{faded:?}");
    s.clear_field();
    assert!(s.read_field().iter().all(|v| *v == [0.0, 0.0]));
}

#[test]
fn mouse_attract_and_smudge() {
    let mut s = inert(Border::Torus);
    blob(&mut s, 64.0, 64.0, 20.0);
    s.push = Some(Push {
        x: 64.0,
        y: 64.0,
        radius: 30.0,
        strength: 1.0,
        mode: PushMode::Point,
        drag: [0.0; 2],
    });
    let before = mean_radius(&s, 64.0, 64.0);
    s.step(20);
    let after = mean_radius(&s, 64.0, 64.0);
    assert!(after < before * 0.9, "attract {before} -> {after}");

    blob(&mut s, 64.0, 64.0, 10.0);
    s.push = Some(Push {
        mode: PushMode::Smudge,
        drag: [-1.0, 0.0],
        ..s.push.unwrap()
    });
    s.step(20);
    let (x, _) = centre(&s);
    assert!(x < 62.5, "smudge left: {x}");
    s.push = None;
}

#[test]
fn clone_stamps_mass_and_rules() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    s.seed_full(2);
    s.seed_p_blocks(2, 8);
    let clip = s.copy_region(30.0, 30.0, 20);
    let (m0, p0) = (s.read_mass(), s.read_p());
    s.paste_region(&clip, 90.0, 100.0, true, false);
    let (m1, p1) = (s.read_mass(), s.read_p());
    let k = s.rule().k();
    // Centre cell of the stamp matches the centre of the copy, every channel.
    for c in 0..3 {
        assert_eq!(m1[c * NN + 100 * 128 + 90], m0[c * NN + 30 * 128 + 30]);
    }
    assert_eq!(p1, p0, "mass-only stamp keeps P");
    // Outside the disc (the square's corner) is untouched.
    assert_eq!(m1[81 * 128 + 81], m0[81 * 128 + 81]);

    s.paste_region(&clip, 90.0, 100.0, false, true);
    let p2 = s.read_p();
    for g in 0..k {
        assert_eq!(p2[g * NN + 100 * 128 + 90], p0[g * NN + 30 * 128 + 30]);
    }
    assert_eq!(s.read_mass(), m1, "rules-only stamp keeps mass");
}

/// gradient 1: beams near the centre are nearly all dropped.
#[test]
fn mutation_gradient_spares_the_centre() {
    let cfg = Config {
        mixing: Mixing::Proportional,
        ..Config::multispecies(&Config::large_map_matrix())
    };
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    s.seed_blank(); // no mass: proportional mixing leaves P where it is
    s.reset_p();
    let p0 = s.read_p();
    s.mutation = Mutation {
        p: 1.0,
        size: 4,
        gradient: 1.0,
    };
    s.step(400);
    let p = s.read_p();
    let (mut inner, mut inner_n, mut outer, mut outer_n) = (0, 0, 0, 0);
    for y in 0..N as usize {
        for x in 0..N as usize {
            let r = (x as f32 - 64.0).hypot(y as f32 - 64.0);
            let changed = (p[y * N as usize + x] != p0[y * N as usize + x]) as u32;
            if r < 16.0 {
                inner += changed;
                inner_n += 1;
            } else if r > 48.0 && r < 62.0 {
                outer += changed;
                outer_n += 1;
            }
        }
    }
    let (fi, fo) = (inner as f64 / inner_n as f64, outer as f64 / outer_n as f64);
    assert!(fo > 0.1, "rim should mutate: {fo}");
    assert!(fi < 0.4 * fo, "centre {fi} vs rim {fo}");
}

/// A sink on channel 0 removes only channel 0, at its painted rate.
#[test]
fn sinks_remove_masked_channels() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut rule = Rule::random(7, 15);
    rule.h.iter_mut().for_each(|h| *h = 0.0);
    let mut s = Sim::headless(N, None, rule, cfg).unwrap();
    s.set_mass(&vec![0.1; 3 * NN]);
    s.paint_sink(64.0, 64.0, 200.0, 0.1, 0b001);
    let sink = s.read_sinks();
    assert!(
        (sink[64 * 128 + 64] - 0.1).abs() < 1e-3,
        "{}",
        sink[64 * 128 + 64]
    );
    assert!(sink[NN..].iter().all(|&v| v == 0.0));
    let total = |m: &[f32], c: usize| {
        m[c * NN..(c + 1) * NN]
            .iter()
            .map(|&v| v as f64)
            .sum::<f64>()
    };
    let m0 = s.read_mass();
    s.step(5);
    let m1 = s.read_mass();
    assert!(total(&m1, 0) < 0.8 * total(&m0, 0), "channel 0 drained");
    for c in 1..3 {
        assert!(
            (total(&m1, c) / total(&m0, c) - 1.0).abs() < 1e-4,
            "channel {c} kept"
        );
    }
    s.clear_sinks();
    let m2 = s.read_mass();
    s.step(5);
    assert!((s.total_mass() / m2.iter().map(|&v| v as f64).sum::<f64>() - 1.0).abs() < 1e-4);
}

/// A painted zero-rate disc gets no beams; a boosted one gets most of them.
#[test]
fn mutation_field_steers_beams() {
    let cfg = Config {
        mixing: Mixing::Proportional,
        ..Config::multispecies(&Config::large_map_matrix())
    };
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    s.seed_blank();
    s.reset_p();
    let p0 = s.read_p();
    s.mutation = Mutation {
        p: 0.2,
        size: 4,
        ..Default::default()
    };
    s.paint_mutation(32.0, 64.0, 20.0, -8.0); // off on the left
    s.paint_mutation(96.0, 64.0, 20.0, 7.0); // up to 8x on the right
    s.step(400);
    let p = s.read_p();
    let changed = |cx: f32| {
        let mut k = 0;
        for y in 54..74 {
            for x in (cx as usize - 10)..(cx as usize + 10) {
                k += (p[y * 128 + x] != p0[y * 128 + x]) as u32;
            }
        }
        k
    };
    let (off, hot) = (changed(32.0), changed(96.0));
    assert_eq!(off, 0, "zero-rate centre mutated");
    assert!(hot > 40, "boosted centre barely mutated: {hot}");
    s.clear_mutation_field();
    assert!(s.mutation_field().is_none());
}

/// Pasting a clip larger than the grid wraps; snapshot/restore round-trips.
#[test]
fn stamp_wraps_and_snapshot_restores() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg.clone()).unwrap();
    s.seed_full(5);
    s.seed_p_blocks(5, 4);
    s.paint_field(10.0, 10.0, 8.0, 1.0, [1.0, 0.0]);
    s.paint_sink(20.0, 20.0, 8.0, 0.2, 0b111);
    s.paint_mutation(30.0, 30.0, 8.0, 2.0);
    let clip = s.copy_region(64.0, 64.0, 16);
    assert!(s.paste_region(&clip, 2.0, 2.0, true, true));
    let m = s.read_mass();
    // The clip's top-left is (-6, -6): its cell (8, 8) lands at (2, 2) and
    // (5, 5) wraps round to (127, 127).
    assert_eq!(m[2 * 128 + 2], clip.mass[8 * 16 + 8]);
    assert_eq!(m[127 * 128 + 127], clip.mass[5 * 16 + 5]);
    let snap = s.snapshot();
    let mut t = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    t.restore(&snap).unwrap();
    let back = t.snapshot();
    assert_eq!(back.mass, snap.mass);
    assert_eq!(back.p, snap.p);
    assert_eq!(back.field, snap.field);
    assert_eq!(back.sink, snap.sink);
    assert_eq!(back.mutation_field, snap.mutation_field);
    // A mismatched model refuses instead of corrupting.
    let mut v = Sim::headless(N, None, Rule::random(1, 10), Config::vanilla(&[vec![10]])).unwrap();
    assert!(v.restore(&snap).is_err());
    assert!(!v.paste_region(&clip, 5.0, 5.0, true, true));
}

/// Opposite per-channel gains on one painted current split the channels.
#[test]
fn channel_gains_split_channels() {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut rule = Rule::random(7, 15);
    rule.h.iter_mut().for_each(|h| *h = 0.0);
    let mut s = Sim::headless(N, None, rule, cfg).unwrap();
    let mut m = vec![0f32; 3 * NN];
    for c in 0..3 {
        for y in 54..74 {
            for x in 54..74 {
                m[c * NN + y * 128 + x] = 0.1;
            }
        }
    }
    s.set_mass(&m);
    s.paint_field(64.0, 64.0, 200.0, 1.0, [0.5, 0.0]);
    s.forces.channel_gain = [1.0, -1.0, 0.0, 0.0];
    s.step(30);
    let m = s.read_mass();
    let cx = |c: usize| {
        let (mut w, mut x) = (0.0f64, 0.0f64);
        for i in 0..NN {
            let v = m[c * NN + i] as f64;
            w += v;
            x += v * ((i % 128) as f64 + 0.5);
        }
        x / w
    };
    let (a, b, z) = (cx(0), cx(1), cx(2));
    assert!(a > 65.0, "channel 0 goes with the current: {a}");
    assert!(b < 63.0, "channel 1 goes against it: {b}");
    assert!((z - 64.0).abs() < 0.3, "channel 2 stays: {z}");
}
