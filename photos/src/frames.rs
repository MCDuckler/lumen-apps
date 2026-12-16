//! Print frames around photos in the grid and the viewer (a viewing mode, not an edit):
//!
//! - **Gallery**: the published galleries' look. A white paper mat of even width, a thin
//!   black rule between photo and mat.
//! - **Darkroom**: a darkroom print from a filed-out negative carrier, on warm fibre-paper
//!   white. The film's frame edge is nearly straight; around it the clear rebate prints black,
//!   widest on the long side that carries the edge print (stock name, frame numbers, arrows,
//!   pale on the print); the carrier's filed opening gives the outer edge its straight file
//!   strokes, chips and slips; dust on the negative leaves white specks. Every photo gets its
//!   own (seeded by its id), and the edge print names its film stock.

use crate::layout::Rect;
use gpui::{div, img, prelude::*, px, rgb, AnyElement, ObjectFit, RenderImage};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};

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
    const BAND: f32 = 0.048;

    /// Mat width around a grid tile's photo (`w`×`h` = the tile).
    pub fn tile_mat(self, w: f32, h: f32) -> f32 {
        let m = (0.06 * w.min(h)).clamp(4.0, 18.0);
        match self {
            Frame::Off => 0.0,
            Frame::Gallery => m,
            Frame::Darkroom => m * 0.7 + Self::BAND * w.max(h),
        }
    }
    /// Mat width around the viewer's photo (`area` = the stage).
    pub fn viewer_mat(self, area: Rect) -> f32 {
        let s = area.w.min(area.h);
        match self {
            Frame::Off => 0.0,
            Frame::Gallery => (0.03 * s).clamp(12.0, 34.0),
            Frame::Darkroom => (0.1 * s).clamp(34.0, 120.0),
        }
    }
    fn rule(mat: f32) -> f32 {
        (mat * 0.22).clamp(1.0, 4.0)
    }
}

/// Darkroom borders made so far: (photo, edge print, size bucket) → image, its pixel size, and
/// when last drawn. They are made on worker threads: until one is ready the photo shows the
/// nearest size already made (stretched), or no border.
pub struct Cache {
    map: HashMap<(String, String, u32), (Arc<RenderImage>, (u32, u32), u64)>,
    frame: u64,
    jobs: Arc<(Mutex<Vec<Job>>, Condvar)>,
    done: Arc<Mutex<Vec<(Key, Arc<RenderImage>, (u32, u32))>>>,
    pending: HashSet<Key>,
    workers: usize,
}

type Key = (String, String, u32);

struct Job {
    key: Key,
    seed: u64,
    w: u32,
    h: u32,
}

const WORKERS: usize = 2;

impl Default for Cache {
    fn default() -> Self {
        Cache { map: HashMap::new(), frame: 0, jobs: Default::default(), done: Default::default(), pending: HashSet::new(), workers: 0 }
    }
}

impl Cache {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let done = std::mem::take(&mut *self.done.lock().unwrap());
        for (k, img, size) in done {
            self.pending.remove(&k);
            self.map.insert(k, (img, size, self.frame));
        }
    }
    /// Borders still being made (the caller keeps frames coming until they arrive).
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    /// Images not drawn for a while (the caller drops them from the GPU atlas).
    pub fn evict(&mut self) -> Vec<Arc<RenderImage>> {
        if self.map.len() < 600 {
            return Vec::new();
        }
        let now = self.frame;
        let old: Vec<_> = self.map.iter().filter(|(_, (_, _, f))| now.saturating_sub(*f) > 120).map(|(k, _)| k.clone()).collect();
        old.into_iter().filter_map(|k| self.map.remove(&k)).map(|(i, _, _)| i).collect()
    }
    /// The border for `id` at about `w`×`h` px (size bucket `bucket`), or the closest one made.
    fn border(&mut self, id: &str, brand: &str, bucket: u32, w: u32, h: u32) -> Option<Arc<RenderImage>> {
        let frame = self.frame;
        let key: Key = (id.to_string(), brand.to_string(), bucket);
        let aspect = w as f32 / h.max(1) as f32;
        let fits = |size: (u32, u32)| ((size.0 as f32 / size.1.max(1) as f32) / aspect - 1.0).abs() < 0.02;
        if let Some(e) = self.map.get_mut(&key) {
            if fits(e.1) {
                e.2 = frame;
                return Some(e.0.clone());
            }
        }
        if !self.pending.contains(&key) {
            self.pending.insert(key.clone());
            self.spawn_workers();
            let (q, cv) = &*self.jobs;
            q.lock().unwrap().push(Job { key, seed: seed(id), w, h });
            cv.notify_one();
        }
        // meanwhile: the nearest bucket of this photo's border
        self.map
            .iter_mut()
            .filter(|((i, b, _), e)| i == id && b == brand && fits(e.1))
            .min_by_key(|((_, _, k), _)| k.abs_diff(bucket))
            .map(|(_, e)| {
                e.2 = frame;
                e.0.clone()
            })
    }
    fn spawn_workers(&mut self) {
        while self.workers < WORKERS {
            self.workers += 1;
            let (jobs, done) = (self.jobs.clone(), self.done.clone());
            std::thread::Builder::new()
                .name("darkroom-borders".into())
                .spawn(move || loop {
                    let job = {
                        let (q, cv) = &*jobs;
                        let mut q = q.lock().unwrap();
                        while q.is_empty() {
                            q = cv.wait(q).unwrap();
                        }
                        // the newest request first: what is on screen now
                        q.pop().unwrap()
                    };
                    let img = darkroom_border(job.seed, job.w, job.h, &job.key.1);
                    done.lock().unwrap().push((job.key, img, (job.w, job.h)));
                })
                .ok();
        }
    }
}

/// What to draw for a framed photo whose image sits at `r` with mat `mat`: (behind the photo,
/// above it). `scale` = device pixels per logical pixel.
pub fn layers(f: Frame, cache: &mut Cache, id: &str, stock: Option<&str>, r: Rect, mat: f32, scale: f32) -> (Vec<AnyElement>, Vec<AnyElement>) {
    let mut behind = Vec::new();
    let mut above = Vec::new();
    if f == Frame::Off || r.w < 2.0 || r.h < 2.0 {
        return (behind, above);
    }
    // darkroom: the easel never centres the print exactly
    let (dx, dy) = if f == Frame::Darkroom {
        // a shift the black band still clears
        let room = (mat - Frame::BAND * r.w.max(r.h)).max(0.0);
        let mut rng = Rng(seed(id) ^ 0x5eed);
        (rng.range(-0.45, 0.45) * room, rng.range(-0.45, 0.45) * room)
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
            if let Some(img_border) = cache.border(id, &edge_brand(stock), bucket as u32, pw, ph) {
                let m = Frame::BAND * r.w.max(r.h);
                above.push(
                    abs(Rect { x: r.x - m, y: r.y - m, w: r.w + 2.0 * m, h: r.h + 2.0 * m })
                        .child(img(img_border).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                );
            }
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

/// A smooth random curve along an edge: value noise in [-1, 1] with `n` knots.
struct Wave(Vec<f32>);
impl Wave {
    fn new(rng: &mut Rng, n: usize) -> Wave {
        Wave((0..n).map(|_| rng.range(-1.0, 1.0)).collect())
    }
    fn at(&self, t: f32) -> f32 {
        let v = &self.0;
        let x = t.clamp(0.0, 1.0) * (v.len() - 1) as f32;
        let i = (x as usize).min(v.len() - 2);
        let f = x - i as f32;
        let s = f * f * (3.0 - 2.0 * f);
        v[i] * (1.0 - s) + v[i + 1] * s
    }
}

/// One side of the border, in fractions of the photo's long side.
struct Side {
    /// The film's frame edge (the camera gate): nearly straight, a hair inside the photo.
    inner: f32,
    inner_tilt: f32,
    inner_wave: Wave,
    /// The filed carrier edge: straight file strokes (a polyline), chips, nicks.
    strokes: Vec<(f32, f32)>,
    chips: Wave,
    chip_amp: f32,
    nicks: Vec<(f32, f32, f32)>,
}
impl Side {
    /// `reach`: how far past the photo the black goes on average.
    fn new(rng: &mut Rng, reach: f32) -> Side {
        // 2-5 file strokes, each a straight run at its own small angle
        let n = 2 + (rng.next() * 4.0) as usize;
        let mut cuts: Vec<f32> = (0..n - 1).map(|_| rng.range(0.1, 0.9)).collect();
        cuts.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut strokes = vec![(0.0, reach + rng.range(-0.3, 0.3) * reach * 0.35)];
        for c in cuts {
            strokes.push((c, reach + rng.range(-1.0, 1.0) * reach * 0.22));
        }
        strokes.push((1.0, reach + rng.range(-0.3, 0.3) * reach * 0.35));
        let k = (rng.next() * 3.2) as usize;
        Side {
            inner: rng.range(0.0004, 0.0016),
            inner_tilt: rng.range(-0.0007, 0.0007),
            inner_wave: Wave::new(rng, 6),
            strokes,
            chips: Wave::new(rng, 220),
            chip_amp: rng.range(0.0003, 0.0008),
            // narrow sides only slip outward (a nick there would close the black up)
            nicks: (0..k).map(|_| (rng.range(0.05, 0.95), rng.range(0.002, 0.008), rng.range(if reach > 0.014 { -0.004 } else { 0.0 }, 0.003))).collect(),
        }
    }
    /// (inner, outer) at `t` along the side (0..1), fractions of the long side.
    fn at(&self, t: f32) -> (f32, f32) {
        let i = self.inner + self.inner_tilt * (t - 0.5) + 0.00012 * self.inner_wave.at(t);
        let k = self.strokes.windows(2).position(|w| t <= w[1].0).unwrap_or(self.strokes.len() - 2);
        let (a, b) = (self.strokes[k], self.strokes[k + 1]);
        let f = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
        let mut o = a.1 + (b.1 - a.1) * f + self.chip_amp * self.chips.at(t);
        for (p, w, d) in &self.nicks {
            let z = (t - p) / w;
            o += d * (-z * z * z * z).exp(); // flat-bottomed: a file slip, not a bump
        }
        (i.max(0.0002), o.clamp(0.0055, Frame::BAND - 0.005))
    }
}

/// What the film's edge says: "KODAK PORTRA 160" for a stock, a plain safety-film marking
/// for a photo without a film simulation.
pub fn edge_brand(stock: Option<&str>) -> String {
    let Some(s) = stock else { return "SAFETY FILM".into() };
    let l = p3k_render::film::label(s).to_uppercase();
    if s.starts_with("fujifilm_") {
        format!("FUJIFILM {}", l.trim_start_matches("FUJI ").trim())
    } else if s.starts_with("ilford_") {
        format!("ILFORD {}", l.replace(" 400", ""))
    } else if s.starts_with("kodak_") {
        format!("KODAK {}", l.replace('+', " +"))
    } else {
        l
    }
}

// 5×7 edge-print glyphs ('>' = the frame arrow ▸).
const GLYPHS: &[(char, [u8; 7])] = &[
    ('0', [14, 17, 19, 21, 25, 17, 14]), ('1', [4, 12, 4, 4, 4, 4, 14]), ('2', [14, 17, 1, 2, 4, 8, 31]),
    ('3', [31, 2, 4, 2, 1, 17, 14]), ('4', [2, 6, 10, 18, 31, 2, 2]), ('5', [31, 16, 30, 1, 1, 17, 14]),
    ('6', [6, 8, 16, 30, 17, 17, 14]), ('7', [31, 1, 2, 4, 8, 8, 8]), ('8', [14, 17, 17, 14, 17, 17, 14]),
    ('9', [14, 17, 17, 15, 1, 2, 12]), ('A', [14, 17, 17, 31, 17, 17, 17]), ('B', [30, 17, 17, 30, 17, 17, 30]),
    ('C', [14, 17, 16, 16, 16, 17, 14]), ('D', [28, 18, 17, 17, 17, 18, 28]), ('E', [31, 16, 16, 30, 16, 16, 31]),
    ('F', [31, 16, 16, 30, 16, 16, 16]), ('G', [14, 17, 16, 23, 17, 17, 15]), ('H', [17, 17, 17, 31, 17, 17, 17]),
    ('I', [14, 4, 4, 4, 4, 4, 14]), ('J', [7, 2, 2, 2, 2, 18, 12]), ('K', [17, 18, 20, 24, 20, 18, 17]),
    ('L', [16, 16, 16, 16, 16, 16, 31]), ('M', [17, 27, 21, 21, 17, 17, 17]), ('N', [17, 17, 25, 21, 19, 17, 17]),
    ('O', [14, 17, 17, 17, 17, 17, 14]), ('P', [30, 17, 17, 30, 16, 16, 16]), ('Q', [14, 17, 17, 17, 21, 18, 13]),
    ('R', [30, 17, 17, 30, 20, 18, 17]), ('S', [15, 16, 16, 14, 1, 1, 30]), ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('U', [17, 17, 17, 17, 17, 17, 14]), ('V', [17, 17, 17, 17, 17, 10, 4]), ('W', [17, 17, 17, 21, 21, 21, 10]),
    ('X', [17, 17, 10, 4, 10, 17, 17]), ('Y', [17, 17, 10, 4, 4, 4, 4]), ('Z', [31, 1, 2, 4, 8, 16, 31]),
    ('>', [16, 24, 28, 30, 28, 24, 16]), ('+', [0, 4, 4, 31, 4, 4, 0]), ('-', [0, 0, 0, 31, 0, 0, 0]),
];

fn glyph_on(c: char, gx: i32, gy: i32) -> bool {
    if !(0..5).contains(&gx) || !(0..7).contains(&gy) {
        return false;
    }
    GLYPHS.iter().find(|(g, _)| *g == c).is_some_and(|(_, rows)| rows[gy as usize] >> (4 - gx) & 1 == 1)
}

/// Coverage (0..1) of a line of edge print at (`u` along it, `v` across, both in units of the
/// text's height; v in 0..1 is the text). Supersampled 3×3, so it comes out soft.
fn text_cov(text: &[char], u: f32, v: f32, px: f32) -> f32 {
    let adv = 6.0 / 7.0; // a 5-wide glyph and a space, in heights
    let mut hit = 0;
    for sy in 0..3 {
        for sx in 0..3 {
            // spread over ~2 px: the edge print is a contact exposure, never razor sharp
            let (uu, vv) = (u + (sx as f32 - 1.0) * px * 0.8, v + (sy as f32 - 1.0) * px * 0.8);
            if uu < 0.0 || !(0.0..1.0).contains(&vv) {
                continue;
            }
            let k = (uu / adv) as usize;
            let Some(&c) = text.get(k) else { continue };
            let gx = ((uu - k as f32 * adv) / (1.0 / 7.0)) as i32;
            let gy = ((1.0 - vv) * 7.0) as i32;
            if glyph_on(c, gx, gy) {
                hit += 1;
            }
        }
    }
    hit as f32 / 9.0
}

/// The border for a photo of `w`×`h` px: an image of the photo plus `BAND` × long side on
/// every side. Black is the film's clear rebate and the carrier's filed opening, the pale
/// lettering the film's edge print (dense on the negative, so light on the print), white
/// specks the dust that was on the negative.
pub fn darkroom_border(seed: u64, w: u32, h: u32, brand: &str) -> Arc<RenderImage> {
    let (px, ow, oh) = darkroom_pixels(seed, w, h, brand);
    // GPUI takes straight (not premultiplied) BGRA
    let buf = image::RgbaImage::from_raw(ow, oh, px).expect("border buffer");
    Arc::new(RenderImage::new([image::Frame::new(buf)]))
}

/// A photo framed as on screen, for export: paper around it (Darkroom: the print a little
/// off-centre, its black border and edge print drawn at the photo's full size).
pub fn frame_image(f: Frame, id: &str, stock: Option<&str>, photo: &image::RgbImage) -> image::RgbImage {
    let (w, h) = photo.dimensions();
    let long = w.max(h) as f32;
    let (mat, band) = match f {
        Frame::Off => return photo.clone(),
        Frame::Gallery => ((0.045 * long).round() as i32, 0),
        Frame::Darkroom => ((0.085 * long).round() as i32, (Frame::BAND * long).round() as i32),
    };
    let (cw, ch) = (w as i32 + 2 * mat, h as i32 + 2 * mat);
    let paper = f.paper();
    let pc = image::Rgb([(paper >> 16) as u8, (paper >> 8) as u8, paper as u8]);
    let mut out = image::RgbImage::from_pixel(cw as u32, ch as u32, pc);
    // the print sits off-centre on the paper the same way as on screen
    let (dx, dy) = if f == Frame::Darkroom {
        let room = (mat - band) as f32;
        let mut rng = Rng(seed(id) ^ 0x5eed);
        ((rng.range(-0.45, 0.45) * room) as i32, (rng.range(-0.45, 0.45) * room) as i32)
    } else {
        (0, 0)
    };
    let (ox, oy) = (mat - dx, mat - dy);
    image::imageops::overlay(&mut out, photo, ox as i64, oy as i64);
    match f {
        Frame::Gallery => {
            let t = ((mat as f32 * 0.22) / 8.0).clamp(1.0, 0.004 * long).round() as i32;
            let black = image::Rgb([16, 16, 16]);
            for y in (oy - t)..(oy + h as i32 + t) {
                for x in (ox - t)..(ox + w as i32 + t) {
                    let inside = x >= ox && x < ox + w as i32 && y >= oy && y < oy + h as i32;
                    if !inside && x >= 0 && y >= 0 && x < cw && y < ch {
                        out.put_pixel(x as u32, y as u32, black);
                    }
                }
            }
        }
        Frame::Darkroom => {
            let (px, bw, bh) = darkroom_pixels(seed(id), w, h, &edge_brand(stock));
            let (bx, by) = (ox - band, oy - band);
            for y in 0..bh as i32 {
                for x in 0..bw as i32 {
                    let o = ((y * bw as i32 + x) * 4) as usize;
                    let a = px[o + 3] as f32 / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    let (tx, ty) = (bx + x, by + y);
                    if tx < 0 || ty < 0 || tx >= cw || ty >= ch {
                        continue;
                    }
                    let d = out.get_pixel_mut(tx as u32, ty as u32);
                    // BGRA over RGB
                    for (c, s) in [(0usize, 2usize), (1, 1), (2, 0)] {
                        d.0[c] = (d.0[c] as f32 * (1.0 - a) + px[o + s] as f32 * a).round() as u8;
                    }
                }
            }
        }
        Frame::Off => {}
    }
    out
}

/// The darkroom border's straight BGRA pixels and size.
fn darkroom_pixels(seed: u64, w: u32, h: u32, brand: &str) -> (Vec<u8>, u32, u32) {
    let mut rng = Rng(seed);
    let long = w.max(h) as f32;
    let landscape = w >= h;
    // sides: 0 top, 1 right, 2 bottom, 3 left. The long sides run along the film: one of them
    // shows the rebate with its edge print, the other a narrower strip.
    let (la, lb) = if landscape { (0, 2) } else { (3, 1) };
    let print_side = if rng.next() < 0.5 { la } else { lb };
    let reach: Vec<f32> = (0..4)
        .map(|s| {
            if s == print_side {
                rng.range(0.035, 0.04)
            } else if s == la || s == lb {
                rng.range(0.008, 0.02)
            } else {
                rng.range(0.006, 0.022) // across the gap to the next frame
            }
        })
        .collect();
    let sides: Vec<Side> = (0..4).map(|i| Side::new(&mut rng, reach[i])).collect();
    let m = (Frame::BAND * long).round() as i32;
    let (ow, oh) = (w as i32 + 2 * m, h as i32 + 2 * m);
    let r_out = 0.004 * long;
    let r_in = 0.0025 * long;
    let soft_in = (0.0006 * long).max(0.5);
    let soft_out = (0.0011 * long).max(0.7);
    // edge print: frame numbers with their arrow, the stock, repeated along the film
    let n = 1 + (rng.next() * 35.0) as u32;
    let flip = rng.next() < 0.5;
    let text: Vec<char> = format!("   {n}   >{n}A        {brand}        {}   >{}A        {brand}        {}   >{}A        {brand}", n + 1, n + 1, n + 2, n + 2)
        .chars()
        .collect();
    let text_h = 0.0135 * long;
    let text_v0 = 0.011 * long; // from the photo's edge outward
    let text_u0 = rng.range(-0.25, 0.0) * long;
    // dust: specks and the odd short hair, only where the print is black
    let specks: Vec<(f32, f32, f32)> = (0..(3.0 + rng.next() * 9.0) as usize)
        .map(|_| (rng.next() * ow as f32, rng.next() * oh as f32, rng.range(0.25, 1.0) * (0.0009 * long).max(0.6)))
        .collect();
    let hair = (rng.next() < 0.45).then(|| {
        let (x, y) = (rng.next() * ow as f32, rng.next() * oh as f32);
        let a = rng.range(0.0, 6.28);
        let len = rng.range(0.01, 0.03) * long;
        let bend = rng.range(-0.4, 0.4);
        (x, y, a, len, bend)
    });
    let along = |s: usize, n: i32| -> Vec<(f32, f32)> {
        (0..n)
            .map(|k| {
                let (i, o) = sides[s].at((k as f32 + 0.5) / n as f32);
                (i * long, -o * long)
            })
            .collect()
    };
    let (top, bottom) = (along(0, w as i32), along(2, w as i32));
    let (left, right) = (along(3, h as i32), along(1, h as i32));
    let edge = |v: &Vec<(f32, f32)>, k: i32| v[k.clamp(0, v.len() as i32 - 1) as usize];
    let reach_px = m + (0.004 * long).ceil() as i32 + 2;
    let mut px = vec![0u8; (ow * oh * 4) as usize];
    for y in 0..oh {
        let py = (y - m) as f32 + 0.5;
        let near_y = y < reach_px + 2 * (0.003 * long) as i32 || y >= oh - reach_px - 2 * (0.003 * long) as i32;
        for x in 0..ow {
            if !near_y && x >= reach_px && x < ow - reach_px {
                continue;
            }
            let pxf = (x - m) as f32 + 0.5;
            let (xi, yi) = (x - m, y - m);
            // distance from each photo edge, inward positive
            let d = [py, w as f32 - pxf, h as f32 - py, pxf];
            let e = [edge(&top, xi), edge(&right, yi), edge(&bottom, xi), edge(&left, yi)];
            let a: Vec<f32> = (0..4).map(|s| d[s] - e[s].1).collect();
            let so = rounded(&a, r_out);
            let b: Vec<f32> = (0..4).map(|s| d[s] - e[s].0).collect();
            let si = rounded(&b, r_in);
            let alpha = smooth(-soft_out, soft_out, so) * (1.0 - smooth(-soft_in, soft_in, si));
            if alpha <= 0.002 {
                continue;
            }
            // the black itself: deep, a faint mottle, a touch lighter at the filed edge (penumbra)
            let mott = 1.0 + 0.5 * ((x as f32 * 0.013).sin() * (y as f32 * 0.011).cos());
            let mut c = [9.0 * mott, 10.0 * mott, 12.0 * mott];
            // edge print, on its side of the film
            let (u, v) = match print_side {
                0 => (pxf, -py),
                2 => (w as f32 - pxf, py - h as f32),
                3 => (h as f32 - py, -pxf),
                _ => (py, pxf - w as f32),
            };
            let len = if print_side % 2 == 0 { w as f32 } else { h as f32 };
            let (mut tu, mut tv) = (u - text_u0, (v - text_v0) / text_h);
            if flip {
                tu = len - text_u0 - u;
                tv = 1.0 - tv;
            }
            if (-0.2..1.2).contains(&tv) {
                let cov = text_cov(&text, tu / text_h, tv, 1.0 / text_h);
                if cov > 0.0 {
                    let k = cov * 0.66;
                    let ink = [168.0, 182.0, 194.0]; // BGR: a dim warm grey
                    for ch in 0..3 {
                        c[ch] = c[ch] * (1.0 - k) + ink[ch] * k;
                    }
                }
            }
            // dust
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut dust = 0.0f32;
            for (sx, sy, r) in &specks {
                let dd = ((fx - sx).powi(2) + (fy - sy).powi(2)).sqrt();
                dust = dust.max(1.0 - smooth(r * 0.6, r * 1.3, dd));
            }
            if let Some((hx, hy, ha, hl, hb)) = hair {
                // a gently bent hair: distance to the curve, sampled
                let mut best = f32::INFINITY;
                for k in 0..24 {
                    let t = k as f32 / 23.0;
                    let ang = ha + hb * (t - 0.5) * 2.0;
                    let (qx, qy) = (hx + ang.cos() * hl * (t - 0.5), hy + ang.sin() * hl * (t - 0.5) + hb * hl * 0.15 * (t * (1.0 - t)) * 4.0);
                    best = best.min(((fx - qx).powi(2) + (fy - qy).powi(2)).sqrt());
                }
                let r = (0.00035 * long).max(0.45);
                dust = dust.max((1.0 - smooth(r * 0.5, r * 1.6, best)) * 0.85);
            }
            if dust > 0.0 {
                let paper = [236.0, 242.0, 244.0];
                for ch in 0..3 {
                    c[ch] = c[ch] * (1.0 - dust) + paper[ch] * dust;
                }
            }
            let o = ((y * ow + x) * 4) as usize;
            px[o] = c[0].min(255.0) as u8;
            px[o + 1] = c[1].min(255.0) as u8;
            px[o + 2] = c[2].min(255.0) as u8;
            px[o + 3] = (alpha * 255.0) as u8;
        }
    }
    (px, ow as u32, oh as u32)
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
        let a = darkroom_border(seed("a"), 300, 200, "KODAK PORTRA 160");
        let b = darkroom_border(seed("b"), 300, 200, "KODAK PORTRA 160");
        let (pa, pb) = (a.as_bytes(0).unwrap(), b.as_bytes(0).unwrap());
        assert_ne!(pa, pb);
        let s = a.size(0);
        let (w, h) = (s.width.0 as usize, s.height.0 as usize);
        let alpha = |x: usize, y: usize| pa[(y * w + x) * 4 + 3];
        // centre clear, the photo's edge black, the far margin clear
        assert_eq!(alpha(w / 2, h / 2), 0);
        let m = (Frame::BAND * 300.0).round() as usize;
        for (x, y) in [(w / 2, m - 1), (w / 2, h - m), (m - 1, h / 2), (w - m, h / 2)] {
            assert!(alpha(x, y) > 200, "edge at {x},{y}: {}", alpha(x, y));
        }
        assert!(alpha(w / 2, 0) < 12 && alpha(0, h / 2) < 12, "paper beyond the black");
    }
    #[test]
    fn edge_print_names_the_stock() {
        assert_eq!(edge_brand(Some("kodak_portra_160")), "KODAK PORTRA 160");
        assert_eq!(edge_brand(Some("fujifilm_c200")), "FUJIFILM C200");
        assert_eq!(edge_brand(None), "SAFETY FILM");
        for c in edge_brand(Some("kodak_vision3_250d")).chars().filter(|c| *c != ' ') {
            assert!(GLYPHS.iter().any(|(g, _)| *g == c), "no glyph for {c}");
        }
    }
    #[test]
    fn export_frame_wraps_the_photo() {
        let photo = image::RgbImage::from_pixel(600, 400, image::Rgb([200, 30, 30]));
        for f in [Frame::Gallery, Frame::Darkroom] {
            let out = frame_image(f, "x", Some("kodak_portra_160"), &photo);
            let (w, h) = out.dimensions();
            assert!(w > 600 && h > 400);
            // paper in the corner, the photo in the middle
            assert_eq!(out.get_pixel(1, 1).0, [(f.paper() >> 16) as u8, (f.paper() >> 8) as u8, f.paper() as u8]);
            assert_eq!(out.get_pixel(w / 2, h / 2).0, [200, 30, 30]);
        }
    }
    /// P3K_FRAME_IN=a.jpg P3K_FRAME_OUT=dir cargo test -- --ignored frame_sample
    #[test]
    #[ignore]
    fn frame_sample() {
        let (Ok(i), Ok(o)) = (std::env::var("P3K_FRAME_IN"), std::env::var("P3K_FRAME_OUT")) else { return };
        let img = image::open(&i).unwrap().to_rgb8();
        for f in [Frame::Gallery, Frame::Darkroom] {
            frame_image(f, "sample", Some("kodak_portra_160"), &img).save(format!("{o}/{}.jpg", f.key())).unwrap();
        }
    }
    #[test]
    fn modes_round_trip() {
        for f in [Frame::Off, Frame::Gallery, Frame::Darkroom] {
            assert_eq!(Frame::parse(f.key()), f);
        }
    }
}
