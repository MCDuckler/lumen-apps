//! Gaussian blur as the server's CPU path does it: Pillow's `GaussianBlur(radius=sigma)`,
//! three passes of an "extended" box blur (a box with fractional edge weights whose variance
//! matches the Gaussian's), each pass rounded to 8 bits, edges clamped. Matching Pillow (not a
//! textbook Gaussian) keeps halation and bloom identical to the server's renders.

use rayon::prelude::*;

const PASSES: usize = 3;

/// Pillow's `_gaussian_blur_radius`: the box radius (fractional) for one of `passes`.
pub fn box_radius(sigma: f32, passes: usize) -> f32 {
    let sigma2 = sigma * sigma / passes as f32;
    let l_big = (sigma2 * 12.0 + 1.0).sqrt();
    let l = ((l_big - 1.0) / 2.0).floor();
    let mut a = (2.0 * l + 1.0) * (l * (l + 1.0) - 3.0 * sigma2);
    a /= 6.0 * (sigma2 - (l + 1.0) * (l + 1.0));
    l + a
}

/// One box pass over a line of `C`-channel pixels, 8-bit rounded like Pillow's fixed-point
/// maths, edges clamped.
fn line<const C: usize>(src: &[[f32; C]], dst: &mut [[f32; C]], radius: f32) {
    let n = src.len() as isize;
    let r = radius.floor() as isize;
    let ww = 1.0 / (radius * 2.0 + 1.0);
    let fw = (1.0 - (r * 2 + 1) as f32 * ww) / 2.0;
    let at = |i: isize| src[i.clamp(0, n - 1) as usize];
    // running sum of the full-weight window [x-r, x+r]
    let mut sum = [0.0f32; C];
    for i in -r..=r {
        let v = at(i);
        for c in 0..C {
            sum[c] += v[c];
        }
    }
    for x in 0..n {
        let (lo, hi, add, sub) = (at(x - r - 1), at(x + r + 1), at(x + r + 1), at(x - r));
        let d = &mut dst[x as usize];
        for c in 0..C {
            let v = sum[c] * ww + (lo[c] + hi[c]) * fw;
            d[c] = (v * 255.0 + 0.5).floor() / 255.0;
            sum[c] += add[c] - sub[c];
        }
    }
}

#[inline]
fn quantise(v: f32) -> f32 {
    ((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8) as f32 / 255.0
}

fn blur<const C: usize>(mut a: Vec<[f32; C]>, w: usize, h: usize, sigma: f32) -> Vec<[f32; C]> {
    a.par_iter_mut().for_each(|p| *p = p.map(quantise));
    if sigma <= 0.0 || w == 0 || h == 0 {
        return a;
    }
    let radius = box_radius(sigma, PASSES);
    let mut b = vec![[0.0f32; C]; w * h];
    for _ in 0..PASSES {
        a.par_chunks(w).zip(b.par_chunks_mut(w)).for_each(|(s, d)| line(s, d, radius));
        std::mem::swap(&mut a, &mut b);
    }
    // columns: transpose, blur rows, transpose back
    transpose(&a, &mut b, w, h);
    for _ in 0..PASSES {
        b.par_chunks(h).zip(a.par_chunks_mut(h)).for_each(|(s, d)| line(s, d, radius));
        std::mem::swap(&mut a, &mut b);
    }
    transpose(&b, &mut a, h, w);
    a
}

/// Blurs one channel (row-major `w`×`h`); input clipped and 8-bit quantised first.
pub fn gaussian_gray(src: Vec<f32>, w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let a: Vec<[f32; 1]> = src.into_iter().map(|v| [v]).collect();
    blur(a, w, h, sigma).into_iter().map(|v| v[0]).collect()
}

pub fn gaussian_rgb(src: Vec<[f32; 3]>, w: usize, h: usize, sigma: f32) -> Vec<[f32; 3]> {
    blur(src, w, h, sigma)
}

/// Cache-blocked transpose of a `w`×`h` image into `out` (`h`×`w`).
fn transpose<T: Copy + Send + Sync>(src: &[T], out: &mut [T], w: usize, h: usize) {
    const B: usize = 32;
    out.par_chunks_mut(h * B).enumerate().for_each(|(bx, block)| {
        let x0 = bx * B;
        let xs = block.len() / h;
        for y0 in (0..h).step_by(B) {
            for y in y0..(y0 + B).min(h) {
                let row = &src[y * w + x0..y * w + x0 + xs];
                for (dx, v) in row.iter().enumerate() {
                    block[dx * h + y] = *v;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_stays_flat_and_energy_spreads() {
        let w = 41;
        let flat = vec![0.5f32; w * w];
        assert!(gaussian_gray(flat, w, w, 3.0).iter().all(|v| (v - 128.0 / 255.0).abs() < 1.5 / 255.0));
        let mut dot = vec![0.0f32; w * w];
        dot[20 * w + 20] = 1.0;
        let b = gaussian_gray(dot, w, w, 2.0);
        assert!(b[20 * w + 20] < 0.2 && b[20 * w + 22] > 0.0);
    }

    #[test]
    fn radius_matches_pillow() {
        // sigma 5, 3 passes: sigma² per pass 8.33, l = 4, a = 0.45 (checked against Pillow
        // output in tests/parity.rs)
        assert!((box_radius(5.0, 3) - 4.45).abs() < 0.01, "{}", box_radius(5.0, 3));
    }
}

#[test]
fn transpose_round_trips() {
    let (w, h) = (70, 45);
    let src: Vec<u32> = (0..(w * h) as u32).collect();
    let mut t = vec![0; w * h];
    let mut back = vec![0; w * h];
    transpose(&src, &mut t, w, h);
    assert_eq!(t[3 * h + 7], src[7 * w + 3]);
    transpose(&t, &mut back, h, w);
    assert_eq!(src, back);
}
