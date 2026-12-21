//! Thumbnails: fetched from P3K in bulk, decoded and scaled on worker threads, held as GPU
//! images in a cache with a byte budget.
//!
//! The view asks for each visible tile every frame ([`Thumbs::get`]); what is missing goes on
//! a stack (newest on top: what is on screen now is served first) and requests that scrolled
//! out of view before a worker got to them are dropped. Images leave the cache least recently
//! drawn first, and their atlas textures are freed with them ([`Thumbs::evict`]).

use crate::{api, library::Item};
use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};

/// Server thumbnail size fetched (the size P3K's worker keeps on disk for every photo).
const FETCH: u32 = 512;
/// For big tiles (Years/Months cards, zoomed far in): made on demand by the server.
const BIG: u32 = 1024;
/// Requests taken by a worker at once (one bulk HTTP request).
const BATCH: usize = 48;
const WORKERS: usize = 2;

#[derive(Clone)]
struct Req {
    id: String,
    edited: bool,
    stamp: Option<f64>,
    px: u32,
}

pub struct Done {
    id: String,
    stamp: Option<f64>,
    px: u32,
    img: Option<Arc<RenderImage>>,
    /// Dropped unseen (scrolled away first): not a failure, ask again when visible.
    skipped: bool,
}

struct Slot {
    img: Option<Arc<RenderImage>>,
    stamp: Option<f64>,
    px: u32,
    bytes: usize,
    pending: bool,
    /// Frame it was last drawn in.
    last: u64,
    failed: bool,
    /// When the current request went out.
    asked: Option<std::time::Instant>,
}

#[derive(Default)]
struct Queue {
    stack: Vec<Req>,
    wanted: HashSet<String>,
}

struct Shared {
    q: Mutex<Queue>,
    cv: Condvar,
}

pub struct Thumbs {
    slots: HashMap<String, Slot>,
    frame: u64,
    bytes: usize,
    budget: usize,
    shared: Arc<Shared>,
    /// Ids asked for this frame (published to the workers at the frame's end).
    seen: HashSet<String>,
}

impl Thumbs {
    /// Starts the workers; `deliver` hands a finished image to the UI (false = app gone).
    pub fn new(budget_mb: usize, deliver: impl Fn(Done) -> bool + Send + Sync + 'static) -> Thumbs {
        let shared = Arc::new(Shared { q: Mutex::new(Queue::default()), cv: Condvar::new() });
        let deliver = Arc::new(deliver);
        for n in 0..WORKERS {
            let (shared, deliver) = (shared.clone(), deliver.clone());
            std::thread::Builder::new()
                .name(format!("thumbs-{n}"))
                .spawn(move || worker(shared, deliver))
                .ok();
        }
        Thumbs { slots: HashMap::new(), frame: 0, bytes: 0, budget: budget_mb << 20, shared, seen: HashSet::new() }
    }

    /// Call before drawing a frame's tiles.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.seen.clear();
    }

    /// Call after drawing: tells the workers what is still wanted and wakes them.
    pub fn end_frame(&mut self) {
        let mut q = self.shared.q.lock().unwrap();
        q.wanted = std::mem::take(&mut self.seen);
        let wanted = std::mem::take(&mut q.wanted);
        let mut dropped = Vec::new();
        q.stack.retain(|r| {
            let keep = wanted.contains(&r.id);
            if !keep {
                dropped.push(r.id.clone());
            }
            keep
        });
        q.wanted = wanted;
        drop(q);
        for id in dropped {
            if let Some(s) = self.slots.get_mut(&id) {
                s.pending = false;
            }
        }
        self.shared.cv.notify_all();
    }

    /// The image for `it` at about `px` device pixels (long edge), or None while it loads (a
    /// stale or smaller one is returned while a better one is on its way).
    pub fn get(&mut self, it: &Item, px: u32) -> Option<Arc<RenderImage>> {
        let px = bucket(px);
        let stamp = it.edited_at;
        self.seen.insert(it.id.clone());
        let frame = self.frame;
        let slot = self.slots.entry(it.id.clone()).or_insert(Slot { img: None, stamp, px: 0, bytes: 0, pending: false, last: frame, failed: false, asked: None });
        slot.last = frame;
        let fresh = slot.img.is_some() && slot.stamp == stamp;
        let sharp = slot.px >= px;
        if (!fresh || !sharp) && !slot.pending && !(slot.failed && slot.stamp == stamp) {
            slot.pending = true;
            slot.asked = Some(std::time::Instant::now());
            let req = Req { id: it.id.clone(), edited: it.has_edit, stamp, px };
            self.shared.q.lock().unwrap().stack.push(req);
        }
        slot.img.clone()
    }

    /// The image held for a photo, whatever its size, without asking for one.
    pub fn peek(&self, id: &str) -> Option<Arc<RenderImage>> {
        self.slots.get(id).and_then(|s| s.img.clone())
    }

    /// Some tile drawn this frame is waiting for its image.
    pub fn pending_visible(&self) -> bool {
        self.slots.values().any(|s| s.pending && s.last == self.frame)
    }

    /// The tile shows no image, or an outdated one (an edit changed), and the new one has been
    /// on its way for a moment: worth a loading badge.
    pub fn waiting(&self, it: &Item) -> bool {
        self.slots.get(&it.id).is_some_and(|s| {
            s.pending && (s.img.is_none() || s.stamp != it.edited_at) && s.asked.is_some_and(|t| t.elapsed().as_millis() > 400)
        })
    }

    /// A worker's result. Returns the image it replaced (to drop from the atlas).
    pub fn insert(&mut self, d: Done) -> Option<Arc<RenderImage>> {
        let slot = self.slots.get_mut(&d.id)?;
        slot.pending = false;
        if d.skipped {
            return None;
        }
        let Some(img) = d.img else {
            slot.failed = true;
            slot.stamp = d.stamp;
            return None;
        };
        let size = img.size(0);
        let bytes = (size.width.0 * size.height.0 * 4) as usize;
        self.bytes = self.bytes + bytes - slot.bytes;
        slot.bytes = bytes;
        slot.px = d.px;
        slot.stamp = d.stamp;
        slot.failed = false;
        slot.img.replace(img)
    }

    /// The server made a thumbnail it didn't have: try again if we gave up on it.
    pub fn retry(&mut self, id: &str) {
        if let Some(s) = self.slots.get_mut(id) {
            s.failed = false;
        }
    }

    /// The server is (back) up: try everything we gave up on again. Fetches that failed while
    /// it was down (the grid draws from the cached library before the server answers) would
    /// otherwise stay grey: a thumb event only comes for thumbnails the server newly makes.
    pub fn retry_failed(&mut self) {
        for s in self.slots.values_mut() {
            s.failed = false;
        }
    }

    /// Frees images not drawn this frame, oldest first, until under budget. Returns them for
    /// `cx.drop_image`.
    pub fn evict(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out = Vec::new();
        if self.bytes <= self.budget {
            return out;
        }
        let mut old: Vec<(u64, String)> =
            self.slots.iter().filter(|(_, s)| s.last < self.frame && s.img.is_some() && !s.pending).map(|(k, s)| (s.last, k.clone())).collect();
        old.sort();
        for (_, k) in old {
            if self.bytes <= self.budget * 9 / 10 {
                break;
            }
            if let Some(s) = self.slots.remove(&k) {
                self.bytes -= s.bytes;
                out.extend(s.img);
            }
        }
        out
    }

    pub fn stats(&self) -> (usize, usize) {
        (self.slots.values().filter(|s| s.img.is_some()).count(), self.bytes >> 20)
    }
}

/// Decode sizes: few distinct sizes, so a slow zoom doesn't refetch every frame.
fn bucket(px: u32) -> u32 {
    match px {
        0..=160 => 160,
        161..=320 => 320,
        321..=600 => FETCH,
        _ => BIG,
    }
}

fn worker(shared: Arc<Shared>, deliver: Arc<dyn Fn(Done) -> bool + Send + Sync>) {
    loop {
        let batch: Vec<Req> = {
            let mut q = shared.q.lock().unwrap();
            while q.stack.is_empty() {
                q = shared.cv.wait(q).unwrap();
            }
            let n = q.stack.len().saturating_sub(BATCH);
            q.stack.split_off(n)
        };
        let (big, small): (Vec<Req>, Vec<Req>) = batch.into_iter().partition(|r| r.px > FETCH);
        if !serve(&shared, &*deliver, small, FETCH) || !serve(&shared, &*deliver, big, BIG) {
            return;
        }
    }
}

/// Fetches and decodes one batch at a server size; false when the app is gone.
fn serve(shared: &Shared, deliver: &(dyn Fn(Done) -> bool + Send + Sync), batch: Vec<Req>, size: u32) -> bool {
    if batch.is_empty() {
        return true;
    }
    {
        let ids: Vec<String> = batch.iter().map(|r| r.id.clone()).collect();
        let got: HashMap<String, Vec<u8>> = api::thumbs(&ids, size).map(|v| v.into_iter().collect()).unwrap_or_default();
        for r in batch.into_iter().rev() {
            let mut bytes = got.get(&r.id).cloned().unwrap_or_default();
            if bytes.is_empty() {
                // Not on disk yet: have the server make it now, if it is still on screen.
                if !shared.q.lock().unwrap().wanted.contains(&r.id) {
                    if !deliver(Done { id: r.id, stamp: r.stamp, px: 0, img: None, skipped: true }) {
                        return false;
                    }
                    continue;
                }
                bytes = api::thumb_one(&r.id, r.edited, size).unwrap_or_default();
            }
            let img = decode(&bytes, r.px);
            if !deliver(Done { id: r.id, stamp: r.stamp, px: r.px, img, skipped: false }) {
                return false;
            }
        }
    }
    true
}

/// WebP/JPEG/PNG bytes → a BGRA GPU image at most `px` on the long edge.
pub fn decode(bytes: &[u8], px: u32) -> Option<Arc<RenderImage>> {
    if bytes.is_empty() {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > px { img.thumbnail(px, px) } else { img };
    let mut rgba = img.into_rgba8();
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2); // RGBA → BGRA, what GPUI's atlas takes
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(rgba)])))
}

#[cfg(test)]
mod tests {
    #[test]
    fn buckets_and_decode() {
        assert_eq!(super::bucket(100), 160);
        assert_eq!(super::bucket(300), 320);
        assert_eq!(super::bucket(500), 512);
        assert_eq!(super::bucket(2000), 1024);
        let mut png = Vec::new();
        let im = image::RgbaImage::from_pixel(800, 400, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(im).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let r = super::decode(&png, 320).unwrap();
        let s = r.size(0);
        assert_eq!((s.width.0, s.height.0), (320, 160));
        assert_eq!(&r.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]); // BGRA
    }
}
