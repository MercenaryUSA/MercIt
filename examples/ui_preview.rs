//! Developer preview: renders the capture overlay (selection, annotations,
//! toolbar, tooltip) over a synthetic background into a PNG, without touching
//! the real screen. `cargo run --release --example ui_preview -- out.png [scale]`

use mercit::annotation::{Annotation, Color, Shape, Tool, PALETTE};
use mercit::geometry::{PointF, RectF, RectI};
use mercit::image::Image;
use mercit::session::{Mods, Monitor, Session};
use mercit::settings::{state::default_prefs, ImageFormat, Settings};
use mercit::toolbar::Button;
use mercit::win::export::encode;
use mercit::win::gfx::{Gfx, Surface};
use mercit::win::scene::{self, DARK};
use std::rc::Rc;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;

fn background(w: u32, h: u32) -> Image {
    // A fake "document" window: light page, grey text lines, a coloured header.
    let mut img = Image::new(w, h);
    img.fill_rect(img.bounds(), [0x30, 0x2a, 0x26, 255]);
    img.fill_rect(
        RectI::new(80, 60, w as i32 - 80, h as i32 - 60),
        [0xfa, 0xfa, 0xfa, 255],
    );
    img.fill_rect(
        RectI::new(80, 60, w as i32 - 80, 110),
        [0xd4, 0x78, 0x00, 255],
    );
    let mut y = 150;
    while y < h as i32 - 100 {
        let len = 300 + (y * 37 % 400);
        img.fill_rect(
            RectI::new(130, y, 130 + len, y + 10),
            [0x60, 0x60, 0x60, 255],
        );
        y += 28;
    }
    img
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "ui_preview.png".into());
    let scale: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    let (w, h) = (1400u32, 900u32);
    let img = background(w, h);
    let gfx = Rc::new(Gfx::new().unwrap());
    let settings = Settings::default();
    let g2 = gfx.clone();
    let mut s = Session::new(
        img.bounds(),
        vec![Monitor {
            rect: img.bounds(),
            dpi: (96.0 * scale) as u32,
        }],
        Tool::Blur,
        default_prefs(&settings),
        settings.tool_keys.clone(),
        Box::new(move |t, sz| g2.measure(t, sz)),
    );
    s.preselect(RectI::new(120, 90, 1000, 560));
    let mut next = 100;
    let mut add = |s: &mut Session, shape: Shape, color: Color, width: f32| {
        next += 1;
        s.doc.push(Annotation {
            id: next,
            shape,
            color,
            width,
        });
    };
    add(
        &mut s,
        Shape::Blur {
            r: RectI::new(130, 150, 520, 220),
            radius: 10,
        },
        Color::BLACK,
        1.0,
    );
    add(
        &mut s,
        Shape::Pixelate {
            r: RectI::new(130, 260, 450, 320),
            block: 12,
        },
        Color::BLACK,
        1.0,
    );
    add(
        &mut s,
        Shape::Redact {
            r: RectI::new(560, 150, 820, 180),
        },
        Color::BLACK,
        1.0,
    );
    add(
        &mut s,
        Shape::Highlighter {
            points: vec![PointF::new(130.0, 375.0), PointF::new(560.0, 375.0)],
        },
        Color::rgb(0xFF, 0xE6, 0x00),
        20.0,
    );
    add(
        &mut s,
        Shape::Arrow {
            a: PointF::new(900.0, 480.0),
            b: PointF::new(700.0, 300.0),
        },
        PALETTE[0],
        4.0,
    );
    add(
        &mut s,
        Shape::Ellipse {
            r: RectF::new(580.0, 360.0, 760.0, 420.0),
            filled: false,
        },
        PALETTE[4],
        3.0,
    );
    add(
        &mut s,
        Shape::Rect {
            r: RectF::new(140.0, 440.0, 420.0, 520.0),
            filled: false,
        },
        PALETTE[3],
        4.0,
    );
    let (tw, th) = gfx.measure("Secret stuff here", 24.0);
    add(
        &mut s,
        Shape::Text {
            origin: PointF::new(600.0, 470.0),
            text: "Secret stuff here".into(),
            size: 24.0,
            extent: (tw, th),
        },
        PALETTE[0],
        1.0,
    );
    add(
        &mut s,
        Shape::Pen {
            points: (0..40)
                .map(|i| {
                    PointF::new(
                        820.0 + i as f32 * 4.0,
                        230.0 + (i as f32 * 0.4).sin() * 20.0,
                    )
                })
                .collect(),
        },
        PALETTE[5],
        4.0,
    );
    // Hover the blur button with tooltip visible.
    let l = s.toolbar().unwrap();
    let r = l.rect_of(Button::Tool(Tool::Blur)).unwrap();
    s.on_mouse_move(PointF::new(r.left + 4.0, r.top + 4.0), Mods::default());

    unsafe {
        let bitmap = gfx
            .wic
            .CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)
            .unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = gfx
            .d2d
            .CreateWicBitmapRenderTarget(&bitmap, &props)
            .unwrap();
        let mut surf = Surface::new(rt).unwrap();
        let base = surf.bitmap(w, h, &img.data, img.stride()).unwrap();
        let view = img.view();
        let frame = scene::Frame {
            base: &base,
            img: &view,
            session: &s,
            palette: DARK,
            tooltip: true,
        };
        surf.begin();
        scene::draw(&gfx, &mut surf, &frame).unwrap();
        surf.end().unwrap();
        drop(surf);
        let mut px = Image::new(w, h);
        bitmap
            .CopyPixels(std::ptr::null(), w * 4, &mut px.data)
            .unwrap();
        px.force_opaque();
        std::fs::write(&out, encode(&gfx, &px, ImageFormat::Png, 100).unwrap()).unwrap();
        println!("wrote {out}");
    }
}
