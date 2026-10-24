//! Round 0 checks: the loop's plumbing (brush, mass readout, render, hot reload).
//! Run on the software adapter with `WGPU_ADAPTER_NAME=llvmpipe cargo test`.

use sim::{Sim, default_shader_dir};

const N: u32 = 128;

fn sim() -> Sim {
    Sim::headless(N, N, None).expect("sim")
}

/// CPU twin of brush.wgsl on a blank grid.
fn brush_reference(cx: f32, cy: f32, r: f32, amount: f32) -> f64 {
    let mut total = 0.0f64;
    for y in 0..N {
        for x in 0..N {
            let mut dx = (x as f32 + 0.5 - cx).abs();
            let mut dy = (y as f32 + 0.5 - cy).abs();
            dx = dx.min(N as f32 - dx);
            dy = dy.min(N as f32 - dy);
            let q = (dx * dx + dy * dy) / (r * r);
            if q < 1.0 {
                total += (amount * (1.0 - q) * (1.0 - q)).max(0.0) as f64;
            }
        }
    }
    total
}

#[test]
fn brush_adds_expected_mass_and_wraps() {
    let mut s = sim();
    s.seed_blank();
    // Centered stroke, then one straddling the corner to exercise wraparound.
    s.brush(64.0, 64.0, 10.0, 1.0);
    s.brush(1.0, 1.0, 6.0, 0.5);
    let want = brush_reference(64.0, 64.0, 10.0, 1.0) + brush_reference(1.0, 1.0, 6.0, 0.5);
    let got = s.total_mass();
    assert!((got - want).abs() / want < 1e-5, "got {got}, want {want}");
}

#[test]
fn erase_clamps_at_zero() {
    let mut s = sim();
    s.seed_blank();
    s.brush(64.0, 64.0, 8.0, 0.2);
    s.brush(64.0, 64.0, 12.0, -5.0);
    let m = s.read_mass();
    assert!(m.iter().all(|&v| v >= 0.0));
    assert_eq!(s.total_mass(), 0.0);
}

#[test]
fn placeholder_step_conserves_mass() {
    let mut s = sim();
    s.seed_random_patch(7, 0.25);
    s.diffusion = 0.2;
    let m0 = s.total_mass();
    for _ in 0..20 {
        s.step(100);
    }
    let m1 = s.total_mass();
    let drift = (m1 - m0).abs() / m0;
    assert_eq!(s.steps, 2000);
    assert!(drift < 1e-5, "relative drift {drift:e} ({m0} -> {m1})");
    // It did actually move: the patch has spread outside its square.
    assert!(s.read_mass()[0] > 0.0);
}

#[test]
fn render_writes_colormap() {
    let mut s = sim();
    s.seed_blank();
    s.brush(64.0, 64.0, 20.0, 2.0);
    s.render();
    let px = s.read_rgba();
    let at = |x: u32, y: u32| &px[((y * N + x) * 4) as usize..][..4];
    // Empty cell is viridis(0) (dark purple); saturated center is viridis(1) (yellow).
    assert_eq!(at(0, 0)[3], 255);
    assert!(at(0, 0)[2] > at(0, 0)[1], "background {:?}", at(0, 0));
    assert!(
        at(64, 64)[0] > 200 && at(64, 64)[1] > 200,
        "center {:?}",
        at(64, 64)
    );
}

#[test]
fn hot_reload_keeps_old_pipelines_on_error() {
    let dir = tempfile::tempdir().unwrap();
    for name in sim::SHADER_NAMES {
        let src = default_shader_dir().join(format!("{name}.wgsl"));
        std::fs::copy(src, dir.path().join(format!("{name}.wgsl"))).unwrap();
    }
    let mut s = Sim::headless(N, N, Some(dir.path().to_owned())).unwrap();
    s.seed_blank();
    s.brush(64.0, 64.0, 10.0, 1.0);
    s.render();
    let before = s.read_rgba();

    let render = dir.path().join("render.wgsl");
    let good = std::fs::read_to_string(&render).unwrap();
    std::fs::write(&render, good.replace("textureStore(", "textureStoreTypo(")).unwrap();
    let err = s.reload_shaders().unwrap_err();
    assert!(err.contains("render.wgsl"), "{err}");
    // Old pipelines still work and render the same image.
    s.render();
    assert!(s.read_rgba() == before);
    s.step(10);

    // A valid edit takes effect: force every pixel to pure red.
    std::fs::write(
        &render,
        good.replace("vec4f(c, 1.0)", "vec4f(1.0, 0.0, 0.0, 1.0)"),
    )
    .unwrap();
    s.reload_shaders().unwrap();
    s.render();
    assert_eq!(&s.read_rgba()[..4], &[255, 0, 0, 255]);
}
