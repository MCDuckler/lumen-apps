//! Import from a memory card: a page over the window with the card's photos by day. A RAW and
//! the JPEG shot with it are one photo here; what is in the library already is left out unless
//! asked for. Everything new is picked at first: a click takes a photo out or back in, dragging
//! does it for many, Shift for a range, the circle at a day for the whole day. Double-click or
//! Space shows a photo large.

use crate::api::{self, get, get_slow};
use crate::library::day_title;
use crate::organize::Sheet;
use crate::sidebar::group;
use crate::tools::{photos_n, Tool};
use crate::Photos;
use gpui::{div, img, prelude::*, px, relative, rgb, rgba, Action, AnyElement, App, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, RenderImage, ScrollHandle, Window};
use lumen_ui::controls::{button, button_prominent, popup_button, round_button, segmented_text, slider, switch, symbol, tip};
use lumen_ui::input::{InputEvent, TextInput};
use lumen_ui::menu::Item as MenuItem;
use lumen_ui::theme::pal;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

pub const MIN_TILE: f32 = 100.;
pub const MAX_TILE: f32 = 300.;
const GAP: f32 = 6.;
const DAY_H: f32 = 44.;
const PAD: f32 = 20.;
const HEAD_H: f32 = 60.;
const CLOCK_H: f32 = 40.;
const FOOT_H: f32 = 62.;
/// Side of the pictures fetched for tiles, and for looking closer.
const SMALL: u32 = 400;
const LARGE: u32 = 1600;
/// Asked for at once; kept when they are out of sight.
const AT_ONCE: usize = 5;
const KEEP: usize = 400;

/// Which files of a photo shot as RAW and JPEG come along.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Format {
    #[default]
    Raw,
    Jpeg,
    Both,
}

impl Format {
    const ALL: [Format; 3] = [Format::Raw, Format::Jpeg, Format::Both];
    pub fn key(self) -> &'static str {
        match self {
            Format::Raw => "raw",
            Format::Jpeg => "jpeg",
            Format::Both => "both",
        }
    }
    pub fn parse(s: &str) -> Format {
        Format::ALL.into_iter().find(|f| f.key() == s).unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Raw,
    Jpeg,
    Video,
    Other,
}

fn kind(name: &str) -> Kind {
    match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "jpg" | "jpeg" | "heic" | "heif" | "hif" => Kind::Jpeg,
        "mp4" | "mov" | "mts" | "m2ts" | "avi" | "mkv" => Kind::Video,
        "png" | "webp" | "tif" | "tiff" => Kind::Other,
        _ => Kind::Raw,
    }
}

#[derive(Clone, Debug)]
struct File {
    rel: String,
    kind: Kind,
    size: u64,
    known: bool,
}

/// One press of the shutter.
#[derive(Clone, Debug)]
struct Shot {
    name: String,
    /// "2026:12:05", empty: no date
    day: String,
    /// "14:03"
    time: String,
    camera: String,
    files: Vec<File>,
}

impl Shot {
    fn pair(&self) -> bool {
        self.files.iter().any(|f| f.kind == Kind::Raw) && self.files.iter().any(|f| f.kind == Kind::Jpeg)
    }
    /// The files that would be brought in, those in the library already left out.
    fn wanted(&self, f: Format) -> impl Iterator<Item = &File> {
        let skip = match f {
            _ if !self.pair() => None,
            Format::Raw => Some(Kind::Jpeg),
            Format::Jpeg => Some(Kind::Raw),
            Format::Both => None,
        };
        self.files.iter().filter(move |x| !x.known && Some(x.kind) != skip)
    }
    fn is_new(&self, f: Format) -> bool {
        self.wanted(f).next().is_some()
    }
    fn size(&self, f: Format) -> u64 {
        self.wanted(f).map(|f| f.size).sum()
    }
    /// The quickest to show: a RAW carries a small preview, a JPEG is read whole.
    fn face(&self) -> &str {
        &self.files.iter().find(|f| f.kind == Kind::Raw).unwrap_or(&self.files[0]).rel
    }
    fn badge(&self) -> &'static str {
        match self.files[0].kind {
            _ if self.pair() => "RAW + JPEG",
            Kind::Raw => "RAW",
            Kind::Video => "Video",
            _ => "",
        }
    }
}

/// The card's files as photos: newest day first, each day in the order it happened.
fn shots(items: &Value) -> Vec<Shot> {
    let mut by: BTreeMap<String, Shot> = BTreeMap::new();
    for p in items.as_array().into_iter().flatten() {
        let (Some(rel), Some(name)) = (p["rel_path"].as_str(), p["name"].as_str()) else { continue };
        let stem = rel.rsplit_once('.').map_or(rel, |r| r.0);
        let file = File { rel: rel.into(), kind: kind(name), size: p["size"].as_u64().unwrap_or(0), known: p["in_library"] == true };
        let dt = p["capture_dt"].as_str().unwrap_or("");
        by.entry(stem.to_string())
            .or_insert_with(|| Shot {
                name: name.rsplit_once('.').map_or(name, |r| r.0).to_string(),
                day: dt.get(..10).unwrap_or("").to_string(),
                time: dt.get(11..19).unwrap_or("").to_string(),
                camera: p["camera"].as_str().unwrap_or("").to_string(),
                files: Vec::new(),
            })
            .files
            .push(file);
    }
    let mut v: Vec<Shot> = by.into_values().collect();
    v.sort_by(|a, b| b.day.cmp(&a.day).then_with(|| a.time.cmp(&b.time)).then_with(|| a.name.cmp(&b.name)));
    v
}

#[derive(Debug, PartialEq)]
enum Line {
    /// Heading of the day that begins at this place in the shown list.
    Day(usize),
    /// Places `.0..  .1` in the shown list.
    Tiles(usize, usize),
}

/// Lines with their y and height, columns, tile width, height of it all.
struct Grid {
    lines: Vec<(f32, f32, Line)>,
    cols: usize,
    tile: f32,
    h: f32,
}

fn grid(days: &[&str], width: f32, tile: f32) -> Grid {
    let cols = (((width + GAP) / (tile + GAP)).floor() as usize).max(1);
    let tile = (width - GAP * (cols - 1) as f32) / cols as f32;
    let row = (tile * 2. / 3.).round() + GAP;
    let (mut lines, mut y, mut i) = (Vec::new(), 0., 0);
    while i < days.len() {
        let end = i + days[i..].iter().take_while(|d| **d == days[i]).count();
        lines.push((y, DAY_H, Line::Day(i)));
        y += DAY_H;
        while i < end {
            let to = (i + cols).min(end);
            lines.push((y, row, Line::Tiles(i, to)));
            y += row;
            i = to;
        }
        y += 8.;
    }
    Grid { lines, cols, tile, h: y }
}

fn today() -> String {
    chrono::Local::now().format("%Y:%m:%d").to_string()
}

/// A year is 365 days here, as the engine takes days off.
fn years_off(day: &str, years: i64) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y:%m:%d") {
        Ok(d) => (d - chrono::Duration::days(365 * years)).format("%Y:%m:%d").to_string(),
        Err(_) => day.into(),
    }
}

/// Cards without a name are mounted under their serial number.
pub fn card_name(label: &str) -> String {
    let b = label.as_bytes();
    let serial = b.len() == 9 && b[4] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || c.is_ascii_hexdigit());
    if serial { "Memory Card".into() } else { label.into() }
}

fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.1} GB", n as f64 / 1e9) } else { format!("{:.0} MB", n as f64 / 1e6) }
}

#[derive(Clone, PartialEq, Deserialize, Debug, Default)]
pub enum Dest {
    #[default]
    None,
    /// Named like the import.
    New,
    Album(i64),
}

#[derive(Clone, PartialEq, Deserialize)]
pub enum Do {
    Into(Dest),
    Eject,
    Clear,
}

/// The page's menus.
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct CardDo(pub Do);

pub struct Card {
    hash: String,
    pub label: String,
    mount: String,
    /// None while the card is read.
    shots: Option<Vec<Shot>>,
    /// Files read so far, and all.
    read: (u64, u64),
    /// New ones that stay on the card.
    off: HashSet<usize>,
    format: Format,
    tile: f32,
    all: bool,
    /// Place of the keyboard, and where a Shift range starts (indexes into `shots`).
    cur: Option<usize>,
    /// A drag over tiles: picks or takes out, and the last one it did.
    paint: Option<(bool, usize)>,
    /// Shown large.
    look: Option<usize>,
    name: Entity<TextInput>,
    into: Dest,
    /// Bytes that may be filled in the library's drive.
    room: Option<u64>,
    /// Take whole years off photos dated in the future (see `ahead`).
    fix_clock: bool,
    /// Asked once before anything on the card is deleted.
    confirm_clear: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl Card {
    fn list(&self) -> &[Shot] {
        self.shots.as_deref().unwrap_or(&[])
    }
    /// What the page lists (indexes into `shots`).
    fn shown(&self) -> Vec<usize> {
        self.list().iter().enumerate().filter(|(_, s)| self.all || s.is_new(self.format)).map(|(i, _)| i).collect()
    }
    fn picked(&self, i: usize) -> bool {
        !self.off.contains(&i) && self.list().get(i).is_some_and(|s| s.is_new(self.format))
    }
    fn count(&self) -> usize {
        (0..self.list().len()).filter(|i| self.picked(*i)).count()
    }
    fn size(&self) -> u64 {
        self.list().iter().enumerate().filter(|(i, _)| !self.off.contains(i)).map(|(_, s)| s.size(self.format)).sum()
    }
    fn known_files(&self) -> usize {
        self.list().iter().flat_map(|s| &s.files).filter(|f| f.known).count()
    }
    fn set(&mut self, i: usize, on: bool) {
        if on {
            self.off.remove(&i);
        } else if self.list().get(i).is_some_and(|s| s.is_new(self.format)) {
            self.off.insert(i);
        }
    }
    /// Everything shown between two photos, both included.
    fn set_range(&mut self, a: usize, b: usize, on: bool) {
        let shown = self.shown();
        let at = |x: usize| shown.iter().position(|i| *i == x);
        if let (Some(a), Some(b)) = (at(a), at(b)) {
            for i in &shown[a.min(b)..=a.max(b)] {
                self.set(*i, on);
            }
        }
    }
    fn fits(&self) -> bool {
        self.room.is_none_or(|r| self.size() <= r)
    }
    fn ready(&self) -> bool {
        self.count() > 0 && self.fits() && !self.confirm_clear
    }
    /// The camera's clock is wrong: photos dated in the future, the last day, and the whole
    /// years to take off to be back in the past.
    fn ahead(&self) -> Option<(usize, String, i64)> {
        let today = today();
        let late: Vec<&str> = self.list().iter().map(|s| s.day.as_str()).filter(|d| *d > today.as_str()).collect();
        let last = late.iter().max()?.to_string();
        let years = (1..50).find(|y| years_off(&last, *y) <= today)?;
        Some((late.len(), last, years))
    }
    fn day(&self, s: &Shot) -> String {
        match self.ahead() {
            Some((_, _, y)) if self.fix_clock && s.day > today() => years_off(&s.day, y),
            _ => s.day.clone(),
        }
    }
    fn grid(&self, shown: &[usize], width: f32) -> Grid {
        let days: Vec<&str> = shown.iter().map(|i| self.list()[*i].day.as_str()).collect();
        grid(&days, width, self.tile)
    }
    /// The folder the engine will make (see its import.rs).
    fn folder(&self, name: &str) -> String {
        let day = (0..self.list().len()).filter(|i| self.picked(*i)).map(|i| self.day(&self.list()[i])).filter(|d| !d.is_empty()).min().unwrap_or_else(today).replace(':', "-");
        format!("{day} {name}").trim().to_string()
    }
}

/// Pictures of the card's photos; they outlive a frame, not the page.
#[derive(Default)]
pub struct CardPics {
    small: HashMap<usize, Option<Arc<RenderImage>>>,
    large: Option<(usize, Arc<RenderImage>)>,
    asked: HashSet<(usize, bool)>,
    /// Which page they belong to: answers for an earlier one are dropped.
    page: u64,
}

fn page_size(window: &Window) -> (f32, f32) {
    let s = window.viewport_size();
    ((f32::from(s.width) - 48.).min(1640.), f32::from(s.height) - 48.)
}

fn dim(t: impl Into<gpui::SharedString>) -> gpui::Div {
    div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(t.into())
}

/// A round tick: full, half (some), or an empty ring.
fn tick(on: bool, some: bool, over_picture: bool) -> gpui::Div {
    let d = div().size(px(20.)).rounded_full().flex().items_center().justify_center().border_1();
    if on || some {
        let mark = if on { symbol("object-select", 12., 0xffffff) } else { symbol("list-remove", 12., 0xffffff) };
        d.bg(rgb(pal().accent)).border_color(rgba(0xffffffcc)).child(mark)
    } else if over_picture {
        d.bg(rgba(0x00000040)).border_color(rgba(0xffffffcc))
    } else {
        d.border_color(rgb(pal().text_dim))
    }
}

impl Photos {
    pub(crate) fn card(&mut self) -> Option<&mut Card> {
        match &mut self.org.sheet {
            Some(Sheet::Tool(Tool::Card(c))) => Some(c),
            _ => None,
        }
    }

    pub fn open_card(&mut self, hash: String, label: String, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextInput::new("", "Name (optional)", cx));
        cx.subscribe(&name, |t, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => t.sheet_confirm(cx),
            InputEvent::Cancel => t.card_back(cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        let focus = cx.focus_handle();
        self.org.focus_next = Some(focus.clone());
        let (format, tile) = self.import_as;
        let card = Card {
            hash: hash.clone(),
            label: card_name(&label),
            mount: String::new(),
            shots: None,
            read: (0, 0),
            off: HashSet::new(),
            format,
            tile,
            all: false,
            cur: None,
            paint: None,
            look: None,
            name,
            into: Dest::None,
            room: None,
            fix_clock: false,
            confirm_clear: false,
            error: None,
            scroll: ScrollHandle::new(),
            focus,
        };
        self.open_tool(Tool::Card(card), cx);
        self.card_pics.page += 1;
        self.card_progress(hash.clone(), self.card_pics.page, cx);
        let path = format!("/api/sdcards/{hash}/photos");
        self.ask(move || (get_slow(&path), get("/api/import")), cx, |t, (r, room), cx| {
            let Some(c) = t.card() else { return };
            match r {
                Ok(v) => {
                    c.shots = Some(shots(&v["items"]));
                    c.mount = v["card"]["mount"].as_str().unwrap_or("").into();
                    c.room = room.ok().and_then(|r| Some(r["free_bytes"].as_u64()?.saturating_sub(r["reserve_bytes"].as_u64()?)));
                    // Nothing new: what is there is more use than an empty page.
                    c.all = c.count() == 0;
                    t.load_cards(cx);
                }
                Err(e) => c.error = Some(e.to_string()),
            }
        });
    }

    /// How far the engine is with reading the card.
    fn card_progress(&mut self, hash: String, page: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let v = cx.background_executor().spawn(async { get("/api/sdcards") }).await.unwrap_or_default();
            let go = this.update(cx, |t, cx| {
                let mine = t.card_pics.page == page;
                let Some(c) = t.card().filter(|c| mine && c.shots.is_none() && c.error.is_none()) else { return false };
                if let Some(x) = v["items"].as_array().into_iter().flatten().find(|x| x["hash"] == hash.as_str()) {
                    c.read = (x["files_read"].as_u64().unwrap_or(0), x["files"].as_u64().unwrap_or(0));
                }
                cx.notify();
                true
            });
            if !go.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// Escape: out of the large picture or the question first, then out of the page.
    pub fn card_back(&mut self, cx: &mut Context<Self>) {
        match self.card() {
            Some(c) if c.look.is_some() => c.look = None,
            Some(c) if c.confirm_clear => c.confirm_clear = false,
            _ => self.close_sheet(cx),
        }
        cx.notify();
    }

    /// Enter. True: the page stays (nothing to import yet, or Enter meant the large picture).
    pub fn card_keeps_enter(&mut self) -> bool {
        let Some(c) = self.card() else { return false };
        if let Some(i) = c.look {
            let on = !c.picked(i);
            c.set(i, on);
            return true;
        }
        !c.ready()
    }

    pub fn on_card_do(&mut self, a: &CardDo, _: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.card() else { return };
        match &a.0 {
            Do::Into(to) => c.into = to.clone(),
            Do::Clear => (c.confirm_clear, c.look) = (true, None),
            Do::Eject => {
                let (mount, label) = (c.mount.clone(), c.label.clone());
                self.eject_card(mount, label, cx);
            }
        }
        cx.notify();
    }

    fn eject_card(&mut self, mount: String, label: String, cx: &mut Context<Self>) {
        self.close_sheet(cx);
        self.progress(format!("Ejecting {label}…"), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { crate::bring_in::unmount(&mount) }).await;
            let _ = this.update(cx, |t, cx| {
                match r {
                    Ok(()) => t.toast(format!("{label} can be taken out"), false, cx),
                    Err(e) => t.toast(format!("Couldn't eject {label}: {e}"), false, cx),
                }
                t.load_cards(cx);
            });
        })
        .detach();
    }

    fn card_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        let (w, _) = page_size(window);
        let Some(c) = self.card().filter(|c| c.focus.is_focused(window) && c.shots.is_some()) else { return };
        let shown = c.shown();
        let k = &ev.keystroke;
        let at = c.look.or(c.cur).and_then(|x| shown.iter().position(|i| *i == x));
        let g = c.grid(&shown, w - 2. * PAD);
        let step: Option<isize> = match k.key.as_str() {
            "left" => Some(-1),
            "right" => Some(1),
            "up" => Some(-(g.cols as isize)),
            "down" => Some(g.cols as isize),
            _ => None,
        };
        match (k.key.as_str(), step) {
            (_, Some(by)) if !shown.is_empty() => {
                let to = at.map_or(0, |a| (a as isize + by).clamp(0, shown.len() as isize - 1) as usize);
                if k.modifiers.shift && c.look.is_none() {
                    if let Some(a) = at {
                        let on = c.picked(shown[a]);
                        c.set_range(shown[a], shown[to], on);
                    }
                }
                c.cur = Some(shown[to]);
                if c.look.is_some() {
                    c.look = c.cur;
                }
                // keep it in sight
                if let Some((y, h, _)) = g.lines.iter().find(|l| matches!(l.2, Line::Tiles(a, b) if (a..b).contains(&to))) {
                    let (top, view) = (-f32::from(c.scroll.offset().y), f32::from(c.scroll.bounds().size.height));
                    let y0 = if *y <= DAY_H { 0. } else { *y };
                    c.scroll.set_offset(gpui::point(px(0.), px(-top.min(y0).max(y + h - view).max(0.))));
                }
            }
            ("space", _) => c.look = if c.look.is_some() { None } else { c.cur.or(shown.first().copied()) },
            ("x", _) => {
                if let Some(i) = c.look.or(c.cur) {
                    let on = !c.picked(i);
                    c.set(i, on);
                }
            }
            ("a", _) if k.modifiers.control => {
                let on = !k.modifiers.shift;
                for i in shown {
                    c.set(i, on);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Before drawing: asks for the pictures in sight, lets go of those far from it.
    pub fn card_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut drop: Vec<Arc<RenderImage>> = Vec::new();
        let (w, h) = page_size(window);
        let page = self.card_pics.page;
        let Some(Sheet::Tool(Tool::Card(c))) = &self.org.sheet else {
            if !self.card_pics.small.is_empty() || self.card_pics.large.is_some() {
                drop.extend(self.card_pics.small.drain().filter_map(|x| x.1));
                drop.extend(self.card_pics.large.take().map(|x| x.1));
                self.card_pics.asked.clear();
                self.card_pics.page += 1;
            }
            for i in drop {
                cx.drop_image(i, Some(window));
            }
            return;
        };
        let shown = c.shown();
        let top = -f32::from(c.scroll.offset().y);
        let mut want: Vec<(usize, bool)> = c.look.map(|i| (i, true)).into_iter().collect();
        let mut near = HashSet::new();
        // in sight first, then a screen further
        for ahead in [0., h] {
            for (y, lh, l) in &c.grid(&shown, w - 2. * PAD).lines {
                if let Line::Tiles(a, b) = l {
                    if y + lh > top - ahead && *y < top + h + ahead {
                        for i in &shown[*a..*b] {
                            if near.insert(*i) {
                                want.push((*i, false));
                            }
                        }
                    }
                }
            }
        }
        let p = &mut self.card_pics;
        if p.large.as_ref().is_some_and(|l| c.look != Some(l.0)) {
            drop.extend(p.large.take().map(|l| l.1));
        }
        if p.small.len() > KEEP {
            let far: Vec<usize> = p.small.keys().filter(|i| !near.contains(i)).copied().collect();
            drop.extend(far.into_iter().filter_map(|i| p.small.remove(&i).flatten()));
        }
        for (i, large) in want {
            if p.asked.len() >= AT_ONCE {
                break;
            }
            let have = if large { p.large.as_ref().is_some_and(|l| l.0 == i) } else { p.small.contains_key(&i) };
            if have || !p.asked.insert((i, large)) {
                continue;
            }
            let size = if large { LARGE } else { SMALL };
            let path = format!("/api/sdcards/{}/thumb?size={size}&path={}", c.hash, api::urlencode(c.list()[i].face()));
            cx.spawn(async move |this, cx| {
                let pic = cx.background_executor().spawn(async move { crate::thumbs::decode(&api::picture(&path).unwrap_or_default(), size) }).await;
                let _ = this.update(cx, |t, cx| {
                    let p = &mut t.card_pics;
                    if p.page != page {
                        return;
                    }
                    p.asked.remove(&(i, large));
                    match (large, pic) {
                        (true, Some(pic)) => {
                            if let Some((_, old)) = p.large.replace((i, pic)) {
                                cx.drop_image(old, None);
                            }
                        }
                        // nothing larger than the tile's to be had: not asked again and again
                        (true, None) => {
                            if let Some(Some(s)) = p.small.get(&i).cloned() {
                                p.large = Some((i, s));
                            }
                        }
                        (false, pic) => {
                            p.small.insert(i, pic);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        for i in drop {
            cx.drop_image(i, Some(window));
        }
    }

    pub fn card_page(&self, c: &Card, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (w, h) = page_size(window);
        // the page's border takes a pixel on each side
        let body_h = h - 2. - HEAD_H - FOOT_H - if c.ahead().is_some() { CLOCK_H } else { 0. };
        let body = match (&c.error, &c.shots) {
            (Some(e), _) => note("dialog-warning", "The card couldn't be read", e),
            (None, None) => reading(c.read),
            (None, Some(s)) if s.is_empty() => note("camera-photo", "No photos on this card", "Only the camera's own folders are looked through. For others, use Import › Choose Folder…"),
            _ => self.card_grid(c, w, body_h - 2., cx),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000066))
            .flex()
            .items_center()
            .justify_center()
            .child(lumen_ui::glass::occluder())
            .child(
                div()
                    .id("card-page")
                    .track_focus(&c.focus)
                    .on_key_down(cx.listener(|t, ev, w, cx| t.card_key(ev, w, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.card_let_go()))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _, _, _| t.card_let_go()))
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .flex()
                    .flex_col()
                    .rounded(px(14.))
                    .overflow_hidden()
                    .bg(rgb(pal().popover_bg))
                    .border_1()
                    .border_color(rgba(pal().hairline))
                    .shadow_lg()
                    .child(self.card_head(c, window, cx))
                    .children(self.card_clock(c, window, cx))
                    .child(div().flex_none().h(px(body_h)).relative().bg(rgb(pal().window_bg)).border_t_1().border_b_1().border_color(rgba(pal().separator)).child(body))
                    .child(self.card_foot(c, window, cx))
                    .children(c.look.and_then(|i| self.card_large(c, i, window, cx))),
            )
            .into_any_element()
    }

    fn card_let_go(&mut self) {
        if let Some(c) = self.card() {
            c.paint = None;
        }
    }

    fn card_head(&self, c: &Card, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let new = c.list().iter().filter(|s| s.is_new(c.format)).count();
        let known = c.list().len() - new;
        let line = match (c.shots.is_some(), new, known) {
            (false, ..) => String::new(),
            (_, 0, 0) => "Empty".into(),
            (_, 0, _) => "Everything is in your library already".into(),
            (_, n, 0) => format!("{} new", group(n)),
            (_, n, k) => format!("{} new · {} already in your library", group(n), group(k)),
        };
        let d = div()
            .flex_none()
            .h(px(HEAD_H))
            .px(px(PAD))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(symbol("drive-removable-media", 22., pal().text_dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(format!("Import from {}", c.label)))
                    .child(dim(line).truncate()),
            );
        if c.list().is_empty() {
            return d;
        }
        let which = cx.listener(|t: &mut Photos, i: &usize, _, cx| {
            if let Some(c) = t.card() {
                c.all = *i == 1;
                c.scroll.set_offset(gpui::point(px(0.), px(0.)));
            }
            cx.notify();
        });
        let size = cx.listener(|t: &mut Photos, v: &f32, _, cx| {
            let tile = MIN_TILE + v * (MAX_TILE - MIN_TILE);
            t.import_as.1 = tile;
            if let Some(c) = t.card() {
                c.tile = tile;
            }
            cx.notify();
        });
        let any = c.count() > 0;
        d.child(button("card-all", None, if any { "Select None" } else { "Select All" }).on_click(cx.listener(move |t, _, _, cx| {
            if let Some(c) = t.card() {
                for i in 0..c.list().len() {
                    c.set(i, !any);
                }
            }
            cx.notify();
        })))
        .child(segmented_text("card-which", &["New", "All"], 56., c.all as usize, move |i, w: &mut Window, cx: &mut App| which(&i, w, cx), window))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(symbol("image-x-generic", 11., pal().text_dim))
                .child(slider("card-size", (c.tile - MIN_TILE) / (MAX_TILE - MIN_TILE), 96., window, move |v, w, cx| size(&v, w, cx)))
                .child(symbol("image-x-generic", 17., pal().text_dim)),
        )
        .child(round_button("card-more", "view-more-horizontal", 28., 16.).tooltip(tip("More")).on_mouse_down(
            MouseButton::Left,
            cx.listener(|t, ev: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                let Some(c) = t.card() else { return };
                let n = c.known_files();
                let items = vec![
                    MenuItem::new("Eject Card", CardDo(Do::Eject)).enabled(!c.mount.is_empty()),
                    MenuItem::Separator,
                    MenuItem::new(if n > 0 { format!("Delete {} Imported from Card…", group(n)) } else { "Delete Imported from Card…".into() }, CardDo(Do::Clear)).enabled(n > 0),
                ];
                lumen_ui::menu::open(w, ev.position, items, cx);
            }),
        ))
    }

    /// Said when the camera's clock is ahead, with the way to put it right.
    fn card_clock(&self, c: &Card, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (n, last, years) = c.ahead()?;
        let set = cx.listener(|t: &mut Photos, on: &bool, _, cx| {
            if let Some(c) = t.card() {
                c.fix_clock = *on;
            }
            cx.notify();
        });
        let last = day_title(&last, chrono::Local::now().date_naive());
        Some(
            div()
                .flex_none()
                .h(px(CLOCK_H))
                .px(px(PAD))
                .flex()
                .items_center()
                .gap(px(9.))
                .border_t_1()
                .border_color(rgba(pal().separator))
                .child(symbol("dialog-warning", 15., 0xffb340))
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).child(format!("The camera's clock is ahead: {} dated in the future, up to {last}.", photos_n(n))))
                .child(div().text_size(px(12.)).child(format!("Take {years} {} off", if years == 1 { "year" } else { "years" })))
                .child(switch("card-clock", c.fix_clock, window, move |on, w, cx| set(&on, w, cx))),
        )
    }

    fn card_grid(&self, c: &Card, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let shown = c.shown();
        if shown.is_empty() {
            return note("object-select", "Nothing new on this card", "Choose All to see what is on it.");
        }
        let g = c.grid(&shown, w - 2. * PAD);
        let top = -f32::from(c.scroll.offset().y);
        let today = chrono::Local::now().date_naive();
        let mut els: Vec<AnyElement> = Vec::new();
        for (y, lh, l) in &g.lines {
            if y + lh < top - 200. || *y > top + h + 200. {
                continue;
            }
            match l {
                Line::Day(at) => {
                    let day = &c.list()[shown[*at]].day;
                    let of: Vec<usize> = shown[*at..].iter().copied().take_while(|i| c.list()[*i].day == *day).collect();
                    let new = of.iter().filter(|i| c.list()[**i].is_new(c.format)).count();
                    let on = of.iter().filter(|i| c.picked(**i)).count();
                    let text = if on == new || new == 0 { photos_n(of.len()) } else { format!("{} of {}", group(on), photos_n(new)) };
                    let title = day_title(&c.day(&c.list()[shown[*at]]), today);
                    els.push(
                        div()
                            .id(("card-day", *at))
                            .absolute()
                            .left(px(PAD))
                            .top(px(*y))
                            .h(px(*lh))
                            .pt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(title))
                            .child(dim(text))
                            .when(new > 0, |d| {
                                d.cursor_pointer().child(tick(on == new, on > 0, false)).on_click(cx.listener(move |t, _, _, cx| {
                                    if let Some(c) = t.card() {
                                        for i in &of {
                                            c.set(*i, on < new);
                                        }
                                    }
                                    cx.notify();
                                }))
                            })
                            .into_any_element(),
                    );
                }
                Line::Tiles(a, b) => {
                    for (n, i) in shown[*a..*b].iter().enumerate() {
                        els.push(self.card_tile(c, *i, PAD + n as f32 * (g.tile + GAP), *y, g.tile, lh - GAP, cx));
                    }
                }
            }
        }
        div()
            .w_full()
            .h(px(h))
            .relative()
            .child(div().id("card-scroll").w_full().h(px(h)).overflow_y_scroll().track_scroll(&c.scroll).child(div().relative().w_full().h(px(g.h + 12.)).children(els)))
            .child(lumen_ui::scroll::smooth(c.scroll.clone(), format!("card-{}", c.hash)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn card_tile(&self, c: &Card, i: usize, x: f32, y: f32, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let s = &c.list()[i];
        let (on, new) = (c.picked(i), s.is_new(c.format));
        let pic = self.card_pics.small.get(&i).cloned();
        let badge = s.badge();
        let look = cx.listener(move |t: &mut Photos, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if let Some(c) = t.card() {
                (c.look, c.cur) = (Some(i), Some(i));
            }
            cx.notify();
        });
        div()
            .id(("card-tile", i))
            .group("card-tile")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px(5.))
            .overflow_hidden()
            .bg(rgba(pal().placeholder))
            .cursor_pointer()
            .child(match pic {
                Some(Some(p)) => {
                    let z = p.size(0);
                    let upright = z.height.0 > z.width.0;
                    let fit = if upright { ObjectFit::Contain } else { ObjectFit::Cover };
                    div().size_full().when(!on, |d| d.opacity(if new { 0.6 } else { 0.35 })).child(img(p).size_full().object_fit(fit)).into_any_element()
                }
                Some(None) => div().size_full().flex().items_center().justify_center().child(symbol("image-missing", 20., pal().text_dim)).into_any_element(),
                None => div().into_any_element(),
            })
            .when(on, |d| d.child(div().absolute().inset_0().rounded(px(5.)).border_2().border_color(rgb(pal().accent))))
            .when(c.cur == Some(i), |d| d.child(div().absolute().inset(px(2.)).rounded(px(4.)).border_2().border_color(rgba(0xffffffd0))))
            .when(new, |d| d.child(div().absolute().top(px(6.)).right(px(6.)).child(tick(on, false, true))))
            .when(!new, |d| d.child(pill("In Library").top(px(6.)).right(px(6.))))
            .when(!badge.is_empty() && w > 120., |d| d.child(pill(badge).bottom(px(6.)).left(px(6.))))
            .child(
                div()
                    .absolute()
                    .bottom(px(5.))
                    .right(px(5.))
                    .size(px(22.))
                    .rounded_full()
                    .bg(rgba(0x000000a0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover("card-tile", |s| s.visible())
                    .child(symbol("edit-find", 12., 0xffffff))
                    .on_mouse_down(MouseButton::Left, look),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    let Some(c) = t.card() else { return };
                    w.focus(&c.focus.clone(), cx);
                    if ev.click_count == 2 {
                        // the first click changed it: back to what it was
                        let on = !c.picked(i);
                        c.set(i, on);
                        c.look = Some(i);
                    } else if ev.modifiers.shift && c.cur.is_some() {
                        let from = c.cur.unwrap_or(i);
                        let on = c.picked(from);
                        c.set_range(from, i, on);
                    } else {
                        let on = !c.picked(i);
                        c.set(i, on);
                        c.paint = Some((on, i));
                    }
                    c.cur = Some(i);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |t, ev: &MouseMoveEvent, _, cx| {
                let Some(c) = t.card() else { return };
                match c.paint {
                    Some(_) if ev.pressed_button != Some(MouseButton::Left) => c.paint = None,
                    Some((on, last)) if last != i => {
                        c.set_range(last, i, on);
                        (c.paint, c.cur) = (Some((on, i)), Some(i));
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .into_any_element()
    }

    fn card_foot(&self, c: &Card, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let base = div().flex_none().h(px(FOOT_H)).px(px(PAD)).flex().items_center().gap(px(10.));
        let cancel = button("sheet-cancel", None, "Cancel").on_click(cx.listener(|t, _, _, cx| t.close_sheet(cx)));
        if c.list().is_empty() {
            return base.justify_end().child(cancel);
        }
        if c.confirm_clear {
            let n = c.known_files();
            return base
                .child(symbol("dialog-warning", 18., pal().danger))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).child(format!("Delete {} files from the card for good?", group(n))))
                        .child(dim("Only what is in your library. Each file is compared with your copy first; other folders on the card stay.").truncate()),
                )
                .child(button("card-clear-no", None, "Keep").on_click(cx.listener(|t, _, _, cx| t.card_back(cx))))
                .child(button_prominent("card-clear-go", None, "Delete from Card").bg(rgb(pal().danger)).on_click(cx.listener(|t, _, _, cx| t.clear_card(cx))));
        }
        let format = cx.listener(|t: &mut Photos, i: &usize, _, cx| {
            let f = Format::ALL[*i];
            t.import_as.0 = f;
            if let Some(c) = t.card() {
                c.format = f;
            }
            t.remember();
            cx.notify();
        });
        let name = c.name.read(cx).text().trim().to_string();
        let album = match c.into {
            Dest::None => "No Album".to_string(),
            Dest::New => "New Album".to_string(),
            Dest::Album(id) => self.org.albums.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_default(),
        };
        let online = matches!(c.into, Dest::Album(id) if self.org.albums.iter().any(|a| a.id == id && a.published > 0));
        let n = c.count();
        let (sum, sub, bad) = if n == 0 {
            ("Nothing selected".to_string(), "Click photos to select them, or drag over several.".to_string(), false)
        } else if !c.fits() {
            (format!("{} · {}", photos_n(n), bytes(c.size())), format!("Not enough space: {} free for photos", bytes(c.room.unwrap_or(0))), true)
        } else if online {
            (format!("{} · {}", photos_n(n), bytes(c.size())), "This album is published: the photos go online.".into(), true)
        } else {
            (format!("{} · {}", photos_n(n), bytes(c.size())), format!("Goes to “{}”", c.folder(&name)), false)
        };
        base.child(div().w(px(190.)).flex_none().child(c.name.clone()))
            .child(div().flex_none().child(popup_button("card-album", album).max_w(px(190.)).tooltip(tip("Also add to an album")).on_mouse_down(
                MouseButton::Left,
                cx.listener(|t, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    t.card_album_menu(ev.position, w, cx);
                }),
            )))
            .when(c.list().iter().any(Shot::pair), |d| {
                let at = Format::ALL.iter().position(|f| *f == c.format).unwrap_or(0);
                d.child(segmented_text("card-format", &["RAW", "JPEG", "Both"], 52., at, move |i, w: &mut Window, cx: &mut App| format(&i, w, cx), window))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(div().max_w_full().truncate().text_size(px(13.)).child(sum))
                    .child(dim(sub).max_w_full().truncate().text_size(px(11.)).when(bad, |d| d.text_color(rgb(pal().danger)))),
            )
            .child(cancel)
            .child(
                button_prominent("sheet-ok", None, if n > 0 { format!("Import {}", group(n)) } else { "Import".into() })
                    .when(!c.ready(), |d| d.opacity(0.4))
                    .on_click(cx.listener(|t, _, _, cx| t.sheet_confirm(cx))),
            )
    }

    fn card_album_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.card() else { return };
        let into = c.into.clone();
        let row = |label: String, to: Dest, online: bool| {
            let r = MenuItem::new(label, CardDo(Do::Into(to.clone()))).checked(to == into);
            if online { r.key("published") } else { r }
        };
        let mut items = vec![row("No Album".into(), Dest::None, false), row("New Album with This Name".into(), Dest::New, false)];
        let recent = self.recent_albums();
        if !recent.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.extend(recent.iter().filter_map(|id| self.org.albums.iter().find(|a| a.id == *id)).map(|a| row(a.name.clone(), Dest::Album(a.id), a.published > 0)));
        let all: Vec<MenuItem> = self.org.albums.iter().map(|a| row(a.name.clone(), Dest::Album(a.id), a.published > 0)).collect();
        if !all.is_empty() {
            items.push(MenuItem::sub("All Albums", all));
        }
        lumen_ui::menu::open(window, at, items, cx);
    }

    fn card_look(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        if let (Some(c), Some(to)) = (self.card(), to) {
            (c.look, c.cur) = (Some(to), Some(to));
        }
        cx.notify();
    }

    /// One photo over the whole page.
    fn card_large(&self, c: &Card, i: usize, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = c.list().get(i)?;
        let shown = c.shown();
        let at = shown.iter().position(|x| *x == i)?;
        let (on, new) = (c.picked(i), s.is_new(c.format));
        let (w, h) = page_size(window);
        let (w, h) = (w - 2., h - 2. - FOOT_H);
        let small = self.card_pics.small.get(&i).cloned().flatten();
        let large = self.card_pics.large.as_ref().filter(|l| l.0 == i).map(|l| l.1.clone());
        let waiting = large.is_none();
        let (back, next) = (at.checked_sub(1).map(|a| shown[a]), shown.get(at + 1).copied());
        let info = [day_title(&c.day(s), chrono::Local::now().date_naive()), s.time.get(..5).unwrap_or("").to_string(), s.camera.clone(), s.badge().to_string(), bytes(s.files.iter().map(|f| f.size).sum())];
        let info = info.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        Some(
            div()
                .id("card-large")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgb(0x101012))
                .child(lumen_ui::glass::occluder())
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .h(px(h))
                        .relative()
                        .on_mouse_down(MouseButton::Left, cx.listener(|t, ev: &MouseDownEvent, _, cx| if ev.click_count == 2 { t.card_back(cx) }))
                        .children(large.or(small).map(|p| {
                            let z = p.size(0);
                            let (pw, ph) = (z.width.0 as f32, z.height.0 as f32);
                            let k = ((w - 24.) / pw).min((h - 24.) / ph);
                            img(p).absolute().left(px((w - pw * k) / 2.)).top(px((h - ph * k) / 2.)).w(px(pw * k)).h(px(ph * k))
                        }))
                        .when(waiting, |d| d.child(div().absolute().top(px(14.)).right(px(14.)).child(lumen_ui::controls::spinner(16., 0xffffff, window)))),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(FOOT_H))
                        .px(px(PAD))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .bg(rgb(pal().popover_bg))
                        .child(round_button("card-prev", "go-previous", 28., 14.).when(back.is_none(), |d| d.opacity(0.35)).on_click(cx.listener(move |t, _, _, cx| t.card_look(back, cx))))
                        .child(round_button("card-next", "go-next", 28., 14.).when(next.is_none(), |d| d.opacity(0.35)).on_click(cx.listener(move |t, _, _, cx| t.card_look(next, cx))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().text_size(px(13.)).child(format!("{}  ({} of {})", s.name, group(at + 1), group(shown.len()))))
                                .child(dim(info).truncate().text_size(px(11.))),
                        )
                        .when(!new, |d| d.child(dim("In your library")))
                        .when(new, |d| {
                            d.child(
                                div()
                                    .id("card-large-pick")
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .child(tick(on, false, false))
                                    .child(div().text_size(px(13.)).child("Import"))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        if let Some(c) = t.card() {
                                            c.set(i, !on);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(button("card-large-done", None, "Back").on_click(cx.listener(|t, _, _, cx| t.card_back(cx)))),
                )
                .into_any_element(),
        )
    }

    fn clear_card(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.card().filter(|c| c.confirm_clear) else { return };
        let rels: Vec<String> = c.list().iter().flat_map(|s| &s.files).filter(|f| f.known).map(|f| f.rel.clone()).collect();
        let path = format!("/api/import/card/{}/clear", c.hash);
        self.close_sheet(cx);
        self.run_clear(path, rels, cx);
    }

    pub fn import_card(&mut self, c: Card, cx: &mut Context<Self>) {
        let files: Vec<String> = c.list().iter().enumerate().filter(|(i, _)| !c.off.contains(i)).flat_map(|(_, s)| s.wanted(c.format)).map(|f| f.rel.clone()).collect();
        if files.is_empty() {
            return;
        }
        let name = c.name.read(cx).text().trim().to_string();
        let mut body = json!({"selected": files, "label": name});
        match c.into {
            Dest::None => {}
            Dest::New => body["new_album"] = json!(if name.is_empty() { c.folder("") } else { name }),
            Dest::Album(id) => {
                body["album_id"] = json!(id);
                self.note_album(id);
            }
        }
        // The folder's name is the engine's doing, the photos' dates are changed once they are in.
        let shift = c.ahead().filter(|_| c.fix_clock).map(|(_, _, y)| {
            body["future_days_off"] = json!(365 * y);
            let of = c.list().iter().filter(|s| s.day > today()).flat_map(|s| &s.files).map(|f| f.rel.clone()).collect();
            (365 * y, of)
        });
        self.remember();
        self.run_import(format!("/api/import/card/{}", c.hash), body, c.count(), shift.unwrap_or_default(), cx);
    }
}

fn pill(text: &'static str) -> gpui::Div {
    div().absolute().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(rgba(0x000000a0)).text_size(px(10.)).text_color(rgb(0xffffff)).child(text)
}

fn note(icon: &str, title: &str, line: &str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(symbol(icon, 40., pal().text_disabled))
        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string()))
        .child(dim(line.to_string()).max_w(px(440.)).text_center())
        .into_any_element()
}

fn reading((done, all): (u64, u64)) -> AnyElement {
    let part = if all > 0 { done as f32 / all as f32 } else { 0. };
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Reading the card…"))
        .child(div().w(px(280.)).h(px(5.)).rounded_full().overflow_hidden().bg(rgba(pal().placeholder)).child(div().h_full().w(relative(part)).rounded_full().bg(rgb(pal().accent))))
        .child(dim(if all > 0 { format!("{} of {} files", group(done as usize), group(all as usize)) } else { "Looking for photos".into() }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Vec<Shot> {
        let f = |rel: &str, dt: &str, known: bool| json!({"rel_path": rel, "name": rel.rsplit('/').next(), "size": 10, "capture_dt": dt, "in_library": known});
        shots(&json!([
            f("DCIM/1/A.ARW", "2026:12:05 10:00:00", true),
            f("DCIM/1/A.JPG", "2026:12:05 10:00:00", false),
            f("DCIM/1/B.ARW", "2026:12:06 11:00:00", false),
            f("DCIM/1/B.JPG", "2026:12:06 11:00:00", false),
            f("DCIM/1/C.JPG", "2026:12:06 09:00:00", false),
            f("PRIVATE/M.MP4", "2026:12:01 09:00:00", false),
            f("DCIM/2/B.ARW", "2026:12:01 08:00:00", false),
        ]))
    }

    #[test]
    fn raw_and_jpeg_are_one_photo() {
        let s = card();
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["C", "B", "A", "B", "M"]); // newest day first
        let new = |f: Format| s.iter().map(|s| s.wanted(f).count()).collect::<Vec<_>>();
        assert_eq!(new(Format::Raw), [1, 1, 0, 1, 1]); // A's RAW is in the library: done
        assert_eq!(new(Format::Jpeg), [1, 1, 1, 1, 1]);
        assert_eq!(new(Format::Both), [1, 2, 1, 1, 1]);
        assert_eq!(s[1].badge(), "RAW + JPEG");
        assert_eq!(s[1].face(), "DCIM/1/B.ARW");
    }

    #[test]
    fn days_and_rows() {
        let g = grid(&["b", "b", "b", "a"], 312., 100.);
        assert_eq!((g.cols, g.tile), (3, 100.));
        assert_eq!(g.lines.iter().map(|l| &l.2).collect::<Vec<_>>(), [&Line::Day(0), &Line::Tiles(0, 3), &Line::Day(3), &Line::Tiles(3, 4)]);
        let g = grid(&["b", "b", "b"], 206., 100.);
        assert_eq!((g.lines[1].2 == Line::Tiles(0, 2), g.lines[2].2 == Line::Tiles(2, 3)), (true, true));
    }

    #[test]
    fn clock() {
        assert_eq!(years_off("2027:12:16", 1), "2026:12:16");
        assert_eq!(years_off("", 1), "");
    }

    #[test]
    fn names() {
        assert_eq!(card_name("6530-6631"), "Memory Card");
        assert_eq!(card_name("SONY-CARD"), "SONY-CARD");
        assert_eq!(Format::parse(Format::Both.key()), Format::Both);
    }
}
