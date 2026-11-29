//! Developer probe: compares capture backends on this machine.
//! `cargo run --release --example capture_probe`
//! Captures stay in memory and are discarded; nothing is written to disk.

use mercit::win::capture::{capture_dxgi, capture_gdi};
use mercit::win::diagnostics::memory;
use mercit::win::gfx::Gfx;
use mercit::win::gpu::Gpu;
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn main() {
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    println!("baseline: {}", memory().summary());
    let gfx = Gfx::new().unwrap();
    let t = Instant::now();
    let gpu = Gpu::new(&gfx).unwrap();
    println!(
        "device: {:.1}ms, {} outputs, covers all: {} -> {}",
        ms(t),
        gpu.outputs.len(),
        gpu.covers_all_outputs,
        memory().summary()
    );
    for i in 0..5 {
        let t = Instant::now();
        let c = capture_gdi().unwrap();
        let cap = ms(t);
        println!("gdi  {i}: {}x{} capture {cap:.1}ms", c.width, c.height);
    }
    for i in 0..5 {
        let t = Instant::now();
        match capture_dxgi(&gpu) {
            Ok(c) => {
                let cap = ms(t);
                let t = Instant::now();
                let _ = c.view();
                println!(
                    "dxgi {i}: {}x{} capture {cap:.1}ms, lazy CPU readback {:.1}ms",
                    c.width,
                    c.height,
                    ms(t)
                );
            }
            Err(e) => println!("dxgi {i}: failed: {e}"),
        }
        gpu.trim();
    }
    println!("after trim: {}", memory().summary());

    // Correctness: DXGI (GPU-composited, rotated) must match GDI per monitor.
    let g = capture_gdi().unwrap();
    let d = capture_dxgi(&gpu).unwrap();
    println!(
        "overlay draw path: GDI capture brightness {:.1}, DXGI capture brightness {:.1}",
        drawn_brightness(&gpu, &g),
        drawn_brightness(&gpu, &d)
    );
    {
        // Self-consistency: is anything on screen changing between captures?
        let g2 = capture_gdi().unwrap();
        let d2 = capture_dxgi(&gpu).unwrap();
        let changed = |a: &mercit::image::ImageView,
                       b: &mercit::image::ImageView,
                       r: mercit::geometry::RectI| {
            let (mut diff, mut n) = (0u64, 0u64);
            for y in (r.top..r.bottom).step_by(3) {
                for x in (r.left..r.right).step_by(3) {
                    let i = y as usize * a.stride + x as usize * 4;
                    if a.data[i..i + 3] != b.data[i..i + 3] {
                        diff += 1;
                    }
                    n += 1;
                }
            }
            diff as f64 * 100.0 / n as f64
        };
        for m in mercit::win::capture::monitors(g.origin) {
            println!(
                "monitor {:?}: GDI vs GDI {:.1}% changed, DXGI vs DXGI {:.1}% changed",
                (m.rect.left, m.rect.top),
                changed(&g.view(), &g2.view(), m.rect),
                changed(&d.view(), &d2.view(), m.rect)
            );
        }
    }
    let (gv, dv) = (g.view(), d.view());
    for m in mercit::win::capture::monitors(g.origin) {
        let r = m.rect;
        let mut sum = 0u64;
        let mut n = 0u64;
        for y in (r.top..r.bottom).step_by(3) {
            for x in (r.left..r.right).step_by(3) {
                let i = y as usize * gv.stride + x as usize * 4;
                for c in 0..3 {
                    sum += (gv.data[i + c] as i32 - dv.data[i + c] as i32).unsigned_abs() as u64;
                }
                n += 3;
            }
        }
        let mae = sum as f64 / n as f64;
        let mut hist = [0u64; 5]; // max channel diff: 0, 1-2, 3-4, 5-16, >16
        let mut px = 0u64;
        for y in (r.top..r.bottom).step_by(3) {
            for x in (r.left..r.right).step_by(3) {
                let i = y as usize * gv.stride + x as usize * 4;
                let d = (0..3)
                    .map(|c| (gv.data[i + c] as i32 - dv.data[i + c] as i32).unsigned_abs())
                    .max()
                    .unwrap();
                hist[match d {
                    0 => 0,
                    1..=2 => 1,
                    3..=4 => 2,
                    5..=16 => 3,
                    _ => 4,
                }] += 1;
                px += 1;
            }
        }
        let pct: Vec<String> = hist
            .iter()
            .map(|h| format!("{:.1}%", *h as f64 * 100.0 / px as f64))
            .collect();
        println!(
            "  diff histogram [0, 1-2, 3-4, 5-16, >16]: {}",
            pct.join(" ")
        );
        println!(
            "monitor {:?} ({}x{}, {} dpi): mean abs diff GDI vs DXGI = {:.2} {}",
            (r.left, r.top),
            r.width(),
            r.height(),
            m.dpi,
            mae,
            if mae < 3.0 { "OK" } else { "MISMATCH" }
        );
    }
}

/// Replicates the overlay's draw of the capture bitmap into an offscreen target
/// on the shared device context and returns the mean brightness of the result.
pub fn drawn_brightness(gpu: &Gpu, c: &mercit::win::capture::Capture) -> f64 {
    use mercit::win::gfx::Surface;
    use mercit::win::gpu::props1;
    use windows::core::Interface;
    use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
    use windows::Win32::Graphics::Direct2D::*;
    unsafe {
        let size = D2D_SIZE_U {
            width: c.width,
            height: c.height,
        };
        let target = gpu
            .dc
            .CreateBitmap(size, None, 0, &props1(D2D1_BITMAP_OPTIONS_TARGET))
            .unwrap();
        let base = c.gpu_bitmap(gpu).unwrap();
        gpu.dc.SetTarget(&target);
        let s = Surface::new(gpu.dc.cast().unwrap()).unwrap();
        s.begin();
        s.rt.DrawBitmap(
            &base,
            None,
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
        s.end().unwrap();
        gpu.dc.SetTarget(None::<&ID2D1Image>);
        let cpu = gpu
            .dc
            .CreateBitmap(
                size,
                None,
                0,
                &props1(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
            )
            .unwrap();
        cpu.CopyFromBitmap(None, &target, None).unwrap();
        let m = cpu.Map(D2D1_MAP_OPTIONS_READ).unwrap();
        let mut sum = 0u64;
        let mut n = 0u64;
        for y in (0..c.height as usize).step_by(17) {
            for x in (0..c.width as usize).step_by(17) {
                let p = m.bits.add(y * m.pitch as usize + x * 4);
                sum += (*p as u64 + *p.add(1) as u64 + *p.add(2) as u64) / 3;
                n += 1;
            }
        }
        cpu.Unmap().unwrap();
        sum as f64 / n as f64
    }
}
