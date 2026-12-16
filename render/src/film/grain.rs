//! Film grain: a port of spektrafilm's sub-layer particle model (model/grain.py,
//! `apply_grain_to_density_layers`, with its fast samplers from utils/fast_stats.py).
//!
//! Each dye layer is split into three sub-layers (fast/mid/slow emulsions: coarse to fine
//! crystals) with their own characteristic curves. Per pixel and sub-layer, the number of
//! silver-halide seeds is Poisson around the crystals that fit in the pixel's area, and how
//! many of them develop is binomial in the developed fraction (density / max density); a
//! binomial thinning of a Poisson count is itself Poisson, so one draw does both. The
//! developed count times the optical density of one crystal is that sub-layer's density.
//! Because the crystal count scales with the pixel area, the grain's strength relative to
//! the image stays the same at any render size. Dye clouds blur each sub-layer slightly and
//! the result gets a 0.65 px blur, as in the reference.
//!
//! The random numbers come from a hash of (pixel row, channel, sub-layer), so a re-render of
//! the same frame at the same size shows the same grain.

use super::spatial::{gaussian, Plane};
use rayon::prelude::*;

#[derive(Clone, Debug, serde::Deserialize)]
pub struct GrainJson {
    pub particle_area_um2: f64,
    pub particle_scale: [f64; 3],
    pub particle_scale_layers: [f64; 3],
    pub density_min: [f64; 3],
    pub uniformity: [f64; 3],
    pub blur: f64,
    pub blur_dye_clouds_um: f64,
}

// ------------------------------------------------------------------ random numbers

#[inline]
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

struct Rng(u64, Option<f64>);

impl Rng {
    fn new(parts: &[u64]) -> Rng {
        let mut s = 0x5EED_F11Au64;
        for p in parts {
            s ^= p.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            splitmix(&mut s);
        }
        Rng(s, None)
    }
    #[inline]
    fn uniform(&mut self) -> f64 {
        (splitmix(&mut self.0) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    /// Box–Muller, both values used.
    #[inline]
    fn normal(&mut self) -> f64 {
        if let Some(z) = self.1.take() {
            return z;
        }
        let u1 = self.uniform().max(1e-300);
        let u2 = self.uniform();
        let r = (-2.0 * u1.ln()).sqrt();
        let (s, c) = (std::f64::consts::TAU * u2).sin_cos();
        self.1 = Some(r * s);
        r * c
    }
    /// `fast_poisson`: Knuth below λ = 30, rounded normal above.
    fn poisson(&mut self, lam: f64) -> u64 {
        if lam <= 0.0 {
            0
        } else if lam < 30.0 {
            let l = (-lam).exp();
            let (mut p, mut k) = (1.0, 0u64);
            while p > l {
                k += 1;
                p *= self.uniform();
            }
            k - 1
        } else {
            (lam + lam.sqrt() * self.normal()).round().max(0.0) as u64
        }
    }
}

// ------------------------------------------------------------------ model

/// The grain of one film at one pixel size.
pub struct Grain {
    /// per channel: the (normalized) density curve, the x axis of the sub-layer lookup
    curves: [Vec<f64>; 3],
    /// per channel, per sub-layer: that sub-layer's density along `curves`
    layers: [[Vec<f64>; 3]; 3],
    n: [[f64; 3]; 3],
    dmin_l: [[f64; 3]; 3],
    dmax_l: [[f64; 3]; 3],
    uniformity: [f64; 3],
    dmin: [f64; 3],
    blur: f64,
    blur_dye: f64,
    /// a silver (black-and-white) emulsion: one grain pattern for all three layers
    pub mono: bool,
}

impl Grain {
    /// `curves_norm`: the film's normalized density curves; `layers[k][sub][ch]`: its sub-layer
    /// curves. `size` scales the crystal diameter (1 = stock).
    pub fn new(curves_norm: &[[f64; 3]], layers: &[[[f64; 3]; 3]], g: &GrainJson, px_um: f64, size: f64) -> Grain {
        let mut dmax_layers = [[0.0f64; 3]; 3]; // [sub][ch]
        for row in layers {
            for sl in 0..3 {
                for ch in 0..3 {
                    if row[sl][ch].is_finite() {
                        dmax_layers[sl][ch] = dmax_layers[sl][ch].max(row[sl][ch]);
                    }
                }
            }
        }
        let mut n = [[0.0; 3]; 3];
        let mut dmin_l = [[0.0; 3]; 3];
        let mut dmax_l = [[0.0; 3]; 3];
        let area = px_um * px_um;
        for ch in 0..3 {
            let total: f64 = (0..3).map(|sl| dmax_layers[sl][ch]).sum();
            for sl in 0..3 {
                let frac = dmax_layers[sl][ch] / total;
                dmin_l[ch][sl] = frac * g.density_min[ch];
                dmax_l[ch][sl] = dmax_layers[sl][ch] + dmin_l[ch][sl];
                let particle = g.particle_area_um2 * size * size * g.particle_scale[ch] * g.particle_scale_layers[sl];
                n[ch][sl] = area * frac / particle;
            }
        }
        Grain {
            mono: false,
            curves: [0, 1, 2].map(|ch| curves_norm.iter().map(|c| c[ch]).collect()),
            layers: [0, 1, 2].map(|ch| [0, 1, 2].map(|sl| layers.iter().map(|r| r[sl][ch]).collect())),
            n,
            dmin_l,
            dmax_l,
            uniformity: g.uniformity,
            dmin: g.density_min,
            blur: g.blur,
            blur_dye: g.blur_dye_clouds_um,
        }
    }

    /// Replace `density` (normalized film CMY density, w × h) with its grainy version; `amount`
    /// blends between none (0) and the model's (1).
    pub fn apply(&self, density: &mut [[f32; 3]], w: usize, h: usize, amount: f64, seed: u64) {
        if amount <= 0.0 {
            return;
        }
        let mut out: [Plane; 3] = [vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]];
        for ch in 0..if self.mono { 1 } else { 3 } {
            let xs = &self.curves[ch];
            // the sub-layer densities at each pixel (one search on the shared axis)
            let mut sub: [Plane; 3] = [vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]];
            {
                let [s0, s1, s2] = &mut sub;
                s0.par_chunks_mut(w)
                    .zip(s1.par_chunks_mut(w))
                    .zip(s2.par_chunks_mut(w))
                    .enumerate()
                    .for_each(|(y, ((r0, r1), r2))| {
                        for x in 0..w {
                            let d = density[y * w + x][ch] as f64;
                            let v = [0, 1, 2].map(|sl| interp(d, xs, &self.layers[ch][sl]));
                            (r0[x], r1[x], r2[x]) = (v[0] as f32, v[1] as f32, v[2] as f32);
                        }
                    });
            }
            for (sl, plane) in sub.iter_mut().enumerate() {
                let (n, dmax, dmin_l, u) = (self.n[ch][sl], self.dmax_l[ch][sl], self.dmin_l[ch][sl], self.uniformity[ch]);
                let od = dmax / n;
                plane.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    let mut rng = Rng::new(&[seed, ch as u64, sl as u64, y as u64]);
                    for v in row.iter_mut() {
                        let p = ((*v as f64 + dmin_l) / dmax).clamp(1e-6, 1.0 - 1e-6);
                        let sat = 1.0 - p * u * (1.0 - 1e-6);
                        // Binomial(Poisson(λ), p) is exactly Poisson(λp) (thinning): one draw
                        let developed = rng.poisson(n / sat * p);
                        *v = (developed as f64 * od * sat) as f32;
                    }
                });
                // dye clouds: spektrafilm's σ = blur·√(crystal density), in px
                let sigma = self.blur_dye * od.sqrt();
                let blurred = if (3.0 * sigma + 0.5) as usize >= 1 { gaussian(plane, w, h, sigma) } else { std::mem::take(plane) };
                out[ch].par_iter_mut().zip(blurred.par_iter()).for_each(|(o, b)| *o += b);
            }
            let dmin = self.dmin[ch] as f32;
            out[ch].par_iter_mut().for_each(|o| *o -= dmin);
            if self.blur > 0.0 {
                out[ch] = gaussian(&out[ch], w, h, self.blur);
            }
        }
        if self.mono {
            // identical layers: the one pattern, as each layer's own density
            out[1] = out[0].clone();
            out[2] = out[0].clone();
        }
        let a = amount as f32;
        density.par_iter_mut().enumerate().for_each(|(i, d)| {
            for c in 0..3 {
                d[c] += a * (out[c][i] - d[c]);
            }
        });
    }
}

/// np.interp with an increasing axis (edge values outside).
#[inline]
fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let j = xs.partition_point(|v| *v <= x);
    let i = j - 1;
    let d = xs[j] - xs[i];
    if d == 0.0 { ys[i] } else { ys[i] + (ys[j] - ys[i]) * (x - xs[i]) / d }
}
