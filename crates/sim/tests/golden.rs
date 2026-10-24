//! Compares the GPU port against states dumped from the JAX reference by
//! tools/golden/dump_golden.py. Run with `--nocapture` to see the error table.
//!
//! Reference arrays are channel-last ([X, Y, C], [X, Y, k], [X, Y, 2, C]); the
//! port stores one row-major grid per channel or gene.

use std::path::{Path, PathBuf};

use serde_json::Value;
use sim::{Border, Config, Rule, Sim};

struct Case {
    name: String,
    dir: PathBuf,
    m: Value,
    n: usize,
    c: usize,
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
        let get = |key: &str| m[key].as_u64().unwrap() as usize;
        let (n, c, k) = (get("size"), get("C"), get("k"));
        Self {
            name: name.into(),
            dir,
            m,
            n,
            c,
            k,
        }
    }

    fn raw(&self, name: &str) -> Vec<f32> {
        let bytes = std::fs::read(self.dir.join(format!("{name}.f32"))).unwrap();
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect()
    }

    /// A channel-last array with `planes` trailing values per cell, as
    /// plane-major grids.
    fn planes(&self, name: &str, planes: usize) -> Vec<f32> {
        let a = self.raw(name);
        let nn = self.n * self.n;
        assert_eq!(a.len(), nn * planes, "{name}");
        let mut out = vec![0f32; a.len()];
        for cell in 0..nn {
            for q in 0..planes {
                out[q * nn + cell] = a[cell * planes + q];
            }
        }
        out
    }

    fn embed(&self) -> bool {
        self.m["model"] == "params"
    }

    fn rule(&self) -> Rule {
        serde_json::from_value(self.m.clone()).unwrap()
    }

    fn config(&self) -> Config {
        let matrix: Vec<Vec<u32>> = serde_json::from_value(self.m["M"].clone()).unwrap();
        let base = if self.embed() {
            Config::multispecies(&matrix)
        } else {
            Config::vanilla(&matrix)
        };
        let f = |key: &str| self.m[key].as_f64().unwrap() as f32;
        Config {
            dt: f("dt"),
            sigma: f("sigma"),
            dd: self.m["dd"].as_i64().unwrap() as i32,
            border: serde_json::from_value(self.m["border"].clone()).unwrap(),
            theta_a: f("theta_A"),
            alpha_n: f("n"),
            ..base
        }
    }

    fn sim(&self) -> Sim {
        let mut s = Sim::headless(self.n as u32, None, self.rule(), self.config()).unwrap();
        assert_eq!(s.config().k(), self.k);
        s.set_mass(&self.planes("A0", self.c));
        if self.embed() {
            s.set_p(&self.planes("P0", self.k));
        }
        s
    }

    /// Steps whose reference state doesn't depend on JAX's mixing RNG.
    fn deterministic_steps(&self) -> Vec<u32> {
        let key = if self.embed() {
            "deterministic_steps"
        } else {
            "save_steps"
        };
        serde_json::from_value(self.m[key].clone()).unwrap()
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
    let theirs = c.raw("kernels"); // [X, Y, k], centred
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
    let (n, ch) = (c.n, c.c);
    let mut line = format!("{name} step 1:");

    if c.dir.join("step1_U_raw.f32").exists() {
        let (abs, rel) = err(&s.read_u_raw(), &c.planes("step1_U_raw", c.k));
        line.push_str(&format!(" U_raw {abs:.2e}/{rel:.2e}"));
        assert!(rel < 1e-4, "{name} U_raw rel {rel:e}");
    }
    let (abs_u, rel_u) = err(&s.read_u(), &c.planes("step1_U", ch));
    line.push_str(&format!(" U {abs_u:.2e}/{rel_u:.2e}"));

    // Reference flow F -> clipped displacement, as the transport pass sees it.
    let t = c.config();
    let ma = t.dd as f32 - t.sigma;
    let f = c.raw("step1_F"); // [X, Y, 2, C]
    let mut want_disp = vec![0f32; ch * n * n * 2];
    for cc in 0..ch {
        for i in 0..n {
            for j in 0..n {
                for q in 0..2 {
                    let mut d = (t.dt * f[((i * n + j) * 2 + q) * ch + cc]).clamp(-ma, ma);
                    if t.border == Border::Wall {
                        let pos = [i, j][q] as f32 + 0.5;
                        d = (pos + d).clamp(t.sigma, n as f32 - t.sigma) - pos;
                    }
                    want_disp[((cc * n + i) * n + j) * 2 + q] = d;
                }
            }
        }
    }
    let got_disp: Vec<f32> = s.read_disp().into_iter().flatten().collect();
    let (abs_d, rel_d) = err(&got_disp, &want_disp);
    let (abs_a, rel_a) = err(&s.read_mass(), &c.planes("A1", ch));
    println!("{line} disp {abs_d:.2e}/{rel_d:.2e} A1 {abs_a:.2e}/{rel_a:.2e} (max abs / rel)");
    assert!(rel_u < 1e-4, "{name} U rel {rel_u:e}");
    assert!(abs_d < 1e-3, "{name} disp abs {abs_d:e}");
    assert!(rel_a < 1e-4, "{name} A1 rel {rel_a:e}");
}

fn trajectory(name: &str) {
    let c = Case::load(name);
    let mut s = c.sim();
    let mut done = 0;
    for t in c.deterministic_steps() {
        s.step(t - done);
        done = t;
        let want = c.planes(&format!("A{t}"), c.c);
        let got = s.read_mass();
        let (abs, rel) = err(&got, &want);
        let want_mass = c.m["mass"][t.to_string()].as_f64().unwrap();
        let got_mass: f64 = got.iter().map(|&v| v as f64).sum();
        println!(
            "{} A{t}: max abs {abs:.2e}, rel {rel:.2e} (ref f64 vs f32 {:.1e}); mass ours {got_mass:.6} ref {want_mass:.6}",
            c.name,
            c.m["f64_divergence"][t.to_string()].as_f64().unwrap(),
        );
        // Float differences grow through the nonlinear dynamics, at a rate
        // that depends on the rule. The dump records how far the reference's
        // own float64 rerun drifts from its f32 run at each step; the port
        // must stay within a small multiple of that. Once the reference is
        // unpredictable from itself (the 3-channel rules by step 50), this
        // bound no longer constrains anything.
        let f64_div = c.m["f64_divergence"][t.to_string()].as_f64().unwrap();
        let bound = (5.0 * f64_div).max(1e-4);
        assert!(rel < bound, "{name} A{t}: rel {rel:e} >= {bound:e}");
    }
}

#[test]
fn step1_wall() {
    step1("wall_s1111");
}

#[test]
fn step1_torus() {
    step1("torus_s1111");
}

#[test]
fn trajectory_wall() {
    trajectory("wall_s1111");
}

#[test]
fn trajectory_torus() {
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

// Multi-channel vanilla: examples/example_fl.py's 3-channel wiring (k = 9,
// cross-channel kernels, theta_A = C).

#[test]
fn step1_c3() {
    step1("c3_wall_s1111");
}

#[test]
fn trajectory_c3() {
    trajectory("c3_wall_s1111");
}

// Parameter embedding (large-map wiring, k = 15, theta_A 2, sigma 0.6, torus).
// Block-grid P: step 1 checks P-weighted growth per cell. Constant P: mixing
// can only pick equal values, so the whole trajectory is deterministic.

#[test]
fn step1_params_blocks() {
    step1("params_blocks_s7");
}

#[test]
fn trajectory_params_const() {
    trajectory("params_const_s7");
}
