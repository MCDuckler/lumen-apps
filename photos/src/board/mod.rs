//! Boards: an endless canvas to lay photos out on and sort them by hand (Freeform-style).
//!
//! An album's own board follows its members (what isn't placed yet waits in the tray); a free
//! board holds photos from anywhere. P3K keeps boards (`/api/boards`), so every client sees
//! the same arrangement; this side holds the open board, sends item ops (last writer wins per
//! item, by op time) and folds in what other clients wrote.
//!
//! This file is the model: items, geometry, hit testing, reading order and auto layouts. No
//! gpui in here, so it is all unit-tested. `view.rs` draws it and handles the pointer.

pub mod view;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Long edge of a photo dropped onto a board (world units = pixels at 100 %).
pub const PHOTO_EDGE: f32 = 240.0;
pub const GAP: f32 = 16.0;
/// Room above a frame's top edge for its title (inside the frame: children start below).
pub const FRAME_PAD: f32 = 28.0;
pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Photo,
    Frame,
    Text,
    Note,
    Arrow,
    Shape,
    Pen,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Photo => "Photo",
            Kind::Frame => "Frame",
            Kind::Text => "Text",
            Kind::Note => "Note",
            Kind::Arrow => "Arrow",
            Kind::Shape => "Shape",
            Kind::Pen => "Drawing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    /// From two corners in any order.
    pub fn span(a: (f32, f32), b: (f32, f32)) -> R {
        R { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs() }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.right() && p.1 >= self.y && p.1 <= self.bottom()
    }
    pub fn contains_rect(&self, o: &R) -> bool {
        o.x >= self.x && o.y >= self.y && o.right() <= self.right() && o.bottom() <= self.bottom()
    }
    pub fn intersects(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn union(&self, o: &R) -> R {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        R { x, y, w: self.right().max(o.right()) - x, h: self.bottom().max(o.bottom()) - y }
    }
    pub fn inflate(&self, d: f32) -> R {
        R { x: self.x - d, y: self.y - d, w: self.w + 2.0 * d, h: self.h + 2.0 * d }
    }
}

/// One thing on a board. Geometry in world units; `data` holds what the kind needs:
/// photo `{crop?: [x0,y0,x1,y1]}`, frame `{title}`, text `{text, size, color}`, note
/// `{text, color}`, shape `{shape: rect|ellipse, color, fill}`, arrow `{pts: [[x,y],[x,y]],
/// from?, to?, color}` (absolute points), pen `{pts: [[x,y]…], color, width}` (relative to x,y).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    #[serde(default)]
    pub photo_id: Option<String>,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
    #[serde(default)]
    pub rot: f32,
    #[serde(default)]
    pub z: f32,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default = "empty_obj")]
    pub data: Value,
}

fn empty_obj() -> Value {
    json!({})
}

impl Item {
    pub fn rect(&self) -> R {
        R { x: self.x, y: self.y, w: self.w, h: self.h }
    }
    pub fn set_rect(&mut self, r: R) {
        self.x = r.x;
        self.y = r.y;
        self.w = r.w.max(1.0);
        self.h = r.h.max(1.0);
    }
    pub fn text(&self) -> &str {
        match self.kind {
            Kind::Frame => self.data["title"].as_str().unwrap_or(""),
            _ => self.data["text"].as_str().unwrap_or(""),
        }
    }
    pub fn set_text(&mut self, t: &str) {
        let key = if self.kind == Kind::Frame { "title" } else { "text" };
        self.data[key] = json!(t);
    }
    pub fn color(&self) -> Option<u32> {
        self.data["color"].as_str().and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
    }
    /// Arrow end points (world).
    pub fn arrow_pts(&self) -> Option<((f32, f32), (f32, f32))> {
        let p = self.data["pts"].as_array()?;
        let pt = |v: &Value| Some((v[0].as_f64()? as f32, v[1].as_f64()? as f32));
        Some((pt(p.first()?)?, pt(p.get(1)?)?))
    }
    /// Pen stroke points (world).
    pub fn pen_pts(&self) -> Vec<(f32, f32)> {
        self.data["pts"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| Some((self.x + v[0].as_f64()? as f32, self.y + v[1].as_f64()? as f32))).collect())
            .unwrap_or_default()
    }
    /// The photo's visible part (fractions of the image), if cropped on the board.
    pub fn crop(&self) -> Option<[f32; 4]> {
        let c = self.data["crop"].as_array()?;
        let v: Vec<f32> = c.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
        (v.len() == 4 && v[2] > v[0] && v[3] > v[1]).then(|| [v[0], v[1], v[2], v[3]])
    }
    /// Moves the item by (dx, dy); arrows carry their absolute points along.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
        if self.kind == Kind::Arrow {
            if let Some((a, b)) = self.arrow_pts() {
                self.data["pts"] = json!([[a.0 + dx, a.1 + dy], [b.0 + dx, b.1 + dy]]);
            }
        }
    }
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// A board as the server sends it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Board {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub album_id: Option<i64>,
    #[serde(default = "dots")]
    pub bg: String,
    #[serde(default)]
    pub camera: Option<Camera>,
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub items: Vec<Item>,
}

fn dots() -> String {
    "dots".into()
}

/// Top-left world point of the view and the zoom (screen px per world unit).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { x: -40.0, y: -40.0, zoom: 1.0 }
    }
}

impl Camera {
    pub fn to_screen(&self, p: (f32, f32)) -> (f32, f32) {
        ((p.0 - self.x) * self.zoom, (p.1 - self.y) * self.zoom)
    }
    pub fn to_world(&self, p: (f32, f32)) -> (f32, f32) {
        (p.0 / self.zoom + self.x, p.1 / self.zoom + self.y)
    }
    pub fn rect_to_screen(&self, r: R) -> R {
        let (x, y) = self.to_screen((r.x, r.y));
        R { x, y, w: r.w * self.zoom, h: r.h * self.zoom }
    }
    /// The world rect a viewport of `size` shows.
    pub fn visible(&self, size: (f32, f32)) -> R {
        R { x: self.x, y: self.y, w: size.0 / self.zoom, h: size.1 / self.zoom }
    }
    /// Zoom by `factor` keeping the world point under screen point `at` in place.
    pub fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        let w = self.to_world(at);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.x = w.0 - at.0 / self.zoom;
        self.y = w.1 - at.1 / self.zoom;
    }
    /// A camera showing `r` whole in a viewport of `size`, with a margin (zoom ≤ `max`).
    pub fn fit(r: R, size: (f32, f32), margin: f32, max: f32) -> Camera {
        let (vw, vh) = ((size.0 - 2.0 * margin).max(10.0), (size.1 - 2.0 * margin).max(10.0));
        let zoom = (vw / r.w.max(1.0)).min(vh / r.h.max(1.0)).clamp(MIN_ZOOM, max);
        let (cx, cy) = r.center();
        Camera { x: cx - size.0 / 2.0 / zoom, y: cy - size.1 / 2.0 / zoom, zoom }
    }
}

// ------------------------------------------------------------------ the open board

/// The open board's items, indexed. Draw order = `z`, then id.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub items: Vec<Item>,
    index: HashMap<String, usize>,
}

impl Model {
    pub fn new(mut items: Vec<Item>) -> Model {
        items.sort_by(|a, b| a.z.total_cmp(&b.z).then_with(|| a.id.cmp(&b.id)));
        let mut m = Model { items, index: HashMap::new() };
        m.reindex();
        m
    }
    fn reindex(&mut self) {
        self.index = self.items.iter().enumerate().map(|(i, it)| (it.id.clone(), i)).collect();
    }
    pub fn get(&self, id: &str) -> Option<&Item> {
        self.index.get(id).map(|&i| &self.items[i])
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Item> {
        let i = *self.index.get(id)?;
        Some(&mut self.items[i])
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn top_z(&self) -> f32 {
        self.items.iter().map(|i| i.z).fold(0.0, f32::max)
    }
    pub fn bottom_z(&self) -> f32 {
        self.items.iter().map(|i| i.z).fold(0.0, f32::min)
    }
    /// Sets an item to `state` (None = gone). Keeps the draw order.
    pub fn set(&mut self, id: &str, state: Option<Item>) {
        match (self.index.get(id).copied(), state) {
            (Some(i), Some(it)) => {
                let resort = self.items[i].z != it.z;
                self.items[i] = it;
                if resort {
                    self.resort();
                }
            }
            (Some(i), None) => {
                self.items.remove(i);
                self.reindex();
            }
            (None, Some(it)) => {
                let pos = self.items.partition_point(|o| o.z < it.z || (o.z == it.z && o.id < it.id));
                self.items.insert(pos, it);
                self.reindex();
            }
            (None, None) => {}
        }
    }
    pub fn resort(&mut self) {
        self.items.sort_by(|a, b| a.z.total_cmp(&b.z).then_with(|| a.id.cmp(&b.id)));
        self.reindex();
    }
    /// Photo ids on the board.
    pub fn photo_ids(&self) -> HashSet<String> {
        self.items.iter().filter_map(|i| i.photo_id.clone()).collect()
    }
    /// Item ids showing these photos.
    pub fn items_of_photos(&self, photos: &HashSet<String>) -> Vec<String> {
        self.items.iter().filter(|i| i.photo_id.as_ref().is_some_and(|p| photos.contains(p))).map(|i| i.id.clone()).collect()
    }
    /// What's under world point `p`, topmost first. Frames only count by their title strip
    /// (`title_h` world units above their top edge) or their edge (`edge` wide), so a drag
    /// inside a frame selects what's in it instead.
    pub fn hit(&self, p: (f32, f32), edge: f32, title_h: f32) -> Option<&Item> {
        self.items.iter().rev().find(|it| match it.kind {
            Kind::Frame => {
                let r = it.rect();
                let title = R { x: r.x, y: r.y - title_h, w: r.w.min(title_h * 12.0).max(title_h * 3.0), h: title_h };
                title.contains(p) || (r.inflate(edge).contains(p) && !r.inflate(-edge).contains(p))
            }
            Kind::Arrow => it.arrow_pts().is_some_and(|(a, b)| dist_to_segment(p, a, b) <= edge.max(4.0)),
            Kind::Pen => it.rect().inflate(edge).contains(p) && near_polyline(p, &it.pen_pts(), edge.max(4.0)),
            _ => it.rect().contains(p),
        })
    }
    /// Items whose rect lies inside `r` (frames only when entirely inside, like everything).
    pub fn inside(&self, r: &R) -> Vec<String> {
        self.items.iter().filter(|it| r.contains_rect(&it.rect())).map(|it| it.id.clone()).collect()
    }
    /// Items touched by `r` (a rubber band that only needs to touch).
    pub fn touching(&self, r: &R) -> Vec<String> {
        self.items.iter().filter(|it| it.kind != Kind::Frame && r.intersects(&it.rect())).map(|it| it.id.clone()).collect()
    }
    pub fn bounds(&self, ids: Option<&HashSet<String>>) -> Option<R> {
        self.items.iter().filter(|it| ids.is_none_or(|s| s.contains(&it.id))).map(|it| it.rect()).reduce(|a, b| a.union(&b))
    }
    /// Children of a frame (direct).
    pub fn children(&self, frame: &str) -> Vec<String> {
        self.items.iter().filter(|it| it.parent.as_deref() == Some(frame)).map(|it| it.id.clone()).collect()
    }
    /// Everything that moves with `ids`: the items and, for frames, their children (deep).
    pub fn with_children(&self, ids: &HashSet<String>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let mut stack: Vec<String> = ids.iter().cloned().collect();
        while let Some(id) = stack.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(it) = self.get(&id) {
                if it.kind == Kind::Frame {
                    stack.extend(self.children(&id));
                }
                out.push(id);
            }
        }
        out
    }
    /// The topmost frame that holds `r`'s centre (not `skip` or its descendants).
    pub fn frame_at(&self, r: &R, skip: &HashSet<String>) -> Option<String> {
        let c = r.center();
        self.items
            .iter()
            .rev()
            .filter(|f| f.kind == Kind::Frame && !skip.contains(&f.id))
            .find(|f| f.rect().contains(c) && f.rect().w * f.rect().h > r.w * r.h)
            .map(|f| f.id.clone())
    }
}

pub fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

fn near_polyline(p: (f32, f32), pts: &[(f32, f32)], d: f32) -> bool {
    pts.windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= d) || (pts.len() == 1 && dist_to_segment(p, pts[0], pts[0]) <= d)
}

/// A fresh item id (what the server takes: [A-Za-z0-9_-]).
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}{:04x}", t, std::process::id(), n & 0xffff)
}

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A photo item at `at` (its top-left), sized by aspect (w/h).
pub fn photo_item(photo_id: &str, aspect: f32, at: (f32, f32), z: f32) -> Item {
    let (w, h) = fit_edge(aspect, PHOTO_EDGE);
    Item { id: new_id(), kind: Kind::Photo, photo_id: Some(photo_id.to_string()), x: at.0, y: at.1, w, h, rot: 0.0, z, parent: None, data: json!({}) }
}

pub fn fit_edge(aspect: f32, edge: f32) -> (f32, f32) {
    let a = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.5 };
    if a >= 1.0 { (edge, edge / a) } else { (edge * a, edge) }
}

// ------------------------------------------------------------------ reading order

/// Items in reading order: rows top to bottom (items whose middles overlap in height share a
/// row), left to right in a row; a frame reads as one block and its children in their own
/// order right there. Returns item ids, frames included (filter for photos as needed).
pub fn reading_order(m: &Model) -> Vec<String> {
    fn level(m: &Model, parent: Option<&str>, out: &mut Vec<String>) {
        let mut ids: Vec<&Item> = m.items.iter().filter(|it| it.parent.as_deref() == parent && it.kind != Kind::Arrow && it.kind != Kind::Pen).collect();
        // children whose frame is gone read with the parent level
        if parent.is_none() {
            ids.extend(m.items.iter().filter(|it| it.parent.as_deref().is_some_and(|p| m.get(p).is_none_or(|f| f.kind != Kind::Frame))));
        }
        for row in rows(&ids) {
            for it in row {
                out.push(it.id.clone());
                if it.kind == Kind::Frame {
                    level(m, Some(&it.id), out);
                }
            }
        }
    }
    let mut out = Vec::new();
    level(m, None, &mut out);
    out
}

/// Frames with a title and photos (deep, in reading order, each once) that `want` takes.
/// Frames of the same name count as one.
pub fn titled_frames(m: &Model, want: impl Fn(&str) -> bool) -> Vec<(String, Vec<String>)> {
    let order = reading_order(m);
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for f in order.iter().filter(|id| want(id)).filter_map(|id| m.get(id)).filter(|f| f.kind == Kind::Frame) {
        let title = f.text().trim().to_string();
        let kids: HashSet<String> = m.with_children(&HashSet::from([f.id.clone()])).into_iter().collect();
        let photos: Vec<String> = order.iter().filter(|id| kids.contains(*id)).filter_map(|id| m.get(id)?.photo_id.clone()).collect();
        if title.is_empty() || photos.is_empty() {
            continue;
        }
        let at = match out.iter().position(|(t, _)| t.to_lowercase() == title.to_lowercase()) {
            Some(i) => i,
            None => {
                out.push((title, Vec::new()));
                out.len() - 1
            }
        };
        for p in photos {
            if !out[at].1.contains(&p) {
                out[at].1.push(p);
            }
        }
    }
    out
}

/// Groups items into rows (by vertical overlap of their middle half) and sorts each row by x.
fn rows<'a>(items: &[&'a Item]) -> Vec<Vec<&'a Item>> {
    let mut sorted: Vec<&Item> = items.to_vec();
    sorted.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut rows: Vec<(f32, f32, Vec<&Item>)> = Vec::new(); // (top, bottom of middles, items)
    for it in sorted {
        let (t, b) = (it.y + it.h * 0.25, it.y + it.h * 0.75);
        match rows.last_mut() {
            Some((rt, rb, v)) if t <= *rb && b >= *rt => {
                *rt = rt.min(t);
                *rb = rb.max(b);
                v.push(it);
            }
            _ => rows.push((t, b, vec![it])),
        }
    }
    rows.into_iter()
        .map(|(_, _, mut v)| {
            v.sort_by(|a, b| a.x.total_cmp(&b.x));
            v
        })
        .collect()
}

// ------------------------------------------------------------------ layouts

/// How "Arrange" lays photos out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrange {
    /// Same-size cells.
    Grid,
    /// Rows of equal height filling the width (like the library's justified grid).
    Rows,
    /// One stack per pile, slightly offset (a pile of prints).
    Pile,
}

/// Places `(id, aspect)` starting at `origin`, `width` wide. Returns the rects in input order.
pub fn arrange(items: &[(String, f32)], origin: (f32, f32), width: f32, edge: f32, how: Arrange) -> Vec<(String, R)> {
    let mut out = Vec::new();
    if items.is_empty() {
        return out;
    }
    match how {
        Arrange::Grid => {
            let cell = edge + GAP;
            let cols = ((width + GAP) / cell).floor().max(1.0) as usize;
            for (i, (id, a)) in items.iter().enumerate() {
                let (c, r) = ((i % cols) as f32, (i / cols) as f32);
                let (w, h) = fit_edge(*a, edge);
                let x = origin.0 + c * cell + (edge - w) / 2.0;
                let y = origin.1 + r * cell + (edge - h) / 2.0;
                out.push((id.clone(), R::new(x, y, w, h)));
            }
        }
        Arrange::Rows => {
            let row_h = edge * 0.75;
            let mut y = origin.1;
            let mut row: Vec<(String, f32)> = Vec::new();
            let mut row_w = 0.0;
            let flush = |row: &mut Vec<(String, f32)>, y: &mut f32, last: bool, out: &mut Vec<(String, R)>| {
                if row.is_empty() {
                    return;
                }
                let sum: f32 = row.iter().map(|(_, a)| a * row_h).sum();
                let gaps = GAP * (row.len() as f32 - 1.0);
                // a short last row keeps the natural height instead of blowing up
                let k = if last && sum + gaps < width { 1.0 } else { (width - gaps) / sum };
                let h = row_h * k;
                let mut x = origin.0;
                for (id, a) in row.drain(..) {
                    let w = a * h;
                    out.push((id, R::new(x, *y, w, h)));
                    x += w + GAP;
                }
                *y += h + GAP;
            };
            for (id, a) in items {
                let a = if a.is_finite() && *a > 0.0 { *a } else { 1.5 };
                row.push((id.clone(), a));
                row_w += a * row_h + GAP;
                if row_w - GAP >= width {
                    flush(&mut row, &mut y, false, &mut out);
                    row_w = 0.0;
                }
            }
            flush(&mut row, &mut y, true, &mut out);
        }
        Arrange::Pile => {
            for (i, (id, a)) in items.iter().enumerate() {
                let (w, h) = fit_edge(*a, edge);
                let k = (i % 12) as f32;
                // a gentle spiral of offsets: each print shows a corner of the one below
                let (dx, dy) = ((k * 1.7).sin() * 10.0 + k * 3.0, (k * 2.3).cos() * 8.0 + k * 2.0);
                out.push((id.clone(), R::new(origin.0 + dx + (edge - w) / 2.0, origin.1 + dy + (edge - h) / 2.0, w, h)));
            }
        }
    }
    out
}

/// A width for `n` photos so the result is roughly `ratio` (w/h) shaped.
pub fn natural_width(n: usize, edge: f32, ratio: f32) -> f32 {
    let cell = edge + GAP;
    let cols = ((n as f32 * ratio).sqrt().ceil()).max(1.0);
    cols * cell - GAP
}

/// Splits photos into groups and lays each group into a frame of its own, frames side by
/// side in rows. Returns (frame title, frame rect, [(id, rect)]).
pub fn arrange_groups(groups: &[(String, Vec<(String, f32)>)], origin: (f32, f32), edge: f32, max_row_w: f32) -> Vec<(String, R, Vec<(String, R)>)> {
    let mut out = Vec::new();
    let (mut x, mut y, mut row_h) = (origin.0, origin.1, 0.0f32);
    for (title, items) in groups {
        if items.is_empty() {
            continue;
        }
        let w = natural_width(items.len(), edge, 1.6).min(max_row_w);
        let placed = arrange(items, (0.0, 0.0), w, edge, Arrange::Grid);
        let inner = placed.iter().map(|(_, r)| *r).reduce(|a, b| a.union(&b)).unwrap_or_default();
        let fw = inner.right().max(edge) + 2.0 * GAP;
        let fh = inner.bottom() + 2.0 * GAP;
        if x > origin.0 && x + fw > origin.0 + max_row_w {
            x = origin.0;
            y += row_h + FRAME_PAD + GAP * 2.0;
            row_h = 0.0;
        }
        let frame = R::new(x, y, fw, fh);
        let items = placed.into_iter().map(|(id, r)| (id, R::new(r.x + x + GAP, r.y + y + GAP, r.w, r.h))).collect();
        out.push((title.clone(), frame, items));
        x += fw + GAP * 3.0;
        row_h = row_h.max(fh);
    }
    out
}

/// Where new things go: below everything there is (or at the origin on an empty board).
pub fn free_spot(m: &Model) -> (f32, f32) {
    match m.bounds(None) {
        Some(b) => (b.x, b.bottom() + FRAME_PAD + GAP * 3.0),
        None => (0.0, 0.0),
    }
}

// ------------------------------------------------------------------ snapping

/// A guide line to draw: vertical (x = v) or horizontal (y = v), from `a` to `b` along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guide {
    pub vertical: bool,
    pub v: f32,
    pub a: f32,
    pub b: f32,
}

/// Snaps a moving rect to the edges and centres of `others` within `tol` (world units).
/// Returns the offset to add and the guides that matched.
pub fn snap(moving: R, others: &[R], tol: f32) -> ((f32, f32), Vec<Guide>) {
    let xs = |r: &R| [r.x, r.x + r.w / 2.0, r.right()];
    let ys = |r: &R| [r.y, r.y + r.h / 2.0, r.bottom()];
    let mut best_x: Option<(f32, f32)> = None; // (delta, line)
    let mut best_y: Option<(f32, f32)> = None;
    for o in others {
        for mx in xs(&moving) {
            for ox in xs(o) {
                let d = ox - mx;
                if d.abs() <= tol && best_x.is_none_or(|(b, _)| d.abs() < b.abs()) {
                    best_x = Some((d, ox));
                }
            }
        }
        for my in ys(&moving) {
            for oy in ys(o) {
                let d = oy - my;
                if d.abs() <= tol && best_y.is_none_or(|(b, _)| d.abs() < b.abs()) {
                    best_y = Some((d, oy));
                }
            }
        }
    }
    let dx = best_x.map(|b| b.0).unwrap_or(0.0);
    let dy = best_y.map(|b| b.0).unwrap_or(0.0);
    let moved = R { x: moving.x + dx, y: moving.y + dy, ..moving };
    let mut guides = Vec::new();
    if let Some((_, line)) = best_x {
        let hits: Vec<&R> = others.iter().filter(|o| xs(o).iter().any(|v| (v - line).abs() < 0.5)).collect();
        let a = hits.iter().map(|o| o.y).fold(moved.y, f32::min);
        let b = hits.iter().map(|o| o.bottom()).fold(moved.bottom(), f32::max);
        guides.push(Guide { vertical: true, v: line, a, b });
    }
    if let Some((_, line)) = best_y {
        let hits: Vec<&R> = others.iter().filter(|o| ys(o).iter().any(|v| (v - line).abs() < 0.5)).collect();
        let a = hits.iter().map(|o| o.x).fold(moved.x, f32::min);
        let b = hits.iter().map(|o| o.right()).fold(moved.right(), f32::max);
        guides.push(Guide { vertical: false, v: line, a, b });
    }
    ((dx, dy), guides)
}

/// Align / distribute a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    CenterX,
    Right,
    Top,
    CenterY,
    Bottom,
    SpreadX,
    SpreadY,
}

/// New top-left corners for `rects` (in order) after aligning them.
pub fn align(rects: &[(String, R)], how: Align) -> Vec<(String, (f32, f32))> {
    let Some(b) = rects.iter().map(|(_, r)| *r).reduce(|a, b| a.union(&b)) else { return Vec::new() };
    let mut out: Vec<(String, (f32, f32))> = rects
        .iter()
        .map(|(id, r)| {
            let p = match how {
                Align::Left => (b.x, r.y),
                Align::CenterX => (b.x + (b.w - r.w) / 2.0, r.y),
                Align::Right => (b.right() - r.w, r.y),
                Align::Top => (r.x, b.y),
                Align::CenterY => (r.x, b.y + (b.h - r.h) / 2.0),
                Align::Bottom => (r.x, b.bottom() - r.h),
                Align::SpreadX | Align::SpreadY => (r.x, r.y),
            };
            (id.clone(), p)
        })
        .collect();
    if matches!(how, Align::SpreadX | Align::SpreadY) && rects.len() > 2 {
        let horiz = how == Align::SpreadX;
        let mut idx: Vec<usize> = (0..rects.len()).collect();
        idx.sort_by(|&a, &b| {
            let (ra, rb) = (&rects[a].1, &rects[b].1);
            if horiz { ra.x.total_cmp(&rb.x) } else { ra.y.total_cmp(&rb.y) }
        });
        let total: f32 = rects.iter().map(|(_, r)| if horiz { r.w } else { r.h }).sum();
        let span = if horiz { b.w } else { b.h };
        let gap = (span - total) / (rects.len() as f32 - 1.0);
        let mut at = if horiz { b.x } else { b.y };
        for i in idx {
            let r = rects[i].1;
            out[i].1 = if horiz { (at, r.y) } else { (r.x, at) };
            at += (if horiz { r.w } else { r.h }) + gap;
        }
    }
    out
}

// ------------------------------------------------------------------ sync

/// One write to send: the item's state after it (None = deleted) and when it was made.
#[derive(Debug, Clone)]
pub struct Pending {
    pub id: String,
    pub state: Option<Item>,
    pub ts: f64,
}

impl Pending {
    pub fn op(&self) -> Value {
        match &self.state {
            Some(it) => json!({"op": "put", "ts": self.ts, "item": it.to_json()}),
            None => json!({"op": "del", "ts": self.ts, "id": self.id}),
        }
    }
}

/// Folds a server copy into the open board: items with writes still on their way keep the
/// local state; everything else takes the server's. Returns the merged items.
pub fn merge(local: &Model, server: Vec<Item>, pending: &HashSet<String>) -> Vec<Item> {
    let mut out: Vec<Item> = server.into_iter().filter(|it| !pending.contains(&it.id)).collect();
    out.extend(local.items.iter().filter(|it| pending.contains(&it.id)).cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str, x: f32, y: f32, w: f32, h: f32) -> Item {
        Item { id: id.into(), kind: Kind::Photo, photo_id: Some(format!("p{id}")), x, y, w, h, rot: 0.0, z: 0.0, parent: None, data: json!({}) }
    }

    fn frame(id: &str, x: f32, y: f32, w: f32, h: f32) -> Item {
        Item { kind: Kind::Frame, photo_id: None, ..photo(id, x, y, w, h) }
    }

    #[test]
    fn camera_round_trip_and_zoom_anchor() {
        let mut c = Camera { x: 100.0, y: 50.0, zoom: 2.0 };
        let w = (130.0, 80.0);
        let s = c.to_screen(w);
        assert_eq!(c.to_world(s), w);
        c.zoom_at(1.5, s);
        let back = c.to_world(s);
        assert!((back.0 - w.0).abs() < 1e-3 && (back.1 - w.1).abs() < 1e-3);
        let f = Camera::fit(R::new(0.0, 0.0, 1000.0, 500.0), (800.0, 600.0), 0.0, 4.0);
        assert!((f.zoom - 0.8).abs() < 1e-4);
        let v = f.visible((800.0, 600.0));
        assert!((v.center().0 - 500.0).abs() < 1e-2 && (v.center().1 - 250.0).abs() < 1e-2);
    }

    #[test]
    fn reading_order_rows_and_frames() {
        // row 1: b (x 300) and a (x 0, slightly lower); row 2: c; a frame f below holding e, d
        let mut items = vec![
            photo("b", 300.0, 0.0, 200.0, 150.0),
            photo("a", 0.0, 20.0, 200.0, 150.0),
            photo("c", 0.0, 400.0, 200.0, 150.0),
            frame("f", 0.0, 700.0, 600.0, 300.0),
            photo("d", 300.0, 750.0, 200.0, 150.0),
            photo("e", 20.0, 760.0, 200.0, 150.0),
        ];
        items[4].parent = Some("f".into());
        items[5].parent = Some("f".into());
        let m = Model::new(items);
        assert_eq!(reading_order(&m), ["a", "b", "c", "f", "e", "d"]);
    }

    #[test]
    fn orphans_read_at_top_level() {
        let mut a = photo("a", 0.0, 0.0, 10.0, 10.0);
        a.parent = Some("gone".into());
        let m = Model::new(vec![a, photo("b", 50.0, 0.0, 10.0, 10.0)]);
        assert_eq!(reading_order(&m), ["a", "b"]);
    }

    #[test]
    fn frames_of_one_name_make_one_album() {
        let mut items = vec![frame("f", 0.0, 0.0, 400.0, 400.0), frame("g", 0.0, 500.0, 400.0, 400.0), frame("n", 0.0, 1000.0, 400.0, 400.0), frame("e", 0.0, 1500.0, 90.0, 90.0)];
        items[0].set_text("Best");
        items[1].set_text(" best ");
        items[3].set_text("Empty");
        for (id, y, par) in [("a", 10.0, "f"), ("b", 510.0, "g"), ("c", 1010.0, "n")] {
            let mut p = photo(id, 10.0, y, 50.0, 50.0);
            p.parent = Some(par.into());
            items.push(p);
        }
        let mut again = photo("a2", 100.0, 510.0, 50.0, 50.0);
        again.photo_id = Some("pa".into());
        again.parent = Some("g".into());
        items.push(again);
        let m = Model::new(items);
        assert_eq!(titled_frames(&m, |_| true), vec![("Best".to_string(), vec!["pa".to_string(), "pb".to_string()])]);
        assert_eq!(titled_frames(&m, |id| id == "f"), vec![("Best".to_string(), vec!["pa".to_string()])]);
    }

    #[test]
    fn hit_testing_frames_by_title_or_edge() {
        let mut p = photo("p", 50.0, 50.0, 100.0, 100.0);
        p.z = 1.0;
        let m = Model::new(vec![frame("f", 0.0, 0.0, 400.0, 400.0), p]);
        assert_eq!(m.hit((60.0, 60.0), 4.0, 20.0).map(|i| i.id.as_str()), Some("p"));
        assert!(m.hit((300.0, 300.0), 4.0, 20.0).is_none(), "frame inside is for the rubber band");
        assert_eq!(m.hit((10.0, -10.0), 4.0, 20.0).map(|i| i.id.as_str()), Some("f"));
        assert_eq!(m.hit((399.0, 200.0), 4.0, 20.0).map(|i| i.id.as_str()), Some("f"));
    }

    #[test]
    fn model_set_keeps_order_and_children_follow() {
        let mut m = Model::new(vec![frame("f", 0.0, 0.0, 400.0, 400.0)]);
        let mut a = photo("a", 10.0, 10.0, 50.0, 50.0);
        a.parent = Some("f".into());
        a.z = 2.0;
        m.set("a", Some(a));
        let mut b = photo("b", 500.0, 0.0, 50.0, 50.0);
        b.z = 1.0;
        m.set("b", Some(b));
        assert_eq!(m.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["f", "b", "a"]);
        let mv = m.with_children(&HashSet::from(["f".to_string()]));
        assert_eq!(mv.len(), 2);
        assert!(mv.contains(&"a".to_string()));
        m.set("b", None);
        assert!(m.get("b").is_none() && m.get("a").is_some());
        assert_eq!(m.frame_at(&R::new(100.0, 100.0, 50.0, 50.0), &HashSet::new()).as_deref(), Some("f"));
        assert_eq!(m.frame_at(&R::new(100.0, 100.0, 50.0, 50.0), &HashSet::from(["f".to_string()])), None);
    }

    #[test]
    fn arrange_grid_rows_and_groups() {
        let items: Vec<(String, f32)> = (0..5).map(|i| (format!("{i}"), if i % 2 == 0 { 1.5 } else { 0.667 })).collect();
        let g = arrange(&items, (0.0, 0.0), 3.0 * (PHOTO_EDGE + GAP), PHOTO_EDGE, Arrange::Grid);
        assert_eq!(g.len(), 5);
        assert!(g[3].1.y > g[0].1.y, "4th photo starts the second row");
        assert!(g.iter().all(|(_, r)| r.w <= PHOTO_EDGE + 0.01 && r.h <= PHOTO_EDGE + 0.01));
        let r = arrange(&items, (0.0, 0.0), 800.0, PHOTO_EDGE, Arrange::Rows);
        // full rows end at the width; no overlaps in a row
        let first_row: Vec<&R> = r.iter().map(|(_, r)| r).filter(|x| x.y == 0.0).collect();
        assert!((first_row.last().unwrap().right() - 800.0).abs() < 0.5);
        let groups = vec![("★★★".to_string(), items[..2].to_vec()), ("Rest".to_string(), items[2..].to_vec()), ("Empty".to_string(), vec![])];
        let fr = arrange_groups(&groups, (0.0, 0.0), PHOTO_EDGE, 4000.0);
        assert_eq!(fr.len(), 2);
        for (_, f, inner) in &fr {
            for (_, r) in inner {
                assert!(f.contains_rect(r));
            }
        }
        assert!(!fr[0].1.intersects(&fr[1].1));
    }

    #[test]
    fn snapping_and_align() {
        let others = [R::new(0.0, 0.0, 100.0, 100.0)];
        let ((dx, dy), g) = snap(R::new(103.0, 205.0, 50.0, 50.0), &others, 6.0);
        assert_eq!((dx, dy), (-3.0, 0.0));
        assert_eq!(g.len(), 1);
        assert!(g[0].vertical && g[0].v == 100.0);
        let rs = vec![("a".to_string(), R::new(0.0, 0.0, 10.0, 10.0)), ("b".to_string(), R::new(50.0, 30.0, 10.0, 20.0)), ("c".to_string(), R::new(100.0, 5.0, 10.0, 10.0))];
        let l = align(&rs, Align::Top);
        assert!(l.iter().all(|(_, p)| p.1 == 0.0));
        let s = align(&[rs[2].clone(), rs[0].clone(), ("m".to_string(), R::new(10.0, 0.0, 10.0, 10.0))], Align::SpreadX);
        let m = s.iter().find(|(id, _)| id == "m").unwrap().1;
        assert!((m.0 - 50.0).abs() < 1e-3, "middle one moved to the centre: {m:?}");
    }

    #[test]
    fn merge_keeps_pending_local_state() {
        let local = Model::new(vec![photo("a", 1.0, 1.0, 5.0, 5.0), photo("b", 2.0, 2.0, 5.0, 5.0)]);
        let server = vec![photo("a", 9.0, 9.0, 5.0, 5.0), photo("b", 9.0, 9.0, 5.0, 5.0), photo("c", 0.0, 0.0, 5.0, 5.0)];
        let m = Model::new(merge(&local, server, &HashSet::from(["a".to_string()])));
        assert_eq!(m.get("a").unwrap().x, 1.0);
        assert_eq!(m.get("b").unwrap().x, 9.0);
        assert!(m.get("c").is_some());
    }

    #[test]
    fn serde_matches_the_server() {
        let v = json!({"id": "x1", "kind": "note", "photo_id": null, "x": 1, "y": 2, "w": 3, "h": 4, "rot": 0, "z": 5,
                       "parent": null, "data": {"text": "hi", "color": "#ffd60a"}, "updated_at": 7.0});
        let it: Item = serde_json::from_value(v).unwrap();
        assert_eq!(it.kind, Kind::Note);
        assert_eq!(it.text(), "hi");
        assert_eq!(it.color(), Some(0xffd60a));
        let back = it.to_json();
        assert_eq!(back["kind"], "note");
        let mut a = Item { kind: Kind::Arrow, data: json!({"pts": [[0, 0], [10, 0]]}), ..it.clone() };
        a.translate(5.0, 1.0);
        assert_eq!(a.arrow_pts(), Some(((5.0, 1.0), (15.0, 1.0))));
        assert!(new_id().chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
