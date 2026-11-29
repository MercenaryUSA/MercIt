//! Output filename generation from a user pattern.

pub const DEFAULT_PATTERN: &str = "MercIt_{yyyy}-{MM}-{dd}_{HH}{mm}{ss}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u16,
}

/// Expand tokens and strip characters that are invalid in Windows file names.
/// The result never contains a path separator and is never empty.
pub fn format_pattern(pattern: &str, t: &Timestamp, width: u32, height: u32) -> String {
    let mut s = pattern.to_string();
    let repl = [
        ("{yyyy}", format!("{:04}", t.year)),
        ("{yy}", format!("{:02}", t.year % 100)),
        ("{MM}", format!("{:02}", t.month)),
        ("{dd}", format!("{:02}", t.day)),
        ("{HH}", format!("{:02}", t.hour)),
        ("{mm}", format!("{:02}", t.minute)),
        ("{ss}", format!("{:02}", t.second)),
        ("{fff}", format!("{:03}", t.millis)),
        ("{w}", width.to_string()),
        ("{h}", height.to_string()),
    ];
    for (k, v) in repl {
        s = s.replace(k, &v);
    }
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 32 => '_',
            c => c,
        })
        .collect();
    // Windows silently strips trailing dots/spaces.
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if out.is_empty() || RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&out)) {
        out.insert_str(0, "MercIt_");
    }
    out
}

/// Pick a name that does not collide: `name.ext`, `name_1.ext`, `name_2.ext`, ...
pub fn unique_name(base: &str, ext: &str, exists: impl Fn(&str) -> bool) -> String {
    let first = format!("{base}.{ext}");
    if !exists(&first) {
        return first;
    }
    (1..)
        .map(|i| format!("{base}_{i}.{ext}"))
        .find(|n| !exists(n))
        .expect("unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Timestamp = Timestamp {
        year: 2026,
        month: 11,
        day: 28,
        hour: 0,
        minute: 45,
        second: 0,
        millis: 7,
    };

    #[test]
    fn default_pattern_matches_spec_example() {
        assert_eq!(
            format_pattern(DEFAULT_PATTERN, &T, 10, 10),
            "MercIt_2026-11-28_004500"
        );
    }

    #[test]
    fn all_tokens() {
        assert_eq!(
            format_pattern("{yy}{MM}{dd}-{HH}{mm}{ss}.{fff}_{w}x{h}", &T, 800, 600),
            "261128-004500.007_800x600"
        );
    }

    #[test]
    fn sanitizes_invalid_characters() {
        assert_eq!(
            format_pattern("a/b\\c:d*e?f\"g<h>i|j", &T, 1, 1),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(format_pattern("shot. . ", &T, 1, 1), "shot");
        assert_eq!(format_pattern("", &T, 1, 1), "MercIt_");
        assert_eq!(format_pattern("con", &T, 1, 1), "MercIt_con");
    }

    #[test]
    fn unique_names() {
        let taken = ["a.png", "a_1.png"];
        assert_eq!(unique_name("a", "png", |n| taken.contains(&n)), "a_2.png");
        assert_eq!(unique_name("b", "png", |n| taken.contains(&n)), "b.png");
    }
}
