//! Every picture the engine makes from a photo, cached on disk under names that change when
//! the picture would: previews, thumbnails, edited previews, film prints, full renders.

use crate::codec::{self, Rgb};
use crate::config::{PNG_CACHE_BYTES, PREVIEW_LONG_EDGE, PREVIEW_QUALITY, THUMB_QUALITY};
use crate::http::{bad, Res};
use crate::raw::{self, LensInfo, Pixels, Space};
use crate::recipe::{self, FILM_VERSION, PIPELINE_VERSION, THUMB_VERSION};
use crate::{edits, media, App};
use p3k_render::film::{auto_exposure_ev, print_stage, render_recipe, FilmPipeline, LinearImage};
use p3k_render::{lut::Lut, overlay, resize, sharpen, Image};
use rayon::prelude::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

/// Bounds how much memory decodes take at once.
pub struct Slots(Mutex<usize>, Condvar);
pub struct Slot<'a>(&'a Slots);
impl Slots {
    pub fn new(n: usize) -> Slots {
        Slots(Mutex::new(n), Condvar::new())
    }
    pub fn take(&self) -> Slot<'_> {
        let mut g = self.1.wait_while(self.0.lock().unwrap(), |n| *n == 0).unwrap();
        *g -= 1;
        Slot(self)
    }
}
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *self.0 .0.lock().unwrap() += 1;
        self.0 .1.notify_one();
    }
}

/// The photo being drawn.
#[derive(Clone, Debug)]
pub struct Photo {
    pub id: String,
    pub path: PathBuf,
    pub kind: String,
    pub duration: Option<f64>,
    pub capture_dt: Option<String>,
}

impl Photo {
    fn is_raw(&self) -> bool {
        self.kind == "raw"
    }

    fn lens(&self) -> Option<LensInfo> {
        let m = media::read_exif(&self.path);
        let focal = m.focal_mm.filter(|f| *f > 0.0)? as f32;
        if m.make.is_empty() || m.model.is_empty() {
            return None;
        }
        Some(LensInfo { make: m.make, model: m.model, lens: m.lens.unwrap_or_default(), focal, aperture: m.fnumber.filter(|a| *a > 0.0).unwrap_or(8.0) as f32 })
    }

    /// The finished picture itself, or a video's poster frame.
    fn finished(&self) -> Result<Rgb, String> {
        if self.kind == "video" {
            codec::video_poster(&self.path, 4096, self.duration)
        } else {
            codec::open(&self.path)
        }
    }

    /// 8-bit display-encoded frame.
    fn display8(&self, half: bool) -> Result<Rgb, String> {
        if !self.is_raw() {
            return self.finished();
        }
        let d = raw::decode(&self.path, half, 8, Space::Display)?;
        let Pixels::U8(px) = d.px else { return Err("unexpected depth".into()) };
        Ok(Rgb { w: d.w, h: d.h, px: raw::correct(px, d.w, d.h, self.lens().as_ref()) })
    }

    /// Float frame from 16 bits, display-encoded or linear ProPhoto.
    fn float(&self, half: bool, space: Space) -> Result<(usize, usize, Vec<[f32; 3]>), String> {
        if !self.is_raw() {
            let i = self.finished()?;
            let i = i.float();
            let px = if space == Space::Linear { i.px.par_iter().map(|p| to_prophoto(*p)).collect() } else { i.px };
            return Ok((i.w, i.h, px));
        }
        let d = raw::decode(&self.path, half, 16, space)?;
        let Pixels::U16(px) = d.px else { return Err("unexpected depth".into()) };
        let f: Vec<f32> = px.par_iter().map(|v| *v as f32 / 65535.0).collect();
        drop(px);
        let f = raw::correct(f, d.w, d.h, self.lens().as_ref());
        Ok((d.w, d.h, f.par_chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()))
    }
}

/// sRGB-encoded → linear ProPhoto (D50, Bradford).
fn to_prophoto(p: [f32; 3]) -> [f32; 3] {
    const M: [[f32; 3]; 3] = [[0.529_345_9, 0.330_072_8, 0.140_581_24], [0.098_374_4, 0.873_461_1, 0.028_164_702], [0.016_883_187, 0.117_672_466, 0.865_444_24]];
    let l = p.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    M.map(|r| (r[0] * l[0] + r[1] * l[1] + r[2] * l[2]).max(0.0))
}

/// The preview's size for a frame: the long edge at 2048, sizes cut (not rounded), so crops
/// made on it line up in every base.
fn preview_size(w: usize, h: usize) -> (usize, usize) {
    let long = w.max(h);
    if long <= PREVIEW_LONG_EDGE {
        return (w, h);
    }
    let s = PREVIEW_LONG_EDGE as f64 / long as f64;
    ((w as f64 * s) as usize, (h as f64 * s) as usize)
}

fn touch(p: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(p) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Oldest files out until the folder fits.
fn trim(dir: &Path, limit: u64, keep: impl Fn(&Path) -> bool) {
    let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok().map(|m| (m.modified().ok(), m.len(), e.path()))).collect();
    let mut total: u64 = v.iter().map(|f| f.1).sum();
    v.sort();
    for (_, size, p) in v {
        if total <= limit {
            break;
        }
        if !keep(&p) && std::fs::remove_file(&p).is_ok() {
            total -= size;
        }
    }
}

/// The newest `keep` files whose name passes stay.
fn keep_newest(dir: &Path, keep: usize, pass: impl Fn(&str) -> bool) {
    let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| pass(&e.file_name().to_string_lossy())).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    v.sort_by(|a, b| b.cmp(a));
    for (_, p) in v.into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}

fn overlay_file(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let base = Path::new(name).file_name()?;
    dirs.iter().map(|d| d.join(base)).find(|p| p.is_file())
}

impl App {
    // ---------------------------------------------------------------- names

    pub fn preview_file(&self, id: &str) -> PathBuf {
        self.cfg.sub("previews").join(format!("{id}.jpg"))
    }
    pub fn thumb_file(&self, id: &str, size: u32) -> PathBuf {
        self.cfg.sub("thumbs").join(format!("{id}-{size}-v{THUMB_VERSION}.webp"))
    }
    pub fn edited_thumb_file(&self, id: &str, edited_at: f64, size: u32) -> PathBuf {
        self.cfg.sub("edited_thumbs").join(format!("{id}-{}-{size}-p{PIPELINE_VERSION}t{THUMB_VERSION}.webp", edited_at as i64))
    }
    /// The thumbnail the grid shows.
    pub fn grid_thumb(&self, id: &str, edited_at: Option<f64>, size: u32) -> PathBuf {
        edited_at.map_or_else(|| self.thumb_file(id, size), |t| self.edited_thumb_file(id, t, size))
    }

    // ---------------------------------------------------------------- bases

    /// The unsharpened preview every edit starts from.
    pub fn ensure_preview(&self, p: &Photo) -> Res<PathBuf> {
        let out = self.preview_file(&p.id);
        if out.exists() {
            return Ok(out);
        }
        let _s = self.decodes.take();
        if out.exists() {
            return Ok(out);
        }
        let i = p.display8(true)?;
        let (w, h) = preview_size(i.w, i.h);
        codec::write_atomic(&out, &codec::jpeg(&i.sized(w, h), PREVIEW_QUALITY, true)?)?;
        self.db.conn()?.execute("UPDATE photos SET preview_ready=1 WHERE id=?", [&p.id])?;
        Ok(out)
    }

    /// The preview as shown for an unedited photo: capture-sharpened when it is a RAW.
    pub fn ensure_display(&self, p: &Photo) -> Res<PathBuf> {
        let base = self.ensure_preview(p)?;
        if !p.is_raw() {
            return Ok(base);
        }
        let out = self.cfg.sub("previews").join(format!("{}-d1.jpg", p.id));
        if !out.exists() {
            let mut i = codec::decode_bytes(&std::fs::read(&base)?)?;
            sharpen::capture(&mut i.px, i.w, i.h);
            codec::write_atomic(&out, &codec::jpeg(&i, PREVIEW_QUALITY, false)?)?;
        }
        Ok(out)
    }

    fn ensure_png(&self, p: &Photo, dir: &str, space: Space) -> Res<PathBuf> {
        let out = self.cfg.sub(dir).join(format!("{}.png", p.id));
        if out.exists() {
            touch(&out);
            return Ok(out);
        }
        let _s = self.decodes.take();
        if out.exists() {
            return Ok(out);
        }
        let (w, h, mut px) = p.float(true, space)?;
        let (ow, oh) = preview_size(w, h);
        if (ow, oh) != (w, h) {
            px = resize::resample_f32(&px, w, h, ow, oh);
        }
        let v: Vec<u16> = px.par_iter().flat_map_iter(|c| c.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)).collect();
        let linear = space == Space::Linear;
        codec::write_atomic(&out, &codec::png16(ow, oh, &v, linear, linear)?)?;
        trim(&self.cfg.sub(dir), PNG_CACHE_BYTES, |p| p == out);
        Ok(out)
    }

    /// The film simulation's input: the preview's frame, scene-linear ProPhoto.
    pub fn ensure_linear(&self, p: &Photo) -> Res<PathBuf> {
        self.ensure_png(p, "previews_linear", Space::Linear)
    }
    /// The preview at 16 bits, for editors that render live.
    pub fn ensure_base16(&self, p: &Photo) -> Res<PathBuf> {
        self.ensure_png(p, "previews16", Space::Display)
    }

    // ---------------------------------------------------------------- renders

    pub fn lut(&self, name: &str) -> Res<Arc<Lut>> {
        if let Some((_, l)) = self.luts.lock().unwrap().iter().find(|(n, _)| n == name) {
            return Ok(l.clone());
        }
        let Some(p) = self.lut_path(name) else { return bad(404, format!("lut not found: {name}")) };
        let l = Arc::new(Lut::from_png(&std::fs::read(p)?).or_else(|e| bad(422, format!("invalid lut: {e}")))?);
        let mut c = self.luts.lock().unwrap();
        c.insert(0, (name.to_string(), l.clone()));
        c.truncate(8);
        Ok(l)
    }

    /// A LUT by its name relative to a luts folder; never outside of it.
    pub fn lut_path(&self, name: &str) -> Option<PathBuf> {
        self.cfg.luts_dirs.iter().find_map(|d| {
            let base = d.canonicalize().ok()?;
            let p = base.join(name).canonicalize().ok()?;
            (p.starts_with(&base) && p.is_file() && media::ext(&p) == "png").then_some(p)
        })
    }

    pub fn overlay_path(&self, kind: &str, name: &str) -> Option<PathBuf> {
        overlay_file(if kind == "leaks" { &self.cfg.leaks_dirs } else { &self.cfg.borders_dirs }, name)
    }

    fn linear_at(&self, p: &Photo, long_edge: Option<usize>, half: bool) -> Res<LinearImage> {
        let lin = match long_edge {
            Some(le) if le <= PREVIEW_LONG_EDGE => LinearImage::from_png(&std::fs::read(self.ensure_linear(p)?)?)?,
            _ => {
                let _s = self.decodes.take();
                let (w, h, px) = p.float(half || long_edge.is_some_and(|l| l <= 3000), Space::Linear)?;
                LinearImage { w, h, px }
            }
        };
        let Some(le) = long_edge.filter(|le| lin.w.max(lin.h) > *le) else { return Ok(lin) };
        let s = le as f64 / lin.w.max(lin.h) as f64;
        let (w, h) = (((lin.w as f64 * s).round() as usize).max(1), ((lin.h as f64 * s).round() as usize).max(1));
        Ok(LinearImage { w, h, px: resize::resample_f32(&lin.px, lin.w, lin.h, w, h) })
    }

    fn film_slot(&self, long_edge: Option<usize>) -> Slot<'_> {
        if long_edge.is_some_and(|l| l <= PREVIEW_LONG_EDGE) { self.film_small.take() } else { self.film_full.take() }
    }

    /// The recipe applied (tone, colour, geometry), before sharpening and overlays, at
    /// `long_edge` (None: full size, or half of it with `half`).
    fn apply(&self, p: &Photo, r: &Value, long_edge: Option<usize>, half: bool) -> Res<Image> {
        let t = recipe::typed(r);
        if recipe::has_film(r) {
            let _s = self.film_slot(long_edge);
            let lin = self.linear_at(p, long_edge, half)?;
            let ev = auto_exposure_ev(&lin.px, lin.w, lin.h);
            // An unknown stock (made by a newer version) renders without the film.
            if let Some(i) = render_recipe(&lin, 0, &t, ev, &mut FilmPipeline::default()) {
                return Ok(i);
            }
        }
        let lut = t.lut.as_ref().map(|l| self.lut(&l.name)).transpose()?;
        let base = match long_edge {
            Some(le) if le <= PREVIEW_LONG_EDGE => codec::decode_bytes(&std::fs::read(self.ensure_preview(p)?)?)?.fit(le).float(),
            Some(le) => {
                let _s = self.decodes.take();
                p.display8(false)?.fit(le).float()
            }
            None => {
                let _s = self.decodes.take();
                let (w, h, px) = p.float(half, Space::Display)?;
                Image { w, h, px }
            }
        };
        Ok(p3k_render::render(&base, &t, lut.as_deref()))
    }

    /// Sharpening, then light leak, border and date stamp.
    fn finish(&self, i: &mut Rgb, p: &Photo, r: &Value) {
        let t = recipe::typed(r);
        sharpen::output(&mut i.px, i.w, i.h, t.sharpening);
        let asset = |kind: &str, name: &str| self.overlay_path(kind, name).and_then(|p| std::fs::read(p).ok()).and_then(|b| overlay::Rgba8::from_png(&b));
        if let Some(name) = &t.light_leak {
            if let Some(l) = asset("leaks", name) {
                let base = name.rsplit('/').next().unwrap_or(name);
                overlay::light_leak(&mut i.px, i.w, i.h, &l, t.light_leak_amount, &overlay::leak_params(&p.id, base));
            }
        }
        if let Some(b) = t.film_border.as_ref().and_then(|n| asset("borders", n)) {
            overlay::film_border(&mut i.px, i.w, i.h, &b);
        }
        if t.date_stamp {
            use chrono::Datelike;
            let d = chrono::Local::now().date_naive();
            let text = overlay::stamp_text(t.date_stamp_text.as_deref(), p.capture_dt.as_deref(), (d.year(), d.month(), d.day()));
            overlay::date_stamp(&mut i.px, i.w, i.h, &text, p3k_render::overlay::STAMP_FONT);
        }
    }

    /// A recipe at preview size, cached by its hash.
    pub fn preview_edit(&self, p: &Photo, r: &Value, long_edge: usize) -> Res<Vec<u8>> {
        let dir = self.cfg.sub("edited_previews");
        let out = (long_edge <= PREVIEW_LONG_EDGE).then(|| dir.join(format!("{}-{}-{long_edge}.jpg", p.id, recipe::hash(r))));
        if let Some(b) = out.as_ref().and_then(|o| std::fs::read(o).ok()) {
            return Ok(b);
        }
        let mut i = Rgb::from_float(&self.apply(p, r, Some(long_edge), false)?);
        self.finish(&mut i, p, r);
        let b = codec::jpeg(&i, 90, false)?;
        if let Some(o) = out {
            codec::write_atomic(&o, &b)?;
            let (pre, post) = (format!("{}-", p.id), format!("-{long_edge}.jpg"));
            keep_newest(&dir, 3, |n| n.starts_with(&pre) && n.ends_with(&post));
        }
        Ok(b)
    }

    /// The photo as it looks now, at preview size.
    pub fn current_preview(&self, p: &Photo, long_edge: usize) -> Res<Vec<u8>> {
        match edits::get(self, &p.id)? {
            Some(e) => self.preview_edit(p, &e.recipe, long_edge),
            None => Ok(std::fs::read(self.ensure_display(p)?)?),
        }
    }

    /// The finished full-quality JPEG (`export` in the recipe sets size and quality), and its size.
    pub fn render_full(&self, p: &Photo, r: &Value) -> Res<(Vec<u8>, usize, usize)> {
        let t = recipe::typed(r);
        let le = t.export.long_edge.map(|l| l as usize);
        // Half-size decodes look the same well below their size and take a third of the time.
        let mut i = Rgb::from_float(&self.apply(p, r, None, le.is_some_and(|l| l <= 2500))?);
        if let Some(le) = le {
            i = i.fit(le);
        }
        self.finish(&mut i, p, r);
        Ok((codec::jpeg_export(&i, t.export.quality)?, i.w, i.h))
    }

    /// [`App::render_full`] of the photo's own recipe, kept until the recipe changes.
    pub fn rendered(&self, p: &Photo, r: &Value) -> Res<(Vec<u8>, usize, usize)> {
        let dir = self.cfg.sub("renders");
        let (jpg, meta) = (dir.join(format!("{}.jpg", p.id)), dir.join(format!("{}.json", p.id)));
        let hash = recipe::hash(r);
        if let Some(m) = std::fs::read(&meta).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(|m| m["recipe_hash"] == hash.as_str()) {
            if let Ok(b) = std::fs::read(&jpg) {
                return Ok((b, m["width"].as_u64().unwrap_or(0) as usize, m["height"].as_u64().unwrap_or(0) as usize));
            }
        }
        let (b, w, h) = self.render_full(p, r)?;
        codec::write_atomic(&jpg, &b)?;
        let m = json!({"photo_id": p.id, "recipe_hash": hash, "rendered_at": crate::db::now(), "width": w, "height": h, "size_bytes": b.len()});
        codec::write_atomic(&meta, m.to_string().as_bytes())?;
        // What the phone keeps stays, however old: it would only be rendered again.
        let phone: std::collections::HashSet<String> = self.db.conn()?.prepare("SELECT photo_id FROM sync_items")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        trim(&dir, 8 << 30, |f| f == jpg || f.file_stem().is_some_and(|s| phone.contains(&*s.to_string_lossy())));
        Ok((b, w, h))
    }

    /// The film stage alone (see p3k_render::film::print_stage), for editors that run the
    /// print-side sliders themselves.
    pub fn film_print(&self, p: &Photo, r: &Value, long_edge: usize, png: bool) -> Res<Vec<u8>> {
        let dir = self.cfg.sub("film_prints");
        let out = dir.join(format!("{}-{}.{}", p.id, recipe::print_hash(r, long_edge), if png { "png" } else { "jpg" }));
        if let Ok(b) = std::fs::read(&out) {
            touch(&out);
            return Ok(b);
        }
        let _s = self.film_slot(Some(long_edge));
        let lin = self.linear_at(p, Some(long_edge), false)?;
        let ev = auto_exposure_ev(&lin.px, lin.w, lin.h);
        let Some(i) = print_stage(&lin, 0, &recipe::typed(r), ev, &mut FilmPipeline::default()) else { return bad(422, "unknown film stock or paper") };
        let b = if png {
            let v: Vec<u16> = i.px.iter().flat_map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)).collect();
            codec::png16(i.w, i.h, &v, false, true)?
        } else {
            codec::jpeg(&Rgb::from_float(&i), 95, false)?
        };
        codec::write_atomic(&out, &b)?;
        let pre = format!("{}-", p.id);
        keep_newest(&dir, 6, |n| n.starts_with(&pre));
        trim(&dir, 1 << 30, |p| p == out);
        Ok(b)
    }

    /// The photo on another stock, uncropped, as a square tile.
    pub fn film_tile(&self, p: &Photo, mut r: Value, stock: &str, size: usize) -> Res<Vec<u8>> {
        if p3k_render::film::film(stock).is_none() {
            return bad(422, "unknown film stock");
        }
        if r["film"].is_null() {
            r["film"] = json!({"stock": stock});
        } else if r["film"]["stock"] != stock {
            r["film"]["stock"] = json!(stock);
            r["film"]["paper"] = Value::Null;
        }
        r["crop"] = json!({});
        r["straighten"] = json!(0.0);
        let r = recipe::normalize(&r)?;
        let key = &recipe::sha_hex(format!("{}:{size}:film{FILM_VERSION}:{}", p.id, recipe::py_json(&r)).as_bytes())[..24];
        let dir = self.cfg.sub("film_tiles");
        let out = dir.join(format!("{key}.jpg"));
        if let Ok(b) = std::fs::read(&out) {
            return Ok(b);
        }
        let i = Rgb::from_float(&self.apply(p, &r, Some(size), false)?);
        let s = i.w.min(i.h);
        let (x0, y0) = ((i.w - s) / 2, (i.h - s) / 2);
        let px = (y0..y0 + s).flat_map(|y| i.px[(y * i.w + x0) * 3..(y * i.w + x0 + s) * 3].iter().copied()).collect();
        let b = codec::jpeg(&Rgb { w: s, h: s, px }, 85, false)?;
        codec::write_atomic(&out, &b)?;
        trim(&dir, 256 << 20, |p| p == out);
        Ok(b)
    }

    /// Two crops of a photo at 1:1 (small DNGs: before and after denoising) with its tone and
    /// colour, none of its geometry. Very dark ones are brightened alike, by the returned EV:
    /// noise that can't be seen can't be judged.
    pub fn loupe(&self, p: &Photo, r: &Value, crops: [&Path; 2], frame_long: usize) -> Res<([Vec<u8>; 2], f64)> {
        let mut r = r.clone();
        (r["rotation"], r["straighten"], r["crop"], r["vignette_amount"]) = (json!(0), json!(0.0), json!({}), json!(0.0));
        let mut t = recipe::typed(&recipe::normalize(&r)?);
        let mut imgs: Vec<Image> = Vec::new();
        let mut boost = 0.0;
        let floats = |f: &Path, s: Space| -> Res<(usize, usize, Vec<[f32; 3]>)> {
            let d = raw::decode(f, false, 16, s)?;
            let Pixels::U16(px) = d.px else { return bad(500, "unexpected depth") };
            Ok((d.w, d.h, px.chunks_exact(3).map(|c| [c[0], c[1], c[2]].map(|v| v as f32 / 65535.0)).collect()))
        };
        if let (true, Some(f)) = (recipe::has_film(&r), t.film.as_mut()) {
            let whole = LinearImage::from_png(&std::fs::read(self.ensure_linear(p)?)?)?;
            let ev = auto_exposure_ev(&whole.px, whole.w, whole.h);
            let scale = f.format_mm;
            for c in crops {
                let (w, h, px) = floats(c, Space::Linear)?;
                // Grain and halation as large as in the whole frame.
                if let Some(f) = t.film.as_mut() {
                    f.format_mm = scale * w.max(h) as f32 / frame_long.max(1) as f32;
                }
                imgs.extend(render_recipe(&LinearImage { w, h, px }, 0, &t, ev, &mut FilmPipeline::default()));
            }
        }
        if imgs.len() < 2 {
            let lut = t.lut.as_ref().map(|l| self.lut(&l.name)).transpose()?;
            let v = crops.iter().map(|c| floats(c, Space::Display).map(|(w, h, px)| Image { w, h, px })).collect::<Res<Vec<_>>>()?;
            let mut m: Vec<f32> = p3k_render::render(&v[1], &t, lut.as_deref()).px.iter().map(|c| (c[0] + c[1] + c[2]) / 3.0).collect();
            let mid = m.len() / 2;
            let med = *m.select_nth_unstable_by(mid, f32::total_cmp).1 as f64;
            if med < 0.18 {
                boost = (((0.35 / med.max(1e-3)).log2() * 0.85).clamp(0.0, 5.0 - t.exposure as f64) * 3.0).round() / 3.0;
                t.exposure = (t.exposure + boost as f32).min(5.0);
            }
            imgs = v.iter().map(|i| p3k_render::render(i, &t, lut.as_deref())).collect();
        }
        let mut out = imgs.iter().map(|i| {
            let mut i = Rgb::from_float(i);
            sharpen::output(&mut i.px, i.w, i.h, t.sharpening);
            codec::jpeg(&i, 92, false)
        });
        let mut next = || out.next().unwrap_or_else(|| Err("no picture".into()));
        Ok(([next()?, next()?], boost))
    }

    /// The photo's recipe with a LUT at full strength, small.
    pub fn lut_preview(&self, p: &Photo, mut r: Value, lut: &str, size: usize) -> Res<PathBuf> {
        r["lut"] = json!({"name": lut, "amount": 1.0});
        r["film"] = Value::Null;
        let r = recipe::normalize(&r)?;
        let dir = self.cfg.sub("lut_previews").join(&p.id);
        std::fs::create_dir_all(&dir)?;
        let out = dir.join(format!("{}-{size}-{}.webp", lut.replace(['/', ' '], "_"), &recipe::hash(&r)[..12]));
        if !out.exists() {
            let mut i = Rgb::from_float(&self.apply(p, &r, Some(size), false)?);
            sharpen::output(&mut i.px, i.w, i.h, recipe::typed(&r).sharpening);
            codec::write_atomic(&out, &codec::webp(&i, THUMB_QUALITY)?)?;
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- thumbnails

    pub fn ensure_thumb(&self, p: &Photo, size: u32) -> Res<PathBuf> {
        let out = self.thumb_file(&p.id, size);
        if out.exists() {
            return Ok(out);
        }
        let i = if p.is_raw() {
            let base = self.ensure_preview(p)?;
            let mut i = codec::decode_bytes(&std::fs::read(base)?)?.fit(size as usize);
            sharpen::capture(&mut i.px, i.w, i.h);
            i
        } else {
            let _s = self.decodes.take();
            let i = if p.kind == "video" { codec::video_poster(&p.path, size as usize, p.duration)? } else { codec::open(&p.path)? };
            i.fit(size as usize)
        };
        codec::write_atomic(&out, &codec::webp(&i, THUMB_QUALITY)?)?;
        self.db.conn()?.execute("UPDATE photos SET thumb_ready=1 WHERE id=?", [&p.id])?;
        Ok(out)
    }

    pub fn ensure_edited_thumb(&self, p: &Photo, size: u32) -> Res<PathBuf> {
        let Some(e) = edits::get(self, &p.id)? else { return bad(404, "no saved edit") };
        let out = self.edited_thumb_file(&p.id, e.updated_at, size);
        if out.exists() {
            return Ok(out);
        }
        let base = self.ensure_thumb(p, size)?;
        let i = if recipe::has_film(&e.recipe) {
            self.apply(p, &e.recipe, Some(size as usize), false)?
        } else {
            let t = recipe::typed(&e.recipe);
            // a LUT that went away: the thumbnail without it
            let lut = t.lut.as_ref().and_then(|l| self.lut(&l.name).ok());
            p3k_render::render(&codec::decode_bytes(&std::fs::read(base)?)?.float(), &t, lut.as_deref())
        };
        codec::write_atomic(&out, &codec::webp(&Rgb::from_float(&i), THUMB_QUALITY)?)?;
        let (pre, post) = (format!("{}-", p.id), format!("-{size}-p{PIPELINE_VERSION}t{THUMB_VERSION}.webp"));
        keep_newest(&self.cfg.sub("edited_thumbs"), 3, |n| n.starts_with(&pre) && n.ends_with(&post));
        Ok(out)
    }

    /// Every cached picture of a photo that left the library.
    pub fn forget_images(&self, id: &str) {
        let (dash, dot) = (format!("{id}-"), format!("{id}."));
        for d in ["thumbs", "edited_thumbs", "previews", "previews16", "previews_linear", "edited_previews", "film_prints", "renders"] {
            for e in std::fs::read_dir(self.cfg.cache_dir.join(d)).into_iter().flatten().flatten() {
                let n = e.file_name();
                let n = n.to_string_lossy();
                if n.starts_with(&dash) || n.starts_with(&dot) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let _ = std::fs::remove_dir_all(self.cfg.cache_dir.join("lut_previews").join(id));
    }

    // ---------------------------------------------------------------- measuring

    fn base_luma(&self, p: &Photo) -> Res<(Image, Vec<f32>)> {
        let i = codec::decode_bytes(&std::fs::read(self.ensure_preview(p)?)?)?.float();
        let l = i.px.par_iter().map(|c| luma(*c)).collect();
        Ok((i, l))
    }

    /// Suggested exposure, contrast, white balance, blacks and whites.
    pub fn auto(&self, p: &Photo) -> Res<Value> {
        let (i, mut l) = self.base_luma(p)?;
        l.par_sort_unstable_by(f32::total_cmp);
        let (low, high, mid) = (pct(&l, 1.0), pct(&l, 99.0), pct(&l, 50.0));
        let ev = (0.45 / mid.max(1e-3)).log2().clamp(-2.0, 2.0);
        let contrast = (0.5 * (0.95 - (high - low))).clamp(0.0, 0.6);
        let n = i.px.len().max(1) as f64;
        let s = i.px.iter().fold([0.0f64; 3], |a, c| [a[0] + c[0] as f64, a[1] + c[1] as f64, a[2] + c[2] as f64]).map(|v| v / n);
        let avg = ((s[0] + s[1] + s[2]) / 3.0).max(1e-3);
        let temp = ((5500.0 - 1100.0 * (s[0] - s[2]) / avg) as i64).clamp(2500, 9500);
        let tint = (-0.6 * (s[1] - (s[0] + s[2]) / 2.0) / avg).clamp(-0.5, 0.5);
        Ok(json!({"exposure": r2(ev), "contrast": r2(contrast), "wb_temp": temp, "wb_tint": r2(tint),
                  "blacks": r2((-low).clamp(-0.3, 0.0)), "whites": r2((1.0 - high).clamp(0.0, 0.3))}))
    }

    /// Suggested exposure and brightness only: midtones towards a target, highlights kept.
    pub fn auto_tone(&self, p: &Photo) -> Res<Value> {
        let (_, mut l) = self.base_luma(p)?;
        l.par_sort_unstable_by(f32::total_cmp);
        let s2l = |x: f64| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
        let l2s = |x: f64| if x <= 0.0031308 { x.max(0.0) * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
        const TARGET: f64 = 0.46;
        let (p50, p995) = (pct(&l, 50.0), pct(&l, 99.5));
        let naive = if p50 > 1e-3 { (TARGET / p50).log2() } else { 0.0 };
        let exposure = (naive * 0.45).min((0.94 / p995.max(1e-3)).log2()).clamp(-1.0, 1.5);
        // Exposure and gamma keep the order of values, so percentiles carry through them.
        let lift = |x: f64| l2s(s2l(x) * exposure.exp2());
        let mid = lift(p50);
        let mut b = if mid > 1e-3 && mid < 0.999 { (-(TARGET.ln() / mid.ln()).log2() / 0.7).clamp(-0.5, 0.85) } else { 0.0 };
        for _ in 0..20 {
            if b <= 0.0 || lift(p995).max(0.0).powf((-b * 0.7).exp2()) <= 0.97 {
                break;
            }
            b -= 0.05;
        }
        Ok(json!({"exposure": r2(exposure), "brightness": r2(b)}))
    }

    pub fn histogram(&self, p: &Photo, r: Option<&Value>, bins: usize) -> Res<Value> {
        let i = match r {
            Some(r) => self.apply(p, r, Some(PREVIEW_LONG_EDGE), false)?,
            None => self.base_luma(p)?.0,
        };
        let mut h = vec![vec![0u64; bins]; 4];
        let (mut hi, mut lo) = (0u64, 0u64);
        for c in &i.px {
            let c = c.map(|v| v.clamp(0.0, 1.0));
            let l = luma(c);
            for (k, v) in [c[0], c[1], c[2], l].into_iter().enumerate() {
                h[k][((v * bins as f32) as usize).min(bins - 1)] += 1;
            }
            hi += (l >= 0.99) as u64;
            lo += (l <= 0.01) as u64;
        }
        let pc = |n: u64| r2(100.0 * n as f64 / i.px.len().max(1) as f64);
        Ok(json!({"bins": bins, "r": h[0], "g": h[1], "b": h[2], "luma": h[3], "clipped_high_pct": pc(hi), "clipped_low_pct": pc(lo)}))
    }
}

fn luma(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}
fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
/// numpy.percentile (linear) of sorted values.
fn pct(sorted: &[f32], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let x = q / 100.0 * (sorted.len() - 1) as f64;
    let i = x.floor() as usize;
    let (a, b) = (sorted[i] as f64, sorted[(i + 1).min(sorted.len() - 1)] as f64);
    a + (b - a) * (x - i as f64)
}
