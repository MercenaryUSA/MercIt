//! Developer probe: what does DXGI duplication return frame by frame on a
//! static desktop? Prints frame info and texture brightness; saves nothing.
use mercit::win::gfx::Gfx;
use mercit::win::gpu::Gpu;
use std::time::Instant;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::*;

unsafe fn brightness(gpu: &Gpu, res: &IDXGIResource) -> f64 {
    let tex: ID3D11Texture2D = res.cast().unwrap();
    let mut d = D3D11_TEXTURE2D_DESC::default();
    tex.GetDesc(&mut d);
    d.Usage = D3D11_USAGE_STAGING;
    d.BindFlags = 0;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    d.MiscFlags = 0;
    let mut st = None;
    gpu.device.CreateTexture2D(&d, None, Some(&mut st)).unwrap();
    let st = st.unwrap();
    gpu.context.CopyResource(&st, &tex);
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    gpu.context
        .Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))
        .unwrap();
    let (mut s, mut n) = (0u64, 0u64);
    for y in (0..d.Height as usize).step_by(13) {
        for x in (0..d.Width as usize).step_by(13) {
            let p = (m.pData as *const u8).add(y * m.RowPitch as usize + x * 4);
            s += (*p as u64 + *p.add(1) as u64 + *p.add(2) as u64) / 3;
            n += 1;
        }
    }
    gpu.context.Unmap(&st, 0);
    s as f64 / n as f64
}

fn main() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let gfx = Gfx::new().unwrap();
        let gpu = Gpu::new(&gfx).unwrap();
        for (oi, out) in gpu.outputs.iter().enumerate() {
            for attempt in 0..2 {
                let t = Instant::now();
                let dup = match out.output.cast::<IDXGIOutput5>() {
                    Ok(o5) => o5
                        .DuplicateOutput1(&gpu.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])
                        .unwrap(),
                    Err(_) => out.output.DuplicateOutput(&gpu.device).unwrap(),
                };
                let created = t.elapsed().as_secs_f64() * 1e3;
                print!("output {oi} try {attempt}: created {created:.1}ms;");
                for f in 0..4 {
                    let t = Instant::now();
                    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut res = None;
                    match dup.AcquireNextFrame(120, &mut info, &mut res) {
                        Ok(()) => {
                            let b = brightness(&gpu, res.as_ref().unwrap());
                            print!(
                                " f{f}: {:.1}ms present={} accum={} bright={:.1};",
                                t.elapsed().as_secs_f64() * 1e3,
                                info.LastPresentTime,
                                info.AccumulatedFrames,
                                b
                            );
                            let _ = dup.ReleaseFrame();
                        }
                        Err(e) => print!(
                            " f{f}: timeout {:.0}ms ({:?});",
                            t.elapsed().as_secs_f64() * 1e3,
                            e.code()
                        ),
                    }
                }
                println!();
            }
        }
    }
}
