//! CPU pixel operations on 32-bit BGRA images.
//!
//! The captured desktop is never copied as a whole: effects read directly from
//! the capture buffer through [`ImageView`] and only produce buffers the size of
//! the affected region. Alpha in captured data is undefined (GDI leaves it 0), so
//! every buffer produced here is forced opaque.

use crate::geometry::RectI;

/// Borrowed BGRA pixels with an explicit row stride in bytes.
#[derive(Clone, Copy)]
pub struct ImageView<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub data: &'a [u8],
}

/// Owned, tightly packed BGRA pixels (stride = width * 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; width as usize * height as usize * 4],
        }
    }
    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }
    pub fn view(&self) -> ImageView<'_> {
        ImageView {
            width: self.width,
            height: self.height,
            stride: self.stride(),
            data: &self.data,
        }
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = y as usize * self.stride() + x as usize * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
    /// Fill a rectangle with an opaque colour (BGRA order). Used for redaction.
    pub fn fill_rect(&mut self, r: RectI, bgra: [u8; 4]) {
        let r = r.intersect(&self.bounds());
        let stride = self.stride();
        for y in r.top..r.bottom {
            let row = &mut self.data[y as usize * stride..][..stride];
            for px in row[r.left as usize * 4..r.right as usize * 4].chunks_exact_mut(4) {
                px.copy_from_slice(&bgra);
            }
        }
    }
    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.width as i32, self.height as i32)
    }
    pub fn force_opaque(&mut self) {
        for a in self.data.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
    }
}

impl ImageView<'_> {
    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.width as i32, self.height as i32)
    }

    /// Copy a region into a new opaque image. The region is clipped to the image.
    pub fn crop(&self, r: RectI) -> Image {
        let r = r.intersect(&self.bounds());
        let mut out = Image::new(r.width().max(0) as u32, r.height().max(0) as u32);
        if r.is_empty() {
            return out;
        }
        let row_bytes = r.width() as usize * 4;
        for (i, y) in (r.top..r.bottom).enumerate() {
            let src = &self.data[y as usize * self.stride + r.left as usize * 4..][..row_bytes];
            out.data[i * row_bytes..][..row_bytes].copy_from_slice(src);
        }
        out.force_opaque();
        out
    }
}

/// Gaussian-like blur of `r`, sampling the surrounding pixels so the blur has no
/// hard frame at the rectangle edges. Three box-blur passes approximate a
/// Gaussian closely and run in O(pixels) regardless of radius.
pub fn blur_region(src: ImageView, r: RectI, radius: u32) -> Image {
    let r = r.intersect(&src.bounds());
    if r.is_empty() || radius == 0 {
        return src.crop(r);
    }
    let margin = (radius * 3) as i32;
    let outer = RectI::new(
        r.left - margin,
        r.top - margin,
        r.right + margin,
        r.bottom + margin,
    )
    .intersect(&src.bounds());
    let mut work = src.crop(outer);
    let (w, h) = (work.width as usize, work.height as usize);
    let mut tmp = vec![0u8; work.data.len()];
    for _ in 0..3 {
        box_blur_h(&work.data, &mut tmp, w, h, radius as usize);
        box_blur_v(&tmp, &mut work.data, w, h, radius as usize);
    }
    work.view().crop(r.offset(-outer.left, -outer.top))
}

fn box_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let window = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &src[y * w * 4..][..w * 4];
        let out = &mut dst[y * w * 4..][..w * 4];
        for c in 0..3 {
            let at = |x: isize| row[(x.clamp(0, w as isize - 1) as usize) * 4 + c] as u32;
            let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for x in 0..w {
                out[x * 4 + c] = ((sum + window / 2) / window) as u8;
                sum += at(x as isize + r as isize + 1);
                sum -= at(x as isize - r as isize);
            }
        }
        for x in 0..w {
            out[x * 4 + 3] = 255;
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let window = (2 * r + 1) as u32;
    let stride = w * 4;
    for x in 0..w {
        for c in 0..3 {
            let at =
                |y: isize| src[(y.clamp(0, h as isize - 1) as usize) * stride + x * 4 + c] as u32;
            let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for y in 0..h {
                dst[y * stride + x * 4 + c] = ((sum + window / 2) / window) as u8;
                sum += at(y as isize + r as isize + 1);
                sum -= at(y as isize - r as isize);
            }
        }
        for y in 0..h {
            dst[y * stride + x * 4 + 3] = 255;
        }
    }
}

/// Replace each `block` x `block` cell of `r` with its average colour. Cells are
/// aligned to the rectangle's top-left corner.
pub fn pixelate_region(src: ImageView, r: RectI, block: u32) -> Image {
    let r = r.intersect(&src.bounds());
    let mut out = src.crop(r);
    let block = block.max(1) as usize;
    let (w, h) = (out.width as usize, out.height as usize);
    let stride = out.stride();
    let mut by = 0;
    while by < h {
        let bh = block.min(h - by);
        let mut bx = 0;
        while bx < w {
            let bw = block.min(w - bx);
            let mut sum = [0u32; 3];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y * stride + x * 4;
                    for (acc, v) in sum.iter_mut().zip(&out.data[i..i + 3]) {
                        *acc += *v as u32;
                    }
                }
            }
            let n = (bw * bh) as u32;
            let avg = [
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                255,
            ];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y * stride + x * 4;
                    out.data[i..i + 4].copy_from_slice(&avg);
                }
            }
            bx += block;
        }
        by += block;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize * 4;
                img.data[i] = (x * 7 % 256) as u8;
                img.data[i + 1] = (y * 13 % 256) as u8;
                img.data[i + 2] = ((x + y) * 3 % 256) as u8;
                img.data[i + 3] = 0; // like GDI captures
            }
        }
        img
    }

    #[test]
    fn crop_exact_and_opaque() {
        let img = gradient(50, 40);
        let c = img.view().crop(RectI::new(10, 5, 30, 25));
        assert_eq!((c.width, c.height), (20, 20));
        let p = c.pixel(0, 0);
        let o = img.pixel(10, 5);
        assert_eq!(&p[..3], &o[..3]);
        assert_eq!(p[3], 255);
    }

    #[test]
    fn crop_clips_to_bounds() {
        let img = gradient(10, 10);
        let c = img.view().crop(RectI::new(-5, -5, 5, 5));
        assert_eq!((c.width, c.height), (5, 5));
        assert!(img.view().crop(RectI::new(20, 20, 30, 30)).data.is_empty());
    }

    #[test]
    fn redaction_replaces_every_pixel() {
        let mut img = gradient(40, 30);
        let r = RectI::new(5, 6, 25, 20);
        img.fill_rect(r, [0, 0, 0, 255]);
        for y in 0..30 {
            for x in 0..40 {
                let inside = r.contains(x as i32, y as i32);
                let p = img.pixel(x, y);
                if inside {
                    assert_eq!(p, [0, 0, 0, 255]);
                } else {
                    assert_eq!(p[3], 0, "outside pixels untouched");
                }
            }
        }
    }

    #[test]
    fn blur_of_flat_region_is_identity() {
        let mut img = Image::new(30, 30);
        img.fill_rect(img.bounds(), [40, 80, 120, 255]);
        let b = blur_region(img.view(), RectI::new(5, 5, 25, 25), 4);
        assert!(b.data.chunks_exact(4).all(|p| p == [40, 80, 120, 255]));
    }

    #[test]
    fn blur_smooths_edges_and_keeps_size() {
        let mut img = Image::new(40, 10);
        img.fill_rect(RectI::new(20, 0, 40, 10), [255, 255, 255, 255]);
        let b = blur_region(img.view(), RectI::new(10, 0, 30, 10), 3);
        assert_eq!((b.width, b.height), (20, 10));
        let left = b.pixel(0, 5)[0];
        let mid = b.pixel(10, 5)[0];
        let right = b.pixel(19, 5)[0];
        assert!(left < mid && mid < right, "{left} {mid} {right}");
        assert!(mid > 60 && mid < 200);
    }

    #[test]
    fn pixelate_blocks_are_uniform() {
        let img = gradient(32, 32);
        let p = pixelate_region(img.view(), RectI::new(0, 0, 32, 32), 8);
        for by in 0..4 {
            for bx in 0..4 {
                let first = p.pixel(bx * 8, by * 8);
                for y in 0..8 {
                    for x in 0..8 {
                        assert_eq!(p.pixel(bx * 8 + x, by * 8 + y), first);
                    }
                }
            }
        }
    }

    #[test]
    fn pixelate_partial_blocks() {
        let img = gradient(10, 7);
        let p = pixelate_region(img.view(), RectI::new(0, 0, 10, 7), 4);
        assert_eq!((p.width, p.height), (10, 7));
        assert_eq!(p.pixel(8, 4), p.pixel(9, 6));
    }
}
