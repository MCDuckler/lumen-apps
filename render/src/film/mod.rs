//! Physical film simulation: a port of spektrafilm's negative → print → scan pipeline
//! (plans/film-sim.md). Stock data is baked from the reference Python code by
//! tools/film_bake.py into data/film (CC BY-SA 4.0, spektrafilm profiles).
//!
//! Per pixel: linear ProPhoto → film raw exposure (hanatos2025 spectral upsampling LUT) →
//! log exposure → film density through the characteristic curves with DIR-coupler inhibition.
//! Everything after the film density (enlarger light through the negative onto the paper,
//! paper development, viewing the print under its illuminant, output gamut compression,
//! sRGB encoding) is per pixel in film density only, so [`Print`] bakes it into a 3-D table
//! once per settings change; [`Print::exact`] is the spectral reference.

pub mod cam16;
mod data;
pub mod grain;
pub mod spatial;

use cam16::{Cam16, GamutCompress};
use rayon::prelude::*;
use serde::Deserialize;
use std::sync::{Arc, Mutex, OnceLock};

pub use data::{FILMS, PAPERS};

const NL: usize = 81;

// ------------------------------------------------------------------ stock data

#[derive(Deserialize)]
struct FilmJson {
    stock: String,
    name: String,
    target_print: Option<String>,
    xyz_from_input: [[f64; 3]; 3],
    tc_lut_size: usize,
    raw_white: [f64; 3],
    log_exposure: Vec<f64>,
    density_curves: Vec<[f64; 3]>,
    channel_density: Vec<[f64; 3]>,
    base_density: Vec<f64>,
    spectral_mask: Vec<u8>,
    dir_couplers: CouplersJson,
    halation: spatial::Halation,
    density_curves_layers: Vec<[[f64; 3]; 3]>,
    grain: grain::GrainJson,
    #[serde(default)]
    monochrome: bool,
}

#[derive(Deserialize, Clone, Debug)]
pub struct CouplersJson {
    pub active: bool,
    pub amount: f64,
    pub inhibition_samelayer: f64,
    pub inhibition_interlayer: f64,
    pub gamma_samelayer_rgb: [f64; 3],
    pub gamma_interlayer_r_to_gb: [f64; 2],
    pub gamma_interlayer_g_to_rb: [f64; 2],
    pub gamma_interlayer_b_to_rg: [f64; 2],
    pub diffusion_size_um: f64,
    pub diffusion_tail_um: f64,
    pub diffusion_tail_weight: f64,
}

#[derive(Deserialize)]
struct PaperJson {
    stock: String,
    name: String,
    viewing_illuminant: String,
    log_exposure: Vec<f64>,
    density_curves: Vec<[f64; 3]>,
    sensitivity: Vec<[f64; 3]>,
    channel_density: Vec<[f64; 3]>,
    base_density: Vec<f64>,
    spectral_mask: Vec<u8>,
    output_from_xyz: [[f64; 3]; 3],
}

#[derive(Deserialize)]
struct GamutJson {
    knee: [f64; 3],
    lightness_compression: [f64; 3],
    white_jp: f64,
    c_max_l: (f64, f64, usize),
    c_max_h: (f64, f64, usize),
    c_max: Vec<Vec<f64>>,
}

#[derive(Deserialize)]
struct Cam16Json {
    #[serde(rename = "L_A")]
    l_a: f64,
    #[serde(rename = "Y_b")]
    y_b: f64,
}

#[derive(Deserialize)]
struct CommonJson {
    cmfs: Vec<[f64; 3]>,
    illuminants: std::collections::HashMap<String, Vec<f64>>,
    enlarger_illuminant: String,
    dichroic_filters_cmy: Vec<[f64; 3]>,
    output_white_xyz: [f64; 3],
    output_to_xyz: [[f64; 3]; 3],
    xyz_to_output: [[f64; 3]; 3],
    cam16: Cam16Json,
    gamut: GamutJson,
}

/// A negative film stock.
pub struct Film {
    pub stock: String,
    pub name: String,
    pub target_print: Option<String>,
    xyz_from_input: [[f64; 3]; 3],
    tc_n: usize,
    tc: Vec<[f32; 3]>,
    raw_white: [f64; 3],
    /// uniform log-exposure axis: le0 + i·dle
    le0: f64,
    dle: f64,
    curves: Vec<[f64; 3]>,
    /// curves − per-channel min (what develop() uses)
    curves_norm: Vec<[f64; 3]>,
    channel_density: Vec<[f64; 3]>,
    base_density: Vec<f64>,
    mask: Vec<bool>,
    pub couplers: CouplersJson,
    pub halation: spatial::Halation,
    curves_layers: Vec<[[f64; 3]; 3]>,
    pub grain: grain::GrainJson,
    /// black-and-white: three identical layers, monochrome grain
    pub monochrome: bool,
}

/// A print paper.
pub struct Paper {
    pub stock: String,
    pub name: String,
    viewing_illuminant: String,
    le0: f64,
    dle: f64,
    curves: Vec<[f64; 3]>,
    sensitivity: Vec<[f64; 3]>,
    channel_density: Vec<[f64; 3]>,
    base_density: Vec<f64>,
    mask: Vec<bool>,
    output_from_xyz: [[f64; 3]; 3],
}

struct Common {
    cmfs: Vec<[f64; 3]>,
    illuminants: std::collections::HashMap<String, Vec<f64>>,
    enlarger_illuminant: String,
    dichroic: Vec<[f64; 3]>,
    gamut: GamutCompress,
    neutral: serde_json::Value,
}

fn uniform_axis(le: &[f64]) -> (f64, f64) {
    let d = (le[le.len() - 1] - le[0]) / (le.len() - 1) as f64;
    debug_assert!(le.windows(2).all(|w| ((w[1] - w[0]) - d).abs() < 1e-5), "log exposure axis not uniform");
    (le[0], d)
}

fn common() -> &'static Common {
    static C: OnceLock<Common> = OnceLock::new();
    C.get_or_init(|| {
        let j: CommonJson = serde_json::from_slice(data::COMMON).expect("film common.json");
        let g = j.gamut;
        let gamut = GamutCompress {
            cam: Cam16::new(j.output_white_xyz, j.cam16.l_a, j.cam16.y_b),
            to_xyz: j.output_to_xyz,
            from_xyz: j.xyz_to_output,
            knee: g.knee,
            lightness: g.lightness_compression,
            white_jp: g.white_jp,
            l0: g.c_max_l.0,
            l1: g.c_max_l.1,
            nl: g.c_max_l.2,
            h0: g.c_max_h.0,
            dh: g.c_max_h.1,
            nh: g.c_max_h.2,
            table: g.c_max.into_iter().flatten().collect(),
        };
        Common {
            cmfs: j.cmfs,
            illuminants: j.illuminants,
            enlarger_illuminant: j.enlarger_illuminant,
            dichroic: j.dichroic_filters_cmy,
            gamut,
            neutral: serde_json::from_slice(data::NEUTRAL).expect("film neutral_filters.json"),
        }
    })
}

/// A film stock by id (e.g. "kodak_portra_400"); loaded once.
pub fn film(stock: &str) -> Option<Arc<Film>> {
    static CACHE: OnceLock<Mutex<Vec<Arc<Film>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(f) = cache.lock().unwrap().iter().find(|f| f.stock == stock) {
        return Some(f.clone());
    }
    let (_, json, tc) = FILMS.iter().find(|(s, _, _)| *s == stock)?;
    let j: FilmJson = serde_json::from_slice(json).ok()?;
    let tc: Vec<[f32; 3]> = tc.chunks_exact(12).map(|c| {
        let f = |i: usize| f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
        [f(0), f(4), f(8)]
    }).collect();
    assert_eq!(tc.len(), j.tc_lut_size * j.tc_lut_size);
    let (le0, dle) = uniform_axis(&j.log_exposure);
    let mut min = [f64::INFINITY; 3];
    for c in &j.density_curves {
        for i in 0..3 {
            min[i] = min[i].min(c[i]);
        }
    }
    let curves_norm = j.density_curves.iter().map(|c| [c[0] - min[0], c[1] - min[1], c[2] - min[2]]).collect();
    let f = Arc::new(Film {
        stock: j.stock,
        name: j.name,
        target_print: j.target_print,
        xyz_from_input: j.xyz_from_input,
        tc_n: j.tc_lut_size,
        tc,
        raw_white: j.raw_white,
        le0,
        dle,
        curves: j.density_curves,
        curves_norm,
        channel_density: j.channel_density,
        base_density: j.base_density,
        mask: j.spectral_mask.iter().map(|m| *m != 0).collect(),
        couplers: j.dir_couplers,
        halation: j.halation,
        curves_layers: j.density_curves_layers,
        grain: j.grain,
        monochrome: j.monochrome,
    });
    cache.lock().unwrap().push(f.clone());
    Some(f)
}

/// A print paper by id (e.g. "kodak_portra_endura"); loaded once.
pub fn paper(stock: &str) -> Option<Arc<Paper>> {
    static CACHE: OnceLock<Mutex<Vec<Arc<Paper>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap().iter().find(|p| p.stock == stock) {
        return Some(p.clone());
    }
    let (_, json) = PAPERS.iter().find(|(s, _)| *s == stock)?;
    let j: PaperJson = serde_json::from_slice(json).ok()?;
    let (le0, dle) = uniform_axis(&j.log_exposure);
    let p = Arc::new(Paper {
        stock: j.stock,
        name: j.name,
        viewing_illuminant: j.viewing_illuminant,
        le0,
        dle,
        curves: j.density_curves,
        sensitivity: j.sensitivity,
        channel_density: j.channel_density,
        base_density: j.base_density,
        mask: j.spectral_mask.iter().map(|m| *m != 0).collect(),
        output_from_xyz: j.output_from_xyz,
    });
    cache.lock().unwrap().push(p.clone());
    Some(p)
}

// ------------------------------------------------------------------ settings

/// What the user sets (the recipe's `film` block maps onto this).
#[derive(Clone, Debug, PartialEq)]
pub struct FilmSettings {
    pub film: String,
    pub paper: String,
    /// camera exposure compensation, stops (also re-balances the print, as on a real enlarger
    /// set up for this exposure)
    pub exposure_ev: f64,
    /// metered exposure added on top (see [`auto_exposure_ev`]); the print balance ignores it
    pub auto_ev: f64,
    /// DIR coupler strength, 0..2 (1 = stock)
    pub couplers: f64,
    /// negative contrast (density curve gamma factor)
    pub gamma: f64,
    /// print exposure multiplier
    pub print_exposure: f64,
    /// enlarger filtration shifts from neutral, Kodak CC units
    pub y_filter_shift: f64,
    pub m_filter_shift: f64,
    /// long edge of the frame on film, mm (36 = 135 format): sets the physical scale of
    /// halation, scatter and coupler diffusion
    pub format_mm: f64,
    /// halation (back-reflection glow) and in-emulsion scatter strength, 1 = stock
    pub halation: f64,
    pub scatter: f64,
    /// diffusion filter in front of the lens (bloom): kind, strength 0..1, size
    pub diffusion: Option<spatial::Diffusion>,
    pub diffusion_strength: f64,
    pub diffusion_size: f64,
    /// spatial effects (halation, scatter, coupler diffusion, scanner sharpening) on/off
    pub spatial: bool,
    /// viewing flare on the print, % of the illuminant (spektrafilm's glare, its mean)
    pub glare_percent: f64,
    /// scanner unsharp mask (σ px, amount)
    pub unsharp: (f64, f64),
    /// grain strength (0 = none, 1 = the model's) and crystal size (1 = stock)
    pub grain: f64,
    pub grain_size: f64,
    /// grain pattern seed
    pub grain_seed: u64,
    /// applied to the linear input first (white balance); identity by default
    pub input_matrix: [[f64; 3]; 3],
}

impl FilmSettings {
    pub fn new(film: &str, paper: &str) -> FilmSettings {
        FilmSettings {
            film: film.into(),
            paper: paper.into(),
            exposure_ev: 0.0,
            auto_ev: 0.0,
            couplers: 1.0,
            gamma: 1.0,
            print_exposure: 1.0,
            y_filter_shift: 0.0,
            m_filter_shift: 0.0,
            format_mm: 36.0,
            halation: 1.0,
            scatter: 1.0,
            diffusion: None,
            diffusion_strength: 0.0,
            diffusion_size: 1.0,
            spatial: true,
            glare_percent: 0.03,
            unsharp: (0.7, 0.7),
            grain: 1.0,
            grain_size: 1.0,
            grain_seed: 0,
            input_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }
}

// ------------------------------------------------------------------ maths helpers

/// np.interp on a uniform axis x0 + i·dx (edge values outside).
#[inline]
fn interp_uniform(x: f64, x0: f64, dx: f64, ys: &[[f64; 3]], c: usize) -> f64 {
    let t = (x - x0) / dx;
    if !(t > 0.0) {
        return ys[0][c];
    }
    let n = ys.len();
    if t >= (n - 1) as f64 {
        return ys[n - 1][c];
    }
    let i = t as usize;
    let f = t - i as f64;
    ys[i][c] + (ys[i + 1][c] - ys[i][c]) * f
}

/// np.interp with an increasing (not necessarily uniform) axis.
fn interp_sorted(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let j = xs.partition_point(|v| *v <= x); // first index with xs[j] > x
    let i = j - 1;
    let d = xs[j] - xs[i];
    if d == 0.0 {
        return ys[i];
    }
    ys[i] + (ys[j] - ys[i]) * (x - xs[i]) / d
}

#[inline]
fn mitchell(t: f64) -> f64 {
    const B: f64 = 1.0 / 3.0;
    const C: f64 = 1.0 / 3.0;
    let x = t.abs();
    if x < 1.0 {
        ((12.0 - 9.0 * B - 6.0 * C) * x * x * x + (-18.0 + 12.0 * B + 6.0 * C) * x * x + (6.0 - 2.0 * B)) / 6.0
    } else if x < 2.0 {
        ((-B - 6.0 * C) * x * x * x + (6.0 * B + 30.0 * C) * x * x + (-12.0 * B - 48.0 * C) * x + (8.0 * B + 24.0 * C)) / 6.0
    } else {
        0.0
    }
}

#[inline]
fn reflect(i: i64, n: i64) -> usize {
    (if i < 0 { -i } else if i >= n { 2 * (n - 1) - i } else { i }) as usize
}

#[inline]
fn srgb_oetf(l: f64) -> f64 {
    if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.signum() * l.abs().powf(1.0 / 2.4) - 0.055 }
}

// ------------------------------------------------------------------ negative

/// The negative for one set of settings: input RGB → film CMY density.
pub struct Negative {
    film: Arc<Film>,
    gain: f64,
    /// per channel: develop x axis = log_exposure / gamma
    x0: f64,
    dx: f64,
    couplers: Option<([[f64; 3]; 3], Vec<[f64; 3]>)>,
}

impl grain::Grain {
    /// The grain of a stock at a pixel size (µm on the film); `size` scales the crystals.
    pub fn for_film(f: &Film, px_um: f64, size: f64) -> grain::Grain {
        let mut g = grain::Grain::new(&f.curves_norm, &f.curves_layers, &f.grain, px_um, size);
        g.mono = f.monochrome;
        g
    }
}

impl Negative {
    pub fn new(film: Arc<Film>, s: &FilmSettings) -> Negative {
        let x0 = film.le0 / s.gamma;
        let dx = film.dle / s.gamma;
        let couplers = (film.couplers.active && s.couplers > 0.0).then(|| {
            let c = &film.couplers;
            let mut m = [[0.0; 3]; 3];
            for i in 0..3 {
                m[i][i] = c.gamma_samelayer_rgb[i] * c.inhibition_samelayer;
            }
            m[0][1] = c.gamma_interlayer_r_to_gb[0] * c.inhibition_interlayer;
            m[0][2] = c.gamma_interlayer_r_to_gb[1] * c.inhibition_interlayer;
            m[1][0] = c.gamma_interlayer_g_to_rb[0] * c.inhibition_interlayer;
            m[1][2] = c.gamma_interlayer_g_to_rb[1] * c.inhibition_interlayer;
            m[2][0] = c.gamma_interlayer_b_to_rg[0] * c.inhibition_interlayer;
            m[2][1] = c.gamma_interlayer_b_to_rg[1] * c.inhibition_interlayer;
            for row in &mut m {
                for v in row.iter_mut() {
                    *v *= c.amount * s.couplers;
                }
            }
            // curves before inhibition: what the layer would develop to without its couplers
            let n = film.curves_norm.len();
            let le: Vec<f64> = (0..n).map(|i| film.le0 + i as f64 * film.dle).collect();
            let mut curves0 = vec![[0.0; 3]; n];
            for ch in 0..3 {
                let le_0: Vec<f64> = (0..n)
                    .map(|j| le[j] - (0..3).map(|k| film.curves_norm[j][k] * m[k][ch]).sum::<f64>())
                    .collect();
                let ys: Vec<f64> = film.curves_norm.iter().map(|c| c[ch]).collect();
                for j in 0..n {
                    curves0[j][ch] = interp_sorted(le[j], &le_0, &ys);
                }
            }
            (m, curves0)
        });
        Negative { gain: 2f64.powf(s.exposure_ev + s.auto_ev), film, x0, dx, couplers }
    }

    /// Film raw exposure (before exposure compensation) of linear input RGB.
    pub fn raw(&self, rgb: [f64; 3]) -> [f64; 3] {
        let f = &*self.film;
        let xyz = cam16::mat_mul(&f.xyz_from_input, rgb);
        let b = xyz[0] + xyz[1] + xyz[2];
        let bb = b.max(1e-10);
        let (x, y) = (xyz[0] / bb, xyz[1] / bb);
        // tri2quad
        let qy = (y / (1.0 - x).max(1e-10)).clamp(0.0, 1.0);
        let qx = ((1.0 - x) * (1.0 - x)).clamp(0.0, 1.0);
        let n = f.tc_n as i64;
        let s = (n - 1) as f64;
        let base_frac = |c: f64| {
            let c = c.clamp(0.0, s);
            if c >= s { (n - 2, 1.0) } else { (c.floor() as i64, c - c.floor()) }
        };
        let (xb, xf) = base_frac(qx * s);
        let (yb, yf) = base_frac(qy * s);
        let wx = [mitchell(xf + 1.0), mitchell(xf), mitchell(xf - 1.0), mitchell(xf - 2.0)];
        let wy = [mitchell(yf + 1.0), mitchell(yf), mitchell(yf - 1.0), mitchell(yf - 2.0)];
        let mut out = [0.0f64; 3];
        let mut wsum = 0.0;
        for i in 0..4 {
            let xi = reflect(xb - 1 + i as i64, n);
            for j in 0..4 {
                let yj = reflect(yb - 1 + j as i64, n);
                let w = wx[i] * wy[j];
                wsum += w;
                let v = f.tc[xi * f.tc_n + yj];
                for c in 0..3 {
                    out[c] += w * v[c] as f64;
                }
            }
        }
        let b = if b.is_finite() { b } else { 0.0 };
        out.map(|v| if wsum != 0.0 { v / wsum * b } else { v * b })
    }

    /// Film CMY density (normalized: 0 = film base + fog) of linear input RGB.
    pub fn density(&self, rgb: [f64; 3]) -> [f64; 3] {
        let raw = self.raw(rgb);
        let log_raw = raw.map(|r| (r * self.gain).max(0.0).add_tiny().log10());
        self.develop(log_raw)
    }

    pub fn develop(&self, log_raw: [f64; 3]) -> [f64; 3] {
        match self.coupler_correction(log_raw) {
            None => self.develop_uninhibited(log_raw),
            Some(corr) => self.develop_inhibited(log_raw, corr),
        }
    }

    /// Density without couplers (the stock curves).
    #[inline]
    pub fn develop_uninhibited(&self, log_raw: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|c| interp_uniform(log_raw[c], self.x0, self.dx, &self.film.curves_norm, c))
    }

    /// The log-exposure inhibition the couplers released by this density cause (before their
    /// diffusion), or None without couplers.
    #[inline]
    pub fn coupler_correction(&self, log_raw: [f64; 3]) -> Option<[f64; 3]> {
        let (m, _) = self.couplers.as_ref()?;
        let d = self.develop_uninhibited(log_raw);
        Some([0, 1, 2].map(|c| d[0] * m[0][c] + d[1] * m[1][c] + d[2] * m[2][c]))
    }

    /// Density with the (possibly diffused) coupler correction applied.
    #[inline]
    pub fn develop_inhibited(&self, log_raw: [f64; 3], corr: [f64; 3]) -> [f64; 3] {
        let (_, curves0) = self.couplers.as_ref().expect("couplers");
        [0, 1, 2].map(|c| interp_uniform(log_raw[c] - corr[c], self.x0, self.dx, curves0, c))
    }

    pub fn has_couplers(&self) -> bool {
        self.couplers.is_some()
    }

    #[inline]
    pub fn log_raw(&self, raw: [f64; 3]) -> [f64; 3] {
        raw.map(|r| (r * self.gain).max(0.0).add_tiny().log10())
    }

    /// The density range the print table must cover.
    fn density_range(&self) -> ([f64; 3], [f64; 3]) {
        let mut hi = [0.0f64; 3];
        for c in &self.film.curves_norm {
            for i in 0..3 {
                hi[i] = hi[i].max(c[i]);
            }
        }
        if let Some((_, c0)) = &self.couplers {
            for c in c0 {
                for i in 0..3 {
                    hi[i] = hi[i].max(c[i]);
                }
            }
        }
        ([0.0; 3], hi)
    }
}

trait Tiny {
    fn add_tiny(self) -> f64;
}
impl Tiny for f64 {
    #[inline]
    fn add_tiny(self) -> f64 {
        self + 1e-10
    }
}

// ------------------------------------------------------------------ print + scan

/// Enlarger, paper and scan for one set of settings: film CMY density → output sRGB (encoded).
pub struct Print {
    film: Arc<Film>,
    paper: Arc<Paper>,
    /// enlarger light × paper sensitivity, per wavelength (0 where the film's spectra are NaN),
    /// with the mid-grey normalization and print exposure folded in
    print_w: Vec<[f64; 3]>,
    /// viewing light × CMFs / Y normalization, per wavelength (0 where the paper's are NaN)
    scan_w: Vec<[f64; 3]>,
    print_exposure: f64,
    /// mean viewing flare, XYZ
    glare: [f64; 3],
    gamut: &'static GamutCompress,
    table: Option<Table>,
}

struct Table {
    n: usize,
    lo: [f64; 3],
    step: [f64; 3],
    data: Vec<[f32; 3]>,
}

impl Print {
    pub fn new(neg: &Negative, s: &FilmSettings, paper: Arc<Paper>) -> Print {
        let cm = common();
        let film = neg.film.clone();
        let src = &cm.illuminants[&cm.enlarger_illuminant];
        let neutral = cm.neutral.get(&paper.stock).and_then(|p| p.get(&film.stock)).and_then(|v| v.as_array());
        let nf: [f64; 3] = match neutral {
            Some(a) if a.len() == 3 => [0, 1, 2].map(|i| a[i].as_f64().unwrap_or(0.0)),
            _ => [0.0, 65.0, 55.0],
        };
        let cc = [nf[0], nf[1] + s.m_filter_shift, nf[2] + s.y_filter_shift];
        let t = cc.map(|v| 10f64.powf(-v / 100.0));
        let illum: Vec<f64> = (0..NL)
            .map(|l| {
                let f = cm.dichroic[l];
                src[l] * (0..3).map(|c| 1.0 - (1.0 - f[c]) * (1.0 - t[c])).product::<f64>()
            })
            .collect();
        let mut print_w: Vec<[f64; 3]> = (0..NL)
            .map(|l| if film.mask[l] { paper.sensitivity[l].map(|v| v * illum[l]) } else { [0.0; 3] })
            .collect();
        // mid-grey balance: a 0.184 grey shot at this exposure prints to raw geomean 1
        let g = 0.184 * 2f64.powf(s.exposure_ev);
        let log_raw = film.raw_white.map(|r| (r * g).add_tiny().log10());
        let d_mid = [0, 1, 2].map(|c| interp_uniform(log_raw[c], film.le0 / s.gamma, film.dle / s.gamma, &film.curves, c));
        let raw_mid = Self::integrate(&film.channel_density, &film.base_density, &print_w, d_mid);
        let geo = raw_mid.iter().map(|v| v.max(1e-10).ln()).sum::<f64>() / 3.0;
        let k = 1.0 / geo.exp();
        for w in &mut print_w {
            for v in w.iter_mut() {
                *v *= k;
            }
        }
        let view = &cm.illuminants[&paper.viewing_illuminant];
        let norm: f64 = (0..NL).map(|l| view[l] * cm.cmfs[l][1]).sum();
        let scan_w = (0..NL)
            .map(|l| if paper.mask[l] { cm.cmfs[l].map(|v| v * view[l] / norm) } else { [0.0; 3] })
            .collect();
        let illum_xyz = [0, 1, 2].map(|c| (0..NL).map(|l| view[l] * cm.cmfs[l][c]).sum::<f64>() / norm);
        let glare = illum_xyz.map(|v| v * s.glare_percent / 100.0);
        Print { film, paper, print_w, scan_w, print_exposure: s.print_exposure, glare, gamut: &cm.gamut, table: None }
    }

    /// Film density → paper density (the enlarger exposure and paper development).
    pub fn paper_density(&self, d: [f64; 3]) -> [f64; 3] {
        let f = &*self.film;
        let raw = Self::integrate(&f.channel_density, &f.base_density, &self.print_w, d);
        let p = &*self.paper;
        [0, 1, 2].map(|c| {
            // spektrafilm: log10 of the balanced raw, back to linear, × print exposure, log10 again
            let lr = raw[c].max(0.0).add_tiny().log10();
            let lr = (10f64.powf(lr) * self.print_exposure).max(0.0).add_tiny().log10();
            interp_uniform(lr, p.le0, p.dle, &p.curves, c)
        })
    }

    /// Paper density → linear output RGB (before gamut compression).
    pub fn scan_linear(&self, dp: [f64; 3]) -> [f64; 3] {
        let p = &*self.paper;
        let xyz = Self::integrate(&p.channel_density, &p.base_density, &self.scan_w, dp);
        let xyz = [0, 1, 2].map(|c| 10f64.powf(xyz[c].max(0.0).add_tiny().log10()) + self.glare[c]);
        cam16::mat_mul(&p.output_from_xyz, xyz)
    }

    /// The full spectral reference: film density → linear output sRGB (gamut compressed; the
    /// scanner sharpening and the encoding follow on the whole image).
    pub fn exact(&self, d: [f64; 3]) -> [f64; 3] {
        self.gamut.apply(self.scan_linear(self.paper_density(d)))
    }

    /// Bake [`exact`](Self::exact) into an n³ table over the negative's density range.
    pub fn bake(&mut self, neg: &Negative, n: usize) {
        let (lo, hi) = neg.density_range();
        let step = [0, 1, 2].map(|c| (hi[c] - lo[c]).max(1e-6) / (n - 1) as f64);
        let mut data = vec![[0f32; 3]; n * n * n];
        data.par_chunks_mut(n * n).enumerate().for_each(|(i, plane)| {
            for j in 0..n {
                for k in 0..n {
                    let d = [lo[0] + i as f64 * step[0], lo[1] + j as f64 * step[1], lo[2] + k as f64 * step[2]];
                    // stored encoded: trilinear in linear light is far off near black
                    plane[j * n + k] = self.exact(d).map(|v| srgb_oetf(v) as f32);
                }
            }
        });
        self.table = Some(Table { n, lo, step, data });
    }

    /// Film density → linear output sRGB, through the table if baked (trilinear).
    #[inline]
    pub fn apply(&self, d: [f64; 3]) -> [f32; 3] {
        let Some(t) = &self.table else {
            return self.exact(d).map(|v| v as f32);
        };
        let n = t.n;
        let mut idx = [0usize; 3];
        let mut fr = [0f32; 3];
        for c in 0..3 {
            let x = ((d[c] - t.lo[c]) / t.step[c]).clamp(0.0, (n - 1) as f64);
            let i = (x as usize).min(n - 2);
            idx[c] = i;
            fr[c] = (x - i as f64) as f32;
        }
        let at = |a: usize, b: usize, c: usize| t.data[(a * n + b) * n + c];
        // (returns linear: decoded below)
        let mut out = [0f32; 3];
        for (da, wa) in [(0, 1.0 - fr[0]), (1, fr[0])] {
            for (db, wb) in [(0, 1.0 - fr[1]), (1, fr[1])] {
                for (dc, wc) in [(0, 1.0 - fr[2]), (1, fr[2])] {
                    let v = at(idx[0] + da, idx[1] + db, idx[2] + dc);
                    let w = wa * wb * wc;
                    out[0] += v[0] * w;
                    out[1] += v[1] * w;
                    out[2] += v[2] * w;
                }
            }
        }
        out.map(crate::srgb_to_linear)
    }
}

/// spektrafilm's centre-weighted meter: the EV that brings the Gaussian-weighted (σ = 0.2 of the
/// long edge) luminance of linear ProPhoto pixels to 0.184. Measured on a ≤256 px
/// nearest-neighbour copy, as the reference does.
pub fn auto_exposure_ev(px: &[[f32; 3]], w: usize, h: usize) -> f64 {
    const Y: [f64; 3] = [0.288_040_2, 0.711_874_1, 0.000_085_7];
    let long = w.max(h);
    let (sw, sh) = if long > 256 {
        let k = 256.0 / long as f64;
        (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1))
    } else {
        (w, h)
    };
    let (nx, ny) = (sw as f64 / sw.max(sh) as f64, sh as f64 / sw.max(sh) as f64);
    let (mut acc, mut wsum) = (0.0, 0.0);
    for j in 0..sh {
        let y = (j as f64 / sh as f64 - 0.5) * ny;
        let src_y = ((j as f64 + 0.5) * h as f64 / sh as f64) as usize;
        for i in 0..sw {
            let x = (i as f64 / sw as f64 - 0.5) * nx;
            let src_x = ((i as f64 + 0.5) * w as f64 / sw as f64) as usize;
            let p = px[src_y.min(h - 1) * w + src_x.min(w - 1)];
            let lum = Y[0] * p[0] as f64 + Y[1] * p[1] as f64 + Y[2] * p[2] as f64;
            let m = (-(x * x + y * y) / (2.0 * 0.2 * 0.2)).exp();
            acc += lum * m;
            wsum += m;
        }
    }
    let ev = -(acc / wsum / 0.184).log2();
    if ev.is_finite() { ev } else { 0.0 }
}

/// Simulate a whole image: linear ProPhoto pixels (w × h) in, encoded sRGB out. Grain is
/// not in yet (F4). One-shot; an editor keeps a [`FilmPipeline`] instead.
pub fn simulate(px: &[[f32; 3]], w: usize, h: usize, s: &FilmSettings, table: Option<usize>) -> Option<Vec<[f32; 3]>> {
    FilmPipeline::default().render(0, px, w, h, s, table)
}

/// The settings a stage depends on, as comparable bits.
fn key(strings: &[&str], nums: &[f64]) -> Vec<u64> {
    let mut k: Vec<u64> = nums.iter().map(|v| v.to_bits()).collect();
    for s in strings {
        k.push(s.len() as u64);
        k.extend(s.bytes().map(u64::from));
    }
    k
}

/// The film simulation with its stages cached: a change re-runs only the stages after it
/// (stock/halation → everything; exposure/couplers/contrast → development onwards; print
/// filtration/exposure → the print table onwards).
#[derive(Default)]
pub struct FilmPipeline {
    raw: Option<(Vec<u64>, [spatial::Plane; 3])>,
    density: Option<(Vec<u64>, Vec<[f32; 3]>)>,
    print: Option<(Vec<u64>, Arc<Print>)>,
}

impl FilmPipeline {
    /// `input_id` names the pixels (the caller changes it when the base image changes).
    pub fn render(&mut self, input_id: u64, px: &[[f32; 3]], w: usize, h: usize, s: &FilmSettings, table: Option<usize>) -> Option<Vec<[f32; 3]>> {
        let timing = std::env::var_os("P3K_FILM_TIMING").is_some();
        let mut t0 = std::time::Instant::now();
        let mut lap = |what: &str| {
            if timing {
                eprintln!("  {what:12} {:?}", t0.elapsed());
                t0 = std::time::Instant::now();
            }
        };
        let neg = Negative::new(film(&s.film)?, s);
        let px_um = s.format_mm * 1000.0 / w.max(h) as f64;
        let spatial = if s.spatial { 1.0 } else { 0.0 };

        // 1. film raw exposure with halation and scatter, before the exposure gain (both linear)
        let mut k_raw = key(&[&s.film], &[input_id as f64, w as f64, h as f64, px_um, spatial, s.halation, s.scatter]);
        k_raw.extend(key(&[], &s.input_matrix.concat()));
        // highlight-only diffusion spreads light above ~2 stops over metered mid grey
        let diffusion = s.diffusion.filter(|_| s.spatial && s.diffusion_strength > 0.0);
        let knee = (0.184 * 4.0 / 2f64.powf(s.auto_ev + s.exposure_ev)) as f32;
        if let Some(d) = diffusion {
            k_raw.extend(key(&[&format!("{d:?}")], &[s.diffusion_strength, s.diffusion_size, knee as f64]));
        }
        let im = s.input_matrix;
        if self.raw.as_ref().is_none_or(|(k, _)| *k != k_raw) {
            self.density = None;
            let mut planes: [spatial::Plane; 3] = [Vec::new(), Vec::new(), Vec::new()];
            let raw: Vec<[f32; 3]> = px
                .par_iter()
                .map(|p| neg.raw(cam16::mat_mul(&im, [p[0] as f64, p[1] as f64, p[2] as f64])).map(|v| v as f32))
                .collect();
            for (c, plane) in planes.iter_mut().enumerate() {
                *plane = raw.par_iter().map(|r| r[c]).collect();
            }
            drop(raw);
            lap("raw");
            if let Some(d) = diffusion {
                spatial::diffusion(&mut planes, w, h, d, s.diffusion_strength, s.diffusion_size, knee, px_um);
                lap("diffusion");
            }
            if s.spatial {
                spatial::halation(&mut planes, w, h, &neg.film.halation, s.scatter, s.halation, px_um);
            }
            lap("halation");
            self.raw = Some((k_raw.clone(), planes));
        }
        let planes = &self.raw.as_ref().unwrap().1;

        // 2. development with (diffusing) DIR couplers
        let mut k_dens = k_raw.clone();
        k_dens.extend(key(&[], &[s.exposure_ev, s.auto_ev, s.couplers, s.gamma, s.grain, s.grain_size, s.grain_seed as f64]));
        if self.density.as_ref().is_none_or(|(k, _)| *k != k_dens) {
            let log_raw = |i: usize| neg.log_raw([planes[0][i] as f64, planes[1][i] as f64, planes[2][i] as f64]);
            let c = &neg.film.couplers;
            let density: Vec<[f32; 3]> = if !neg.has_couplers() {
                (0..w * h).into_par_iter().map(|i| neg.develop_uninhibited(log_raw(i)).map(|v| v as f32)).collect()
            } else if s.spatial && c.diffusion_size_um > 0.0 {
                let (size, tail, wt) = (c.diffusion_size_um / px_um, c.diffusion_tail_um / px_um, c.diffusion_tail_weight as f32);
                let mut corr: [spatial::Plane; 3] = [vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]];
                {
                    let [c0, c1, c2] = &mut corr;
                    c0.par_iter_mut().zip(c1.par_iter_mut()).zip(c2.par_iter_mut()).enumerate().for_each(|(i, ((a, b), c))| {
                        let v = neg.coupler_correction(log_raw(i)).unwrap();
                        (*a, *b, *c) = (v[0] as f32, v[1] as f32, v[2] as f32);
                    });
                }
                let p: [spatial::Plane; 3] = corr.map(|plane| {
                    let g = spatial::gaussian(&plane, w, h, size);
                    let mut e = spatial::exponential(&plane, w, h, tail);
                    e.par_iter_mut().zip(g.par_iter()).for_each(|(b, a)| *b = (1.0 - wt) * a + wt * *b);
                    e
                });
                (0..w * h)
                    .into_par_iter()
                    .map(|i| neg.develop_inhibited(log_raw(i), [p[0][i] as f64, p[1][i] as f64, p[2][i] as f64]).map(|v| v as f32))
                    .collect()
            } else {
                (0..w * h).into_par_iter().map(|i| neg.develop(log_raw(i)).map(|v| v as f32)).collect()
            };
            lap("develop+dir");
            let mut density = density;
            if s.grain > 0.0 {
                let f = &neg.film;
                let mut g = grain::Grain::new(&f.curves_norm, &f.curves_layers, &f.grain, px_um, s.grain_size);
                g.mono = f.monochrome;
                g.apply(&mut density, w, h, s.grain, s.grain_seed);
            }
            lap("grain");
            self.density = Some((k_dens, density));
        }
        let density = &self.density.as_ref().unwrap().1;

        // 3. print: enlarger, paper, scan (as a table)
        let k_print = key(&[&s.film, &s.paper], &[s.exposure_ev, s.gamma, s.couplers, s.print_exposure, s.y_filter_shift, s.m_filter_shift, s.glare_percent, table.unwrap_or(0) as f64]);
        if self.print.as_ref().is_none_or(|(k, _)| *k != k_print) {
            let mut print = Print::new(&neg, s, paper(&s.paper)?);
            if let Some(n) = table {
                print.bake(&neg, n);
            }
            lap("print bake");
            self.print = Some((k_print, Arc::new(print)));
        }
        let print = self.print.as_ref().unwrap().1.clone();
        let mut out: Vec<[f32; 3]> = density.par_iter().map(|d| print.apply([d[0] as f64, d[1] as f64, d[2] as f64])).collect();
        lap("print");

        // 4. scanner sharpening, encoding
        if s.spatial && s.unsharp.0 > 0.0 && s.unsharp.1 > 0.0 {
            let mut p: [spatial::Plane; 3] = [0, 1, 2].map(|c| out.par_iter().map(|v| v[c]).collect());
            for plane in &mut p {
                spatial::unsharp(plane, w, h, s.unsharp.0, s.unsharp.1);
            }
            out.par_iter_mut().enumerate().for_each(|(i, v)| *v = [p[0][i], p[1][i], p[2][i]]);
        }
        lap("unsharp");
        out.par_iter_mut().for_each(|v| *v = v.map(crate::linear_to_srgb));
        lap("encode");
        Some(out)
    }
}

impl Print {
    #[inline]
    fn integrate(cd: &[[f64; 3]], base: &[f64], w: &[[f64; 3]], d: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for l in 0..NL {
            let wl = w[l];
            if wl[0] == 0.0 && wl[1] == 0.0 && wl[2] == 0.0 {
                continue;
            }
            let dens = d[0] * cd[l][0] + d[1] * cd[l][1] + d[2] * cd[l][2] + base[l];
            let t = 10f64.powf(-dens);
            out[0] += t * wl[0];
            out[1] += t * wl[1];
            out[2] += t * wl[2];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cam16_ucs_matches_colour() {
        let j: serde_json::Value = serde_json::from_slice(data::COMMON).unwrap();
        let t = &j["tests"];
        let v = |k: &str| -> Vec<[f64; 3]> { serde_json::from_value(t[k].clone()).unwrap() };
        let cam = &common().gamut.cam;
        for (x, want) in v("cam16ucs_xyz").iter().zip(v("cam16ucs_jab")) {
            let got = cam.to_ucs(*x);
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() < 1e-6, "{x:?}: {got:?} vs {want:?}");
            }
            let back = cam.from_ucs(got);
            for c in 0..3 {
                assert!((back[c] - x[c]).abs() < 1e-7, "round trip {x:?} → {back:?}");
            }
        }
        for (x, want) in v("compress_in").iter().zip(v("compress_out")) {
            let got = common().gamut.apply(*x);
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() < 1e-6, "{x:?}: {got:?} vs {want:?}");
            }
        }
    }

    #[test]
    fn every_stock_loads() {
        for (s, _, _) in FILMS {
            assert!(film(s).is_some(), "{s}");
        }
        for (s, _) in PAPERS {
            assert!(paper(s).is_some(), "{s}");
        }
    }
}

// ------------------------------------------------------------------ recipes

/// A linear ProPhoto image (the server's `/base_linear`).
#[derive(Clone)]
pub struct LinearImage {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
}

impl LinearImage {
    /// From the 16-bit PNG `/base_linear` serves.
    pub fn from_png(bytes: &[u8]) -> Result<LinearImage, String> {
        let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgb32f();
        Ok(LinearImage { w: img.width() as usize, h: img.height() as usize, px: img.pixels().map(|p| p.0).collect() })
    }

    /// The size [`crate::Image::thumbnail`] gives, area-averaged (correct in linear light).
    pub fn thumbnail(&self, long_edge: usize) -> LinearImage {
        let (w, h) = crate::resize::thumbnail_size(self.w, self.h, long_edge);
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let fx = self.w as f32 / w as f32;
        let fy = self.h as f32 / h as f32;
        let mut px = vec![[0f32; 3]; w * h];
        px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let y0 = (y as f32 * fy) as usize;
            let y1 = (((y + 1) as f32 * fy).ceil() as usize).min(self.h).max(y0 + 1);
            for (x, o) in row.iter_mut().enumerate() {
                let x0 = (x as f32 * fx) as usize;
                let x1 = (((x + 1) as f32 * fx).ceil() as usize).min(self.w).max(x0 + 1);
                let mut acc = [0f32; 3];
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
        LinearImage { w, h, px }
    }
}

const SRGB_TO_PROPHOTO: [[f64; 3]; 3] = [
    [0.529_345_87, 0.330_072_8, 0.140_581_24],
    [0.098_374_4, 0.873_461_07, 0.028_164_702],
    [0.016_883_187, 0.117_672_466, 0.865_444_24],
];

/// The recipe's white balance (per-channel gains in linear sRGB, as the regular pipeline)
/// as a matrix on linear ProPhoto.
fn wb_matrix(r: &crate::Recipe) -> [[f64; 3]; 3] {
    let t = (r.wb_temp - 5500) as f64 / 5500.0;
    let g = [1.0 + 0.4 * t, 1.0 - 0.3 * r.wb_tint as f64, 1.0 - 0.4 * t];
    let p = SRGB_TO_PROPHOTO;
    let pi = cam16::inverse(&p);
    let mut m = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = (0..3).map(|k| p[i][k] * g[k] * pi[k][j]).sum();
        }
    }
    m
}

/// The film settings a recipe asks for (`auto_ev` = the frame's meter reading, or 0).
pub fn settings_for(r: &crate::Recipe, auto_ev: f64) -> Option<FilmSettings> {
    let f = r.film.as_ref()?;
    let stock = film(&f.stock)?;
    let paper = f.paper.clone().or_else(|| stock.target_print.clone())?;
    let mut s = FilmSettings::new(&f.stock, &paper);
    s.auto_ev = if f.auto_exposure { auto_ev } else { 0.0 } + r.exposure as f64;
    s.exposure_ev = f.negative_ev as f64;
    s.print_exposure = 2f64.powf(f.print_ev as f64);
    s.y_filter_shift = f.y_filter as f64;
    s.m_filter_shift = f.m_filter as f64;
    s.gamma = f.contrast as f64;
    s.couplers = f.couplers as f64;
    s.halation = f.halation as f64;
    let (amount, size) = stock_grain(&f.stock);
    s.grain = f.grain as f64 * amount;
    s.grain_size = f.grain_size as f64 * size;
    s.format_mm = f.format_mm as f64;
    s.diffusion = spatial::Diffusion::parse(&f.diffusion);
    s.diffusion_strength = f.diffusion_amount as f64;
    s.diffusion_size = f.diffusion_size as f64;
    s.input_matrix = wb_matrix(r);
    Some(s)
}

/// The recipe without what film mode replaces or does before the film: what runs on the print.
pub fn print_recipe(r: &crate::Recipe) -> crate::Recipe {
    crate::Recipe {
        exposure: 0.0,
        wb_temp: 5500,
        wb_tint: 0.0,
        lut: None,
        halation_amount: 0.0,
        bloom_amount: 0.0,
        grain_amount: 0.0,
        film: None,
        ..r.clone()
    }
}

/// Table size for the print stage (≤0.6/255 from exact).
pub const TABLE: usize = 41;

/// A film recipe on a linear base: the film simulation on the whole frame, then the rest of
/// the recipe (tone, colour, finishing, geometry) on the print, as [`crate::render`] does.
/// `auto_ev` is the frame's meter reading ([`auto_exposure_ev`] on the full base). None when
/// the recipe has no film or names an unknown stock.
pub fn render_recipe(lin: &LinearImage, input_id: u64, r: &crate::Recipe, auto_ev: f64, pipe: &mut FilmPipeline) -> Option<crate::Image> {
    let print = print_stage(lin, input_id, r, auto_ev, pipe)?;
    Some(crate::render(&print, &print_recipe(r), None))
}

/// Only the film stage of [`render_recipe`]: the print (sRGB-encoded, the input's size and
/// orientation), before [`print_recipe`] runs on it. `render_recipe` = this, then
/// `crate::render(print, print_recipe(r))`.
pub fn print_stage(lin: &LinearImage, input_id: u64, r: &crate::Recipe, auto_ev: f64, pipe: &mut FilmPipeline) -> Option<crate::Image> {
    let s = settings_for(r, auto_ev)?;
    let out = pipe.render(input_id, &lin.px, lin.w, lin.h, &s, Some(TABLE))?;
    Some(crate::Image { w: lin.w, h: lin.h, px: out })
}

/// The negative stocks, in the order the editor offers them, with display names.
pub const STOCK_NAMES: &[(&str, &str)] = &[
    ("kodak_portra_160", "Portra 160"),
    ("kodak_portra_400", "Portra 400"),
    ("kodak_portra_800", "Portra 800"),
    ("kodak_portra_800_push1", "Portra 800 +1"),
    ("kodak_portra_800_push2", "Portra 800 +2"),
    ("kodak_ektar_100", "Ektar 100"),
    ("kodak_gold_200", "Gold 200"),
    ("kodak_ultramax_400", "UltraMax 400"),
    ("kodak_verita_200d", "Verita 200D"),
    ("fujifilm_c200", "Fuji C200"),
    ("fujifilm_pro_400h", "Fuji Pro 400H"),
    ("fujifilm_xtra_400", "Fuji Xtra 400"),
    ("ilford_hp5_plus", "HP5 Plus 400"),
    ("kodak_tri_x_400", "Tri-X 400"),
    ("kodak_vision3_50d", "Vision3 50D"),
    ("kodak_vision3_250d", "Vision3 250D"),
    ("kodak_vision3_200t", "Vision3 200T"),
    ("kodak_vision3_500t", "Vision3 500T"),
];

/// How grainy each stock is next to Portra 400 (= 1): (strength, crystal size). spektrafilm
/// gives every stock the same grain model; these follow the published granularity (Kodak
/// Print Grain Index, diffuse RMS granularity), approximately: Ektar and Vision3 50D finest,
/// the 400–800 consumer stocks and pushed Portra coarsest.
pub fn stock_grain(stock: &str) -> (f64, f64) {
    match stock {
        "kodak_ektar_100" => (0.72, 0.7),
        "kodak_vision3_50d" => (0.7, 0.68),
        "kodak_portra_160" => (0.85, 0.85),
        "fujifilm_pro_400h" => (0.95, 0.92),
        "kodak_vision3_250d" | "kodak_vision3_200t" => (0.9, 0.9),
        "kodak_gold_200" | "kodak_verita_200d" | "fujifilm_c200" => (1.02, 1.0),
        "kodak_portra_400" => (1.0, 1.0),
        "kodak_ultramax_400" | "fujifilm_xtra_400" => (1.12, 1.12),
        "kodak_vision3_500t" => (1.1, 1.1),
        "kodak_portra_800" => (1.15, 1.18),
        "kodak_portra_800_push1" => (1.22, 1.24),
        "kodak_portra_800_push2" => (1.3, 1.3),
        "ilford_hp5_plus" => (1.15, 1.12),
        "kodak_tri_x_400" => (1.2, 1.08),
        _ => (1.0, 1.0),
    }
}

/// The print papers, with display names.
pub const PAPER_NAMES: &[(&str, &str)] = &[
    ("kodak_portra_endura", "Portra Endura"),
    ("kodak_endura_premier", "Endura Premier"),
    ("kodak_supra_endura", "Supra Endura"),
    ("kodak_ultra_endura", "Ultra Endura"),
    ("kodak_ektacolor_edge", "Ektacolor Edge"),
    ("fujifilm_crystal_archive_typeii", "Crystal Archive II"),
    ("kodak_2383", "Kodak 2383 (cinema)"),
    ("kodak_2393", "Kodak 2393 (cinema)"),
    ("ilford_multigrade_fb", "Multigrade FB (B&W)"),
];

/// The catalogue for clients that don't link this crate (the iOS app, via the server's
/// `/api/film/catalog`): stocks in editor order with kind, default paper and grain, papers.
pub fn catalog_json() -> serde_json::Value {
    let stocks: Vec<serde_json::Value> = STOCK_NAMES
        .iter()
        .map(|(id, label)| {
            let mono = film(id).map(|f| f.monochrome).unwrap_or(false);
            let kind = if mono { "bw" } else if id.contains("vision3") { "cine" } else { "colour" };
            let (g, gs) = stock_grain(id);
            serde_json::json!({"id": id, "label": label, "kind": kind, "paper": default_paper(id),
                               "grain_strength": g, "grain_size": gs})
        })
        .collect();
    let papers: Vec<serde_json::Value> = PAPER_NAMES
        .iter()
        .map(|(id, label)| serde_json::json!({"id": id, "label": label, "bw": id.contains("multigrade")}))
        .collect();
    serde_json::json!({"stocks": stocks, "papers": papers})
}

/// A stock's or paper's display name.
pub fn label(name: &str) -> &str {
    STOCK_NAMES.iter().chain(PAPER_NAMES).find(|(n, _)| *n == name).map(|(_, l)| *l).unwrap_or(name)
}

/// The paper a stock prints on by default.
pub fn default_paper(stock: &str) -> Option<String> {
    film(stock)?.target_print.clone()
}

#[cfg(test)]
mod catalogue_tests {
    #[test]
    fn catalogue_matches_data() {
        assert_eq!(super::STOCK_NAMES.len(), super::data::FILMS.len());
        assert_eq!(super::PAPER_NAMES.len(), super::data::PAPERS.len());
        for (s, _) in super::STOCK_NAMES {
            assert!(super::film(s).is_some(), "{s}");
            assert!(super::default_paper(s).and_then(|p| super::paper(&p)).is_some(), "{s} paper");
        }
        for (p, _) in super::PAPER_NAMES {
            assert!(super::paper(p).is_some(), "{p}");
        }
    }

    #[test]
    fn grain_follows_granularity() {
        let g = |s| {
            let (a, z) = super::stock_grain(s);
            a * z
        };
        assert!(g("kodak_ektar_100") < g("kodak_portra_160"));
        assert!(g("kodak_portra_160") < g("kodak_portra_400"));
        assert!(g("kodak_portra_400") < g("kodak_portra_800"));
        assert!(g("kodak_portra_800") < g("kodak_portra_800_push2"));
    }
}
