//! Add to Album: the photo menus' submenu (the albums used last, one click away) and the picker
//! sheet (every album with its cover; typing filters, or names a new one).

use crate::{organize::Sheet, sidebar::group, Photos};
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, Entity, Focusable, KeyDownEvent, ObjectFit, RenderImage, ScrollHandle, Subscription, Window};
use lumen_ui::{
    controls::symbol,
    input::{InputEvent, TextInput},
    menu::Item as MenuItem,
    theme::*,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Albums in the submenu and in the picker's Recent section.
const RECENT: usize = 6;
/// Remembered ones (some may be deleted since).
const REMEMBER: usize = 12;
/// Rows of the sidebar's Recent Albums.
pub const SIDE: usize = 8;
const ROW_H: f32 = 46.;
const HEAD_H: f32 = 26.;
const LIST_H: f32 = 368.;
const COVER: f32 = 34.;

/// Puts the selected photos in this album.
#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub struct PutInAlbum(pub i64);

pub struct Picker {
    pub ids: Vec<String>,
    pub input: Entity<TextInput>,
    /// The Recent section, fixed while the sheet is open.
    recent: Vec<i64>,
    /// Which pickable row Enter takes.
    cursor: usize,
    scroll: ScrollHandle,
    /// Covers of the rows in view, renewed every frame.
    covers: HashMap<i64, Arc<RenderImage>>,
    _sub: Subscription,
}

#[derive(Debug, Clone, PartialEq)]
enum Row {
    Head(&'static str),
    Album(i64),
    /// Makes an album of this name.
    Create(String),
}

impl Row {
    fn h(&self) -> f32 {
        if matches!(self, Row::Head(_)) { HEAD_H } else { ROW_H }
    }
}

/// The sidebar's list `rows` after album `id` was used: unchanged if it is there; else it comes
/// first and the one not used for longest goes (`used`: newest first).
fn with_newcomer(mut rows: Vec<i64>, used: &[i64], id: i64) -> Vec<i64> {
    if rows.contains(&id) {
        return rows;
    }
    if rows.len() >= SIDE {
        let age = |r: &i64| used.iter().position(|u| u == r).unwrap_or(usize::MAX);
        // of those never used, the last row
        if let Some(i) = (0..rows.len()).max_by_key(|&i| (age(&rows[i]), i)) {
            rows.remove(i);
        }
    }
    rows.insert(0, id);
    rows
}

/// The picker's rows for what is typed: Recent and all by name; or the matches, names starting
/// with it first, and a new album unless one is called exactly that.
fn rows(albums: &[(i64, String)], recent: &[i64], typed: &str) -> Vec<Row> {
    let typed = typed.trim();
    let mut all: Vec<(i64, String)> = albums.iter().map(|(id, n)| (*id, n.to_lowercase())).collect();
    all.sort_by(|a, b| crate::library::natural(&a.1, &b.1));
    if typed.is_empty() {
        let list = all.iter().map(|a| Row::Album(a.0));
        // few enough to see at once: no sections
        if all.len() <= RECENT + 2 {
            return list.collect();
        }
        return std::iter::once(Row::Head("Recent"))
            .chain(recent.iter().map(|id| Row::Album(*id)))
            .chain([Row::Head("All Albums")])
            .chain(list)
            .collect();
    }
    let q = typed.to_lowercase();
    let mut hits: Vec<&(i64, String)> = all.iter().filter(|(_, n)| q.split_whitespace().all(|w| n.contains(w))).collect();
    hits.sort_by_key(|(_, n)| (*n != q, !n.starts_with(&q)));
    let mut out: Vec<Row> = hits.into_iter().map(|a| Row::Album(a.0)).collect();
    if !all.iter().any(|a| a.1 == q) {
        out.push(Row::Create(typed.to_string()));
    }
    out
}

impl Photos {
    /// The albums photos were last added to, then those with the newest key photos.
    pub fn recent_albums(&self) -> Vec<i64> {
        let mut out = self.albums_by_use();
        out.truncate(RECENT);
        out
    }

    /// Every album: those photos were last added to first, then by the date of the key photo.
    pub fn albums_by_use(&self) -> Vec<i64> {
        let mut out: Vec<i64> = self.org.recent.iter().copied().filter(|id| self.album(*id).is_some()).collect();
        let mut rest: Vec<(String, i64)> = self
            .org
            .albums
            .iter()
            .filter(|a| !out.contains(&a.id))
            .map(|a| (a.cover_id.as_deref().and_then(|c| self.lib.get(c)).and_then(|i| i.capture_dt.clone()).unwrap_or_default(), a.id))
            .collect();
        rest.sort_by(|a, b| b.cmp(a));
        out.extend(rest.into_iter().map(|r| r.1));
        out
    }

    pub fn note_album(&mut self, id: i64) {
        self.org.recent.retain(|x| *x != id);
        self.org.recent.insert(0, id);
        self.org.recent.truncate(REMEMBER);
        self.use_album(id);
    }

    /// The sidebar's Recent Albums: those used last, filled up with the ones holding the
    /// newest photos. Pinned ones have their own section.
    pub fn side_albums(&self) -> Vec<i64> {
        let loose = |id: &i64| self.album(*id).is_some_and(|a| !a.pinned);
        let mut out: Vec<i64> = self.org.side.iter().copied().filter(loose).take(SIDE).collect();
        if out.len() < SIDE {
            let more: Vec<i64> = self.albums_by_use().into_iter().filter(|id| loose(id) && !out.contains(id)).take(SIDE - out.len()).collect();
            out.extend(more);
        }
        out
    }

    /// An album was opened or added to.
    pub fn use_album(&mut self, id: i64) {
        self.org.used.retain(|x| *x != id);
        self.org.used.insert(0, id);
        self.org.used.truncate(REMEMBER);
        if self.album(id).is_some_and(|a| !a.pinned) {
            self.org.side = with_newcomer(self.side_albums(), &self.org.used, id);
        }
        self.remember();
    }

    /// "Add to Album ›" for the photo menus. The albums that hold all of `ids` are ticked.
    pub fn add_to_album_menu(&self, ids: &[String]) -> MenuItem {
        let mut items: Vec<MenuItem> = self
            .recent_albums()
            .into_iter()
            .filter_map(|id| self.album(id))
            .map(|a| {
                let row = MenuItem::new(a.name.clone(), PutInAlbum(a.id)).checked(self.album_has(a.id, ids));
                // adding to it puts the photos online
                if a.published > 0 { row.key("published") } else { row }
            })
            .collect();
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        if self.org.albums.len() > RECENT {
            items.push(crate::commands::item_as("All Albums…", crate::AddToAlbum));
        }
        items.push(crate::commands::item_as("New Album…", crate::NewAlbum));
        MenuItem::sub("Add to Album", items)
    }

    /// Whether all of `ids` are in the album already (no, while its members are not loaded).
    fn album_has(&self, album: i64, ids: &[String]) -> bool {
        let Some(m) = self.org.members.get(&album) else { return false };
        let m: HashSet<&String> = m.iter().collect();
        !ids.is_empty() && ids.iter().all(|id| m.contains(id))
    }

    pub fn on_put_in_album(&mut self, a: &PutInAlbum, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.add_to_album(a.0, ids, cx)
    }

    pub fn open_picker(&mut self, cx: &mut Context<Self>) {
        self.open_picker_for(self.selected_ids(), cx)
    }

    pub fn open_picker_for(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.load_all_members(cx); // for the ticks and dates
        let input = cx.new(|cx| TextInput::new("", "Find or create an album", cx).search());
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {
                if let Some(Sheet::Picker(p)) = this.org.sheet.as_mut() {
                    p.cursor = 0;
                    p.scroll.set_offset(gpui::point(px(0.), px(0.)));
                }
                cx.notify();
            }
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        let recent = self.recent_albums();
        self.org.sheet = Some(Sheet::Picker(Picker { ids, input, recent, cursor: 0, scroll: ScrollHandle::new(), covers: HashMap::new(), _sub: sub }));
        cx.notify();
    }

    fn picker_rows(&self, p: &Picker, cx: &gpui::App) -> Vec<Row> {
        let albums: Vec<(i64, String)> = self.org.albums.iter().map(|a| (a.id, a.name.clone())).collect();
        let recent: Vec<i64> = p.recent.iter().copied().filter(|id| self.album(*id).is_some()).collect();
        rows(&albums, &recent, &p.input.read(cx).text())
    }

    /// Up/Down and Page Up/Down move through the rows while the field keeps the keyboard.
    pub fn picker_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let by: isize = match ev.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            "pageup" => -7,
            "pagedown" => 7,
            _ => return,
        };
        let Some(Sheet::Picker(p)) = self.org.sheet.as_ref() else { return };
        cx.stop_propagation();
        let rows = self.picker_rows(p, cx);
        let pickable: Vec<usize> = (0..rows.len()).filter(|&i| !matches!(rows[i], Row::Head(_))).collect();
        if pickable.is_empty() {
            return;
        }
        let to = (p.cursor as isize + by).clamp(0, pickable.len() as isize - 1) as usize;
        let at = pickable[to];
        // the first row brings the heading above it along
        let y: f32 = if to == 0 { 0. } else { rows[..at].iter().map(Row::h).sum() };
        let end: f32 = rows[..=at].iter().map(Row::h).sum();
        let top = -f32::from(p.scroll.offset().y);
        p.scroll.set_offset(gpui::point(px(0.), px(-top.min(y).max(end - LIST_H).max(0.))));
        if let Some(Sheet::Picker(p)) = self.org.sheet.as_mut() {
            p.cursor = to;
        }
        cx.notify();
    }

    /// Enter / Add: what the keyboard is on.
    pub fn finish_picker(&mut self, p: Picker, cx: &mut Context<Self>) {
        let row = self.picker_rows(&p, cx).into_iter().filter(|r| !matches!(r, Row::Head(_))).nth(p.cursor);
        self.pick_row(row, p.ids, cx);
    }

    fn pick_row(&mut self, row: Option<Row>, ids: Vec<String>, cx: &mut Context<Self>) {
        match row {
            Some(Row::Album(id)) => self.add_to_album(id, ids, cx),
            Some(Row::Create(name)) => self.create_album(name, ids, false, cx),
            _ => {}
        }
    }

    /// Asks for the covers of the rows in view (before the frame's thumbnail requests close).
    pub fn picker_covers(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(Sheet::Picker(p)) = self.org.sheet.as_ref() else { return };
        let top = -f32::from(p.scroll.offset().y);
        let mut y = 0.;
        let mut want = Vec::new();
        for r in self.picker_rows(p, cx) {
            if let Row::Album(id) = r {
                if y + ROW_H > top - 200. && y < top + LIST_H + 200. {
                    want.extend(self.album(id).and_then(|a| a.cover_id.as_deref()).and_then(|c| self.lib.get(c)).cloned().map(|it| (id, it)));
                }
            }
            y += r.h();
        }
        let covers = want
            .into_iter()
            .filter_map(|(id, it)| {
                let a = it.aspect();
                Some((id, self.thumbs.get(&it, (COVER * scale * a.max(1. / a)) as u32)?))
            })
            .collect();
        if let Some(Sheet::Picker(p)) = self.org.sheet.as_mut() {
            p.covers = covers;
        }
        if self.thumbs.pending_visible() {
            self.tick_soon(cx);
        }
    }

    /// The sheet's content and its main button.
    pub fn picker_body(&self, p: &Picker, cx: &mut Context<Self>) -> (AnyElement, &'static str) {
        let rows = self.picker_rows(p, cx);
        let current = rows.iter().filter(|r| !matches!(r, Row::Head(_))).nth(p.cursor).cloned();
        let ok = match current {
            None => "",
            Some(Row::Create(_)) => "Create",
            Some(_) => "Add",
        };
        let dim = pal().text_dim;
        let mut n = 0;
        let list = rows.into_iter().enumerate().map(|(i, r)| {
            let (icon, name, line, has) = match &r {
                Row::Head(t) => {
                    return div()
                        .h(px(HEAD_H))
                        .flex_none()
                        .px(px(8.))
                        .flex()
                        .items_end()
                        .pb(px(4.))
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(dim))
                        .child(*t)
                        .into_any_element()
                }
                Row::Album(id) => {
                    let Some(a) = self.album(*id) else { return div().into_any_element() };
                    let mut line = if a.count == 0 { "Empty".to_string() } else { format!("{} {}", group(a.count), if a.count == 1 { "photo" } else { "photos" }) };
                    if a.published > 0 {
                        line.push_str(" · Published");
                    }
                    let has = self.album_has(*id, &p.ids);
                    if has {
                        line.push_str(" · Already added");
                    }
                    let icon = match p.covers.get(id) {
                        Some(t) => img(t.clone()).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                        None => symbol("folder-pictures", 16., dim).into_any_element(),
                    };
                    (icon, a.name.clone(), line, has)
                }
                Row::Create(name) => (symbol("list-add", 16., pal().accent).into_any_element(), format!("New Album “{name}”"), String::new(), false),
            };
            let on = n == p.cursor;
            n += 1;
            div()
                .id(("pick", i))
                .h(px(ROW_H))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .map(|d| if on { d.bg(rgba(pal().accent_drop)) } else { d.hover(|s| s.bg(rgba(pal().hover))) })
                .child(
                    div()
                        .flex_none()
                        .size(px(COVER))
                        .rounded(px(5.))
                        .overflow_hidden()
                        .bg(rgba(pal().placeholder))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(px(13.)).child(name))
                        .when(!line.is_empty(), |d| d.child(div().truncate().text_size(px(11.)).text_color(rgb(dim)).child(line))),
                )
                .when(has, |d| d.child(symbol("object-select", 14., pal().accent)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Sheet::Picker(p)) = this.org.sheet.take() {
                        this.org.focus_next = Some(this.focus.clone());
                        this.pick_row(Some(r.clone()), p.ids, cx);
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        let list: Vec<AnyElement> = list.collect();
        let empty = list.is_empty();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(p.input.clone())
            .child(
                // one height whatever is typed: the sheet must not jump
                div()
                    .relative()
                    .h(px(LIST_H.min(self.org.albums.len().max(2) as f32 * ROW_H)))
                    .child(div().id("picker").size_full().overflow_y_scroll().track_scroll(&p.scroll).flex().flex_col().children(list))
                    .when(empty, |d| {
                        d.child(div().absolute().inset_0().flex().items_center().justify_center().text_size(px(12.)).text_color(rgb(dim)).child("No albums yet. Type a name to make one."))
                    })
                    .child(lumen_ui::scroll::smooth(p.scroll.clone(), "album-picker")),
            )
            .into_any_element();
        (body, ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn albums(names: &[&str]) -> Vec<(i64, String)> {
        names.iter().enumerate().map(|(i, n)| (i as i64, n.to_string())).collect()
    }

    #[test]
    fn sections_only_for_long_lists() {
        assert_eq!(rows(&albums(&["b", "A"]), &[0], ""), [Row::Album(1), Row::Album(0)]);
        let many = albums(&["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        let r = rows(&many, &[4], " ");
        assert_eq!(r[..3], [Row::Head("Recent"), Row::Album(4), Row::Head("All Albums")]);
        assert_eq!(r.len(), 12);
    }

    #[test]
    fn recent_rows_stay_put() {
        let rows: Vec<i64> = (1..=8).collect();
        assert_eq!(with_newcomer(rows.clone(), &[5, 3], 5), rows);
        assert_eq!(with_newcomer(rows.clone(), &[9, 8, 1], 9), [9, 1, 2, 3, 4, 5, 6, 8]);
        assert_eq!(with_newcomer(rows, &[9, 1, 2, 3, 4, 5, 6, 7, 8], 9), [9, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(with_newcomer(vec![1], &[], 2), [2, 1]);
    }

    #[test]
    fn typing_filters_and_offers_a_new_album() {
        let a = albums(&["Old Berlin", "Berlin", "Rome"]);
        assert_eq!(rows(&a, &[], "berl"), [Row::Album(1), Row::Album(0), Row::Create("berl".into())]);
        assert_eq!(rows(&a, &[], "BERLIN "), [Row::Album(1), Row::Album(0)]);
        assert_eq!(rows(&a, &[], "Oslo"), [Row::Create("Oslo".into())]);
    }
}
