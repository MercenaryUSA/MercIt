//! Flattening annotations into the final image, encoding, and saving.

use super::gfx::{Gfx, PixelSource, Surface};
use super::util::WideString;
use crate::annotation::Annotation;
use crate::geometry::RectI;
use crate::image::Image;
use crate::settings::ImageFormat;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use windows::core::{Error, Result, GUID, PWSTR};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, GetHGlobalFromStream, IPropertyBag2, PROPBAG2,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IStream, CLSCTX_INPROC_SERVER, STREAM_SEEK_SET,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_R4};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Pictures, FileOpenDialog, FileSaveDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderPath,
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FOS_STRICTFILETYPES,
    KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
};

/// Render the selected region with all annotations into a tightly packed,
/// opaque BGRA image of exactly the selection's pixel size. Uses a software WIC
/// render target, so it works even if the GPU device was lost.
pub fn flatten(
    gfx: &Gfx,
    src: &dyn PixelSource,
    sel: RectI,
    items: &[Annotation],
) -> Result<Image> {
    let img = src.pixels();
    let sel = sel.intersect(&img.bounds());
    if sel.is_empty() {
        return Err(Error::new(E_FAIL, "empty selection"));
    }
    let (w, h) = (sel.width() as u32, sel.height() as u32);
    unsafe {
        let bitmap =
            gfx.wic
                .CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = gfx.d2d.CreateWicBitmapRenderTarget(&bitmap, &props)?;
        let mut surf = Surface::new(rt)?;
        // Base: only the selected pixels are uploaded.
        let offset = sel.top as usize * img.stride + sel.left as usize * 4;
        let base = surf.bitmap(w, h, &img.data[offset..], img.stride)?;
        surf.begin();
        surf.rt.DrawBitmap(
            &base,
            Some(&super::gfx::rf(crate::geometry::RectF::new(
                0.0, 0.0, w as f32, h as f32,
            ))),
            1.0,
            windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
        surf.set_transform(-sel.left as f32, -sel.top as f32);
        for a in items {
            surf.draw_annotation(gfx, &img, a)?;
        }
        surf.set_transform(0.0, 0.0);
        surf.end()?;
        drop(surf);

        let mut out = Image::new(w, h);
        let stride = out.stride() as u32;
        bitmap.CopyPixels(std::ptr::null(), stride, &mut out.data)?;
        out.force_opaque();
        Ok(out)
    }
}

/// Encode to PNG or JPEG in memory. Pixels are written as 24-bit BGR: the
/// output carries no alpha channel and WIC adds no metadata blocks.
pub fn encode(gfx: &Gfx, img: &Image, format: ImageFormat, jpeg_quality: u8) -> Result<Vec<u8>> {
    let mut bgr = Vec::with_capacity(img.width as usize * img.height as usize * 3);
    let row = img.width as usize * 3;
    let stride = (row + 3) & !3;
    for y in 0..img.height as usize {
        let src = &img.data[y * img.stride()..][..img.stride()];
        for px in src.chunks_exact(4) {
            bgr.extend_from_slice(&px[..3]);
        }
        bgr.resize(bgr.len() + (stride - row), 0);
    }
    unsafe {
        let stream: IStream = CreateStreamOnHGlobal(Default::default(), true)?;
        let container: GUID = match format {
            ImageFormat::Png => GUID_ContainerFormatPng,
            ImageFormat::Jpeg => GUID_ContainerFormatJpeg,
        };
        let encoder = gfx.wic.CreateEncoder(&container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut bag: Option<IPropertyBag2> = None;
        encoder.CreateNewFrame(&mut frame, &mut bag)?;
        let frame: IWICBitmapFrameEncode = frame.ok_or_else(|| Error::new(E_FAIL, "no frame"))?;
        if let (ImageFormat::Jpeg, Some(bag)) = (format, &bag) {
            let name = WideString::new("ImageQuality");
            let prop = PROPBAG2 {
                pstrName: PWSTR(name.pcwstr().0 as *mut u16),
                ..Default::default()
            };
            let value = VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                        vt: VT_R4,
                        wReserved1: 0,
                        wReserved2: 0,
                        wReserved3: 0,
                        Anonymous: VARIANT_0_0_0 {
                            fltVal: jpeg_quality.clamp(1, 100) as f32 / 100.0,
                        },
                    }),
                },
            };
            bag.Write(1, &prop, &value)?;
        }
        frame.Initialize(bag.as_ref())?;
        frame.SetSize(img.width, img.height)?;
        let mut pf = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut pf)?;
        if pf != GUID_WICPixelFormat24bppBGR {
            return Err(Error::new(E_FAIL, "encoder rejected 24bpp BGR"));
        }
        frame.WritePixels(img.height, stride as u32, &bgr)?;
        frame.Commit()?;
        encoder.Commit()?;

        let hglobal = GetHGlobalFromStream(&stream)?;
        let size = GlobalSize(hglobal);
        let ptr = GlobalLock(hglobal) as *const u8;
        if ptr.is_null() {
            return Err(Error::from_win32());
        }
        // The HGLOBAL may be larger than the written stream; use the stream size.
        let mut stat = Default::default();
        stream.Stat(&mut stat, windows::Win32::System::Com::STATFLAG_NONAME)?;
        let len = (stat.cbSize as usize).min(size);
        let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
        let _ = GlobalUnlock(hglobal);
        let _ = stream.Seek(0, STREAM_SEEK_SET, None);
        Ok(bytes)
    }
}

pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

pub fn local_app_data() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir)
        .join("MercIt")
}

pub fn default_save_dir(configured: &str) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured.trim());
    }
    known_folder(&FOLDERID_Pictures)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MercIt")
}

/// Write bytes atomically-ish: temp file in the same directory, then rename.
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("mercit-tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub fn format_for_path(p: &Path) -> ImageFormat {
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        _ => ImageFormat::Png,
    }
}

/// Native folder picker. Returns `None` if the user cancelled.
pub fn pick_folder(owner: HWND, initial: &Path) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        let w = WideString::new(&initial.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(w.pcwstr(), None) {
            let _ = dlg.SetFolder(&item);
        }
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Native Save As dialog. Returns `None` if the user cancelled.
pub fn save_dialog(
    owner: HWND,
    dir: &Path,
    name: &str,
    format: ImageFormat,
) -> Result<Option<PathBuf>> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        let png_n = WideString::new("PNG image");
        let png_s = WideString::new("*.png");
        let jpg_n = WideString::new("JPEG image");
        let jpg_s = WideString::new("*.jpg;*.jpeg");
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: png_n.pcwstr(),
                pszSpec: png_s.pcwstr(),
            },
            COMDLG_FILTERSPEC {
                pszName: jpg_n.pcwstr(),
                pszSpec: jpg_s.pcwstr(),
            },
        ];
        dlg.SetFileTypes(&specs)?;
        dlg.SetFileTypeIndex(if format == ImageFormat::Jpeg { 2 } else { 1 })?;
        let ext = WideString::new(format.extension());
        dlg.SetDefaultExtension(ext.pcwstr())?;
        let fname = WideString::new(name);
        dlg.SetFileName(fname.pcwstr())?;
        let opts = dlg.GetOptions()?;
        dlg.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_STRICTFILETYPES)?;
        let _ = std::fs::create_dir_all(dir);
        let wdir = WideString::new(&dir.to_string_lossy());
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(wdir.pcwstr(), None) {
            let _ = dlg.SetFolder(&item);
        }
        if dlg.Show(Some(owner)).is_err() {
            return Ok(None); // cancelled (or failed to show)
        }
        let item = dlg.GetResult()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let s = p.to_string().map_err(|_| Error::new(E_FAIL, "bad path"))?;
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(Some(PathBuf::from(s)))
    }
}
