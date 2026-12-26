//! The vintage overlays drawn on the finished (sharpened) 8-bit render, as the server's
//! `overlays.apply_all` does: light leak (screen blend), film border (alpha composite), date
//! stamp. Pillow's integer maths where it matters; the text is unhinted (the server uses
//! FreeType hinting), so a stamp can differ by a pixel of anti-aliasing.

use crate::resize::resample8;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use blake2::digest::{Update, VariableOutput};

/// 8-bit RGBA, straight alpha.
#[derive(Clone)]
pub struct Rgba8 {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Rgba8 {
    pub fn from_png(bytes: &[u8]) -> Option<Self> {
        let img = image::load_from_memory(bytes).ok()?.to_rgba8();
        Some(Rgba8 { w: img.width() as usize, h: img.height() as usize, px: img.into_raw() })
    }

    /// Pillow's RGBA resize: premultiply ("RGBa"), Lanczos, un-premultiply.
    pub fn resized(&self, ow: usize, oh: usize) -> Rgba8 {
        if (ow, oh) == (self.w, self.h) {
            return self.clone();
        }
        let mut pm = self.px.clone();
        for p in pm.chunks_exact_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                let t = *c as u32 * a + 128;
                *c = (((t >> 8) + t) >> 8) as u8;
            }
        }
        let mut px = resample8(&pm, self.w, self.h, ow, oh, 4);
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((255 * *c as u32) / a).min(255) as u8;
                }
            }
        }
        Rgba8 { w: ow, h: oh, px }
    }

    /// `turns` quarter turns counter-clockwise (PIL's ROTATE_90 …).
    fn turned(&self, turns: u32) -> Rgba8 {
        let (w, h) = (self.w, self.h);
        let (ow, oh) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        let mut px = vec![0u8; ow * oh * 4];
        for y in 0..oh {
            for x in 0..ow {
                let (sx, sy) = match turns % 4 {
                    1 => (w - 1 - y, x),
                    2 => (w - 1 - x, h - 1 - y),
                    3 => (y, h - 1 - x),
                    _ => (x, y),
                };
                px[(y * ow + x) * 4..][..4].copy_from_slice(&self.px[(sy * w + sx) * 4..][..4]);
            }
        }
        Rgba8 { w: ow, h: oh, px }
    }

    fn flipped(&self, x: bool, y: bool) -> Rgba8 {
        let (w, h) = (self.w, self.h);
        let mut px = vec![0u8; w * h * 4];
        for yy in 0..h {
            let sy = if y { h - 1 - yy } else { yy };
            for xx in 0..w {
                let sx = if x { w - 1 - xx } else { xx };
                px[(yy * w + xx) * 4..][..4].copy_from_slice(&self.px[(sy * w + sx) * 4..][..4]);
            }
        }
        Rgba8 { w, h, px }
    }
}

/// splitmix64, the server's `_SplitMix`.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    fn below(&mut self, n: u32) -> u32 {
        ((self.unit() * n as f64) as u32).min(n - 1)
    }
}

/// A light leak's per-photo variation (the server's `leak_params`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeakParams {
    pub turns: u32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub hue: i32,
    pub scale: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub jitter: f64,
}

pub fn leak_params(photo_id: &str, leak_name: &str) -> LeakParams {
    let mut h = blake2::Blake2bVar::new(8).unwrap();
    h.update(format!("{photo_id}:{leak_name}").as_bytes());
    let mut d = [0u8; 8];
    h.finalize_variable(&mut d).unwrap();
    let mut r = SplitMix(u64::from_le_bytes(d));
    LeakParams {
        turns: r.below(4),
        flip_x: r.unit() < 0.5,
        flip_y: r.unit() < 0.3,
        hue: r.below(41) as i32 - 20,
        scale: r.uniform(1.05, 1.40),
        pan_x: r.unit(),
        pan_y: r.unit(),
        jitter: r.uniform(0.85, 1.15),
    }
}

fn clip8(v: f64) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

/// Pillow's RGB → HSV (8-bit each).
fn rgb2hsv(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let (maxc, minc) = (r.max(g).max(b), r.min(g).min(b));
    if maxc == minc {
        return (0, 0, maxc);
    }
    let cr = (maxc - minc) as f32;
    let s = cr / maxc as f32;
    let rc = (maxc - r) as f32 / cr;
    let gc = (maxc - g) as f32 / cr;
    let bc = (maxc - b) as f32 / cr;
    let h = if r == maxc { bc - gc } else if g == maxc { 2.0 + rc - bc } else { 4.0 + gc - rc } as f64;
    let h = (h / 6.0 + 1.0) % 1.0;
    (clip8((h * 255.0).trunc()), clip8((s as f64 * 255.0).trunc()), maxc)
}

/// Pillow's HSV → RGB.
fn hsv2rgb(h: u8, s: u8, v: u8) -> (u8, u8, u8) {
    if s == 0 {
        return (v, v, v);
    }
    let hf = h as f64 * 6.0 / 255.0;
    let i = hf.floor();
    let f = hf - i;
    let fs = s as f64 / 255.0;
    let vf = v as f64;
    let p = clip8((vf * (1.0 - fs)).round());
    let q = clip8((vf * (1.0 - fs * f)).round());
    let t = clip8((vf * (1.0 - fs * (1.0 - f))).round());
    match (i as i32) % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// Screen-blends the leak onto `base` (RGB8, w×h), varied by `p`.
pub fn light_leak(base: &mut [u8], w: usize, h: usize, leak: &Rgba8, amount: f32, p: &LeakParams) {
    let amount = amount.clamp(0.0, 1.0) as f64;
    if amount <= 0.0 || w == 0 || h == 0 {
        return;
    }
    let mut l = leak.turned(p.turns).flipped(p.flip_x, p.flip_y);
    if p.hue != 0 {
        let shift = ((p.hue as f64 * 255.0 / 360.0) as i32 & 0xff) as u8;
        for px in l.px.chunks_exact_mut(4) {
            let (hh, s, v) = rgb2hsv(px[0], px[1], px[2]);
            let (r, g, b) = hsv2rgb(hh.wrapping_add(shift), s, v);
            px[0] = r;
            px[1] = g;
            px[2] = b;
        }
    }
    let lw = ((w as f64 * p.scale) as usize).max(w + 4);
    let lh = ((h as f64 * p.scale) as usize).max(h + 4);
    let l = l.resized(lw, lh);
    let dx = (p.pan_x * (lw - w) as f64) as usize;
    let dy = (p.pan_y * (lh - h) as f64) as usize;
    let a_scale = (amount * p.jitter).clamp(0.0, 1.0);
    let alpha: Vec<f32> = (0..256).map(|v| ((v as f64 * a_scale) as u32) as f32 / 255.0).collect();
    for y in 0..h {
        for x in 0..w {
            let t = &l.px[((y + dy) * lw + x + dx) * 4..][..4];
            let a = alpha[t[3] as usize];
            let o = &mut base[(y * w + x) * 3..][..3];
            for c in 0..3 {
                let b = o[c] as f32 / 255.0;
                let tc = t[c] as f32 / 255.0;
                let screen = 1.0 - (1.0 - b) * (1.0 - tc);
                o[c] = ((b * (1.0 - a) + screen * a) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Alpha-composites the border (stretched to the photo, as the server does) onto `base`.
pub fn film_border(base: &mut [u8], w: usize, h: usize, border: &Rgba8) {
    let b = border.resized(w, h);
    const P: u32 = 7;
    let div255 = |a: u32| ((a >> 8) + a) >> 8;
    for (o, s) in base.chunks_exact_mut(3).zip(b.px.chunks_exact(4)) {
        let sa = s[3] as u32;
        if sa == 0 {
            continue;
        }
        let blend = 255 * (255 - sa);
        let outa255 = sa * 255 + blend;
        let coef1 = sa * 255 * 255 * (1 << P) / outa255;
        let coef2 = 255 * (1 << P) - coef1;
        for c in 0..3 {
            let t = s[c] as u32 * coef1 + o[c] as u32 * coef2;
            o[c] = (div255(t + (0x80 << P)) >> P) as u8;
        }
    }
}

/// The stamp's text: the custom text, else the capture date (EXIF "YYYY:MM:DD …") as
/// `'YY MM DD`, else `today` (y, m, d).
pub fn stamp_text(custom: Option<&str>, capture_dt: Option<&str>, today: (i32, u32, u32)) -> String {
    if let Some(t) = custom.map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    if let Some(dt) = capture_dt {
        let d: Vec<&str> = dt.split(' ').next().unwrap_or("").split(':').collect();
        if let [y, m, dd] = d[..] {
            if let (Ok(m), Ok(dd)) = (m.parse::<u32>(), dd.parse::<u32>()) {
                if y.len() >= 2 {
                    return format!("'{} {m:02} {dd:02}", &y[y.len() - 2..]);
                }
            }
        }
    }
    format!("'{:02} {:02} {:02}", today.0.rem_euclid(100), today.1, today.2)
}

/// The font of the date stamp.
pub const STAMP_FONT: &[u8] = include_bytes!("../assets/DejaVuSansMono-Bold.ttf");

/// Draws the orange date stamp in the bottom-right corner, with a drop shadow.
pub fn date_stamp(base: &mut [u8], w: usize, h: usize, text: &str, font_data: &[u8]) {
    let Ok(font) = FontRef::try_from_slice(font_data) else { return };
    let size = 14f32.max((w.min(h) as f32 * 0.022).trunc());
    let units = font.units_per_em().unwrap_or(2048.0);
    let scale = PxScale::from(size * font.height_unscaled() / units);
    let sf = font.as_scaled(scale);
    let ascent = sf.ascent().round();
    // lay out on the baseline at y = ascent (Pillow's "la" anchor), measure the ink
    let mut glyphs = Vec::new();
    let mut pen = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            pen += sf.kern(p, id);
        }
        glyphs.push(id.with_scale_and_position(scale, ab_glyph::point(pen, ascent)));
        pen += sf.h_advance(id);
        prev = Some(id);
    }
    let outlined: Vec<_> = glyphs.into_iter().filter_map(|g| font.outline_glyph(g)).collect();
    if outlined.is_empty() {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for g in &outlined {
        let b = g.px_bounds();
        x0 = x0.min(b.min.x);
        y0 = y0.min(b.min.y);
        x1 = x1.max(b.max.x);
        y1 = y1.max(b.max.y);
    }
    // Pillow's textbbox: from the origin (or the ink, if it starts left of it) to the
    // advance (or the ink), ascender line to the ink's bottom
    let pad = (size * 0.6).trunc();
    let (bx0, bx1) = (x0.floor().min(0.0), x1.ceil().max(pen.ceil()));
    let (tw, th) = (bx1 - bx0, y1.ceil() - y0.floor());
    let x = (w as f32 - tw - pad).trunc();
    let y = (h as f32 - th - pad).trunc();
    let mut cov = vec![0f32; w * h];
    let mut draw = |ox: f32, oy: f32, ink: [u8; 4], base: &mut [u8]| {
        cov.iter_mut().for_each(|c| *c = 0.0);
        for g in &outlined {
            let b = g.px_bounds();
            g.draw(|gx, gy, c| {
                let px = (ox + b.min.x).round() as i64 + gx as i64;
                let py = (oy + b.min.y).round() as i64 + gy as i64;
                if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                    let i = py as usize * w + px as usize;
                    cov[i] = (cov[i] + c).min(1.0);
                }
            });
        }
        for (i, c) in cov.iter().enumerate() {
            if *c <= 0.0 {
                continue;
            }
            let a = (*c * 255.0).round() / 255.0 * ink[3] as f32 / 255.0;
            let o = &mut base[i * 3..][..3];
            for k in 0..3 {
                o[k] = (o[k] as f32 + (ink[k] as f32 - o[k] as f32) * a).round().clamp(0.0, 255.0) as u8;
            }
        }
    };
    draw(x + 2.0, y + 2.0, [0, 0, 0, 180], base);
    draw(x, y, [255, 140, 30, 235], base);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_greys_and_primaries() {
        // (truncation loses a little, as in Pillow: pure green comes back as (6, 255, 0))
        for (r, g, b) in [(0, 0, 0), (128, 128, 128), (255, 0, 0), (0, 255, 0), (0, 0, 255)] {
            let (h, s, v) = rgb2hsv(r, g, b);
            let back = hsv2rgb(h, s, v);
            assert!((back.0 as i32 - r as i32).abs() <= 8 && (back.1 as i32 - g as i32).abs() <= 8 && (back.2 as i32 - b as i32).abs() <= 8, "{r},{g},{b} → {back:?}");
        }
    }

    #[test]
    fn stamp_texts() {
        assert_eq!(stamp_text(Some(" hi "), Some("2026:12:15 10:00:00"), (2020, 1, 1)), "hi");
        assert_eq!(stamp_text(None, Some("2026:12:15 10:00:00"), (2020, 1, 1)), "'26 12 15");
        assert_eq!(stamp_text(None, None, (2020, 1, 2)), "'20 01 02");
    }
}
