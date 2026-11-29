//! Native settings window: standard Win32 controls (common controls v6 via the
//! embedded manifest), a category list on the left, per-monitor DPI scaling,
//! Tab/Enter/Esc keyboard navigation (IsDialogMessage in the message loop).
//!
//! The window only edits a copy of the settings. "OK"/"Apply" validate the
//! whole form, then hand a new `Settings` to the app, which saves and applies
//! it. Global-shortcut conflicts are shown inline next to each shortcut.

use super::util::WideString;
use crate::annotation::{Color, Tool};
use crate::filename::{format_pattern, Timestamp};
use crate::hotkey::HotkeySpec;
use crate::settings::{CaptureAction, CaptureBackend, ImageFormat, Settings, Theme};
use std::cell::Cell;
use std::collections::HashMap;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, SystemParametersInfoForDpi,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("MercIt.Settings");

thread_local! {
    /// The open settings window (for IsDialogMessage in the message loop).
    pub static SETTINGS_HWND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Window background brush. Kept outside the app state so WM_ERASEBKGND
    /// can always be answered, even when it arrives synchronously while the
    /// app state is borrowed (hiding controls on a page switch does that).
    static BG_BRUSH: Cell<HBRUSH> = const { Cell::new(HBRUSH(std::ptr::null_mut())) };
    /// Field brush and colours, for the same reason (dark mode only).
    static FALLBACK: Cell<Option<(bool, HBRUSH, COLORREF, COLORREF)>> = const { Cell::new(None) };
}

/// WM_CTLCOLOR* answer used when the app state is busy (re-entrant paint, e.g.
/// during creation or a theme switch): window/field colours without the
/// per-control details (swatches, error text), which the next paint restores.
pub fn fallback_ctl_color(msg: u32, hdc: HDC) -> Option<HBRUSH> {
    let bg = BG_BRUSH.with(|b| b.get());
    let (dark, field, text, field_color) = FALLBACK.with(|f| f.get())?;
    if bg.is_invalid() {
        return None;
    }
    unsafe {
        match msg {
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                if !dark {
                    return None;
                }
                SetTextColor(hdc, text);
                SetBkColor(hdc, field_color);
                Some(field)
            }
            _ => {
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, text);
                Some(bg)
            }
        }
    }
}

/// Erase the settings window background. Returns false if no brush is set.
pub fn erase_background(hwnd: HWND, hdc: HDC) -> bool {
    let brush = BG_BRUSH.with(|b| b.get());
    if brush.is_invalid() {
        return false;
    }
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        FillRect(hdc, &r, brush);
    }
    true
}

pub const ID_NAV: i32 = 100;
pub const ID_APPLY: i32 = 101;
pub const ID_COLOR0: i32 = 110; // ..=112
pub const ID_BROWSE: i32 = 120;
pub const ID_OPEN_FOLDER: i32 = 121;
pub const ID_PATTERN: i32 = 122;
pub const ID_RESET_KEYS: i32 = 130;
pub const ID_RESET_ALL: i32 = 131;
pub const ID_OPEN_LOG: i32 = 132;
pub const ID_EDIT_FILE: i32 = 133;
pub const ID_RELOAD_FILE: i32 = 134;

const PAGES: [&str; 5] = ["General", "Shortcuts", "Annotation", "Output", "Advanced"];
const P_GENERAL: usize = 0;
const P_KEYS: usize = 1;
const P_ANNOT: usize = 2;
const P_OUTPUT: usize = 3;
const P_ADV: usize = 4;

/// Base layout at 96 dpi, scaled to the window's DPI.
const W: i32 = 660;
const H: i32 = 500;
const X0: i32 = 184;
const FIELD_X: i32 = X0 + 170;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HotkeyState {
    Disabled,
    Active,
    InUse,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Static,
    Button,
    Check,
    Edit,
    Combo,
    List,
    UpDown,
}

/// How a control follows the window when it is resized beyond the base
/// layout.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Fixed,
    /// Grows with the width (full-width text, path fields).
    StretchX,
    /// Grows with the height (category list).
    StretchY,
    /// Stays at the right edge.
    MoveX,
    /// Stays in the bottom-right corner (OK / Cancel / Apply).
    MoveXY,
}

struct Ctl {
    hwnd: HWND,
    page: Option<usize>,
    rect: (i32, i32, i32, i32),
    updown_for: Option<HWND>,
    kind: Kind,
    anchor: Anchor,
}

/// Window style: resizable (thick frame, maximise) dialog-like window.
const WINDOW_STYLE_SETTINGS: WINDOW_STYLE = WINDOW_STYLE(
    WS_OVERLAPPED.0
        | WS_CAPTION.0
        | WS_SYSMENU.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0
        | WS_THICKFRAME.0
        | WS_CLIPCHILDREN.0,
);

/// Smallest window size: the base layout at the window's DPI.
pub fn min_track_size(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: sc(W, dpi),
            bottom: sc(H, dpi),
        };
        let _ = windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(
            &mut r,
            WINDOW_STYLE_SETTINGS,
            false,
            WS_EX_CONTROLPARENT,
            dpi,
        );
        (r.right - r.left, r.bottom - r.top)
    }
}

/// Window colours for the current mode.
#[derive(Clone, Copy)]
struct Colors {
    bg: COLORREF,
    text: COLORREF,
    field: COLORREF,
    disabled: COLORREF,
    error: COLORREF,
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// Matches the Windows 11 dark palette used by Settings and File Explorer.
const DARK: Colors = Colors {
    bg: rgb(0x20, 0x20, 0x20),
    text: rgb(0xF2, 0xF2, 0xF2),
    field: rgb(0x2D, 0x2D, 0x2D),
    disabled: rgb(0x80, 0x80, 0x80),
    error: rgb(0xFF, 0x99, 0xA4),
};

fn light_colors() -> Colors {
    unsafe {
        Colors {
            bg: COLORREF(GetSysColor(COLOR_WINDOW)),
            text: COLORREF(GetSysColor(COLOR_WINDOWTEXT)),
            field: COLORREF(GetSysColor(COLOR_WINDOW)),
            disabled: COLORREF(GetSysColor(COLOR_GRAYTEXT)),
            error: rgb(0xC4, 0x20, 0x00),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Num {
    Stroke,
    HighlighterWidth,
    Blur,
    Pixel,
    Text,
    Jpeg,
}

pub struct SettingsUi {
    pub hwnd: HWND,
    ctls: Vec<Ctl>,
    dpi: u32,
    font: HFONT,
    title_font: HFONT,
    icons: Vec<HICON>,
    page: usize,
    dark: bool,
    colors_now: Colors,
    bg_brush: HBRUSH,
    field_brush: HBRUSH,
    // General
    startup: HWND,
    notify: HWND,
    sound: HWND,
    toolbar: HWND,
    remember_tool: HWND,
    theme: HWND,
    default_tool: HWND,
    tray_click: HWND,
    // Shortcuts
    hk_edit: [HWND; 4],
    hk_status: [HWND; 4],
    hk_error: [bool; 4],
    tool_keys: Vec<(Tool, HWND)>,
    // Annotation
    colors: [Color; 3],
    swatches: [HWND; 3],
    brushes: [HBRUSH; 3],
    nums: HashMap<Num, HWND>,
    remember_prefs: HWND,
    // Output
    format: HWND,
    save_dir: HWND,
    pattern: HWND,
    preview: HWND,
    auto_save: HWND,
    copy_after: HWND,
    clip_png: HWND,
    // Advanced
    backend: HWND,
    keep_gpu: HWND,
    diagnostics: HWND,
    pub perf: HWND,
}

fn sc(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

fn tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Select => "Select",
        Tool::Pen => "Pen",
        Tool::Line => "Line",
        Tool::Arrow => "Arrow",
        Tool::Rect => "Rectangle",
        Tool::Ellipse => "Ellipse",
        Tool::Text => "Text",
        Tool::Highlighter => "Highlighter",
        Tool::Blur => "Blur",
        Tool::Pixelate => "Pixelate",
        Tool::Redact => "Redact",
    }
}

fn fonts(dpi: u32) -> (HFONT, HFONT) {
    unsafe {
        let mut ncm = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let _ = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            ncm.cbSize,
            Some(&mut ncm as *mut _ as *mut _),
            0,
            dpi,
        );
        let base = ncm.lfMessageFont;
        let font = CreateFontIndirectW(&base);
        let mut t = base;
        t.lfHeight = (base.lfHeight as f32 * 1.6) as i32;
        t.lfWeight = 600;
        (font, CreateFontIndirectW(&t))
    }
}

pub fn get_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got])
    }
}

fn set_text(h: HWND, s: &str) {
    let w = WideString::new(s);
    unsafe {
        let _ = SetWindowTextW(h, w.pcwstr());
    }
}

fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

fn checked(h: HWND) -> bool {
    send(h, BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize
}

fn set_checked(h: HWND, v: bool) {
    send(
        h,
        BM_SETCHECK,
        if v { BST_CHECKED.0 as usize } else { 0 },
        0,
    );
}

fn combo_sel(h: HWND) -> usize {
    send(h, CB_GETCURSEL, 0, 0).max(0) as usize
}

fn set_combo(h: HWND, i: usize) {
    send(h, CB_SETCURSEL, i, 0);
}

fn colorref(c: Color) -> COLORREF {
    let b = c.to_bgra();
    COLORREF(b[2] as u32 | (b[1] as u32) << 8 | (b[0] as u32) << 16)
}

pub fn color_from_ref(c: COLORREF) -> Color {
    Color::rgb(
        (c.0 & 0xFF) as u8,
        ((c.0 >> 8) & 0xFF) as u8,
        ((c.0 >> 16) & 0xFF) as u8,
    )
}

impl SettingsUi {
    /// Create (hidden), lay out and fill the window, then show it centred on the
    /// monitor under the cursor.
    pub fn create(
        hinst: HINSTANCE,
        s: &Settings,
        hk: [HotkeyState; 4],
    ) -> windows::core::Result<Self> {
        unsafe {
            let style = WINDOW_STYLE_SETTINGS;
            let ex = WS_EX_CONTROLPARENT;
            // Size for the DPI of the monitor the window will appear on, and
            // create it there directly. Creating it elsewhere and moving it
            // triggers WM_DPICHANGED, whose suggested size would be applied on
            // top of an already-scaled size.
            let mon = MonitorFromPoint(super::system::cursor_pos(), MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let mut r = RECT {
                left: 0,
                top: 0,
                right: sc(W, dpi),
                bottom: sc(H, dpi),
            };
            let _ =
                windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
            let (ww, wh) = (r.right - r.left, r.bottom - r.top);
            let wa = mi.rcWork;
            let hwnd = CreateWindowExW(
                ex,
                CLASS,
                w!("MercIt Settings"),
                style,
                wa.left + (wa.right - wa.left - ww) / 2,
                wa.top + (wa.bottom - wa.top - wh) / 2,
                ww,
                wh,
                None,
                None,
                Some(hinst),
                None,
            )?;
            let dpi = GetDpiForWindow(hwnd).max(96);
            let (font, title_font) = fonts(dpi);
            let mut ui = SettingsUi {
                hwnd,
                ctls: Vec::new(),
                dpi,
                font,
                title_font,
                icons: Vec::new(),
                page: 0,
                dark: false,
                colors_now: light_colors(),
                bg_brush: HBRUSH::default(),
                field_brush: HBRUSH::default(),
                startup: HWND::default(),
                notify: HWND::default(),
                sound: HWND::default(),
                toolbar: HWND::default(),
                remember_tool: HWND::default(),
                theme: HWND::default(),
                default_tool: HWND::default(),
                tray_click: HWND::default(),
                hk_edit: [HWND::default(); 4],
                hk_status: [HWND::default(); 4],
                hk_error: [false; 4],
                tool_keys: Vec::new(),
                colors: [s.color, s.highlighter_color, s.redact_color],
                swatches: [HWND::default(); 3],
                brushes: [HBRUSH::default(); 3],
                nums: HashMap::new(),
                remember_prefs: HWND::default(),
                format: HWND::default(),
                save_dir: HWND::default(),
                pattern: HWND::default(),
                preview: HWND::default(),
                auto_save: HWND::default(),
                copy_after: HWND::default(),
                clip_png: HWND::default(),
                backend: HWND::default(),
                keep_gpu: HWND::default(),
                diagnostics: HWND::default(),
                perf: HWND::default(),
            };
            ui.build(hinst);
            for (size, kind) in [
                (GetSystemMetricsForDpi(SM_CXICON, dpi), ICON_BIG),
                (GetSystemMetricsForDpi(SM_CXSMICON, dpi), ICON_SMALL),
            ] {
                if let Some(icon) = super::tray::app_icon(size) {
                    send(hwnd, WM_SETICON, kind as usize, icon.0 as isize);
                    ui.icons.push(icon);
                }
            }
            ui.load(s);
            ui.set_hotkey_status(hk);
            ui.layout();
            ui.show_page(0);
            // Before showing, so the window never flashes light.
            ui.set_dark(super::system::dark_mode(s.theme));
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            SETTINGS_HWND.with(|c| c.set(hwnd));
            Ok(ui)
        }
    }

    // Positional wrapper over CreateWindowExW used only by the layout code.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        hinst: HINSTANCE,
        class: PCWSTR,
        text: &str,
        style: WINDOW_STYLE,
        ex: WINDOW_EX_STYLE,
        rect: (i32, i32, i32, i32),
        id: i32,
        page: Option<usize>,
    ) -> HWND {
        let t = WideString::new(text);
        let d = self.dpi;
        let h = unsafe {
            CreateWindowExW(
                ex,
                class,
                t.pcwstr(),
                style | WS_CHILD,
                sc(rect.0, d),
                sc(rect.1, d),
                sc(rect.2, d),
                sc(rect.3, d),
                Some(self.hwnd),
                Some(HMENU(id as isize as *mut _)),
                Some(hinst),
                None,
            )
            .unwrap_or_default()
        };
        send(h, WM_SETFONT, self.font.0 as usize, 0);
        let kind = match unsafe { class.to_string() }.unwrap_or_default().as_str() {
            "STATIC" => Kind::Static,
            "EDIT" => Kind::Edit,
            "COMBOBOX" => Kind::Combo,
            "LISTBOX" => Kind::List,
            "msctls_updown32" => Kind::UpDown,
            _ if style.0 & 0xF == BS_AUTOCHECKBOX as u32 => Kind::Check,
            _ => Kind::Button,
        };
        let right = rect.0 + rect.2;
        let anchor = match id {
            ID_NAV => Anchor::StretchY,
            x if x == IDOK.0 || x == IDCANCEL.0 || x == ID_APPLY => Anchor::MoveXY,
            ID_BROWSE | ID_RESET_KEYS => Anchor::MoveX,
            // Wide text fields (save folder, file name pattern), not the small
            // one-letter tool key boxes that also sit near the right edge.
            _ if kind == Kind::Edit && rect.2 >= 200 && right >= W - 16 - 100 => Anchor::StretchX,
            _ if matches!(kind, Kind::Static | Kind::Check) && right == W - 16 => Anchor::StretchX,
            _ => Anchor::Fixed,
        };
        self.ctls.push(Ctl {
            hwnd: h,
            page,
            rect,
            updown_for: None,
            kind,
            anchor,
        });
        h
    }

    fn label(&mut self, hi: HINSTANCE, p: usize, text: &str, x: i32, y: i32, w: i32) -> HWND {
        self.add(
            hi,
            w!("STATIC"),
            text,
            SS_LEFT_STYLE,
            WINDOW_EX_STYLE(0),
            (x, y + 4, w, 20),
            -1,
            Some(p),
        )
    }

    fn title(&mut self, hi: HINSTANCE, p: usize, text: &str) {
        let h = self.add(
            hi,
            w!("STATIC"),
            text,
            SS_LEFT_STYLE,
            WINDOW_EX_STYLE(0),
            (X0, 12, W - X0 - 16, 34),
            -1,
            Some(p),
        );
        send(h, WM_SETFONT, self.title_font.0 as usize, 0);
    }

    fn check(&mut self, hi: HINSTANCE, p: usize, text: &str, y: i32) -> HWND {
        self.add(
            hi,
            w!("BUTTON"),
            text,
            WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            (X0, y, W - X0 - 16, 24),
            -1,
            Some(p),
        )
    }

    fn combo(&mut self, hi: HINSTANCE, p: usize, label: &str, y: i32, items: &[&str]) -> HWND {
        self.label(hi, p, label, X0, y, FIELD_X - X0 - 8);
        let h = self.add(
            hi,
            w!("COMBOBOX"),
            "",
            WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            (FIELD_X, y, 250, 300),
            -1,
            Some(p),
        );
        for it in items {
            let t = WideString::new(it);
            send(h, CB_ADDSTRING, 0, t.pcwstr().0 as isize);
        }
        h
    }

    #[allow(clippy::too_many_arguments)]
    fn edit(
        &mut self,
        hi: HINSTANCE,
        p: usize,
        x: i32,
        y: i32,
        w: i32,
        extra: u32,
        id: i32,
    ) -> HWND {
        self.add(
            hi,
            w!("EDIT"),
            "",
            WINDOW_STYLE(ES_AUTOHSCROLL as u32 | extra) | WS_TABSTOP,
            WS_EX_CLIENTEDGE,
            (x, y, w, 26),
            id,
            Some(p),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn number(
        &mut self,
        hi: HINSTANCE,
        p: usize,
        label: &str,
        y: i32,
        lo: i32,
        hi_v: i32,
        unit: &str,
        which: Num,
    ) {
        self.label(hi, p, label, X0, y, FIELD_X - X0 - 8);
        let e = self.edit(hi, p, FIELD_X, y, 80, ES_NUMBER as u32, -1);
        let ud = self.add(
            hi,
            w!("msctls_updown32"),
            "",
            WINDOW_STYLE(UDS_SETBUDDYINT | UDS_ALIGNRIGHT | UDS_ARROWKEYS | UDS_NOTHOUSANDS),
            WINDOW_EX_STYLE(0),
            (0, 0, 0, 0),
            -1,
            Some(p),
        );
        send(ud, UDM_SETBUDDY, e.0 as usize, 0);
        send(ud, UDM_SETRANGE32, lo as usize, hi_v as isize);
        if let Some(c) = self.ctls.last_mut() {
            c.updown_for = Some(e);
        }
        if !unit.is_empty() {
            self.label(hi, p, unit, FIELD_X + 88, y, 120);
        }
        self.nums.insert(which, e);
    }

    fn button(
        &mut self,
        hi: HINSTANCE,
        p: Option<usize>,
        text: &str,
        rect: (i32, i32, i32, i32),
        id: i32,
        default: bool,
    ) -> HWND {
        let style = if default {
            BS_DEFPUSHBUTTON
        } else {
            BS_PUSHBUTTON
        };
        self.add(
            hi,
            w!("BUTTON"),
            text,
            WINDOW_STYLE(style as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            rect,
            id,
            p,
        )
    }

    fn build(&mut self, hi: HINSTANCE) {
        // Category list and dialog buttons (always visible).
        let nav = self.add(
            hi,
            w!("LISTBOX"),
            "",
            WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32) | WS_TABSTOP | WS_VISIBLE,
            WS_EX_CLIENTEDGE,
            (12, 12, 156, H - 12 - 56),
            ID_NAV,
            None,
        );
        for p in PAGES {
            let t = WideString::new(p);
            send(nav, LB_ADDSTRING, 0, t.pcwstr().0 as isize);
        }
        send(nav, LB_SETITEMHEIGHT, 0, sc(28, self.dpi) as isize);
        send(nav, LB_SETCURSEL, 0, 0);
        let by = H - 42;
        let bw = 92;
        self.button(
            hi,
            None,
            "OK",
            (W - 16 - 3 * bw - 16, by, bw, 30),
            IDOK.0,
            true,
        );
        self.button(
            hi,
            None,
            "Cancel",
            (W - 16 - 2 * bw - 8, by, bw, 30),
            IDCANCEL.0,
            false,
        );
        self.button(
            hi,
            None,
            "&Apply",
            (W - 16 - bw, by, bw, 30),
            ID_APPLY,
            false,
        );
        for c in self.ctls.iter() {
            unsafe {
                let _ = ShowWindow(c.hwnd, SW_SHOW);
            }
        }

        // General
        let p = P_GENERAL;
        self.title(hi, p, "General");
        self.startup = self.check(hi, p, "&Launch MercIt when Windows starts", 60);
        self.notify = self.check(hi, p, "Show a &notification after copying or saving", 88);
        self.sound = self.check(
            hi,
            p,
            "Play a &sound after a capture is copied or saved",
            116,
        );
        self.toolbar = self.check(hi, p, "Show the annotation &toolbar", 144);
        self.remember_tool = self.check(hi, p, "&Remember the last selected tool", 172);
        let tools: Vec<&str> = Tool::ALL.iter().map(|t| tool_name(*t)).collect();
        self.default_tool = self.combo(hi, p, "Default tool:", 212, &tools);
        let actions: Vec<&str> = CaptureAction::ALL.iter().map(|a| a.label()).collect();
        self.tray_click = self.combo(hi, p, "Tray icon click:", 248, &actions);
        self.theme = self.combo(hi, p, "Theme:", 284, &["Follow Windows", "Light", "Dark"]);

        // Shortcuts
        let p = P_KEYS;
        self.title(hi, p, "Keyboard shortcuts");
        self.add(
            hi,
            w!("STATIC"),
            "Type a shortcut such as Ctrl+Shift+S, Win+Shift+X or PrintScreen. Leave a box empty to disable that shortcut.",
            SS_LEFT_STYLE,
            WINDOW_EX_STYLE(0),
            (X0, 54, W - X0 - 16, 40),
            -1,
            Some(p),
        );
        let rows = [
            "Region capture:",
            "Monitor capture:",
            "Window capture:",
            "Entire desktop:",
        ];
        for (i, r) in rows.iter().enumerate() {
            let y = 98 + i as i32 * 32;
            self.label(hi, p, r, X0, y, 130);
            self.hk_edit[i] = self.edit(hi, p, X0 + 134, y, 170, 0, -1);
            self.hk_status[i] = self.label(hi, p, "", X0 + 314, y, W - X0 - 314 - 16);
        }
        self.label(
            hi,
            p,
            "Annotation tools (one letter or digit each, active only while capturing):",
            X0,
            226,
            W - X0 - 16,
        );
        for (i, t) in Tool::ALL.iter().enumerate() {
            let col = i as i32 / 6;
            let row = i as i32 % 6;
            let x = X0 + col * 230;
            let y = 254 + row * 30;
            self.label(hi, p, tool_name(*t), x, y, 100);
            let e = self.edit(hi, p, x + 104, y, 40, (ES_UPPERCASE | ES_CENTER) as u32, -1);
            send(e, EM_LIMITTEXT, 1, 0);
            self.tool_keys.push((*t, e));
        }
        self.button(
            hi,
            Some(p),
            "Restore &default shortcuts",
            (W - 16 - 200, 404, 200, 30),
            ID_RESET_KEYS,
            false,
        );

        // Annotation
        let p = P_ANNOT;
        self.title(hi, p, "Annotation defaults");
        for (i, l) in [
            "Drawing colour:",
            "Highlighter colour:",
            "Redaction colour:",
        ]
        .iter()
        .enumerate()
        {
            let y = 60 + i as i32 * 34;
            self.label(hi, p, l, X0, y, FIELD_X - X0 - 8);
            self.swatches[i] = self.add(
                hi,
                w!("STATIC"),
                "",
                SS_LEFT_STYLE | WS_BORDER,
                WINDOW_EX_STYLE(0),
                (FIELD_X, y + 2, 44, 22),
                -1,
                Some(p),
            );
            self.button(
                hi,
                Some(p),
                "Change...",
                (FIELD_X + 54, y, 100, 28),
                ID_COLOR0 + i as i32,
                false,
            );
        }
        self.number(hi, p, "Stroke width:", 166, 1, 40, "px", Num::Stroke);
        self.number(
            hi,
            p,
            "Highlighter width:",
            200,
            4,
            80,
            "px",
            Num::HighlighterWidth,
        );
        self.number(hi, p, "Blur intensity:", 234, 1, 40, "radius", Num::Blur);
        self.number(
            hi,
            p,
            "Pixelation size:",
            268,
            2,
            64,
            "px blocks",
            Num::Pixel,
        );
        self.number(hi, p, "Text size:", 302, 8, 160, "px", Num::Text);
        self.remember_prefs = self.check(
            hi,
            p,
            "Remember tool colour and size changes between captures",
            342,
        );
        self.label(
            hi,
            p,
            "Changing a default resets remembered tool settings.",
            X0,
            370,
            W - X0 - 16,
        );
        if let Some(c) = self.ctls.last() {
            let h = c.hwnd;
            if let Some(c) = self.ctls.last_mut() {
                c.rect.3 = 40;
            }
            let d = self.dpi;
            unsafe {
                let _ = SetWindowPos(
                    h,
                    None,
                    0,
                    0,
                    sc(W - X0 - 16, d),
                    sc(40, d),
                    SWP_NOMOVE | SWP_NOZORDER,
                );
            }
        }

        // Output
        let p = P_OUTPUT;
        self.title(hi, p, "Output");
        self.format = self.combo(
            hi,
            p,
            "Default image format:",
            60,
            &["PNG (lossless)", "JPEG"],
        );
        self.number(hi, p, "JPEG quality:", 96, 1, 100, "", Num::Jpeg);
        self.label(hi, p, "Save folder:", X0, 136, FIELD_X - X0 - 8);
        self.save_dir = self.edit(hi, p, FIELD_X, 136, W - FIELD_X - 16 - 100, 0, -1);
        let cue = WideString::new("Pictures\\MercIt (default)");
        send(self.save_dir, EM_SETCUEBANNER, 1, cue.pcwstr().0 as isize);
        self.button(
            hi,
            Some(p),
            "&Browse...",
            (W - 16 - 92, 135, 92, 28),
            ID_BROWSE,
            false,
        );
        self.label(hi, p, "File name pattern:", X0, 172, FIELD_X - X0 - 8);
        self.pattern = self.edit(hi, p, FIELD_X, 172, W - FIELD_X - 16, 0, ID_PATTERN);
        self.preview = self.label(hi, p, "", FIELD_X, 200, W - FIELD_X - 16);
        self.label(hi, p, "Tokens: {yyyy} {yy} {MM} {dd} {HH} {mm} {ss} {fff} {w} {h}. Empty folder = Pictures\\MercIt.", X0, 224, W - X0 - 16);
        self.auto_save = self.check(hi, p, "Also &save automatically when copying", 262);
        self.copy_after = self.check(hi, p, "&Copy to the clipboard after saving", 290);
        self.clip_png = self.check(
            hi,
            p,
            "Put &PNG data on the clipboard as well (best quality in Office, browsers, Teams)",
            318,
        );
        self.button(
            hi,
            Some(p),
            "&Open save folder",
            (X0, 356, 160, 30),
            ID_OPEN_FOLDER,
            false,
        );

        // Advanced
        let p = P_ADV;
        self.title(hi, p, "Advanced");
        self.backend = self.combo(
            hi,
            p,
            "Capture method:",
            60,
            &["Automatic (DXGI, GDI fallback)", "GDI only (compatibility)"],
        );
        self.keep_gpu = self.check(
            hi,
            p,
            "&Keep the graphics device ready (much faster captures, uses more memory)",
            100,
        );
        self.diagnostics = self.check(
            hi,
            p,
            "Write performance &diagnostics to a log file (timings only, never images)",
            128,
        );
        self.label(hi, p, "Performance:", X0, 166, 120);
        self.perf = self.add(
            hi,
            w!("STATIC"),
            "",
            SS_LEFT_STYLE,
            WINDOW_EX_STYLE(0),
            (X0, 192, W - X0 - 16, 110),
            -1,
            Some(p),
        );
        self.button(
            hi,
            Some(p),
            "Open &log",
            (X0, 314, 130, 30),
            ID_OPEN_LOG,
            false,
        );
        self.button(
            hi,
            Some(p),
            "&Edit settings file",
            (X0 + 140, 314, 150, 30),
            ID_EDIT_FILE,
            false,
        );
        self.button(
            hi,
            Some(p),
            "&Reload from file",
            (X0 + 300, 314, 140, 30),
            ID_RELOAD_FILE,
            false,
        );
        self.button(
            hi,
            Some(p),
            "Restore all de&faults",
            (X0, 360, 180, 30),
            ID_RESET_ALL,
            false,
        );
        self.refresh_swatches();
    }

    pub fn show_page(&mut self, page: usize) {
        self.page = page;
        unsafe {
            // Batch the switch: no painting until every control is shown or
            // hidden, then one full repaint.
            send(self.hwnd, WM_SETREDRAW, 0, 0);
            for c in &self.ctls {
                if let Some(p) = c.page {
                    let _ = ShowWindow(c.hwnd, if p == page { SW_SHOW } else { SW_HIDE });
                }
            }
            send(self.hwnd, WM_SETREDRAW, 1, 0);
            let _ = RedrawWindow(
                Some(self.hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn hotkey_edit(&self, i: usize) -> HWND {
        self.hk_edit[i.min(3)]
    }

    pub fn set_perf(&self, text: &str) {
        set_text(self.perf, text);
    }

    /// Fill every control from `s`.
    pub fn load(&mut self, s: &Settings) {
        set_checked(self.startup, s.launch_at_startup);
        set_checked(self.notify, s.notifications);
        set_checked(self.sound, s.play_sound);
        set_checked(self.toolbar, s.show_toolbar);
        set_checked(self.remember_tool, s.remember_last_tool);
        set_combo(
            self.default_tool,
            Tool::ALL
                .iter()
                .position(|t| *t == s.default_tool)
                .unwrap_or(0),
        );
        set_combo(
            self.tray_click,
            CaptureAction::ALL
                .iter()
                .position(|a| *a == s.tray_click)
                .unwrap_or(0),
        );
        set_combo(
            self.theme,
            match s.theme {
                Theme::System => 0,
                Theme::Light => 1,
                Theme::Dark => 2,
            },
        );
        self.load_keys(s);
        self.colors = [s.color, s.highlighter_color, s.redact_color];
        self.refresh_swatches();
        let set_num = |h: HWND, v: f32| set_text(h, &(v.round() as i64).to_string());
        set_num(self.nums[&Num::Stroke], s.stroke_width);
        set_num(self.nums[&Num::HighlighterWidth], s.highlighter_width);
        set_num(self.nums[&Num::Blur], s.blur_radius as f32);
        set_num(self.nums[&Num::Pixel], s.pixelate_block as f32);
        set_num(self.nums[&Num::Text], s.text_size);
        set_num(self.nums[&Num::Jpeg], s.jpeg_quality as f32);
        set_checked(self.remember_prefs, s.remember_tool_settings);
        set_combo(
            self.format,
            if s.format == ImageFormat::Jpeg { 1 } else { 0 },
        );
        set_text(self.save_dir, &s.save_directory);
        set_text(self.pattern, &s.filename_pattern);
        self.update_preview();
        set_checked(self.auto_save, s.auto_save);
        set_checked(self.copy_after, s.copy_after_save);
        set_checked(self.clip_png, s.clipboard_png);
        set_combo(
            self.backend,
            if s.capture_backend == CaptureBackend::Gdi {
                1
            } else {
                0
            },
        );
        set_checked(self.keep_gpu, s.keep_gpu_device);
        set_checked(self.diagnostics, s.diagnostics);
        // Keep the appearance in step with the theme shown in the form
        // (Restore defaults, Reload from file).
        if !self.bg_brush.is_invalid() {
            let dark = super::system::dark_mode(s.theme);
            if dark != self.dark {
                self.set_dark(dark);
            }
        }
    }

    pub fn load_keys(&mut self, s: &Settings) {
        let hk = [
            s.hotkey_region,
            s.hotkey_monitor,
            s.hotkey_window,
            s.hotkey_desktop,
        ];
        for (e, h) in self.hk_edit.iter().zip(hk) {
            set_text(*e, &h.map(|h| h.to_string()).unwrap_or_default());
        }
        for (t, e) in &self.tool_keys {
            set_text(
                *e,
                &s.tool_keys
                    .get(t)
                    .copied()
                    .unwrap_or(t.default_key())
                    .to_string(),
            );
        }
    }

    pub fn set_hotkey_status(&mut self, st: [HotkeyState; 4]) {
        for ((state, label), err) in st.iter().zip(self.hk_status).zip(self.hk_error.iter_mut()) {
            let (text, e) = match state {
                HotkeyState::Disabled => ("Disabled", false),
                HotkeyState::Active => ("Active", false),
                HotkeyState::InUse => ("Already in use", true),
            };
            *err = e;
            set_text(label, text);
        }
    }

    pub fn update_preview(&self) {
        let t = Timestamp {
            year: 2026,
            month: 11,
            day: 28,
            hour: 0,
            minute: 45,
            second: 0,
            millis: 0,
        };
        let pat = get_text(self.pattern);
        let ext = if combo_sel(self.format) == 1 {
            "jpg"
        } else {
            "png"
        };
        set_text(
            self.preview,
            &format!("Example: {}.{ext}", format_pattern(&pat, &t, 1280, 720)),
        );
    }

    pub fn color(&self, i: usize) -> Color {
        self.colors[i]
    }

    pub fn set_color(&mut self, i: usize, c: Color) {
        self.colors[i] = c;
        self.refresh_swatches();
    }

    fn refresh_swatches(&mut self) {
        for i in 0..3 {
            unsafe {
                if !self.brushes[i].is_invalid() {
                    let _ = DeleteObject(self.brushes[i].into());
                }
                self.brushes[i] = CreateSolidBrush(colorref(self.colors[i]));
                let _ = InvalidateRect(Some(self.swatches[i]), None, true);
            }
        }
    }

    pub fn set_save_dir(&self, dir: &str) {
        set_text(self.save_dir, dir);
    }

    pub fn save_dir_text(&self) -> String {
        get_text(self.save_dir)
    }

    /// Switch between the light and dark appearance: title bar, control
    /// themes (Windows' own dark variants), and the colours used below.
    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.colors_now = if dark { DARK } else { light_colors() };
        unsafe {
            for b in [self.bg_brush, self.field_brush] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b.into());
                }
            }
            self.bg_brush = CreateSolidBrush(self.colors_now.bg);
            self.field_brush = CreateSolidBrush(self.colors_now.field);
            BG_BRUSH.with(|b| b.set(self.bg_brush));
            let c = self.colors_now;
            FALLBACK.with(|f| f.set(Some((dark, self.field_brush, c.text, c.field))));
            let on: windows::core::BOOL = dark.into();
            let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                self.hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_USE_IMMERSIVE_DARK_MODE,
                &on as *const _ as *const _,
                4,
            );
            for c in &self.ctls {
                if c.kind == Kind::List {
                    // The sunken edge renders bright white on dark; the list's
                    // panel colour separates it instead.
                    let ex = GetWindowLongPtrW(c.hwnd, GWL_EXSTYLE);
                    let edge = WS_EX_CLIENTEDGE.0 as isize;
                    let ex = if dark { ex & !edge } else { ex | edge };
                    SetWindowLongPtrW(c.hwnd, GWL_EXSTYLE, ex);
                    let _ = SetWindowPos(
                        c.hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                let theme = match c.kind {
                    Kind::Static => continue,
                    Kind::Edit | Kind::Combo => w!("DarkMode_CFD"),
                    Kind::Button | Kind::Check | Kind::List | Kind::UpDown => {
                        w!("DarkMode_Explorer")
                    }
                };
                let _ = if dark {
                    SetWindowTheme(c.hwnd, theme, PCWSTR::null())
                } else {
                    SetWindowTheme(c.hwnd, PCWSTR::null(), PCWSTR::null())
                };
            }
            let _ = RedrawWindow(
                Some(self.hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
            );
        }
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    /// The theme currently selected in the form (for a live preview).
    pub fn selected_theme(&self) -> Theme {
        [Theme::System, Theme::Light, Theme::Dark][combo_sel(self.theme).min(2)]
    }

    pub fn is_theme_combo(&self, h: HWND) -> bool {
        h == self.theme
    }

    /// Colours for the WM_CTLCOLOR* messages. `None` means default handling.
    pub fn ctl_color(&self, msg: u32, hdc: HDC, ctl: HWND) -> Option<HBRUSH> {
        let c = self.colors_now;
        unsafe {
            if let Some(i) = self.swatches.iter().position(|s| *s == ctl) {
                return Some(self.brushes[i]);
            }
            match msg {
                WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                    if !self.dark {
                        return None;
                    }
                    SetTextColor(hdc, c.text);
                    SetBkColor(hdc, c.field);
                    Some(self.field_brush)
                }
                _ => {
                    SetBkMode(hdc, TRANSPARENT);
                    let error = self
                        .hk_status
                        .iter()
                        .position(|s| *s == ctl)
                        .is_some_and(|i| self.hk_error[i]);
                    SetTextColor(hdc, if error { c.error } else { c.text });
                    Some(self.bg_brush)
                }
            }
        }
    }

    /// NM_CUSTOMDRAW for check boxes in dark mode. Themed check boxes keep
    /// black text in dark mode, so the box is drawn with the dark theme and the
    /// label is drawn here in the light text colour.
    pub fn custom_draw(&self, cd: &NMCUSTOMDRAW) -> Option<LRESULT> {
        let h = cd.hdr.hwndFrom;
        if !self.dark
            || cd.dwDrawStage != CDDS_PREPAINT
            || !self
                .ctls
                .iter()
                .any(|c| c.hwnd == h && c.kind == Kind::Check)
        {
            return None;
        }
        unsafe {
            let hdc = cd.hdc;
            let rc = cd.rc;
            FillRect(hdc, &rc, self.bg_brush);
            let st = cd.uItemState;
            let disabled = st.0 & CDIS_DISABLED.0 != 0;
            let checked = checked(h);
            let base = if checked {
                CBS_CHECKEDNORMAL.0
            } else {
                CBS_UNCHECKEDNORMAL.0
            };
            let state = base
                + if disabled {
                    3
                } else if st.0 & CDIS_SELECTED.0 != 0 {
                    2
                } else if st.0 & CDIS_HOT.0 != 0 {
                    1
                } else {
                    0
                };
            let theme = OpenThemeData(Some(h), w!("Button"));
            let size = GetThemePartSize(theme, Some(hdc), BP_CHECKBOX.0, state, None, TS_DRAW)
                .unwrap_or(SIZE {
                    cx: sc(13, self.dpi),
                    cy: sc(13, self.dpi),
                });
            let top = rc.top + (rc.bottom - rc.top - size.cy) / 2;
            let bx = RECT {
                left: rc.left,
                top,
                right: rc.left + size.cx,
                bottom: top + size.cy,
            };
            let _ = DrawThemeBackground(theme, hdc, BP_CHECKBOX.0, state, &bx, None);
            let _ = CloseThemeData(theme);

            let old = SelectObject(hdc, self.font.into());
            SetBkMode(hdc, TRANSPARENT);
            let c = self.colors_now;
            SetTextColor(hdc, if disabled { c.disabled } else { c.text });
            let mut text: Vec<u16> = get_text(h).encode_utf16().collect();
            let mut tr = RECT {
                left: bx.right + sc(8, self.dpi),
                ..rc
            };
            let mut fmt = DT_SINGLELINE | DT_VCENTER | DT_LEFT;
            if st.0 & CDIS_SHOWKEYBOARDCUES.0 == 0 {
                fmt |= DT_HIDEPREFIX;
            }
            DrawTextW(hdc, &mut text, &mut tr, fmt);
            if st.0 & CDIS_FOCUS.0 != 0 {
                let mut fr = tr;
                DrawTextW(hdc, &mut text, &mut fr, fmt | DT_CALCRECT);
                let h_text = fr.bottom - fr.top;
                fr.top = rc.top + (rc.bottom - rc.top - h_text) / 2;
                fr.bottom = fr.top + h_text;
                let _ = DrawFocusRect(hdc, &fr.inflate_by(2));
            }
            SelectObject(hdc, old);
        }
        Some(LRESULT(CDRF_SKIPDEFAULT as isize))
    }

    /// Read and validate the form. On error returns the page, the control to
    /// focus and a message.
    pub fn read(&self, base: &Settings) -> Result<Settings, (usize, HWND, String)> {
        let mut s = base.clone();
        s.launch_at_startup = checked(self.startup);
        s.notifications = checked(self.notify);
        s.play_sound = checked(self.sound);
        s.show_toolbar = checked(self.toolbar);
        s.remember_last_tool = checked(self.remember_tool);
        s.default_tool = Tool::ALL[combo_sel(self.default_tool).min(Tool::ALL.len() - 1)];
        s.tray_click = CaptureAction::ALL[combo_sel(self.tray_click).min(3)];
        s.theme = [Theme::System, Theme::Light, Theme::Dark][combo_sel(self.theme).min(2)];

        let names = [
            "Region capture",
            "Monitor capture",
            "Window capture",
            "Entire desktop",
        ];
        let mut hk: [Option<HotkeySpec>; 4] = [None; 4];
        for i in 0..4 {
            let t = get_text(self.hk_edit[i]);
            if !t.trim().is_empty() {
                match HotkeySpec::parse(&t) {
                    Ok(h) => hk[i] = Some(h),
                    Err(e) => return Err((P_KEYS, self.hk_edit[i], format!("{}: {e}", names[i]))),
                }
            }
            for j in 0..i {
                if hk[i].is_some() && hk[i] == hk[j] {
                    return Err((
                        P_KEYS,
                        self.hk_edit[i],
                        format!("{} and {} use the same shortcut.", names[j], names[i]),
                    ));
                }
            }
        }
        [
            s.hotkey_region,
            s.hotkey_monitor,
            s.hotkey_window,
            s.hotkey_desktop,
        ] = hk;
        let mut keys = HashMap::new();
        let mut used: HashMap<char, Tool> = HashMap::new();
        for (t, e) in &self.tool_keys {
            let txt = get_text(*e);
            let mut ch = txt.trim().chars();
            let c = match (ch.next(), ch.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase(),
                _ => {
                    return Err((
                        P_KEYS,
                        *e,
                        format!("{}: enter one letter or digit.", tool_name(*t)),
                    ))
                }
            };
            if let Some(other) = used.insert(c, *t) {
                return Err((
                    P_KEYS,
                    *e,
                    format!(
                        "{} and {} both use the key {c}.",
                        tool_name(other),
                        tool_name(*t)
                    ),
                ));
            }
            keys.insert(*t, c);
        }
        s.tool_keys = keys;

        [s.color, s.highlighter_color, s.redact_color] = self.colors;
        let num = |which: Num,
                   lo: i64,
                   hi: i64,
                   label: &str,
                   page: usize|
         -> Result<i64, (usize, HWND, String)> {
            let h = self.nums[&which];
            match get_text(h).trim().replace(',', "").parse::<i64>() {
                Ok(v) if (lo..=hi).contains(&v) => Ok(v),
                _ => Err((page, h, format!("{label} must be between {lo} and {hi}."))),
            }
        };
        s.stroke_width = num(Num::Stroke, 1, 40, "Stroke width", P_ANNOT)? as f32;
        s.highlighter_width =
            num(Num::HighlighterWidth, 4, 80, "Highlighter width", P_ANNOT)? as f32;
        s.blur_radius = num(Num::Blur, 1, 40, "Blur intensity", P_ANNOT)? as u32;
        s.pixelate_block = num(Num::Pixel, 2, 64, "Pixelation size", P_ANNOT)? as u32;
        s.text_size = num(Num::Text, 8, 160, "Text size", P_ANNOT)? as f32;
        s.remember_tool_settings = checked(self.remember_prefs);

        s.format = if combo_sel(self.format) == 1 {
            ImageFormat::Jpeg
        } else {
            ImageFormat::Png
        };
        s.jpeg_quality = num(Num::Jpeg, 1, 100, "JPEG quality", P_OUTPUT)? as u8;
        s.save_directory = get_text(self.save_dir).trim().to_string();
        let pat = get_text(self.pattern);
        if pat.trim().is_empty() {
            return Err((
                P_OUTPUT,
                self.pattern,
                "The file name pattern cannot be empty.".into(),
            ));
        }
        s.filename_pattern = pat;
        s.auto_save = checked(self.auto_save);
        s.copy_after_save = checked(self.copy_after);
        s.clipboard_png = checked(self.clip_png);

        s.capture_backend = if combo_sel(self.backend) == 1 {
            CaptureBackend::Gdi
        } else {
            CaptureBackend::Auto
        };
        s.keep_gpu_device = checked(self.keep_gpu);
        s.diagnostics = checked(self.diagnostics);
        Ok(s)
    }

    /// Re-layout for a new DPI (window moved to another monitor).
    pub fn rescale(&mut self, dpi: u32) {
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        unsafe {
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.title_font.into());
        }
        let (f, t) = fonts(dpi);
        self.font = f;
        self.title_font = t;
        for c in &self.ctls {
            let is_title = c.rect.1 == 12 && c.rect.3 == 34;
            send(
                c.hwnd,
                WM_SETFONT,
                if is_title { t.0 } else { f.0 } as usize,
                1,
            );
        }
        if let Some(nav) = self.ctls.first() {
            send(nav.hwnd, LB_SETITEMHEIGHT, 0, sc(28, dpi) as isize);
        }
        self.layout();
    }

    /// Position every control for the current client size and DPI: the base
    /// layout scaled to the DPI, plus any extra space distributed by anchor.
    pub fn layout(&self) {
        let d = self.dpi;
        let mut cr = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut cr);
        }
        let dx = (cr.right - sc(W, d)).max(0);
        let dy = (cr.bottom - sc(H, d)).max(0);
        for c in self.ctls.iter().filter(|c| c.updown_for.is_none()) {
            let (x, y, w, h) = (
                sc(c.rect.0, d),
                sc(c.rect.1, d),
                sc(c.rect.2, d),
                sc(c.rect.3, d),
            );
            let (x, y, w, h) = match c.anchor {
                Anchor::Fixed => (x, y, w, h),
                Anchor::StretchX => (x, y, w + dx, h),
                Anchor::StretchY => (x, y, w, h + dy),
                Anchor::MoveX => (x + dx, y, w, h),
                Anchor::MoveXY => (x + dx, y + dy, w, h),
            };
            unsafe {
                let _ = SetWindowPos(c.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        // Up-down buttons re-attach to their (possibly moved) edit boxes.
        for c in self.ctls.iter().filter(|c| c.updown_for.is_some()) {
            if let Some(buddy) = c.updown_for {
                send(c.hwnd, UDM_SETBUDDY, buddy.0 as usize, 0);
            }
        }
        unsafe {
            let _ = RedrawWindow(
                Some(self.hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
    }

    pub fn focus_error(&mut self, page: usize, ctl: HWND) {
        self.show_page(page);
        if let Some(nav) = self.ctls.first() {
            send(nav.hwnd, LB_SETCURSEL, page, 0);
        }
        unsafe {
            let _ = SetFocus(Some(ctl));
        }
        send(ctl, EM_SETSEL, 0, -1);
    }
}

impl Drop for SettingsUi {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.title_font.into());
            for b in self.brushes {
                if !b.is_invalid() {
                    let _ = DeleteObject(b.into());
                }
            }
            for i in &self.icons {
                let _ = DestroyIcon(*i);
            }
            BG_BRUSH.with(|b| b.set(HBRUSH::default()));
            FALLBACK.with(|f| f.set(None));
            for b in [self.bg_brush, self.field_brush] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b.into());
                }
            }
        }
        SETTINGS_HWND.with(|c| c.set(HWND::default()));
    }
}

trait Inflate {
    fn inflate_by(self, d: i32) -> RECT;
}
impl Inflate for RECT {
    fn inflate_by(self, d: i32) -> RECT {
        RECT {
            left: self.left - d,
            top: self.top - d,
            right: self.right + d,
            bottom: self.bottom + d,
        }
    }
}

const SS_LEFT_STYLE: WINDOW_STYLE = WINDOW_STYLE(0); // SS_LEFT

/// Native colour picker. Returns `None` when cancelled.
pub fn pick_color(owner: HWND, initial: Color) -> Option<Color> {
    use windows::Win32::UI::Controls::Dialogs::{
        ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
    };
    thread_local! {
        static CUSTOM: Cell<[COLORREF; 16]> = const { Cell::new([COLORREF(0xFFFFFF); 16]) };
    }
    let mut custom = CUSTOM.with(|c| c.get());
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: colorref(initial),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc).as_bool() };
    CUSTOM.with(|c| c.set(custom));
    ok.then(|| color_from_ref(cc.rgbResult))
}
