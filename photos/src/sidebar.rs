//! The sidebar: Library · Collections · Utilities · Albums · Galleries.
//!
//! Glyphs are secondary-coloured (accent only on the current row), counts follow the active
//! library scope (All · Camera · Pictures), empty optional collections are left out, albums
//! show their key photo, and every section below Library folds.

use crate::{library::Scope, organize, Photos};
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, ObjectFit, SharedString, Window};
use lumen_ui::{chrome, controls::symbol, theme::*};
use std::collections::HashMap;

/// Shown even when empty (as Photos keeps them; Imported and Duplicates load lazily).
const ALWAYS: [Scope; 5] = [Scope::Favorites, Scope::Imported, Scope::Duplicates, Scope::Hidden, Scope::Deleted];

/// Counts per scope, cached per view generation and library scope.
#[derive(Default)]
pub struct Counts {
    key: Option<(u64, crate::library::Source)>,
    n: HashMap<Scope, usize>,
}

impl Photos {

    fn scope_count(&mut self, s: Scope) -> Option<usize> {
        match s {
            Scope::Duplicates => self.org.dups.as_ref().map(|g| g.len()),
            Scope::Imported => None,
            _ => {
                let key = (self.view_gen, self.source);
                if self.counts.key != Some(key) {
                    self.counts.key = Some(key);
                    self.counts.n.clear();
                }
                let (lib, source) = (&self.lib, self.source);
                Some(*self.counts.n.entry(s).or_insert_with(|| lib.count(s, source)))
            }
        }
    }

    fn folded(&self, section: &str) -> bool {
        self.folded.iter().any(|f| f == section)
    }

    pub fn toggle_fold(&mut self, section: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.folded.iter().position(|f| f == section) {
            self.folded.remove(i);
        } else {
            self.folded.push(section.to_string());
        }
        self.remember();
        cx.notify();
    }

    /// A section heading; foldable ones get a chevron on hover and fold on click.
    fn section(&self, label: &'static str, foldable: bool, extra: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let folded = self.folded(label);
        let head = div()
            .id(SharedString::from(format!("sec-{label}")))
            .group("sec")
            .flex()
            .items_center()
            .child(chrome::sidebar_section(label, false).flex_1())
            .when(foldable, |d| {
                d.child(
                    div()
                        .mt(px(10.))
                        .mr(px(6.))
                        .opacity(if folded { 1.0 } else { 0.0 })
                        .group_hover("sec", |s| s.opacity(1.0))
                        .child(symbol(if folded { "go-next" } else { "go-down" }, 11., pal().text_dim)),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(label, cx)))
            })
            .children(extra);
        head.into_any_element()
    }

    fn scope_row(&mut self, s: Scope, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.scope_count(s);
        if !ALWAYS.contains(&s) && s != self.scope && n == Some(0) && s != Scope::Library {
            return None;
        }
        let current = self.scope == s;
        let idx = Scope::ALL.iter().position(|x| *x == s).unwrap_or(match s {
            Scope::Duplicates => 20,
            _ => 21,
        });
        let glyph = symbol(s.symbol(), 16., if current { pal().accent } else { pal().text_dim });
        Some(
            chrome::sidebar_item_with(("scope", idx), glyph, s.name(), current)
                .child(count_label(n.filter(|&n| n > 0)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(s, cx)))
                .into_any_element(),
        )
    }

    /// A 16 px rounded key photo for an album row (the folder glyph while it loads or when
    /// the album is empty).
    fn album_icon(&mut self, cover: Option<&str>, current: bool, scale: f32) -> AnyElement {
        let it = cover.and_then(|id| self.lib.get(id)).cloned();
        match it.and_then(|it| self.thumbs.get(&it, (18.0 * scale) as u32)) {
            Some(t) => img(t).size(px(18.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element(),
            None => symbol("folder-pictures", 16., if current { pal().accent } else { pal().text_dim }),
        }
    }

    pub fn sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let mut body = chrome::sidebar_scroll("sidebar").child(chrome::sidebar_section("Photos", true));
        body = body.children(self.scope_row(Scope::Library, cx));

        body = body.child(self.section("Collections", true, None, cx));
        if !self.folded("Collections") {
            for s in [Scope::Favorites, Scope::Imported, Scope::Videos, Scope::Screenshots, Scope::Raw, Scope::Edited, Scope::Duplicates] {
                body = body.children(self.scope_row(s, cx));
            }
        }

        body = body.child(self.section("Utilities", true, None, cx));
        if !self.folded("Utilities") {
            for s in [Scope::Rejected, Scope::Hidden, Scope::Deleted] {
                body = body.children(self.scope_row(s, cx));
            }
        }

        let add = div()
            .id("new-album")
            .mt(px(10.))
            .mr(px(14.))
            .size(px(20.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(pal().hover)))
            .child(symbol("list-add", 13., pal().text_dim))
            .tooltip(lumen_ui::controls::tip(crate::commands::tip_text(&crate::NewAlbum)))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.start_new_album(cx)
            }))
            .into_any_element();
        body = body.child(self.section("Albums", true, Some(add), cx));
        if !self.folded("Albums") {
            let albums = self.org.albums.clone();
            for (i, a) in albums.iter().enumerate() {
                let id = a.id;
                let current = self.scope == Scope::Album(id);
                let icon = self.album_icon(a.cover_id.as_deref(), current, scale);
                let row = chrome::sidebar_item_with(("album", i), icon, a.name.clone(), current)
                    .when(a.published > 0, |d| {
                        d.child(div().flex_none().child(symbol("globe", 12., pal().text_dim))).tooltip(lumen_ui::controls::tip("Published as a gallery"))
                    })
                    .child(count_label((a.count > 0).then_some(a.count)))
                    .drag_over::<organize::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
                    .on_drop(cx.listener(move |this, d: &organize::Dragged, _, cx| {
                        let ids = d.ids.borrow().clone();
                        this.add_to_album(id, ids, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.album_menu(id, ev, w, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Album(id), cx)));
                body = body.child(row);
            }
        }

        let add_board = div()
            .id("new-board")
            .mt(px(10.))
            .mr(px(14.))
            .size(px(20.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(pal().hover)))
            .child(symbol("list-add", 13., pal().text_dim))
            .tooltip(lumen_ui::controls::tip(crate::commands::tip_text(&crate::NewBoard)))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.new_board(cx)
            }))
            .into_any_element();
        body = body.child(self.section("Boards", true, Some(add_board), cx));
        if !self.folded("Boards") {
            let boards: Vec<_> = self.boards.list.iter().filter(|b| b.album_id.is_none()).cloned().collect();
            for (i, b) in boards.iter().enumerate() {
                let id = b.id;
                let current = self.scope == Scope::Board(id);
                let icon = match b.cover_id.as_deref().and_then(|c| self.lib.get(c)).cloned().and_then(|it| self.thumbs.get(&it, (18.0 * scale) as u32)) {
                    Some(t) => img(t).size(px(18.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element(),
                    None => symbol("board-frame", 16., if current { pal().accent } else { pal().text_dim }),
                };
                let row = chrome::sidebar_item_with(("board", i), icon, b.name.clone(), current)
                    .child(count_label((b.photos > 0).then_some(b.photos)))
                    .drag_over::<organize::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
                    .on_drop(cx.listener(move |this, d: &organize::Dragged, _, cx| {
                        let ids = d.ids.borrow().clone();
                        this.add_photos_to_board(id, ids, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, w, cx| this.board_row_menu(id, ev.position, w, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Board(id), cx)));
                body = body.child(row);
            }
        }

        let galleries = self.share.galleries.clone().unwrap_or_default();
        if !galleries.is_empty() {
            body = body.child(self.section("Galleries", true, None, cx));
            if !self.folded("Galleries") {
                for (i, g) in galleries.iter().enumerate() {
                    let album = g.album_id;
                    let current = false; // the album row shows the selection
                    let n = if g.live < g.total { format!("{} / {}", group(g.live as usize), group(g.total as usize)) } else { group(g.live as usize) };
                    let gid = g.id;
                    let syncing = self.activity.publish.iter().find(|p| p.0 == gid).copied();
                    let changed = self.activity.changed.get(&gid).copied().filter(|n| *n > 0 && syncing.is_none());
                    let label = match (syncing, changed) {
                        (Some((_, done, total)), _) => div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.))
                            .text_color(rgb(pal().text_dim))
                            .child(lumen_ui::controls::spinner(10., pal().text_dim, window))
                            .child(if total > 0 { format!("{} / {}", group(done as usize), group(total as usize)) } else { "…".into() })
                            .into_any_element(),
                        (None, Some(c)) => div()
                            .id(("gal-sync", i))
                            .flex_none()
                            .px(px(7.))
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(rgba((pal().accent << 8) | 0x26))
                            .text_size(px(10.5))
                            .text_color(rgb(pal().accent))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba((pal().accent << 8) | 0x44)))
                            .child(format!("{} changed", group(c as usize)))
                            .tooltip(lumen_ui::controls::tip("Sync now: renders and uploads the changed photos"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.sync_gallery_now(gid, cx);
                            }))
                            .into_any_element(),
                        (None, None) => div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(n).into_any_element(),
                    };
                    let row = chrome::sidebar_item_with(("gallery", i), symbol("globe", 16., pal().text_dim), g.title.clone(), current)
                        .child(label)
                        .tooltip(lumen_ui::controls::tip(g.url.clone()))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.album_menu(album, ev, w, cx)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Album(album), cx)));
                    body = body.child(row);
                }
            }
        }
        chrome::sidebar_pane(window).child(body)
    }
}

fn count_label(n: Option<usize>) -> impl IntoElement {
    div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(n.map(group).unwrap_or_default())
}

/// 12345 → "12,345".
pub fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
