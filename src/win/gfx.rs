//! Direct2D / DirectWrite rendering shared by the on-screen overlay and export.
//!
//! The same `Surface::draw_annotation` code renders to the overlay's HWND render
//! target and to the WIC bitmap used for export, so what the user sees is what
//! gets copied. Pixel effects (blur, pixelate) are computed on the CPU from the
//! frozen screenshot, only for the affected rectangle, and cached as small
//! bitmaps keyed by geometry + parameters, so redraws never recompute them.

use crate::annotation::{model::arrow_head_len, Annotation, Color, Shape};
use crate::geometry::{PointF, RectF, RectI};
use crate::image::{blur_region, pixelate_region, ImageView};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::{Matrix3x2, Vector2};

pub const ANNOTATION_FONT: &str = "Segoe UI";
pub const UI_FONT: &str = "Segoe UI";

pub struct Gfx {
    pub d2d: ID2D1Factory1,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    pub round: ID2D1StrokeStyle,
    pub dash: ID2D1StrokeStyle,
    formats: RefCell<HashMap<(u32, bool, bool), IDWriteTextFormat>>,
}

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}
pub fn vp(p: PointF) -> Vector2 {
    v2(p.x, p.y)
}
pub fn rf(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}
pub fn cf(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let base: &ID2D1Factory = &d2d;
            let round = base.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let dash = base.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_FLAT,
                    endCap: D2D1_CAP_STYLE_FLAT,
                    dashCap: D2D1_CAP_STYLE_FLAT,
                    lineJoin: D2D1_LINE_JOIN_MITER,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_DASH,
                    dashOffset: 0.0,
                },
                None,
            )?;
            Ok(Self {
                d2d,
                dwrite,
                wic,
                round,
                dash,
                formats: RefCell::new(HashMap::new()),
            })
        }
    }

    /// Cached text format. `ui` formats are centred and use semibold UI text.
    pub fn text_format(&self, size: f32, ui: bool, bold: bool) -> Result<IDWriteTextFormat> {
        let key = ((size * 4.0).round() as u32, ui, bold);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        let family = super::util::WideString::new(if ui { UI_FONT } else { ANNOTATION_FONT });
        let locale = super::util::WideString::new("en-us");
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                family.pcwstr(),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                locale.pcwstr(),
            )?;
            if ui {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            f
        };
        self.formats.borrow_mut().insert(key, f.clone());
        Ok(f)
    }

    /// Layout for an annotation's text (no wrapping; explicit newlines only).
    pub fn text_layout(&self, text: &str, size: f32) -> Result<IDWriteTextLayout> {
        let fmt = self.text_format(size, false, true)?;
        let w = super::util::utf16(text);
        unsafe {
            let l = self
                .dwrite
                .CreateTextLayout(&w, &fmt, 100_000.0, 100_000.0)?;
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(l)
        }
    }

    pub fn measure(&self, text: &str, size: f32) -> (f32, f32) {
        let probe = if text.is_empty() { " " } else { text };
        let Ok(l) = self.text_layout(probe, size) else {
            return (size, size * 1.3);
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if l.GetMetrics(&mut m).is_err() {
                return (size, size * 1.3);
            }
        }
        (
            m.widthIncludingTrailingWhitespace.max(1.0),
            m.height.max(1.0),
        )
    }

    /// Width of UI text in pixels.
    pub fn measure_ui(&self, text: &str, size: f32) -> f32 {
        let Ok(fmt) = self.text_format(size, false, true) else {
            return text.len() as f32 * size * 0.6;
        };
        let w = super::util::utf16(text);
        unsafe {
            let Ok(l) = self.dwrite.CreateTextLayout(&w, &fmt, 100_000.0, 100_000.0) else {
                return text.len() as f32 * size * 0.6;
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace
        }
    }

    pub fn path(&self, pts: &[PointF], closed: bool) -> Result<ID2D1PathGeometry> {
        unsafe {
            let base: &ID2D1Factory = &self.d2d;
            let g = base.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            sink.BeginFigure(
                vp(pts[0]),
                if closed {
                    D2D1_FIGURE_BEGIN_FILLED
                } else {
                    D2D1_FIGURE_BEGIN_HOLLOW
                },
            );
            let rest: Vec<Vector2> = pts[1..].iter().map(|p| vp(*p)).collect();
            sink.AddLines(&rest);
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            sink.Close()?;
            Ok(g)
        }
    }
}

/// Screenshot pixels for CPU effects. Implementations may produce them lazily
/// (DXGI captures read the desktop back from the GPU on first use).
pub trait PixelSource {
    fn size(&self) -> (u32, u32);
    fn pixels(&self) -> ImageView<'_>;
}

impl PixelSource for ImageView<'_> {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn pixels(&self) -> ImageView<'_> {
        *self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EffectKey {
    r: RectI,
    pixelate: bool,
    param: u32,
}

/// A render target plus the device-dependent resources drawn on it.
pub struct Surface {
    pub rt: ID2D1RenderTarget,
    dc: Option<ID2D1DeviceContext>,
    pub brush: ID2D1SolidColorBrush,
    effects: HashMap<u64, (EffectKey, ID2D1Bitmap)>,
}

pub fn bitmap_props() -> D2D1_BITMAP_PROPERTIES {
    D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    }
}

impl Surface {
    pub fn new(rt: ID2D1RenderTarget) -> Result<Self> {
        unsafe {
            rt.SetDpi(96.0, 96.0);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&cf(Color::BLACK), None)?;
            let dc = rt.cast::<ID2D1DeviceContext>().ok();
            Ok(Self {
                rt,
                dc,
                brush,
                effects: HashMap::new(),
            })
        }
    }

    /// Upload BGRA pixels (with `stride`) as an opaque bitmap.
    pub fn bitmap(&self, w: u32, h: u32, data: &[u8], stride: usize) -> Result<ID2D1Bitmap> {
        debug_assert!(h == 0 || data.len() >= stride * (h as usize - 1) + w as usize * 4);
        unsafe {
            self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(data.as_ptr() as *const _),
                stride as u32,
                &bitmap_props(),
            )
        }
    }

    pub fn max_bitmap_size(&self) -> u32 {
        unsafe { self.rt.GetMaximumBitmapSize() }
    }

    pub fn set(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&cf(c)) };
        &self.brush
    }

    pub fn fill_rect(&self, r: RectF, c: Color) {
        unsafe { self.rt.FillRectangle(&rf(r), self.set(c)) };
    }

    pub fn fill_round(&self, r: RectF, radius: f32, c: Color) {
        unsafe {
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rf(r),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.set(c),
            )
        };
    }

    pub fn stroke_round(&self, r: RectF, radius: f32, c: Color, w: f32) {
        unsafe {
            self.rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rf(r),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.set(c),
                w,
                None,
            )
        };
    }

    pub fn stroke_rect(&self, r: RectF, c: Color, w: f32, style: Option<&ID2D1StrokeStyle>) {
        unsafe { self.rt.DrawRectangle(&rf(r), self.set(c), w, style) };
    }

    pub fn line(&self, a: PointF, b: PointF, c: Color, w: f32, style: Option<&ID2D1StrokeStyle>) {
        unsafe { self.rt.DrawLine(vp(a), vp(b), self.set(c), w, style) };
    }

    pub fn fill_circle(&self, c: PointF, r: f32, col: Color) {
        unsafe {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: vp(c),
                    radiusX: r,
                    radiusY: r,
                },
                self.set(col),
            )
        };
    }

    pub fn stroke_circle(&self, c: PointF, r: f32, col: Color, w: f32) {
        unsafe {
            self.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: vp(c),
                    radiusX: r,
                    radiusY: r,
                },
                self.set(col),
                w,
                None,
            )
        };
    }

    pub fn fill_path(&self, gfx: &Gfx, pts: &[PointF], c: Color) {
        if let Ok(g) = gfx.path(pts, true) {
            unsafe { self.rt.FillGeometry(&g, self.set(c), None) };
        }
    }

    pub fn stroke_path(&self, gfx: &Gfx, pts: &[PointF], closed: bool, c: Color, w: f32) {
        if let Ok(g) = gfx.path(pts, closed) {
            unsafe { self.rt.DrawGeometry(&g, self.set(c), w, &gfx.round) };
        }
    }

    /// Draw UI text centred in `r`.
    pub fn ui_text(&self, gfx: &Gfx, text: &str, r: RectF, size: f32, c: Color) {
        if let Ok(fmt) = gfx.text_format(size, true, true) {
            let w = super::util::utf16(text);
            unsafe {
                self.rt.DrawText(
                    &w,
                    &fmt,
                    &rf(r),
                    self.set(c),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                )
            };
        }
    }

    pub fn set_transform(&self, dx: f32, dy: f32) {
        let m = Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: dx,
            M32: dy,
        };
        unsafe { self.rt.SetTransform(&m) };
    }

    pub fn push_clip(&self, r: RectF) {
        unsafe {
            self.rt
                .PushAxisAlignedClip(&rf(r), D2D1_ANTIALIAS_MODE_ALIASED)
        };
    }
    pub fn pop_clip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    /// Forget cached effect bitmaps for annotations that no longer exist.
    pub fn retain_effects(&mut self, live: &[u64]) {
        self.effects.retain(|id, _| live.contains(id));
    }

    pub fn clear_effects(&mut self) {
        self.effects.clear();
    }

    fn effect_bitmap(
        &mut self,
        src: &dyn PixelSource,
        id: u64,
        key: EffectKey,
    ) -> Result<Option<(ID2D1Bitmap, RectI)>> {
        let (w, h) = src.size();
        let r = key.r.intersect(&RectI::new(0, 0, w as i32, h as i32));
        if r.is_empty() {
            return Ok(None);
        }
        if let Some((k, b)) = self.effects.get(&id) {
            if *k == key {
                return Ok(Some((b.clone(), r)));
            }
        }
        let img = src.pixels();
        let out = if key.pixelate {
            pixelate_region(img, r, key.param)
        } else {
            blur_region(img, r, key.param)
        };
        let bmp = self.bitmap(out.width, out.height, &out.data, out.stride())?;
        self.effects.insert(id, (key, bmp.clone()));
        Ok(Some((bmp, r)))
    }

    /// Draw one annotation. `img` is the frozen screenshot in image space.
    pub fn draw_annotation(
        &mut self,
        gfx: &Gfx,
        img: &dyn PixelSource,
        a: &Annotation,
    ) -> Result<()> {
        let color = a.color;
        unsafe {
            match &a.shape {
                Shape::Pen { points } => self.draw_stroke(gfx, points, color, a.width),
                Shape::Highlighter { points } => {
                    // Real highlighter look: MIN blending keeps dark text dark.
                    // Aliased edges avoid dark fringes that MIN produces with
                    // partially covered (premultiplied) edge pixels.
                    match &self.dc {
                        Some(dc) => {
                            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_MIN);
                            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                            self.draw_stroke(gfx, points, color, a.width);
                            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                        }
                        None => self.draw_stroke(gfx, points, color.with_alpha(0.45), a.width),
                    }
                }
                Shape::Line { a: p, b: q } => self.line(*p, *q, color, a.width, Some(&gfx.round)),
                Shape::Arrow { a: p, b: q } => self.draw_arrow(gfx, *p, *q, color, a.width),
                Shape::Rect { r, filled } => {
                    if *filled {
                        self.fill_rect(*r, color);
                    } else {
                        self.stroke_rect(*r, color, a.width, None);
                    }
                }
                Shape::Ellipse { r, filled } => {
                    let e = D2D1_ELLIPSE {
                        point: v2((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0),
                        radiusX: r.width() / 2.0,
                        radiusY: r.height() / 2.0,
                    };
                    if *filled {
                        self.rt.FillEllipse(&e, self.set(color));
                    } else {
                        self.rt.DrawEllipse(&e, self.set(color), a.width, None);
                    }
                }
                Shape::Text {
                    origin, text, size, ..
                } => {
                    if !text.is_empty() {
                        let layout = gfx.text_layout(text, *size)?;
                        self.rt.DrawTextLayout(
                            vp(*origin),
                            &layout,
                            self.set(color),
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }
                Shape::Blur { r, radius } => {
                    let key = EffectKey {
                        r: *r,
                        pixelate: false,
                        param: *radius,
                    };
                    self.draw_effect(img, a.id, key)?;
                }
                Shape::Pixelate { r, block } => {
                    let key = EffectKey {
                        r: *r,
                        pixelate: true,
                        param: *block,
                    };
                    self.draw_effect(img, a.id, key)?;
                }
                Shape::Redact { r } => {
                    // Aliased, pixel-aligned, fully opaque: every covered pixel is
                    // replaced exactly; no anti-aliased edge can leak content.
                    self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                    self.fill_rect(r.to_f(), color.with_alpha(1.0));
                    self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
            }
        }
        Ok(())
    }

    fn draw_effect(&mut self, img: &dyn PixelSource, id: u64, key: EffectKey) -> Result<()> {
        if let Some((bmp, r)) = self.effect_bitmap(img, id, key)? {
            unsafe {
                self.rt.DrawBitmap(
                    &bmp,
                    Some(&rf(r.to_f())),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                )
            };
        }
        Ok(())
    }

    fn draw_stroke(&self, gfx: &Gfx, points: &[PointF], c: Color, w: f32) {
        match points.len() {
            0 => {}
            1 => self.fill_circle(points[0], w / 2.0, c),
            _ => self.stroke_path(gfx, points, false, c, w),
        }
    }

    fn draw_arrow(&self, gfx: &Gfx, a: PointF, b: PointF, c: Color, w: f32) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.5 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let head = arrow_head_len(w).min(len);
        let half = head * 0.55;
        let base = PointF::new(b.x - ux * head, b.y - uy * head);
        if len > head {
            // Stop the shaft inside the head so the round cap never pokes out.
            let end = PointF::new(base.x + ux * head * 0.3, base.y + uy * head * 0.3);
            self.line(a, end, c, w, Some(&gfx.round));
        }
        let left = PointF::new(base.x - uy * half, base.y + ux * half);
        let right = PointF::new(base.x + uy * half, base.y - ux * half);
        self.fill_path(gfx, &[b, left, right], c);
    }

    pub fn begin(&self) {
        unsafe { self.rt.BeginDraw() };
    }

    pub fn end(&self) -> Result<()> {
        unsafe { self.rt.EndDraw(None, None) }
    }
}
