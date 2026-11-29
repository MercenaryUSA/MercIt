//! The MercIt icon, defined as code so it can be rendered at any size both at
//! runtime (tray fallback) and at build time (exe icon resource, see build.rs).
//! Also contains a tiny PNG encoder (fixed-Huffman DEFLATE with run matches)
//! used for the 256 px icon layer. Dependency free on purpose: build.rs
//! includes this file directly.

/// Straight (non-premultiplied) BGRA pixels, `size` x `size`, top-down: an
/// accent-blue rounded square with white crop corners.
pub fn icon_pixels(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    const SS: u32 = 4;
    let inside = |x: f32, y: f32| -> Option<[f32; 3]> {
        let (lo, hi, rad) = (0.03f32, 0.97f32, 0.22f32);
        let cx = x.clamp(lo + rad, hi - rad);
        let cy = y.clamp(lo + rad, hi - rad);
        if x < lo || x > hi || y < lo || y > hi || (x - cx).powi(2) + (y - cy).powi(2) > rad * rad {
            return None;
        }
        let bar = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x <= x1 && y >= y0 && y <= y1;
        let t = 0.10;
        let white = bar(0.20, 0.20, 0.56, 0.20 + t)
            || bar(0.20, 0.20, 0.20 + t, 0.56)
            || bar(0.44, 0.80 - t, 0.80, 0.80)
            || bar(0.80 - t, 0.44, 0.80, 0.80);
        Some(if white {
            [1.0, 1.0, 1.0]
        } else {
            [0.0, 0.47, 0.83]
        })
    };
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 3];
            let mut cov = 0.0f32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let fx = (x as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let fy = (y as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    if let Some(c) = inside(fx, fy) {
                        for (a, v) in acc.iter_mut().zip(c) {
                            *a += v;
                        }
                        cov += 1.0;
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            if cov > 0.0 {
                px[i] = (acc[2] / cov * 255.0) as u8;
                px[i + 1] = (acc[1] / cov * 255.0) as u8;
                px[i + 2] = (acc[0] / cov * 255.0) as u8;
                px[i + 3] = (cov / (SS * SS) as f32 * 255.0) as u8;
            }
        }
    }
    px
}

/// Icon image as a classic DIB (BITMAPINFOHEADER + bottom-up BGRA + AND mask),
/// the format of one RT_ICON resource / ICO entry.
pub fn icon_dib(size: u32) -> Vec<u8> {
    let px = icon_pixels(size);
    let mask_row = (size.div_ceil(32) * 4) as usize;
    let mut out = Vec::new();
    let put32 = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_le_bytes());
    put32(&mut out, 40);
    put32(&mut out, size);
    put32(&mut out, size * 2);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    put32(&mut out, 0);
    put32(&mut out, size * size * 4 + mask_row as u32 * size);
    for _ in 0..4 {
        put32(&mut out, 0);
    }
    let row = size as usize * 4;
    for y in (0..size as usize).rev() {
        out.extend_from_slice(&px[y * row..][..row]);
    }
    out.resize(out.len() + mask_row * size as usize, 0);
    out
}

/// Icon image as PNG (used for the 256 px layer).
pub fn icon_png(size: u32) -> Vec<u8> {
    let bgra = icon_pixels(size);
    let mut rgba = bgra.clone();
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    png_encode(size, size, &rgba)
}

/// Encode straight RGBA8 pixels as a PNG.
pub fn png_encode(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = w as usize * 4 + 1;
    let mut raw = Vec::with_capacity(stride * h as usize);
    for y in 0..h as usize {
        raw.push(0); // filter: none
        raw.extend_from_slice(&rgba[y * w as usize * 4..][..w as usize * 4]);
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib(&raw, &[4, stride]));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, len: u32) {
        self.acc |= v << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// Huffman codes are stored most-significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(r, len);
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn lit(b: &mut Bits, v: u32) {
    match v {
        0..=143 => b.code(0x30 + v, 8),
        144..=255 => b.code(0x190 + v - 144, 9),
        256..=279 => b.code(v - 256, 7),
        _ => b.code(0xC0 + v - 280, 8),
    }
}

/// zlib stream with one fixed-Huffman block. Only matches at the given
/// distances are searched (previous pixel, row above): ideal for flat art.
pub fn zlib(data: &[u8], distances: &[usize]) -> Vec<u8> {
    let mut b = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        n: 0,
    };
    b.put(1, 1); // final block
    b.put(1, 2); // fixed Huffman
    let mut i = 0;
    while i < data.len() {
        let mut best = (0usize, 0usize);
        for &d in distances {
            if d == 0 || d > i || d > 32768 {
                continue;
            }
            let mut l = 0;
            while l < 258 && i + l < data.len() && data[i + l] == data[i + l - d] {
                l += 1;
            }
            if l > best.0 {
                best = (l, d);
            }
        }
        if best.0 >= 3 {
            let (l, d) = best;
            let li = LEN_BASE.iter().rposition(|&x| x as usize <= l).unwrap();
            lit(&mut b, 257 + li as u32);
            b.put((l - LEN_BASE[li] as usize) as u32, LEN_EXTRA[li] as u32);
            let di = DIST_BASE.iter().rposition(|&x| x as usize <= d).unwrap();
            b.code(di as u32, 5);
            b.put((d - DIST_BASE[di] as usize) as u32, DIST_EXTRA[di] as u32);
            i += l;
        } else {
            lit(&mut b, data[i] as u32);
            i += 1;
        }
    }
    lit(&mut b, 256);
    if b.n > 0 {
        b.out.push(b.acc as u8);
    }
    let (mut s1, mut s2) = (1u32, 0u32);
    for &x in data {
        s1 = (s1 + x as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    b.out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    b.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn icon_is_opaque_inside_transparent_corner() {
        let p = icon_pixels(64);
        assert_eq!(p[3], 0, "corner transparent");
        let c = ((32 * 64 + 32) * 4) as usize;
        assert_eq!(p[c + 3], 255, "centre opaque");
    }

    #[test]
    fn png_is_well_formed_and_compresses() {
        let png = icon_png(256);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(
            png.len() < 40_000,
            "flat art should compress, got {}",
            png.len()
        );
        assert!(png.ends_with(&[0xAE, 0x42, 0x60, 0x82]), "IEND crc");
    }

    #[test]
    fn dib_size_matches_header() {
        let d = icon_dib(32);
        assert_eq!(d.len(), 40 + 32 * 32 * 4 + 4 * 32);
    }
}
