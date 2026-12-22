//! The Albums page: every album as a card with its key photo, how many photos it holds and
//! when they were taken. Moving the pointer across a cover skims through the album. Sorted by
//! name, by newest photo or by size; the search field filters by name.

use crate::{
    layout::{Dir, Rect},
    library::{Item, Scope},
    sidebar::group,
    Photos,
};
use gpui::{canvas, div, img, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, MouseButton, MouseMoveEvent, ObjectFit, Pixels, ScrollHandle, Window};
use lumen_ui::{controls::symbol, theme::*};
use std::collections::HashMap;
use std::rc::Rc;

pub const MIN_CARD: f32 = 130.;
pub const MAX_CARD: f32 = 380.;
pub const DEFAULT_CARD: f32 = 200.;
const PAD: f32 = 20.;
const GAP: f32 = 18.;
/// Name and facts under a cover.
const LABEL_H: f32 = 46.;
/// Photos a cover skims through, spread over the album.
const SKIM: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlbumSort {
    #[default]
    Name,
    Recent,
    Size,
}

impl AlbumSort {
    pub const ALL: [AlbumSort; 3] = [AlbumSort::Name, AlbumSort::Recent, AlbumSort::Size];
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
    /// Per album, dropped whenever the view is recomputed (library or members changed).
    pub facts: HashMap<i64, Rc<Facts>>,
    /// The album list arrived (an empty one is really empty).
    pub loaded: bool,
}

/// Where the cards go: as many columns as fit, stretched to fill the width.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cells {
    cols: usize,
    w: f32,
    top: f32,
}

impl Cells {
    fn new(width: f32, card: f32, top: f32) -> Cells {
        let inner = (width - 2. * PAD).max(card);
        let cols = (((inner + GAP) / (card + GAP)).floor() as usize).max(1);
        Cells { cols, w: (inner - GAP * (cols - 1) as f32) / cols as f32, top }
    }
    fn row_h(&self) -> f32 {
        self.w + LABEL_H + GAP
    }
    fn rect(&self, i: usize) -> Rect {
        Rect { x: PAD + (i % self.cols) as f32 * (self.w + GAP), y: self.top + (i / self.cols) as f32 * self.row_h(), w: self.w, h: self.w + LABEL_H }
    }
    fn height(&self, n: usize) -> f32 {
        self.top + n.div_ceil(self.cols) as f32 * self.row_h() + PAD
    }
    /// The cards touching `from..to` (content coordinates).
    fn visible(&self, n: usize, from: f32, to: f32) -> std::ops::Range<usize> {
        let row = |y: f32| ((y - self.top) / self.row_h()).floor().max(0.) as usize;
        (row(from) * self.cols).min(n)..((row(to) + 1) * self.cols).min(n)
    }
    fn neighbour(&self, i: usize, n: usize, dir: Dir) -> usize {
        match dir {
            Dir::Left => i.saturating_sub(1),
            Dir::Right => (i + 1).min(n - 1),
            Dir::Up => i.checked_sub(self.cols).unwrap_or(i),
            Dir::Down if i + self.cols < n => i + self.cols,
            // a shorter last row: its last card, if there is a row below at all
            Dir::Down if i / self.cols < (n - 1) / self.cols => n - 1,
            Dir::Down => i,
        }
    }
}

/// "March 2026", "Mar – Jun 2026", "Nov 2025 – Jan 2026" for "YYYY:MM" keys.
fn span_label(first: &str, last: &str) -> String {
    let month = |k: &str| chrono::NaiveDate::parse_from_str(&format!("{k}:01"), "%Y:%m:%d").ok();
    let (Some(a), Some(b)) = (month(first), month(last)) else { return String::new() };
    if a == b {
        a.format("%B %Y").to_string()
    } else if first.get(..4) == last.get(..4) {
        format!("{} – {}", a.format("%b"), b.format("%b %Y"))
    } else {
        format!("{} – {}", a.format("%b %Y"), b.format("%b %Y"))
    }
}

/// Up to `max` of `ids`, evenly spread, first and last included.
fn sample(ids: Vec<String>, max: usize) -> Vec<String> {
    let n = ids.len();
    if n <= max {
        return ids;
    }
    (0..max).map(|i| ids[i * (n - 1) / (max - 1)].clone()).collect()
}

fn facts_of<'a>(items: impl Iterator<Item = &'a Item>) -> Facts {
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
    Facts { span: span_label(lo.get(..7).unwrap_or(""), hi.get(..7).unwrap_or("")), newest: hi.to_string(), skim: sample(ids, SKIM) }
}

impl Photos {
    pub fn in_albums(&self) -> bool {
        self.scope == Scope::Albums
    }

    fn album_facts(&mut self, id: i64) -> Rc<Facts> {
        if let Some(f) = self.albums.facts.get(&id) {
            return f.clone();
        }
        let f = match self.org.members.get(&id) {
            Some(m) => facts_of(m.iter().filter_map(|id| self.lib.get(id)).filter(|it| Scope::Album(id).admits(it) && it.rating >= 0)),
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
    fn albums_shown(&mut self, cx: &gpui::App) -> Vec<i64> {
        let q = self.find.field.as_ref().map(|(f, _)| f.read(cx).text().trim().to_lowercase()).unwrap_or_default();
        let mut v: Vec<(i64, String, usize)> = self
            .org
            .albums
            .iter()
            .map(|a| (a.id, a.name.to_lowercase(), a.count))
            .filter(|(_, name, _)| q.split_whitespace().all(|w| name.contains(w)))
            .collect();
        match self.albums.sort {
            AlbumSort::Name => v.sort_by(|a, b| crate::library::natural(&a.1, &b.1)),
            AlbumSort::Size => v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1))),
            AlbumSort::Recent => {
                let newest: HashMap<i64, Rc<Facts>> = v.iter().map(|a| (a.0, self.album_facts(a.0))).collect();
                v.sort_by(|a, b| newest[&b.0].newest.cmp(&newest[&a.0].newest).then_with(|| a.1.cmp(&b.1)));
            }
        }
        v.into_iter().map(|a| a.0).collect()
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

    fn album_cells(&self) -> Cells {
        Cells::new(self.viewport.get().w, self.albums.card, TOOLBAR_H + 12.)
    }

    /// Moves the keyboard to card `f(current, count)` and scrolls it into view.
    fn move_album_cursor(&mut self, f: impl Fn(Option<usize>, usize, &Cells) -> usize, cx: &mut Context<Self>) {
        let ids = self.albums_shown(cx);
        if ids.is_empty() {
            return;
        }
        let cells = self.album_cells();
        let now = self.albums.cursor.and_then(|c| ids.iter().position(|i| *i == c));
        let i = f(now, ids.len(), &cells).min(ids.len() - 1);
        self.albums.cursor = Some(ids[i]);
        self.albums.skim = None;
        let (r, vh, top) = (cells.rect(i), self.viewport.get().h, -f32::from(self.albums.scroll.offset().y));
        let to = if r.y - cells.top < top {
            r.y - cells.top
        } else if r.y + r.h + 12. > top + vh {
            r.y + r.h + 12. - vh
        } else {
            top
        };
        self.albums.scroll.set_offset(gpui::point(px(0.), px(-to.max(0.))));
        cx.notify();
    }

    pub fn step_albums(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.move_album_cursor(|now, n, c| now.map_or(0, |i| c.neighbour(i, n, dir)), cx)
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
        let ids = self.albums_shown(cx);
        if ids.is_empty() {
            return crate::view::empty_state("edit-find", "No Results", "No album has that name.");
        }
        let vs = window.viewport_size();
        let side = if self.sidebar_shown() { SIDEBAR_W + INSET } else { 0. };
        let mut vp = self.viewport.get();
        if vp.w < 1. {
            vp = Rect { x: INSET + side, y: 0., w: f32::from(vs.width) - INSET * 2. - side, h: f32::from(vs.height) };
            self.viewport.set(vp);
        }
        let cells = self.album_cells();
        let searching = self.find.field.as_ref().is_some_and(|(f, _)| !f.read(cx).text().trim().is_empty());
        // the last cell makes a new album
        let n = ids.len() + usize::from(!searching);
        let top = -f32::from(self.albums.scroll.offset().y);
        let scale = window.scale_factor();
        let mut cards = Vec::new();
        for i in cells.visible(n, top - 300., top + vp.h + 300.) {
            let r = cells.rect(i);
            cards.push(match ids.get(i) {
                Some(&id) => self.album_card(id, r, scale, cx),
                None => new_album_card(r, cx),
            });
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
                    .child(div().relative().w_full().h(px(cells.height(n))).children(cards)),
            )
            .child(measure)
            .child(lumen_ui::scroll::smooth(self.albums.scroll.clone(), "photos-albums"))
            .into_any_element()
    }

    fn album_card(&mut self, id: i64, r: Rect, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(a) = self.album(id).cloned() else { return div().into_any_element() };
        let facts = self.album_facts(id);
        let need = |it: &Item| {
            let a = it.aspect();
            (r.w * scale * a.max(1. / a)) as u32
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
            .size(px(r.w))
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

fn new_album_card(r: Rect, cx: &mut Context<Photos>) -> AnyElement {
    div()
        .id("album-card-new")
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .size(px(r.w))
        .rounded(px(12.))
        .border_1()
        .border_dashed()
        .border_color(rgba((pal().text_dim << 8) | 0x80))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .text_size(px(13.))
        .text_color(rgb(pal().text_dim))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(pal().hover)))
        .child(symbol("list-add", 24., pal().text_dim))
        .child("New Album")
        .on_click(cx.listener(|this, _, _, cx| this.start_new_album(cx)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_fill_and_move() {
        let c = Cells::new(900., 200., 60.);
        assert_eq!(c.cols, 4);
        assert!((c.rect(3).x + c.w + PAD - 900.).abs() < 0.01);
        assert_eq!(c.rect(4).x, PAD);
        // 10 cards: rows of 4, 4, 2
        assert_eq!(c.neighbour(1, 10, Dir::Down), 5);
        assert_eq!(c.neighbour(7, 10, Dir::Down), 9);
        assert_eq!(c.neighbour(8, 10, Dir::Down), 8);
        assert_eq!(c.neighbour(2, 10, Dir::Up), 2);
        assert_eq!(c.neighbour(9, 10, Dir::Right), 9);
        assert_eq!(c.visible(10, -300., 10.), 0..4);
        assert_eq!(c.visible(10, 0., 5000.), 0..10);
        assert_eq!(Cells::new(100., 200., 60.).cols, 1);
    }

    #[test]
    fn spans_and_samples() {
        assert_eq!(span_label("2026:03", "2026:03"), "March 2026");
        assert_eq!(span_label("2026:03", "2026:06"), "Mar – Jun 2026");
        assert_eq!(span_label("2025:11", "2026:01"), "Nov 2025 – Jan 2026");
        assert_eq!(span_label("", ""), "");
        let ids: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let s = sample(ids.clone(), 24);
        assert_eq!((s.len(), s[0].as_str(), s[23].as_str()), (24, "0", "99"));
        assert_eq!(sample(ids[..5].to_vec(), 24).len(), 5);
    }
}
