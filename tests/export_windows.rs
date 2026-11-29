//! Windows integration tests: flatten annotations through the real Direct2D /
//! WIC export path and verify pixels, and round-trip the encoders.
#![cfg(windows)]

use mercit::annotation::{Annotation, Color, Shape};
use mercit::geometry::{PointF, RectF, RectI};
use mercit::image::Image;
use mercit::settings::ImageFormat;
use mercit::win::export::{encode, flatten};
use mercit::win::gfx::Gfx;

fn com() {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn noise(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    let mut seed = 0x1234_5678u32;
    for b in img.data.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *b = seed as u8;
    }
    img
}

fn ann(id: u64, shape: Shape, color: Color) -> Annotation {
    Annotation {
        id,
        shape,
        color,
        width: 4.0,
    }
}

#[test]
fn flatten_without_annotations_is_exact_crop() {
    com();
    let gfx = Gfx::new().unwrap();
    let img = noise(300, 200);
    let sel = RectI::new(17, 23, 211, 160);
    let out = flatten(&gfx, &img.view(), sel, &[]).unwrap();
    assert_eq!(
        (out.width, out.height),
        (194, 137),
        "exact selected pixel size"
    );
    let expected = img.view().crop(sel);
    assert_eq!(out.data, expected.data, "pixel-exact copy of the selection");
}

#[test]
fn redaction_replaces_pixels_exactly() {
    com();
    let gfx = Gfx::new().unwrap();
    let img = noise(400, 300);
    let sel = RectI::new(50, 40, 350, 260);
    let red = RectI::new(70, 60, 180, 120);
    let color = Color::rgb(0, 0, 0);
    let items = [
        // Something drawn underneath must be covered too.
        ann(
            1,
            Shape::Line {
                a: PointF::new(60.0, 50.0),
                b: PointF::new(200.0, 130.0),
            },
            Color::WHITE,
        ),
        ann(2, Shape::Redact { r: red }, color),
    ];
    let out = flatten(&gfx, &img.view(), sel, &items).unwrap();
    for y in 0..out.height {
        for x in 0..out.width {
            let (ix, iy) = (x as i32 + sel.left, y as i32 + sel.top);
            let p = out.pixel(x, y);
            if red.contains(ix, iy) {
                assert_eq!(p, [0, 0, 0, 255], "redacted pixel at {ix},{iy}");
            }
        }
    }
    // Pixels just outside the redaction (and away from the line) are original.
    let o = img.view().crop(RectI::new(300, 250, 301, 251));
    assert_eq!(&out.pixel(300 - 50, 250 - 40)[..3], &o.pixel(0, 0)[..3]);
    let o = img.view().crop(RectI::new(180, 60, 181, 61));
    assert_eq!(
        &out.pixel(180 - 50, 60 - 40)[..3],
        &o.pixel(0, 0)[..3],
        "edge just right of redaction untouched"
    );
}

#[test]
fn redaction_partially_outside_selection() {
    com();
    let gfx = Gfx::new().unwrap();
    let img = noise(200, 200);
    let sel = RectI::new(50, 50, 150, 150);
    let items = [ann(
        1,
        Shape::Redact {
            r: RectI::new(0, 0, 80, 80),
        },
        Color::rgb(255, 0, 0),
    )];
    let out = flatten(&gfx, &img.view(), sel, &items).unwrap();
    assert_eq!(out.pixel(0, 0), [0, 0, 255, 255]);
    assert_eq!(out.pixel(29, 29), [0, 0, 255, 255]);
    assert_ne!(out.pixel(30, 30), [0, 0, 255, 255]);
}

#[test]
fn blur_and_pixelate_change_only_their_region() {
    com();
    let gfx = Gfx::new().unwrap();
    let img = noise(300, 300);
    let sel = RectI::new(0, 0, 300, 300);
    let blur = RectI::new(20, 20, 120, 120);
    let pix = RectI::new(150, 150, 250, 250);
    let items = [
        ann(1, Shape::Blur { r: blur, radius: 8 }, Color::BLACK),
        ann(2, Shape::Pixelate { r: pix, block: 10 }, Color::BLACK),
    ];
    let out = flatten(&gfx, &img.view(), sel, &items).unwrap();
    let orig = img.view().crop(sel);
    assert_eq!(out.pixel(5, 5), orig.pixel(5, 5));
    assert_eq!(out.pixel(140, 140), orig.pixel(140, 140));
    assert_ne!(out.pixel(70, 70), orig.pixel(70, 70));
    assert_eq!(
        out.pixel(150, 150),
        out.pixel(159, 159),
        "pixel block is uniform"
    );
}

#[test]
fn shapes_render_inside_selection_coordinates() {
    com();
    let gfx = Gfx::new().unwrap();
    let mut img = Image::new(200, 200);
    img.fill_rect(img.bounds(), [255, 255, 255, 255]);
    let sel = RectI::new(100, 100, 200, 200);
    let items = [ann(
        1,
        Shape::Rect {
            r: RectF::new(120.0, 120.0, 160.0, 160.0),
            filled: true,
        },
        Color::rgb(0, 0, 255),
    )];
    let out = flatten(&gfx, &img.view(), sel, &items).unwrap();
    assert_eq!(
        out.pixel(40, 40),
        [255, 0, 0, 255],
        "inside filled rect (BGRA)"
    );
    assert_eq!(out.pixel(5, 5), [255, 255, 255, 255]);
}

#[test]
fn encoders_produce_valid_files() {
    com();
    let gfx = Gfx::new().unwrap();
    let img = noise(64, 48);
    let png = encode(&gfx, &img, ImageFormat::Png, 100).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    // No text/metadata chunks.
    for tag in [b"tEXt", b"iTXt", b"zTXt", b"eXIf"] {
        assert!(
            !png.windows(4).any(|w| w == tag),
            "unexpected {:?} chunk",
            std::str::from_utf8(tag)
        );
    }
    let jpg = encode(&gfx, &img, ImageFormat::Jpeg, 80).unwrap();
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
}

#[test]
fn icon_png_decodes_pixel_exact_with_wic() {
    use windows::Win32::Graphics::Imaging::*;
    com();
    let gfx = Gfx::new().unwrap();
    let png = mercit::icon_art::icon_png(256);
    unsafe {
        let stream = gfx.wic.CreateStream().unwrap();
        stream.InitializeFromMemory(&png).unwrap();
        let dec = gfx
            .wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .unwrap();
        let frame = dec.GetFrame(0).unwrap();
        let conv = gfx.wic.CreateFormatConverter().unwrap();
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .unwrap();
        let mut px = vec![0u8; 256 * 256 * 4];
        conv.CopyPixels(std::ptr::null(), 256 * 4, &mut px).unwrap();
        assert_eq!(
            px,
            mercit::icon_art::icon_pixels(256),
            "WIC decodes our DEFLATE output exactly"
        );
    }
}
