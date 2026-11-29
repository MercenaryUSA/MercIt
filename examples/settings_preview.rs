//! Developer preview: opens the real settings window and saves each page as a
//! PNG via PrintWindow. `cargo run --release --example settings_preview -- <dir>`
use mercit::image::Image;
use mercit::settings::{ImageFormat, Settings};
use mercit::win::export::encode;
use mercit::win::gfx::Gfx;
use mercit::win::settings_ui::{HotkeyState, SettingsUi, CLASS};
use std::cell::RefCell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local!(static UI: RefCell<Option<SettingsUi>> = const { RefCell::new(None) });

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let ui = |f: &dyn Fn(&SettingsUi) -> Option<LRESULT>| {
        UI.with(|u| u.try_borrow().ok().and_then(|u| u.as_ref().and_then(f)))
    };
    let r = match m {
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => ui(&|u| {
            u.ctl_color(m, HDC(w.0 as _), HWND(l.0 as _))
                .map(|b| LRESULT(b.0 as isize))
        }),
        WM_ERASEBKGND => {
            mercit::win::settings_ui::erase_background(h, HDC(w.0 as _)).then_some(LRESULT(1))
        }
        WM_NOTIFY => ui(&|u| {
            let hdr = &*(l.0 as *const windows::Win32::UI::Controls::NMHDR);
            if hdr.code == windows::Win32::UI::Controls::NM_CUSTOMDRAW {
                u.custom_draw(&*(l.0 as *const windows::Win32::UI::Controls::NMCUSTOMDRAW))
            } else {
                None
            }
        }),
        _ => None,
    };
    if let Some(r) = r {
        return r;
    }
    DefWindowProcW(h, m, w, l)
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    // Optional second argument: light | dark | system (default system).
    let theme = match std::env::args().nth(2).as_deref() {
        Some("dark") => mercit::settings::Theme::Dark,
        Some("light") | Some("toggle") => mercit::settings::Theme::Light,
        _ => mercit::settings::Theme::System,
    };
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinst,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let s = Settings {
            hotkey_desktop: mercit::hotkey::HotkeySpec::parse("Ctrl+Shift+D").ok(),
            theme,
            ..Settings::default()
        };
        let ui = SettingsUi::create(
            hinst,
            &s,
            [
                HotkeyState::Active,
                HotkeyState::Active,
                HotkeyState::InUse,
                HotkeyState::Active,
            ],
        )
        .unwrap();
        let hwnd = ui.hwnd;
        UI.with(|u| *u.borrow_mut() = Some(ui));
        let gfx = Gfx::new().unwrap();
        // "toggle": start light, then switch to dark on the open window.
        let toggle = std::env::args().nth(2).as_deref() == Some("toggle");
        if toggle {
            UI.with(|u| u.borrow_mut().as_mut().unwrap().set_dark(true));
        }
        for page in 0..5 {
            UI.with(|u| u.borrow_mut().as_mut().unwrap().show_page(page));
            let mut msg = MSG::default();
            for _ in 0..50 {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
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
            let bmp =
                CreateDIBSection(Some(mdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(mdc, bmp.into());
            let _ = PrintWindow(hwnd, mdc, PRINT_WINDOW_FLAGS(2));
            let mut img = Image::new(w as u32, h as u32);
            std::ptr::copy_nonoverlapping(bits as *const u8, img.data.as_mut_ptr(), img.data.len());
            img.force_opaque();
            SelectObject(mdc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mdc);
            ReleaseDC(None, wdc);
            let path = format!(
                "{dir}/settings_{}{page}.png",
                if toggle {
                    "toggled"
                } else if theme == mercit::settings::Theme::Dark {
                    "dark"
                } else {
                    "light"
                }
            );
            std::fs::write(&path, encode(&gfx, &img, ImageFormat::Png, 100).unwrap()).unwrap();
            println!("wrote {path}");
        }
        // Functional checks: load -> read round-trips, validation catches errors.
        UI.with(|u| {
            let u = u.borrow();
            let ui = u.as_ref().unwrap();
            assert_eq!(
                ui.read(&s).map_err(|e| e.2),
                Ok(s.clone()),
                "form round-trip"
            );
            let region = windows::core::HSTRING::from("Ctrl+Shift+S");
            let _ = SetWindowTextW(ui.hotkey_edit(1), &region);
            let err = ui.read(&s).unwrap_err().2;
            assert!(err.contains("same shortcut"), "{err}");
            let _ = SetWindowTextW(
                ui.hotkey_edit(1),
                &windows::core::HSTRING::from("Ctrl+Banana"),
            );
            let err = ui.read(&s).unwrap_err().2;
            assert!(err.contains("unknown key"), "{err}");
            println!("form round-trip and validation OK");
        });
        UI.with(|u| *u.borrow_mut() = None);
        let _ = DestroyWindow(hwnd);
    }
}
