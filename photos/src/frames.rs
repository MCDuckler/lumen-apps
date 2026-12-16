//! Print frames around photos in the grid and the viewer (a viewing mode, not an edit):
//!
//! - **Gallery**: the published galleries' look. A white paper mat of even width, a thin
//!   black rule between photo and mat.
//! - **Darkroom**: a darkroom print from a filed-out negative carrier. The film's clear rebate
//!   prints as a black border of uneven width with a rough outer edge, a slightly soft inner
//!   edge with rounded frame corners, and file nicks; every photo gets its own (seeded by its
//!   id), on warm fibre-paper white.

use crate::layout::Rect;
use gpui::{div, img, prelude::*, px, rgb, AnyElement, ObjectFit, RenderImage};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Frame {
    #[default]
    Off,
    Gallery,
    Darkroom,
}

impl Frame {
    pub fn next(self) -> Frame {
        match self {
            Frame::Off => Frame::Gallery,
            Frame::Gallery => Frame::Darkroom,
            Frame::Darkroom => Frame::Off,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Frame::Off => "off",
            Frame::Gallery => "gallery",
            Frame::Darkroom => "darkroom",
        }
    }
    pub fn parse(s: &str) -> Frame {
        match s {
            "gallery" => Frame::Gallery,
            "darkroom" => Frame::Darkroom,
            _ => Frame::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Frame::Off => "No Frame",
            Frame::Gallery => "Gallery Frame",
            Frame::Darkroom => "Darkroom Print",
        }
    }
    pub fn paper(self) -> u32 {
        match self {
            Frame::Darkroom => 0xf4f2ec,
            _ => 0xffffff,
        }
    }
    /// The black border reaches this far past the photo's edge (fraction of its long side).
    const BAND: f32 = 0.02;

    /// Mat width around a grid tile's photo (`w`×`h` = the tile).
    pub fn tile_mat(self, w: f32, h: f32) -> f32 {
        let m = (0.06 * w.min(h)).clamp(4.0, 18.0);
        match self {
            Frame::Off => 0.0,
            Frame::Gallery => m,
            Frame::Darkroom => m + Self::BAND * w.max(h) * 0.9,
        }
    }
    /// Mat width around the viewer's photo (`area` = the stage).
    pub fn viewer_mat(self, area: Rect) -> f32 {
        let s = area.w.min(area.h);
        match self {
            Frame::Off => 0.0,
            Frame::Gallery => (0.03 * s).clamp(12.0, 34.0),
            Frame::Darkroom => (0.07 * s).clamp(26.0, 80.0),
        }
    }
    fn rule(mat: f32) -> f32 {
        (mat * 0.22).clamp(1.0, 4.0)
    }
}

/// Darkroom borders made so far: (photo, pixel size) → image, and when last drawn.
#[derive(Default)]
pub struct Cache {
    map: HashMap<(String, u32, u32), (Arc<RenderImage>, u64)>,
    frame: u64,
}

impl Cache {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }
    /// Images not drawn for a while (the caller drops them from the GPU atlas).
    pub fn evict(&mut self) -> Vec<Arc<RenderImage>> {
        if self.map.len() < 600 {
            return Vec::new();
        }
        let now = self.frame;
        let old: Vec<_> = self.map.iter().filter(|(_, (_, f))| now.saturating_sub(*f) > 120).map(|(k, _)| k.clone()).collect();
        old.into_iter().filter_map(|k| self.map.remove(&k)).map(|(i, _)| i).collect()
    }
    fn border(&mut self, id: &str, w: u32, h: u32) -> Arc<RenderImage> {
        let frame = self.frame;
        let e = self.map.entry((id.to_string(), w, h)).or_insert_with(|| (darkroom_border(seed(id), w, h), frame));
        e.1 = frame;
        e.0.clone()
    }
}

/// What to draw for a framed photo whose image sits at `r` with mat `mat`: (behind the photo,
/// above it). `scale` = device pixels per logical pixel.
pub fn layers(f: Frame, cache: &mut Cache, id: &str, r: Rect, mat: f32, scale: f32) -> (Vec<AnyElement>, Vec<AnyElement>) {
    let mut behind = Vec::new();
    let mut above = Vec::new();
    if f == Frame::Off || r.w < 2.0 || r.h < 2.0 {
        return (behind, above);
    }
    // darkroom: the easel never centres the print exactly
    let (dx, dy) = if f == Frame::Darkroom {
        let mut rng = Rng(seed(id) ^ 0x5eed);
        (rng.range(-0.18, 0.18) * mat, rng.range(-0.18, 0.18) * mat)
    } else {
        (0.0, 0.0)
    };
    behind.push(abs(Rect { x: r.x - mat + dx, y: r.y - mat + dy, w: r.w + 2.0 * mat, h: r.h + 2.0 * mat }).bg(rgb(f.paper())).into_any_element());
    match f {
        Frame::Gallery => {
            let t = Frame::rule(mat);
            behind.push(abs(Rect { x: r.x - t, y: r.y - t, w: r.w + 2.0 * t, h: r.h + 2.0 * t }).bg(rgb(0x101010)).into_any_element());
        }
        Frame::Darkroom => {
            // overlay = photo + margin; drawn a bucketed size so zooming reuses it
            let long = r.w.max(r.h) * scale;
            let bucket = [192.0f32, 384.0, 768.0, 1280.0, 2048.0].into_iter().find(|b| *b >= long * 0.9).unwrap_or(2048.0);
            let k = bucket / long.max(1.0);
            let (pw, ph) = (((r.w * scale * k).round() as u32).max(8), ((r.h * scale * k).round() as u32).max(8));
            let img_border = cache.border(id, pw, ph);
            let m = Frame::BAND * r.w.max(r.h);
            above.push(
                abs(Rect { x: r.x - m, y: r.y - m, w: r.w + 2.0 * m, h: r.h + 2.0 * m })
                    .child(img(img_border).size_full().object_fit(ObjectFit::Fill))
                    .into_any_element(),
            );
        }
        Frame::Off => {}
    }
    (behind, above)
}

fn abs(r: Rect) -> gpui::Div {
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h))
}

// ---------------------------------------------------------------------- the darkroom border

fn seed(id: &str) -> u64 {
    // FNV-1a: stable across runs and builds
    id.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

/// A smooth random curve along an edge: value noise, two octaves, in [-1, 1].
struct Wave {
    coarse: Vec<f32>,
    fine: Vec<f32>,
}
impl Wave {
    fn new(rng: &mut Rng) -> Wave {
        Wave { coarse: (0..24).map(|_| rng.range(-1.0, 1.0)).collect(), fine: (0..160).map(|_| rng.range(-1.0, 1.0)).collect() }
    }
    fn at(&self, t: f32) -> f32 {
        fn sample(v: &[f32], t: f32) -> f32 {
            let x = t.clamp(0.0, 1.0) * (v.len() - 1) as f32;
            let i = (x as usize).min(v.len() - 2);
            let f = x - i as f32;
            let s = f * f * (3.0 - 2.0 * f);
            v[i] * (1.0 - s) + v[i + 1] * s
        }
        0.8 * sample(&self.coarse, t) + 0.2 * sample(&self.fine, t)
    }
}

/// One side of the border, in fractions of the photo's long side.
struct Side {
    /// How far the black eats into the photo, and reaches past its edge.
    inner: f32,
    outer: f32,
    /// Across the side (the carrier sat a little crooked).
    inner_tilt: f32,
    outer_tilt: f32,
    inner_wave: (Wave, f32),
    outer_wave: (Wave, f32),
    /// File nicks on the outer edge: (where along the side, width, depth).
    nicks: Vec<(f32, f32, f32)>,
}
impl Side {
    fn new(rng: &mut Rng, wide: bool) -> Side {
        let outer = if wide { rng.range(0.009, 0.015) } else { rng.range(0.004, 0.009) };
        let n = (rng.next() * 3.0) as usize;
        Side {
            inner: rng.range(0.001, 0.0035),
            outer,
            inner_tilt: rng.range(-0.0012, 0.0012),
            outer_tilt: rng.range(-0.003, 0.003),
            inner_wave: (Wave::new(rng), rng.range(0.0002, 0.0007)),
            outer_wave: (Wave::new(rng), rng.range(0.0006, 0.0018)),
            nicks: (0..n).map(|_| (rng.range(0.08, 0.92), rng.range(0.004, 0.015), rng.range(0.001, 0.004))).collect(),
        }
    }
    /// (inner, outer) at `t` along the side (0..1), fractions of the long side.
    fn at(&self, t: f32) -> (f32, f32) {
        let c = t - 0.5;
        let i = self.inner + self.inner_tilt * c + self.inner_wave.1 * self.inner_wave.0.at(t);
        let mut o = self.outer + self.outer_tilt * c + self.outer_wave.1 * self.outer_wave.0.at(t);
        for (p, w, d) in &self.nicks {
            let z = (t - p) / w;
            o += d * (-z * z).exp();
        }
        (i.max(0.0005), o.clamp(0.003, Frame::BAND - 0.002))
    }
}

/// The border for a photo of `w`×`h` px: an RGBA image of the photo plus `BAND` × long side
/// on every side, black where the border is.
pub fn darkroom_border(seed: u64, w: u32, h: u32) -> Arc<RenderImage> {
    let mut rng = Rng(seed);
    let wide = (rng.next() * 4.0) as usize; // one side usually comes out wider
    let sides: Vec<Side> = (0..4).map(|i| Side::new(&mut rng, i == wide)).collect();
    let long = w.max(h) as f32;
    let m = (Frame::BAND * long).round() as i32;
    let (ow, oh) = (w as i32 + 2 * m, h as i32 + 2 * m);
    let r_out = 0.006 * long;
    let r_in = 0.004 * long;
    let soft_in = (0.0009 * long).max(0.6);
    // per row/column edge positions (in px from the photo's edge, + = inward)
    let along = |s: usize, n: i32| -> Vec<(f32, f32)> {
        (0..n).map(|k| {
            let (i, o) = sides[s].at((k as f32 + 0.5) / n as f32);
            (i * long, -o * long)
        })
        .collect()
    };
    let (top, bottom) = (along(0, w as i32), along(2, w as i32));
    let (left, right) = (along(3, h as i32), along(1, h as i32));
    let edge = |v: &Vec<(f32, f32)>, k: i32| v[k.clamp(0, v.len() as i32 - 1) as usize];
    let reach = (Frame::BAND * long).ceil() as i32 + (0.012 * long).ceil() as i32 + 2;
    let mut px = vec![0u8; (ow * oh * 4) as usize];
    for y in 0..oh {
        let py = (y - m) as f32 + 0.5;
        let near_y = y < m + reach || y >= oh - m - reach;
        for x in 0..ow {
            if !near_y && x >= m + reach && x < ow - m - reach {
                continue;
            }
            let pxf = (x - m) as f32 + 0.5;
            let (xi, yi) = (x - m, y - m);
            // distance from each photo edge, inward positive
            let d = [py, w as f32 - pxf, h as f32 - py, pxf];
            let e = [edge(&top, xi), edge(&right, yi), edge(&bottom, xi), edge(&left, yi)];
            // outer shape (rounded corners): distance inside it
            let a: Vec<f32> = (0..4).map(|s| d[s] - e[s].1).collect();
            let so = rounded(&a, r_out);
            let b: Vec<f32> = (0..4).map(|s| d[s] - e[s].0).collect();
            let si = rounded(&b, r_in);
            let alpha = smooth(-0.7, 0.7, so) * (1.0 - smooth(-soft_in, soft_in, si));
            if alpha <= 0.002 {
                continue;
            }
            let o = ((y * ow + x) * 4) as usize;
            // BGRA, near black with a trace of warmth
            px[o] = 9;
            px[o + 1] = 10;
            px[o + 2] = 12;
            px[o + 3] = (alpha * 255.0) as u8;
        }
    }
    // premultiplied is not expected: GPUI takes straight BGRA
    let buf = image::RgbaImage::from_raw(ow as u32, oh as u32, px).expect("border buffer");
    Arc::new(RenderImage::new([image::Frame::new(buf)]))
}

/// Signed distance inside a rounded rectangle given distances to its four sides.
fn rounded(a: &[f32], r: f32) -> f32 {
    let mut best = a.iter().cloned().fold(f32::INFINITY, f32::min);
    // corners: top-right (0,1), bottom-right (1,2), bottom-left (2,3), top-left (3,0)
    for (i, j) in [(0, 1), (1, 2), (2, 3), (3, 0)] {
        if a[i] < r && a[j] < r {
            let (u, v) = (r - a[i], r - a[j]);
            best = best.min(r - (u * u + v * v).sqrt());
        }
    }
    best
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn border_differs_per_photo_and_frames_the_photo() {
        let a = darkroom_border(seed("a"), 300, 200);
        let b = darkroom_border(seed("b"), 300, 200);
        let (pa, pb) = (a.as_bytes(0).unwrap(), b.as_bytes(0).unwrap());
        assert_ne!(pa, pb);
        let s = a.size(0);
        let (w, h) = (s.width.0 as usize, s.height.0 as usize);
        let alpha = |x: usize, y: usize| pa[(y * w + x) * 4 + 3];
        // centre clear, the photo's edge black, the far margin clear
        assert_eq!(alpha(w / 2, h / 2), 0);
        let m = (Frame::BAND * 300.0).round() as usize;
        assert!(alpha(w / 2, m - 1) > 200, "edge {}", alpha(w / 2, m - 1));
        assert_eq!(alpha(w / 2, 0), 0);
    }
    #[test]
    fn modes_round_trip() {
        for f in [Frame::Off, Frame::Gallery, Frame::Darkroom] {
            assert_eq!(Frame::parse(f.key()), f);
        }
    }
}
