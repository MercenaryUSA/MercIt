//! Desktop capture backends.
//!
//! * **DXGI Desktop Duplication** (default): per capture, one duplication
//!   object per output is created (1-5 ms each on a persistent device), the
//!   first frame is acquired and each output is composited *on the GPU*, with
//!   rotation, into a single desktop-sized Direct2D bitmap. That bitmap is
//!   drawn by the overlay directly, so activation never copies the desktop
//!   through the CPU. CPU pixels are read back lazily, only when blur,
//!   pixelation or export first needs them.
//! * **GDI `BitBlt`** (fallback): one synchronous blit per monitor into a DIB
//!   section. Works everywhere (Remote Desktop, outputs on several adapters,
//!   duplication denied), but costs ~140-165 ms for the 25 MP test desktop.
//!
//! Measured numbers and the trade-offs are documented in ARCHITECTURE.md.

use super::gpu::{props1, Gpu};
use super::util::{MemDc, OwnedBitmap, ScreenDc};
use crate::geometry::RectI;
use crate::image::ImageView;
use crate::session::Monitor;
use std::cell::OnceCell;
use std::time::{Duration, Instant};
use windows::core::{Error, Interface, Result, BOOL};
use windows::Win32::Foundation::{E_FAIL, LPARAM, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, EnumDisplayMonitors, GdiFlush, GetDC,
    GetMonitorInfoW, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFO, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows_numerics::Matrix3x2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Dxgi,
    Gdi,
}

enum Source {
    /// GPU desktop bitmap; CPU pixels are read back on demand.
    Gpu { dc: ID2D1DeviceContext },
    /// DIB section filled by GDI.
    Dib {
        bits: *const u8,
        _bitmap: OwnedBitmap,
    },
}

pub struct Capture {
    /// Virtual-desktop coordinates of the image's top-left pixel.
    pub origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    pub backend: Backend,
    /// GPU copy used by the overlay (always present for DXGI; created on
    /// first use for GDI captures).
    gpu_bitmap: OnceCell<Option<ID2D1Bitmap1>>,
    cpu: OnceCell<Vec<u8>>,
    source: Source,
}

impl Capture {
    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.width as i32, self.height as i32)
    }

    /// Convert virtual-desktop coordinates to image space.
    pub fn to_image(&self, r: RECT) -> RectI {
        RectI::new(r.left, r.top, r.right, r.bottom).offset(-self.origin.0, -self.origin.1)
    }

    fn stride(&self) -> usize {
        self.width as usize * 4
    }

    /// CPU pixels (top-down BGRA). For DXGI captures the first call reads the
    /// desktop bitmap back from the GPU. If the readback fails, a black image
    /// is returned so effects degrade visibly rather than leaking content.
    pub fn view(&self) -> ImageView<'_> {
        let data: &[u8] = match &self.source {
            Source::Dib { bits, .. } => {
                // SAFETY: `bits` points to the top-down 32bpp DIB section owned
                // by `_bitmap` (width*height pixels) for the lifetime of `self`;
                // GdiFlush() ran after the blit.
                unsafe { std::slice::from_raw_parts(*bits, self.stride() * self.height as usize) }
            }
            Source::Gpu { dc } => self.cpu.get_or_init(|| {
                let bmp = self.gpu_bitmap.get().and_then(|b| b.clone());
                readback(dc, bmp.as_ref(), self.width, self.height)
                    .unwrap_or_else(|_| vec![0; self.stride() * self.height as usize])
            }),
        };
        ImageView {
            width: self.width,
            height: self.height,
            stride: self.stride(),
            data,
        }
    }

    /// The desktop as a bitmap on the GPU device's context.
    pub fn gpu_bitmap(&self, gpu: &Gpu) -> Result<ID2D1Bitmap1> {
        if let Some(Some(b)) = self.gpu_bitmap.get() {
            return Ok(b.clone());
        }
        let v = self.view();
        let b = unsafe {
            gpu.dc.CreateBitmap(
                D2D_SIZE_U {
                    width: self.width,
                    height: self.height,
                },
                Some(v.data.as_ptr() as *const _),
                v.stride as u32,
                &props1(D2D1_BITMAP_OPTIONS_NONE),
            )?
        };
        let _ = self.gpu_bitmap.set(Some(b.clone()));
        Ok(b)
    }
}

impl super::gfx::PixelSource for Capture {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn pixels(&self) -> ImageView<'_> {
        self.view()
    }
}

fn readback(
    dc: &ID2D1DeviceContext,
    src: Option<&ID2D1Bitmap1>,
    w: u32,
    h: u32,
) -> Result<Vec<u8>> {
    let src = src.ok_or_else(|| Error::new(E_FAIL, "no GPU bitmap"))?;
    unsafe {
        let staging = dc.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            None,
            0,
            &props1(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
        )?;
        staging.CopyFromBitmap(None, src, None)?;
        let map = staging.Map(D2D1_MAP_OPTIONS_READ)?;
        let row = w as usize * 4;
        let mut out = vec![0u8; row * h as usize];
        for y in 0..h as usize {
            std::ptr::copy_nonoverlapping(
                map.bits.add(y * map.pitch as usize),
                out.as_mut_ptr().add(y * row),
                row,
            );
        }
        staging.Unmap()?;
        Ok(out)
    }
}

pub fn virtual_desktop_rect() -> RECT {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        RECT {
            left: x,
            top: y,
            right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

/// Capture with DXGI Desktop Duplication, composited on the GPU.
pub fn capture_dxgi(gpu: &Gpu) -> Result<Capture> {
    if !gpu.covers_all_outputs {
        return Err(Error::new(E_FAIL, "monitors span several adapters"));
    }
    let vr = virtual_desktop_rect();
    let (w, h) = ((vr.right - vr.left) as u32, (vr.bottom - vr.top) as u32);
    unsafe {
        let dc = &gpu.dc;
        let desktop = dc.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            None,
            0,
            &props1(D2D1_BITMAP_OPTIONS_TARGET),
        )?;
        dc.SetTarget(&desktop);
        dc.BeginDraw();
        dc.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }));
        // Create every duplication first: DWM then prepares each output's
        // initial full frame in parallel while we wait for the first one.
        let mut result = Ok(());
        let mut dups = Vec::with_capacity(gpu.outputs.len());
        for out in &gpu.outputs {
            match duplicate(gpu, out) {
                Ok(d) => dups.push(d),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        let deadline = Instant::now() + FRAME_DEADLINE;
        if result.is_ok() {
            for (out, dup) in gpu.outputs.iter().zip(&dups) {
                if let Err(e) = composite_output(gpu, out, dup, vr, deadline) {
                    result = Err(e);
                    break;
                }
            }
        }
        dc.SetTransform(&identity());
        let end = dc.EndDraw(None, None);
        dc.SetTarget(None::<&ID2D1Image>);
        result?;
        end?;
        let cell = OnceCell::new();
        let _ = cell.set(Some(desktop));
        Ok(Capture {
            origin: (vr.left, vr.top),
            width: w,
            height: h,
            backend: Backend::Dxgi,
            gpu_bitmap: cell,
            cpu: OnceCell::new(),
            source: Source::Gpu { dc: dc.clone() },
        })
    }
}

fn identity() -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    }
}

/// Acquire one output's current frame and draw it, rotated into desktop
/// orientation, at its place in the desktop bitmap.
/// Upper bound for receiving every output's first real frame. Measured: 1-4 ms
/// per output after creation. On timeout the caller falls back to GDI.
const FRAME_DEADLINE: Duration = Duration::from_millis(300);

unsafe fn duplicate(gpu: &Gpu, out: &OutputInfo) -> Result<IDXGIOutputDuplication> {
    match out.output.cast::<IDXGIOutput5>() {
        // Requesting 8-bit BGRA makes DXGI convert HDR (FP16) desktops to SDR.
        Ok(o5) => o5.DuplicateOutput1(&gpu.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]),
        Err(_) => out.output.DuplicateOutput(&gpu.device),
    }
}

/// Acquire the first frame that actually carries a desktop image.
///
/// The first frame delivered after creating a duplication is typically empty
/// (`LastPresentTime == 0`, an all-black texture); the full desktop image
/// arrives as the next frame a few milliseconds later, even when the screen is
/// static. Frames without a desktop update are released and skipped.
unsafe fn acquire_desktop_frame(
    dup: &IDXGIOutputDuplication,
    deadline: Instant,
) -> Result<IDXGIResource> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::new(
                DXGI_ERROR_WAIT_TIMEOUT,
                "no desktop image from DXGI duplication",
            ));
        }
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        dup.AcquireNextFrame(left.as_millis().max(1) as u32, &mut info, &mut res)?;
        match res {
            Some(r) if info.LastPresentTime != 0 => return Ok(r),
            _ => {
                let _ = dup.ReleaseFrame();
            }
        }
    }
}

unsafe fn composite_output(
    gpu: &Gpu,
    out: &OutputInfo,
    dup: &IDXGIOutputDuplication,
    vr: RECT,
    deadline: Instant,
) -> Result<()> {
    let desc = dup.GetDesc();
    let res = acquire_desktop_frame(dup, deadline)?;
    let r = (|| -> Result<()> {
        let surface: IDXGISurface = res.cast()?;
        let bmp = gpu
            .dc
            .CreateBitmapFromDxgiSurface(&surface, Some(&props1(D2D1_BITMAP_OPTIONS_NONE)))?;
        let size = bmp.GetPixelSize();
        let (tw, th) = (size.width as f32, size.height as f32);
        let (ox, oy) = (
            (out.rect.left - vr.left) as f32,
            (out.rect.top - vr.top) as f32,
        );
        gpu.dc
            .SetTransform(&rotation_transform(desc.Rotation, tw, th, ox, oy));
        gpu.dc.DrawBitmap(
            &bmp,
            None,
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
        // The frame must be consumed before it is released.
        gpu.dc.Flush(None, None)?;
        Ok(())
    })();
    let _ = dup.ReleaseFrame();
    r
}

use super::gpu::OutputInfo;

/// Map an unrotated duplication texture (tw x th) into desktop space at (ox, oy).
pub fn rotation_transform(
    rot: DXGI_MODE_ROTATION,
    tw: f32,
    th: f32,
    ox: f32,
    oy: f32,
) -> Matrix3x2 {
    // D2D: x' = x*M11 + y*M21 + M31 ; y' = x*M12 + y*M22 + M32
    match rot {
        DXGI_MODE_ROTATION_ROTATE90 => Matrix3x2 {
            M11: 0.0,
            M12: 1.0,
            M21: -1.0,
            M22: 0.0,
            M31: ox + th,
            M32: oy,
        },
        DXGI_MODE_ROTATION_ROTATE180 => Matrix3x2 {
            M11: -1.0,
            M12: 0.0,
            M21: 0.0,
            M22: -1.0,
            M31: ox + tw,
            M32: oy + th,
        },
        DXGI_MODE_ROTATION_ROTATE270 => Matrix3x2 {
            M11: 0.0,
            M12: -1.0,
            M21: 1.0,
            M22: 0.0,
            M31: ox,
            M32: oy + tw,
        },
        _ => Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: ox,
            M32: oy,
        },
    }
}

/// Capture the virtual desktop with GDI, one blit per monitor so the unused
/// parts of the bounding box are never read back.
pub fn capture_gdi() -> Result<Capture> {
    let vr = virtual_desktop_rect();
    let (w, h) = (vr.right - vr.left, vr.bottom - vr.top);
    if w <= 0 || h <= 0 {
        return Err(Error::new(E_FAIL, "virtual desktop has no area"));
    }
    unsafe {
        let screen = ScreenDc(GetDC(None));
        if screen.0.is_invalid() {
            return Err(Error::from_win32());
        }
        let mem = MemDc(CreateCompatibleDC(Some(screen.0)));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = OwnedBitmap(CreateDIBSection(
            Some(mem.0),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        if bits.is_null() {
            return Err(Error::new(E_FAIL, "CreateDIBSection returned no bits"));
        }
        let old = SelectObject(mem.0, bitmap.0.into());
        let mut result = Ok(());
        for m in monitor_rects() {
            let r = BitBlt(
                mem.0,
                m.left - vr.left,
                m.top - vr.top,
                m.right - m.left,
                m.bottom - m.top,
                Some(screen.0),
                m.left,
                m.top,
                SRCCOPY | CAPTUREBLT,
            );
            if r.is_err() {
                result = r;
            }
        }
        SelectObject(mem.0, old);
        let _ = GdiFlush();
        result?;
        Ok(Capture {
            origin: (vr.left, vr.top),
            width: w as u32,
            height: h as u32,
            backend: Backend::Gdi,
            gpu_bitmap: OnceCell::new(),
            cpu: OnceCell::new(),
            source: Source::Dib {
                bits: bits as *const u8,
                _bitmap: bitmap,
            },
        })
    }
}

fn monitor_rects() -> Vec<RECT> {
    raw_monitors().into_iter().map(|(r, _)| r).collect()
}

fn raw_monitors() -> Vec<(RECT, u32)> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<(RECT, u32)>);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let (mut dx, mut dy) = (96u32, 96u32);
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
                dx = 96;
            }
            list.push((mi.rcMonitor, dx));
        }
        true.into()
    }
    let mut raw: Vec<(RECT, u32)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut raw as *mut _ as isize));
    }
    raw
}

/// Enumerate monitors in image space (relative to `origin`).
pub fn monitors(origin: (i32, i32)) -> Vec<Monitor> {
    raw_monitors()
        .into_iter()
        .map(|(r, dpi)| Monitor {
            rect: RectI::new(r.left, r.top, r.right, r.bottom).offset(-origin.0, -origin.1),
            dpi,
        })
        .collect()
}
