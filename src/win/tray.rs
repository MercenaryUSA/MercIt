//! System tray icon. The icon is generated at runtime from a tiny vector
//! description so no image files ship with the executable.

use super::util::{copy_to_fixed, OwnedBitmap};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::LoadIconWithScaleDown;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON, WM_APP,
};

pub const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

#[derive(Clone, Copy)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Self {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let icon = app_icon(size)
            .or_else(|| make_icon(size as u32))
            .unwrap_or_default();
        let t = Tray { hwnd, icon };
        t.add();
        t
    }

    fn base(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    /// Add (or re-add after Explorer restarts) the icon.
    pub fn add(&self) {
        let mut d = self.base();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        copy_to_fixed(&mut d.szTip, "MercIt - Ctrl+Shift+S to capture");
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
            }
        }
    }

    pub fn set_tip(&self, tip: &str) {
        let mut d = self.base();
        d.uFlags = NIF_TIP;
        copy_to_fixed(&mut d.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn notify(&self, title: &str, text: &str, sev: Severity) {
        let mut d = self.base();
        d.uFlags = NIF_INFO;
        copy_to_fixed(&mut d.szInfoTitle, title);
        copy_to_fixed(&mut d.szInfo, text);
        d.dwInfoFlags = match sev {
            Severity::Info => NIIF_INFO,
            Severity::Warning => NIIF_WARNING,
            Severity::Error => NIIF_ERROR,
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn icon(&self) -> HICON {
        self.icon
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let d = self.base();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// `MAKEINTRESOURCE`: a resource ordinal passed where a name is expected.
fn make_int_resource(id: u16) -> PCWSTR {
    PCWSTR(id as usize as *const u16)
}

/// The icon embedded in the executable (resource id 1), at the best size for
/// `size` pixels. `None` when running without resources (tests, examples).
pub fn app_icon(size: i32) -> Option<HICON> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        LoadIconWithScaleDown(Some(hinst.into()), make_int_resource(1), size, size).ok()
    }
}

fn make_icon(size: u32) -> Option<HICON> {
    let pixels = crate::icon_art::icon_pixels(size);
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(None);
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, dc);
        let color = OwnedBitmap(color.ok()?);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        let mask = OwnedBitmap(CreateBitmap(size as i32, size as i32, 1, 1, None));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask.0,
            hbmColor: color.0,
        };
        CreateIconIndirect(&info).ok()
    }
}
