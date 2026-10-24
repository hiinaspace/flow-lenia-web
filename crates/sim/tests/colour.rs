//! Render modes 3 (Oklab channel mixing) and 4 (PCA species colouring).

use sim::{Config, RenderMode, Rule, Sim};

const N: u32 = 128;
const NN: usize = (N * N) as usize;

fn sim(mode: RenderMode) -> Sim {
    let cfg = Config::multispecies(&Config::large_map_matrix());
    let mut s = Sim::headless(N, None, Rule::random(7, 15), cfg).unwrap();
    s.render_mode = mode;
    s.color_scale = 1.0;
    s
}

fn pixel(px: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * N + x) * 4) as usize;
    [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32]
}

fn spread(c: [i32; 3]) -> i32 {
    c.iter().max().unwrap() - c.iter().min().unwrap()
}

/// Left half holds channel 0 only, right half equal parts of all three: the
/// first shows channel 0's hue, the second mixes to grey. Lightness follows
/// total mass, not which channel holds it.
#[test]
fn oklab_mixes_by_mass() {
    let mut s = sim(RenderMode::Oklab);
    let mut m = vec![0f32; 3 * NN];
    for y in 0..N as usize {
        for x in 0..N as usize {
            let cell = y * N as usize + x;
            if x < 64 {
                m[cell] = 1.0;
            } else {
                for c in 0..3 {
                    m[c * NN + cell] = 1.0 / 3.0;
                }
            }
        }
    }
    s.set_mass(&m);
    s.render();
    let px = s.read_rgba();
    let pure = pixel(&px, 20, 64);
    let mixed = pixel(&px, 100, 64);
    assert!(
        spread(pure) > 60,
        "channel 0 alone should be saturated: {pure:?}"
    );
    assert!(
        pure[0] > pure[1] && pure[0] > pure[2],
        "channel 0 is red-ish: {pure:?}"
    );
    assert!(
        spread(mixed) < 6,
        "equal channels should be grey: {mixed:?}"
    );
    // Same total mass, same Oklab L: sRGB luma lands close, unlike raw RGB.
    let luma = |c: [i32; 3]| 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
    assert!(
        (luma(pure) - luma(mixed)).abs() < 40.0,
        "{pure:?} vs {mixed:?}"
    );
    assert_eq!(pixel(&px, 0, 0), pixel(&px, 63, 127));
}

fn two_species(s: &mut Sim) {
    let k = s.rule().k();
    let mut p = vec![0f32; k * NN];
    for g in 0..k {
        for y in 0..N as usize {
            for x in 0..N as usize {
                // Opposite corners of the unit cube, so the species differ on every gene.
                p[g * NN + y * N as usize + x] = if x < 64 { 0.2 } else { 0.8 };
            }
        }
    }
    s.set_p(&p);
    s.set_mass(&vec![0.5; 3 * NN]);
}

/// Two species with equal mass get clearly different colours, each uniform,
/// and repeated renders of the same state don't drift or flip sign.
#[test]
fn pca_separates_species_and_is_stable() {
    let mut s = sim(RenderMode::SpeciesPca);
    two_species(&mut s);
    s.render();
    let first = s.read_rgba();
    let (a, b) = (pixel(&first, 20, 40), pixel(&first, 100, 90));
    let dist: i32 = (0..3).map(|i| (a[i] - b[i]).abs()).sum();
    assert!(dist > 80, "species should differ: {a:?} vs {b:?}");
    assert_eq!(a, pixel(&first, 50, 120));
    assert_eq!(b, pixel(&first, 70, 3));
    for _ in 0..5 {
        s.render();
    }
    let later = s.read_rgba();
    let drift = first
        .iter()
        .zip(&later)
        .map(|(&x, &y)| (x as i32 - y as i32).abs())
        .max()
        .unwrap();
    assert!(drift <= 2, "colours drifted by {drift}");
}

/// One species everywhere has no principal axes: render grey, not noise.
#[test]
fn pca_monoculture_is_grey() {
    let mut s = sim(RenderMode::SpeciesPca);
    s.reset_p();
    s.set_mass(&vec![0.5; 3 * NN]);
    s.render();
    let px = s.read_rgba();
    let c = pixel(&px, 30, 30);
    assert!(spread(c) < 6, "monoculture should be grey: {c:?}");
    assert!(c[0] > 60, "but lit by its mass: {c:?}");
}

/// An empty world leaves the axes from the last populated frame alone.
#[test]
fn pca_survives_an_empty_world() {
    let mut s = sim(RenderMode::SpeciesPca);
    two_species(&mut s);
    s.render();
    let before = s.read_rgba();
    s.seed_blank();
    s.render();
    assert!(s.read_rgba().chunks(4).all(|c| c[..3] == [0, 0, 0]));
    two_species(&mut s);
    s.render();
    let after = s.read_rgba();
    assert_eq!(pixel(&before, 20, 40), pixel(&after, 20, 40));
}
