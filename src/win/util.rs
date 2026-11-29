//! Small RAII wrappers and helpers around raw Win32 handles.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, ReleaseDC, HBITMAP, HDC};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;

/// Null-terminated UTF-16 string.
pub struct WideString(Vec<u16>);

impl WideString {
    pub fn new(s: &str) -> Self {
        Self(s.encode_utf16().chain(std::iter::once(0)).collect())
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
    /// Without the terminator.
    pub fn as_slice(&self) -> &[u16] {
        &self.0[..self.0.len() - 1]
    }
}

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Copy a `&str` into a fixed UTF-16 buffer (truncating), e.g. NOTIFYICONDATA.
pub fn copy_to_fixed(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16()) {
        *d = c;
        n += 1;
    }
    if n >= dst.len() {
        n = dst.len() - 1;
    }
    dst[n] = 0;
}

pub fn debug_log(msg: &str) {
    let w = WideString::new(&format!("[MercIt] {msg}\n"));
    unsafe { OutputDebugStringW(w.pcwstr()) };
}

/// A screen DC from `GetDC(NULL)`.
pub struct ScreenDc(pub HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// A memory DC from `CreateCompatibleDC`.
pub struct MemDc(pub HDC);
impl Drop for MemDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

pub struct OwnedBitmap(pub HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

pub struct OwnedHandle(pub HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

pub fn loword(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}

/// Signed client coordinates from a mouse-message LPARAM.
pub fn lparam_point(lp: isize) -> (i32, i32) {
    let x = (lp & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

pub fn is_window(h: HWND) -> bool {
    !h.0.is_null()
        && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(h)).as_bool() }
}
