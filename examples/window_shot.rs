//! Developer helper: finds the running MercIt settings window, prints its size
//! and DPI, and saves a PrintWindow snapshot of just that window.
//! `cargo run --release --example window_shot -- out.png [size W H | move X Y]`
//! (physical pixels; `move` uses virtual-desktop coordinates)
use mercit::image::Image;
use mercit::settings::ImageFormat;
use mercit::win::export::encode;
use mercit::win::gfx::Gfx;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "settings_window.png".into());
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let hwnd = FindWindowW(w!("MercIt.Settings"), None).expect("settings window not open");
        let args: Vec<String> = std::env::args().collect();
        let num = |i: usize| args.get(i).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        match args.get(2).map(String::as_str) {
            Some("size") => {
                let _ = SetWindowPos(hwnd, None, 0, 0, num(3), num(4), SWP_NOMOVE | SWP_NOZORDER);
            }
            Some("move") => {
                let _ = SetWindowPos(hwnd, None, num(3), num(4), 0, 0, SWP_NOSIZE | SWP_NOZORDER);
            }
            Some("page") => {
                // Select a category the way a click would.
                let list = FindWindowExW(Some(hwnd), None, w!("LISTBOX"), None).unwrap();
                SendMessageW(list, LB_SETCURSEL, Some(WPARAM(num(3) as usize)), None);
                let wp = WPARAM((LBN_SELCHANGE as usize) << 16 | 100);
                SendMessageW(hwnd, WM_COMMAND, Some(wp), Some(LPARAM(list.0 as isize)));
            }
            _ => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (mut wr, mut cr) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(hwnd, &mut wr);
        let _ = GetClientRect(hwnd, &mut cr);
        let dpi = GetDpiForWindow(hwnd);
        println!(
            "window {}x{} px, client {}x{} px, dpi {dpi} -> client {:.0}x{:.0} at 96 dpi",
            wr.right - wr.left,
            wr.bottom - wr.top,
            cr.right,
            cr.bottom,
            cr.right as f32 * 96.0 / dpi as f32,
            cr.bottom as f32 * 96.0 / dpi as f32
        );
        let (w, h) = (wr.right - wr.left, wr.bottom - wr.top);
        let wdc = GetDC(None);
        let mdc = CreateCompatibleDC(Some(wdc));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(mdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(mdc, bmp.into());
        let _ = PrintWindow(hwnd, mdc, PRINT_WINDOW_FLAGS(2));
        let mut img = Image::new(w as u32, h as u32);
        std::ptr::copy_nonoverlapping(bits as *const u8, img.data.as_mut_ptr(), img.data.len());
        img.force_opaque();
        SelectObject(mdc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mdc);
        ReleaseDC(None, wdc);
        let gfx = Gfx::new().unwrap();
        std::fs::write(&out, encode(&gfx, &img, ImageFormat::Png, 100).unwrap()).unwrap();
        println!("wrote {out}");
    }
}
