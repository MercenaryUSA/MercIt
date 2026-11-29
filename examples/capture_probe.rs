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
