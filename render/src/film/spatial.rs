//! spektrafilm's spatial filters (utils/fast_gaussian_filter.py, model/diffusion.py) on f32
//! planes: a truncated Gaussian FIR (σ < 3 px, symmetric reflect edges), the Young–van Vliet
//! recursive Gaussian (σ ≥ 3 px), the exponential kernel as a 3-Gaussian mixture, film
//! halation (in-emulsion scatter + back-reflection bounces) and the scanner's unsharp mask.

use rayon::prelude::*;

/// A single-channel image, row-major.
pub type Plane = Vec<f32>;

#[inline]
fn reflect(i: isize, n: isize) -> usize {
    if (0..n).contains(&i) {
        return i as usize;
    }
    let period = 2 * n;
    let mut i = i.rem_euclid(period);
    if i >= n {
        i = period - 1 - i;
    }
    i as usize
}

fn kernel(sigma: f64, truncate: f64) -> (Vec<f32>, usize) {
    let radius = (truncate * sigma + 0.5) as usize;
    let k: Vec<f64> = (0..2 * radius + 1).map(|i| (-0.5 * ((i as f64 - radius as f64) / sigma).powi(2)).exp()).collect();
    let total: f64 = k.iter().sum();
    (k.iter().map(|v| (v / total) as f32).collect(), radius)
}

fn fir(src: &[f32], w: usize, h: usize, sigma: f64) -> Plane {
    let (k, r) = kernel(sigma, 3.0);
    let ri = r as isize;
    // vertical (row adds: vectorizes)
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (t, kw) in k.iter().enumerate() {
            let yy = reflect(y as isize + t as isize - ri, h as isize);
            let s = &src[yy * w..yy * w + w];
            for (o, v) in row.iter_mut().zip(s) {
                *o += v * kw;
            }
        }
    });
    // horizontal: pad the row by reflection, then a plain dot product per pixel
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).zip(tmp.par_chunks(w)).for_each_init(
        || vec![0f32; w + 2 * r],
        |pad, (o, t)| {
            for (x, p) in pad.iter_mut().enumerate() {
                *p = t[reflect(x as isize - ri, w as isize)];
            }
            for (x, ov) in o.iter_mut().enumerate() {
                let win = &pad[x..x + k.len()];
                *ov = win.iter().zip(&k).map(|(a, b)| a * b).sum();
            }
        },
    );
    out
}

fn yvv_coeffs(sigma: f64) -> [f32; 4] {
    let q = if sigma >= 2.5 { 0.98711 * sigma - 0.96330 } else { 3.97156 - 4.14554 * (1.0 - 0.26891 * sigma).sqrt() };
    let (q2, q3) = (q * q, q * q * q);
    let b0 = 1.57825 + 2.44413 * q + 1.4281 * q2 + 0.422205 * q3;
    let b1 = 2.44413 * q + 2.85619 * q2 + 1.26661 * q3;
    let b2 = -(1.4281 * q2 + 1.26661 * q3);
    let b3 = 0.422205 * q3;
    [(1.0 - (b1 + b2 + b3) / b0) as f32, (b1 / b0) as f32, (b2 / b0) as f32, (b3 / b0) as f32]
}

fn iir_rows(p: &mut [f32], w: usize, c: [f32; 4]) {
    let [b, b1, b2, b3] = c;
    p.par_chunks_mut(w).for_each(|row| {
        let x0 = row[0];
        let (mut w1, mut w2, mut w3) = (x0, x0, x0);
        for v in row.iter_mut() {
            let y = b * *v + b1 * w1 + b2 * w2 + b3 * w3;
            *v = y;
            w3 = w2;
            w2 = w1;
            w1 = y;
        }
        let xn = row[row.len() - 1];
        let (mut w1, mut w2, mut w3) = (xn, xn, xn);
        for v in row.iter_mut().rev() {
            let y = b * *v + b1 * w1 + b2 * w2 + b3 * w3;
            *v = y;
            w3 = w2;
            w2 = w1;
            w1 = y;
        }
    });
}

struct SendPtr(*mut f32);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// The vertical recursive pass, columns in parallel chunks (each chunk walks all rows with a
/// state vector), as spektrafilm's numba `_iir_vertical` does.
fn iir_cols(p: &mut [f32], w: usize, h: usize, c: [f32; 4]) {
    const CH: usize = 64;
    let [b, b1, b2, b3] = c;
    let ptr = SendPtr(p.as_mut_ptr());
    let ptr = &ptr;
    (0..w.div_ceil(CH)).into_par_iter().for_each(|ci| {
        let x0 = ci * CH;
        let n = CH.min(w - x0);
        // SAFETY: every chunk touches only its own columns x0..x0+n of each row.
        let row = |y: usize| unsafe { std::slice::from_raw_parts_mut(ptr.0.add(y * w + x0), n) };
        let (mut s1, mut s2, mut s3) = (row(0).to_vec(), row(0).to_vec(), row(0).to_vec());
        for y in 0..h {
            let r = row(y);
            for k in 0..n {
                let v = b * r[k] + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
                r[k] = v;
                s3[k] = s2[k];
                s2[k] = s1[k];
                s1[k] = v;
            }
        }
        let last = row(h - 1).to_vec();
        let (mut s1, mut s2, mut s3) = (last.clone(), last.clone(), last);
        for y in (0..h).rev() {
            let r = row(y);
            for k in 0..n {
                let v = b * r[k] + b1 * s1[k] + b2 * s2[k] + b3 * s3[k];
                r[k] = v;
                s3[k] = s2[k];
                s2[k] = s1[k];
                s1[k] = v;
            }
        }
    });
}

fn iir(src: &[f32], w: usize, h: usize, sigma: f64) -> Plane {
    let c = yvv_coeffs(sigma);
    let mut p = src.to_vec();
    iir_rows(&mut p, w, c);
    iir_cols(&mut p, w, h, c);
    p
}

/// spektrafilm's `fast_gaussian_filter` (truncate 3).
pub fn gaussian(src: &[f32], w: usize, h: usize, sigma: f64) -> Plane {
    if sigma <= 0.0 {
        src.to_vec()
    } else if sigma >= 3.0 {
        iir(src, w, h, sigma)
    } else {
        fir(src, w, h, sigma)
    }
}

/// spektrafilm's `fast_exponential_filter`: exp(−r/λ) as three Gaussians.
pub fn exponential(src: &[f32], w: usize, h: usize, lambda: f64) -> Plane {
    const FIT: [(f32, f64); 3] = [(0.1633, 0.5360), (0.6496, 1.5236), (0.1870, 2.7684)];
    let mut out = vec![0f32; w * h];
    for (a, ratio) in FIT {
        let g = gaussian(src, w, h, ratio * lambda);
        out.par_iter_mut().zip(g.par_iter()).for_each(|(o, v)| *o += a * v);
    }
    out
}

/// Halation and scatter parameters, lengths in µm on the film.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Halation {
    pub scatter_core_um: [f64; 3],
    pub scatter_tail_um: [f64; 3],
    pub scatter_tail_weight: [f64; 3],
    pub halation_strength: [f64; 3],
    pub halation_first_sigma_um: [f64; 3],
    pub halation_n_bounces: usize,
    pub halation_bounce_decay: f64,
}

/// `apply_halation_um` on film raw exposure planes (renormalized, as the default).
pub fn halation(raw: &mut [Plane; 3], w: usize, h: usize, p: &Halation, scatter_amount: f64, halation_amount: f64, px_um: f64) {
    for c in 0..3 {
        if scatter_amount > 0.0 && (p.scatter_core_um[c] > 0.0 || p.scatter_tail_um[c] > 0.0) {
            let core = gaussian(&raw[c], w, h, (p.scatter_core_um[c] / px_um).max(1e-6));
            let tail = exponential(&raw[c], w, h, (p.scatter_tail_um[c] / px_um).max(1e-6));
            let ws = p.scatter_tail_weight[c] as f32;
            let s = scatter_amount as f32;
            raw[c].par_iter_mut().zip(core.par_iter().zip(tail.par_iter())).for_each(|(r, (a, b))| {
                let scattered = (1.0 - ws) * a + ws * b;
                *r = (1.0 - s) * *r + s * scattered;
            });
        }
        let a_tot = p.halation_strength[c] * halation_amount;
        let sigma = p.halation_first_sigma_um[c] / px_um;
        let n = p.halation_n_bounces;
        if n >= 1 && a_tot > 0.0 && sigma > 0.0 {
            let decay: Vec<f64> = (1..=n).map(|k| p.halation_bounce_decay.powi(k as i32 - 1)).collect();
            let dsum: f64 = decay.iter().sum();
            let mut acc = vec![0f32; w * h];
            for (k, d) in decay.iter().enumerate() {
                let g = gaussian(&raw[c], w, h, (sigma * ((k + 1) as f64).sqrt()).max(1e-6));
                let wk = (d / dsum) as f32;
                acc.par_iter_mut().zip(g.par_iter()).for_each(|(o, v)| *o += wk * v);
            }
            let (a, norm) = (a_tot as f32, 1.0 / (1.0 + a_tot) as f32);
            raw[c].par_iter_mut().zip(acc.par_iter()).for_each(|(r, b)| *r = (*r + a * b) * norm);
        }
    }
}

/// `apply_unsharp_mask`: x + amount·(x − gaussian(x)).
pub fn unsharp(p: &mut Plane, w: usize, h: usize, sigma: f64, amount: f64) {
    if sigma <= 0.0 || amount <= 0.0 {
        return;
    }
    let b = gaussian(p, w, h, sigma);
    let a = amount as f32;
    p.par_iter_mut().zip(b.par_iter()).for_each(|(x, bl)| *x += a * (*x - bl));
}

/// A diffusion filter in front of the lens (bloom), on the film's raw exposure before halation.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Diffusion {
    /// Pro-Mist: a share of all light spreads (glow, slightly lifted blacks).
    Mist,
    /// Black Pro-Mist: only the highlights spread; blacks stay.
    BlackMist,
    /// Glimmerglass: a tight sparkle around the highlights.
    Glimmer,
}

impl Diffusion {
    pub fn parse(s: &str) -> Option<Diffusion> {
        match s {
            "promist" => Some(Diffusion::Mist),
            "black_promist" => Some(Diffusion::BlackMist),
            "glimmer" => Some(Diffusion::Glimmer),
            _ => None,
        }
    }
}

/// Spreads light like a diffusion filter. `strength` 0..1, `size` scales the glow; `knee` is the
/// raw exposure above which highlight-only filters spread light (the caller puts it a couple of
/// stops over mid grey). Energy-conserving: the light the filter spreads leaves its pixel.
pub fn diffusion(raw: &mut [Plane; 3], w: usize, h: usize, kind: Diffusion, strength: f64, size: f64, knee: f32, px_um: f64) {
    if strength <= 0.0 || size <= 0.0 {
        return;
    }
    // (share of the light, (glow scale µm, weight)…) per filter
    let (share, scales): (f64, &[(f64, f32)]) = match kind {
        Diffusion::Mist => (0.30, &[(180.0, 0.55), (1100.0, 0.45)]),
        Diffusion::BlackMist => (0.55, &[(220.0, 0.6), (1300.0, 0.4)]),
        Diffusion::Glimmer => (0.40, &[(70.0, 0.7), (350.0, 0.3)]),
    };
    let s = (share * strength.min(2.0)) as f32;
    let highlight_only = kind != Diffusion::Mist;
    for plane in raw.iter_mut() {
        // the light that scatters
        let src: Plane = if highlight_only { plane.par_iter().map(|v| (v - knee).max(0.0)).collect() } else { plane.clone() };
        let mut glow = vec![0f32; w * h];
        for &(um, wt) in scales {
            let b = exponential(&src, w, h, (um * size / px_um).max(0.3));
            glow.par_iter_mut().zip(b.par_iter()).for_each(|(g, v)| *g += wt * v);
        }
        plane.par_iter_mut().zip(src.par_iter()).zip(glow.par_iter()).for_each(|((p, a), g)| *p += s * (g - a));
    }
}
