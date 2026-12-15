//! Lumen's control glass painted by the app itself, where no Lumen draws it (Windows, macOS,
//! other Linux desktops): the same look as Lumen's `control` material, without the bending.
//!
//! Lumen's glass shader (lumen-comp glass.rs `GLASS`, material `CONTROL`) runs here on the CPU
//! over a flat backdrop: the window colour, which is what toolbar controls sit on. Over a flat
//! colour the lens bends nothing, so what is left (tint, milky lift, top sheen, the specular rim
//! lit from the top left, the meniscus, the corner-light border, the pointer glow and the
//! release shimmer) comes out as Lumen draws it. The result is turned into an overlay (colour +
//! alpha) that gives exactly that over the window colour and a sensible glass over anything
//! else (an accent button, a picture scrolling by), then painted as an image under the
//! control's label. Images are cached by size and interaction state (quantised).

use crate::{interact::Frame, theme::pal};
use gpui::{Bounds, Corners, Pixels, RenderImage, Window, WindowId};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// The `CONTROL` material of lumen-comp's glass.rs: (gglass(14, 0.6, 0, 1) with its changes).
struct Control;
impl Control {
    const BEZEL: f32 = 9.0;
    const TINT: f32 = 0.10;
    /// Always dark glass, as Lumen's.
    const DARK: f32 = 1.0;
    const SATURATION: f32 = 1.25;
    const RIM: f32 = 0.45 * 0.25;
    const RIM_TINT: f32 = 1.0;
    const FLAT_INNER: f32 = 1.0;
    const BORDER: f32 = 1.0;
}

/// Lumen's default border colour (its wallpaper's, lifted): 0x8A9AB5.
const BORDER_RGB: [f32; 3] = [0x8a as f32 / 255.0, 0x9a as f32 / 255.0, 0xb5 as f32 / 255.0];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    w: u32,
    h: u32,
    radius: u32,
    /// Hundredths of the scale factor.
    scale: u32,
    bg: u32,
    hover: u8,
    press: u8,
    lx: i32,
    ly: i32,
    shimmer: u8,
}

struct Cached {
    image: Arc<RenderImage>,
    used: Instant,
}

thread_local! {
    static CACHE: RefCell<HashMap<(WindowId, Key), Cached>> = RefCell::new(HashMap::new());
    static LAST_SWEEP: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Paints control glass over `bounds` (logical px) with corner `radius`, lit as `f` says.
/// Call from the paint of an element whose children (the label) paint after it.
pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, radius: f32, f: Frame) {
    let s = window.scale_factor();
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (w, h) = ((bw * s).round() as u32, (bh * s).round() as u32);
    if w < 2 || h < 2 || w > 4096 || h > 4096 {
        return;
    }
    let act = f.hover.max(f.press);
    let q = |v: f32, n: f32| (v.clamp(0.0, 1.0) * n).round() as u8;
    let lit = act > 0.01 || f.shimmer > 0.0;
    let key = Key {
        w,
        h,
        radius: (radius * s).round().max(0.0) as u32,
        scale: (s * 100.0).round() as u32,
        bg: pal().window_bg,
        hover: q(f.hover, 24.0),
        press: q(f.press, 24.0),
        // The light point in steps of 2 device px; it only shows while lit.
        lx: if lit { (f.light.0 * s / 2.0).round() as i32 } else { 0 },
        ly: if lit { (f.light.1 * s / 2.0).round() as i32 } else { 0 },
        shimmer: q(f.shimmer, 40.0),
    };
    let id = Window::window_handle(window).window_id();
    let image = CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let e = c.entry((id, key)).or_insert_with(|| Cached { image: Arc::new(raster(&key)), used: Instant::now() });
        e.used = Instant::now();
        e.image.clone()
    });
    // Painted at the device-pixel size it was drawn at.
    let at = Bounds::new(bounds.origin, gpui::size(gpui::px(w as f32 / s), gpui::px(h as f32 / s)));
    let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
    sweep(window, id);
}

/// Drops images not painted for a while (the in-between states of an animation).
fn sweep(window: &mut Window, id: WindowId) {
    let now = Instant::now();
    if LAST_SWEEP.with(|l| l.get().is_some_and(|t| now - t < Duration::from_millis(500))) {
        return;
    }
    LAST_SWEEP.with(|l| l.set(Some(now)));
    let old: Vec<Arc<RenderImage>> = CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let stale: Vec<(WindowId, Key)> = c
            .iter()
            .filter(|((w, _), e)| *w == id && now - e.used > Duration::from_secs(2))
            .map(|(k, _)| *k)
            .collect();
        stale.into_iter().filter_map(|k| c.remove(&k)).map(|e| e.image).collect()
    });
    for image in old {
        let _ = window.drop_image(image);
    }
}

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// One image: BGRA, straight alpha, `key.w` x `key.h`.
fn raster(key: &Key) -> RenderImage {
    let bg = rgb(key.bg);
    let s = key.scale as f32 / 100.0;
    let shape = Shape::new(key, s);
    let mut buf = image::RgbaImage::new(key.w, key.h);
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let Some((col, cov)) = shape.shade(x as f32 + 0.5, y as f32 + 0.5, bg) else { continue };
        // What Lumen shows over the window colour, and the overlay that gives it.
        let f = [0, 1, 2].map(|i| col[i] * cov + bg[i] * (1.0 - cov));
        let [r, g, b, a] = overlay(f, bg);
        let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        *px = image::Rgba([u(b), u(g), u(r), u(a)]);
    }
    RenderImage::new(vec![image::Frame::new(buf)])
}

/// Colour and alpha that, blended over `bg`, give `f`: the least alpha that can (brightening
/// takes white's way, darkening black's), so over other colours it stays a light touch.
fn overlay(f: [f32; 3], bg: [f32; 3]) -> [f32; 4] {
    let mut a: f32 = 0.0;
    for i in 0..3 {
        let need = if f[i] > bg[i] + 1e-4 {
            if 1.0 - bg[i] < 1e-4 { 1.0 } else { (f[i] - bg[i]) / (1.0 - bg[i]) }
        } else if f[i] < bg[i] - 1e-4 {
            if bg[i] < 1e-4 { 1.0 } else { (bg[i] - f[i]) / bg[i] }
        } else {
            0.0
        };
        a = a.max(need);
    }
    let a = a.clamp(0.0, 1.0);
    if a < 0.5 / 255.0 {
        return [0.0; 4];
    }
    let o = [0, 1, 2].map(|i| ((f[i] - bg[i] * (1.0 - a)) / a).clamp(0.0, 1.0));
    [o[0], o[1], o[2], a]
}

/// The shape and light of one control, in Lumen's logical px.
struct Shape {
    s: f32,
    hs: [f32; 2],
    r: f32,
    hover: f32,
    press: f32,
    lp: [f32; 2],
    shimmer: f32,
}

fn round_box(q: [f32; 2], hs: [f32; 2], r: f32) -> f32 {
    let d = [q[0].abs() - (hs[0] - r), q[1].abs() - (hs[1] - r)];
    let m = [d[0].max(0.0), d[1].max(0.0)];
    (m[0] * m[0] + m[1] * m[1]).sqrt() + d[0].max(d[1]).min(0.0) - r
}

fn norm(v: [f32; 2]) -> [f32; 2] {
    let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn lum(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

/// MacShell's lift of a colour for the border (Lumen's `liftBorder`).
fn lift_border(c: [f32; 3]) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let l = (mx + mn) * 0.5;
    let d = mx - mn;
    let s = if d < 1e-5 { 0.0 } else if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let s2 = if s < 0.06 { s } else { s.clamp(0.28, 0.75) };
    let l2 = (l * 0.5 + 0.5).clamp(0.66, 0.86);
    let hue = if d < 1e-5 { [0.0; 3] } else { [0, 1, 2].map(|i| (c[i] - l) / d.max(1e-5)) };
    let q = if l2 < 0.5 { l2 * (1.0 + s2) } else { l2 + s2 - l2 * s2 };
    let chroma = 2.0 * (q - l2);
    [0, 1, 2].map(|i| (l2 + hue[i] * chroma).clamp(0.0, 1.0))
}

impl Shape {
    fn new(key: &Key, s: f32) -> Shape {
        let hs = [key.w as f32 * 0.5 / s, key.h as f32 * 0.5 / s];
        Shape {
            s,
            hs,
            r: (key.radius as f32 / s).min(hs[0]).min(hs[1]),
            hover: key.hover as f32 / 24.0,
            press: key.press as f32 / 24.0,
            lp: [key.lx as f32 * 2.0 / s, key.ly as f32 * 2.0 / s],
            shimmer: key.shimmer as f32 / 40.0,
        }
    }

    /// The glass colour at device pixel (`x`, `y`) of the image, and how much of the pixel it
    /// covers; None outside.
    fn shade(&self, x: f32, y: f32, bg: [f32; 3]) -> Option<([f32; 3], f32)> {
        let s = self.s;
        let hs = self.hs;
        let p = [x / s, y / s];
        let centre = hs;
        let q = [p[0] - centre[0], p[1] - centre[1]];
        let r = self.r;
        let sd = round_box(q, hs, r);
        let cov = (0.5 - sd * s).clamp(0.0, 1.0);
        if cov <= 0.0 {
            return None;
        }
        let t = (-sd).max(0.0);
        let d2 = [q[0].abs() - (hs[0] - r), q[1].abs() - (hs[1] - r)];
        let sg = [if q[0] >= 0.0 { 1.0 } else { -1.0 }, if q[1] >= 0.0 { 1.0 } else { -1.0 }];
        let m = [d2[0].max(0.0), d2[1].max(0.0)];
        let g = if (m[0] * m[0] + m[1] * m[1]).sqrt() > 1e-4 {
            let n = norm(m);
            [n[0] * sg[0], n[1] * sg[1]]
        } else if d2[0] > d2[1] {
            [sg[0], 0.0]
        } else {
            [0.0, sg[1]]
        };

        let (hov, prs) = (self.hover, self.press);
        let act = hov.max(prs);
        let lp = self.lp;

        let bezel = (hs[1] * 0.72).min(Control::BEZEL);
        let bz = bezel.max(1.0) * 1.45;

        // Over a flat backdrop the lens and its fringes bend nothing.
        let mut col = bg;
        let dark = Control::DARK;

        // Vibrancy, tint, milky lift.
        let l = lum(col);
        col = mix3([l; 3], col, Control::SATURATION);
        let tint_c = mix3([1.0; 3], [0.09, 0.09, 0.10], dark);
        col = mix3(col, tint_c, Control::TINT);
        let lift = 0.055 + (0.020 - 0.055) * dark;
        col = col.map(|c| c + lift);

        // Depth: soft top sheen (the inner shading is off: flat inside).
        let ty = ((q[1] + hs[1]) / (2.0 * hs[1])).clamp(0.0, 1.0);
        let sheen = (1.0 - ty) * (0.040 + (0.030 - 0.040) * dark);
        col = col.map(|c| c + sheen);
        let inner_k = 1.0 - Control::FLAT_INNER.clamp(0.0, 1.0);
        if inner_k > 0.0 {
            let k1 = 1.0 - 0.12 * (-t / 6.0).exp() * g[1].clamp(0.0, 1.0) * inner_k;
            let k2 = 1.0 - 0.10 * (-t / (bz * 0.45)).exp() * inner_k;
            col = col.map(|c| c * k1 * k2);
        }

        let rim_col = mix3([0.96, 0.98, 1.0], col.map(|c| (c * 1.5 + 0.12).clamp(0.0, 1.0)), Control::RIM_TINT);

        // Specular rim from the top left, turning toward the pointer on the glass.
        let mut light = norm([-0.55, -0.83]);
        let to_p = [lp[0] - centre[0], lp[1] - centre[1]];
        if act > 0.0 && dot(to_p, to_p) > 1e-3 {
            let tp = norm(to_p);
            light = norm(mix2(light, tp, 0.6 * act));
        }
        let facing = dot(g, light);
        let spec = facing.max(0.0).powf(1.6) + 0.55 * (-facing).max(0.0).powf(2.2);
        let hair = (-t / 1.1).exp();
        let wide = (-t / 5.0).exp();
        let edge_hi = (hair * (0.18 + 0.78 * spec) + wide * 0.10 * (0.30 + spec)) * Control::RIM * (0.85 + 0.15 * dark);
        col = [0, 1, 2].map(|i| col[i] + edge_hi * rim_col[i]);

        // Release shimmer round the rim.
        let sh = self.shimmer;
        if sh > 0.0 {
            let tp = [to_p[0] / hs[0], to_p[1] / hs[1]];
            let d0 = if dot(tp, tp) > 1e-4 { norm(tp) } else { light };
            let qn = norm([q[0] / hs[0] + 1e-5, q[1] / hs[1] + 1e-5]);
            let ang = dot(qn, d0).clamp(-1.0, 1.0).acos();
            let bd = (ang - sh * std::f32::consts::PI) / 0.26;
            let band = (-bd * bd).exp() * (1.0 - sh).powf(1.1) * (-t / 1.6).exp();
            let c = mix3([1.0; 3], rim_col, 0.35);
            col = [0, 1, 2].map(|i| col[i] + band * 0.75 * c[i]);
        }

        // Meniscus.
        let mx = (t - bz * 0.5) / (bz * 0.2 + 1.0);
        let men = (-mx * mx).exp() * 0.07 * (0.35 + spec) * Control::RIM;
        col = [0, 1, 2].map(|i| col[i] + men * rim_col[i]);

        // The pointer's glow.
        if act > 0.0 {
            let rr = (0.6 + 0.6 * prs) * 2.0 * hs[0].min(hs[1]);
            let dv = [p[0] - lp[0], p[1] - lp[1]];
            let glow = ((-dot(dv, dv) / (rr * rr)).exp() * (0.05 * hov + 0.16 * prs)).min(0.12);
            let c = mix3([1.0; 3], rim_col, 0.3);
            col = [0, 1, 2].map(|i| col[i] + glow * c[i]);
        }
        col = col.map(|c| c.clamp(0.0, 1.0));

        // The corner-light border: what is around the glass (here the window colour), lifted.
        if Control::BORDER > 0.0 {
            let lw = 0.8;
            let dl = (sd + lw * 0.5).abs();
            let line = (lw * 0.5 + 0.5 / s - dl).clamp(0.0, 1.0 / s) * s;
            let dd = (hs[0] + hs[1]) * 0.5;
            let sp = ((dot(q, [-1.0, 1.0]) + 2.0 * dd) / (4.0 * dd)).clamp(0.0, 1.0);
            let e = sp.min(1.0 - sp);
            let fade = if e < 0.12 { e / 0.12 * 0.25 } else if e < 0.32 { 0.25 + 0.75 * (e - 0.12) / 0.2 } else { 1.0 };
            let k = (line * fade * (0.72 * Control::BORDER).min(1.0)).clamp(0.0, 1.0);
            if k > 0.0 {
                let base = mix3(BORDER_RGB, lift_border(bg), 0.92);
                let lift = 0.55 + (0.42 - 0.55) * dark;
                let bc = base.map(|b| b + (1.0 - b) * lift);
                col = mix3(col, bc, k);
            }
        }
        Some((col, cov))
    }
}

fn mix2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_gives_the_colour_over_the_backdrop() {
        let bg = [0.12, 0.12, 0.12];
        for f in [[0.2, 0.25, 0.3], [0.05, 0.1, 0.12], [0.12, 0.12, 0.12], [0.9, 0.9, 1.0]] {
            let [r, g, b, a] = overlay(f, bg);
            for (i, o) in [r, g, b].into_iter().enumerate() {
                let got = o * a + bg[i] * (1.0 - a);
                assert!((got - f[i]).abs() < 1e-4, "{f:?} -> {got} at {i}");
            }
        }
    }

    #[test]
    fn a_capsule_has_a_rim_and_a_clear_middle() {
        let key = Key { w: 120, h: 48, radius: 24, scale: 150, bg: 0x1e1e1e, hover: 0, press: 0, lx: 0, ly: 0, shimmer: 0 };
        let img = raster(&key);
        let bytes = img.as_bytes(0).unwrap();
        let at = |x: usize, y: usize| bytes[(y * 120 + x) * 4 + 3];
        // corners outside the shape stay empty, the middle is a light touch, the top rim more
        assert_eq!(at(0, 0), 0);
        assert!(at(60, 24) < 40, "middle alpha {}", at(60, 24));
        assert!(at(60, 1) > at(60, 24), "rim {} middle {}", at(60, 1), at(60, 24));
    }
}

#[cfg(test)]
mod sheet {
    use super::*;

    /// `LUMEN_UI_GLASS_SHEET=out.png cargo test -p lumen-ui sheet`: rest, hover, press, shimmer
    /// over the dark and light window colours, 2x.
    #[test]
    fn sheet() {
        let Some(out) = std::env::var_os("LUMEN_UI_GLASS_SHEET") else { return };
        let (w, h) = (240u32, 64u32);
        let states = [(0, 0, 0), (24, 0, 0), (24, 24, 0), (0, 0, 16)];
        let bgs = [0x1e1e1e, 0xffffff];
        let mut sheet = image::RgbaImage::new(w * 4 + 50, h * 2 + 30);
        for (row, bg) in bgs.iter().enumerate() {
            let b = rgb(*bg);
            for (col, (hover, press, shimmer)) in states.iter().enumerate() {
                let key = Key { w, h, radius: 32, scale: 200, bg: *bg, hover: *hover, press: *press, lx: 40, ly: 20, shimmer: *shimmer };
                let img = raster(&key);
                let bytes = img.as_bytes(0).unwrap();
                let (ox, oy) = (10 + col as u32 * (w + 10), 10 + row as u32 * (h + 10));
                for y in 0..h + 10 {
                    for x in 0..w + 10 {
                        sheet.put_pixel(ox + x - 5, oy + y - 5, image::Rgba([(b[0] * 255.0) as u8, (b[1] * 255.0) as u8, (b[2] * 255.0) as u8, 255]));
                    }
                }
                for y in 0..h {
                    for x in 0..w {
                        let i = ((y * w + x) * 4) as usize;
                        let a = bytes[i + 3] as f32 / 255.0;
                        let o = [bytes[i + 2], bytes[i + 1], bytes[i]].map(|v| v as f32 / 255.0);
                        let c = [0, 1, 2].map(|k| ((o[k] * a + b[k] * (1.0 - a)) * 255.0).round() as u8);
                        sheet.put_pixel(ox + x, oy + y, image::Rgba([c[0], c[1], c[2], 255]));
                    }
                }
            }
        }
        sheet.save(out).unwrap();
    }
}
