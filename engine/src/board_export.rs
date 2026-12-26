//! A board, or one frame of it, as one picture (PNG, JPEG, PDF): what the app's canvas shows,
//! on a light or dark page.

use crate::codec::{self, Rgb};
use crate::http::{bad, download, Res, Rq};
use crate::{boards, edits, App};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, VariableFont};
use axum::response::Response;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};

/// Larger pages shrink: memory.
const MAX_PIXELS: f64 = 40e6;
const MARGIN: f64 = 48.0;

type Rgba = [u8; 4];

fn colour(v: &Value, or: [u8; 3]) -> [u8; 3] {
    let s = v.as_str().unwrap_or("").trim_start_matches('#');
    let n = |i: usize| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    match (n(0), n(2), n(4)) {
        (Some(r), Some(g), Some(b)) => [r, g, b],
        _ => or,
    }
}
fn solid(c: [u8; 3]) -> Rgba {
    [c[0], c[1], c[2], 255]
}

struct Page {
    px: Pixmap,
    regular: FontRef<'static>,
    bold: FontRef<'static>,
}

impl Page {
    fn new(w: u32, h: u32, bg: [u8; 3]) -> Res<Page> {
        let mut px = Pixmap::new(w, h).ok_or("the board is too large".to_string())?;
        px.fill(tiny_skia::Color::from_rgba8(bg[0], bg[1], bg[2], 255));
        let font = |weight: f32| -> Res<FontRef<'static>> {
            let mut f = FontRef::try_from_slice(include_bytes!("../assets/InterVariable.ttf")).map_err(|e| e.to_string())?;
            f.set_variation(b"wght", weight);
            Ok(f)
        };
        Ok(Page { px, regular: font(400.0)?, bold: font(600.0)? })
    }

    fn paint(c: Rgba) -> Paint<'static> {
        let mut p = Paint { anti_alias: true, ..Paint::default() };
        p.set_color_rgba8(c[0], c[1], c[2], c[3]);
        p
    }
    fn shape(&mut self, path: Option<tiny_skia::Path>, fill: Option<Rgba>, line: Option<(Rgba, f32)>) {
        let Some(p) = path else { return };
        if let Some(c) = fill {
            self.px.fill_path(&p, &Self::paint(c), FillRule::Winding, Transform::identity(), None);
        }
        if let Some((c, width)) = line {
            let s = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
            self.px.stroke_path(&p, &Self::paint(c), &s, Transform::identity(), None);
        }
    }

    /// Text with its baseline's left end at (x, y).
    fn text(&mut self, x: f32, y: f32, text: &str, size: f32, bold: bool, c: [u8; 3]) {
        let f = if bold { self.bold.clone() } else { self.regular.clone() };
        let (pw, ph) = (self.px.width() as i32, self.px.height() as i32);
        let s = f.as_scaled(em(&f, size));
        let (mut x, mut last) = (x, None);
        for ch in text.chars() {
            let id = s.glyph_id(ch);
            x += last.map_or(0.0, |l| s.kern(l, id));
            last = Some(id);
            if let Some(o) = f.outline_glyph(id.with_scale_and_position(em(&f, size), ab_glyph::point(x, y))) {
                let b = o.px_bounds();
                let data = self.px.data_mut();
                o.draw(|gx, gy, a| {
                    let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                    if (0..pw).contains(&px) && (0..ph).contains(&py) {
                        let i = (py * pw + px) as usize * 4;
                        for k in 0..3 {
                            data[i + k] = (data[i + k] as f32 + (c[k] as f32 - data[i + k] as f32) * a.min(1.0)).round() as u8;
                        }
                    }
                });
            }
            x += s.h_advance(id);
        }
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        let s = self.regular.as_scaled(em(&self.regular, size));
        let ids: Vec<_> = text.chars().map(|c| s.glyph_id(c)).collect();
        ids.iter().map(|i| s.h_advance(*i)).sum::<f32>() + ids.windows(2).map(|w| s.kern(w[0], w[1])).sum::<f32>()
    }

    fn wrapped(&self, text: &str, size: f32, width: f32) -> Vec<String> {
        let mut out = Vec::new();
        for para in text.split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
                if !line.is_empty() && self.width(&longer, size) > width {
                    out.push(std::mem::replace(&mut line, word.to_string()));
                } else {
                    line = longer;
                }
            }
            out.push(line);
        }
        out
    }
}

/// ab_glyph measures a font by its height; everybody else by its em.
fn em(f: &FontRef, size: f32) -> PxScale {
    PxScale::from(size * f.height_unscaled() / f.units_per_em().unwrap_or(2048.0))
}

fn rounded(b: [f32; 4], r: f32) -> Option<tiny_skia::Path> {
    let [x0, y0, x1, y1] = b;
    let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
    let k = r * 0.4477; // what is left of the radius beyond a quarter circle's handle
    let mut p = PathBuilder::new();
    p.move_to(x0 + r, y0);
    p.line_to(x1 - r, y0);
    p.cubic_to(x1 - k, y0, x1, y0 + k, x1, y0 + r);
    p.line_to(x1, y1 - r);
    p.cubic_to(x1, y1 - k, x1 - k, y1, x1 - r, y1);
    p.line_to(x0 + r, y1);
    p.cubic_to(x0 + k, y1, x0, y1 - k, x0, y1 - r);
    p.line_to(x0, y0 + r);
    p.cubic_to(x0, y0 + k, x0 + k, y0, x0 + r, y0);
    p.close();
    p.finish()
}

fn lines(v: &[(f32, f32)], close: bool) -> Option<tiny_skia::Path> {
    let mut p = PathBuilder::new();
    p.move_to(v.first()?.0, v.first()?.1);
    v[1..].iter().for_each(|a| p.line_to(a.0, a.1));
    if close {
        p.close();
    }
    p.finish()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn points(v: &Value) -> Vec<(f64, f64)> {
    v["pts"].as_array().into_iter().flatten().map(|p| (num(&p[0]), num(&p[1]))).collect()
}
fn bounds(i: &Value) -> [f64; 4] {
    let p = points(&i["data"]);
    if i["kind"] == "arrow" && p.len() >= 2 {
        return [p[0].0.min(p[1].0), p[0].1.min(p[1].1), p[0].0.max(p[1].0), p[0].1.max(p[1].1)];
    }
    [num(&i["x"]), num(&i["y"]), num(&i["x"]) + num(&i["w"]), num(&i["y"]) + num(&i["h"])]
}

/// The photo as the library shows it, cut as on the board, at the size it has there.
fn photo(app: &App, id: &str, crop: &Value, w: usize, h: usize) -> Res<Rgb> {
    let p = app.photo(id)?;
    let c: Vec<f64> = crop.as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
    let c: Option<[f64; 4]> = <[f64; 4]>::try_from(c).ok().filter(|c| c[2] > c[0] && c[3] > c[1]);
    // A crop needs a larger source for the same sharpness.
    let share = c.map_or(1.0, |c| (c[2] - c[0]).min(c[3] - c[1]).clamp(0.05, 1.0));
    let need = w.max(h) as f64 / share;
    let i = if need <= 512.0 {
        let e = edits::get(app, id)?.is_some();
        codec::open(&if e { app.ensure_edited_thumb(&p, 512)? } else { app.ensure_thumb(&p, 512)? })?
    } else {
        codec::decode_bytes(&app.current_preview(&p, 2048)?)?
    };
    let (iw, ih) = (i.w as f64, i.h as f64);
    let [x0, y0, x1, y1] = match c {
        Some(c) => [c[0] * iw, c[1] * ih, c[2] * iw, c[3] * ih],
        None => {
            // Filled, cut at the sides that are too long.
            let k = (w as f64 / iw).max(h as f64 / ih);
            let (cw, ch) = (w as f64 / k, h as f64 / k);
            [(iw - cw) / 2.0, (ih - ch) / 2.0, (iw + cw) / 2.0, (ih + ch) / 2.0]
        }
    };
    let (x0, y0) = ((x0.max(0.0) as usize).min(i.w - 1), (y0.max(0.0) as usize).min(i.h - 1));
    let (cw, ch) = ((x1.round() as usize).clamp(x0 + 1, i.w) - x0, (y1.round() as usize).clamp(y0 + 1, i.h) - y0);
    let px = (y0..y0 + ch).flat_map(|y| i.px[(y * i.w + x0) * 3..][..cw * 3].iter().copied()).collect();
    Ok(Rgb { w: cw, h: ch, px }.sized(w, h))
}

fn draw(app: &App, mut items: Vec<Value>, long_edge: f64, dark: bool) -> Res<Rgb> {
    let [mut x0, mut y0, mut x1, mut y1] = items.iter().map(bounds).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    (x0, y0, x1, y1) = (x0 - MARGIN, y0 - MARGIN, x1 + MARGIN, y1 + MARGIN);
    let (w, mut h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let k = (long_edge / w.max(h)).min((MAX_PIXELS / (w * h)).sqrt());
    // Frames' titles: readable on the page, however large it is.
    let title = (15.0 * k).max(0.012 * w.max(h) * k);
    if items.iter().any(|i| i["kind"] == "frame") {
        y0 -= title * 1.8 / k;
        h += title * 1.8 / k;
    }
    let (page, ink, dim, frame, edge) =
        if dark { ([30, 30, 32], [245, 245, 247], [152, 152, 157], [44, 44, 46], [72, 72, 74]) } else { ([255; 3], [29, 29, 31], [110, 110, 115], [242, 242, 247], [216, 216, 220]) };
    let mut p = Page::new((w * k).round().max(1.0) as u32, (h * k).round().max(1.0) as u32, page)?;
    let at = |x: f64, y: f64| (((x - x0) * k) as f32, ((y - y0) * k) as f32);
    let k = k as f32;
    items.sort_by(|a, b| num(&a["z"]).total_cmp(&num(&b["z"])).then_with(|| a["id"].as_str().cmp(&b["id"].as_str())));
    for i in &items {
        let d = &i["data"];
        let text = d["text"].as_str().unwrap_or("");
        let (l, t) = at(num(&i["x"]), num(&i["y"]));
        let (r, b) = at(num(&i["x"]) + num(&i["w"]), num(&i["y"]) + num(&i["h"]));
        let bx = [l, t, r.max(l + 1.0), b.max(t + 1.0)];
        match i["kind"].as_str().unwrap_or("") {
            "frame" => {
                p.shape(rounded(bx, (14.0 * k).min(28.0)), Some(solid(frame)), Some((solid(edge), k.max(1.0))));
                p.text(l + 2.0, t - title as f32 * 0.45, d["title"].as_str().unwrap_or(""), title as f32, true, dim);
            }
            "photo" => {
                let (w, h) = ((bx[2] - l).round().max(1.0) as u32, (bx[3] - t).round().max(1.0) as u32);
                match photo(app, i["photo_id"].as_str().unwrap_or(""), &d["crop"], w as usize, h as usize) {
                    Ok(img) => {
                        let mut m = Pixmap::new(w, h).ok_or("a photo is too large".to_string())?;
                        for (o, s) in m.data_mut().chunks_exact_mut(4).zip(img.px.chunks_exact(3)) {
                            o.copy_from_slice(&[s[0], s[1], s[2], 255]);
                        }
                        p.px.draw_pixmap(l.round() as i32, t.round() as i32, m.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                    }
                    // One missing photo doesn't sink the page.
                    Err(e) => {
                        eprintln!("engine: board export: {e}");
                        p.shape(rounded(bx, 0.0), Some(solid(edge)), None);
                    }
                }
            }
            "note" => {
                p.shape(rounded([bx[0] + 2.0 * k, bx[1] + 4.0 * k, bx[2] + 2.0 * k, bx[3] + 4.0 * k], 3.0 * k), Some([0, 0, 0, 40]), None);
                p.shape(rounded(bx, 3.0 * k), Some(solid(colour(&d["color"], [255, 214, 10]))), None);
                let size = 18.0 * k;
                let mut y = t + 10.0 * k + size;
                for line in p.wrapped(text, size, bx[2] - l - 24.0 * k) {
                    if y > bx[3] - 6.0 * k {
                        break;
                    }
                    p.text(l + 12.0 * k, y, &line, size, false, [29, 29, 31]);
                    y += size * 1.25;
                }
            }
            "text" => {
                let size = d["size"].as_f64().unwrap_or(28.0) as f32 * k;
                for (n, line) in text.split('\n').enumerate() {
                    p.text(l, t + size * (1.0 + 1.3 * n as f32), line, size, true, colour(&d["color"], ink));
                }
            }
            "shape" => {
                let c = colour(&d["color"], [10, 132, 255]);
                let path = if d["shape"] == "ellipse" { Rect::from_ltrb(bx[0], bx[1], bx[2], bx[3]).and_then(PathBuilder::from_oval) } else { rounded(bx, (6.0 * k).min(20.0)) };
                p.shape(path, Some([c[0], c[1], c[2], 42]), Some((solid(c), (2.0 * k).max(1.0))));
            }
            "arrow" => {
                let v: Vec<(f32, f32)> = points(d).iter().take(2).map(|p| at(p.0, p.1)).collect();
                if let [a, b] = v[..] {
                    let c = Some(solid(colour(&d["color"], ink)));
                    p.shape(lines(&v, false), None, c.map(|c| (c, (2.5 * k).max(1.0))));
                    let turn = (b.1 - a.1).atan2(b.0 - a.0);
                    let side = |s: f32| (b.0 + (turn + s).cos() * 12.0 * k, b.1 + (turn + s).sin() * 12.0 * k);
                    p.shape(lines(&[b, side(2.65), side(-2.65)], true), c, None);
                }
            }
            "pen" => {
                let v: Vec<(f32, f32)> = points(d).iter().map(|q| at(num(&i["x"]) + q.0, num(&i["y"]) + q.1)).collect();
                if v.len() >= 2 {
                    p.shape(lines(&v, false), None, Some((solid(colour(&d["color"], [255, 55, 95])), (d["width"].as_f64().unwrap_or(3.0) as f32 * k).max(1.0))));
                }
            }
            _ => {}
        }
    }
    Ok(Rgb { w: p.px.width() as usize, h: p.px.height() as usize, px: p.px.data().chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect() })
}

/// A page with one JPEG on it, at 150 dpi.
fn pdf(i: &Rgb) -> Res<Vec<u8>> {
    let jpg = codec::jpeg(i, 92, false)?;
    let (w, h) = (i.w as f64 * 72.0 / 150.0, i.h as f64 * 72.0 / 150.0);
    let draw = format!("q {w:.2} 0 0 {h:.2} 0 0 cm /I Do Q");
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut at = Vec::new();
    let mut add = |out: &mut Vec<u8>, head: String, stream: Option<&[u8]>| {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{head}\n", at.len()).bytes());
        if let Some(s) = stream {
            out.extend(b"stream\n");
            out.extend(s);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    };
    add(&mut out, "<</Type/Catalog/Pages 2 0 R>>".into(), None);
    add(&mut out, "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(), None);
    add(&mut out, format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w:.2} {h:.2}]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>"), None);
    add(&mut out, format!("<</Length {}>>", draw.len()), Some(draw.as_bytes()));
    add(&mut out, format!("<</Type/XObject/Subtype/Image/Width {}/Height {}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode/Length {}>>", i.w, i.h, jpg.len()), Some(&jpg));
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).bytes());
    at.iter().for_each(|a| out.extend(format!("{a:010} 00000 n \n").bytes()));
    out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", at.len() + 1).bytes());
    Ok(out)
}

/// `?format=png|jpg|pdf&long_edge=…&theme=light|dark&frame=…`
pub fn r_export(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = boards::get(app, rq.id("id")?, None)?;
    let mut items: Vec<Value> = b["items"].as_array().into_iter().flatten().filter(|i| i["deleted"] != true).cloned().collect();
    let mut name = b["name"].as_str().unwrap_or("").to_string();
    if let Some(f) = rq.q("frame").filter(|f| !f.is_empty()) {
        let Some(root) = items.iter().find(|i| i["id"] == f && i["kind"] == "frame") else { return bad(422, "no such frame on the board") };
        name = root["data"]["title"].as_str().unwrap_or(&name).to_string();
        let mut inside: HashSet<String> = HashSet::from([f.to_string()]);
        loop {
            let more: Vec<String> = items.iter().filter(|i| i["parent"].as_str().is_some_and(|p| inside.contains(p))).filter_map(|i| i["id"].as_str()).filter(|i| !inside.contains(*i)).map(str::to_string).collect();
            if more.is_empty() {
                break;
            }
            inside.extend(more);
        }
        items.retain(|i| i["id"].as_str().is_some_and(|i| inside.contains(i)));
    }
    if items.is_empty() {
        return bad(422, "the board is empty");
    }
    let i = draw(app, items, rq.q_int("long_edge", 64, 12000)?.unwrap_or(4000) as f64, rq.q("theme") == Some("dark"))?;
    let (data, mime, ext) = match rq.q("format").unwrap_or("png") {
        "pdf" => (pdf(&i)?, "application/pdf", "pdf"),
        "jpg" | "jpeg" => (codec::jpeg(&i, 92, true)?, "image/jpeg", "jpg"),
        "png" => {
            let mut v = Vec::new();
            image::write_buffer_with_format(&mut std::io::Cursor::new(&mut v), &i.px, i.w as u32, i.h as u32, image::ExtendedColorType::Rgb8, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            (v, "image/png", "png")
        }
        _ => return bad(422, "format must be png, jpg or pdf"),
    };
    let name: String = Path::new(&name).to_string_lossy().chars().filter(|c| !"/\\:*?\"<>|".contains(*c)).collect();
    download(data, mime, &format!("{}.{ext}", if name.trim().is_empty() { "Board" } else { name.trim() }))
}
