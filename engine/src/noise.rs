//! AI denoising of Bayer RAW data, in a process of its own (`photoshopper-engine --denoise`).
//!
//! The network is RawForge's (github.com/rymuelle/RawForge, MIT), trained on real noise of many
//! cameras, so it needs no calibration per camera. It wants linear Rec.2020, Malvar-demosaiced,
//! and the ISO; what it gives back is brought to camera colour again and re-mosaicked. The
//! result is an ordinary Bayer DNG that decodes exactly like the original, minus the noise.

use crate::raw::{self, Bayer};
use half::f16;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

const TILE: usize = 256;
const OVERLAP: usize = 64;
const BATCH: usize = 4;

/// key → file, sha256: a file published again under the same name must not change results.
pub const MODELS: [(&str, &str, &str); 3] = [
    ("light", "ShadowWeightedL1_light.onnx", "082612f3de352af7353cb3de893f8dd876b8cb942c53cf5c5f8ab4ae2cc9bf78"),
    ("standard", "ShadowWeightedL1.onnx", "76a07047a33dba3fa27330cec483b43bb57ecb1c1f10db8d979355ce110e34c9"),
    ("heavy", "ShadowWeightedL1_24_deep_500.onnx", "0074e2f7bec359c613305811c2c4e7123f738010fb3a98ce67044c48ecfc0129"),
];
pub const MODEL_URL: &str = "https://github.com/rymuelle/RawForge/releases/download/onnx_v1.0.0/";

type M3 = [[f64; 3]; 3];

/// XYZ (D65) → linear Rec.2020
const REC2020: M3 = [[1.716651188, -0.3556707838, -0.2533662814], [-0.6666843518, 1.6164812366, 0.0157685458], [0.0176398574, -0.0427706133, 0.9421031212]];

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
fn inv(m: &M3) -> Option<M3> {
    let c = |i: usize, j: usize| {
        let (a, b, p, q) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        m[a][p] * m[b][q] - m[a][q] * m[b][p]
    };
    let d: f64 = (0..3).map(|j| m[0][j] * c(0, j)).sum();
    (d.abs() > 1e-9).then(|| std::array::from_fn(|i| std::array::from_fn(|j| c(j, i) / d)))
}

/// A sensor frame, cut to start on a red site, black = 0 and white = 1.
struct Frame {
    w: usize,
    h: usize,
    px: Vec<f32>,
    /// Where it starts in the visible area.
    x: usize,
    y: usize,
    b: Bayer,
    sensor: Vec<u16>,
    to_rec: M3,
    to_cam: M3,
}

impl Frame {
    /// Black level of the frame's site (odd rows, odd columns).
    fn black(&self, y: usize, x: usize) -> f32 {
        self.b.black[(self.y + y) % 2 * 2 + (self.x + x) % 2]
    }
}

fn load(p: &Path) -> Result<Frame, String> {
    let (b, sensor) = raw::bayer(p)?;
    let red = b.cfa.iter().position(|c| *c == 0).ok_or("unknown sensor pattern")?;
    if b.cfa[3 - red] != 2 {
        return Err("unknown sensor pattern".into());
    }
    let (y, x) = (red / 2, red % 2);
    let (sw, sh) = (b.w as usize, b.h as usize);
    let (w, h) = ((sw - x) & !1, (sh - y) & !1);
    if w < 64 || h < 64 {
        return Err("the photo is too small".into());
    }
    let m: M3 = std::array::from_fn(|i| std::array::from_fn(|j| b.cam_xyz[i * 3 + j] as f64));
    let to_rec = mul(&REC2020, &inv(&m).ok_or("this camera's colours aren't known")?);
    let to_cam = inv(&to_rec).ok_or("this camera's colours aren't known")?;
    let mut f = Frame { w, h, px: Vec::new(), x, y, b, sensor, to_rec, to_cam };
    let lv: [[f32; 2]; 2] = std::array::from_fn(|r| std::array::from_fn(|c| f.black(r, c)));
    let mut px = vec![0f32; w * h];
    px.par_chunks_exact_mut(w).enumerate().for_each(|(r, row)| {
        for (c, v) in row.iter_mut().enumerate() {
            let k = lv[r % 2][c % 2];
            *v = (f.sensor[(r + y) * sw + c + x] as f32 - k) / (f.b.white - k);
        }
    });
    f.px = px;
    Ok(f)
}

/// Every site's colour from camera to Rec.2020, by 2x2 block.
fn to_rec2020(px: &[f32], w: usize, m: &M3) -> Vec<f32> {
    let m = m.map(|r| r.map(|v| v as f32));
    let mut out = vec![0f32; px.len()];
    out.par_chunks_exact_mut(w * 2).zip(px.par_chunks_exact(w * 2)).for_each(|(o, i)| {
        for x in (0..w).step_by(2) {
            let (r, g1, g2, b) = (i[x], i[x + 1], i[x + w], i[x + w + 1]);
            let g = (g1 + g2) / 2.0;
            o[x] = m[0][0] * r + m[0][1] * g + m[0][2] * b;
            o[x + 1] = m[1][0] * r + m[1][1] * g1 + m[1][2] * b;
            o[x + w] = m[1][0] * r + m[1][1] * g2 + m[1][2] * b;
            o[x + w + 1] = m[2][0] * r + m[2][1] * g + m[2][2] * b;
        }
    });
    out
}

/// Malvar, He, Cutler (2004), on a frame that starts on red.
fn demosaic(c: &[f32], w: usize, h: usize) -> Vec<[f32; 3]> {
    let at = |i: isize, n: usize| -> usize {
        // mirrored at the edge, the edge itself twice
        let n = n as isize;
        (if i < 0 { -1 - i } else if i >= n { 2 * n - 1 - i } else { i }) as usize
    };
    let mut out = vec![[0f32; 3]; w * h];
    out.par_chunks_exact_mut(w).enumerate().for_each(|(y, row)| {
        let rows: [&[f32]; 5] = std::array::from_fn(|k| {
            let r = at(y as isize + k as isize - 2, h);
            &c[r * w..(r + 1) * w]
        });
        for (x, o) in row.iter_mut().enumerate() {
            let xs: [usize; 5] = if (2..w - 2).contains(&x) { [x - 2, x - 1, x, x + 1, x + 2] } else { std::array::from_fn(|k| at(x as isize + k as isize - 2, w)) };
            let p = |dy: usize, dx: usize| rows[dy][xs[dx]];
            let me = p(2, 2);
            let (n1, s1, w1, e1) = (p(1, 2), p(3, 2), p(2, 1), p(2, 3));
            let (v2, h2) = (p(0, 2) + p(4, 2), p(2, 0) + p(2, 4));
            let diag = p(1, 1) + p(1, 3) + p(3, 1) + p(3, 3);
            let green = (4.0 * me + 2.0 * (n1 + s1 + w1 + e1) - v2 - h2) / 8.0;
            let far = (6.0 * me + 2.0 * diag - 1.5 * (v2 + h2)) / 8.0;
            let along = (5.0 * me + 4.0 * (w1 + e1) - diag - h2 + 0.5 * v2) / 8.0;
            let across = (5.0 * me + 4.0 * (n1 + s1) - diag - v2 + 0.5 * h2) / 8.0;
            *o = match (y % 2, x % 2) {
                (0, 0) => [me, green, far],
                (0, _) => [along, me, across],
                (_, 0) => [across, me, along],
                _ => [far, green, me],
            };
        }
    });
    out
}

fn starts(n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n - TILE).step_by(TILE - OVERLAP).collect();
    v.push(n - TILE);
    v
}

/// The network over the whole picture in overlapping tiles, blended.
fn network(px: &[[f32; 3]], w: usize, h: usize, iso: i64, model: &Path, mut progress: impl FnMut(f64)) -> Result<Vec<[f32; 3]>, String> {
    let e = |e: ort::Error| format!("denoiser: {e}");
    let env = ort::init().with_telemetry(false).build().map_err(e)?;
    let mut s = ort::session::Session::builder(&env).map_err(e)?.commit_from_file(model).map_err(e)?;
    // Smaller than a tile: mirrored up to one.
    let (pw, ph) = (w.max(TILE), h.max(TILE));
    let src = |y: usize, x: usize| {
        let m = |i: usize, n: usize| if i < n { i } else { (2 * n - 2).saturating_sub(i) };
        px[m(y, h) * w + m(x, w)]
    };
    let ramp = |i: usize| {
        let d = i.min(TILE - 1 - i);
        if d >= OVERLAP { 1.0 } else { 0.5 - 0.5 * (std::f32::consts::PI * (d + 1) as f32 / (OVERLAP + 1) as f32).cos() }
    };
    let win: Vec<f32> = (0..TILE).map(ramp).collect();
    let mut sum = vec![[0f32; 4]; pw * ph];
    let tiles: Vec<(usize, usize)> = starts(ph).into_iter().flat_map(|y| starts(pw).into_iter().map(move |x| (y, x))).collect();
    let cond = f16::from_f32(iso.clamp(1, 65535) as f32 / 6400.0);
    for (n, some) in tiles.chunks(BATCH).enumerate() {
        let mut v = vec![f16::ZERO; some.len() * 3 * TILE * TILE];
        v.par_chunks_exact_mut(3 * TILE * TILE).zip(some).for_each(|(o, (ty, tx))| {
            for i in 0..TILE * TILE {
                let p = src(ty + i / TILE, tx + i % TILE);
                for c in 0..3 {
                    o[c * TILE * TILE + i] = f16::from_f32(p[c].clamp(0.0, 1.0));
                }
            }
        });
        let input = ort::value::Tensor::from_array(([some.len(), 3, TILE, TILE], v)).map_err(e)?;
        let conds = ort::value::Tensor::from_array(([some.len(), 1], vec![cond; some.len()])).map_err(e)?;
        let out = s.run(ort::inputs!["input" => input, "cond" => conds]).map_err(e)?;
        let (shape, o) = out["output"].try_extract_tensor::<f16>().map_err(e)?;
        if shape.len() != 4 || shape[1] < 3 || shape[2] as usize != TILE || shape[3] as usize != TILE {
            return Err("denoiser: unexpected output".into());
        }
        let ch = shape[1] as usize;
        for (k, (ty, tx)) in some.iter().enumerate() {
            let o = &o[k * ch * TILE * TILE..];
            for i in 0..TILE * TILE {
                let (y, x) = (i / TILE, i % TILE);
                let g = win[y] * win[x] + 1e-6;
                let a = &mut sum[(ty + y) * pw + tx + x];
                for c in 0..3 {
                    a[c] += o[c * TILE * TILE + i].to_f32() * g;
                }
                a[3] += g;
            }
        }
        progress(((n * BATCH + some.len()) as f64 / tiles.len() as f64).min(1.0));
    }
    Ok((0..w * h).into_par_iter().map(|i| {
        let a = sum[i / w * pw + i % w];
        [0, 1, 2].map(|c| (a[c] / a[3]).clamp(0.0, 1.0))
    }).collect())
}

/// Back to the sensor's own values: each site its colour, `amount` of the way.
fn mosaic(f: &Frame, rgb: &[[f32; 3]], x0: usize, y0: usize, w: usize, amount: f32) -> Vec<u16> {
    let m = f.to_cam.map(|r| r.map(|v| v as f32));
    rgb.par_iter().enumerate().map(|(i, p)| {
        let (y, x) = (y0 + i / w, x0 + i % w);
        let r = m[y % 2 + x % 2];
        let clean = r[0] * p[0] + r[1] * p[1] + r[2] * p[2];
        let v = clean * amount + f.px[y * f.w + x] * (1.0 - amount);
        let k = f.black(y, x);
        (v * (f.b.white - k) + k).round_ties_even().clamp(0.0, f.b.white) as u16
    }).collect()
}

// ------------------------------------------------------------------ DNG

struct Entry(u16, u16, u32, Vec<u8>);

fn ascii(tag: u16, s: &str) -> Entry {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    Entry(tag, 2, v.len() as u32, v)
}
fn short(tag: u16, v: &[u16]) -> Entry {
    Entry(tag, 3, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect())
}
fn long(tag: u16, v: &[u32]) -> Entry {
    Entry(tag, 4, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect())
}
/// Rationals, signed when `ty` is 10.
fn ratio(tag: u16, ty: u16, v: &[f64], den: i32) -> Entry {
    Entry(tag, ty, v.len() as u32, v.iter().flat_map(|x| [((x * den as f64).round() as i32).to_le_bytes(), den.to_le_bytes()].concat()).collect())
}

/// The original's EXIF: (main fields, EXIF fields). Pointers into the original stay out.
fn exif_of(p: &Path) -> (Vec<Entry>, Vec<Entry>) {
    use exif::{Context, In, Value as V};
    let (mut main, mut sub) = (Vec::new(), Vec::new());
    let x = std::fs::File::open(p).ok().and_then(|f| {
        let mut r = exif::Reader::new();
        r.continue_on_error(true);
        r.read_from_container(&mut std::io::BufReader::new(f)).or_else(|e| e.distill_partial_result(|_| {})).ok()
    });
    for f in x.iter().flat_map(|x| x.fields()).filter(|f| f.ifd_num == In::PRIMARY) {
        let t = f.tag.number();
        let e = match &f.value {
            V::Ascii(v) => ascii(t, &v.iter().map(|b| String::from_utf8_lossy(b)).collect::<Vec<_>>().join(" ")),
            V::Byte(v) => Entry(t, 1, v.len() as u32, v.clone()),
            V::Short(v) => short(t, v),
            V::Long(v) => long(t, v),
            V::Rational(v) => Entry(t, 5, v.len() as u32, v.iter().flat_map(|r| [r.num.to_le_bytes(), r.denom.to_le_bytes()].concat()).collect()),
            V::SRational(v) => Entry(t, 10, v.len() as u32, v.iter().flat_map(|r| [r.num.to_le_bytes(), r.denom.to_le_bytes()].concat()).collect()),
            V::Undefined(v, _) => Entry(t, 7, v.len() as u32, v.clone()),
            _ => continue,
        };
        match f.tag.context() {
            Context::Tiff if [0x010F, 0x0110, 0x0112, 0x0132, 0x013B, 0x8298].contains(&t) => main.push(e),
            Context::Exif if ![0xA005, 0x927C, 0x9286].contains(&t) => sub.push(e),
            _ => {}
        }
    }
    if main.iter().all(|e| e.0 != 0x0110) {
        // A container the EXIF reader doesn't know: what LibRaw read.
        if let Some(i) = raw::info(p) {
            main = vec![ascii(0x010F, &i.make), ascii(0x0110, &i.model), short(0x0112, &[i.orientation as u16])];
            sub = vec![ratio(0x829A, 5, &[i.shutter as f64], 100_000), ratio(0x829D, 5, &[i.aperture as f64], 100), short(0x8827, &[i.iso.min(65535.0) as u16]), ratio(0x920A, 5, &[i.focal as f64], 100), ascii(0xA434, &i.lens)];
            if let Some(t) = chrono::TimeZone::timestamp_opt(&chrono::Local, i.timestamp, 0).single().filter(|_| i.timestamp > 0) {
                sub.push(ascii(0x9003, &t.format("%Y:%m:%d %H:%M:%S").to_string()));
            }
        }
    }
    (main, sub)
}

fn ifd(mut v: Vec<Entry>, at: usize) -> Vec<u8> {
    v.sort_by_key(|e| e.0);
    v.dedup_by_key(|e| e.0);
    let head = 2 + 12 * v.len() + 4;
    let (mut table, mut data) = ((v.len() as u16).to_le_bytes().to_vec(), Vec::new());
    for Entry(tag, ty, n, mut b) in v {
        table.extend(tag.to_le_bytes());
        table.extend(ty.to_le_bytes());
        table.extend(n.to_le_bytes());
        if b.len() <= 4 {
            b.resize(4, 0);
            table.extend(b);
        } else {
            table.extend(((at + head + data.len()) as u32).to_le_bytes());
            data.extend(b);
            data.resize(data.len().next_multiple_of(2), 0);
        }
    }
    table.extend([0; 4]);
    table.extend(data);
    table
}

/// An uncompressed Bayer DNG with the original's levels, colours, white balance and EXIF.
/// `cfa` and `black` belong to the first site of `px`.
#[allow(clippy::too_many_arguments)]
fn dng(px: &[u16], w: usize, h: usize, b: &Bayer, cfa: [u8; 4], black: [f32; 4], exif: (Vec<Entry>, Vec<Entry>), software: &str) -> Vec<u8> {
    let text = |t: u16| exif.0.iter().find(|e| e.0 == t).map(|e| String::from_utf8_lossy(&e.3).trim_end_matches('\0').trim().to_string()).filter(|s| !s.is_empty());
    let name = [text(0x010F), text(0x0110)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let [r, g, bl, _] = b.cam_mul.map(f64::from);
    let neutral = if r > 0.0 && g > 0.0 && bl > 0.0 { [g / r, 1.0, g / bl] } else { [1.0; 3] };
    let build = |sub: u32, data: u32, copied: Vec<Entry>| {
        let mut v = vec![
            long(0x00FE, &[0]), long(0x0100, &[w as u32]), long(0x0101, &[h as u32]), short(0x0102, &[16]), short(0x0103, &[1]), short(0x0106, &[32803]),
            long(0x0111, &[data]), short(0x0115, &[1]), long(0x0116, &[h as u32]), long(0x0117, &[(w * h * 2) as u32]), short(0x011C, &[1]), ascii(0x0131, software),
            short(0x828D, &[2, 2]), Entry(0x828E, 1, 4, cfa.to_vec()), long(0x8769, &[sub]),
            Entry(0xC612, 1, 4, vec![1, 4, 0, 0]), Entry(0xC613, 1, 4, vec![1, 1, 0, 0]), ascii(0xC614, if name.is_empty() { "Camera" } else { &name }),
            Entry(0xC616, 1, 3, vec![0, 1, 2]), short(0xC617, &[1]), short(0xC619, &[2, 2]), ratio(0xC61A, 5, &black.map(f64::from), 100), long(0xC61D, &[b.white as u32]),
            ratio(0xC621, 10, &b.cam_xyz.map(f64::from), 10_000), ratio(0xC628, 5, &neutral, 1_000_000), short(0xC65A, &[21]),
        ];
        v.extend(copied);
        ifd(v, 8)
    };
    let copy = |v: &[Entry]| v.iter().map(|e| Entry(e.0, e.1, e.2, e.3.clone())).collect::<Vec<_>>();
    // The offsets don't change the size: once to measure, once for real.
    let sub_at = 8 + build(0, 0, copy(&exif.0)).len();
    let sub = ifd(exif.1, sub_at);
    let data_at = (sub_at + sub.len()).next_multiple_of(16);
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend(build(sub_at as u32, data_at as u32, exif.0));
    out.extend(sub);
    out.resize(data_at, 0);
    out.extend(px.iter().flat_map(|v| v.to_le_bytes()));
    out
}

// ------------------------------------------------------------------ the two jobs

fn whole(src: &Path, out: &Path, model: &Path, iso: i64, amount: f32, name: &str, progress: impl FnMut(f64)) -> Result<Value, String> {
    let f = load(src)?;
    let rgb = demosaic(&to_rec2020(&f.px, f.w, &f.to_rec), f.w, f.h);
    let clean = network(&rgb, f.w, f.h, iso, model, progress)?;
    drop(rgb);
    let new = mosaic(&f, &clean, 0, 0, f.w, amount);
    drop(clean);
    // An odd row or column at the edge stays as it was.
    let (sw, sh) = (f.b.w as usize, f.b.h as usize);
    let mut sensor = f.sensor.clone();
    for (y, r) in new.chunks_exact(f.w).enumerate() {
        let at = (y + f.y) * sw + f.x;
        sensor[at..at + f.w].copy_from_slice(r);
    }
    let cfa = f.b.cfa.map(|c| if c == 3 { 1 } else { c as u8 });
    let b = dng(&sensor, sw, sh, &f.b, cfa, f.b.black, exif_of(src), &format!("Photoshopper3000 denoise ({name}, {:.0}%)", amount * 100.0));
    crate::codec::write_atomic(out, &b).map_err(|e| e.to_string())?;
    Ok(json!({"width": sw, "height": sh}))
}

/// `size`² px around (cx, cy) of the upright photo, before and after, as two small DNGs.
fn part(src: &Path, dir: &Path, model: &Path, iso: i64, cx: f64, cy: f64, size: usize) -> Result<Value, String> {
    let f = load(src)?;
    let (sx, sy, turn) = match f.b.flip {
        3 => (1.0 - cx, 1.0 - cy, 3),
        5 => (1.0 - cy, cx, 8),
        6 => (cy, 1.0 - cx, 6),
        _ => (cx, cy, 1),
    };
    let size = size.min(f.w).min(f.h) & !1;
    let margin = 32.min((f.w - size) / 2).min((f.h - size) / 2) & !1;
    let start = |s: f64, n: usize| ((s * n as f64) as usize).saturating_sub(size / 2).clamp(margin, n - size - margin) & !1;
    let (x0, y0, n) = (start(sx, f.w) - margin, start(sy, f.h) - margin, size + 2 * margin);
    let crop: Vec<f32> = (y0..y0 + n).flat_map(|y| f.px[y * f.w + x0..][..n].iter().copied()).collect();
    let rgb = demosaic(&to_rec2020(&crop, n, &f.to_rec), n, n);
    let clean = network(&rgb, n, n, iso, model, |_| {})?;
    let black = [f.black(0, 0), f.black(0, 1), f.black(1, 0), f.black(1, 1)];
    for (name, amount) in [("before.dng", 0.0), ("after.dng", 1.0)] {
        let m = mosaic(&f, &clean, x0, y0, n, amount);
        let inner: Vec<u16> = (margin..margin + size).flat_map(|y| m[y * n + margin..][..size].iter().copied()).collect();
        let b = dng(&inner, size, size, &f.b, [0, 1, 1, 2], black, (vec![short(0x0112, &[turn])], Vec::new()), "Photoshopper3000 denoise preview");
        std::fs::write(dir.join(name), b).map_err(|e| e.to_string())?;
    }
    Ok(json!({"frame_long": f.w.max(f.h)}))
}

/// ISO as the camera means it: Sony writes the extended range only here.
pub fn iso(p: &Path) -> i64 {
    let n = |e: &Entry| if e.1 == 3 { u16::from_le_bytes([e.3[0], e.3[1]]) as i64 } else if e.1 == 4 { u32::from_le_bytes([e.3[0], e.3[1], e.3[2], e.3[3]]) as i64 } else { 0 };
    let v = exif_of(p).1;
    [0x8832, 0x8827].iter().filter_map(|t| v.iter().find(|e| e.0 == *t && e.3.len() >= 2)).map(n).find(|n| *n > 0).unwrap_or(0)
}

/// One JSON object per line on stdout: {"progress": 0.4} …, then {"done": …} or {"error": …}.
pub fn child(args: &str) {
    crate::thumbs::be_nice();
    // The engine is gone: nobody is waiting any more.
    // SAFETY: plain system call.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    let say = |v: Value| {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{v}").and_then(|_| o.flush());
    };
    let a: Value = serde_json::from_str(args).unwrap_or_default();
    let path = |k: &str| Path::new(a[k].as_str().unwrap_or(""));
    let iso = a["iso"].as_i64().unwrap_or(100);
    let t = std::time::Instant::now();
    let r = if a["dir"].is_string() {
        part(path("src"), path("dir"), path("model"), iso, a["cx"].as_f64().unwrap_or(0.5), a["cy"].as_f64().unwrap_or(0.5), 512)
    } else {
        whole(path("src"), path("out"), path("model"), iso, a["amount"].as_f64().unwrap_or(1.0) as f32, a["name"].as_str().unwrap_or(""), |p| say(json!({"progress": p})))
    };
    say(match r {
        Ok(mut v) => {
            v["done"] = json!(true);
            v["seconds"] = json!((t.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            v
        }
        Err(e) => json!({"error": e}),
    });
}
