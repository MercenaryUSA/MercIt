//! Remembered tool state (last tool, per-tool colour/size/fill), kept in a
//! separate `state.toml` so MercIt never rewrites the user's settings file.

use super::toml;
use super::Settings;
use crate::annotation::{Color, Tool};
use crate::session::ToolPrefs;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct ToolState {
    pub last_tool: Tool,
    pub prefs: HashMap<Tool, ToolPrefs>,
}

/// Defaults derived from the settings file.
pub fn default_prefs(s: &Settings) -> HashMap<Tool, ToolPrefs> {
    Tool::ALL
        .iter()
        .map(|t| {
            let (color, size) = match t {
                Tool::Highlighter => (s.highlighter_color, s.highlighter_width),
                Tool::Redact => (s.redact_color, 1.0),
                Tool::Blur => (Color::BLACK, s.blur_radius as f32),
                Tool::Pixelate => (Color::BLACK, s.pixelate_block as f32),
                Tool::Text => (s.color, s.text_size),
                _ => (s.color, s.stroke_width),
            };
            (
                *t,
                ToolPrefs {
                    color,
                    size,
                    filled: false,
                },
            )
        })
        .collect()
}

impl ToolState {
    pub fn defaults(s: &Settings) -> Self {
        Self {
            last_tool: s.default_tool,
            prefs: default_prefs(s),
        }
    }

    /// Apply a saved state on top of the defaults, honouring the "remember"
    /// settings. Invalid entries are ignored.
    pub fn load(src: &str, s: &Settings) -> Self {
        let mut st = Self::defaults(s);
        let t = toml::parse(src);
        if s.remember_last_tool {
            if let Some(tool) = t
                .get("state.last_tool")
                .and_then(|v| v.as_str())
                .and_then(Tool::from_id)
            {
                st.last_tool = tool;
            }
        }
        if s.remember_tool_settings {
            for tool in Tool::ALL {
                let p = st.prefs.get_mut(&tool).expect("all tools present");
                let key = |k: &str| format!("tool_{}.{k}", tool.id());
                if let Some(c) = t
                    .get(&key("color"))
                    .and_then(|v| v.as_str())
                    .and_then(Color::parse_hex)
                {
                    p.color = c;
                }
                let (lo, hi, _) = tool.size_range();
                if let Some(v) = t.get(&key("size")).and_then(|v| v.as_int()) {
                    if (lo..=hi).contains(&(v as f32)) {
                        p.size = v as f32;
                    }
                }
                if let Some(b) = t.get(&key("filled")).and_then(|v| v.as_bool()) {
                    p.filled = b;
                }
            }
        }
        st
    }

    pub fn to_toml(&self) -> String {
        let mut w = toml::Writer::default();
        w.comment("Remembered tool state, written by MercIt. Safe to delete.");
        w.section("state");
        w.str("last_tool", self.last_tool.id());
        for tool in Tool::ALL {
            if let Some(p) = self.prefs.get(&tool) {
                w.section(&format!("tool_{}", tool.id()));
                w.str("color", &p.color.to_hex());
                w.int("size", p.size.round() as i64);
                w.bool("filled", p.filled);
            }
        }
        w.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Settings::default();
        let mut st = ToolState::defaults(&s);
        st.last_tool = Tool::Blur;
        st.prefs.get_mut(&Tool::Blur).unwrap().size = 20.0;
        st.prefs.get_mut(&Tool::Rect).unwrap().filled = true;
        st.prefs.get_mut(&Tool::Pen).unwrap().color = Color::parse_hex("#00FF00").unwrap();
        assert_eq!(ToolState::load(&st.to_toml(), &s), st);
    }

    #[test]
    fn remember_flags_respected() {
        let s = Settings {
            remember_last_tool: false,
            remember_tool_settings: false,
            ..Settings::default()
        };
        let mut st = ToolState::defaults(&s);
        st.last_tool = Tool::Blur;
        st.prefs.get_mut(&Tool::Blur).unwrap().size = 20.0;
        assert_eq!(ToolState::load(&st.to_toml(), &s), ToolState::defaults(&s));
    }

    #[test]
    fn out_of_range_ignored() {
        let s = Settings::default();
        let st = ToolState::load("[tool_blur]\nsize = 999\n", &s);
        assert_eq!(st.prefs[&Tool::Blur].size, s.blur_radius as f32);
    }
}
