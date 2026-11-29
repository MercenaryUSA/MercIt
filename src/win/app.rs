//! Application shell: single instance, message loop, tray, hotkeys, and the
//! capture-session lifecycle (Idle -> Capturing -> Selecting/Annotating ->
//! Exporting -> Idle).
//!
//! All state lives in one `App` on the UI thread. Window procedures borrow it
//! with `try_borrow_mut`; messages that arrive re-entrantly (sent by Win32 while
//! we are already handling one) fall through to `DefWindowProc`. Anything that
//! runs a modal loop (tray menu, Save dialog, message boxes) is executed with the
//! borrow released.

use super::capture::{self, Capture};
use super::diagnostics::{memory, Diagnostics, Timeline};
use super::gfx::{Gfx, Surface};
use super::gpu::{Gpu, SwapTarget};
use super::scene::{self, DARK, LIGHT};
use super::settings_ui::{self, HotkeyState, SettingsUi};
use super::tray::{Severity, Tray, WM_TRAY};
use super::util::{debug_log, is_window, lparam_point, WideString};
use super::{clipboard, export, system};
use crate::annotation::Tool;
use crate::filename::{format_pattern, unique_name, Timestamp};
use crate::geometry::{PointF, RectI};
use crate::hotkey::HotkeySpec;
use crate::session::{Command, CursorKind, Key, Mods, Outcome, Phase, Session};
use crate::settings::state::{default_prefs, ToolState};
use crate::settings::{write_atomic, CaptureAction, CaptureBackend, ImageFormat, Settings};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAIN_CLASS: PCWSTR = w!("MercIt.Main");
const OVERLAY_CLASS: PCWSTR = w!("MercIt.Overlay");

const WM_APP_CAPTURE: u32 = WM_APP + 2;
const WM_APP_SAVE: u32 = WM_APP + 3;
const WM_APP_CANCEL: u32 = WM_APP + 4;
const WM_APP_BENCH: u32 = WM_APP + 5;
const WM_APP_WARM: u32 = WM_APP + 6;
const WM_APP_SETTINGS: u32 = WM_APP + 7;

const TIMER_TOOLTIP: usize = 1;
const TIMER_BENCH: usize = 2;

const MENU_REGION: usize = 10;
const MENU_MONITOR: usize = 11;
const MENU_WINDOW: usize = 12;
const MENU_DESKTOP: usize = 13;
const MENU_SETTINGS: usize = 20;
const MENU_FOLDER: usize = 22;
const MENU_ABOUT: usize = 30;
const MENU_EXIT: usize = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Region = 0,
    Monitor = 1,
    Window = 2,
    Desktop = 3,
}

impl Mode {
    fn from(v: usize) -> Mode {
        match v {
            1 => Mode::Monitor,
            2 => Mode::Window,
            3 => Mode::Desktop,
            _ => Mode::Region,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Mode::Region => "region capture",
            Mode::Monitor => "monitor capture",
            Mode::Window => "window capture",
            Mode::Desktop => "desktop capture",
        }
    }
}

/// Per-session overlay resources on the persistent GPU device.
struct OverlaySurface {
    swap: SwapTarget,
    surface: Surface,
}

struct Active {
    session: Session,
    capture: Capture,
    base: Option<ID2D1Bitmap1>,
    prev_foreground: HWND,
    timeline: Timeline,
    mode: Mode,
    tooltip: bool,
    in_dialog: bool,
}

struct Bench {
    remaining: u32,
    total: u32,
    out: Option<PathBuf>,
    captures: Vec<Timeline>,
    exports: Vec<Timeline>,
    idle_before: String,
    step: u8,
}

struct App {
    main: HWND,
    overlay: HWND,
    gfx: Rc<Gfx>,
    settings: Settings,
    settings_path: PathBuf,
    state_path: PathBuf,
    tool_state: ToolState,
    tray: Option<Tray>,
    hotkey_errors: Vec<String>,
    hotkey_failed: [bool; 4],
    settings_ui: Option<SettingsUi>,
    gpu: Option<Gpu>,
    surface: Option<OverlaySurface>,
    active: Option<Active>,
    diag: Diagnostics,
    taskbar_created: u32,
    last_external_foreground: HWND,
    bench: Option<Bench>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` with the app state unless it is already borrowed (re-entrancy).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

pub fn run() -> i32 {
    let started = Instant::now();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().collect();
    let bench_n = arg_value(&args, "--bench").and_then(|v| v.parse::<u32>().ok());
    let bench_out = arg_value(&args, "--out").map(PathBuf::from);
    let open_settings = args.iter().any(|a| a == "--settings");

    // Single instance: a second launch asks the running instance to capture.
    let mutex_name = WideString::new("Local\\MercIt.SingleInstance.v1");
    let _mutex = unsafe { CreateMutexW(None, true, mutex_name.pcwstr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Ok(h) = unsafe { FindWindowW(MAIN_CLASS, None) } {
            unsafe {
                let (msg, wp) = if open_settings {
                    (WM_APP_SETTINGS, 0)
                } else {
                    (WM_APP_CAPTURE, Mode::Region as usize)
                };
                let _ = PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(0));
            }
        }
        return 0;
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    let code = match init(started, bench_n, bench_out, open_settings) {
        Ok(()) => message_loop(),
        Err(e) => {
            let msg = WideString::new(&format!("MercIt could not start:\n{e}"));
            unsafe {
                MessageBoxW(None, msg.pcwstr(), w!("MercIt"), MB_OK | MB_ICONERROR);
            }
            1
        }
    };
    APP.with(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            if let Some(app) = g.as_mut() {
                app.shutdown();
            }
            *g = None;
        }
    });
    unsafe { CoUninitialize() };
    code
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn message_loop() -> i32 {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let dlg = settings_ui::SETTINGS_HWND.with(|c| c.get());
            if !dlg.0.is_null() && IsDialogMessageW(dlg, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    msg.wParam.0 as i32
}

fn init(
    started: Instant,
    bench_n: Option<u32>,
    bench_out: Option<PathBuf>,
    open_settings: bool,
) -> windows::core::Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)?.into() };
    let data_dir = export::local_app_data();
    let settings_path = data_dir.join("settings.toml");
    let state_path = data_dir.join("state.toml");

    let mut warnings = Vec::new();
    let settings = match std::fs::read_to_string(&settings_path) {
        Ok(src) => {
            let r = Settings::from_toml(&src);
            warnings = r.warnings;
            r.settings
        }
        Err(_) => {
            let s = Settings::default();
            let _ = write_atomic(&settings_path, &s.to_toml());
            s
        }
    };
    let tool_state = std::fs::read_to_string(&state_path)
        .map(|s| ToolState::load(&s, &settings))
        .unwrap_or_else(|_| ToolState::defaults(&settings));

    let gfx = Rc::new(Gfx::new()?);

    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: hinst,
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_proc),
            hInstance: hinst,
            lpszClassName: OVERLAY_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(settings_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::GetSysColorBrush(
                windows::Win32::Graphics::Gdi::COLOR_WINDOW,
            ),
            lpszClassName: settings_ui::CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }

    // A hidden top-level window (not message-only: those miss the
    // TaskbarCreated broadcast needed to restore the tray icon).
    let main = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MAIN_CLASS,
            w!("MercIt"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )?
    };
    let overlay = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            OVERLAY_CLASS,
            w!("MercIt capture"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst),
            None,
        )?
    };

    let diagnostics_enabled = settings.diagnostics
        || std::env::var_os("MERCIT_DIAGNOSTICS").is_some()
        || bench_n.is_some();
    let mut app = App {
        main,
        overlay,
        gfx,
        tray: None,
        hotkey_errors: Vec::new(),
        hotkey_failed: [false; 4],
        settings_ui: None,
        gpu: None,
        surface: None,
        active: None,
        diag: Diagnostics {
            enabled: diagnostics_enabled,
            path: data_dir.join("diagnostics.log"),
            last_capture: String::new(),
            last_export: String::new(),
        },
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        settings,
        settings_path,
        state_path,
        tool_state,
        last_external_foreground: HWND::default(),
        bench: None,
    };
    app.tray = Some(Tray::new(main));
    app.register_hotkeys(true);
    if app.settings.launch_at_startup {
        let _ = system::set_launch_at_startup(true);
    }
    if !warnings.is_empty() {
        app.notify(
            "MercIt settings",
            &format!(
                "Some settings were invalid and defaults were used: {}",
                warnings.join("; ")
            ),
            Severity::Warning,
        );
    }
    app.diag.log(&format!(
        "startup {:.1}ms, {}",
        started.elapsed().as_secs_f64() * 1000.0,
        memory().summary()
    ));
    if let Some(n) = bench_n {
        app.bench = Some(Bench {
            remaining: n.max(1),
            total: n.max(1),
            out: bench_out,
            captures: Vec::new(),
            exports: Vec::new(),
            idle_before: String::new(),
            step: 0,
        });
        unsafe {
            SetTimer(Some(main), TIMER_BENCH, 1500, None);
        }
    }
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    // Create the graphics device once the tray is up, so startup stays fast and
    // the first capture does not pay the ~150 ms device creation.
    unsafe {
        let _ = PostMessageW(Some(main), WM_APP_WARM, WPARAM(0), LPARAM(0));
        if open_settings {
            let _ = PostMessageW(Some(main), WM_APP_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }
    Ok(())
}

impl App {
    fn notify(&self, title: &str, text: &str, sev: Severity) {
        if let Some(t) = &self.tray {
            t.notify(title, text, sev);
        }
    }

    fn hotkeys(&self) -> [(Mode, Option<HotkeySpec>); 4] {
        [
            (Mode::Region, self.settings.hotkey_region),
            (Mode::Monitor, self.settings.hotkey_monitor),
            (Mode::Window, self.settings.hotkey_window),
            (Mode::Desktop, self.settings.hotkey_desktop),
        ]
    }

    fn register_hotkeys(&mut self, notify: bool) {
        self.hotkey_errors.clear();
        self.hotkey_failed = [false; 4];
        for (mode, spec) in self.hotkeys() {
            let id = mode as i32 + 1;
            unsafe {
                let _ = UnregisterHotKey(Some(self.main), id);
            }
            let Some(h) = spec else { continue };
            let mut mods = MOD_NOREPEAT;
            if h.ctrl {
                mods |= MOD_CONTROL;
            }
            if h.shift {
                mods |= MOD_SHIFT;
            }
            if h.alt {
                mods |= MOD_ALT;
            }
            if h.win {
                mods |= MOD_WIN;
            }
            if unsafe { RegisterHotKey(Some(self.main), id, mods, h.vk) }.is_err() {
                self.hotkey_errors.push(format!("{h} ({})", mode.label()));
                self.hotkey_failed[mode as usize] = true;
            }
        }
        if notify && !self.hotkey_errors.is_empty() {
            self.notify(
                "Shortcut already in use",
                &format!(
                    "{} is used by another application. Open Settings > Shortcuts to choose a different one.",
                    self.hotkey_errors.join(", ")
                ),
                Severity::Warning,
            );
        }
        if let (Some(t), Some(h)) = (&self.tray, self.settings.hotkey_region) {
            t.set_tip(&format!("MercIt - {h} to capture"));
        }
    }

    fn reload_settings(&mut self) {
        match std::fs::read_to_string(&self.settings_path) {
            Ok(src) => {
                let r = Settings::from_toml(&src);
                let startup_changed =
                    r.settings.launch_at_startup != self.settings.launch_at_startup;
                self.settings = r.settings;
                self.tool_state = ToolState::defaults(&self.settings);
                if let Ok(s) = std::fs::read_to_string(&self.state_path) {
                    self.tool_state = ToolState::load(&s, &self.settings);
                }
                self.diag.enabled = self.settings.diagnostics || self.bench.is_some();
                if startup_changed {
                    let _ = system::set_launch_at_startup(self.settings.launch_at_startup);
                }
                self.register_hotkeys(true);
                if !r.warnings.is_empty() {
                    self.notify("MercIt settings", &r.warnings.join("; "), Severity::Warning);
                } else if self.hotkey_errors.is_empty() {
                    self.notify("MercIt", "Settings reloaded.", Severity::Info);
                }
            }
            Err(e) => self.notify(
                "MercIt settings",
                &format!("Could not read settings: {e}"),
                Severity::Error,
            ),
        }
    }

    fn hotkey_states(&self) -> [HotkeyState; 4] {
        let specs = self.hotkeys();
        std::array::from_fn(|i| {
            if specs[i].1.is_none() {
                HotkeyState::Disabled
            } else if self.hotkey_failed[i] {
                HotkeyState::InUse
            } else {
                HotkeyState::Active
            }
        })
    }

    /// Save and apply settings edited in the settings window.
    fn apply_settings(&mut self, new: Settings) -> Result<(), String> {
        write_atomic(&self.settings_path, &new.to_toml()).map_err(|e| {
            format!(
                "Could not save settings to {}: {e}",
                self.settings_path.display()
            )
        })?;
        let mut problems = Vec::new();
        if new.launch_at_startup != self.settings.launch_at_startup {
            if let Err(e) = system::set_launch_at_startup(new.launch_at_startup) {
                problems.push(format!("Could not change the startup setting: {e}"));
            }
        }
        let defaults_changed = !new.same_annotation_defaults(&self.settings);
        let tool_changed = new.default_tool != self.settings.default_tool;
        let was_warm = self.settings.keep_gpu_device;
        self.settings = new;
        if defaults_changed {
            self.tool_state.prefs = default_prefs(&self.settings);
        }
        if tool_changed {
            self.tool_state.last_tool = self.settings.default_tool;
        }
        if defaults_changed || tool_changed {
            let _ = write_atomic(&self.state_path, &self.tool_state.to_toml());
        }
        if !self.settings.keep_gpu_device && self.active.is_none() {
            self.surface = None;
            self.gpu = None;
        } else if self.settings.keep_gpu_device && !was_warm {
            unsafe {
                let _ = PostMessageW(Some(self.main), WM_APP_WARM, WPARAM(0), LPARAM(0));
            }
        }
        self.diag.enabled = self.settings.diagnostics || self.bench.is_some();
        self.register_hotkeys(false);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n"))
        }
    }

    /// Validate the settings form, then save and apply it. `Err` carries a
    /// message to show (the window stays open).
    fn apply_from_ui(&mut self) -> Result<(), String> {
        let Some(ui) = &self.settings_ui else {
            return Ok(());
        };
        let new = match ui.read(&self.settings) {
            Ok(s) => s,
            Err((page, ctl, msg)) => {
                if let Some(ui) = &mut self.settings_ui {
                    ui.focus_error(page, ctl);
                }
                return Err(msg);
            }
        };
        self.apply_settings(new)?;
        let st = self.hotkey_states();
        if let Some(ui) = &mut self.settings_ui {
            ui.set_hotkey_status(st);
            if let Some(i) = st.iter().position(|s| *s == HotkeyState::InUse) {
                let ctl = ui.hotkey_edit(i);
                ui.focus_error(1, ctl);
                return Err("Settings were saved, but a shortcut is already used by another application. It is marked on the Shortcuts page; please choose a different one.".into());
            }
        }
        Ok(())
    }

    fn open_settings(&mut self) {
        if let Some(ui) = &self.settings_ui {
            unsafe {
                if IsIconic(ui.hwnd).as_bool() {
                    let _ = ShowWindow(ui.hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(ui.hwnd);
            }
            return;
        }
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }
            .map(Into::into)
            .unwrap_or_default();
        match SettingsUi::create(hinst, &self.settings, self.hotkey_states()) {
            Ok(ui) => {
                ui.set_perf(&self.perf_text());
                self.settings_ui = Some(ui);
            }
            Err(e) => self.notify(
                "MercIt",
                &format!("Could not open settings: {e}"),
                Severity::Error,
            ),
        }
    }

    fn perf_text(&self) -> String {
        let backend = match (&self.gpu, self.settings.capture_backend) {
            (_, CaptureBackend::Gdi) => "GDI (selected in settings)".to_string(),
            (Some(g), _) if g.covers_all_outputs => {
                format!("DXGI desktop duplication, {} monitor(s)", g.outputs.len())
            }
            (Some(_), _) => "GDI (monitors on several graphics adapters)".to_string(),
            (None, _) => "graphics device not created yet".to_string(),
        };
        let or_dash = |s: &str| {
            if s.is_empty() {
                "-".to_string()
            } else {
                s.to_string()
            }
        };
        format!(
            "Capture method: {backend}\nLast capture: {}\nLast export: {}\nMemory now: {}",
            or_dash(&self.diag.last_capture),
            or_dash(&self.diag.last_export),
            memory().summary()
        )
    }

    fn feedback_sound(&self) {
        if self.settings.play_sound {
            unsafe {
                let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_OK);
            }
        }
    }

    fn shutdown(&mut self) {
        self.end_session(false);
        for (mode, _) in self.hotkeys() {
            unsafe {
                let _ = UnregisterHotKey(Some(self.main), mode as i32 + 1);
            }
        }
        self.settings_ui = None;
        self.tray = None;
        self.surface = None;
        self.gpu = None;
    }

    // ----- capture session lifecycle -----

    fn start_capture(&mut self, mode: Mode, started: Instant) {
        if self.active.is_some() {
            return; // ignore repeated activation while a session is open
        }
        let mut tl = Timeline::starting_at(started);
        let fg = unsafe { GetForegroundWindow() };
        let prev = if fg == self.main || fg.0.is_null() {
            self.last_external_foreground
        } else {
            fg
        };

        let mut dxgi = None;
        if self.settings.capture_backend == CaptureBackend::Auto && self.ensure_gpu().is_some() {
            let gpu = self.gpu.as_ref().expect("ensured");
            match capture::capture_dxgi(gpu) {
                Ok(c) => dxgi = Some(c),
                Err(e) => self
                    .diag
                    .log(&format!("DXGI capture unavailable, using GDI: {e}")),
            }
        }
        let capture = match dxgi.map(Ok).unwrap_or_else(capture::capture_gdi) {
            Ok(c) => c,
            Err(e) => {
                self.notify(
                    "Capture failed",
                    &format!("The screen could not be captured: {e}"),
                    Severity::Error,
                );
                return;
            }
        };
        tl.mark("captured");
        let monitors = capture::monitors(capture.origin);

        let gfx = self.gfx.clone();
        let mut session = Session::new(
            capture.bounds(),
            monitors,
            if self.settings.remember_last_tool {
                self.tool_state.last_tool
            } else {
                self.settings.default_tool
            },
            self.tool_state.prefs.clone(),
            self.settings.tool_keys.clone(),
            Box::new(move |t, s| gfx.measure(t, s)),
        );
        session.show_toolbar = self.settings.show_toolbar;
        let cp = system::cursor_pos();
        session.cursor = PointF::new(
            (cp.x - capture.origin.0) as f32,
            (cp.y - capture.origin.1) as f32,
        );
        match mode {
            Mode::Region => {}
            Mode::Monitor => session.preselect(capture.to_image(system::cursor_monitor_rect())),
            Mode::Desktop => session.preselect(capture.bounds()),
            Mode::Window => match system::window_rect(prev) {
                Some(r) => session.preselect(capture.to_image(r)),
                None => session.preselect(capture.to_image(system::cursor_monitor_rect())),
            },
        }

        let (w, h) = (capture.width, capture.height);
        unsafe {
            let _ = SetWindowPos(
                self.overlay,
                Some(HWND_TOPMOST),
                capture.origin.0,
                capture.origin.1,
                w as i32,
                h as i32,
                SWP_NOACTIVATE,
            );
        }
        self.active = Some(Active {
            session,
            capture,
            base: None,
            prev_foreground: prev,
            timeline: tl,
            mode,
            tooltip: false,
            in_dialog: false,
        });
        if let Err(e) = self.ensure_gpu_resources() {
            self.notify(
                "Capture failed",
                &format!("Could not prepare the overlay: {e}"),
                Severity::Error,
            );
            self.end_session(false);
            return;
        }
        self.mark("gpu ready");

        // Show the window cloaked, present the first frame, then uncloak, so the
        // user never sees an empty or stale overlay.
        unsafe {
            let cloak: BOOL = true.into();
            let _ =
                DwmSetWindowAttribute(self.overlay, DWMWA_CLOAK, &cloak as *const _ as *const _, 4);
            let _ = ShowWindow(self.overlay, SW_SHOW);
        }
        self.render();
        self.mark("first frame");
        unsafe {
            let cloak: BOOL = false.into();
            let _ =
                DwmSetWindowAttribute(self.overlay, DWMWA_CLOAK, &cloak as *const _ as *const _, 4);
            let _ = SetForegroundWindow(self.overlay);
            let _ = SetFocus(Some(self.overlay));
        }
        self.mark("visible");
    }

    fn mark(&mut self, name: &'static str) {
        if let Some(a) = &mut self.active {
            a.timeline.mark(name);
        }
    }

    /// The persistent graphics device, recreated after device loss or a
    /// display configuration change.
    fn ensure_gpu(&mut self) -> Option<&Gpu> {
        if self.gpu.as_ref().is_some_and(|g| g.is_lost()) {
            self.surface = None;
            self.gpu = None;
        }
        if self.gpu.is_none() {
            match Gpu::new(&self.gfx) {
                Ok(g) => self.gpu = Some(g),
                Err(e) => debug_log(&format!("graphics device: {e}")),
            }
        }
        self.gpu.as_ref()
    }

    fn ensure_gpu_resources(&mut self) -> windows::core::Result<()> {
        if self.active.is_none() {
            return Ok(());
        }
        if self.ensure_gpu().is_none() {
            return Err(windows::core::Error::new(E_FAIL, "no graphics device"));
        }
        let (Some(active), Some(gpu)) = (&mut self.active, &self.gpu) else {
            return Ok(());
        };
        let (w, h) = (active.capture.width, active.capture.height);
        let max = unsafe { gpu.dc.GetMaximumBitmapSize() };
        if w > max || h > max {
            return Err(windows::core::Error::new(
                E_FAIL,
                format!("desktop {w}x{h} exceeds the GPU bitmap limit {max}"),
            ));
        }
        if self.surface.is_none() {
            let swap = gpu.swap_target(self.overlay, w, h)?;
            let surface = Surface::new(gpu.dc.cast()?)?;
            self.surface = Some(OverlaySurface { swap, surface });
        }
        if active.base.is_none() {
            active.base = Some(active.capture.gpu_bitmap(gpu)?);
        }
        Ok(())
    }

    fn render(&mut self) {
        if self.active.is_none() {
            return;
        }
        if let Err(e) = self.ensure_gpu_resources() {
            debug_log(&format!("gpu resources: {e}"));
            self.end_session(false);
            return;
        }
        let light = !system::dark_mode(self.settings.theme);
        let (Some(active), Some(s), Some(gpu)) = (&mut self.active, &mut self.surface, &self.gpu)
        else {
            return;
        };
        let Some(base) = active.base.clone() else {
            return;
        };
        let live: Vec<u64> = active
            .session
            .doc
            .items
            .iter()
            .map(|a| a.id)
            .chain(active.session.draft.iter().map(|d| d.id))
            .collect();
        s.surface.retain_effects(&live);
        let frame = scene::Frame {
            base: &base,
            img: &active.capture,
            session: &active.session,
            palette: if light { LIGHT } else { DARK },
            tooltip: active.tooltip,
        };
        unsafe { gpu.dc.SetTarget(&s.swap.target) };
        s.surface.begin();
        let drawn = scene::draw(&self.gfx, &mut s.surface, &frame);
        let ended = s.surface.end();
        unsafe { gpu.dc.SetTarget(None::<&ID2D1Image>) };
        let presented = s.swap.present();
        if let Err(e) = drawn.and(ended).and(presented) {
            debug_log(&format!("render error: {e}"));
            if e.code() == D2DERR_RECREATE_TARGET || gpu.is_lost() {
                // Device lost (driver update, GPU reset): the frozen frame
                // lived on that device, so end the session cleanly.
                self.end_session(false);
                self.surface = None;
                self.gpu = None;
                self.notify(
                    "Capture cancelled",
                    "The graphics device was reset. Please capture again.",
                    Severity::Warning,
                );
            }
        }
    }

    /// Close the overlay, free the screenshot, restore focus.
    fn end_session(&mut self, restore_focus: bool) {
        let Some(mut active) = self.active.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(self.overlay), TIMER_TOOLTIP);
            let _ = ReleaseCapture();
            let _ = ShowWindow(self.overlay, SW_HIDE);
        }
        self.surface = None; // swap chain + effect bitmaps
        if restore_focus && is_window(active.prev_foreground) {
            unsafe {
                let _ = SetForegroundWindow(active.prev_foreground);
            }
        }
        // Remember tool choices for next time.
        let new_state = ToolState {
            last_tool: active.session.tool,
            prefs: active.session.prefs.clone(),
        };
        if new_state != self.tool_state {
            self.tool_state = new_state;
            let _ = write_atomic(&self.state_path, &self.tool_state.to_toml());
        }
        let summary = format!(
            "{} ({:?}): {}",
            active.mode.label(),
            active.capture.backend,
            active.timeline.summary()
        );
        active.base = None;
        drop(active); // frees the screenshot (GPU bitmap, CPU copy or DIB)
        if self.settings.keep_gpu_device {
            if let Some(g) = &self.gpu {
                g.trim();
            }
        } else {
            self.gpu = None;
        }
        {
            // Shrink the hidden overlay so DWM drops its full-desktop surface.
            unsafe {
                let _ = SetWindowPos(
                    self.overlay,
                    None,
                    0,
                    0,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_HIDEWINDOW,
                );
            }
        }
        self.diag.last_capture = summary.clone();
        self.diag.log(&summary);
        if self.diag.enabled {
            let m = memory().summary();
            self.diag.log(&format!("after session: {m}"));
        }
    }

    fn handle_outcome(&mut self, o: Outcome) {
        match o {
            Outcome::Nothing => {}
            Outcome::Redraw => unsafe {
                let _ = InvalidateRect(Some(self.overlay), None, false);
            },
            Outcome::Command(Command::Cancel) => self.end_session(true),
            Outcome::Command(Command::Copy) => self.copy_and_close(),
            Outcome::Command(Command::Save) => unsafe {
                let _ = PostMessageW(Some(self.overlay), WM_APP_SAVE, WPARAM(0), LPARAM(0));
            },
        }
    }

    fn flatten(&mut self) -> Option<crate::image::Image> {
        let active = self.active.as_mut()?;
        active.session.commit_text();
        let sel = active.session.selection;
        match export::flatten(&self.gfx, &active.capture, sel, &active.session.doc.items) {
            Ok(img) => Some(img),
            Err(e) => {
                self.notify("Export failed", &format!("{e}"), Severity::Error);
                None
            }
        }
    }

    fn copy_and_close(&mut self) {
        if self
            .active
            .as_ref()
            .is_none_or(|a| a.session.phase != Phase::Annotating)
        {
            return;
        }
        let mut et = Timeline::new();
        let Some(img) = self.flatten() else { return };
        et.mark("flattened");
        let png = if self.settings.clipboard_png {
            export::encode(&self.gfx, &img, ImageFormat::Png, 100).ok()
        } else {
            None
        };
        if png.is_some() {
            et.mark("png encoded");
        }
        let result = clipboard::set_image(self.main, &img, png.as_deref());
        et.mark("clipboard set");
        // Close first so the user returns to their app immediately.
        self.end_session(true);
        match result {
            Ok(()) => {
                self.feedback_sound();
                if self.settings.auto_save {
                    self.auto_save(&img, png.as_deref());
                } else if self.settings.notifications {
                    self.notify(
                        "Copied",
                        &format!(
                            "{} \u{00D7} {} image copied to the clipboard.",
                            img.width, img.height
                        ),
                        Severity::Info,
                    );
                }
            }
            Err(e) => self.notify(
                "Copy failed",
                &format!("The clipboard is unavailable: {e}"),
                Severity::Error,
            ),
        }
        let summary = format!("export {}x{}: {}", img.width, img.height, et.summary());
        self.diag.last_export = summary.clone();
        self.diag.log(&summary);
        if let Some(b) = &mut self.bench {
            b.exports.push(et);
        }
    }

    fn default_file(&self, w: u32, h: u32) -> (PathBuf, String) {
        let dir = export::default_save_dir(&self.settings.save_directory);
        let base = format_pattern(&self.settings.filename_pattern, &now(), w, h);
        (dir, base)
    }

    fn auto_save(&mut self, img: &crate::image::Image, png: Option<&[u8]>) {
        let (dir, base) = self.default_file(img.width, img.height);
        let ext = self.settings.format.extension();
        let name = unique_name(&base, ext, |n| dir.join(n).exists());
        let path = dir.join(name);
        match self.write_image(&path, img, png) {
            Ok(()) => {
                if self.settings.notifications {
                    self.notify(
                        "Saved",
                        &format!("Copied and saved to {}", path.display()),
                        Severity::Info,
                    );
                }
            }
            Err(e) => self.notify(
                "Save failed",
                &format!("{}: {e}", path.display()),
                Severity::Error,
            ),
        }
    }

    fn write_image(
        &self,
        path: &Path,
        img: &crate::image::Image,
        png: Option<&[u8]>,
    ) -> Result<(), String> {
        let fmt = export::format_for_path(path);
        let bytes = match (fmt, png) {
            (ImageFormat::Png, Some(p)) => p.to_vec(),
            _ => export::encode(&self.gfx, img, fmt, self.settings.jpeg_quality)
                .map_err(|e| e.to_string())?,
        };
        export::write_file(path, &bytes).map_err(|e| e.to_string())
    }

    fn about_text(&self) -> String {
        let hk = |h: Option<HotkeySpec>| h.map(|h| h.to_string()).unwrap_or_else(|| "none".into());
        format!(
            "MercIt {}\nFast screen capture and annotation.\n\nRegion: {}\nMonitor: {}\nWindow: {}\n\nNo telemetry, no network access.\nSettings: {}\n\nLast capture: {}\nLast export: {}\nMemory: {}",
            env!("CARGO_PKG_VERSION"),
            hk(self.settings.hotkey_region),
            hk(self.settings.hotkey_monitor),
            hk(self.settings.hotkey_window),
            self.settings_path.display(),
            if self.diag.last_capture.is_empty() { "-" } else { &self.diag.last_capture },
            if self.diag.last_export.is_empty() { "-" } else { &self.diag.last_export },
            memory().summary(),
        )
    }

    // ----- benchmark (--bench N): drives real capture sessions end to end -----

    fn bench_tick(&mut self) {
        let Some(b) = &mut self.bench else { return };
        if b.idle_before.is_empty() {
            b.idle_before = memory().summary();
        }
        match b.step {
            0 => {
                b.step = 1;
                unsafe {
                    let _ = PostMessageW(Some(self.main), WM_APP_BENCH, WPARAM(0), LPARAM(0));
                }
            }
            _ => {
                // Simulate: pick a region, blur part of it, redact part, copy.
                b.step = 0;
                if let Some(a) = &mut self.active {
                    let s = &mut a.session;
                    let m = s.monitors.first().map(|m| m.rect).unwrap_or(s.bounds);
                    let (cx, cy) = m.center();
                    s.preselect(RectI::new(cx - 400, cy - 300, cx + 400, cy + 300));
                    let mods = Mods::default();
                    for (tool, a0, a1) in [
                        (Tool::Blur, (cx - 350, cy - 250), (cx - 50, cy - 50)),
                        (Tool::Redact, (cx + 50, cy + 50), (cx + 350, cy + 250)),
                        (Tool::Arrow, (cx - 300, cy + 200), (cx + 100, cy - 100)),
                    ] {
                        s.set_tool(tool);
                        s.on_left_down(PointF::new(a0.0 as f32, a0.1 as f32), mods);
                        s.on_mouse_move(PointF::new(a1.0 as f32, a1.1 as f32), mods);
                        s.on_left_up(PointF::new(a1.0 as f32, a1.1 as f32), mods);
                    }
                }
                self.render();
                if let Some(a) = &self.active {
                    let tl = a.timeline.clone();
                    if let Some(b) = &mut self.bench {
                        b.captures.push(tl);
                    }
                }
                self.copy_and_close();
                let done = {
                    let b = self.bench.as_mut().expect("bench");
                    b.remaining -= 1;
                    b.remaining == 0
                };
                if done {
                    self.bench_finish();
                }
            }
        }
    }

    fn bench_finish(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.main), TIMER_BENCH);
        }
        let Some(b) = self.bench.take() else { return };
        let mut out = format!(
            "MercIt benchmark: {} capture sessions (release={})\nidle before: {}\nidle after:  {}\n\n",
            b.total,
            !cfg!(debug_assertions),
            b.idle_before,
            memory().summary()
        );
        out += &stats("capture (from hotkey)", &b.captures);
        out += &stats("export (from Enter)", &b.exports);
        self.diag.log(&out);
        if let Some(p) = &b.out {
            let _ = std::fs::write(p, &out);
        }
        unsafe { PostQuitMessage(0) };
    }
}

fn stats(title: &str, tls: &[Timeline]) -> String {
    let mut names: Vec<&'static str> = Vec::new();
    for t in tls {
        for (n, _) in &t.marks {
            if !names.contains(n) {
                names.push(n);
            }
        }
    }
    let mut s = format!("{title}:\n");
    for n in names {
        let mut v: Vec<f64> = tls
            .iter()
            .filter_map(|t| {
                t.marks
                    .iter()
                    .find(|(m, _)| *m == n)
                    .map(|(_, d)| d.as_secs_f64() * 1000.0)
            })
            .collect();
        v.sort_by(|a, b| a.total_cmp(b));
        if v.is_empty() {
            continue;
        }
        let med = v[v.len() / 2];
        s += &format!(
            "  {n:<16} min {:>7.1} ms   median {:>7.1} ms   max {:>7.1} ms\n",
            v[0],
            med,
            v[v.len() - 1]
        );
    }
    s + "\n"
}

fn now() -> Timestamp {
    let t = unsafe { GetLocalTime() };
    Timestamp {
        year: t.wYear,
        month: t.wMonth,
        day: t.wDay,
        hour: t.wHour,
        minute: t.wMinute,
        second: t.wSecond,
        millis: t.wMilliseconds,
    }
}

// ----- tray menu -----

fn show_tray_menu(main: HWND) {
    let info = with_app(|app| {
        let hk = |h: Option<HotkeySpec>| h.map(|h| format!("\t{h}")).unwrap_or_default();
        (
            hk(app.settings.hotkey_region),
            hk(app.settings.hotkey_monitor),
            hk(app.settings.hotkey_window),
            hk(app.settings.hotkey_desktop),
        )
    });
    let Some((r, m, wnd, d)) = info else {
        return;
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg != main {
            with_app(|app| app.last_external_foreground = fg);
        }
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |id: usize, text: &str, flags: MENU_ITEM_FLAGS| {
            let t = WideString::new(text);
            let _ = AppendMenuW(menu, MF_STRING | flags, id, t.pcwstr());
        };
        add(MENU_REGION, &format!("Capture &region{r}"), MF_DEFAULT);
        add(
            MENU_MONITOR,
            &format!("Capture current &monitor{m}"),
            MENU_ITEM_FLAGS(0),
        );
        add(
            MENU_WINDOW,
            &format!("Capture active &window{wnd}"),
            MENU_ITEM_FLAGS(0),
        );
        add(
            MENU_DESKTOP,
            &format!("Capture entire &desktop{d}"),
            MENU_ITEM_FLAGS(0),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(MENU_SETTINGS, "&Settings...", MENU_ITEM_FLAGS(0));
        add(MENU_FOLDER, "Open save &folder", MENU_ITEM_FLAGS(0));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(MENU_ABOUT, "&About MercIt", MENU_ITEM_FLAGS(0));
        add(MENU_EXIT, "E&xit", MENU_ITEM_FLAGS(0));
        let pt = system::cursor_pos();
        let _ = SetForegroundWindow(main);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            main,
            None,
        );
        let _ = PostMessageW(Some(main), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        run_menu_command(main, cmd.0 as usize);
    }
}

fn run_menu_command(main: HWND, cmd: usize) {
    let post_capture = |mode: Mode| unsafe {
        let _ = PostMessageW(Some(main), WM_APP_CAPTURE, WPARAM(mode as usize), LPARAM(0));
    };
    match cmd {
        MENU_REGION => post_capture(Mode::Region),
        MENU_MONITOR => post_capture(Mode::Monitor),
        MENU_WINDOW => post_capture(Mode::Window),
        MENU_DESKTOP => post_capture(Mode::Desktop),
        MENU_SETTINGS => {
            with_app(|a| a.open_settings());
        }
        MENU_FOLDER => {
            if let Some(p) = with_app(|a| export::default_save_dir(&a.settings.save_directory)) {
                system::open_folder(&p);
            }
        }
        MENU_ABOUT => {
            if let Some(text) = with_app(|a| a.about_text()) {
                let t = WideString::new(&text);
                unsafe {
                    MessageBoxW(
                        Some(main),
                        t.pcwstr(),
                        w!("About MercIt"),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
            }
        }
        MENU_EXIT => unsafe {
            let _ = DestroyWindow(main);
        },
        _ => {}
    }
}

// ----- window procedures -----

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            let t = Instant::now();
            let mode = Mode::from(wp.0.saturating_sub(1));
            with_app(|a| a.start_capture(mode, t));
            LRESULT(0)
        }
        WM_APP_CAPTURE => {
            let t = Instant::now();
            with_app(|a| a.start_capture(Mode::from(wp.0), t));
            LRESULT(0)
        }
        WM_TRAY => {
            match (lp.0 as u32) & 0xFFFF {
                WM_LBUTTONUP => {
                    let t = Instant::now();
                    with_app(|a| {
                        let mode = match a.settings.tray_click {
                            CaptureAction::Region => Mode::Region,
                            CaptureAction::Monitor => Mode::Monitor,
                            CaptureAction::Window => Mode::Window,
                            CaptureAction::Desktop => Mode::Desktop,
                        };
                        a.start_capture(mode, t)
                    });
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_BENCH => {
            with_app(|a| a.bench_tick());
            LRESULT(0)
        }
        WM_APP_SETTINGS => {
            with_app(|a| a.open_settings());
            LRESULT(0)
        }
        WM_APP_WARM => {
            with_app(|a| {
                let t = Instant::now();
                if a.settings.keep_gpu_device && a.ensure_gpu().is_some() {
                    let msg = format!(
                        "graphics device ready in {:.1}ms, {}",
                        t.elapsed().as_secs_f64() * 1000.0,
                        memory().summary()
                    );
                    a.diag.log(&msg);
                }
            });
            LRESULT(0)
        }
        WM_APP_BENCH => {
            let t = Instant::now();
            with_app(|a| a.start_capture(Mode::Region, t));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            // Geometry changed: cancel any open session and re-enumerate outputs.
            with_app(|a| {
                a.end_session(false);
                a.gpu = None;
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let tb = with_app(|a| a.taskbar_created).unwrap_or(0);
            if tb != 0 && msg == tb {
                with_app(|a| {
                    if let Some(t) = &a.tray {
                        t.add();
                    }
                });
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}

fn mods_now() -> Mods {
    unsafe {
        Mods {
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

fn map_key(vk: u32) -> Option<Key> {
    let k = VIRTUAL_KEY(vk as u16);
    Some(match k {
        VK_ESCAPE => Key::Escape,
        VK_RETURN => Key::Enter,
        VK_DELETE => Key::Delete,
        VK_BACK => Key::Back,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_OEM_PLUS | VK_ADD => Key::Plus,
        VK_OEM_MINUS | VK_SUBTRACT => Key::Minus,
        _ if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) => {
            Key::Char(vk as u8 as char)
        }
        _ => return None,
    })
}

fn cursor_for(kind: CursorKind) -> PCWSTR {
    match kind {
        CursorKind::Cross => IDC_CROSS,
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Move => IDC_SIZEALL,
        CursorKind::SizeNwse => IDC_SIZENWSE,
        CursorKind::SizeNesw => IDC_SIZENESW,
        CursorKind::SizeWe => IDC_SIZEWE,
        CursorKind::SizeNs => IDC_SIZENS,
        CursorKind::IBeam => IDC_IBEAM,
    }
}

fn set_cursor(kind: CursorKind) {
    unsafe {
        if let Ok(c) = LoadCursorW(None, cursor_for(kind)) {
            SetCursor(Some(c));
        }
    }
}

/// Forward a mouse/keyboard event to the session and act on the outcome.
fn session_event(hwnd: HWND, f: impl FnOnce(&mut Session) -> Outcome) {
    with_app(|app| {
        let Some(active) = &mut app.active else {
            return;
        };
        let prev_hover = active.session.hover;
        let outcome = f(&mut active.session);
        if active.session.hover != prev_hover {
            active.tooltip = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TOOLTIP);
                if active.session.hover.is_some() {
                    SetTimer(Some(hwnd), TIMER_TOOLTIP, 450, None);
                }
            }
        }
        let kind = active.session.cursor_kind();
        set_cursor(kind);
        app.handle_outcome(outcome);
    });
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let point = || {
        let (x, y) = lparam_point(lp.0);
        PointF::new(x as f32, y as f32)
    };
    match msg {
        WM_PAINT => {
            let handled = with_app(|a| {
                if a.active.is_some()
                    && !a
                        .active
                        .as_ref()
                        .is_some_and(|x| x.timeline.has("interactive"))
                {
                    a.render();
                    a.mark("interactive");
                } else {
                    a.render();
                }
            });
            if handled.is_none() {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let _ = ValidateRect(Some(hwnd), None);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if (lp.0 as u32 & 0xFFFF) == HTCLIENT {
                if let Some(kind) =
                    with_app(|a| a.active.as_ref().map(|x| x.session.cursor_kind())).flatten()
                {
                    set_cursor(kind);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSEMOVE => {
            let p = point();
            session_event(hwnd, |s| s.on_mouse_move(p, mods_now()));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let p = point();
            SetCapture(hwnd);
            session_event(hwnd, |s| s.on_left_down(p, mods_now()));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let p = point();
            let _ = ReleaseCapture();
            session_event(hwnd, |s| s.on_left_up(p, mods_now()));
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let p = point();
            session_event(hwnd, |s| s.on_double_click(p));
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let _ = ReleaseCapture();
            session_event(hwnd, |s| s.on_right_down());
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(k) = map_key(wp.0 as u32) {
                session_event(hwnd, |s| s.on_key(k, mods_now()));
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp.0 as u32) {
                session_event(hwnd, |s| s.on_char(c));
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_TOOLTIP => {
            let _ = KillTimer(Some(hwnd), TIMER_TOOLTIP);
            with_app(|a| {
                if let Some(x) = &mut a.active {
                    x.tooltip = x.session.hover.is_some();
                }
            });
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_APP_SAVE => {
            save_flow(hwnd);
            LRESULT(0)
        }
        WM_APP_CANCEL => {
            with_app(|a| {
                if a.active.as_ref().is_some_and(|x| !x.in_dialog) {
                    a.end_session(false);
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATEAPP => {
            // Switching to another app (Alt+Tab, Win+D, lock screen) must never
            // leave a topmost overlay behind.
            if wp.0 == 0 {
                let _ = PostMessageW(Some(hwnd), WM_APP_CANCEL, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_DPICHANGED => LRESULT(0), // geometry is managed explicitly in physical pixels
        WM_DISPLAYCHANGE => {
            let _ = PostMessageW(Some(hwnd), WM_APP_CANCEL, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_CLOSE => {
            with_app(|a| a.end_session(false));
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ----- settings window -----

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as u16 as i16 as i32;
            let code = ((wp.0 >> 16) & 0xFFFF) as u32;
            settings_command(hwnd, id, code, HWND(lp.0 as *mut _));
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut _);
            let ctl = HWND(lp.0 as *mut _);
            let brush = match with_app(|a| {
                a.settings_ui
                    .as_ref()
                    .and_then(|u| u.ctl_color(msg, hdc, ctl))
            }) {
                Some(b) => b,
                // App state busy (re-entrant paint): never fall back to white.
                None => settings_ui::fallback_ctl_color(msg, hdc),
            };
            match brush {
                Some(b) => LRESULT(b.0 as isize),
                None => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
        WM_ERASEBKGND => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wp.0 as *mut _);
            if settings_ui::erase_background(hwnd, hdc) {
                LRESULT(1)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_NOTIFY => {
            let hdr = &*(lp.0 as *const windows::Win32::UI::Controls::NMHDR);
            if hdr.code == windows::Win32::UI::Controls::NM_CUSTOMDRAW {
                let cd = &*(lp.0 as *const windows::Win32::UI::Controls::NMCUSTOMDRAW);
                if let Some(r) =
                    with_app(|a| a.settings_ui.as_ref().and_then(|u| u.custom_draw(cd))).flatten()
                {
                    return r;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETTINGCHANGE => {
            // Follow Windows' light/dark switch when the theme is "Follow Windows".
            let area = if lp.0 != 0 {
                windows::core::PCWSTR(lp.0 as *const u16)
                    .to_string()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            if area == "ImmersiveColorSet" {
                with_app(|a| {
                    let dark = system::dark_mode(
                        a.settings_ui
                            .as_ref()
                            .map(|u| u.selected_theme())
                            .unwrap_or(a.settings.theme),
                    );
                    if let Some(u) = &mut a.settings_ui {
                        if u.is_dark() != dark {
                            u.set_dark(dark);
                        }
                    }
                });
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xFFFF) as u32;
            let ready = with_app(|a| {
                if let Some(u) = &mut a.settings_ui {
                    u.rescale(dpi);
                    true
                } else {
                    false
                }
            });
            if ready != Some(true) {
                // Still being created: its size is already right for this DPI.
                return LRESULT(0);
            }
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            LRESULT(0)
        }
        WM_SIZE => {
            with_app(|a| {
                if let Some(u) = &a.settings_ui {
                    u.layout();
                }
            });
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lp.0 as *mut MINMAXINFO);
            let (w, h) = settings_ui::min_track_size(hwnd);
            mmi.ptMinTrackSize = POINT { x: w, y: h };
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let ui = with_app(|a| a.settings_ui.take()).flatten();
            drop(ui);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn settings_message(hwnd: HWND, text: &str, icon: MESSAGEBOX_STYLE) {
    let t = WideString::new(text);
    unsafe {
        MessageBoxW(Some(hwnd), t.pcwstr(), w!("MercIt Settings"), MB_OK | icon);
    }
}

fn settings_command(hwnd: HWND, id: i32, code: u32, ctl: HWND) {
    use settings_ui::*;
    let close = || unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    };
    match id {
        ID_NAV if code == LBN_SELCHANGE => {
            let sel = unsafe { SendMessageW(ctl, LB_GETCURSEL, None, None).0 };
            with_app(|a| {
                let perf = a.perf_text();
                if let Some(u) = &mut a.settings_ui {
                    u.show_page(sel.clamp(0, 4) as usize);
                    u.set_perf(&perf);
                }
            });
        }
        x if x == IDOK.0 || x == ID_APPLY => match with_app(|a| a.apply_from_ui()) {
            Some(Ok(())) => {
                if x == IDOK.0 {
                    close();
                }
            }
            Some(Err(msg)) => settings_message(hwnd, &msg, MB_ICONWARNING),
            None => {}
        },
        x if x == IDCANCEL.0 => close(),
        x if (ID_COLOR0..ID_COLOR0 + 3).contains(&x) => {
            let i = (x - ID_COLOR0) as usize;
            let Some(cur) = with_app(|a| a.settings_ui.as_ref().map(|u| u.color(i))).flatten()
            else {
                return;
            };
            if let Some(c) = pick_color(hwnd, cur) {
                with_app(|a| {
                    if let Some(u) = &mut a.settings_ui {
                        u.set_color(i, c);
                    }
                });
            }
        }
        ID_BROWSE => {
            let Some(cur) = with_app(|a| {
                a.settings_ui
                    .as_ref()
                    .map(|u| export::default_save_dir(&u.save_dir_text()))
            })
            .flatten() else {
                return;
            };
            if let Some(p) = export::pick_folder(hwnd, &cur) {
                with_app(|a| {
                    if let Some(u) = &a.settings_ui {
                        u.set_save_dir(&p.to_string_lossy());
                    }
                });
            }
        }
        ID_OPEN_FOLDER => {
            if let Some(Some(p)) = with_app(|a| {
                a.settings_ui
                    .as_ref()
                    .map(|u| export::default_save_dir(&u.save_dir_text()))
            }) {
                system::open_folder(&p);
            }
        }
        ID_RESET_KEYS => {
            with_app(|a| {
                if let Some(u) = &mut a.settings_ui {
                    u.load_keys(&Settings::default());
                }
            });
        }
        ID_RESET_ALL => {
            let t = WideString::new("Restore all settings to their defaults?\n\nNothing is saved until you click OK or Apply.");
            let r = unsafe {
                MessageBoxW(
                    Some(hwnd),
                    t.pcwstr(),
                    w!("MercIt Settings"),
                    MB_YESNO | MB_ICONQUESTION,
                )
            };
            if r == IDYES {
                with_app(|a| {
                    if let Some(u) = &mut a.settings_ui {
                        u.load(&Settings::default());
                    }
                });
            }
        }
        ID_OPEN_LOG => {
            if let Some(p) = with_app(|a| a.diag.path.clone()) {
                if p.exists() {
                    system::open_with_notepad(&p);
                } else {
                    settings_message(hwnd, "No diagnostics have been written yet. Turn on diagnostics, click Apply, then capture something.", MB_ICONINFORMATION);
                }
            }
        }
        ID_EDIT_FILE => {
            if let Some(p) = with_app(|a| a.settings_path.clone()) {
                system::open_with_notepad(&p);
            }
        }
        ID_RELOAD_FILE => {
            with_app(|a| {
                a.reload_settings();
                let st = a.hotkey_states();
                let s = a.settings.clone();
                if let Some(u) = &mut a.settings_ui {
                    u.load(&s);
                    u.set_hotkey_status(st);
                }
            });
        }
        ID_PATTERN if code == EN_CHANGE => {
            with_app(|a| {
                if let Some(u) = &a.settings_ui {
                    u.update_preview();
                }
            });
        }
        _ if code == CBN_SELCHANGE => {
            with_app(|a| {
                if let Some(u) = &mut a.settings_ui {
                    u.update_preview();
                    // Preview the theme immediately; Cancel restores it on reopen.
                    if u.is_theme_combo(ctl) {
                        let dark = system::dark_mode(u.selected_theme());
                        if u.is_dark() != dark {
                            u.set_dark(dark);
                        }
                    }
                }
            });
        }
        _ => {}
    }
}

/// Save As: flatten first, run the modal dialog without holding the app
/// borrow, then write the file.
fn save_flow(overlay: HWND) {
    let prepared = with_app(|a| {
        if a.active
            .as_ref()
            .is_none_or(|x| x.session.phase != Phase::Annotating)
        {
            return None;
        }
        let img = a.flatten()?;
        let (dir, base) = a.default_file(img.width, img.height);
        if let Some(x) = &mut a.active {
            x.in_dialog = true;
        }
        Some((img, dir, base, a.settings.format))
    })
    .flatten();
    let Some((img, dir, base, format)) = prepared else {
        return;
    };
    let name = format!("{base}.{}", format.extension());
    let result = export::save_dialog(overlay, &dir, &name, format);
    with_app(|a| {
        if let Some(x) = &mut a.active {
            x.in_dialog = false;
        }
        match result {
            Ok(Some(path)) => match a.write_image(&path, &img, None) {
                Ok(()) => {
                    if a.settings.copy_after_save {
                        let png = export::encode(&a.gfx, &img, ImageFormat::Png, 100).ok();
                        let _ = clipboard::set_image(a.main, &img, png.as_deref());
                    }
                    a.end_session(true);
                    a.feedback_sound();
                    if a.settings.notifications {
                        a.notify(
                            "Saved",
                            &format!("Saved to {}", path.display()),
                            Severity::Info,
                        );
                    }
                }
                Err(e) => a.notify(
                    "Save failed",
                    &format!("{}: {e}", path.display()),
                    Severity::Error,
                ),
            },
            Ok(None) => {
                // Cancelled: keep annotating.
                unsafe {
                    let _ = SetForegroundWindow(overlay);
                    let _ = InvalidateRect(Some(overlay), None, false);
                }
            }
            Err(e) => a.notify("Save failed", &format!("{e}"), Severity::Error),
        }
    });
}
