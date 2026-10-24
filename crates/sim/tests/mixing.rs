//! Parameter embedding: gene-wise stochastic mixing and beam mutation.

use sim::{Config, Mixing, Mutation, Rule, Sim};

const N: usize = 128;
const DD: i32 = 5;

fn sim_with(mixing: Mixing) -> Sim {
    let cfg = Config {
        mixing,
        ..Config::multispecies(&Config::large_map_matrix())
    };
    Sim::headless(N as u32, None, Rule::random(7, 15), cfg).unwrap()
}

fn sim() -> Sim {
    sim_with(Mixing::Proportional)
}

fn wrap(v: i32) -> usize {
    v.rem_euclid(N as i32) as usize
}

/// Every output gene value is copied from the same gene of some cell in the
/// destination's (2 dd + 1)^2 window: values are selected, never blended.
#[test]
fn mixing_selects_values_from_the_window() {
    let mut s = sim();
    s.seed_full(1);
    s.seed_p_blocks(1, 16);
    // Make every cell's P unique so a match identifies its source.
    let k = s.rule().k();
    let mut p = s.read_p();
    for (idx, v) in p.iter_mut().enumerate() {
        *v += idx as f32 * 1e-3;
    }
    s.set_p(&p);
    s.step(1);
    let out = s.read_p();
    let mut checked = 0;
    for g in 0..k {
        for i in 0..N as i32 {
            for j in 0..N as i32 {
                let v = out[g * N * N + i as usize * N + j as usize];
                let found = (-DD..=DD).any(|di| {
                    (-DD..=DD).any(|dj| p[g * N * N + wrap(i - di) * N + wrap(j - dj)] == v)
                });
                assert!(found, "gene {g} at ({i}, {j}): {v} not in its window");
                checked += 1;
            }
        }
    }
    println!("checked {checked} gene values");
}

/// Reference softmax (beta 1) with no mass anywhere: every source has logit
/// 0, so each gene picks a uniform source in the window: offsets have mean 0
/// and variance 10 per axis ((11^2 - 1) / 12), independently per gene.
#[test]
fn softmax_mixing_without_mass_is_uniform_over_the_window() {
    let mut s = sim_with(Mixing::Softmax(1.0));
    s.seed_blank();
    let k = s.rule().k();
    // Gene g encodes its cell's position: row for even g, column for odd g.
    let mut p = vec![0f32; k * N * N];
    for g in 0..k {
        for i in 0..N {
            for j in 0..N {
                p[g * N * N + i * N + j] = if g % 2 == 0 { i } else { j } as f32;
            }
        }
    }
    s.set_p(&p);
    s.step(1);
    let out = s.read_p();
    let (mut sum, mut sq, mut count) = (0f64, 0f64, 0f64);
    let mut agree = 0usize;
    for i in 0..N {
        for j in 0..N {
            let here = [i, j];
            for g in 0..k {
                let src = out[g * N * N + i * N + j] as i32;
                let mut off = here[g % 2] as i32 - src;
                if off > N as i32 / 2 {
                    off -= N as i32;
                } else if off < -(N as i32) / 2 {
                    off += N as i32;
                }
                assert!(off.abs() <= DD, "offset {off} outside the window");
                sum += off as f64;
                sq += (off * off) as f64;
                count += 1.0;
            }
            // Genes 0 and 2 both encode the row: independent picks rarely agree.
            agree += (out[i * N + j] == out[2 * N * N + i * N + j]) as usize;
        }
    }
    let mean = sum / count;
    let var = sq / count - mean * mean;
    let agree_rate = agree as f64 / (N * N) as f64;
    println!(
        "offset mean {mean:+.4}, variance {var:.3} (want 0, 10); row genes agree {agree_rate:.3} (want ~0.09)"
    );
    assert!(mean.abs() < 0.05, "mean {mean}");
    assert!((var - 10.0).abs() < 0.2, "variance {var}");
    assert!(agree_rate < 0.15, "genes not independent: {agree_rate}");
}

/// Proportional mixing: a cell receiving no mass keeps its own P.
#[test]
fn proportional_mixing_without_mass_keeps_p() {
    let mut s = sim();
    s.seed_blank();
    s.seed_p_blocks(3, 16);
    let before = s.read_p();
    s.step(3);
    assert!(s.read_p() == before);
}

/// p = 1: each step adds one delta per gene over exactly one size x size square.
#[test]
fn beam_mutation_shifts_one_square() {
    let mut s = sim();
    s.seed_blank();
    s.reset_p();
    let h = s.rule().h.clone();
    s.mutation = Mutation {
        p: 1.0,
        size: 10,
        ..Default::default()
    };
    s.step(1);
    let out = s.read_p();
    let k = h.len();
    let mut changed = vec![false; N * N];
    for g in 0..k {
        for cell in 0..N * N {
            if out[g * N * N + cell] != h[g] {
                changed[cell] = true;
            }
        }
    }
    let cells: Vec<usize> = (0..N * N).filter(|&c| changed[c]).collect();
    assert_eq!(cells.len(), 100, "mutated cells");
    let (rows, cols): (Vec<usize>, Vec<usize>) = cells.iter().map(|&c| (c / N, c % N)).unzip();
    let span = |v: &[usize]| v.iter().max().unwrap() - v.iter().min().unwrap() + 1;
    assert_eq!((span(&rows), span(&cols)), (10, 10), "not a 10 x 10 square");
    // One delta per gene: every mutated cell moved by the same amount.
    for g in 0..k {
        let d0 = out[g * N * N + cells[0]] - h[g];
        for &c in &cells {
            assert!((out[g * N * N + c] - h[g] - d0).abs() < 1e-6);
        }
    }
}

/// With mutation and stochastic mixing on, the trajectory depends only on
/// the reseed key and the step count: not on how steps are chunked into
/// submissions, nor on what the Sim ran before.
#[test]
fn episodes_are_reproducible() {
    let run = |s: &mut Sim, chunks: &[u32]| {
        s.reseed(77);
        s.seed_full(5);
        s.seed_p_blocks(5, 4);
        s.mutation = Mutation {
            p: 0.5,
            size: 8,
            ..Default::default()
        };
        for &c in chunks {
            s.step(c);
        }
        (s.read_mass(), s.read_p())
    };
    let mut s = sim_with(Mixing::Softmax(1.0));
    let a = run(&mut s, &[60]);
    let b = run(&mut s, &[1, 7, 13, 39]);
    assert!(a == b, "chunking changed the trajectory");
    // Something else in between, then the same episode again.
    s.reseed(3);
    s.seed_full(9);
    s.step(25);
    let c = run(&mut s, &[30, 30]);
    assert!(a == c, "a previous episode leaked into this one");
    let mut fresh = sim_with(Mixing::Softmax(1.0));
    assert!(a == run(&mut fresh, &[60]), "fresh sim differs");
    s.reseed(78);
    s.seed_full(5);
    s.seed_p_blocks(5, 4);
    s.step(60);
    assert!(s.read_p() != a.1, "different keys should differ");
}
