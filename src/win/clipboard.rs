//! Clipboard export.
//!
//! Formats placed, in order of preference for readers that enumerate:
//! 1. `PNG` (registered format): lossless, used by Office, Chromium-based apps
//!    (Teams, Slack, Discord desktop, browsers) when present.
//! 2. `CF_DIBV5`: 32bpp, BI_RGB, bottom-up. Alpha is 255 everywhere.
//! 3. `CF_DIB`: 24bpp bottom-up for older readers that mishandle 32bpp.
//!
//! All data is rendered immediately (no delayed rendering), so the image stays
//! available after the overlay closes and after MercIt exits.

use super::util::WideString;
use crate::image::Image;
use std::time::{Duration, Instant};
use windows::core::{Error, Result};
use windows::Win32::Foundation::GlobalFree;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BITMAPV5HEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5};

const LCS_SRGB: u32 = 0x7352_4742; // 'sRGB'
const LCS_GM_IMAGES: u32 = 4;

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Another process may hold the clipboard briefly; retry for up to ~250 ms
/// instead of failing or blocking indefinitely.
fn open(owner: HWND) -> Result<ClipboardGuard> {
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match unsafe { OpenClipboard(Some(owner)) } {
            Ok(()) => return Ok(ClipboardGuard),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn global_from(bytes_len: usize, fill: impl FnOnce(&mut [u8])) -> Result<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes_len)?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return Err(Error::from_win32());
        }
        fill(std::slice::from_raw_parts_mut(p, bytes_len));
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

fn set(format: u32, h: HGLOBAL) -> Result<()> {
    unsafe {
        match SetClipboardData(format, Some(HANDLE(h.0))) {
            Ok(_) => Ok(()), // ownership passed to the system
            Err(e) => {
                let _ = GlobalFree(Some(h));
                Err(e)
            }
        }
    }
}

fn as_bytes<T>(v: &T) -> &[u8] {
    // SAFETY: plain-old-data Win32 header structs.
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

pub fn set_image(owner: HWND, img: &Image, png: Option<&[u8]>) -> Result<()> {
    if img.width == 0 || img.height == 0 {
        return Err(Error::new(E_FAIL, "empty image"));
    }
    let (w, h) = (img.width as usize, img.height as usize);

    // Build all payloads before taking the clipboard to minimise lock time.
    let v5 = BITMAPV5HEADER {
        bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: w as i32,
        bV5Height: h as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_RGB,
        bV5SizeImage: (w * h * 4) as u32,
        bV5CSType: LCS_SRGB,
        bV5Intent: LCS_GM_IMAGES,
        ..Default::default()
    };
    let v5_hdr = as_bytes(&v5);
    let dibv5 = global_from(v5_hdr.len() + w * h * 4, |buf| {
        buf[..v5_hdr.len()].copy_from_slice(v5_hdr);
        let px = &mut buf[v5_hdr.len()..];
        for y in 0..h {
            let src = &img.data[(h - 1 - y) * w * 4..][..w * 4];
            px[y * w * 4..][..w * 4].copy_from_slice(src);
        }
    })?;

    let row24 = (w * 3 + 3) & !3;
    let ih = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 24,
        biCompression: BI_RGB.0,
        biSizeImage: (row24 * h) as u32,
        ..Default::default()
    };
    let ih_hdr = as_bytes(&ih);
    let dib = global_from(ih_hdr.len() + row24 * h, |buf| {
        buf[..ih_hdr.len()].copy_from_slice(ih_hdr);
        let px = &mut buf[ih_hdr.len()..];
        for y in 0..h {
            let src = &img.data[(h - 1 - y) * w * 4..][..w * 4];
            let dst = &mut px[y * row24..][..row24];
            for (d, s) in dst.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
                d.copy_from_slice(&s[..3]);
            }
        }
    });
    let dib = match dib {
        Ok(d) => d,
        Err(e) => {
            unsafe {
                let _ = GlobalFree(Some(dibv5));
            }
            return Err(e);
        }
    };
    let png_global = png.and_then(|b| global_from(b.len(), |buf| buf.copy_from_slice(b)).ok());

    let free_all = || unsafe {
        let _ = GlobalFree(Some(dibv5));
        let _ = GlobalFree(Some(dib));
        if let Some(p) = png_global {
            let _ = GlobalFree(Some(p));
        }
    };
    let _guard = match open(owner) {
        Ok(g) => g,
        Err(e) => {
            free_all();
            return Err(e);
        }
    };
    unsafe {
        if let Err(e) = EmptyClipboard() {
            free_all();
            return Err(e);
        }
    }
    if let Some(p) = png_global {
        let name = WideString::new("PNG");
        let fmt = unsafe { RegisterClipboardFormatW(name.pcwstr()) };
        if fmt != 0 {
            let _ = set(fmt, p);
        } else {
            unsafe {
                let _ = GlobalFree(Some(p));
            }
        }
    }
    let r1 = set(CF_DIBV5.0 as u32, dibv5);
    let r2 = set(CF_DIB.0 as u32, dib);
    r1.or(r2)
}
