//! Compares the GPU port against states dumped from the JAX reference by
//! tools/golden/dump_golden.py. Run with `--nocapture` to see the error table.

use std::path::{Path, PathBuf};

use serde_json::Value;
use sim::{Border, Rule, Sim, Transport};

struct Case {
    dir: PathBuf,
    m: Value,
    n: usize,
    k: usize,
}

impl Case {
    fn load(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name);
        let m: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        let n = m["size"].as_u64().unwrap() as usize;
        let k = m["k"].as_u64().unwrap() as usize;
        Self { dir, m, n, k }
    }

    fn array(&self, name: &str) -> Vec<f32> {
        let bytes = std::fs::read(self.dir.join(format!("{name}.f32"))).unwrap();
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect()
    }

    fn rule(&self) -> Rule {
        serde_json::from_value(self.m.clone()).unwrap()
    }

    fn transport(&self) -> Transport {
        Transport {
            dt: self.m["dt"].as_f64().unwrap() as f32,
            sigma: self.m["sigma"].as_f64().unwrap() as f32,
            dd: self.m["dd"].as_i64().unwrap() as i32,
            border: serde_json::from_value(self.m["border"].clone()).unwrap(),
        }
    }

    fn sim(&self) -> Sim {
        let mut s = Sim::headless(self.n as u32, None, self.rule(), self.transport()).unwrap();
        s.set_mass(&self.array("A0"));
        s
    }
}

/// (max abs error, max abs error / max abs reference value)
fn err(got: &[f32], want: &[f32]) -> (f64, f64) {
    assert_eq!(got.len(), want.len());
    let max_err = got
        .iter()
        .zip(want)
        .map(|(a, b)| (a - b).abs() as f64)
        .fold(0.0, f64::max);
    let scale = want
        .iter()
        .map(|v| v.abs() as f64)
        .fold(0.0, f64::max)
        .max(1e-30);
    (max_err, max_err / scale)
}

#[test]
fn kernels_match_reference() {
    let c = Case::load("wall_s1111");
    let ours = c.rule().kernels(c.n);
    let theirs = c.array("kernels"); // [X, Y, k], centred
    let (n, k) = (c.n, c.k);
    let mut unshifted = vec![0f32; n * n * k];
    for ki in 0..k {
        for i in 0..n {
            for j in 0..n {
                let (si, sj) = ((i + n / 2) % n, (j + n / 2) % n);
                unshifted[(i * n + j) * k + ki] = ours[ki * n * n + si * n + sj];
            }
        }
    }
    let (abs, rel) = err(&unshifted, &theirs);
    println!("kernels: max abs {abs:.2e}, rel {rel:.2e}");
    assert!(rel < 1e-5, "kernels differ: rel {rel:e}");
}

fn step1(name: &str) {
    let c = Case::load(name);
    let mut s = c.sim();
    s.step(1);
    let (n, k) = (c.n, c.k);

    let raw = s.read_u_raw(); // kernel-major
    let theirs_raw = c.array("step1_U_raw"); // [X, Y, k]
    let mut ours_raw = vec![0f32; n * n * k];
    for ki in 0..k {
        for cell in 0..n * n {
            ours_raw[cell * k + ki] = raw[ki * n * n + cell];
        }
    }
    let (abs_raw, rel_raw) = err(&ours_raw, &theirs_raw);
    let (abs_u, rel_u) = err(&s.read_u(), &c.array("step1_U"));

    // Reference flow F -> clipped displacement, as the transport pass sees it.
    let t = c.transport();
    let ma = t.dd as f32 - t.sigma;
    let f = c.array("step1_F"); // [X, Y, 2]
    let mut want_disp = vec![0f32; n * n * 2];
    for i in 0..n {
        for j in 0..n {
            for q in 0..2 {
                let mut d = (t.dt * f[(i * n + j) * 2 + q]).clamp(-ma, ma);
                if t.border == Border::Wall {
                    let pos = [i, j][q] as f32 + 0.5;
                    d = (pos + d).clamp(t.sigma, n as f32 - t.sigma) - pos;
                }
                want_disp[(i * n + j) * 2 + q] = d;
            }
        }
    }
    let got_disp: Vec<f32> = s.read_disp().into_iter().flatten().collect();
    let (abs_d, rel_d) = err(&got_disp, &want_disp);
    let (abs_a, rel_a) = err(&s.read_mass(), &c.array("A1"));
    println!(
        "{name} step 1: U_raw {abs_raw:.2e}/{rel_raw:.2e}  U {abs_u:.2e}/{rel_u:.2e}  \
         disp {abs_d:.2e}/{rel_d:.2e}  A1 {abs_a:.2e}/{rel_a:.2e}  (max abs / rel)"
    );
    assert!(rel_raw < 1e-4, "U_raw rel {rel_raw:e}");
    assert!(rel_u < 1e-4, "U rel {rel_u:e}");
    assert!(abs_d < 1e-3, "disp abs {abs_d:e}");
    assert!(rel_a < 1e-4, "A1 rel {rel_a:e}");
}

#[test]
fn step1_matches_reference_wall() {
    step1("wall_s1111");
}

#[test]
fn step1_matches_reference_torus() {
    step1("torus_s1111");
}

fn trajectory(name: &str) {
    let c = Case::load(name);
    let mut s = c.sim();
    let mut done = 0;
    let save_steps: Vec<u32> = serde_json::from_value(c.m["save_steps"].clone()).unwrap();
    for t in save_steps {
        s.step(t - done);
        done = t;
        let want = c.array(&format!("A{t}"));
        let got = s.read_mass();
        let (abs, rel) = err(&got, &want);
        let want_mass = c.m["mass"][t.to_string()].as_f64().unwrap();
        let got_mass: f64 = got.iter().map(|&v| v as f64).sum();
        println!(
            "{name} A{t}: max abs {abs:.2e}, rel {rel:.2e}; mass ours {got_mass:.6} ref {want_mass:.6}"
        );
        // Float differences grow through the nonlinear dynamics: an f64 rerun
        // of the reference diverges from its own f32 run by about as much
        // (5e-4 at step 50, 3e-2 at 100). Tight early, loose once chaotic.
        let bound = match t {
            0..=20 => 1e-3,
            21..=50 => 5e-3,
            _ => 5e-2,
        };
        assert!(rel < bound, "{name} A{t}: rel {rel:e} >= {bound:e}");
    }
}

#[test]
fn trajectory_matches_reference_wall() {
    trajectory("wall_s1111");
}

#[test]
fn trajectory_matches_reference_torus() {
    trajectory("torus_s1111");
}

// Border coverage: whole-grid fields put mass on every edge cell (and A ~ 1
// for the crowding term); corner blobs straddle both edges, exercising the
// wall clamp and the torus wrap. Odd k = 7 exercises the unpaired FFT slot.

#[test]
fn trajectory_wall_full() {
    trajectory("wall_full_s5");
}

#[test]
fn trajectory_torus_full() {
    trajectory("torus_full_s5");
}

#[test]
fn trajectory_wall_corner() {
    trajectory("wall_corner_s5");
}

#[test]
fn trajectory_torus_corner() {
    trajectory("torus_corner_s5");
}
