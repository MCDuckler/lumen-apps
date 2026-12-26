//! Go To (Ctrl+P): type part of a name and Enter goes there. It finds albums, boards, months
//! and years, folders, the sidebar's places and every command; the last row searches the
//! photos for what was typed.

use crate::{
    browse::{Filter, Sort},
    commands::{key_label, Cmd, COMMANDS},
    library::{month_title, Scope},
    organize::Sheet,
    places::{Anchor, Place},
    sidebar::group,
    Level, Photos,
};
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, Entity, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton, ObjectFit, RenderImage, ScrollHandle, SharedString, StyledText, Subscription, Window};
use lumen_ui::{
    controls::symbol,
    input::{InputEvent, TextInput},
    theme::*,
};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

const TOP: f32 = 92.;
const WIDTH: f32 = 580.;
const ROW_H: f32 = 46.;
const HEAD_H: f32 = 30.;
const LIST_H: f32 = 408.;
const ICON: f32 = 32.;
/// Rows per kind while several kinds match.
const EACH: usize = 5;
const MOST: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Place,
    Album,
    Board,
    Date,
    Folder,
    Command,
}

impl Kind {
    const ALL: [Kind; 6] = [Kind::Place, Kind::Album, Kind::Board, Kind::Date, Kind::Folder, Kind::Command];
    fn title(self) -> &'static str {
        match self {
            Kind::Place => "Places",
            Kind::Album => "Albums",
            Kind::Board => "Boards",
            Kind::Date => "Dates",
            Kind::Folder => "Folders",
            Kind::Command => "Commands",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum To {
    Place(Scope),
    Album(i64),
    Board(i64),
    /// "2026:03" or "2026".
    Date(String),
    Folder(u64),
    /// Index in `COMMANDS`.
    Command(usize),
}

impl To {
    fn kind(&self) -> Kind {
        match self {
            To::Place(_) => Kind::Place,
            To::Album(_) => Kind::Album,
            To::Board(_) => Kind::Board,
            To::Date(_) => Kind::Date,
            To::Folder(_) => Kind::Folder,
            To::Command(_) => Kind::Command,
        }
    }
}

struct Entry {
    to: To,
    name: String,
    /// `name` for comparing, one char for each of its chars.
    plain: Vec<char>,
    /// Other words it is found by ("2026-03").
    also: String,
    /// Dim, after the name: where a folder is.
    note: String,
    /// At the row's end: how many photos, or a command's key.
    side: String,
    /// The photo on its icon.
    cover: Option<String>,
}

impl Entry {
    fn new(to: To, name: impl Into<String>) -> Entry {
        let name = name.into();
        Entry { to, plain: name.chars().map(plain).collect(), name, also: String::new(), note: String::new(), side: String::new(), cover: None }
    }
}

/// Lower case, without the marks people leave out when typing.
fn plain(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ä' | 'à' | 'á' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ø' => 'o',
        'ü' | 'ú' | 'ù' | 'û' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ß' => 's',
        c => c,
    }
}

/// How well `words` fit (less is better) and where they are in the name; None unless all are
/// in it. Best at the name's start, then at a word's.
fn fit(e: &Entry, words: &[Vec<char>]) -> Option<(usize, Vec<Range<usize>>)> {
    let n = &e.plain;
    let word_at = |i: usize| i == 0 || !n[i - 1].is_alphanumeric() || n[i - 1].is_ascii_digit() != n[i].is_ascii_digit();
    let (mut score, mut at) = (0, Vec::new());
    for w in words {
        let best = (0..(n.len() + 1).saturating_sub(w.len()))
            .filter(|&i| n[i..i + w.len()] == w[..])
            .map(|i| (if i == 0 { 0 } else if word_at(i) { 1 } else { 2 }, i))
            .min();
        match best {
            Some((s, i)) => {
                score += s;
                at.push(i..i + w.len());
            }
            None if e.also.contains(&w.iter().collect::<String>()) => score += 1,
            None => return None,
        }
    }
    // the whole name typed out comes before longer ones
    let whole = words.iter().map(Vec::len).sum::<usize>() + words.len() - 1 == n.len();
    Some((score * 2 + usize::from(!whole), at))
}

#[derive(Debug, Clone, PartialEq)]
enum Row {
    Head(String),
    /// An entry, and which chars of its name were typed.
    Hit(usize, Vec<Range<usize>>),
    /// Search the whole library for the text.
    Search(String),
}

impl Row {
    fn h(&self) -> f32 {
        if matches!(self, Row::Head(_)) { HEAD_H } else { ROW_H }
    }
}

/// The rows for what is typed. Nothing yet: the places and the first albums.
fn rows(entries: &[Entry], typed: &str) -> Vec<Row> {
    let words: Vec<Vec<char>> = typed.split_whitespace().map(|w| w.chars().map(plain).collect()).collect();
    let mut out = Vec::new();
    if words.is_empty() {
        for (kind, title) in [(Kind::Album, "Recent Albums"), (Kind::Place, "Places")] {
            let ids: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].to.kind() == kind).take(EACH).collect();
            if !ids.is_empty() {
                out.push(Row::Head(title.into()));
                out.extend(ids.into_iter().map(|i| Row::Hit(i, Vec::new())));
            }
        }
        return out;
    }
    let mut kinds: Vec<(usize, Kind, Vec<(usize, usize, Vec<Range<usize>>)>)> = Kind::ALL
        .into_iter()
        .filter_map(|k| {
            let mut hits: Vec<_> = entries.iter().enumerate().filter(|(_, e)| e.to.kind() == k).filter_map(|(i, e)| fit(e, &words).map(|(s, at)| (s, i, at))).collect();
            // equal ones keep the order they were collected in
            hits.sort_by_key(|h| h.0);
            Some((hits.first()?.0, k, hits))
        })
        .collect();
    kinds.sort_by_key(|k| k.0);
    let alone = kinds.len() == 1;
    let year = words.iter().any(|w| w.len() == 4 && w.iter().all(char::is_ascii_digit));
    for (_, kind, hits) in kinds {
        // a year shows all of its months
        let max = if alone { MOST } else if kind == Kind::Date && year { 13 } else { EACH };
        let more = if hits.len() > max { format!(" · {max} of {}", group(hits.len())) } else { String::new() };
        out.push(Row::Head(format!("{}{more}", kind.title())));
        out.extend(hits.into_iter().take(max).map(|(_, i, at)| Row::Hit(i, at)));
    }
    out.push(Row::Head("Photos".into()));
    out.push(Row::Search(typed.trim().to_string()));
    out
}

/// The typed chars as byte ranges of `name`, in order and joined where they touch.
fn marks(name: &str, at: &[Range<usize>]) -> Vec<Range<usize>> {
    let byte = |c: usize| name.char_indices().nth(c).map_or(name.len(), |(b, _)| b);
    let mut v: Vec<Range<usize>> = at.iter().map(|r| byte(r.start)..byte(r.end)).collect();
    v.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in v {
        match out.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

fn photos(n: usize) -> String {
    format!("{} {}", group(n), if n == 1 { "photo" } else { "photos" })
}

pub struct Palette {
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    rows: Vec<Row>,
    /// Which row that can be picked Enter takes.
    cursor: usize,
    scroll: ScrollHandle,
    /// Covers of the rows in view by photo, renewed every frame.
    covers: HashMap<String, Arc<RenderImage>>,
    _sub: Subscription,
}

impl Palette {
    fn picked(&self) -> Option<Row> {
        self.rows.iter().filter(|r| !matches!(r, Row::Head(_))).nth(self.cursor).cloned()
    }
}

impl Photos {
    pub fn on_go_to(&mut self, _: &crate::GoTo, _: &mut Window, cx: &mut Context<Self>) {
        match self.org.sheet {
            Some(Sheet::GoTo(_)) => return self.close_sheet(cx),
            Some(_) => return,
            None => {}
        }
        let entries = self.goto_entries();
        let input = cx.new(|cx| TextInput::new("", "Album, month, folder, board or command", cx).bare().large());
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {
                let typed = input.read(cx).text();
                if let Some(Sheet::GoTo(p)) = this.org.sheet.as_mut() {
                    p.rows = rows(&p.entries, &typed);
                    p.cursor = 0;
                    p.scroll.set_offset(gpui::point(px(0.), px(0.)));
                }
                cx.notify();
            }
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        self.org.sheet = Some(Sheet::GoTo(Palette { input, rows: rows(&entries, ""), entries, cursor: 0, scroll: ScrollHandle::new(), covers: HashMap::new(), _sub: sub }));
        cx.notify();
    }

    /// The albums or boards arrived while it is open.
    pub fn refresh_goto(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.org.sheet, Some(Sheet::GoTo(_))) {
            return;
        }
        let entries = self.goto_entries();
        if let Some(Sheet::GoTo(p)) = self.org.sheet.as_mut() {
            // the row the keyboard is on stays picked
            let on = p.picked().and_then(|r| if let Row::Hit(i, _) = r { Some(p.entries[i].to.clone()) } else { None });
            p.rows = rows(&entries, &p.input.read(cx).text());
            let mut pick = p.rows.iter().filter(|r| !matches!(r, Row::Head(_)));
            let at = pick.position(|r| matches!(r, Row::Hit(i, _) if Some(&entries[*i].to) == on.as_ref()));
            p.cursor = if p.cursor == 0 { 0 } else { at.unwrap_or(0) };
            p.entries = entries;
        }
    }

    /// Everything there is to go to, in the order equal matches show.
    fn goto_entries(&mut self) -> Vec<Entry> {
        let mut out = Vec::new();
        for s in [
            Scope::Library,
            Scope::Favorites,
            Scope::Imported,
            Scope::ToSort,
            Scope::Albums,
            Scope::Videos,
            Scope::Screenshots,
            Scope::Raw,
            Scope::Edited,
            Scope::Duplicates,
            Scope::Rejected,
            Scope::Hidden,
            Scope::Deleted,
        ] {
            let mut e = Entry::new(To::Place(s), if s == Scope::Albums { "All Albums" } else { s.name() });
            e.side = match s {
                Scope::Albums => format!("{} albums", group(self.org.albums.len())),
                Scope::Duplicates | Scope::Imported => String::new(),
                _ => self.scope_count(s).map(photos).unwrap_or_default(),
            };
            out.push(e);
        }
        // the one open now is no place to go to
        let here = match self.scope {
            Scope::Album(id) => Some(id),
            _ => None,
        };
        let mut order: Vec<i64> = self.org.used.clone();
        order.extend(self.albums_by_use().into_iter().filter(|id| !self.org.used.contains(id)));
        for a in order.iter().filter(|id| Some(**id) != here).filter_map(|id| self.album(*id)) {
            let mut e = Entry::new(To::Album(a.id), a.name.clone());
            e.side = photos(a.count);
            e.cover = a.cover_id.clone();
            out.push(e);
        }
        for b in self.boards_shown() {
            let mut e = Entry::new(To::Board(b.id), b.name.clone());
            e.side = photos(b.photos);
            e.cover = b.cover_id.clone();
            out.push(e);
        }
        out.extend(self.goto_dates());
        let nodes = self.folder_nodes();
        let of: HashMap<u64, (&str, Option<u64>)> = nodes.iter().map(|n| (n.key, (n.name.as_str(), n.parent))).collect();
        // folders are mostly named by date: the newest first
        for n in nodes.iter().rev() {
            let (mut up, mut at) = (Vec::new(), n.parent);
            while let Some((name, parent)) = at.and_then(|k| of.get(&k)) {
                up.push(*name);
                at = *parent;
            }
            up.reverse();
            let mut e = Entry::new(To::Folder(n.key), n.name.clone());
            e.note = up.join(" › ");
            e.side = photos(n.count);
            out.push(e);
        }
        for (i, c) in COMMANDS.iter().enumerate().filter(|(_, c)| self.can_run(c)) {
            let mut e = Entry::new(To::Command(i), c.title);
            e.side = c.keys.first().map(|k| key_label(k)).unwrap_or_else(|| c.group.into());
            out.push(e);
        }
        out
    }

    /// The library's years and months, newest first, a year before its months.
    fn goto_dates(&self) -> Vec<Entry> {
        let mut n: BTreeMap<&str, usize> = BTreeMap::new();
        for i in self.lib.view(Scope::Library, self.source) {
            let it = &self.lib.items[i];
            for k in [it.month_key(), it.year_key()] {
                if !k.is_empty() {
                    *n.entry(k).or_default() += 1;
                }
            }
        }
        let mut keys: Vec<(&str, usize)> = n.into_iter().collect();
        keys.sort_by(|(a, _), (b, _)| b.get(..4).cmp(&a.get(..4)).then(a.len().cmp(&b.len())).then(b.cmp(a)));
        keys.into_iter()
            .map(|(k, n)| {
                let mut e = Entry::new(To::Date(k.into()), if k.len() == 4 { k.into() } else { month_title(k) });
                e.also = k.replace(':', "-");
                e.side = photos(n);
                e
            })
            .collect()
    }

    /// Whether a command would do something now.
    fn can_run(&self, c: &Cmd) -> bool {
        if c.group.is_empty() {
            return false;
        }
        let picked = !self.sel.is_empty() || self.viewer.is_some();
        let album = match self.scope {
            Scope::Album(id) => self.album(id),
            _ => None,
        };
        let live = album.is_some_and(|a| a.published > 0);
        match (c.make)().name().rsplit("::").next().unwrap_or_default() {
            "GoTo" | "Deselect" | "Open" => false,
            "ConvertLutsToFilm" | "UndoFilmConversion" => true,
            "ExportPhotos" | "ShowInFiles" | "OpenDefault" | "SetWallpaper" | "CopyPhotos" | "Keywords" | "Trash" | "AddToAlbum" | "ComparePhotos" | "ShowSimilar" => picked,
            "TrashForce" | "RemoveFromAlbum" => picked && album.is_some(),
            "Restore" => picked && self.scope == Scope::Deleted,
            "ToggleBoard" | "RenameAlbum" | "DeleteAlbum" => album.is_some(),
            "PublishAlbum" => album.is_some() && !live && self.share.galleries.is_some(),
            "LevelYears" | "LevelMonths" | "LevelAll" => self.scope == Scope::Library && self.viewer.is_none(),
            "ToggleZoom" | "ToggleStrip" => self.viewer.is_some(),
            "ToggleUnrated" => self.viewer.as_ref().is_some_and(|v| v.cull),
            "GoBack" => self.can_go().0,
            "GoForward" => self.can_go().1,
            _ if c.group == "Album" => live,
            _ if c.group == "Photo" => picked,
            _ => true,
        }
    }

    /// Up/Down and Page Up/Down move through the rows while the field keeps the keyboard.
    fn goto_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let by: isize = match ev.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            "pageup" => -7,
            "pagedown" => 7,
            _ => return,
        };
        let Some(Sheet::GoTo(p)) = self.org.sheet.as_mut() else { return };
        cx.stop_propagation();
        let pickable: Vec<usize> = (0..p.rows.len()).filter(|&i| !matches!(p.rows[i], Row::Head(_))).collect();
        if pickable.is_empty() {
            return;
        }
        p.cursor = (p.cursor as isize + by).clamp(0, pickable.len() as isize - 1) as usize;
        let at = pickable[p.cursor];
        // the first row under a heading brings it along
        let from = if at > 0 && matches!(p.rows[at - 1], Row::Head(_)) { at - 1 } else { at };
        let y: f32 = p.rows[..from].iter().map(Row::h).sum();
        let end: f32 = p.rows[..=at].iter().map(Row::h).sum();
        let shown = f32::from(p.scroll.bounds().size.height);
        let top = -f32::from(p.scroll.offset().y);
        p.scroll.set_offset(gpui::point(px(0.), px(-top.min(y).max(end - shown).max(0.))));
        cx.notify();
    }

    pub fn finish_goto(&mut self, p: Palette, cx: &mut Context<Self>) {
        match p.picked() {
            Some(Row::Hit(i, _)) => self.goto_do(p.entries[i].to.clone(), cx),
            Some(Row::Search(text)) => {
                self.leave_photo(cx);
                self.close_search(cx);
                self.set_scope(Scope::Library, cx);
                self.org.search_next = Some(text);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Out of the viewer and the comparison; an edit in progress is saved.
    fn leave_photo(&mut self, cx: &mut Context<Self>) {
        if self.comparing() {
            self.close_compare(cx);
        }
        self.end_edit(cx);
        self.viewer = None;
        self.sel_before_viewer = None;
    }

    fn goto_do(&mut self, to: To, cx: &mut Context<Self>) {
        if let To::Command(i) = to {
            self.org.run_next = Some((COMMANDS[i].make)());
            return;
        }
        self.leave_photo(cx);
        self.close_search(cx);
        match to {
            To::Place(s) => self.set_scope(s, cx),
            To::Album(id) => self.set_scope(Scope::Album(id), cx),
            To::Board(id) => self.show_board(id, cx),
            To::Folder(key) => {
                // unfolded down to it, for when the Folders row is open
                let up: HashMap<u64, Option<u64>> = self.folder_nodes().iter().map(|n| (n.key, n.parent)).collect();
                let mut at = up.get(&key).copied().flatten();
                while let Some(k) = at {
                    self.open_dirs.insert(k);
                    at = up.get(&k).copied().flatten();
                }
                self.set_scope(Scope::Folder(key), cx)
            }
            To::Date(key) => self.goto_date(&key, cx),
            To::Command(_) => {}
        }
    }

    /// The Library at the first photo of a month or year, unfiltered: every photo counted in
    /// the list is there.
    fn goto_date(&mut self, key: &str, cx: &mut Context<Self>) {
        self.set_scope(Scope::Library, cx);
        if !self.sort.by_date() {
            self.set_sort(Sort::Newest, cx);
        }
        let of = self.lib.view(Scope::Library, self.source).into_iter().map(|i| &self.lib.items[i]).filter(|it| it.month_key().starts_with(key));
        let first = match self.sort {
            Sort::Oldest => of.min_by(|a, b| a.capture_dt.cmp(&b.capture_dt)),
            _ => of.max_by(|a, b| a.capture_dt.cmp(&b.capture_dt)),
        };
        let Some((id, dt)) = first.map(|it| (it.id.clone(), it.capture_dt.clone())) else { return };
        self.sel.clear();
        self.cursor = None;
        self.show_place(Place { at: None, level: Level::All, filter: Filter::default() });
        self.pending_place = Some(Anchor { id, dt, y: self.edge_h() + crate::HEADER_H });
        self.view_dirty = true;
        self.layout_key = None;
        cx.notify();
    }

    /// Asks for the covers of the rows in view (before the frame's thumbnail requests close).
    pub fn goto_covers(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(Sheet::GoTo(p)) = self.org.sheet.as_ref() else { return };
        let top = -f32::from(p.scroll.offset().y);
        let mut y = 0.;
        let mut want = Vec::new();
        for r in &p.rows {
            if let Row::Hit(i, _) = r {
                if y + ROW_H > top - 200. && y < top + LIST_H + 200. {
                    want.extend(p.entries[*i].cover.as_deref().and_then(|c| self.lib.get(c)).cloned());
                }
            }
            y += r.h();
        }
        let covers = want
            .into_iter()
            .filter_map(|it| {
                let a = it.aspect();
                Some((it.id.clone(), self.thumbs.get(&it, (ICON * scale * a.max(1. / a)) as u32)?))
            })
            .collect();
        if let Some(Sheet::GoTo(p)) = self.org.sheet.as_mut() {
            p.covers = covers;
        }
        if self.thumbs.pending_visible() {
            self.tick_soon(cx);
        }
    }

    fn goto_row(&self, p: &Palette, i: usize, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let row = &p.rows[i];
        let dim = if on { 0xffffff } else { pal().text_dim };
        let (icon, name, at, note, side) = match row {
            Row::Head(t) => {
                return div()
                    .h(px(HEAD_H))
                    .flex_none()
                    .px(px(12.))
                    .flex()
                    .items_end()
                    .pb(px(5.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(pal().text_dim))
                    .child(t.clone())
                    .into_any_element()
            }
            Row::Hit(e, at) => {
                let e = &p.entries[*e];
                let icon = match &e.to {
                    To::Place(s) => s.symbol(),
                    To::Album(_) => "folder-pictures",
                    To::Board(_) => "board-frame",
                    To::Date(_) => "document-open-recent",
                    To::Folder(_) => "folder",
                    To::Command(_) => "emblem-system",
                };
                let icon = match e.cover.as_ref().and_then(|c| p.covers.get(c)) {
                    Some(t) => img(t.clone()).size_full().rounded(px(7.)).object_fit(ObjectFit::Cover).into_any_element(),
                    None => symbol(icon, 16., dim),
                };
                (icon, e.name.clone(), marks(&e.name, at), e.note.clone(), e.side.clone())
            }
            Row::Search(t) => (symbol("edit-find", 16., dim), format!("Search the library for “{t}”"), Vec::new(), String::new(), String::new()),
        };
        let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let name = StyledText::new(SharedString::from(name)).with_highlights(at.into_iter().map(|r| (r, bold)));
        div()
            .id(("goto", i))
            .h(px(ROW_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .rounded(px(10.))
            .cursor_pointer()
            .map(|d| if on { d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)) } else { d.hover(|s| s.bg(rgba(pal().hover))) })
            .child(
                div()
                    .flex_none()
                    .size(px(ICON))
                    .rounded(px(7.))
                    .overflow_hidden()
                    .bg(if on { rgba(0xffffff2e) } else { rgba(pal().placeholder) })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(div().min_w_0().truncate().text_size(px(14.)).child(name))
                    .when(!note.is_empty(), |d| d.child(div().flex_shrink(4.).min_w_0().truncate().text_size(px(12.)).text_color(rgb(dim)).child(note))),
            )
            .child(div().flex_none().text_size(px(12.)).text_color(rgb(dim)).child(side))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Sheet::GoTo(p)) = this.org.sheet.as_mut() {
                    p.cursor = p.rows[..i].iter().filter(|r| !matches!(r, Row::Head(_))).count();
                }
                this.sheet_confirm(cx);
            }))
            .into_any_element()
    }

    pub fn goto_el(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let win = window.viewport_size();
        // hangs from the top, so it can be as short as its rows
        let rows_h: f32 = p.rows.iter().map(Row::h).sum::<f32>() + 8.;
        let list_h = LIST_H.min(f32::from(win.height) - TOP - 90.).max(ROW_H * 2.).min(rows_h);
        let mut n = 0;
        let list: Vec<AnyElement> = (0..p.rows.len())
            .map(|i| {
                let pick = !matches!(p.rows[i], Row::Head(_));
                let on = pick && n == p.cursor;
                n += usize::from(pick);
                self.goto_row(p, i, on, cx)
            })
            .collect();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000055))
            .flex()
            .justify_center()
            .items_start()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_sheet(cx)))
            .child(
                div()
                    .id("goto")
                    .mt(px(TOP))
                    .w(px(WIDTH.min(f32::from(win.width) - 40.)))
                    .flex()
                    .flex_col()
                    .rounded(px(20.))
                    .bg(rgb(pal().popover_bg))
                    .border_1()
                    .border_color(rgba(pal().hairline))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(|this, ev, _, cx| this.goto_key(ev, cx)))
                    .child(
                        div()
                            .flex_none()
                            .h(px(60.))
                            .px(px(22.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(symbol("edit-find", 18., pal().text_dim))
                            .child(div().flex_1().min_w_0().child(p.input.clone()))
                            .child(div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(key_label("ctrl-p"))),
                    )
                    .child(div().flex_none().h(px(1.)).mx(px(8.)).bg(rgba(pal().separator)))
                    .child(
                        div()
                            .relative()
                            .h(px(list_h))
                            .child(div().id("goto-list").size_full().overflow_y_scroll().track_scroll(&p.scroll).flex().flex_col().px(px(8.)).pb(px(8.)).children(list))
                            .child(lumen_ui::scroll::smooth(p.scroll.clone(), "goto-list")),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<Entry> {
        let mut march = Entry::new(To::Date("2026:03".into()), "March 2026");
        march.also = "2026-03".into();
        vec![
            Entry::new(To::Place(Scope::Library), "Library"),
            Entry::new(To::Album(1), "Night market"),
            Entry::new(To::Album(2), "Marrakesh, selection"),
            Entry::new(To::Album(3), "25_Dec26_Café"),
            Entry::new(To::Album(4), "Grammar"),
            march,
            Entry::new(To::Command(0), "Rename"),
        ]
    }

    fn hits(typed: &str) -> Vec<usize> {
        rows(&entries(), typed).into_iter().filter_map(|r| if let Row::Hit(i, _) = r { Some(i) } else { None }).collect()
    }

    #[test]
    fn better_places_first() {
        // the name's start, then a word's, then inside one
        assert_eq!(hits("mar"), [2, 1, 4, 5]);
        assert_eq!(hits("market nig"), [1]);
        assert_eq!(hits("cafe"), [3]);
        assert_eq!(hits("dec"), [3]);
        assert_eq!(hits("2026-03"), [5]);
        assert_eq!(hits("mar 26"), [5]);
        assert!(hits("nothing like it").is_empty());
    }

    #[test]
    fn rows_have_heads_and_a_way_on() {
        let r = rows(&entries(), " mar ");
        assert_eq!(r[0], Row::Head("Albums".into()));
        assert_eq!(r[1], Row::Hit(2, vec![0..3]));
        assert_eq!(r.last(), Some(&Row::Search("mar".into())));
        assert_eq!(rows(&entries(), "")[0], Row::Head("Recent Albums".into()));
        // a kind of many hits beside others is cut, and says so
        let mut many: Vec<Entry> = (0..9).map(|i| Entry::new(To::Album(i), format!("Trip {i}"))).collect();
        assert_eq!(rows(&many, "trip").len(), 1 + 9 + 2);
        many.push(Entry::new(To::Folder(1), "Trips"));
        assert_eq!(rows(&many, "trip")[0], Row::Head("Albums · 5 of 9".into()));
    }

    #[test]
    fn marks_are_bytes() {
        assert_eq!(marks("Café Mitte", &[5..8, 0..4]), [0..5, 6..9]);
        assert_eq!(marks("abc", &[0..2, 1..3]), [0..3]);
    }
}
