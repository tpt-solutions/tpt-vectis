// SPDX-License-Identifier: MIT OR Apache-2.0
//! BC1 (DXT1) texture compression of a raw RGBA image.
//!
//! Input (`.rgba`): the 4-byte magic `RGBA`, then `width` and `height` as u32 little-endian,
//! then `width * height * 4` bytes of RGBA8 pixels in row-major order. Width and height must be
//! multiples of four.
//!
//! Output: the 4-byte magic `BC1 `, `width` and `height` as u32 little-endian, then one 8-byte
//! block per 4x4 tile in row-major block order. Each block is two RGB565 endpoints (`c0` then
//! `c1`) and sixteen 2-bit indices, pixel 0 in the low bits.
//!
//! The encoder is deterministic. It takes each block's per-channel bounding box as the two
//! endpoints, which is fast but not optimal. Alpha is ignored: the output is opaque.
//!
//! Limitation: each 4x4 block is approximated by points on one line between two colours. Colour
//! that varies along two axes inside a block (a diagonal gradient, for example) can have large
//! errors at the block's corners. Smooth one-axis gradients and flat areas compress well. A
//! higher-quality encoder (a least-squares endpoint fit) is the fix, and is not implemented.

use tpt_vectis_dag::{ImportError, Importer};

const INPUT_MAGIC: &[u8; 4] = b"RGBA";
const OUTPUT_MAGIC: &[u8; 4] = b"BC1 ";

/// Compresses `.rgba` images to BC1.
#[derive(Debug, Clone)]
pub struct Bc1Compressor {
    name: String,
}

impl Bc1Compressor {
    /// `name` is the importer id, for example `bc1-compress`.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// Compress one `.rgba` image.
    pub fn compress(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let (width, height, pixels) = read_rgba(bytes)?;
        let mut out = Vec::with_capacity(12 + (width / 4) * (height / 4) * 8);
        out.extend_from_slice(OUTPUT_MAGIC);
        out.extend_from_slice(&(width as u32).to_le_bytes());
        out.extend_from_slice(&(height as u32).to_le_bytes());
        for by in (0..height).step_by(4) {
            for bx in (0..width).step_by(4) {
                let mut tile = [[0u8; 3]; 16];
                for (k, px) in tile.iter_mut().enumerate() {
                    let x = bx + k % 4;
                    let y = by + k / 4;
                    let i = (y * width + x) * 4;
                    *px = [pixels[i], pixels[i + 1], pixels[i + 2]];
                }
                out.extend_from_slice(&encode_block(&tile));
            }
        }
        Ok(out)
    }
}

fn read_rgba(bytes: &[u8]) -> Result<(usize, usize, &[u8]), String> {
    if bytes.len() < 12 || &bytes[0..4] != INPUT_MAGIC {
        return Err("not an RGBA image (missing `RGBA` header)".into());
    }
    let width = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let height = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if width == 0 || height == 0 || width % 4 != 0 || height % 4 != 0 {
        return Err(format!(
            "{width}x{height} is not a non-empty multiple of 4 in each direction"
        ));
    }
    let pixels = &bytes[12..];
    if pixels.len() != width * height * 4 {
        return Err(format!(
            "expected {} pixel bytes for {width}x{height}, found {}",
            width * height * 4,
            pixels.len()
        ));
    }
    Ok((width, height, pixels))
}

/// Quantize to RGB565 with rounding to nearest.
fn to565(c: [u8; 3]) -> u16 {
    let r = (u32::from(c[0]) * 31 + 127) / 255;
    let g = (u32::from(c[1]) * 63 + 127) / 255;
    let b = (u32::from(c[2]) * 31 + 127) / 255;
    ((r << 11) | (g << 5) | b) as u16
}

/// Expand RGB565 back to 8 bits per channel, with the high bits replicated.
fn from565(c: u16) -> [u8; 3] {
    let r = ((c >> 11) & 31) as u32;
    let g = ((c >> 5) & 63) as u32;
    let b = (c & 31) as u32;
    [
        ((r << 3) | (r >> 2)) as u8,
        ((g << 2) | (g >> 4)) as u8,
        ((b << 3) | (b >> 2)) as u8,
    ]
}

fn encode_block(tile: &[[u8; 3]; 16]) -> [u8; 8] {
    let mut lo = [255u8; 3];
    let mut hi = [0u8; 3];
    for px in tile {
        for ch in 0..3 {
            lo[ch] = lo[ch].min(px[ch]);
            hi[ch] = hi[ch].max(px[ch]);
        }
    }
    let mut c0 = to565(hi);
    let mut c1 = to565(lo);
    // Four-colour mode requires c0 > c1. Equal endpoints are fine and give one colour.
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let p0 = from565(c0);
    let p1 = from565(c1);
    let mix =
        |a: u8, b: u8, wa: u32, wb: u32| ((u32::from(a) * wa + u32::from(b) * wb + 1) / 3) as u8;
    let palette = [
        p0,
        p1,
        [0, 1, 2].map(|ch| mix(p0[ch], p1[ch], 2, 1)),
        [0, 1, 2].map(|ch| mix(p0[ch], p1[ch], 1, 2)),
    ];

    let mut indices = 0u32;
    for (k, px) in tile.iter().enumerate() {
        let (best, _) = palette
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let d: i64 = (0..3)
                    .map(|ch| (i64::from(px[ch]) - i64::from(p[ch])).pow(2))
                    .sum();
                (i, d)
            })
            .min_by_key(|&(i, d)| (d, i))
            .expect("palette is non-empty");
        indices |= (best as u32) << (2 * k);
    }

    let mut block = [0u8; 8];
    block[0..2].copy_from_slice(&c0.to_le_bytes());
    block[2..4].copy_from_slice(&c1.to_le_bytes());
    block[4..8].copy_from_slice(&indices.to_le_bytes());
    block
}

/// Decode a BC1 image written by [`Bc1Compressor`] back to RGBA8 (alpha set to 255).
pub fn decode_bc1(bytes: &[u8]) -> Result<(usize, usize, Vec<[u8; 4]>), String> {
    if bytes.len() < 12 || &bytes[0..4] != OUTPUT_MAGIC {
        return Err("not a BC1 image".into());
    }
    let width = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let height = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let blocks = (width / 4) * (height / 4);
    if bytes.len() != 12 + blocks * 8 {
        return Err("BC1 payload has the wrong length".into());
    }
    let mut out = vec![[0u8; 4]; width * height];
    for b in 0..blocks {
        let at = 12 + b * 8;
        let c0 = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let c1 = u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]);
        let indices =
            u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        let (p0, p1) = (from565(c0), from565(c1));
        let mix = |a: u8, b: u8, wa: u32, wb: u32| {
            ((u32::from(a) * wa + u32::from(b) * wb + 1) / 3) as u8
        };
        let palette = [
            p0,
            p1,
            [0, 1, 2].map(|ch| mix(p0[ch], p1[ch], 2, 1)),
            [0, 1, 2].map(|ch| mix(p0[ch], p1[ch], 1, 2)),
        ];
        let (bx, by) = ((b % (width / 4)) * 4, (b / (width / 4)) * 4);
        for k in 0..16 {
            let idx = ((indices >> (2 * k)) & 3) as usize;
            let p = palette[idx];
            let (x, y) = (bx + k % 4, by + k / 4);
            out[y * width + x] = [p[0], p[1], p[2], 255];
        }
    }
    Ok((width, height, out))
}

impl Importer for Bc1Compressor {
    fn name(&self) -> &str {
        &self.name
    }

    fn accepts(&self, extension: &str) -> bool {
        extension == "rgba"
    }

    fn import(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
        self.compress(bytes).map_err(|reason| ImportError {
            path: path.to_owned(),
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(width: usize, height: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(INPUT_MAGIC);
        out.extend_from_slice(&(width as u32).to_le_bytes());
        out.extend_from_slice(&(height as u32).to_le_bytes());
        for y in 0..height {
            for x in 0..width {
                out.extend_from_slice(&f(x, y));
            }
        }
        out
    }

    #[test]
    fn solid_colour_survives_565_quantization_closely() {
        let input = rgba(8, 4, |_, _| [200, 100, 50, 255]);
        let out = Bc1Compressor::new("bc1").compress(&input).unwrap();
        let (w, h, pixels) = decode_bc1(&out).unwrap();
        assert_eq!((w, h), (8, 4));
        for p in pixels {
            assert!((i32::from(p[0]) - 200).abs() <= 4);
            assert!((i32::from(p[1]) - 100).abs() <= 4);
            assert!((i32::from(p[2]) - 50).abs() <= 4);
        }
    }

    #[test]
    fn one_dimensional_gradient_error_is_bounded() {
        // BC1 interpolates along a line between two endpoints, so a gradient on one axis is the
        // case it represents well. A two-axis gradient inside one block is not (see module docs).
        let input = rgba(16, 16, |x, _| [(x * 16) as u8, 100, 128, 255]);
        let out = Bc1Compressor::new("bc1").compress(&input).unwrap();
        let (_, _, decoded) = decode_bc1(&out).unwrap();
        let mut worst = (0, 0, 0);
        for (i, p) in decoded.iter().enumerate() {
            let src = &input[12 + i * 4..12 + i * 4 + 4];
            for ch in 0..3 {
                let e = (i32::from(p[ch]) - i32::from(src[ch])).abs();
                if e > worst.0 {
                    worst = (e, i, ch);
                }
            }
        }
        let (i, ch) = (worst.1, worst.2);
        assert!(
            worst.0 <= 16,
            "worst error {} at pixel {i} channel {ch}: decoded {:?}, source {:?}",
            worst.0,
            decoded[i],
            &input[12 + i * 4..12 + i * 4 + 4]
        );
    }

    #[test]
    fn output_size_is_eight_bytes_per_block() {
        let input = rgba(12, 8, |_, _| [0, 0, 0, 255]);
        let out = Bc1Compressor::new("bc1").compress(&input).unwrap();
        assert_eq!(out.len(), 12 + (12 / 4) * (8 / 4) * 8);
    }

    #[test]
    fn compression_is_deterministic() {
        let input = rgba(8, 8, |x, y| [(x * 30) as u8, (y * 30) as u8, 7, 255]);
        let c = Bc1Compressor::new("bc1");
        assert_eq!(c.compress(&input).unwrap(), c.compress(&input).unwrap());
    }

    #[test]
    fn bad_inputs_are_refused() {
        let c = Bc1Compressor::new("bc1");
        assert!(c.compress(b"PNG?").unwrap_err().contains("RGBA"));
        let odd = rgba(5, 4, |_, _| [0, 0, 0, 0]);
        assert!(c.compress(&odd).unwrap_err().contains("multiple of 4"));
        let mut short = rgba(4, 4, |_, _| [0, 0, 0, 0]);
        short.pop();
        assert!(c.compress(&short).unwrap_err().contains("pixel bytes"));
    }
}
