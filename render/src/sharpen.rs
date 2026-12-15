//! Output sharpening, applied once at the final size (export, preview, thumb), as the server's
//! `pipeline.sharpen_pil` does: default capture sharpening (luminance unsharp mask, σ 0.7, as
//! OpenCV computes it) and then the user's Sharpening slider (Pillow's UnsharpMask, radius 1.5,
//! threshold 2, integer maths). Works on 8-bit RGB, like the server.

use crate::blur;
use rayon::prelude::*;

const CAPTURE_SIGMA: f32 = 0.7;
const CAPTURE_AMOUNT: f32 = 0.6;
const CAPTURE_THRESHOLD: f32 = 0.004;

/// OpenCV's Gaussian kernel for a float image: size round(σ·8+1)|1, normalised.
fn cv_kernel(sigma: f32) -> Vec<f32> {
    let n = ((sigma * 8.0 + 1.0).round() as usize) | 1;
    let half = (n / 2) as i32;
    let k: Vec<f64> = (-half..=half).map(|x| (-(x * x) as f64 / (2.0 * (sigma as f64).powi(2))).exp()).collect();
    let s: f64 = k.iter().sum();
    k.iter().map(|v| (v / s) as f32).collect()
}

/// BORDER_REFLECT_101: …2 1 | 0 1 2 … n-1 | n-2 …
#[inline]
fn reflect101(i: isize, n: isize) -> usize {
    if n == 1 {
        return 0;
    }
    let mut i = i;
    while i < 0 || i >= n {
        if i < 0 {
            i = -i;
        }
        if i >= n {
            i = 2 * n - 2 - i;
        }
    }
    i as usize
}

fn cv_blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let k = cv_kernel(sigma);
    let half = (k.len() / 2) as isize;
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..(y + 1) * w];
        for (x, o) in row.iter_mut().enumerate() {
            *o = k.iter().enumerate().map(|(j, kv)| kv * s[reflect101(x as isize + j as isize - half, w as isize)]).sum();
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = k.iter().enumerate().map(|(j, kv)| kv * tmp[reflect101(y as isize + j as isize - half, h as isize) * w + x]).sum();
        }
    });
    out
}

/// The server's `capture_sharpen` on 8-bit RGB, in place.
pub fn capture(rgb: &mut [u8], w: usize, h: usize) {
    let f: Vec<[f32; 3]> = rgb.par_chunks(3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]).collect();
    let y: Vec<f32> = f.par_iter().map(|c| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722).collect();
    let b = cv_blur(&y, w, h, CAPTURE_SIGMA);
    rgb.par_chunks_mut(3).enumerate().for_each(|(i, o)| {
        let mut d = y[i] - b[i];
        if d.abs() < CAPTURE_THRESHOLD {
            d = 0.0;
        }
        for c in 0..3 {
            o[c] = ((f[i][c] + CAPTURE_AMOUNT * d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
}

/// Pillow's `UnsharpMask(radius, percent, threshold)` on 8-bit RGB, in place.
pub fn unsharp(rgb: &mut [u8], w: usize, h: usize, radius: f32, percent: i32, threshold: i32) {
    let src: Vec<[f32; 3]> = rgb.chunks(3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]).collect();
    let blurred = blur::gaussian_rgb(src, w, h, radius);
    rgb.par_chunks_mut(3).zip(blurred.par_iter()).for_each(|(o, b)| {
        for c in 0..3 {
            let i = o[c] as i32;
            let diff = i - (b[c] * 255.0).round() as i32;
            if diff.abs() >= threshold {
                o[c] = (i + diff * percent / 100).clamp(0, 255) as u8;
            }
        }
    });
}

/// The server's `sharpen_pil`: capture sharpening, then the user's slider (0..1).
pub fn output(rgb: &mut [u8], w: usize, h: usize, amount: f32) {
    capture(rgb, w, h);
    if amount > 0.0 {
        unsharp(rgb, w, h, 1.5, (150.0 * amount).round() as i32, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kernel_shape() {
        let k = cv_kernel(0.7);
        assert_eq!(k.len(), 7);
        assert!((k.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(reflect101(-1, 5), 1);
        assert_eq!(reflect101(5, 5), 3);
    }
}
