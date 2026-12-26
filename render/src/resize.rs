//! Downscaling as the server does it: Pillow's `Image.thumbnail` (its size rounding) with the
//! LANCZOS filter, in Pillow's 8-bit fixed-point maths (a horizontal pass, then a vertical
//! one, each rounded to 8 bits). Matching it makes a local render start from the same pixels
//! as the server's `preview_edit`.

use rayon::prelude::*;

const PRECISION_BITS: u32 = 32 - 8 - 2;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let x = x * std::f64::consts::PI;
        x.sin() / x
    }
}

fn lanczos(x: f64) -> f64 {
    if (-3.0..3.0).contains(&x) { sinc(x) * sinc(x / 3.0) } else { 0.0 }
}

/// Per output pixel: first input index and weights (Pillow's precompute_coeffs).
fn weights(in_size: usize, out_size: usize) -> Vec<(usize, Vec<f64>)> {
    let scale = in_size as f64 / out_size as f64;
    let filterscale = scale.max(1.0);
    let support = 3.0 * filterscale;
    let ss = 1.0 / filterscale;
    (0..out_size)
        .map(|xx| {
            let center = (xx as f64 + 0.5) * scale;
            let xmin = ((center - support + 0.5) as isize).max(0) as usize;
            let xmax = ((center + support + 0.5) as isize).min(in_size as isize) as usize;
            let mut w: Vec<f64> = (xmin..xmax).map(|x| lanczos((x as f64 - center + 0.5) * ss)).collect();
            let total: f64 = w.iter().sum();
            if total != 0.0 {
                w.iter_mut().for_each(|v| *v /= total);
            }
            (xmin, w)
        })
        .collect()
}

/// [`weights`] in Pillow's fixed point.
fn coeffs(in_size: usize, out_size: usize) -> Vec<(usize, Vec<i32>)> {
    let fix = |v: f64| {
        let f = v * (1u64 << PRECISION_BITS) as f64;
        (if f < 0.0 { f - 0.5 } else { f + 0.5 }) as i32
    };
    weights(in_size, out_size).into_iter().map(|(x, w)| (x, w.into_iter().map(fix).collect())).collect()
}

/// Lanczos resample of float RGB (Pillow's mode F, per channel); negative overshoot clipped.
pub fn resample_f32(src: &[[f32; 3]], w: usize, h: usize, ow: usize, oh: usize) -> Vec<[f32; 3]> {
    let sum = |it: &mut dyn Iterator<Item = ([f32; 3], f64)>| {
        let mut a = [0.0f64; 3];
        for (p, k) in it {
            for c in 0..3 {
                a[c] += p[c] as f64 * k;
            }
        }
        a.map(|v| v as f32)
    };
    let kx = weights(w, ow);
    let mut tmp = vec![[0.0f32; 3]; ow * h];
    tmp.par_chunks_mut(ow).enumerate().for_each(|(y, row)| {
        for (o, (x0, wt)) in row.iter_mut().zip(&kx) {
            *o = sum(&mut src[y * w + x0..].iter().copied().zip(wt.iter().copied()));
        }
    });
    let ky = weights(h, oh);
    let mut out = vec![[0.0f32; 3]; ow * oh];
    out.par_chunks_mut(ow).zip(&ky).for_each(|(row, (y0, wt))| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = sum(&mut wt.iter().enumerate().map(|(i, k)| (tmp[(y0 + i) * ow + x], *k))).map(|v| v.max(0.0));
        }
    });
    out
}

#[inline]
fn clip8(v: i64) -> u8 {
    (v >> PRECISION_BITS).clamp(0, 255) as u8
}

/// Pillow's `thumbnail((le, le))` target size for a w×h image.
pub fn thumbnail_size(w: usize, h: usize, le: usize) -> (usize, usize) {
    if w.max(h) <= le {
        return (w, h);
    }
    let aspect = w as f64 / h as f64;
    let (x, y) = (le as f64, le as f64);
    let round = |n: f64, key: &dyn Fn(f64) -> f64| -> usize {
        let (a, b) = (n.floor(), n.ceil());
        (if key(a) <= key(b) { a } else { b }).max(1.0) as usize
    };
    if x / y >= aspect {
        (round(y * aspect, &|n| (aspect - n / y).abs()), le)
    } else {
        (le, round(x / aspect, &|n| if n == 0.0 { 0.0 } else { (aspect - x / n).abs() }))
    }
}

/// Lanczos resample of 8-bit RGB to `ow`×`oh`.
pub fn resample_rgb8(src: &[u8], w: usize, h: usize, ow: usize, oh: usize) -> Vec<u8> {
    resample8(src, w, h, ow, oh, 3)
}

/// Lanczos resample of 8-bit pixels with `n` channels (Pillow's fixed-point maths).
pub fn resample8(src: &[u8], w: usize, h: usize, ow: usize, oh: usize, n: usize) -> Vec<u8> {
    let init = 1i64 << (PRECISION_BITS - 1);
    // horizontal
    let tmp: Vec<u8> = if ow != w {
        let k = coeffs(w, ow);
        let mut out = vec![0u8; ow * h * n];
        out.par_chunks_mut(ow * n).enumerate().for_each(|(y, row)| {
            let s = &src[y * w * n..(y + 1) * w * n];
            for (x, (x0, wt)) in k.iter().enumerate() {
                for c in 0..n {
                    let mut acc = init;
                    for (i, kv) in wt.iter().enumerate() {
                        acc += s[(x0 + i) * n + c] as i64 * *kv as i64;
                    }
                    row[x * n + c] = clip8(acc);
                }
            }
        });
        out
    } else {
        src.to_vec()
    };
    if oh == h {
        return tmp;
    }
    let k = coeffs(h, oh);
    let mut out = vec![0u8; ow * oh * n];
    out.par_chunks_mut(ow * n).enumerate().for_each(|(y, row)| {
        let (y0, wt) = &k[y];
        for x in 0..ow * n {
            let mut acc = init;
            for (i, kv) in wt.iter().enumerate() {
                acc += tmp[(y0 + i) * ow * n + x] as i64 * *kv as i64;
            }
            row[x] = clip8(acc);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_like_pillow() {
        // Image.new("RGB", (6000, 4000)).thumbnail((1024, 1024)) → (1024, 683)
        assert_eq!(thumbnail_size(6000, 4000, 1024), (1024, 683));
        assert_eq!(thumbnail_size(2048, 1365, 1024), (1024, 683));
        assert_eq!(thumbnail_size(4000, 6000, 1024), (683, 1024));
        assert_eq!(thumbnail_size(800, 600, 1024), (800, 600));
    }
    #[test]
    fn flat_stays_flat() {
        let src = vec![77u8; 300 * 200 * 3];
        assert!(resample_rgb8(&src, 300, 200, 100, 67).iter().all(|v| *v == 77));
    }
}
