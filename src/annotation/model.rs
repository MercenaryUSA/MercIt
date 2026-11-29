//! Non-destructive annotation model. Every annotation is an editable object in
//! image space; nothing is rasterised until export.

use crate::geometry::{dist_point_segment, PointF, RectF, RectI};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Pen,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Highlighter,
    Blur,
    Pixelate,
    Redact,
}

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Select,
        Tool::Pen,
        Tool::Line,
        Tool::Arrow,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Text,
        Tool::Highlighter,
        Tool::Blur,
        Tool::Pixelate,
        Tool::Redact,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Tool::Select => "select",
            Tool::Pen => "pen",
            Tool::Line => "line",
            Tool::Arrow => "arrow",
            Tool::Rect => "rectangle",
            Tool::Ellipse => "ellipse",
            Tool::Text => "text",
            Tool::Highlighter => "highlighter",
            Tool::Blur => "blur",
            Tool::Pixelate => "pixelate",
            Tool::Redact => "redact",
        }
    }

    pub fn from_id(s: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.id() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select / move",
            Tool::Pen => "Pen",
            Tool::Line => "Line",
            Tool::Arrow => "Arrow",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Text => "Text",
            Tool::Highlighter => "Highlighter",
            Tool::Blur => "Blur - not secure, use Redact for sensitive data",
            Tool::Pixelate => "Pixelate - not secure, use Redact for sensitive data",
            Tool::Redact => "Redact (solid, irreversible)",
        }
    }

    pub fn default_key(self) -> char {
        match self {
            Tool::Select => 'V',
            Tool::Pen => 'P',
            Tool::Line => 'L',
            Tool::Arrow => 'A',
            Tool::Rect => 'R',
            Tool::Ellipse => 'E',
            Tool::Text => 'T',
            Tool::Highlighter => 'H',
            Tool::Blur => 'B',
            Tool::Pixelate => 'X',
            Tool::Redact => 'K',
        }
    }

    /// Whether the tool uses the colour palette.
    pub fn uses_color(self) -> bool {
        !matches!(self, Tool::Select | Tool::Blur | Tool::Pixelate)
    }
    /// Blur, pixelate and redact operate on whole pixels of the screenshot.
    pub fn is_pixel_effect(self) -> bool {
        matches!(self, Tool::Blur | Tool::Pixelate | Tool::Redact)
    }
    pub fn supports_fill(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse)
    }
    /// Valid range and step of the tool's "size" (stroke width, font size, blur
    /// radius or pixel block size).
    pub fn size_range(self) -> (f32, f32, f32) {
        match self {
            Tool::Text => (8.0, 160.0, 4.0),
            Tool::Highlighter => (4.0, 80.0, 4.0),
            Tool::Blur => (1.0, 40.0, 2.0),
            Tool::Pixelate => (2.0, 64.0, 2.0),
            _ => (1.0, 40.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        }
    }
    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
    pub fn parse_hex(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        Some(Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }
    pub fn to_hex(self) -> String {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", c(self.r), c(self.g), c(self.b))
    }
    pub fn to_bgra(self) -> [u8; 4] {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [c(self.b), c(self.g), c(self.r), 255]
    }
}

pub const PALETTE: [Color; 8] = [
    Color::rgb(0xE8, 0x11, 0x23),
    Color::rgb(0xFF, 0x8C, 0x00),
    Color::rgb(0xFF, 0xE6, 0x00),
    Color::rgb(0x16, 0xC6, 0x0C),
    Color::rgb(0x00, 0x78, 0xD4),
    Color::rgb(0x88, 0x17, 0x98),
    Color::rgb(0xFF, 0xFF, 0xFF),
    Color::rgb(0x00, 0x00, 0x00),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Pen {
        points: Vec<PointF>,
    },
    Highlighter {
        points: Vec<PointF>,
    },
    Line {
        a: PointF,
        b: PointF,
    },
    Arrow {
        a: PointF,
        b: PointF,
    },
    Rect {
        r: RectF,
        filled: bool,
    },
    Ellipse {
        r: RectF,
        filled: bool,
    },
    /// `extent` is the measured layout size, maintained by the UI layer.
    Text {
        origin: PointF,
        text: String,
        size: f32,
        extent: (f32, f32),
    },
    Blur {
        r: RectI,
        radius: u32,
    },
    Pixelate {
        r: RectI,
        block: u32,
    },
    Redact {
        r: RectI,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: u64,
    pub shape: Shape,
    pub color: Color,
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeKind {
    None,
    Box,
    Endpoints,
}

impl Annotation {
    pub fn tool(&self) -> Tool {
        match self.shape {
            Shape::Pen { .. } => Tool::Pen,
            Shape::Highlighter { .. } => Tool::Highlighter,
            Shape::Line { .. } => Tool::Line,
            Shape::Arrow { .. } => Tool::Arrow,
            Shape::Rect { .. } => Tool::Rect,
            Shape::Ellipse { .. } => Tool::Ellipse,
            Shape::Text { .. } => Tool::Text,
            Shape::Blur { .. } => Tool::Blur,
            Shape::Pixelate { .. } => Tool::Pixelate,
            Shape::Redact { .. } => Tool::Redact,
        }
    }

    /// Bounding box including stroke thickness.
    pub fn bounds(&self) -> RectF {
        let half = self.width / 2.0;
        match &self.shape {
            Shape::Pen { points } | Shape::Highlighter { points } => {
                RectF::from_points_iter(points.iter().copied()).inflate(half)
            }
            Shape::Line { a, b } => RectF::from_points(*a, *b).inflate(half),
            Shape::Arrow { a, b } => RectF::from_points(*a, *b).inflate(arrow_head_len(self.width)),
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } => r.inflate(half),
            Shape::Text { origin, extent, .. } => {
                RectF::new(origin.x, origin.y, origin.x + extent.0, origin.y + extent.1)
            }
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => r.to_f(),
        }
    }

    pub fn hit_test(&self, p: PointF, tol: f32) -> bool {
        let reach = self.width / 2.0 + tol;
        match &self.shape {
            Shape::Pen { points } | Shape::Highlighter { points } => {
                if points.len() == 1 {
                    return points[0].distance(p) <= reach;
                }
                points
                    .windows(2)
                    .any(|s| dist_point_segment(p, s[0], s[1]) <= reach)
            }
            Shape::Line { a, b } | Shape::Arrow { a, b } => dist_point_segment(p, *a, *b) <= reach,
            Shape::Rect { r, filled } => {
                if *filled {
                    r.inflate(reach).contains(p)
                } else {
                    r.inflate(reach).contains(p) && !r.inflate(-reach).contains(p)
                }
            }
            Shape::Ellipse { r, filled } => {
                let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
                let norm = |ex: f32, ey: f32| {
                    if ex <= 0.0 || ey <= 0.0 {
                        f32::INFINITY
                    } else {
                        ((p.x - cx) / ex).powi(2) + ((p.y - cy) / ey).powi(2)
                    }
                };
                let outer = norm(rx + reach, ry + reach) <= 1.0;
                if *filled {
                    outer
                } else {
                    outer && norm(rx - reach, ry - reach) > 1.0
                }
            }
            Shape::Text { .. } => self.bounds().inflate(tol).contains(p),
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => {
                r.to_f().inflate(tol).contains(p)
            }
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.shape {
            Shape::Pen { points } | Shape::Highlighter { points } => {
                for p in points {
                    *p = p.offset(dx, dy);
                }
            }
            Shape::Line { a, b } | Shape::Arrow { a, b } => {
                *a = a.offset(dx, dy);
                *b = b.offset(dx, dy);
            }
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } => *r = r.offset(dx, dy),
            Shape::Text { origin, .. } => *origin = origin.offset(dx, dy),
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => {
                // Pixel effects stay pixel aligned.
                *r = r.offset(dx.round() as i32, dy.round() as i32)
            }
        }
    }

    pub fn resize_kind(&self) -> ResizeKind {
        match self.shape {
            Shape::Line { .. } | Shape::Arrow { .. } => ResizeKind::Endpoints,
            Shape::Rect { .. }
            | Shape::Ellipse { .. }
            | Shape::Blur { .. }
            | Shape::Pixelate { .. }
            | Shape::Redact { .. } => ResizeKind::Box,
            _ => ResizeKind::None,
        }
    }

    /// The editable box of box-like shapes.
    pub fn box_rect(&self) -> Option<RectF> {
        match &self.shape {
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } => Some(*r),
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => {
                Some(r.to_f())
            }
            _ => None,
        }
    }

    pub fn set_box(&mut self, nr: RectF) {
        let nr = nr.normalized();
        match &mut self.shape {
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } => *r = nr,
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => {
                *r = nr.snap_out()
            }
            _ => {}
        }
    }

    pub fn endpoints(&self) -> Option<(PointF, PointF)> {
        match &self.shape {
            Shape::Line { a, b } | Shape::Arrow { a, b } => Some((*a, *b)),
            _ => None,
        }
    }

    pub fn set_endpoint(&mut self, index: usize, p: PointF) {
        if let Shape::Line { a, b } | Shape::Arrow { a, b } = &mut self.shape {
            if index == 0 {
                *a = p
            } else {
                *b = p
            }
        }
    }

    /// The tool "size" of this annotation (see [`Tool::size_range`]).
    pub fn size(&self) -> f32 {
        match &self.shape {
            Shape::Text { size, .. } => *size,
            Shape::Blur { radius, .. } => *radius as f32,
            Shape::Pixelate { block, .. } => *block as f32,
            _ => self.width,
        }
    }

    pub fn set_size(&mut self, v: f32) {
        match &mut self.shape {
            Shape::Text { size, .. } => *size = v,
            Shape::Blur { radius, .. } => *radius = v as u32,
            Shape::Pixelate { block, .. } => *block = v as u32,
            _ => self.width = v,
        }
    }

    pub fn is_degenerate(&self) -> bool {
        match &self.shape {
            Shape::Pen { points } | Shape::Highlighter { points } => points.is_empty(),
            Shape::Line { a, b } | Shape::Arrow { a, b } => a.distance(*b) < 2.0,
            Shape::Rect { r, .. } | Shape::Ellipse { r, .. } => r.width() < 2.0 || r.height() < 2.0,
            Shape::Text { text, .. } => text.trim().is_empty(),
            Shape::Blur { r, .. } | Shape::Pixelate { r, .. } | Shape::Redact { r } => {
                r.width() < 2 || r.height() < 2
            }
        }
    }
}

pub fn arrow_head_len(width: f32) -> f32 {
    (width * 3.5).max(10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(shape: Shape) -> Annotation {
        Annotation {
            id: 1,
            shape,
            color: Color::BLACK,
            width: 4.0,
        }
    }

    #[test]
    fn color_hex_roundtrip() {
        let c = Color::parse_hex("#0078D4").unwrap();
        assert_eq!(c.to_hex(), "#0078D4");
        assert_eq!(c.to_bgra(), [0xD4, 0x78, 0x00, 255]);
        assert!(Color::parse_hex("zz").is_none());
    }

    #[test]
    fn tool_ids_roundtrip() {
        for t in Tool::ALL {
            assert_eq!(Tool::from_id(t.id()), Some(t));
        }
    }

    #[test]
    fn rect_outline_hit_test() {
        let a = ann(Shape::Rect {
            r: RectF::new(10.0, 10.0, 110.0, 60.0),
            filled: false,
        });
        assert!(a.hit_test(PointF::new(10.0, 30.0), 2.0));
        assert!(!a.hit_test(PointF::new(60.0, 35.0), 2.0));
        let mut f = a.clone();
        f.shape = Shape::Rect {
            r: RectF::new(10.0, 10.0, 110.0, 60.0),
            filled: true,
        };
        assert!(f.hit_test(PointF::new(60.0, 35.0), 2.0));
    }

    #[test]
    fn ellipse_hit_test() {
        let a = ann(Shape::Ellipse {
            r: RectF::new(0.0, 0.0, 100.0, 50.0),
            filled: false,
        });
        assert!(a.hit_test(PointF::new(100.0, 25.0), 2.0));
        assert!(!a.hit_test(PointF::new(50.0, 25.0), 2.0));
        assert!(!a.hit_test(PointF::new(2.0, 2.0), 2.0));
    }

    #[test]
    fn line_and_pen_hit_test() {
        let l = ann(Shape::Line {
            a: PointF::new(0.0, 0.0),
            b: PointF::new(100.0, 0.0),
        });
        assert!(l.hit_test(PointF::new(50.0, 3.0), 2.0));
        assert!(!l.hit_test(PointF::new(50.0, 10.0), 2.0));
        let p = ann(Shape::Pen {
            points: vec![
                PointF::new(0.0, 0.0),
                PointF::new(10.0, 10.0),
                PointF::new(20.0, 0.0),
            ],
        });
        assert!(p.hit_test(PointF::new(15.0, 5.0), 2.0));
    }

    #[test]
    fn translate_keeps_effects_pixel_aligned() {
        let mut b = ann(Shape::Blur {
            r: RectI::new(0, 0, 10, 10),
            radius: 8,
        });
        b.translate(3.6, -1.2);
        assert_eq!(b.box_rect(), Some(RectF::new(4.0, -1.0, 14.0, 9.0)));
    }

    #[test]
    fn set_box_snaps_effects() {
        let mut r = ann(Shape::Redact {
            r: RectI::new(0, 0, 1, 1),
        });
        r.set_box(RectF::new(10.5, 20.2, 2.4, 3.0));
        assert_eq!(
            r.shape,
            Shape::Redact {
                r: RectI::new(2, 3, 11, 21)
            }
        );
    }

    #[test]
    fn degenerate_detection() {
        assert!(ann(Shape::Rect {
            r: RectF::new(0.0, 0.0, 1.0, 50.0),
            filled: false
        })
        .is_degenerate());
        assert!(!ann(Shape::Pen {
            points: vec![PointF::new(1.0, 1.0)]
        })
        .is_degenerate());
    }

    #[test]
    fn size_accessors() {
        let mut b = ann(Shape::Pixelate {
            r: RectI::new(0, 0, 9, 9),
            block: 8,
        });
        assert_eq!(b.size(), 8.0);
        b.set_size(12.0);
        assert_eq!(
            b.shape,
            Shape::Pixelate {
                r: RectI::new(0, 0, 9, 9),
                block: 12
            }
        );
    }
}
