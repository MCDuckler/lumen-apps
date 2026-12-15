//! Photoshopper3000's edit pipeline in Rust.
//!
//! [`render`] is a port of the server's `pipeline.render_array` (app/pipeline.py): the same
//! stages in the same order on sRGB-encoded float RGB, so a recipe looks the same here and in
//! the server's exports, thumbs and galleries. The per-pixel stages (white balance … matte) run
//! fused in one pass over rows on all cores; halation and bloom blur in separate passes the way
//! Pillow does (three extended-box passes); then vignette, grain, the highlight shoulder,
//! rotation and crop.
//!
//! The parity test (tests/parity.rs) renders fixture photos with the Python server's pipeline
//! output beside them and fails on visible differences.

pub mod blur;
pub mod film;
pub mod lut;
pub mod overlay;
pub mod recipe;
pub mod resize;
pub mod sharpen;

use rayon::prelude::*;
pub use recipe::{Crop, Recipe};

pub const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// An RGB image, sRGB-encoded floats (0..1, stages may leave the range).
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
}

impl Image {
    pub fn new(w: usize, h: usize) -> Image {
        Image { w, h, px: vec![[0.0; 3]; w * h] }
    }

    /// From 8-bit RGB.
    pub fn from_rgb8(w: usize, h: usize, data: &[u8]) -> Image {
        let px = data.chunks_exact(3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]).collect();
        Image { w, h, px }
    }

    pub fn from_dynamic(img: &image::DynamicImage) -> Image {
        let rgb = img.to_rgb8();
        Image::from_rgb8(rgb.width() as usize, rgb.height() as usize, rgb.as_raw())
    }

    /// Clipped and rounded to 8 bits (the server's `to_pil`).
    pub fn to_rgb8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.w * self.h * 3];
        out.par_chunks_mut(3).zip(self.px.par_iter()).for_each(|(o, p)| {
            for c in 0..3 {
                o[c] = (p[c].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        });
        out
    }

    /// Clipped, 8-bit, as BGRA (what GPUI's image atlas takes).
    pub fn to_bgra8(&self) -> Vec<u8> {
        let mut out = vec![255u8; self.w * self.h * 4];
        out.par_chunks_mut(4).zip(self.px.par_iter()).for_each(|(o, p)| {
            o[0] = (p[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            o[1] = (p[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            o[2] = (p[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        });
        out
    }

    /// A smaller copy as the server makes it (Pillow's thumbnail, Lanczos, 8-bit): the input
    /// of an edit preview. The pixels are 8-bit afterwards.
    pub fn thumbnail(&self, long_edge: usize) -> Image {
        let (ow, oh) = resize::thumbnail_size(self.w, self.h, long_edge);
        if (ow, oh) == (self.w, self.h) {
            return self.clone();
        }
        let px = resize::resample_rgb8(&self.to_rgb8(), self.w, self.h, ow, oh);
        Image::from_rgb8(ow, oh, &px)
    }

    /// A smaller copy whose long edge is at most `long_edge` (box-filtered area average:
    /// fast and alias-free for the big reductions a preview needs).
    pub fn downscale(&self, long_edge: usize) -> Image {
        let long = self.w.max(self.h);
        if long <= long_edge || long_edge == 0 {
            return self.clone();
        }
        let s = long_edge as f32 / long as f32;
        let (w, h) = (((self.w as f32 * s).round() as usize).max(1), ((self.h as f32 * s).round() as usize).max(1));
        let fx = self.w as f32 / w as f32;
        let fy = self.h as f32 / h as f32;
        let mut out = Image::new(w, h);
        out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let y0 = (y as f32 * fy) as usize;
            let y1 = (((y + 1) as f32 * fy).ceil() as usize).min(self.h).max(y0 + 1);
            for (x, o) in row.iter_mut().enumerate() {
                let x0 = (x as f32 * fx) as usize;
                let x1 = (((x + 1) as f32 * fx).ceil() as usize).min(self.w).max(x0 + 1);
                let mut acc = [0.0f32; 3];
                for yy in y0..y1 {
                    for p in &self.px[yy * self.w + x0..yy * self.w + x1] {
                        acc[0] += p[0];
                        acc[1] += p[1];
                        acc[2] += p[2];
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as f32;
                *o = [acc[0] / n, acc[1] / n, acc[2] / n];
            }
        });
        out
    }
}

// ------------------------------------------------------------------ helpers

#[inline]
fn luma(c: [f32; 3]) -> f32 {
    c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// sRGB ↔ linear through tables (exact `powf` above 1.0, where tables don't reach). The
/// 8-bit result matches the exact curve; see `transfer_tables_are_exact`.
const TN: usize = 4096;

struct Transfer {
    to_lin: Vec<f32>,
    /// indexed by sqrt(l): the encode curve is steep near black.
    to_srgb: Vec<f32>,
}

fn transfer() -> &'static Transfer {
    static T: std::sync::OnceLock<Transfer> = std::sync::OnceLock::new();
    T.get_or_init(|| Transfer {
        to_lin: (0..=TN).map(|i| srgb_to_linear_exact(i as f32 / TN as f32)).collect(),
        to_srgb: (0..=TN).map(|i| {
            let q = i as f32 / TN as f32;
            linear_to_srgb_exact(q * q)
        }).collect(),
    })
}

#[inline]
fn table(t: &[f32], x: f32) -> f32 {
    let p = x * TN as f32;
    let i = (p as usize).min(TN - 1);
    let f = p - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
}

#[inline]
pub(crate) fn srgb_to_linear(s: f32) -> f32 {
    let s = s.max(0.0);
    if s <= 1.0 { table(&transfer().to_lin, s) } else { srgb_to_linear_exact(s) }
}

#[inline]
pub(crate) fn linear_to_srgb(l: f32) -> f32 {
    let l = l.max(0.0);
    if l <= 1.0 { table(&transfer().to_srgb, l.sqrt()) } else { linear_to_srgb_exact(l) }
}

fn srgb_to_linear_exact(s: f32) -> f32 {
    let s = s.max(0.0);
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_exact(l: f32) -> f32 {
    let l = l.max(0.0);
    if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// Python's float `%` (the result takes the divisor's sign).
#[inline]
fn pymod(a: f32, b: f32) -> f32 {
    a.rem_euclid(b)
}

const HUE_CENTERS: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 210.0, 270.0, 300.0];

/// (h degrees, s, l) as the server computes them (no input clipping; ties prefer b, then g).
#[inline]
fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = c;
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs() + 1e-6) };
    let mut h = 0.0;
    if d > 0.0 {
        if mx == b {
            h = (r - g) / d + 4.0;
        } else if mx == g {
            h = (b - r) / d + 2.0;
        } else {
            h = pymod((g - b) / d, 6.0);
        }
    }
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    [h, s, l]
}

#[inline]
fn hsl_to_rgb(hsl: [f32; 3]) -> [f32; 3] {
    let h = pymod(hsl[0], 360.0);
    let s = hsl[1].clamp(0.0, 1.0);
    let l = hsl[2].clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (pymod(hp, 2.0) - 1.0).abs());
    let (r1, g1, b1) = if hp < 1.0 {
        (c, x, 0.0)
    } else if hp < 2.0 {
        (x, c, 0.0)
    } else if hp < 3.0 {
        (0.0, c, x)
    } else if hp < 4.0 {
        (0.0, x, c)
    } else if hp < 5.0 {
        (x, 0.0, c)
    } else if hp < 6.0 {
        (c, 0.0, x)
    } else {
        (0.0, 0.0, 0.0)
    };
    let m = l - c / 2.0;
    [r1 + m, g1 + m, b1 + m]
}

#[inline]
fn band_weight(h: f32, i: usize) -> f32 {
    let delta = pymod(h - HUE_CENTERS[i] + 180.0, 360.0) - 180.0;
    (1.0 - delta.abs() / 60.0).clamp(0.0, 1.0)
}

/// Everything the per-pixel pass needs, worked out once per render.
struct PixelOps<'a> {
    wb: Option<[f32; 3]>,
    exposure: Option<f32>,
    brightness: Option<f32>,
    hs: Option<(f32, f32)>,
    wbk: Option<(f32, f32)>,
    contrast: Option<f32>,
    curve: Option<[f32; 256]>,
    saturation: Option<f32>,
    vibrance: Option<f32>,
    hsl: Option<[[f32; 3]; 8]>,
    dehaze: Option<f32>,
    lut: Option<(&'a lut::Lut, f32)>,
    bw: Option<(f32, Option<[f32; 8]>)>,
    split: Option<([f32; 3], f32, [f32; 3], f32, f32)>,
    matte: Option<f32>,
}

impl<'a> PixelOps<'a> {
    fn new(r: &Recipe, lut: Option<&'a lut::Lut>) -> PixelOps<'a> {
        let t = (r.wb_temp - 5500) as f32 / 5500.0;
        let wb = (t != 0.0 || r.wb_tint != 0.0).then(|| [1.0 + 0.4 * t, 1.0 - 0.3 * r.wb_tint, 1.0 - 0.4 * t]);
        let curve = (r.tone_curve.len() == 5 && r.tone_curve.iter().zip([0.0, 0.25, 0.5, 0.75, 1.0]).any(|(a, b)| (a - b).abs() >= 1e-4)).then(|| {
            let xs = [0.0f32, 0.25, 0.5, 0.75, 1.0];
            let ys: Vec<f32> = r.tone_curve.iter().map(|y| y.clamp(0.0, 1.0)).collect();
            let mut lut = [0.0f32; 256];
            for (i, v) in lut.iter_mut().enumerate() {
                // np.linspace(0, 1, 256) then np.interp
                let x = i as f32 / 255.0;
                let k = ((x / 0.25) as usize).min(3);
                let f = ((x - xs[k]) / 0.25).clamp(0.0, 1.0);
                *v = ys[k] + (ys[k + 1] - ys[k]) * f;
            }
            lut
        });
        let hsl = (r.hsl.len() >= 24 && r.hsl.iter().any(|v| v.abs() >= 1e-4)).then(|| {
            let mut b = [[0.0f32; 3]; 8];
            for (i, band) in b.iter_mut().enumerate() {
                *band = [r.hsl[i * 3], r.hsl[i * 3 + 1], r.hsl[i * 3 + 2]];
            }
            b
        });
        let bw = (r.bw_amount > 0.0).then(|| {
            let weights = (!r.bw_mixer.is_empty() && r.bw_mixer.iter().any(|w| w.abs() >= 1e-4)).then(|| {
                let mut w = [0.0f32; 8];
                for (i, v) in r.bw_mixer.iter().take(8).enumerate() {
                    w[i] = *v;
                }
                w
            });
            (r.bw_amount.clamp(0.0, 1.0), weights)
        });
        let split = (r.split_shadow_sat > 0.0 || r.split_highlight_sat > 0.0).then(|| {
            let sh = recipe::hex_rgb(&r.split_shadow_hex).map(|v| v - 0.5);
            let hi = recipe::hex_rgb(&r.split_highlight_hex).map(|v| v - 0.5);
            let pivot = (0.5 + 0.4 * r.split_balance).clamp(0.05, 0.95);
            (sh, r.split_shadow_sat, hi, r.split_highlight_sat, pivot)
        });
        let lut = match (lut, &r.lut) {
            (Some(l), Some(spec)) if spec.amount > 0.0 => Some((l, spec.amount)),
            _ => None,
        };
        PixelOps {
            wb,
            exposure: (r.exposure != 0.0).then(|| 2f32.powf(r.exposure)),
            brightness: (r.brightness != 0.0).then(|| 2f32.powf(-r.brightness * 0.7)),
            hs: (r.highlights != 0.0 || r.shadows != 0.0).then_some((r.highlights, r.shadows)),
            wbk: (r.whites != 0.0 || r.blacks != 0.0).then_some((r.whites, r.blacks)),
            contrast: (r.contrast != 0.0).then_some(r.contrast),
            curve,
            saturation: (r.saturation != 0.0).then_some(r.saturation),
            vibrance: (r.vibrance != 0.0).then_some(r.vibrance),
            hsl,
            dehaze: (r.dehaze != 0.0).then_some(r.dehaze),
            lut,
            bw,
            split,
            matte: (r.matte > 0.0).then(|| r.matte.clamp(0.0, 1.0)),
        }
    }

    #[inline]
    fn apply(&self, mut c: [f32; 3]) -> [f32; 3] {
        if let Some(g) = self.wb {
            for i in 0..3 {
                c[i] = linear_to_srgb(srgb_to_linear(c[i]) * g[i]);
            }
        }
        if let Some(m) = self.exposure {
            for v in &mut c {
                *v = linear_to_srgb(srgb_to_linear(*v) * m);
            }
        }
        if let Some(g) = self.brightness {
            for v in &mut c {
                *v = v.max(0.0).powf(g);
            }
        }
        if let Some((hl, sh)) = self.hs {
            let y = luma(c);
            let gain = 1.0 + 0.5 * hl * smoothstep(0.5, 1.0, y) + 0.5 * sh * (1.0 - smoothstep(0.0, 0.5, y));
            for v in &mut c {
                *v *= gain;
            }
        }
        if let Some((w, b)) = self.wbk {
            let y = luma(c);
            let add = 0.4 * w * smoothstep(0.7, 1.0, y) + 0.4 * b * (1.0 - smoothstep(0.0, 0.3, y));
            for v in &mut c {
                *v += add;
            }
        }
        if let Some(k) = self.contrast {
            for v in &mut c {
                *v = (*v - 0.5) * (1.0 + k) + 0.5;
            }
        }
        if let Some(lut) = &self.curve {
            for v in &mut c {
                *v = lut[(*v * 255.0).clamp(0.0, 255.0) as usize];
            }
        }
        if let Some(s) = self.saturation {
            let y = luma(c);
            for v in &mut c {
                *v = y + (*v - y) * (1.0 + s);
            }
        }
        if let Some(a) = self.vibrance {
            let y = luma(c);
            let mx = c[0].max(c[1]).max(c[2]);
            let mn = c[0].min(c[1]).min(c[2]);
            let sat = (mx - mn) / (mx + 1e-6);
            let f = 1.0 + a * (1.0 - sat) * 1.5;
            for v in &mut c {
                *v = y + (*v - y) * f;
            }
        }
        if let Some(bands) = &self.hsl {
            let [h, s, l] = rgb_to_hsl(c);
            let (mut dh, mut sm, mut dl) = (0.0, 1.0, 0.0);
            for (i, [bh, bs, bl]) in bands.iter().enumerate() {
                let w = band_weight(h, i);
                if *bh != 0.0 {
                    dh += w * (bh * 30.0);
                }
                if *bs != 0.0 {
                    sm += w * bs;
                }
                if *bl != 0.0 {
                    dl += w * (bl * 0.5);
                }
            }
            c = hsl_to_rgb([pymod(h + dh, 360.0), (s * sm).clamp(0.0, 1.0), (l + dl).clamp(0.0, 1.0)]);
        }
        if let Some(a) = self.dehaze {
            let shadow_w = (1.0 - luma(c)).clamp(0.0, 1.0);
            let mut o = c.map(|v| (v - 0.5) * (1.0 + 0.7 * a) + 0.5);
            let y = luma(o);
            for v in &mut o {
                *v = y + (*v - y) * (1.0 + 0.5 * a);
            }
            let k = a * shadow_w * 0.5;
            o[0] += -0.04 * k;
            o[2] += 0.04 * k;
            c = o;
        }
        if let Some((lut, amount)) = self.lut {
            let o = lut.sample(c);
            c = if amount < 1.0 { [0, 1, 2].map(|i| c[i] + (o[i] - c[i]) * amount) } else { o };
        }
        if let Some((a, weights)) = &self.bw {
            let y = luma(c);
            let mono = match weights {
                None => y,
                Some(w) => {
                    let [h, s, _] = rgb_to_hsl(c);
                    let mut g = y;
                    for (i, wi) in w.iter().enumerate() {
                        g += band_weight(h, i) * wi * s * 0.30;
                    }
                    g.clamp(0.0, 1.0)
                }
            };
            for v in &mut c {
                *v = *v * (1.0 - a) + mono * a;
            }
        }
        if let Some((sh, ss, hi, hs, pivot)) = &self.split {
            let y = luma(c);
            let sw = 1.0 - smoothstep(0.0, *pivot, y);
            let hw = smoothstep(*pivot, 1.0, y);
            for i in 0..3 {
                if *ss > 0.0 {
                    c[i] += sh[i] * ss * sw;
                }
                if *hs > 0.0 {
                    c[i] += hi[i] * hs * hw;
                }
            }
        }
        if let Some(lift) = self.matte {
            for v in &mut c {
                *v = lift + (1.0 - lift) * *v;
            }
        }
        c
    }
}

/// Map 0..1 to blur pixels relative to the long edge (the server's `_scale_radius`).
fn scale_radius(img: &Image, norm: f32, base: f32) -> f32 {
    norm * base * (img.w.max(img.h) as f32 / 2000.0)
}

fn halation(img: &mut Image, amount: f32, radius: f32) {
    if amount <= 0.0 {
        return;
    }
    let src: Vec<f32> = img.px.par_iter().map(|c| c[0] * ((luma(*c) - 0.55) / 0.45).clamp(0.0, 1.0)).collect();
    let sigma = scale_radius(img, radius.max(0.05), 40.0);
    let halo = blur::gaussian_gray(src, img.w, img.h, sigma);
    img.px.par_iter_mut().zip(halo.par_iter()).for_each(|(c, h)| {
        c[0] += h * amount * 0.9;
        c[1] += h * amount * 0.15;
    });
}

fn bloom(img: &mut Image, amount: f32, threshold: f32, radius: f32) {
    if amount <= 0.0 {
        return;
    }
    let denom = (1.0 - threshold).max(1e-3);
    let src: Vec<[f32; 3]> = img
        .px
        .par_iter()
        .map(|c| {
            let b = ((luma(*c) - threshold) / denom).clamp(0.0, 1.0);
            c.map(|v| (v * b).clamp(0.0, 1.0))
        })
        .collect();
    let sigma = scale_radius(img, radius.max(0.05), 60.0);
    let blurred = blur::gaussian_rgb(src, img.w, img.h, sigma);
    img.px.par_iter_mut().zip(blurred.par_iter()).for_each(|(c, b)| {
        for i in 0..3 {
            let bl = (b[i] * amount).clamp(0.0, 1.0);
            c[i] = 1.0 - (1.0 - c[i].clamp(0.0, 1.0)) * (1.0 - bl);
        }
    });
}

/// The last per-pixel pass: vignette, grain, then the highlight shoulder, fused.
struct Finish {
    vig: Option<Vignette>,
    grain: Option<Grain>,
}

struct Vignette {
    amount: f32,
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    stretch: f32,
    inner: f32,
    span: f32,
}

struct Grain {
    nw: usize,
    nh: usize,
    strength: f32,
    roughness: f32,
    mono: Vec<f32>,
    nr: Vec<f32>,
    nb: Vec<f32>,
}

impl Finish {
    fn new(r: &Recipe, w: usize, h: usize) -> Finish {
        let vig = (r.vignette_amount != 0.0 && w >= 2 && h >= 2).then(|| {
            let (fw, fh) = (w as f32, h as f32);
            let feather = r.vignette_feather.max(0.05);
            let inner = r.vignette_midpoint - feather * 0.5;
            let outer = r.vignette_midpoint + feather * 0.5;
            Vignette {
                amount: r.vignette_amount,
                cx: (fw - 1.0) / 2.0,
                cy: (fh - 1.0) / 2.0,
                hw: fw / 2.0,
                hh: fh / 2.0,
                stretch: 1.0 + (fw / fh - 1.0) * (1.0 - r.vignette_roundness),
                inner,
                span: (outer - inner).max(1e-6),
            }
        });
        let grain = (r.grain_amount > 0.0).then(|| {
            let cell = r.grain_size.max(0.5);
            let nh = ((h as f32 / cell) as usize).max(1);
            let nw = ((w as f32 / cell) as usize).max(1);
            // One generator per noise row so the field fills in parallel; the server quantises the
            // noise to 8 bits on its way through Pillow.
            let field = |seed: u64| -> Vec<f32> {
                let mut f = vec![0.0f32; nw * nh];
                f.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
                    let mut rng = Rng(seed.wrapping_mul(0x2545F4914F6CDD1D) ^ (y as u64).wrapping_mul(0x9E3779B97F4A7C15));
                    for v in row {
                        *v = ((rng.next_f32() * 255.0) as u8) as f32 / 255.0 - 0.5;
                    }
                });
                f
            };
            let mono = field(42);
            let (nr, nb) = if r.grain_roughness > 0.0 { (field(43), field(44)) } else { (Vec::new(), Vec::new()) };
            Grain { nw, nh, strength: 0.25 * r.grain_amount, roughness: r.grain_roughness, mono, nr, nb }
        });
        Finish { vig, grain }
    }

    fn run(&self, img: &mut Image) {
        let (iw, ih) = (img.w, img.h);
        img.px.par_chunks_mut(iw).enumerate().for_each(|(y, row)| {
            let ry = self.vig.as_ref().map(|v| (y as f32 - v.cy) / v.hh);
            // Pillow's NEAREST resize: source = floor((dst + 0.5) * src / dst)
            let gy = self.grain.as_ref().map(|g| (((y as f32 + 0.5) * g.nh as f32 / ih as f32) as usize).min(g.nh - 1));
            for (x, c) in row.iter_mut().enumerate() {
                if let (Some(v), Some(ry)) = (&self.vig, ry) {
                    let rx = (x as f32 - v.cx) / v.hw * v.stretch;
                    let t = (((rx * rx + ry * ry).sqrt() - v.inner) / v.span).clamp(0.0, 1.0);
                    let gain = 1.0 + v.amount * (t * t * (3.0 - 2.0 * t));
                    for ch in c.iter_mut() {
                        *ch *= gain;
                    }
                }
                if let (Some(g), Some(gy)) = (&self.grain, gy) {
                    let gx = (((x as f32 + 0.5) * g.nw as f32 / iw as f32) as usize).min(g.nw - 1);
                    let i = gy * g.nw + gx;
                    let l = luma(*c);
                    let k = g.strength * (1.0 - 4.0 * (l - 0.5) * (l - 0.5)).clamp(0.0, 1.0);
                    let m = g.mono[i] * k;
                    if g.roughness > 0.0 {
                        let col = [g.nr[i] * k, m, g.nb[i] * k];
                        for j in 0..3 {
                            c[j] += m * (1.0 - g.roughness) + col[j] * g.roughness;
                        }
                    } else {
                        for ch in c.iter_mut() {
                            *ch += m;
                        }
                    }
                }
                *c = c.map(shoulder);
            }
        });
    }
}

/// SplitMix64: a small deterministic generator for grain (the server uses numpy's PCG64 with
/// seed 42; grain is noise, so only its statistics have to match).
struct Rng(u64);

impl Rng {
    fn next_f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Highlights roll off above 0.8 instead of clipping hard (C1 at the knee).
#[inline]
fn shoulder(v: f32) -> f32 {
    const A: f32 = 0.8;
    if v > A {
        A + (1.0 - A) * ((v - A) / (1.0 - A)).tanh()
    } else {
        v
    }
}

pub fn rotate(img: Image, degrees: i32) -> Image {
    let d = degrees.rem_euclid(360);
    if d == 0 {
        return img;
    }
    let (w, h) = (img.w, img.h);
    let (nw, nh) = if d == 180 { (w, h) } else { (h, w) };
    let mut out = Image::new(nw, nh);
    out.px.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            // clockwise: (x, y) in the output comes from …
            let (sx, sy) = match d {
                90 => (y, h - 1 - x),
                180 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            *o = img.px[sy * w + sx];
        }
    });
    out
}

/// How much a straightened frame zooms in so its corners stay inside the photo.
pub fn straighten_zoom(w: usize, h: usize, degrees: f32) -> f32 {
    let a = (degrees as f64).abs().to_radians();
    let (w, h) = (w as f64, h as f64);
    (a.cos() + (w / h).max(h / w) * a.sin()) as f32
}

/// Turns the photo `degrees` clockwise about its centre, zoomed so the frame (same size) has
/// no empty corners; bilinear (the server's `apply_straighten`).
pub fn straighten(img: Image, degrees: f32) -> Image {
    if degrees.abs() < 1e-3 {
        return img;
    }
    let (w, h) = (img.w, img.h);
    let k = straighten_zoom(w, h, degrees) as f64;
    let t = (degrees as f64).to_radians();
    let (c, s) = ((t.cos() / k) as f32, (t.sin() / k) as f32);
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    let mut out = Image::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let dy = y as f32 - cy;
        for (x, o) in row.iter_mut().enumerate() {
            let dx = x as f32 - cx;
            let sx = c * dx + s * dy + cx;
            let sy = -s * dx + c * dy + cy;
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let cl = |v: f32, n: usize| (v as i64).clamp(0, n as i64 - 1) as usize;
            let (xa, xb, ya, yb) = (cl(x0, w), cl(x0 + 1.0, w), cl(y0, h), cl(y0 + 1.0, h));
            let p = |xx: usize, yy: usize| img.px[yy * w + xx];
            let (a, b, cc, d) = (p(xa, ya), p(xb, ya), p(xa, yb), p(xb, yb));
            for ch in 0..3 {
                let top = a[ch] * (1.0 - fx) + b[ch] * fx;
                let bot = cc[ch] * (1.0 - fx) + d[ch] * fx;
                o[ch] = top * (1.0 - fy) + bot * fy;
            }
        }
    });
    out
}

/// Python's round(): half to even.
fn py_round(v: f32) -> i64 {
    let r = v.round();
    if (v - v.trunc()).abs() == 0.5 && (r as i64) % 2 != 0 {
        (r - v.signum()) as i64
    } else {
        r as i64
    }
}

pub fn crop(img: Image, c: &Crop) -> Image {
    let (w, h) = (img.w as i64, img.h as i64);
    let x0 = py_round(c.x * w as f32).max(0);
    let y0 = py_round(c.y * h as f32).max(0);
    let x1 = py_round((c.x + c.w) * w as f32).min(w);
    let y1 = py_round((c.y + c.h) * h as f32).min(h);
    if (x0, y0, x1, y1) == (0, 0, w, h) || x1 <= x0 || y1 <= y0 {
        return img;
    }
    let (nw, nh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut out = Image::new(nw, nh);
    for y in 0..nh {
        let s = (y0 as usize + y) * img.w + x0 as usize;
        out.px[y * nw..(y + 1) * nw].copy_from_slice(&img.px[s..s + nw]);
    }
    out
}

/// What the stages before geometry leave: everything but rotation, straightening and crop. The editor
/// renders this while a crop is being dragged (the crop box draws over the whole photo).
pub fn render_tone(img: &Image, r: &Recipe, lut: Option<&lut::Lut>) -> Image {
    let ops = PixelOps::new(r, lut);
    let mut out = Image { w: img.w, h: img.h, px: img.px.par_iter().map(|c| ops.apply(*c)).collect() };
    halation(&mut out, r.halation_amount, r.halation_radius);
    bloom(&mut out, r.bloom_amount, r.bloom_threshold, r.bloom_radius);
    Finish::new(r, out.w, out.h).run(&mut out);
    out
}

/// The server's `render_array`: every stage, then rotation and crop. Overlays (light leak,
/// film border, date stamp), resizing and output sharpening are not part of it.
pub fn render(img: &Image, r: &Recipe, lut: Option<&lut::Lut>) -> Image {
    let out = render_tone(img, r, lut);
    crop(straighten(rotate(out, r.rotation), r.straighten), &r.crop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_identity() {
        let mut img = Image::new(4, 3);
        for (i, p) in img.px.iter_mut().enumerate() {
            *p = [i as f32 / 12.0, 0.3, 0.6];
        }
        let out = render(&img, &Recipe::default(), None);
        for (a, b) in img.px.iter().zip(&out.px) {
            for i in 0..3 {
                assert!((shoulder(a[i]) - b[i]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn transfer_tables_are_exact() {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as i32;
        let mut worst = 0.0f32;
        for i in 0..=100_000 {
            let x = i as f32 / 100_000.0;
            worst = worst.max((srgb_to_linear(x) - srgb_to_linear_exact(x)).abs());
            worst = worst.max((linear_to_srgb(x) - linear_to_srgb_exact(x)).abs());
            // a full round trip through both, as white balance does
            assert!((q(linear_to_srgb(srgb_to_linear(x) * 1.3)) - q(linear_to_srgb_exact(srgb_to_linear_exact(x) * 1.3))).abs() <= 1);
        }
        assert!(worst < 2e-4, "{worst}");
    }

    #[test]
    fn hsl_round_trip() {
        for c in [[0.2, 0.5, 0.9], [0.9, 0.1, 0.1], [0.4, 0.4, 0.4], [1.0, 1.0, 0.0]] {
            let back = hsl_to_rgb(rgb_to_hsl(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-3, "{c:?} → {back:?}");
            }
        }
    }

    #[test]
    fn rotation_and_crop() {
        let mut img = Image::new(3, 2);
        for (i, p) in img.px.iter_mut().enumerate() {
            *p = [i as f32, 0.0, 0.0];
        }
        // [0 1 2; 3 4 5] clockwise → [3 0; 4 1; 5 2]
        let r = rotate(img.clone(), 90);
        assert_eq!((r.w, r.h), (2, 3));
        assert_eq!(r.px.iter().map(|p| p[0] as i32).collect::<Vec<_>>(), vec![3, 0, 4, 1, 5, 2]);
        let r = rotate(img.clone(), 270);
        assert_eq!(r.px.iter().map(|p| p[0] as i32).collect::<Vec<_>>(), vec![2, 5, 1, 4, 0, 3]);
        let c = crop(img, &Crop { x: 1.0 / 3.0, y: 0.0, w: 2.0 / 3.0, h: 0.5 });
        assert_eq!(c.px.iter().map(|p| p[0] as i32).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn py_round_half_even() {
        assert_eq!(py_round(0.5), 0);
        assert_eq!(py_round(1.5), 2);
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(2.6), 3);
    }
}
