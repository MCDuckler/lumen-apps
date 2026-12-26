//! The sidebar: Library · Collections · Utilities · Albums · Folders · Galleries.
//!
//! Glyphs are secondary-coloured (accent only on the current row), counts follow the active
//! library scope (All · Camera · Pictures), empty optional collections are left out, albums
//! show their key photo, and every section below Library folds.

use crate::{
    library::{FolderNode, Scope, Source},
    organize, Photos,
};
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

/// The Folders section's tree, rebuilt when the library or the library scope changes.
#[derive(Default)]
pub struct FolderTree {
    key: Option<(i64, usize, Source)>,
    nodes: Vec<FolderNode>,
}

impl FolderTree {
    pub fn name(&self, key: u64) -> Option<String> {
        self.nodes.iter().find(|n| n.key == key).map(|n| n.name.clone())
    }
}

impl Photos {
    pub fn folder_nodes(&mut self) -> &[FolderNode] {
        let key = (self.lib.head, self.lib.items.len(), self.source);
        if self.folder_tree.key != Some(key) {
            self.folder_tree.nodes = self.lib.folders(self.source);
            self.folder_tree.key = Some(key);
        }
        &self.folder_tree.nodes
    }

    pub fn folder_path(&mut self, key: u64) -> Option<String> {
        self.folder_nodes().iter().find(|n| n.key == key).map(|n| n.path.clone())
    }

    fn toggle_dir(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.open_dirs.remove(&key) {
            self.open_dirs.insert(key);
        }
        cx.notify();
    }

    /// The Folders rows: top-level folders, and the subfolders of unfolded ones.
    fn folder_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let nodes = self.folder_nodes().to_vec();
        let mut shown = std::collections::HashSet::new();
        let mut rows = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            if !n.parent.is_none_or(|p| shown.contains(&p) && self.open_dirs.contains(&p)) {
                continue;
            }
            shown.insert(n.key);
            let (key, current, open) = (n.key, self.scope == Scope::Folder(n.key), self.open_dirs.contains(&n.key));
            let chevron = div()
                .id(("dir-fold", i))
                .flex_none()
                .size(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .when(n.has_children, |d| {
                    d.cursor_pointer()
                        .child(symbol(if open { "go-down" } else { "go-next" }, 10., pal().text_dim))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_dir(key, cx)
                        }))
                });
            let glyph = symbol("folder", 16., if current { pal().accent } else { pal().text_dim });
            let row = div()
                .id(("dir", i))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(28.))
                .mx(px(10.))
                .pl(px(2. + 14. * n.depth as f32))
                .pr(px(8.))
                .rounded(px(8.))
                .text_size(px(13.))
                .text_color(rgb(pal().text))
                .when(current, |d| d.bg(rgba(pal().selected)))
                .when(!current, |d| d.hover(|s| s.bg(rgba(pal().hover))))
                .child(chevron)
                .child(div().flex_none().size(px(16.)).mr(px(4.)).flex().items_center().justify_center().child(glyph))
                .child(div().flex_1().min_w_0().truncate().child(n.name.clone()))
                .child(count_label(Some(n.count)))
                .tooltip(lumen_ui::controls::tip(n.path.clone()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Folder(key), cx)));
            rows.push(row.into_any_element());
        }
        rows
    }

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

        if !self.sd_cards.is_empty() {
            body = body.child(self.section("Cards", false, None, cx));
            for (i, (hash, label, new)) in self.sd_cards.clone().into_iter().enumerate() {
                let icon = symbol("drive-removable-media", 16., pal().text_dim);
                body = body.child(
                    chrome::sidebar_item_with(("card", i), icon, label.clone(), false)
                        .child(count_label(new.filter(|n| *n > 0).map(|n| n as usize)))
                        .tooltip(lumen_ui::controls::tip("Import from this card"))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_card(hash.clone(), label.clone(), cx))),
                );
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
            let all = self.scope == Scope::Albums;
            let glyph = symbol(Scope::Albums.symbol(), 16., if all { pal().accent } else { pal().text_dim });
            body = body.child(
                chrome::sidebar_item_with("all-albums", glyph, "All Albums", all)
                    .child(count_label((!albums.is_empty()).then_some(albums.len())))
                    .tooltip(lumen_ui::controls::tip(crate::commands::tip_text(&crate::ShowAlbums)))
                    .on_click(cx.listener(|this, _, _, cx| this.set_scope(Scope::Albums, cx))),
            );
            for (i, a) in albums.iter().enumerate() {
                let id = a.id;
                // an album's board has its own row below: that one shows the selection then
                let current = self.scope == Scope::Album(id) && !self.board_active();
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.scope == Scope::Album(id) && this.board_active() {
                            this.close_board(cx); // back to the album's grid
                        } else {
                            this.set_scope(Scope::Album(id), cx)
                        }
                    }));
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
            // Album boards are made empty on first look; they show once something is on them.
            let boards: Vec<_> = self.boards.list.iter().filter(|b| b.album_id.is_none() || b.photos > 0 || self.board_showing(b)).cloned().collect();
            for (i, b) in boards.iter().enumerate() {
                let id = b.id;
                let album = b.album_id;
                let current = self.board_showing(b);
                let icon = match b.cover_id.as_deref().and_then(|c| self.lib.get(c)).cloned().and_then(|it| self.thumbs.get(&it, (18.0 * scale) as u32)) {
                    Some(t) => img(t).size(px(18.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element(),
                    None => symbol("board-frame", 16., if current { pal().accent } else { pal().text_dim }),
                };
                let row = chrome::sidebar_item_with(("board", i), icon, b.name.clone(), current)
                    .child(count_label((b.photos > 0).then_some(b.photos)))
                    .when(album.is_some(), |d| d.tooltip(lumen_ui::controls::tip("The album's board")))
                    // an album's board only holds the album's photos
                    .when(album.is_none(), |d| {
                        d.drag_over::<organize::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop))).on_drop(cx.listener(move |this, d: &organize::Dragged, _, cx| {
                            let ids = d.ids.borrow().clone();
                            this.add_photos_to_board(id, ids, cx);
                        }))
                    })
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, w, cx| this.board_row_menu(id, ev.position, w, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_board(id, cx)));
                body = body.child(row);
            }
        }

        body = body.child(self.section("Folders", true, None, cx));
        if !self.folded("Folders") {
            body = body.children(self.folder_rows(cx));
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
