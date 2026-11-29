//! User settings, stored as TOML under `%LOCALAPPDATA%\MercIt\settings.toml`.
//!
//! Loading never fails: missing files, unknown keys and invalid values fall back
//! to defaults, and parse problems are reported to the caller for display.

pub mod state;
pub mod toml;

use crate::annotation::{Color, Tool};
use crate::hotkey::HotkeySpec;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
        }
    }
}

/// What a capture trigger without its own mode (tray icon click) does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureAction {
    Region,
    Monitor,
    Window,
    Desktop,
}

impl CaptureAction {
    pub const ALL: [CaptureAction; 4] = [
        CaptureAction::Region,
        CaptureAction::Monitor,
        CaptureAction::Window,
        CaptureAction::Desktop,
    ];
    pub fn id(self) -> &'static str {
        match self {
            CaptureAction::Region => "region",
            CaptureAction::Monitor => "monitor",
            CaptureAction::Window => "window",
            CaptureAction::Desktop => "desktop",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            CaptureAction::Region => "Capture a region",
            CaptureAction::Monitor => "Capture the current monitor",
            CaptureAction::Window => "Capture the active window",
            CaptureAction::Desktop => "Capture the entire desktop",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureBackend {
    Auto,
    Gdi,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    // [general]
    pub launch_at_startup: bool,
    pub theme: Theme,
    pub notifications: bool,
    pub play_sound: bool,
    pub tray_click: CaptureAction,
    pub show_toolbar: bool,
    pub default_tool: Tool,
    pub remember_last_tool: bool,
    // [hotkeys]
    pub hotkey_region: Option<HotkeySpec>,
    pub hotkey_monitor: Option<HotkeySpec>,
    pub hotkey_window: Option<HotkeySpec>,
    pub hotkey_desktop: Option<HotkeySpec>,
    // [tool_keys]
    pub tool_keys: HashMap<Tool, char>,
    // [annotation]
    pub color: Color,
    pub stroke_width: f32,
    pub highlighter_color: Color,
    pub highlighter_width: f32,
    pub redact_color: Color,
    pub blur_radius: u32,
    pub pixelate_block: u32,
    pub text_size: f32,
    pub remember_tool_settings: bool,
    // [output]
    pub format: ImageFormat,
    pub save_directory: String,
    pub filename_pattern: String,
    pub auto_save: bool,
    pub copy_after_save: bool,
    pub jpeg_quality: u8,
    pub clipboard_png: bool,
    // [advanced]
    pub capture_backend: CaptureBackend,
    pub keep_gpu_device: bool,
    pub diagnostics: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch_at_startup: false,
            theme: Theme::System,
            notifications: false,
            play_sound: false,
            tray_click: CaptureAction::Region,
            show_toolbar: true,
            default_tool: Tool::Rect,
            remember_last_tool: true,
            hotkey_region: HotkeySpec::parse("Ctrl+Shift+S").ok(),
            hotkey_monitor: HotkeySpec::parse("Ctrl+Shift+F").ok(),
            hotkey_window: HotkeySpec::parse("Ctrl+Shift+W").ok(),
            hotkey_desktop: None,
            tool_keys: Tool::ALL.iter().map(|t| (*t, t.default_key())).collect(),
            color: Color::rgb(0xE8, 0x11, 0x23),
            stroke_width: 4.0,
            highlighter_color: Color::rgb(0xFF, 0xE6, 0x00),
            highlighter_width: 20.0,
            redact_color: Color::BLACK,
            blur_radius: 10,
            pixelate_block: 12,
            text_size: 24.0,
            remember_tool_settings: true,
            format: ImageFormat::Png,
            save_directory: String::new(),
            filename_pattern: crate::filename::DEFAULT_PATTERN.to_string(),
            auto_save: false,
            copy_after_save: true,
            jpeg_quality: 90,
            clipboard_png: true,
            capture_backend: CaptureBackend::Auto,
            keep_gpu_device: true,
            diagnostics: false,
        }
    }
}

pub struct LoadResult {
    pub settings: Settings,
    pub warnings: Vec<String>,
}

impl Settings {
    pub fn from_toml(src: &str) -> LoadResult {
        let t = toml::parse(src);
        let mut warnings = t.errors.clone();
        let mut s = Settings::default();
        let mut warn = |k: &str| warnings.push(format!("invalid value for '{k}', using default"));

        macro_rules! get_bool {
            ($key:literal, $field:expr) => {
                if let Some(v) = t.get($key) {
                    match v.as_bool() {
                        Some(b) => $field = b,
                        None => warn($key),
                    }
                }
            };
        }
        macro_rules! get_int {
            ($key:literal, $field:expr, $lo:expr, $hi:expr) => {
                if let Some(v) = t.get($key) {
                    match v.as_int() {
                        Some(i) if (i as f64) >= $lo as f64 && (i as f64) <= $hi as f64 => {
                            $field = i as _
                        }
                        _ => warn($key),
                    }
                }
            };
        }
        macro_rules! get_str {
            ($key:literal) => {
                t.get($key).and_then(|v| v.as_str())
            };
        }
        macro_rules! get_color {
            ($key:literal, $field:expr) => {
                if let Some(v) = t.get($key) {
                    match v.as_str().and_then(Color::parse_hex) {
                        Some(c) => $field = c,
                        None => warn($key),
                    }
                }
            };
        }
        macro_rules! get_hotkey {
            ($key:literal, $field:expr) => {
                if let Some(v) = get_str!($key) {
                    if v.trim().is_empty() || v.eq_ignore_ascii_case("none") {
                        $field = None;
                    } else {
                        match HotkeySpec::parse(v) {
                            Ok(h) => $field = Some(h),
                            Err(_) => warn($key),
                        }
                    }
                }
            };
        }

        get_bool!("general.launch_at_startup", s.launch_at_startup);
        if let Some(v) = get_str!("general.theme") {
            s.theme = match v {
                "light" => Theme::Light,
                "dark" => Theme::Dark,
                "system" => Theme::System,
                _ => {
                    warn("general.theme");
                    Theme::System
                }
            };
        }
        get_bool!("general.notifications", s.notifications);
        get_bool!("general.play_sound", s.play_sound);
        if let Some(v) = get_str!("general.tray_click") {
            match CaptureAction::from_id(v) {
                Some(a) => s.tray_click = a,
                None => warn("general.tray_click"),
            }
        }
        get_bool!("general.show_toolbar", s.show_toolbar);
        if let Some(v) = get_str!("general.default_tool") {
            match Tool::from_id(v) {
                Some(tool) => s.default_tool = tool,
                None => warn("general.default_tool"),
            }
        }
        get_bool!("general.remember_last_tool", s.remember_last_tool);

        get_hotkey!("hotkeys.region", s.hotkey_region);
        get_hotkey!("hotkeys.monitor", s.hotkey_monitor);
        get_hotkey!("hotkeys.window", s.hotkey_window);
        get_hotkey!("hotkeys.desktop", s.hotkey_desktop);

        for tool in Tool::ALL {
            let key = format!("tool_keys.{}", tool.id());
            if let Some(v) = t.get(&key).and_then(|v| v.as_str()) {
                let mut chars = v.trim().chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if c.is_ascii_alphanumeric() => {
                        s.tool_keys.insert(tool, c.to_ascii_uppercase());
                    }
                    _ => warn(&key),
                }
            }
        }

        get_color!("annotation.color", s.color);
        get_int!("annotation.stroke_width", s.stroke_width, 1, 40);
        get_color!("annotation.highlighter_color", s.highlighter_color);
        get_int!("annotation.highlighter_width", s.highlighter_width, 4, 80);
        get_color!("annotation.redact_color", s.redact_color);
        get_int!("annotation.blur_radius", s.blur_radius, 1, 40);
        get_int!("annotation.pixelate_block", s.pixelate_block, 2, 64);
        get_int!("annotation.text_size", s.text_size, 8, 160);
        get_bool!(
            "annotation.remember_tool_settings",
            s.remember_tool_settings
        );

        if let Some(v) = get_str!("output.format") {
            s.format = match v.to_ascii_lowercase().as_str() {
                "png" => ImageFormat::Png,
                "jpg" | "jpeg" => ImageFormat::Jpeg,
                _ => {
                    warn("output.format");
                    ImageFormat::Png
                }
            };
        }
        if let Some(v) = get_str!("output.save_directory") {
            s.save_directory = v.to_string();
        }
        if let Some(v) = get_str!("output.filename_pattern") {
            if v.trim().is_empty() {
                warn("output.filename_pattern");
            } else {
                s.filename_pattern = v.to_string();
            }
        }
        get_bool!("output.auto_save", s.auto_save);
        get_bool!("output.copy_after_save", s.copy_after_save);
        get_int!("output.jpeg_quality", s.jpeg_quality, 1, 100);
        get_bool!("output.clipboard_png", s.clipboard_png);

        if let Some(v) = get_str!("advanced.capture_backend") {
            s.capture_backend = match v {
                "auto" => CaptureBackend::Auto,
                "gdi" => CaptureBackend::Gdi,
                _ => {
                    warn("advanced.capture_backend");
                    CaptureBackend::Auto
                }
            };
        }
        get_bool!("advanced.keep_gpu_device", s.keep_gpu_device);
        get_bool!("advanced.diagnostics", s.diagnostics);

        // Tool keys must be unique; fall back to defaults on conflict.
        let mut seen = HashMap::new();
        let mut conflict = false;
        for tool in Tool::ALL {
            let k = s.tool_keys[&tool];
            if seen.insert(k, tool).is_some() {
                conflict = true;
            }
        }
        if conflict {
            warnings.push("tool_keys contain duplicates, using defaults".into());
            s.tool_keys = Settings::default().tool_keys;
        }

        LoadResult {
            settings: s,
            warnings,
        }
    }

    pub fn to_toml(&self) -> String {
        let mut w = toml::Writer::default();
        let hk = |h: &Option<HotkeySpec>| h.map(|h| h.to_string()).unwrap_or_default();
        w.comment("MercIt settings. Normally edited in the Settings window (tray menu).");
        w.comment("Invalid values are ignored and replaced with defaults.");
        w.section("general");
        w.bool("launch_at_startup", self.launch_at_startup);
        w.str(
            "theme",
            match self.theme {
                Theme::System => "system",
                Theme::Light => "light",
                Theme::Dark => "dark",
            },
        );
        w.bool("notifications", self.notifications);
        w.bool("play_sound", self.play_sound);
        w.comment("Tray icon click: region, monitor, window or desktop");
        w.str("tray_click", self.tray_click.id());
        w.bool("show_toolbar", self.show_toolbar);
        w.str("default_tool", self.default_tool.id());
        w.bool("remember_last_tool", self.remember_last_tool);

        w.section("hotkeys");
        w.comment(
            "Examples: \"Ctrl+Shift+S\", \"Win+Shift+X\", \"PrintScreen\". Empty = disabled.",
        );
        w.str("region", &hk(&self.hotkey_region));
        w.str("monitor", &hk(&self.hotkey_monitor));
        w.str("window", &hk(&self.hotkey_window));
        w.str("desktop", &hk(&self.hotkey_desktop));

        w.section("tool_keys");
        for tool in Tool::ALL {
            w.str(tool.id(), &self.tool_keys[&tool].to_string());
        }

        w.section("annotation");
        w.str("color", &self.color.to_hex());
        w.int("stroke_width", self.stroke_width as i64);
        w.str("highlighter_color", &self.highlighter_color.to_hex());
        w.int("highlighter_width", self.highlighter_width as i64);
        w.str("redact_color", &self.redact_color.to_hex());
        w.int("blur_radius", self.blur_radius as i64);
        w.int("pixelate_block", self.pixelate_block as i64);
        w.int("text_size", self.text_size as i64);
        w.bool("remember_tool_settings", self.remember_tool_settings);

        w.section("output");
        w.str("format", self.format.extension());
        w.comment("Empty = Pictures\\MercIt");
        w.str("save_directory", &self.save_directory);
        w.comment("Tokens: {yyyy} {yy} {MM} {dd} {HH} {mm} {ss} {fff} {w} {h}");
        w.str("filename_pattern", &self.filename_pattern);
        w.bool("auto_save", self.auto_save);
        w.bool("copy_after_save", self.copy_after_save);
        w.int("jpeg_quality", self.jpeg_quality as i64);
        w.bool("clipboard_png", self.clipboard_png);

        w.section("advanced");
        w.str(
            "capture_backend",
            match self.capture_backend {
                CaptureBackend::Auto => "auto",
                CaptureBackend::Gdi => "gdi",
            },
        );
        w.bool("keep_gpu_device", self.keep_gpu_device);
        w.bool("diagnostics", self.diagnostics);
        w.finish()
    }

    /// True when the annotation defaults (colours and sizes) are identical.
    pub fn same_annotation_defaults(&self, o: &Settings) -> bool {
        self.color == o.color
            && self.stroke_width == o.stroke_width
            && self.highlighter_color == o.highlighter_color
            && self.highlighter_width == o.highlighter_width
            && self.redact_color == o.redact_color
            && self.blur_radius == o.blur_radius
            && self.pixelate_block == o.pixelate_block
            && self.text_size == o.text_size
    }

    /// Map a key (A-Z / 0-9, upper case) to an annotation tool.
    pub fn tool_for_key(&self, c: char) -> Option<Tool> {
        self.tool_keys
            .iter()
            .find(|(_, k)| **k == c)
            .map(|(t, _)| *t)
    }
}

/// Atomically replace `path` with `contents`: write a sibling temp file, flush it
/// to disk, then rename over the original (MoveFileEx with REPLACE_EXISTING).
pub fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip() {
        let s = Settings::default();
        let r = Settings::from_toml(&s.to_toml());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.settings, s);
    }

    #[test]
    fn custom_values_roundtrip() {
        let s = Settings {
            theme: Theme::Dark,
            hotkey_region: HotkeySpec::parse("Win+Shift+X").ok(),
            hotkey_window: None,
            color: Color::parse_hex("#123456").unwrap(),
            blur_radius: 20,
            format: ImageFormat::Jpeg,
            save_directory: "C:\\Shots \"quoted\"".into(),
            jpeg_quality: 75,
            default_tool: Tool::Blur,
            play_sound: true,
            tray_click: CaptureAction::Window,
            ..Settings::default()
        };
        let r = Settings::from_toml(&s.to_toml());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.settings, s);
    }

    #[test]
    fn corrupted_file_falls_back_to_defaults() {
        let r = Settings::from_toml(
            "\u{0}garbage\n[general]\ntheme = 42\n[annotation]\nblur_radius = 9999\n",
        );
        assert_eq!(r.settings, Settings::default());
        assert!(r.warnings.len() >= 2, "{:?}", r.warnings);
    }

    #[test]
    fn duplicate_tool_keys_rejected() {
        let r = Settings::from_toml("[tool_keys]\npen = \"B\"\n");
        assert_eq!(r.settings.tool_keys, Settings::default().tool_keys);
        assert!(!r.warnings.is_empty());
    }

    #[test]
    fn tool_lookup() {
        let s = Settings::default();
        assert_eq!(s.tool_for_key('B'), Some(Tool::Blur));
        assert_eq!(s.tool_for_key('K'), Some(Tool::Redact));
        assert_eq!(s.tool_for_key('Q'), None);
    }

    #[test]
    fn atomic_write_replaces() {
        let dir = std::env::temp_dir().join(format!("mercit-test-{}", std::process::id()));
        let p = dir.join("settings.toml");
        write_atomic(&p, "a = 1").unwrap();
        write_atomic(&p, "a = 2").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 2");
        assert!(!p.with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
