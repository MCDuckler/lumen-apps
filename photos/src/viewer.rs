//! The viewer: one photo filling the content area, zoomed out of its tile and back into it.
//!
//! What is shown sharpens in steps: the grid's thumbnail at once, then the photo as it looks with
//! its saved edit (P3K `edited_preview`, ~2–2.5k px). Neighbours are fetched ahead so stepping
//! through is instant. Scroll or Ctrl+scroll zooms around the pointer, drag pans, double-click
//! toggles fit / 100 %; left and right (keys, a horizontal swipe, a drag at fit) step with a
//! slide. The info pane (Ctrl+I) shows what the camera wrote, the file, and a histogram of the
//! edited look.

use crate::{api, layout::Rect, library, Photos};
use gpui::{
    div, img, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, RenderImage, ScrollDelta, ScrollEvent, Window,
};
use lumen_ui::{
    chrome,
    controls::{capsule, capsule_button, symbol, tip},
    theme::*,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const OPEN_S: f32 = 0.32;
const CLOSE_S: f32 = 0.26;
const SLIDE_S: f32 = 0.24;
const INFO_W: f32 = 300.;
/// The viewer's backdrop: near-black in light and dark mode alike (photos read best on it).
pub(crate) const VIEWER_BG: u32 = 0x0c0c0d;
/// Long edge asked of the server for edited photos (unedited ones come at their preview size).
const PREVIEW_PX: u32 = 2048;
/// Decoded previews kept (the current photo and its neighbours, a few back).
const KEEP: usize = 7;
/// Floating controls hide this long after the pointer last moved.
const IDLE: Duration = Duration::from_millis(2200);
/// The filmstrip's height and its tiles.
const STRIP_H: f32 = 78.;
const STRIP_TILE: f32 = 58.;

pub struct Viewer {
    pub id: String,
    pub pos: usize,
    t0: Instant,
    pub closing: Option<Instant>,
    /// The tile it opened from (content-area coords).
    from: Option<Rect>,
    pub zoom: f32,
    pan: (f32, f32),
    /// Stepping: when, which way (+1 next), the photo slid out.
    slide: Option<(Instant, f32, String)>,
    drag: Option<Drag>,
    swipe: f32,
    pub moved_at: Instant,
    pub info: bool,
    /// Culling: rating moves on to the next photo; the filmstrip shows everyone's marks.
    pub cull: bool,
    /// Culling only stops at photos without a rating yet.
    pub unrated_only: bool,
    pub strip: bool,
}

impl Viewer {
    pub fn reset_zoom(&mut self) {
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
    }
}

struct Drag {
    start: (f32, f32),
    pan0: (f32, f32),
    moved: bool,
}

pub struct Preview {
    stamp: Option<f64>,
    img: Arc<RenderImage>,
    /// Pixel size of the decoded image.
    size: (u32, u32),
    hist: Hist,
}

/// 64-bin histograms, each scaled to its own peak (0..1).
#[derive(Default, Clone)]
pub struct Hist {
    r: Vec<f32>,
    g: Vec<f32>,
    b: Vec<f32>,
}

impl Hist {
    /// The channels averaged (0..1 per bin).
    pub fn lum(&self) -> Vec<f32> {
        self.r.iter().zip(&self.g).zip(&self.b).map(|((r, g), b)| (r + g + b) / 3.0).collect()
    }

    /// From 64-bin counts per channel, each scaled to its inner peak (a peak at pure black or
    /// white would flatten the rest).
    pub fn from_bins(bins: &[[u32; 64]; 3]) -> Hist {
        let norm = |b: &[u32; 64]| {
            let peak = b[1..63].iter().copied().max().unwrap_or(1).max(1) as f32;
            b.iter().map(|&n| (n as f32 / peak).min(1.0)).collect::<Vec<_>>()
        };
        Hist { r: norm(&bins[0]), g: norm(&bins[1]), b: norm(&bins[2]) }
    }
}

#[derive(Default)]
pub struct Previews {
    map: HashMap<String, Preview>,
    order: Vec<String>,
    pending: HashSet<String>,
    /// Gave up on these (with the stamp asked for): not retried every frame.
    failed: HashMap<String, Option<f64>>,
}

impl Previews {
    /// The full preview for `id` at `stamp` has arrived (failed counts as arrived).
    /// The loaded preview's aspect (width / height), the truth when the catalog lacks sizes.
    pub fn aspect(&self, id: &str) -> Option<f32> {
        self.map.get(id).map(|p| p.size.0 as f32 / p.size.1.max(1) as f32)
    }
    pub fn ready(&self, id: &str, stamp: Option<f64>) -> bool {
        self.map.get(id).is_some_and(|p| p.stamp == stamp) || self.failed.get(id) == Some(&stamp)
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn lerp(a: Rect, b: Rect, t: f32) -> Rect {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Rect { x: m(a.x, b.x), y: m(a.y, b.y), w: m(a.w, b.w), h: m(a.h, b.h) }
}

/// The largest rect of aspect `a` inside `area`, centred.
pub(crate) fn contain(a: f32, area: Rect) -> Rect {
    let (w, h) = if area.w / area.h.max(1.0) > a { (area.h * a, area.h) } else { (area.w, area.w / a) };
    Rect { x: area.x + (area.w - w) / 2.0, y: area.y + (area.h - h) / 2.0, w, h }
}

/// Decodes a preview, scales it to at most `max` px and measures its histogram (of the pixels
/// the viewer shows: the edited look).
pub fn decode_preview(bytes: &[u8], max: u32) -> Option<(Arc<RenderImage>, (u32, u32), Hist)> {
    let im = image::load_from_memory(bytes).ok()?;
    let im = if im.width().max(im.height()) > max { im.thumbnail(max, max) } else { im };
    let mut rgba = im.into_rgba8();
    let mut bins = [[0u32; 64]; 3];
    for (i, p) in rgba.pixels().enumerate() {
        if i % 3 == 0 {
            for c in 0..3 {
                bins[c][(p.0[c] >> 2) as usize] += 1;
            }
        }
    }
    let hist = Hist::from_bins(&bins);
    let size = (rgba.width(), rgba.height());
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2);
    }
    Some((Arc::new(RenderImage::new([image::Frame::new(rgba)])), size, hist))
}

impl Photos {
    pub fn viewer_open(&self) -> bool {
        self.viewer.as_ref().is_some_and(|v| v.closing.is_none())
    }

    /// Opens the photo at `pos`, growing out of its tile.
    pub fn open_viewer(&mut self, pos: usize, cx: &mut Context<Self>) {
        let Some(it) = self.item_at(pos) else { return };
        let id = it.id.clone();
        let from = self.drawn.get(&id).copied();
        // a multi-selection comes back when the viewer closes
        self.sel_before_viewer = (self.sel.len() > 1).then(|| self.sel.clone());
        self.sel = HashSet::from([id.clone()]);
        self.cursor = Some(pos);
        self.viewer = Some(Viewer {
            id,
            pos,
            t0: Instant::now(),
            closing: None,
            from,
            zoom: 1.0,
            pan: (0.0, 0.0),
            slide: None,
            drag: None,
            swipe: 0.0,
            moved_at: Instant::now(),
            info: self.viewer_info,
            cull: false,
            unrated_only: false,
            strip: self.viewer_strip,
        });
        self.load_around(pos, cx);
        cx.notify();
    }

    /// Culling: one photo at a time from the keyboard cursor (or the first unrated one).
    pub fn open_cull(&mut self, cx: &mut Context<Self>) {
        if self.view.is_empty() || self.level != crate::Level::All {
            return;
        }
        if self.viewer.as_ref().is_some_and(|v| v.cull) {
            return self.close_viewer(cx);
        }
        let start = match &self.viewer {
            Some(v) => v.pos,
            None => self.cursor.unwrap_or_else(|| self.view.iter().position(|&i| self.lib.items[i].rating == 0).unwrap_or(0)),
        };
        if self.viewer.is_none() {
            self.open_viewer(start, cx);
        }
        if let Some(v) = self.viewer.as_mut() {
            v.cull = true;
            v.strip = true;
        }
        cx.notify();
    }

    /// After a rating while culling: on to the next photo (the next unrated one when asked).
    pub fn cull_advance(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref().filter(|v| v.cull && v.closing.is_none()) else { return };
        let (pos, only) = (v.pos, v.unrated_only);
        let next = (pos + 1..self.view.len()).find(|&p| !only || self.item_at(p).is_some_and(|i| i.rating == 0));
        match next {
            Some(n) => self.step_viewer(n as i32 - pos as i32, cx),
            None => self.toast(if only { "No unrated photos left" } else { "That was the last photo" }, false, cx),
        }
    }

    pub fn toggle_strip(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.viewer.as_mut() {
            v.strip = !v.strip;
            self.viewer_strip = v.strip;
            v.reset_zoom();
            cx.notify();
        }
    }

    pub fn toggle_unrated(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.viewer.as_mut().filter(|v| v.cull) {
            v.unrated_only = !v.unrated_only;
            let (on, pos) = (v.unrated_only, v.pos);
            let cur_rated = self.item_at(pos).is_some_and(|i| i.rating != 0);
            if on && cur_rated {
                self.cull_advance(cx);
            }
            cx.notify();
        }
    }

    /// Back to the grid: the photo shrinks into its tile (scrolled into view first).
    pub fn close_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(pos) = self.viewer.as_ref().filter(|v| v.closing.is_none()).map(|v| v.pos) else { return };
        self.end_edit(cx);
        self.reveal(pos);
        if let Some(v) = self.viewer.as_mut() {
            v.closing = Some(Instant::now());
        }
        if let Some(before) = self.sel_before_viewer.take() {
            let keep: HashSet<String> = before.into_iter().filter(|id| self.lib.get(id).is_some()).collect();
            if !keep.is_empty() {
                self.sel = keep;
            }
        }
        if self.board_active() {
            let photos = self.sel.clone();
            self.board_select_photos(&photos, cx);
        }
        cx.notify();
    }

    pub fn step_viewer(&mut self, dir: i32, cx: &mut Context<Self>) {
        let n = self.view.len();
        let Some(v) = self.viewer.as_ref().filter(|v| v.closing.is_none()) else { return };
        let next = v.pos as i64 + dir as i64;
        if next < 0 || next >= n as i64 {
            return;
        }
        let next = next as usize;
        let Some(id) = self.item_at(next).map(|i| i.id.clone()) else { return };
        let v = self.viewer.as_mut().unwrap();
        let old = std::mem::replace(&mut v.id, id.clone());
        v.pos = next;
        v.zoom = 1.0;
        v.pan = (0.0, 0.0);
        v.swipe = 0.0;
        v.slide = (!lumen_motion::reduced_motion()).then(|| (Instant::now(), dir.signum() as f32, old));
        self.sel = HashSet::from([id]);
        self.cursor = Some(next);
        self.anchor = Some(next);
        self.load_around(next, cx);
        if self.editor.is_some() {
            self.end_edit(cx);
            self.start_edit(cx);
        }
        cx.notify();
    }

    /// After the view changed (a photo trashed, rejected, hidden…): stay on the same photo, or
    /// take the one that moved into its place.
    pub fn sync_viewer(&mut self) {
        let Some(v) = self.viewer.as_mut() else { return };
        if let Some(p) = self.view.iter().position(|&i| self.lib.items[i].id == v.id) {
            v.pos = p;
            return;
        }
        if self.view.is_empty() {
            self.viewer = None;
            return;
        }
        let p = v.pos.min(self.view.len() - 1);
        let id = self.lib.items[self.view[p]].id.clone();
        v.pos = p;
        v.id = id.clone();
        v.zoom = 1.0;
        v.pan = (0.0, 0.0);
        v.from = None;
        self.sel = HashSet::from([id]);
        self.cursor = Some(p);
    }

    fn load_around(&mut self, pos: usize, cx: &mut Context<Self>) {
        for p in [pos, pos + 1, pos.wrapping_sub(1)] {
            if let Some(it) = self.item_at(p) {
                let (id, stamp, edited) = (it.id.clone(), it.edited_at, it.has_edit);
                self.load_preview(id, stamp, edited, cx);
            }
        }
    }

    pub(crate) fn load_preview(&mut self, id: String, stamp: Option<f64>, edited: bool, cx: &mut Context<Self>) {
        let have = self.previews.map.get(&id).is_some_and(|p| p.stamp == stamp);
        if !have && self.previews.failed.get(&id) == Some(&stamp) {
            return;
        }
        if have || !self.previews.pending.insert(id.clone()) {
            if have {
                // most recently used
                self.previews.order.retain(|k| *k != id);
                self.previews.order.push(id);
            }
            return;
        }
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let bytes = api::preview(&id2, PREVIEW_PX, if edited { stamp } else { None }).ok()?;
                    decode_preview(&bytes, 2560)
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.previews.pending.remove(&id);
                let Some((img, size, hist)) = got else {
                    t.previews.failed.insert(id, stamp);
                    return;
                };
                t.previews.failed.remove(&id);
                if let Some(old) = t.previews.map.insert(id.clone(), Preview { stamp, img, size, hist }) {
                    cx.drop_image(old.img, None);
                }
                t.previews.order.retain(|k| *k != id);
                t.previews.order.push(id);
                while t.previews.order.len() > KEEP {
                    let k = t.previews.order.remove(0);
                    if let Some(old) = t.previews.map.remove(&k) {
                        cx.drop_image(old.img, None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The sharpest image there is for `id` now.
    pub(crate) fn image_for(&mut self, id: &str, need_px: u32) -> Option<Arc<RenderImage>> {
        let it = self.lib.get(id)?.clone();
        if let Some(p) = self.previews.map.get(id).filter(|p| p.stamp == it.edited_at) {
            return Some(p.img.clone());
        }
        self.thumbs.get(&it, need_px)
    }

    // ------------------------------------------------------------------ zoom & pan

    /// The image area (content-area coords) and the photo's fit rect in it.
    /// The viewer covers the whole window (the sidebar too); coordinates stay the grid's
    /// (content area), so the stage starts left of 0 by the sidebar's width. The toolbar
    /// floats over the photo (it hides when idle); the photo leaves room for it, the filmstrip
    /// and the info panel only while they show.
    pub(crate) fn stage(&self) -> (Rect, Rect) {
        let vp = self.viewport.get();
        let side = vp.x;
        let strip = self.viewer.as_ref().is_some_and(|v| v.strip);
        let info = self.viewer.as_ref().is_some_and(|v| v.info);
        let edit = self.editor.is_some();
        let panel = if edit { crate::editor::PANEL_W + 20.0 } else if info { INFO_W + 20.0 } else { 0.0 };
        let area = Rect {
            x: -side,
            y: TOOLBAR_H,
            w: vp.w + side - panel,
            h: (vp.h - TOOLBAR_H - if strip { STRIP_H } else { 12.0 }).max(1.0),
        };
        // cropping: room around the photo for the handles
        let area = if self.cropping() { Rect { x: area.x + 28.0, y: area.y + 20.0, w: area.w - 56.0, h: area.h - 40.0 } } else { area };
        // editing: the rendered photo's shape (rotation and crop change it)
        let edited = self.editor.as_ref().and_then(|e| e.image()).map(|r| r.size.0 as f32 / r.size.1.max(1) as f32);
        let a = edited
            .or_else(|| self.viewer.as_ref().and_then(|v| self.previews.aspect(&v.id)))
            .or_else(|| self.viewer.as_ref().and_then(|v| self.lib.get(&v.id)).map(|i| i.aspect()))
            .unwrap_or(1.0);
        // print frame: the paper fits the stage, the photo sits inside its mat
        let mat = self.viewer_mat(area);
        let inner = Rect { x: area.x + mat, y: area.y + mat, w: (area.w - 2.0 * mat).max(1.0), h: (area.h - 2.0 * mat).max(1.0) };
        (area, contain(a, inner))
    }

    /// The viewer's mat width (0 without a frame, and while cropping).
    pub(crate) fn viewer_mat(&self, area: Rect) -> f32 {
        if self.cropping() {
            return 0.0;
        }
        self.frame.viewer_mat(area)
    }

    fn max_zoom(&self, scale: f32) -> f32 {
        let (_, fit) = self.stage();
        let px = self.viewer.as_ref().and_then(|v| self.previews.map.get(&v.id)).map(|p| p.size.0.max(p.size.1) as f32).unwrap_or(1024.0);
        // 2 screen pixels per image pixel at most; never less than 3x.
        (2.0 * px / (fit.w.max(fit.h) * scale)).max(3.0)
    }

    fn clamp_pan(&self, zoom: f32, pan: (f32, f32)) -> (f32, f32) {
        let (area, fit) = self.stage();
        let mx = ((fit.w * zoom - area.w) / 2.0).max(0.0);
        let my = ((fit.h * zoom - area.h) / 2.0).max(0.0);
        (pan.0.clamp(-mx, mx), pan.1.clamp(-my, my))
    }

    /// Zooms to `zoom` keeping the image point under `at` (content-area coords) in place.
    fn zoom_to(&mut self, zoom: f32, at: Option<(f32, f32)>, scale: f32, cx: &mut Context<Self>) {
        let max = self.max_zoom(scale);
        let (area, _) = self.stage();
        let Some(v) = self.viewer.as_ref() else { return };
        let z1 = zoom.clamp(1.0, max);
        let c = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        let p = at.unwrap_or(c);
        let q = (p.0 - c.0, p.1 - c.1);
        let u = ((q.0 - v.pan.0) / v.zoom, (q.1 - v.pan.1) / v.zoom);
        let pan = if z1 <= 1.0 { (0.0, 0.0) } else { self.clamp_pan(z1, (q.0 - u.0 * z1, q.1 - u.1 * z1)) };
        let v = self.viewer.as_mut().unwrap();
        v.zoom = z1;
        v.pan = pan;
        cx.notify();
    }

    pub fn viewer_zoom_by(&mut self, f: f32, window: &Window, cx: &mut Context<Self>) {
        let z = self.viewer.as_ref().map(|v| v.zoom).unwrap_or(1.0);
        self.zoom_to(z * f, None, window.scale_factor(), cx);
    }

    /// Fit ↔ 100 % (one preview pixel per screen pixel, or 2x when the preview is small).
    pub fn viewer_toggle_zoom(&mut self, at: Option<(f32, f32)>, window: &Window, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref() else { return };
        if v.zoom > 1.01 {
            self.zoom_to(1.0, None, window.scale_factor(), cx);
            return;
        }
        let (_, fit) = self.stage();
        let px = self.previews.map.get(&v.id).map(|p| p.size.0.max(p.size.1) as f32).unwrap_or(0.0);
        let one = px / (fit.w.max(fit.h) * window.scale_factor());
        let z = if one > 1.2 { one } else { 2.0 };
        self.zoom_to(z, at, window.scale_factor(), cx);
    }

    pub fn toggle_info(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.viewer.as_mut() {
            v.info = !v.info;
            self.viewer_info = v.info;
            v.zoom = 1.0;
            v.pan = (0.0, 0.0);
            cx.notify();
        }
    }

    fn local(&self, p: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        let vp = self.viewport.get();
        (f32::from(p.x) - vp.x, f32::from(p.y) - vp.y)
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(ev.position);
        let (dx, dy, lines) = match ev.delta {
            ScrollDelta::Lines(l) => (l.x * 40.0, l.y * 40.0, true),
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y), false),
        };
        let Some(v) = self.viewer.as_mut() else { return };
        v.moved_at = Instant::now();
        // A horizontal two-finger swipe at fit steps through the photos.
        if !lines && v.zoom <= 1.0 && dx.abs() > dy.abs() && !ev.modifiers.control {
            v.swipe += dx;
            if v.swipe.abs() > 140.0 {
                let dir = if v.swipe < 0.0 { 1 } else { -1 };
                v.swipe = 0.0;
                self.step_viewer(dir, cx);
            }
            return;
        }
        // Zoomed in, a plain touchpad scroll pans; the wheel (and Ctrl+scroll) zooms.
        if !lines && v.zoom > 1.0 && !ev.modifiers.control {
            let pan = (v.pan.0 + dx, v.pan.1 + dy);
            let z = v.zoom;
            let pan = self.clamp_pan(z, pan);
            self.viewer.as_mut().unwrap().pan = pan;
            cx.notify();
            return;
        }
        let f = (dy * 0.006).exp();
        let z = v.zoom * f;
        self.zoom_to(z, Some(at), window.scale_factor(), cx);
    }

    fn on_stage_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(ev.position);
        if self.stock_comparing() {
            if let Some(s) = self.stock_compare_hit(at) {
                self.stock_compare_pick(s, cx);
            }
            return;
        }
        // the split view's divider: drag it, not the photo
        if let Some(e) = self.editor.as_mut().filter(|e| e.split.is_some()) {
            if let Some((dx, left, w)) = e.split_at.get() {
                if (at.0 - dx).abs() <= 14.0 {
                    e.split_drag = Some((f32::from(ev.position.x) - (at.0 - left), w));
                    cx.notify();
                    return;
                }
            }
        }
        if ev.click_count >= 2 {
            self.viewer_toggle_zoom(Some(at), window, cx);
            return;
        }
        if let Some(v) = self.viewer.as_mut() {
            v.drag = Some(Drag { start: at, pan0: v.pan, moved: false });
        }
    }

    fn on_stage_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            if let Some((origin, w)) = e.split_drag {
                if ev.pressed_button != Some(MouseButton::Left) {
                    e.split_drag = None;
                } else {
                    e.split = Some(((f32::from(ev.position.x) - origin) / w.max(1.0)).clamp(0.0, 1.0));
                }
                cx.notify();
                return;
            }
        }
        let at = self.local(ev.position);
        let Some(v) = self.viewer.as_mut() else { return };
        let was_idle = v.moved_at.elapsed() > IDLE;
        v.moved_at = Instant::now();
        if was_idle {
            cx.notify();
        }
        schedule_idle_redraw(cx);
        if ev.pressed_button != Some(MouseButton::Left) {
            v.drag = None;
            return;
        }
        let Some(d) = v.drag.as_mut() else { return };
        let (dx, dy) = (at.0 - d.start.0, at.1 - d.start.1);
        if dx.abs() + dy.abs() > 3.0 {
            d.moved = true;
        }
        if v.zoom > 1.0 {
            let pan = (d.pan0.0 + dx, d.pan0.1 + dy);
            let z = v.zoom;
            let pan = self.clamp_pan(z, pan);
            self.viewer.as_mut().unwrap().pan = pan;
        } else {
            v.swipe = dx;
        }
        cx.notify();
    }

    fn on_stage_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut().filter(|e| e.split_drag.is_some()) {
            e.split_drag = None;
            cx.notify();
            return;
        }
        let Some(v) = self.viewer.as_mut() else { return };
        let drag = v.drag.take();
        let swipe = std::mem::take(&mut v.swipe);
        if v.zoom <= 1.0 && drag.is_some_and(|d| d.moved) && swipe.abs() > 80.0 {
            self.step_viewer(if swipe < 0.0 { 1 } else { -1 }, cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ drawing

    /// The viewer over the content area; None when closed (also ends a finished close).
    pub fn viewer_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The photo can change under the viewer (trashed, rejected): fetch what it shows now.
        let (cur, pos0) = self.viewer.as_ref().map(|v| (v.id.clone(), v.pos))?;
        let stamp = self.lib.get(&cur).and_then(|i| i.edited_at);
        if !self.previews.map.get(&cur).is_some_and(|p| p.stamp == stamp) && !self.previews.pending.contains(&cur) {
            self.load_around(pos0, cx);
        }
        let v = self.viewer.as_ref()?;
        let now = Instant::now();
        let (closing, t_open) = (v.closing, now.duration_since(v.t0).as_secs_f32() / OPEN_S);
        let t_close = closing.map(|c| now.duration_since(c).as_secs_f32() / CLOSE_S);
        if t_close.is_some_and(|t| t >= 1.0) {
            self.viewer = None;
            return None;
        }
        let (id, zoom, pan, from, info) = (v.id.clone(), v.zoom, v.pan, v.from, v.info);
        let slide = v.slide.clone().filter(|s| now.duration_since(s.0).as_secs_f32() < SLIDE_S);
        let swipe = if v.drag.as_ref().is_some_and(|d| d.moved) && zoom <= 1.0 { v.swipe } else { 0.0 };
        let idle = v.moved_at.elapsed() > IDLE;
        let item = self.lib.get(&id)?.clone();
        let (area, fit) = self.stage();
        let scale = window.scale_factor();

        // Where the photo is: its zoomed rect, or on its way from/to the tile.
        let c = (area.x + area.w / 2.0 + pan.0, area.y + area.h / 2.0 + pan.1);
        let target = Rect { x: c.0 - fit.w * zoom / 2.0 + swipe, y: c.1 - fit.h * zoom / 2.0, w: fit.w * zoom, h: fit.h * zoom };
        let (rect, backdrop) = match t_close {
            Some(t) => {
                let e = ease(t);
                let tile = self.drawn.get(&id).copied();
                match tile {
                    Some(tile) => (lerp(target, tile, e), 1.0 - e),
                    None => (target, 1.0 - e),
                }
            }
            None => {
                let e = ease(t_open);
                match from.filter(|_| t_open < 1.0) {
                    Some(f) => (lerp(f, target, e), e),
                    None => (target, e.max(if from.is_none() { 1.0 } else { 0.0 })),
                }
            }
        };
        let animating = t_open < 1.0 || t_close.is_some() || slide.is_some();
        let clip = t_open >= 1.0 && t_close.is_none();
        if animating {
            window.request_animation_frame();
        }
        let need = (rect.w.max(rect.h) * scale) as u32;
        let editing = self.editor.as_ref().is_some_and(|e| e.id == id) && closing.is_none();
        if editing {
            let _s = crate::perf::span("editor");
            self.edit_frame(window, cx);
        }
        let edit_img = self.editor.as_ref().filter(|_| editing).and_then(|e| e.image()).map(|r| r.img.clone());
        let main_img = edit_img.or_else(|| self.image_for(&id, need.min(512)));
        let mut layers: Vec<AnyElement> = Vec::new();
        let place = |img: Option<Arc<RenderImage>>, r: Rect| {
            div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .children(img.map(|i| img_el(i)))
                .into_any_element()
        };
        let mat = self.viewer_mat(area);
        let framed = |this: &mut Self, layers: &mut Vec<AnyElement>, pid: &str, img: Option<Arc<RenderImage>>, r: Rect, fit_w: f32| {
            // the mat scales with the photo (zoom, the open/close flight)
            let m = mat * r.w / fit_w.max(1.0);
            let stock = this.lib.get(pid).and_then(|i| i.film.clone());
            let (behind, above) = crate::frames::layers(this.frame, &mut this.frames, pid, stock.as_deref(), r, m, scale);
            layers.extend(behind);
            layers.push(place(img, r));
            layers.extend(above);
        };
        match &slide {
            Some((t0, dir, old)) => {
                let e = ease(now.duration_since(*t0).as_secs_f32() / SLIDE_S);
                let w = area.w;
                let old_img = self.image_for(old, 512);
                let old_a = self.lib.get(old).map(|i| i.aspect()).unwrap_or(1.0);
                let inner = Rect { x: area.x + mat, y: area.y + mat, w: (area.w - 2.0 * mat).max(1.0), h: (area.h - 2.0 * mat).max(1.0) };
                let old_fit = contain(old_a, inner);
                let old = old.clone();
                framed(self, &mut layers, &old, old_img, Rect { x: old_fit.x - dir * w * e, ..old_fit }, old_fit.w);
                framed(self, &mut layers, &id, main_img, Rect { x: rect.x + dir * w * (1.0 - e), ..rect }, fit.w);
            }
            None => framed(self, &mut layers, &id, main_img, rect, fit.w),
        }

        if editing && slide.is_none() && !self.cropping() {
            if let Some((s, before)) = self.editor.as_ref().and_then(|e| e.split.zip(e.before_img())) {
                self.split_layers(&mut layers, before, s, rect, area, cx);
            }
            if self.stock_cmp.is_some() {
                self.stock_compare_layers(&mut layers, area, fit.w / fit.h.max(1.0), window, cx);
            }
        } else if !editing && self.stock_cmp.is_some() {
            self.close_stock_compare(cx);
        }

        // what the photo is still waiting for: a pill over its corner
        let waiting: Option<&'static str> = if closing.is_some() || t_open < 1.0 {
            None
        } else if editing {
            let e = self.editor.as_ref();
            if e.is_some_and(|e| e.in_flight()) {
                window.request_animation_frame();
            }
            e.and_then(|e| e.waiting_for())
        } else {
            let fresh = self.previews.map.get(&id).is_some_and(|p| p.stamp == item.edited_at);
            let failed = self.previews.failed.get(&id) == Some(&item.edited_at);
            (!fresh && !failed).then_some(if item.edited_at.is_some() { "Rendering edit…" } else { "Loading…" })
        };
        if let Some(what) = waiting {
            layers.push(
                div()
                    .absolute()
                    .left(px(area.x + area.w - 190.0))
                    .top(px(area.y + 10.0))
                    .w(px(180.0))
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .px(px(10.))
                            .h(px(26.))
                            .rounded_full()
                            .bg(rgba(0x000000a0))
                            .text_size(px(11.))
                            .text_color(rgb(0xffffff))
                            .child(lumen_ui::controls::spinner(12., 0xffffff, window))
                            .child(what),
                    )
                    .into_any_element(),
            );
        }
        let entity_bg = rgb(VIEWER_BG);
        let side = self.viewport.get().x;
        let controls_hidden = idle && closing.is_none() && !editing && !self.viewer.as_ref().is_some_and(|v| v.cull);
        let toolbar = if editing { self.edit_toolbar(window, cx).into_any_element() } else { self.viewer_toolbar(&item, window, cx).into_any_element() };
        let strip_el = self.viewer.as_ref().filter(|v| v.strip && v.closing.is_none()).map(|_| ()).and_then(|_| self.filmstrip(area, controls_fade(t_open), window, cx));
        let controls_opacity = if closing.is_some() { 0.0 } else { ease(t_open) };
        let n = self.view.len();
        let pos = self.viewer.as_ref().map(|v| v.pos).unwrap_or(0);
        let arrows = !idle && closing.is_none() && zoom <= 1.0 && !self.cropping();
        let stage = div()
            .id("viewer-stage")
            .absolute()
            .left(px(area.x))
            .top(px(area.y))
            .w(px(area.w))
            .h(px(area.h))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_stage_down))
            .on_mouse_move(cx.listener(Self::on_stage_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_stage_up))
            .when(arrows && pos > 0, |d| {
                d.child(
                    float_button("v-prev", "go-previous")
                        .left(px(14.))
                        .top(px(area.h / 2.0 - 18.0))
                        .on_click(cx.listener(|this, _, _, cx| this.step_viewer(-1, cx))),
                )
            })
            .when(arrows && pos + 1 < n, |d| {
                d.child(
                    float_button("v-next", "go-next")
                        .right(px(14.))
                        .top(px(area.h / 2.0 - 18.0))
                        .on_click(cx.listener(|this, _, _, cx| this.step_viewer(1, cx))),
                )
            })
            .when(item.is_video() && closing.is_none(), |d| {
                let path = item.path.clone();
                d.child(
                    div()
                        .absolute()
                        .left(px(area.w / 2.0 - 34.0))
                        .top(px(area.h / 2.0 - 34.0))
                        .child(
                            div()
                                .id("v-play")
                                .size(px(68.))
                                .rounded_full()
                                .bg(rgba(0x000000a0))
                                .border_1()
                                .border_color(rgba(0xffffff40))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(symbol("media-playback-start", 28., 0xffffff))
                                .tooltip(tip("Play (in the video player)"))
                                .on_click(move |_, _, _| {
                                    if let Some(p) = &path {
                                        let _ = std::process::Command::new("xdg-open").arg(p).spawn();
                                    }
                                }),
                        ),
                )
            });
        let toolbar_opacity = controls_opacity * if controls_hidden { 0.0 } else { 1.0 };
        let content = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(side))
            .right_0()
            .child(if clip {
                // Open: the photo stays in its stage.
                div()
                    .absolute()
                    .left(px(area.x))
                    .top(px(0.))
                    .w(px(area.w + if editing { crate::editor::PANEL_W + 20.0 } else if info { INFO_W + 20.0 } else { 0.0 }))
                    .h(px(area.y + area.h + 12.0))
                    .overflow_hidden()
                    .child(div().absolute().left(px(-area.x)).top_0().size_full().children(layers))
            } else {
                div().absolute().inset_0().children(layers)
            })
            .child(stage)
            .when(editing && clip && self.cropping(), |d| d.child(self.crop_overlay(rect, cx)))
            .child(
                div()
                    .id("viewer-bar")
                    .absolute()
                    .top_0()
                    .left(px(area.x))
                    .right_0()
                    .h(px(TOOLBAR_H + 24.))
                    .opacity(toolbar_opacity)
                    .bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgba(0x000000b0), 0.), gpui::linear_color_stop(rgba(0x00000000), 1.)))
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if let Some(v) = this.viewer.as_mut() {
                            let was_idle = v.moved_at.elapsed() > IDLE;
                            v.moved_at = Instant::now();
                            if was_idle {
                                cx.notify();
                            }
                            schedule_idle_redraw(cx);
                        }
                    }))
                    .child(toolbar),
            )
            .when(info && closing.is_none() && !editing, |d| d.child(self.info_pane(&item, &id, area, cx)))
            .when(editing, |d| d.child(self.inspector(area, window, cx)))
            .children(strip_el);
        Some(
            div()
                .id("viewer")
                .absolute()
                .top_0()
                .bottom(px(-2. * INSET))
                .left(px(-side))
                .right_0()
                .occlude()
                .text_color(rgb(0xf5f5f7))
                .child(div().absolute().inset_0().bg(entity_bg).opacity(backdrop))
                .child(content)
                .into_any_element(),
        )
    }

    fn viewer_toolbar(&self, it: &library::Item, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::commands::tip_text;
        let info = self.viewer.as_ref().is_some_and(|v| v.info);
        let cull = self.viewer.as_ref().is_some_and(|v| v.cull);
        let unrated_only = self.viewer.as_ref().is_some_and(|v| v.unrated_only);
        let deleted = it.deleted_at.is_some();
        let rating = it.rating;
        chrome::toolbar()
            .child(div().pl(px(8.)).pr(px(4.)).child(chrome::traffic_lights(window)))
            .child(
                capsule("v-nav").child(
                    capsule_button("v-back", "go-previous", true, false)
                        .tooltip(tip("Back to the Library (Esc)"))
                        .on_click(cx.listener(|this, _, _, cx| this.close_viewer(cx))),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_shrink(1.)
                    .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).truncate().child(if cull { "Culling".to_string() } else { library::when_label(it.capture_dt.as_deref()) }))
                    .child(div().text_size(px(11.)).text_color(rgba(0xffffffa0)).truncate().child(if cull {
                        let unrated = self.view.iter().filter(|&&i| self.lib.items[i].rating == 0).count();
                        let pos = self.viewer.as_ref().map(|v| v.pos + 1).unwrap_or(0);
                        format!("{pos} of {} · {unrated} unrated · 1–5 rate · X reject · . favourite · U unrated only", crate::sidebar::group(self.view.len()))
                    } else {
                        let pos = self.viewer.as_ref().map(|v| v.pos + 1).unwrap_or(0);
                        format!("{} · {} of {}", it.filename, crate::sidebar::group(pos), crate::sidebar::group(self.view.len()))
                    })),
            )
            .child(div().flex_1())
            .when(cull, |d| {
                d.child(
                    capsule("v-cull").child(
                        div()
                            .id("v-unrated")
                            .h(px(32.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .when(unrated_only, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                            .child("Unrated Only")
                            .tooltip(tip(if unrated_only { "Show Every Photo (U)" } else { "Only Unrated Photos (U)" }))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_unrated(cx))),
                    ),
                )
            })
            .when(!deleted, |d| {
                d.child(
                    capsule("v-mark")
                        .child(
                            capsule_button("v-fav", "emblem-favorite", true, it.favorite)
                                .tooltip(tip(if it.favorite { "Unfavourite (.)" } else { "Favourite (.)" }))
                                .on_click(cx.listener(|this, _, w, cx| this.on_favorite(&crate::Favorite, w, cx))),
                        )
                        .child(
                            capsule_button("v-rate", if rating > 0 { "starred" } else { "non-starred" }, true, rating > 0)
                                .tooltip(tip(if rating > 0 { format!("Rated {} (0–5, X rejects)", "★".repeat(rating as usize)) } else { "Rate (0–5, X rejects)".to_string() }))
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.rate_menu(rating, ev.position, w, cx)
                                })),
                        ),
                )
            })
            .child(
                capsule("v-info").child(
                    capsule_button("v-info-btn", "dialog-information", true, info)
                        .tooltip(tip(tip_text(&crate::ToggleInfo)))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx))),
                ),
            )
            .when(!it.is_video() && !deleted, |d| {
                d.child(
                    lumen_ui::controls::button_prominent("v-edit", None, "Edit")
                        .tooltip(tip("Edit (E)"))
                        .on_click(cx.listener(|this, _, _, cx| this.start_edit(cx))),
                )
            })
            .child(
                capsule("v-more")
                    .child(
                        capsule_button("v-share", "document-send", true, false)
                            .tooltip(tip("Share"))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                this.share_menu(ev.position, w, cx)
                            })),
                    )
                    .child(
                        capsule_button("v-menu", "view-more-horizontal", true, false)
                            .tooltip(tip("More"))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                this.viewer_more_menu(ev.position, w, cx)
                            })),
                    ),
            )
            .child(
                capsule("v-del").child(if deleted {
                    capsule_button("v-restore", "view-refresh", true, false)
                        .tooltip(tip(tip_text(&crate::Restore)))
                        .on_click(cx.listener(|this, _, w, cx| this.on_restore(&crate::Restore, w, cx)))
                } else {
                    capsule_button("v-trash", "user-trash", true, false)
                        .tooltip(tip("Delete (Delete)"))
                        .on_click(cx.listener(|this, _, w, cx| this.on_trash(&crate::Trash, w, cx)))
                }),
            )
    }

    fn rate_menu(&mut self, rating: i32, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::commands::item;
        use lumen_ui::menu::Item as MenuItem;
        let items = vec![
            item(crate::Rate5).checked(rating == 5),
            item(crate::Rate4).checked(rating == 4),
            item(crate::Rate3).checked(rating == 3),
            item(crate::Rate2).checked(rating == 2),
            item(crate::Rate1).checked(rating == 1),
            MenuItem::Separator,
            item(crate::Rate0).checked(rating == 0),
            item(crate::Reject).checked(rating < 0),
        ];
        lumen_ui::menu::open(window, at, items, cx);
    }

    fn viewer_more_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::commands::{item, item_as};
        use lumen_ui::menu::Item as MenuItem;
        let Some(it) = self.viewer.as_ref().and_then(|v| self.lib.get(&v.id)).cloned() else { return };
        let strip = self.viewer.as_ref().is_some_and(|v| v.strip);
        let image = !it.is_video();
        let items = vec![
            item(crate::ToggleStrip).checked(strip),
            item(crate::ToggleZoom),
            MenuItem::Separator,
            item(crate::RotateLeft).enabled(image),
            item(crate::RotateRight).enabled(image),
            item(crate::CopyAdjustments).enabled(image),
            item(crate::PasteAdjustments).enabled(image && self.org.clipboard.is_some()),
            MenuItem::Separator,
            item(crate::AddToAlbum).enabled(!self.org.albums.is_empty()),
            self.add_to_board_menu(),
            item(crate::Keywords),
            item_as(if it.hidden { "Unhide" } else { "Hide" }, crate::Hide),
            MenuItem::Separator,
            item(crate::ShowInFiles),
            item(crate::OpenDefault),
            item(crate::EditInWeb).enabled(image),
        ];
        lumen_ui::menu::open(window, at, items, cx);
    }

    fn info_pane(&self, it: &library::Item, id: &str, area: Rect, cx: &mut Context<Self>) -> AnyElement {
        let dim = pal().text_dim;
        let row = |label: &str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(11.)).text_color(rgb(dim)).child(label.to_string()))
                .child(div().text_size(px(13.)).child(value))
        };
        let mut body: Vec<AnyElement> = Vec::new();
        body.push(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(it.filename.clone()))
                .child(div().text_size(px(12.)).text_color(rgb(dim)).child(library::when_label(it.capture_dt.as_deref())))
                .into_any_element(),
        );
        if let Some(h) = self.previews.map.get(id).map(|p| p.hist.clone()) {
            body.push(histogram(&h).into_any_element());
        }
        if let Some(m) = self.meta_section(it, cx) {
            body.push(m);
        }
        // rating: click a star to set it, the same star again to clear
        let rating = it.rating.max(0);
        body.push(
            div()
                .flex()
                .gap(px(2.))
                .children((1..=5).map(|n| {
                    div()
                        .id(("v-star", n as usize))
                        .text_size(px(17.))
                        .cursor_pointer()
                        .text_color(rgb(if n <= rating { pal().accent } else { pal().text_disabled }))
                        .child("★")
                        .on_click(cx.listener(move |this, _, _, cx| this.rate(if rating == n { 0 } else { n }, cx)))
                }))
                .when(it.rating < 0, |d| d.child(div().pl(px(8.)).text_size(px(12.)).text_color(rgb(pal().danger)).child("Rejected")))
                .into_any_element(),
        );
        if let Some(cam) = it.camera.clone().filter(|c| !c.is_empty()) {
            let mut v = cam;
            if let Some(l) = it.lens.clone().filter(|l| !l.is_empty()) {
                v = format!("{v}\n{l}");
            }
            body.push(row("Camera", v).into_any_element());
        }
        let ex = library::exposure_line(it);
        if !ex.is_empty() {
            body.push(row("Exposure", ex).into_any_element());
        }
        if !it.is_video() {
            let film = it.film.as_deref().map(|f| p3k_render::film::label(f).to_string()).unwrap_or_else(|| "None".into());
            body.push(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(row("Film Simulation", film))
                    .child(div().flex_1())
                    .child(lumen_ui::controls::button("v-film", None, "Change…").on_click(cx.listener(|this, ev: &gpui::ClickEvent, w, cx| {
                        let items = match this.film_menu(true) {
                            lumen_ui::menu::Item::Submenu { items, .. } => items,
                            m => vec![m],
                        };
                        lumen_ui::menu::open(w, ev.position(), items, cx);
                    })))
                    .into_any_element(),
            );
        }
        let mut size = String::new();
        if let (Some(w), Some(h)) = (it.w, it.h) {
            size = format!("{w} × {h} · {:.1} MP", (w as f64 * h as f64) / 1e6);
        }
        if let Some(bytes) = it.path.as_deref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()) {
            let b = if bytes >= 1_000_000 { format!("{:.1} MB", bytes as f64 / 1e6) } else { format!("{} KB", (bytes as f64 / 1e3).round().max(1.0)) };
            size = format!("{size}{}{b}", if size.is_empty() { "" } else { " · " });
        }
        if let Some(d) = it.duration {
            size = format!("{size} · {}", library::duration_label(d));
        }
        body.push(row("Size", size).into_any_element());
        let kind = match it.kind.as_str() {
            "raw" => "RAW",
            "video" => "Video",
            "screenshot" => "Screenshot",
            _ => "Image",
        };
        let lib = if it.source == "camera" { "Camera library" } else { "Pictures" };
        body.push(row("Kind", format!("{kind} · {lib}{}", if it.has_edit { " · Edited" } else { "" })).into_any_element());
        if let Some(path) = it.path.clone() {
            let dir = std::path::Path::new(&path).parent().map(|p| p.to_path_buf());
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(row("File", path))
                    .child(
                        lumen_ui::controls::button("v-reveal", Some("folder-open"), "Show in Files").on_click(move |_, _, _| {
                            if let Some(d) = &dir {
                                let bin = dirs::home_dir().map(|h| h.join(".local/bin/lumen-files")).filter(|p| p.exists());
                                let _ = std::process::Command::new(bin.as_deref().unwrap_or("lumen-files".as_ref())).arg(d).spawn();
                            }
                        }),
                    )
                    .into_any_element(),
            );
        }
        if let Some([lat, lon]) = it.gps {
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(row("Location", format!("{lat:.5}, {lon:.5}")))
                    .child(lumen_ui::controls::button("v-map", Some("go-jump"), "Open Map").on_click(move |_, _, _| {
                        let url = format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=15/{lat}/{lon}");
                        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
                    }))
                    .into_any_element(),
            );
        }
        div()
            .id("v-info-pane")
            .absolute()
            .top(px(area.y))
            .right(px(10.))
            .bottom(px(10.))
            .w(px(INFO_W))
            .text_color(rgb(pal().text))
            .bg(rgb(pal().popover_bg))
            .rounded(px(14.))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_lg()
            .overflow_y_scroll()
            .occlude()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .children(body)
            .into_any_element()
    }
}

fn controls_fade(t_open: f32) -> f32 {
    ease(t_open)
}

impl Photos {
    /// The filmstrip: the photos around the current one with their marks (stars, rejected,
    /// favourite); a click goes there.
    fn filmstrip(&mut self, area: Rect, opacity: f32, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pos = self.viewer.as_ref()?.pos;
        let n = self.view.len();
        let step = STRIP_TILE + 4.0;
        let fit = ((area.w - 24.0) / step).floor().max(1.0) as usize;
        let half = fit / 2;
        let first = pos.saturating_sub(half).min(n.saturating_sub(fit));
        let last = (first + fit).min(n);
        let scale = window.scale_factor();
        let mut tiles = Vec::new();
        for p in first..last {
            let Some(it) = self.item_at(p).cloned() else { continue };
            let img = self.thumbs.get(&it, (STRIP_TILE * scale) as u32);
            let current = p == pos;
            tiles.push(
                div()
                    .id(("strip", p))
                    .relative()
                    .flex_none()
                    .size(px(STRIP_TILE))
                    .rounded(px(5.))
                    .overflow_hidden()
                    .bg(rgba(pal().placeholder))
                    .cursor_pointer()
                    .when(it.rating < 0, |d| d.opacity(0.35))
                    .children(img.map(|i| img_el(i).rounded(px(5.))))
                    .when(current, |d| d.border_2().border_color(rgb(pal().accent)))
                    .when(it.rating > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(2.))
                                .left(px(3.))
                                .text_size(px(8.))
                                .text_color(rgb(0xffd60a))
                                .child("★".repeat(it.rating as usize)),
                        )
                    })
                    .when(it.rating < 0, |d| d.child(div().absolute().top(px(2.)).right(px(3.)).child(symbol("window-close", 11., pal().danger))))
                    .when(it.favorite, |d| d.child(div().absolute().top(px(2.)).left(px(3.)).child(symbol("emblem-favorite", 10., 0xffffff))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.viewer.as_ref().map(|v| v.pos).unwrap_or(p);
                        if p != cur {
                            this.step_viewer(p as i32 - cur as i32, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("filmstrip")
                .absolute()
                .left(px(area.x))
                .top(px(area.y + area.h))
                .w(px(area.w))
                .h(px(STRIP_H))
                .occlude()
                .opacity(opacity)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .children(tiles)
                .into_any_element(),
        )
    }
}

impl Photos {
    /// The original over the left part of the photo, a divider to drag, and labels.
    fn split_layers(&mut self, layers: &mut Vec<AnyElement>, before: Arc<RenderImage>, s: f32, rect: Rect, area: Rect, cx: &mut Context<Self>) {
        let dx = rect.x + rect.w * s;
        if let Some(e) = self.editor.as_ref() {
            e.split_at.set(Some((dx, rect.x, rect.w)));
        }
        let top = rect.y.max(area.y);
        let bottom = (rect.y + rect.h).min(area.y + area.h);
        layers.push(
            div()
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px((dx - rect.x).max(0.0)))
                .h(px(rect.h))
                .overflow_hidden()
                .child(div().absolute().left_0().top_0().w(px(rect.w)).h(px(rect.h)).child(img_el(before)))
                .into_any_element(),
        );
        let pill = |t: &'static str| {
            div().px(px(8.)).h(px(20.)).flex().items_center().rounded_full().bg(rgba(0x000000a0)).text_size(px(11.)).text_color(rgb(0xffffff)).child(t)
        };
        layers.push(div().absolute().left(px((dx - 70.0).max(area.x + 6.0))).top(px(top + 10.0)).child(pill("Before")).into_any_element());
        layers.push(div().absolute().left(px((dx + 10.0).min(area.x + area.w - 60.0))).top(px(top + 10.0)).child(pill("After")).into_any_element());
        let grab = 24.0;
        layers.push(
            div()
                .id("split-divider")
                .absolute()
                .left(px(dx - grab / 2.0))
                .top(px(top))
                .w(px(grab))
                .h(px((bottom - top).max(0.0)))
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .flex()
                .justify_center()
                .items_center()
                .child(div().absolute().left(px(grab / 2.0 - 1.0)).top_0().bottom_0().w(px(2.)).bg(rgb(0xffffff)))
                .child(div().size(px(22.)).rounded_full().bg(rgb(0xffffff)).shadow_md().flex().items_center().justify_center().text_size(px(11.)).text_color(rgb(0x202020)).child("⇆"))
                .into_any_element(),
        );
        if self.editor.as_ref().is_some_and(|e| e.split_drag.is_some()) {
            let entity = cx.entity();
            layers.push(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window: &mut Window, _| {
                        let e = entity.clone();
                        window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Capture {
                                return;
                            }
                            e.update(cx, |t, cx| {
                                let Some(ed) = t.editor.as_mut() else { return };
                                let Some((origin, w)) = ed.split_drag else { return };
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    ed.split_drag = None;
                                } else {
                                    ed.split = Some(((f32::from(ev.position.x) - origin) / w.max(1.0)).clamp(0.0, 1.0));
                                }
                                cx.notify();
                            });
                        });
                        let e = entity.clone();
                        window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Capture {
                                return;
                            }
                            e.update(cx, |t, cx| {
                                if let Some(ed) = t.editor.as_mut() {
                                    ed.split_drag = None;
                                }
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .size_full()
                .into_any_element(),
            );
        }
    }
}

fn img_el(i: Arc<RenderImage>) -> gpui::Img {
    img(i).size_full().object_fit(ObjectFit::Cover)
}

fn float_button(id: &'static str, sym: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .size(px(36.))
        .rounded_full()
        .bg(rgba(0x00000066))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(symbol(sym, 18., 0xffffff))
}

pub fn histogram(h: &Hist) -> impl IntoElement {
    const H: f32 = 70.;
    let bars = |v: &[f32], color: u32| {
        div().absolute().inset_0().flex().items_end().children(v.iter().map(move |&f| div().flex_1().h(px((f * H).max(0.5))).bg(rgba(color))))
    };
    div()
        .relative()
        .w_full()
        .h(px(H))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(rgba(0x00000040))
        .child(bars(&h.r, 0xff453a80))
        .child(bars(&h.g, 0x32d74b80))
        .child(bars(&h.b, 0x0a84ff80))
}

/// Photoshopper's web editor for this photo, in its window (for what Edit mode doesn't do yet:
/// overlays, looks, crop).
pub fn open_editor(id: &str) {
    let bin = dirs::home_dir().map(|h| h.join(".local/bin/photoshopper")).filter(|p| p.exists());
    let _ = std::process::Command::new(bin.as_deref().unwrap_or("photoshopper".as_ref())).arg(format!("/#/edit/{id}")).spawn();
}

/// One redraw after the floating controls' idle time (they fade out).
fn schedule_idle_redraw(cx: &mut Context<Photos>) {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(IDLE + Duration::from_millis(50)).await;
        let _ = this.update(cx, |t, cx| {
            if t.viewer.as_ref().is_some_and(|v| v.moved_at.elapsed() >= IDLE) {
                cx.notify();
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contain_fits() {
        let r = contain(1.5, Rect { x: 0., y: 50., w: 1000., h: 500. });
        assert_eq!((r.w, r.h), (750., 500.));
        assert_eq!((r.x, r.y), (125., 50.));
        let r = contain(2.0, Rect { x: 0., y: 0., w: 400., h: 400. });
        assert_eq!((r.w, r.h, r.y), (400., 200., 100.));
    }
    #[test]
    fn preview_hist() {
        let mut png = Vec::new();
        let im = image::RgbaImage::from_pixel(300, 200, image::Rgba([255, 128, 0, 255]));
        image::DynamicImage::ImageRgba8(im).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (_, size, h) = decode_preview(&png, 100).unwrap();
        assert_eq!(size, (100, 67));
        assert_eq!(h.g[32], 1.0);
        assert_eq!(h.r.len(), 64);
    }
}
