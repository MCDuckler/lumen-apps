//! The Albums page: every album as a card with its key photo, how many photos it holds and
//! when they were taken. Moving the pointer across a cover skims through the album; the menu
//! there makes the photo shown its cover. Pinned albums come first; then by newest photo (a
//! section per year), by name or by size. The search field filters by name.

use crate::{
    layout::{Dir, Rect},
    library::{Item, Scope},
    sidebar::group,
    Photos,
};
use gpui::{canvas, div, img, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, MouseButton, MouseMoveEvent, ObjectFit, Pixels, ScrollHandle, Window};
use lumen_ui::{controls::symbol, theme::*};
use serde::Deserialize;
use std::collections::HashMap;
use std::rc::Rc;

pub const MIN_CARD: f32 = 130.;
pub const MAX_CARD: f32 = 380.;
pub const DEFAULT_CARD: f32 = 200.;
const PAD: f32 = 20.;
const GAP: f32 = 18.;
/// Name and facts under a cover.
const LABEL_H: f32 = 46.;
/// Height of a cover to its width.
const SHAPE: f32 = 0.75;
/// A section's heading.
const HEAD_H: f32 = 48.;
/// Photos a cover skims through, spread over the album.
const SKIM: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlbumSort {
    #[default]
    Recent,
    Name,
    Size,
}

impl AlbumSort {
    pub const ALL: [AlbumSort; 3] = [AlbumSort::Recent, AlbumSort::Name, AlbumSort::Size];
    pub fn key(self) -> &'static str {
        match self {
            AlbumSort::Name => "name",
            AlbumSort::Recent => "recent",
            AlbumSort::Size => "size",
        }
    }
    pub fn parse(s: &str) -> AlbumSort {
        AlbumSort::ALL.into_iter().find(|x| x.key() == s).unwrap_or_default()
    }
}

/// Changes from an album's menu.
#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub enum AlbumDo {
    Pin(i64, bool),
    /// None: the best rated photo again.
    Cover(i64, Option<String>),
}

struct Section {
    /// Empty: no heading.
    title: String,
    ids: Vec<i64>,
}

/// What a card says about its album, worked out from the members.
#[derive(Default)]
pub struct Facts {
    span: String,
    newest: String,
    skim: Vec<String>,
}

#[derive(Default)]
pub struct Overview {
    pub sort: AlbumSort,
    pub card: f32,
    pub scroll: ScrollHandle,
    /// The album the keyboard is on.
    pub cursor: Option<i64>,
    /// The cover under the pointer and which of its skim photos shows.
    pub skim: Option<(i64, usize)>,
    /// Only those that are published as a gallery.
    pub only_live: bool,
    /// Per album, dropped whenever the view is recomputed (library or members changed).
    pub facts: HashMap<i64, Rc<Facts>>,
    /// The album list arrived (an empty one is really empty).
    pub loaded: bool,
}

/// Where the cards go: sections of as many columns as fit, stretched to fill the width.
struct Cells {
    cols: usize,
    cards: Vec<Rect>,
    /// y of each section's heading.
    heads: Vec<f32>,
    h: f32,
}

impl Cells {
    /// `sections`: whether it has a heading, and its number of cards.
    fn new(width: f32, card: f32, top: f32, sections: &[(bool, usize)]) -> Cells {
        let inner = (width - 2. * PAD).max(card);
        let cols = (((inner + GAP) / (card + GAP)).floor() as usize).max(1);
        let w = (inner - GAP * (cols - 1) as f32) / cols as f32;
        let h = (w * SHAPE).round() + LABEL_H;
        let (mut y, mut cards, mut heads) = (top, Vec::new(), Vec::new());
        for (head, n) in sections {
            heads.push(y);
            if *head {
                y += HEAD_H;
            }
            for i in 0..*n {
                cards.push(Rect { x: PAD + (i % cols) as f32 * (w + GAP), y: y + (i / cols) as f32 * (h + GAP), w, h });
            }
            y += n.div_ceil(cols) as f32 * (h + GAP);
        }
        Cells { cols, cards, heads, h: y + PAD }
    }
    fn row_h(&self) -> f32 {
        self.cards.first().map_or(1., |r| r.h + GAP)
    }
    fn neighbour(&self, i: usize, dir: Dir) -> usize {
        let n = self.cards.len();
        let at = self.cards[i];
        // the nearest row that way, there the card in this column or the row's last
        let in_row = |y: f32| (0..n).filter(|j| self.cards[*j].y == y && self.cards[*j].x <= at.x + 1.).next_back().unwrap_or(i);
        match dir {
            Dir::Left => i.saturating_sub(1),
            Dir::Right => (i + 1).min(n - 1),
            Dir::Up => self.cards[..i].iter().rev().find(|r| r.y < at.y).map_or(i, |r| in_row(r.y)),
            Dir::Down => self.cards[i..].iter().find(|r| r.y > at.y).map_or(i, |r| in_row(r.y)),
        }
    }
}

fn date(k: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(k.get(..10)?, "%Y:%m:%d").ok()
}

/// "26 Dec 2025", "3 – 9 Jul 2026", "Mar – Jun 2026", "Nov 2025 – Jan 2026" for capture dates.
fn span_label(first: &str, last: &str) -> String {
    use chrono::Datelike;
    let (Some(a), Some(b)) = (date(first), date(last)) else { return String::new() };
    let (from, to) = if a == b {
        return a.format("%-d %b %Y").to_string();
    } else if (a.year(), a.month()) == (b.year(), b.month()) {
        ("%-d", "%-d %b %Y")
    } else if a.year() == b.year() {
        ("%b", "%b %Y")
    } else {
        ("%b %Y", "%b %Y")
    };
    format!("{} – {}", a.format(from), b.format(to))
}

/// The date an album's name begins with ("25_Dec26_…", "26_Jul_…", "26_…"): as a capture date
/// for sorting, and in words.
fn name_date(name: &str) -> Option<(String, String)> {
    let mut parts = name.split(['_', ' ']);
    let yy = parts.next().filter(|p| p.len() == 2)?.parse::<i32>().ok().filter(|y| (10..60).contains(y))?;
    let year = 2000 + yy;
    let next = parts.next()?;
    let word = next.trim_end_matches(|c: char| c.is_ascii_digit());
    const MONTHS: [&[&str]; 12] = [&["jan"], &["feb"], &["mar", "mär"], &["apr"], &["may", "mai"], &["jun"], &["jul"], &["aug"], &["sep"], &["oct", "okt"], &["nov"], &["dec", "dez"]];
    let month = MONTHS.iter().position(|m| m.contains(&word.to_lowercase().as_str())).map(|m| m as u32 + 1);
    let day = month.and_then(|m| chrono::NaiveDate::from_ymd_opt(year, m, next[word.len()..].parse().ok()?));
    Some(match (month, day) {
        (_, Some(d)) => (d.format("%Y:%m:%d").to_string(), d.format("%-d %b %Y").to_string()),
        (Some(m), _) => (format!("{year}:{m:02}:01"), chrono::NaiveDate::from_ymd_opt(year, m, 1)?.format("%b %Y").to_string()),
        _ => (format!("{year}:01:01"), year.to_string()),
    })
}

/// Up to `max` of `ids`, evenly spread, first and last included.
fn sample(ids: Vec<String>, max: usize) -> Vec<String> {
    let n = ids.len();
    if n <= max {
        return ids;
    }
    (0..max).map(|i| ids[i * (n - 1) / (max - 1)].clone()).collect()
}

fn facts_of<'a>(name: &str, items: impl Iterator<Item = &'a Item>) -> Facts {
    let (mut lo, mut hi, mut ids) = ("", "", Vec::new());
    for it in items {
        ids.push(it.id.clone());
        let Some(d) = it.capture_dt.as_deref().filter(|d| !d.is_empty()) else { continue };
        if lo.is_empty() || d < lo {
            lo = d;
        }
        if d > hi {
            hi = d;
        }
    }
    // A camera whose clock was never set says 2014: then the date in the name counts.
    if let Some((day, words)) = name_date(name) {
        if !(lo.get(..4)..=hi.get(..4)).contains(&day.get(..4)) {
            return Facts { span: words, newest: day, skim: sample(ids, SKIM) };
        }
    }
    Facts { span: span_label(lo, hi), newest: hi.to_string(), skim: sample(ids, SKIM) }
}

impl Photos {
    pub fn in_albums(&self) -> bool {
        self.scope == Scope::Albums
    }

    fn album_facts(&mut self, id: i64) -> Rc<Facts> {
        if let Some(f) = self.albums.facts.get(&id) {
            return f.clone();
        }
        let name = self.album(id).map(|a| a.name.clone()).unwrap_or_default();
        let f = match self.org.members.get(&id) {
            Some(m) => facts_of(&name, m.iter().filter_map(|id| self.lib.get(id)).filter(|it| Scope::Album(id).admits(it) && it.rating >= 0)),
            // until the members are here the key photo's date has to do for sorting
            None => {
                let cover = self.album(id).and_then(|a| a.cover_id.as_deref()).and_then(|c| self.lib.get(c));
                Facts { newest: cover.and_then(|c| c.capture_dt.clone()).unwrap_or_default(), ..Default::default() }
            }
        };
        let f = Rc::new(f);
        self.albums.facts.insert(id, f.clone());
        f
    }

    /// The albums shown, in order.
    fn album_sections(&mut self, cx: &gpui::App) -> Vec<Section> {
        let q = self.find.field.as_ref().map(|(f, _)| f.read(cx).text().trim().to_lowercase()).unwrap_or_default();
        let live = self.albums.only_live;
        let mut v: Vec<(i64, String, usize, bool)> = self
            .org
            .albums
            .iter()
            .filter(|a| !live || a.published > 0)
            .map(|a| (a.id, a.name.to_lowercase(), a.count, a.pinned))
            .filter(|(_, name, ..)| q.split_whitespace().all(|w| name.contains(w)))
            .collect();
        let newest: HashMap<i64, String> = v.iter().map(|a| (a.0, self.album_facts(a.0).newest.clone())).collect();
        match self.albums.sort {
            AlbumSort::Name => v.sort_by(|a, b| crate::library::natural(&a.1, &b.1)),
            AlbumSort::Size => v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1))),
            AlbumSort::Recent => v.sort_by(|a, b| newest[&b.0].cmp(&newest[&a.0]).then_with(|| crate::library::natural(&a.1, &b.1))),
        }
        let (top, rest): (Vec<_>, Vec<_>) = v.into_iter().partition(|a| a.3);
        let mut out = Vec::new();
        if !top.is_empty() {
            out.push(Section { title: "Pinned".into(), ids: top.iter().map(|a| a.0).collect() });
        }
        for a in rest {
            let title = match self.albums.sort {
                AlbumSort::Recent => newest[&a.0].get(..4).unwrap_or("No Date").to_string(),
                _ if top.is_empty() => String::new(),
                _ => "All Albums".to_string(),
            };
            match out.last_mut() {
                Some(s) if s.title == title => s.ids.push(a.0),
                _ => out.push(Section { title, ids: vec![a.0] }),
            }
        }
        out
    }

    fn albums_shown(&mut self, cx: &gpui::App) -> Vec<i64> {
        self.album_sections(cx).into_iter().flat_map(|s| s.ids).collect()
    }

    pub fn toggle_live_albums(&mut self, cx: &mut Context<Self>) {
        self.albums.only_live = !self.albums.only_live;
        self.albums.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    pub fn on_album_do(&mut self, what: &AlbumDo, _: &mut Window, cx: &mut Context<Self>) {
        let what = what.clone();
        cx.spawn(async move |this, cx| {
            let w = what.clone();
            let r = cx
                .background_executor()
                .spawn(async move {
                    match &w {
                        AlbumDo::Pin(id, on) => crate::api::pin_album(*id, *on),
                        AlbumDo::Cover(id, photo) => crate::api::set_album_cover(*id, photo.as_deref()),
                    }
                })
                .await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(()) => {
                    if let AlbumDo::Cover(id, Some(_)) = what {
                        let name = t.album(id).map(|a| a.name.clone()).unwrap_or_default();
                        t.toast(format!("New cover for “{name}”"), false, cx);
                    }
                    t.load_albums(cx);
                }
                Err(e) => t.toast(format!("Couldn't change the album: {e}"), false, cx),
            });
        })
        .detach();
    }

    /// The photo a cover shows while the pointer skims over it.
    pub fn skimmed(&self, album: i64) -> Option<String> {
        let (id, at) = self.albums.skim.filter(|s| s.0 == album)?;
        let skim = &self.albums.facts.get(&id)?.skim;
        skim.get(at.min(skim.len().checked_sub(1)?)).cloned()
    }

    pub fn set_album_sort(&mut self, s: AlbumSort, cx: &mut Context<Self>) {
        self.albums.sort = s;
        self.albums.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.remember();
        cx.notify();
    }

    pub fn zoom_albums(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.albums.card = (self.albums.card * factor).clamp(MIN_CARD, MAX_CARD);
        self.remember();
        cx.notify();
    }

    fn album_cells(&self, sections: &[Section]) -> Cells {
        let s: Vec<(bool, usize)> = sections.iter().map(|s| (!s.title.is_empty(), s.ids.len())).collect();
        Cells::new(self.viewport.get().w, self.albums.card, TOOLBAR_H + if s.first().is_some_and(|s| s.0) { 0. } else { 12. }, &s)
    }

    /// Moves the keyboard to card `f(current, count)` and scrolls it into view.
    fn move_album_cursor(&mut self, f: impl Fn(Option<usize>, usize, &Cells) -> usize, cx: &mut Context<Self>) {
        let sections = self.album_sections(cx);
        let cells = self.album_cells(&sections);
        let ids: Vec<i64> = sections.into_iter().flat_map(|s| s.ids).collect();
        if ids.is_empty() {
            return;
        }
        let now = self.albums.cursor.and_then(|c| ids.iter().position(|i| *i == c));
        let i = f(now, ids.len(), &cells).min(ids.len() - 1);
        self.albums.cursor = Some(ids[i]);
        self.albums.skim = None;
        let (r, vh, top) = (cells.cards[i], self.viewport.get().h, -f32::from(self.albums.scroll.offset().y));
        // room for the toolbar and the heading above
        let above = if r.y <= cells.cards[0].y { r.y } else { TOOLBAR_H + HEAD_H };
        let to = if r.y - above < top {
            r.y - above
        } else if r.y + r.h + 12. > top + vh {
            r.y + r.h + 12. - vh
        } else {
            top
        };
        self.albums.scroll.set_offset(gpui::point(px(0.), px(-to.max(0.))));
        cx.notify();
    }

    pub fn step_albums(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.move_album_cursor(|now, _, c| now.map_or(0, |i| c.neighbour(i, dir)), cx)
    }

    pub fn page_albums(&mut self, down: bool, cx: &mut Context<Self>) {
        let vh = self.viewport.get().h;
        self.move_album_cursor(
            |now, n, c| {
                let by = ((vh * 0.85 / c.row_h()).floor() as usize).max(1) * c.cols;
                let i = now.unwrap_or(0);
                if down { (i + by).min(n - 1) } else { i.saturating_sub(by) }
            },
            cx,
        )
    }

    pub fn jump_albums(&mut self, end: bool, cx: &mut Context<Self>) {
        self.move_album_cursor(|_, n, _| if end { n - 1 } else { 0 }, cx)
    }

    /// Enter: the album the keyboard is on, or the only one a search left.
    pub fn open_album_at_cursor(&mut self, cx: &mut Context<Self>) {
        let ids = self.albums_shown(cx);
        let to = self.albums.cursor.filter(|c| ids.contains(c)).or(if ids.len() == 1 { Some(ids[0]) } else { None });
        if let Some(id) = to {
            self.open_album_card(id, cx);
        }
    }

    fn open_album_card(&mut self, id: i64, cx: &mut Context<Self>) {
        self.albums.cursor = Some(id);
        self.albums.skim = None;
        self.set_scope(Scope::Album(id), cx);
    }

    pub fn albums_subtitle(&self) -> String {
        let n = self.org.albums.len();
        let live = self.org.albums.iter().filter(|a| a.published > 0).count();
        if self.albums.only_live {
            return format!("{} published of {} albums", group(live), group(n));
        }
        let mut s = format!("{} {}", group(n), if n == 1 { "album" } else { "albums" });
        if live > 0 {
            s.push_str(&format!(" · {} published", group(live)));
        }
        s
    }

    pub fn albums_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.albums.loaded && self.org.albums.is_empty() {
            return crate::view::empty_state("folder-pictures", "Loading Albums…", "");
        }
        if self.org.albums.is_empty() {
            return crate::view::empty_state("folder-pictures", "No Albums", "Select photos and press Ctrl+N to make an album of them.");
        }
        let sections = self.album_sections(cx);
        if sections.is_empty() {
            return match self.albums.only_live && !self.org.albums.iter().any(|a| a.published > 0) {
                true => crate::view::empty_state("globe", "Nothing Published", "Publish an album as a gallery from its menu."),
                false => crate::view::empty_state("edit-find", "No Results", "No album has that name."),
            };
        }
        let vs = window.viewport_size();
        let side = if self.sidebar_shown() { SIDEBAR_W + INSET } else { 0. };
        let mut vp = self.viewport.get();
        if vp.w < 1. {
            vp = Rect { x: INSET + side, y: 0., w: f32::from(vs.width) - INSET * 2. - side, h: f32::from(vs.height) };
            self.viewport.set(vp);
        }
        let cells = self.album_cells(&sections);
        let top = -f32::from(self.albums.scroll.offset().y);
        let scale = window.scale_factor();
        let near = |y: f32, h: f32| y + h > top - 300. && y < top + vp.h + 300.;
        let mut cards = Vec::new();
        let mut i = 0;
        for (s, y) in sections.iter().zip(&cells.heads) {
            if !s.title.is_empty() && near(*y, HEAD_H) {
                let photos: usize = s.ids.iter().filter_map(|id| self.album(*id)).map(|a| a.count).sum();
                let n = s.ids.len();
                cards.push(
                    div()
                        .absolute()
                        .left(px(PAD))
                        .right(px(PAD))
                        .top(px(*y))
                        .h(px(HEAD_H - 10.))
                        .flex()
                        .items_end()
                        .gap(px(9.))
                        .child(div().text_size(px(20.)).line_height(px(24.)).font_weight(gpui::FontWeight::BOLD).child(s.title.clone()))
                        .child(div().text_size(px(12.)).line_height(px(20.)).text_color(rgb(pal().text_dim)).child(format!(
                            "{} {} · {} photos",
                            group(n),
                            if n == 1 { "album" } else { "albums" },
                            group(photos)
                        )))
                        .into_any_element(),
                );
            }
            for id in &s.ids {
                let r = cells.cards[i];
                i += 1;
                if near(r.y, r.h) {
                    cards.push(self.album_card(*id, r, scale, cx));
                }
            }
        }
        if self.thumbs.pending_visible() {
            self.tick_soon(cx);
        }
        let (viewport, me) = (self.viewport.clone(), cx.entity_id());
        let measure = canvas(
            move |b: Bounds<Pixels>, _, cx| {
                let now = Rect { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height) };
                let was = viewport.replace(now);
                if (was.w - now.w).abs() > 0.5 || (was.h - now.h).abs() > 0.5 {
                    cx.notify(me); // laid out for the old size
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("albums")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.albums.scroll)
                    .child(div().relative().w_full().h(px(cells.h)).children(cards)),
            )
            .child(measure)
            // a sheet over the page scrolls itself
            .when(self.org.sheet.is_none(), |d| d.child(lumen_ui::scroll::smooth(self.albums.scroll.clone(), "photos-albums")))
            .into_any_element()
    }

    fn album_card(&mut self, id: i64, r: Rect, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(a) = self.album(id).cloned() else { return div().into_any_element() };
        let facts = self.album_facts(id);
        let need = |it: &Item| {
            // the long edge of a picture that fills the cover
            let a = it.aspect();
            let h = (r.w / a).max(r.w * SHAPE);
            (h * a.max(1.) * scale) as u32
        };
        let cover = a.cover_id.as_deref().and_then(|c| self.lib.get(c)).cloned();
        let mut shown = cover.and_then(|it| self.thumbs.get(&it, need(&it)));
        let skim = self.albums.skim.filter(|s| s.0 == id && facts.skim.len() > 1).map(|s| s.1.min(facts.skim.len() - 1));
        if let Some(at) = skim {
            // all of them are asked for, so the next ones are there when the pointer is;
            // the one under the pointer last: the newest request is served first
            for i in (0..facts.skim.len()).filter(|i| *i != at).chain([at]) {
                let Some(it) = self.lib.get(&facts.skim[i]).cloned() else { continue };
                let t = self.thumbs.get(&it, need(&it).min(512));
                if i == at {
                    shown = t.or(shown);
                }
            }
        }
        let current = self.albums.cursor == Some(id);
        let mut line = if a.count == 0 { "Empty".to_string() } else { format!("{} {}", group(a.count), if a.count == 1 { "photo" } else { "photos" }) };
        if !facts.span.is_empty() {
            line.push_str(&format!(" · {}", facts.span));
        }
        let n = facts.skim.len();
        let picture = div()
            .id(("album-cover", id as usize))
            .relative()
            .w(px(r.w))
            .h(px(r.h - LABEL_H))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(rgba(pal().placeholder))
            .map(|d| match shown {
                Some(t) => d.child(img(t).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover)),
                None => d.flex().items_center().justify_center().child(symbol("folder-pictures", 34., pal().text_dim)),
            })
            // GPUI rounds the whole image, not the part that Cover leaves in view: a ring in the
            // page's colour cuts the corners
            .child(div().absolute().inset(px(-12.)).border(px(12.)).rounded(px(24.)).border_color(rgb(pal().window_bg)))
            .when(a.published > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .size(px(22.))
                        .rounded_full()
                        .bg(rgba(0x00000080))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(symbol("globe", 12., 0xffffff)),
                )
            })
            .children(skim.map(|at| {
                // where in the album the pointer is
                div().absolute().left(px(10.)).right(px(10.)).bottom(px(8.)).h(px(3.)).rounded_full().bg(rgba(0x00000066)).child(
                    div().h_full().rounded_full().bg(rgb(0xffffff)).w(gpui::relative((at + 1) as f32 / n as f32)),
                )
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(12.))
                    .map(|d| if current { d.border(px(3.)).border_color(rgb(pal().accent)) } else { d.border_1().border_color(rgba(pal().hover)) }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if n < 2 {
                    return;
                }
                let x = (f32::from(ev.position.x) - this.viewport.get().x - r.x) / r.w;
                let at = Some((id, ((x.clamp(0., 1.) * n as f32) as usize).min(n - 1)));
                if this.albums.skim != at {
                    this.albums.skim = at;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over && this.albums.skim.is_some_and(|s| s.0 == id) {
                    this.albums.skim = None;
                    cx.notify();
                }
            }));
        div()
            .id(("album-card", id as usize))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .cursor_pointer()
            .child(picture)
            .child(div().mt(px(8.)).truncate().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(a.name.clone()))
            .child(div().mt(px(1.)).truncate().text_size(px(11.5)).text_color(rgb(pal().text_dim)).child(line))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| {
                cx.stop_propagation();
                this.album_menu(id, ev, w, cx)
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.open_album_card(id, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_fill_and_move() {
        // 4 columns: a pinned pair, then rows of 4, 4, 2
        let c = Cells::new(900., 200., 60., &[(true, 2), (true, 10)]);
        assert_eq!((c.cols, c.cards.len()), (4, 12));
        let last = c.cards[5];
        assert!((last.x + last.w + PAD - 900.).abs() < 0.01);
        assert_eq!((c.heads[0], c.cards[0].y), (60., 60. + HEAD_H));
        assert_eq!(c.cards[2].y, c.heads[1] + HEAD_H);
        assert_eq!(c.neighbour(1, Dir::Down), 3); // into the next section, same column
        assert_eq!(c.neighbour(5, Dir::Up), 1); // a shorter row: its last
        assert_eq!(c.neighbour(9, Dir::Down), 11);
        assert_eq!(c.neighbour(11, Dir::Down), 11);
        assert_eq!(c.neighbour(0, Dir::Up), 0);
        assert_eq!(c.neighbour(11, Dir::Right), 11);
        assert_eq!(Cells::new(100., 200., 60., &[(false, 3)]).cols, 1);
    }

    #[test]
    fn dates_from_names() {
        let d = |n: &str| name_date(n).map(|d| (d.0, d.1));
        assert_eq!(d("25_Dec26_OhneHosenCreeps"), Some(("2025:12:26".into(), "26 Dec 2025".into())));
        assert_eq!(d("26_Jul_Emma23"), Some(("2026:07:01".into(), "Jul 2026".into())));
        assert_eq!(d("26_Marokko"), Some(("2026:01:01".into(), "2026".into())));
        assert_eq!((d("67"), d("Gaffenberg 25 01"), d("26gaff")), (None, None, None));
    }

    #[test]
    fn spans_and_samples() {
        assert_eq!(span_label("2026:03:05 10:00:00", "2026:03:05 11:00:00"), "5 Mar 2026");
        assert_eq!(span_label("2026:03:05", "2026:03:09"), "5 – 9 Mar 2026");
        assert_eq!(span_label("2026:03:01", "2026:06:01"), "Mar – Jun 2026");
        assert_eq!(span_label("2025:11:01", "2026:01:01"), "Nov 2025 – Jan 2026");
        assert_eq!(span_label("", ""), "");
        let ids: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let s = sample(ids.clone(), 24);
        assert_eq!((s.len(), s[0].as_str(), s[23].as_str()), (24, "0", "99"));
        assert_eq!(sample(ids[..5].to_vec(), 24).len(), 5);
    }
}
