//! Real-desktop capture checks. They need an interactive Windows session with a
//! GPU, so they are ignored by default:
//!
//! ```text
//! cargo test --release --test capture_desktop -- --ignored --nocapture
//! ```
//!
//! Captures stay in memory; nothing is written to disk.
#![cfg(windows)]

use mercit::geometry::RectI;
use mercit::image::ImageView;
use mercit::win::capture::{capture_dxgi, capture_gdi, monitors};
use mercit::win::gfx::Gfx;
use mercit::win::gpu::Gpu;

fn setup() -> (Gfx, Gpu) {
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    let gfx = Gfx::new().unwrap();
    let gpu = Gpu::new(&gfx).unwrap();
    (gfx, gpu)
}

fn samples(r: RectI) -> impl Iterator<Item = (usize, usize)> {
    (r.top..r.bottom).step_by(4).flat_map(move |y| {
        (r.left..r.right)
            .step_by(4)
            .map(move |x| (x as usize, y as usize))
    })
}

/// Fraction of sampled pixels identical in both images.
fn matching(a: &ImageView, b: &ImageView, r: RectI) -> f64 {
    let (mut same, mut n) = (0u64, 0u64);
    for (x, y) in samples(r) {
        let i = y * a.stride + x * 4;
        same += (a.data[i..i + 3] == b.data[i..i + 3]) as u64;
        n += 1;
    }
    same as f64 / n as f64
}

fn mean_brightness(a: &ImageView, r: RectI) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for (x, y) in samples(r) {
        let i = y * a.stride + x * 4;
        sum += (a.data[i] as u64 + a.data[i + 1] as u64 + a.data[i + 2] as u64) / 3;
        n += 1;
    }
    sum as f64 / n as f64
}

/// Regression test for "Automatic capture turns all monitors black": the first
/// frame of a new DXGI duplication carries no desktop image and must never be
/// used. Also checks placement and rotation on monitors whose content is still.
#[test]
#[ignore = "needs an interactive desktop and GPU"]
fn dxgi_capture_matches_gdi_on_every_monitor() {
    let (_gfx, gpu) = setup();
    if !gpu.covers_all_outputs {
        eprintln!("monitors span several adapters; DXGI capture is not used here");
        return;
    }
    let mut compared = 0;
    for round in 0..3 {
        let g1 = capture_gdi().unwrap();
        let d = capture_dxgi(&gpu).unwrap();
        let g2 = capture_gdi().unwrap();
        assert_eq!(
            (g1.width, g1.height, g1.origin),
            (d.width, d.height, d.origin)
        );
        let (gv1, dv, gv2) = (g1.view(), d.view(), g2.view());
        for m in monitors(g1.origin) {
            let at = (m.rect.left, m.rect.top);
            // 1. Never black where the screen shows something.
            let (gb, db) = (mean_brightness(&gv1, m.rect), mean_brightness(&dv, m.rect));
            assert!(
                !(gb > 3.0 && db < 0.5),
                "round {round}: monitor at {at:?} captured black by DXGI (GDI brightness {gb:.1})"
            );
            // 2. Pixel-exact where content is not animating.
            let stable = matching(&gv1, &gv2, m.rect);
            if stable < 0.98 {
                eprintln!("round {round}: monitor at {at:?} is animating ({:.0}% stable), pixel check skipped", stable * 100.0);
                continue;
            }
            let matched = matching(&gv1, &dv, m.rect).max(matching(&gv2, &dv, m.rect));
            assert!(
                matched > 0.95,
                "round {round}: monitor at {at:?}: only {:.0}% of pixels match GDI (misplaced or mis-rotated?)",
                matched * 100.0
            );
            compared += 1;
        }
        gpu.trim();
    }
    assert!(
        compared > 0,
        "every monitor was animating; nothing could be compared"
    );
}
