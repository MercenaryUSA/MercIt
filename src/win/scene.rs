//! Composition of the capture overlay: frozen desktop, dimming, selection,
//! annotations, handles, dimension label and toolbar. Nothing drawn here except
//! the annotations themselves ever reaches an exported image.

use super::gfx::{Gfx, PixelSource, Surface};
use crate::annotation::{Color, ResizeKind, Shape, Tool, PALETTE};
use crate::geometry::{Handle, PointF, RectF};
use crate::session::{Phase, Session};
use crate::toolbar::{self, Button, Layout};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub panel: Color,
    pub border: Color,
    pub icon: Color,
    pub hover: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub label_bg: Color,
    pub label_fg: Color,
    pub disabled: Color,
}

pub const DARK: Palette = Palette {
    panel: Color {
        r: 0.125,
        g: 0.125,
        b: 0.13,
        a: 0.97,
    },
    border: Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.10,
    },
    icon: Color {
        r: 0.94,
        g: 0.94,
        b: 0.95,
        a: 1.0,
    },
    hover: Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.10,
    },
    accent: Color::rgb(0x00, 0x78, 0xD4),
    on_accent: Color::WHITE,
    label_bg: Color {
        r: 0.1,
        g: 0.1,
        b: 0.1,
        a: 0.85,
    },
    label_fg: Color::WHITE,
    disabled: Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.3,
    },
};

pub const LIGHT: Palette = Palette {
    panel: Color {
        r: 0.976,
        g: 0.976,
        b: 0.976,
        a: 0.98,
    },
    border: Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.14,
    },
    icon: Color {
        r: 0.1,
        g: 0.1,
        b: 0.1,
        a: 1.0,
    },
    hover: Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.06,
    },
    accent: Color::rgb(0x00, 0x67, 0xC0),
    on_accent: Color::WHITE,
    label_bg: Color {
        r: 0.1,
        g: 0.1,
        b: 0.1,
        a: 0.85,
    },
    label_fg: Color::WHITE,
    disabled: Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.3,
    },
};

const DIM: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.45,
};

pub struct Frame<'a> {
    pub base: &'a ID2D1Bitmap,
    pub img: &'a dyn PixelSource,
    pub session: &'a Session,
    pub palette: Palette,
    pub tooltip: bool,
}

pub fn draw(gfx: &Gfx, s: &mut Surface, f: &Frame) -> Result<()> {
    let session = f.session;
    let (iw, ih) = f.img.size();
    let full = RectF::new(0.0, 0.0, iw as f32, ih as f32);
    let scale = session.ui_scale();
    let pal = f.palette;

    unsafe {
        s.rt.DrawBitmap(
            f.base,
            Some(&super::gfx::rf(full)),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
    }

    let sel = session.visible_selection().filter(|r| !r.is_empty());

    // Annotations (clipped to the selection, exactly as exported).
    if let Some(r) = sel {
        s.push_clip(r.to_f());
    }
    for a in &session.doc.items {
        s.draw_annotation(gfx, f.img, a)?;
    }
    if let Some(d) = &session.draft {
        s.draw_annotation(gfx, f.img, d)?;
    }
    if let Some(e) = &session.editing {
        s.draw_annotation(gfx, f.img, &e.ann)?;
    }
    if sel.is_some() {
        s.pop_clip();
    }

    // Darken everything outside the selection.
    match sel {
        Some(r) => {
            let r = r.to_f();
            s.fill_rect(RectF::new(full.left, full.top, full.right, r.top), DIM);
            s.fill_rect(
                RectF::new(full.left, r.bottom, full.right, full.bottom),
                DIM,
            );
            s.fill_rect(RectF::new(full.left, r.top, r.left, r.bottom), DIM);
            s.fill_rect(RectF::new(r.right, r.top, full.right, r.bottom), DIM);
        }
        None => s.fill_rect(full, DIM),
    }

    // Crosshair guides while choosing a region.
    if session.phase == Phase::Selecting && !session.is_dragging() {
        let c = session.cursor;
        let mon = session.monitor_at(c).rect.to_f();
        let guide = Color {
            a: 0.55,
            ..pal.accent
        };
        s.line(
            PointF::new(mon.left, c.y + 0.5),
            PointF::new(mon.right, c.y + 0.5),
            guide,
            1.0,
            None,
        );
        s.line(
            PointF::new(c.x + 0.5, mon.top),
            PointF::new(c.x + 0.5, mon.bottom),
            guide,
            1.0,
            None,
        );
        let label = format!("{}, {}", c.x as i32, c.y as i32);
        draw_label(
            gfx,
            s,
            &label,
            PointF::new(c.x + 14.0 * scale, c.y + 14.0 * scale),
            scale,
            &pal,
        );
    }

    if let Some(r) = sel {
        let rf = r.to_f();
        s.stroke_rect(
            rf.inflate(0.5),
            pal.accent,
            1.0_f32.max(scale.round()),
            None,
        );
        let editing_shape = matches!(
            session.tool,
            Tool::Pen | Tool::Highlighter | Tool::Line | Tool::Arrow
        ) && session.is_dragging();
        if session.phase == Phase::Annotating && !editing_shape {
            for h in Handle::ALL {
                draw_handle(s, h.position(&rf), scale, &pal);
            }
        }
        let label = format!("{} \u{00D7} {}", r.width(), r.height());
        let lh = 22.0 * scale;
        let y = if rf.top - lh - 4.0 * scale >= 0.0 {
            rf.top - lh - 4.0 * scale
        } else {
            rf.top + 4.0 * scale
        };
        draw_label(gfx, s, &label, PointF::new(rf.left, y), scale, &pal);
    }

    // Selected annotation outline and handles.
    if let Some(a) = session.selected_annotation() {
        let b = a.bounds().inflate(3.0 * scale);
        s.stroke_rect(b, Color::WHITE, 1.0, Some(&gfx.dash));
        match a.resize_kind() {
            ResizeKind::Box => {
                if let Some(r) = a.box_rect() {
                    for h in Handle::ALL {
                        draw_handle(s, h.position(&r), scale, &pal);
                    }
                }
            }
            ResizeKind::Endpoints => {
                if let Some((p, q)) = a.endpoints() {
                    draw_handle(s, p, scale, &pal);
                    draw_handle(s, q, scale, &pal);
                }
            }
            ResizeKind::None => {}
        }
    }

    // Caret for the text being edited.
    if let Some(e) = &session.editing {
        if let Shape::Text {
            origin, text, size, ..
        } = &e.ann.shape
        {
            let last_line = text.rsplit('\n').next().unwrap_or("");
            let lines = text.matches('\n').count() as f32;
            let line_h = gfx.measure("Ag", *size).1;
            let x = origin.x
                + if last_line.is_empty() {
                    0.0
                } else {
                    gfx.measure(last_line, *size).0
                };
            let y = origin.y + lines * line_h;
            s.line(
                PointF::new(x + 1.0, y),
                PointF::new(x + 1.0, y + line_h),
                e.ann.color,
                1.5 * scale,
                None,
            );
            s.stroke_rect(
                e.ann.bounds().inflate(4.0 * scale),
                Color {
                    a: 0.8,
                    ..Color::WHITE
                },
                1.0,
                Some(&gfx.dash),
            );
        }
    }

    if let Some(l) = session.toolbar() {
        draw_toolbar(gfx, s, session, &l, &pal, f.tooltip)?;
    }
    Ok(())
}

fn draw_handle(s: &Surface, p: PointF, scale: f32, pal: &Palette) {
    let h = 4.0 * scale;
    let r = RectF::new(p.x - h, p.y - h, p.x + h, p.y + h);
    s.fill_rect(r, Color::WHITE);
    s.stroke_rect(r, pal.accent, 1.0_f32.max(scale), None);
}

fn draw_label(gfx: &Gfx, s: &Surface, text: &str, at: PointF, scale: f32, pal: &Palette) {
    let size = 12.0 * scale;
    let w = gfx.measure_ui(text, size) + 14.0 * scale;
    let r = RectF::new(at.x, at.y, at.x + w, at.y + 22.0 * scale);
    s.fill_round(r, 4.0 * scale, pal.label_bg);
    s.ui_text(gfx, text, r, size, pal.label_fg);
}

fn draw_toolbar(
    gfx: &Gfx,
    s: &Surface,
    session: &Session,
    l: &Layout,
    pal: &Palette,
    tooltip: bool,
) -> Result<()> {
    let sc = l.scale;
    // Soft shadow, panel, border.
    s.fill_round(
        l.panel.offset(0.0, 2.0 * sc).inflate(1.0 * sc),
        8.0 * sc,
        Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.25,
        },
    );
    s.fill_round(l.panel, 8.0 * sc, pal.panel);
    s.stroke_round(l.panel, 8.0 * sc, pal.border, 1.0);
    for sep in &l.separators {
        let x = ((sep.left + sep.right) / 2.0).round() + 0.5;
        s.line(
            PointF::new(x, sep.top + 6.0 * sc),
            PointF::new(x, sep.bottom - 6.0 * sc),
            pal.border,
            1.0,
            None,
        );
    }

    let ctx_tool = session.context_tool();
    let ctx_color = session.context_color();
    let ctx_size = session.context_size();
    for item in &l.items {
        let r = item.rect;
        let hovered = session.hover == Some(item.button);
        let active = match item.button {
            Button::Tool(t) => session.tool == t,
            Button::Fill => session.context_filled(),
            _ => false,
        };
        let enabled = match item.button {
            Button::Undo => session.doc.can_undo(),
            Button::Redo => session.doc.can_redo(),
            Button::Swatch(_) => ctx_color.is_some(),
            Button::SizeDown | Button::SizeUp => ctx_size.is_some(),
            _ => true,
        };
        if let Button::Swatch(i) = item.button {
            let c = PointF::new((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let col = PALETTE[i];
            let rad = 7.0 * sc;
            let selected = ctx_color.is_some_and(|cc| cc.to_hex() == col.to_hex());
            if hovered && enabled {
                s.fill_round(r, 5.0 * sc, pal.hover);
            }
            s.fill_circle(c, rad, if enabled { col } else { col.with_alpha(0.25) });
            s.stroke_circle(c, rad, pal.border, 1.0);
            if selected {
                s.stroke_circle(c, rad + 3.0 * sc, pal.accent, 2.0 * sc);
            }
            continue;
        }
        if active {
            s.fill_round(r, 5.0 * sc, pal.accent);
        } else if hovered && enabled {
            s.fill_round(r, 5.0 * sc, pal.hover);
        }
        let fg = if !enabled {
            pal.disabled
        } else if active {
            pal.on_accent
        } else {
            pal.icon
        };
        draw_icon(
            gfx,
            s,
            item.button,
            r,
            sc,
            fg,
            if active { pal.accent } else { pal.panel },
        );
    }

    if let Some(size) = ctx_size {
        let unit = if matches!(ctx_tool, Tool::Blur | Tool::Pixelate) {
            ""
        } else {
            " px"
        };
        s.ui_text(
            gfx,
            &format!("{}{unit}", size.round() as i32),
            l.size_label,
            11.0 * sc,
            pal.icon,
        );
    }

    if tooltip {
        if let Some(b) = session.hover {
            if let Some(r) = l.rect_of(b) {
                let text = toolbar::tooltip(b, |t| session.key_for(t));
                let size = 12.0 * sc;
                let w = gfx.measure_ui(&text, size) + 16.0 * sc;
                let h = 24.0 * sc;
                let mon = session.monitor_at(PointF::new(r.left, r.top)).rect.to_f();
                let mut x =
                    ((r.left + r.right) / 2.0 - w / 2.0).clamp(mon.left + 2.0, mon.right - w - 2.0);
                if x < mon.left {
                    x = mon.left;
                }
                let mut y = l.panel.bottom + 6.0 * sc;
                if y + h > mon.bottom {
                    y = l.panel.top - 6.0 * sc - h;
                }
                let tr = RectF::new(x, y, x + w, y + h);
                s.fill_round(tr, 4.0 * sc, pal.label_bg);
                s.ui_text(gfx, &text, tr, size, pal.label_fg);
            }
        }
    }
    Ok(())
}

/// Simple vector icons on a 16x16 grid, centred in `r`.
fn draw_icon(gfx: &Gfx, s: &Surface, b: Button, r: RectF, sc: f32, fg: Color, bg: Color) {
    let ox = (r.left + r.right) / 2.0 - 8.0 * sc;
    let oy = (r.top + r.bottom) / 2.0 - 8.0 * sc;
    let p = |x: f32, y: f32| PointF::new(ox + x * sc, oy + y * sc);
    let w = 1.6 * sc;
    let rr = |l: f32, t: f32, rt: f32, bt: f32| {
        RectF::new(ox + l * sc, oy + t * sc, ox + rt * sc, oy + bt * sc)
    };
    match b {
        Button::Tool(Tool::Select) => s.fill_path(
            gfx,
            &[
                p(3.5, 1.5),
                p(3.5, 14.0),
                p(6.8, 10.8),
                p(9.2, 15.0),
                p(11.2, 14.0),
                p(8.9, 9.8),
                p(13.2, 9.8),
            ],
            fg,
        ),
        Button::Tool(Tool::Pen) => {
            s.stroke_path(
                gfx,
                &[
                    p(11.0, 2.0),
                    p(14.0, 5.0),
                    p(5.0, 14.0),
                    p(2.0, 14.0),
                    p(2.0, 11.0),
                ],
                true,
                fg,
                w,
            );
            s.line(p(9.0, 4.0), p(12.0, 7.0), fg, w, None);
        }
        Button::Tool(Tool::Line) => {
            s.line(p(3.0, 13.0), p(13.0, 3.0), fg, w * 1.1, Some(&gfx.round))
        }
        Button::Tool(Tool::Arrow) => {
            s.line(p(3.0, 13.0), p(10.5, 5.5), fg, w * 1.1, Some(&gfx.round));
            s.fill_path(gfx, &[p(13.5, 2.5), p(7.0, 4.2), p(11.8, 9.0)], fg);
        }
        Button::Tool(Tool::Rect) => s.stroke_rect(rr(2.5, 3.5, 13.5, 12.5), fg, w, None),
        Button::Tool(Tool::Ellipse) => unsafe {
            s.rt.DrawEllipse(
                &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                    point: super::gfx::vp(p(8.0, 8.0)),
                    radiusX: 6.0 * sc,
                    radiusY: 5.0 * sc,
                },
                s.set(fg),
                w,
                None,
            )
        },
        Button::Tool(Tool::Text) => {
            s.line(p(3.0, 3.0), p(13.0, 3.0), fg, w * 1.2, None);
            s.line(p(8.0, 3.0), p(8.0, 14.0), fg, w * 1.2, None);
        }
        Button::Tool(Tool::Highlighter) => {
            s.stroke_path(
                gfx,
                &[p(9.5, 2.0), p(14.0, 6.5), p(8.0, 12.5), p(3.5, 8.0)],
                true,
                fg,
                w,
            );
            s.line(
                p(2.0, 14.5),
                p(14.0, 14.5),
                fg.with_alpha(fg.a * 0.6),
                2.2 * sc,
                None,
            );
        }
        Button::Tool(Tool::Blur) => {
            for (i, (x, y)) in [
                (4.0, 4.0),
                (8.0, 4.0),
                (12.0, 4.0),
                (4.0, 8.0),
                (8.0, 8.0),
                (12.0, 8.0),
                (4.0, 12.0),
                (8.0, 12.0),
                (12.0, 12.0),
            ]
            .iter()
            .enumerate()
            {
                let a = [0.35, 0.6, 0.35, 0.6, 1.0, 0.6, 0.35, 0.6, 0.35][i];
                s.fill_circle(p(*x, *y), 1.9 * sc, fg.with_alpha(fg.a * a));
            }
        }
        Button::Tool(Tool::Pixelate) => {
            for gy in 0..4 {
                for gx in 0..4 {
                    if (gx + gy) % 2 == 0 {
                        let (x, y) = (2.0 + gx as f32 * 3.0, 2.0 + gy as f32 * 3.0);
                        s.fill_rect(rr(x, y, x + 3.0, y + 3.0), fg);
                    } else {
                        let (x, y) = (2.0 + gx as f32 * 3.0, 2.0 + gy as f32 * 3.0);
                        s.fill_rect(rr(x, y, x + 3.0, y + 3.0), fg.with_alpha(fg.a * 0.35));
                    }
                }
            }
        }
        Button::Tool(Tool::Redact) => {
            s.fill_rect(rr(2.0, 5.0, 14.0, 11.0), fg);
        }
        Button::Undo | Button::Redo => {
            let flip = matches!(b, Button::Redo);
            let q = |x: f32, y: f32| if flip { p(16.0 - x, y) } else { p(x, y) };
            s.stroke_path(gfx, &[q(5.5, 3.0), q(2.5, 6.0), q(5.5, 9.0)], false, fg, w);
            s.stroke_path(
                gfx,
                &[
                    q(2.5, 6.0),
                    q(9.5, 6.0),
                    q(12.2, 6.8),
                    q(13.5, 9.2),
                    q(12.8, 11.8),
                    q(10.5, 13.2),
                    q(7.0, 13.2),
                ],
                false,
                fg,
                w,
            );
        }
        Button::Copy => {
            s.stroke_rect(rr(5.5, 2.5, 13.5, 10.5), fg, w, None);
            s.fill_rect(rr(2.5, 5.5, 10.5, 13.5), bg);
            s.stroke_rect(rr(2.5, 5.5, 10.5, 13.5), fg, w, None);
        }
        Button::Save => {
            s.line(p(8.0, 2.0), p(8.0, 10.0), fg, w, None);
            s.stroke_path(
                gfx,
                &[p(4.5, 6.5), p(8.0, 10.0), p(11.5, 6.5)],
                false,
                fg,
                w,
            );
            s.stroke_path(
                gfx,
                &[p(2.5, 10.0), p(2.5, 13.5), p(13.5, 13.5), p(13.5, 10.0)],
                false,
                fg,
                w,
            );
        }
        Button::Close => {
            s.line(p(3.5, 3.5), p(12.5, 12.5), fg, w, Some(&gfx.round));
            s.line(p(12.5, 3.5), p(3.5, 12.5), fg, w, Some(&gfx.round));
        }
        Button::SizeDown => s.line(p(4.0, 8.0), p(12.0, 8.0), fg, w, None),
        Button::SizeUp => {
            s.line(p(4.0, 8.0), p(12.0, 8.0), fg, w, None);
            s.line(p(8.0, 4.0), p(8.0, 12.0), fg, w, None);
        }
        Button::Fill => {
            s.fill_rect(rr(3.0, 3.0, 13.0, 13.0), fg.with_alpha(fg.a * 0.5));
            s.stroke_rect(rr(3.0, 3.0, 13.0, 13.0), fg, w, None);
        }
        Button::Swatch(_) => {}
    }
}
