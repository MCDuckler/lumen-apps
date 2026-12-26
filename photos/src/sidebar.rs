//! The sidebar: the library's places, pinned and recent albums, then one row each for All
//! Albums, Boards, Folders, Galleries, Types and Utilities. It stays short however many albums
//! and folders there are: those rows unfold in place, and Go To (Ctrl+P) finds the rest.
//!
//! Glyphs are secondary-coloured (accent only on the current row), counts follow the active
//! library scope (All · Camera · Pictures), albums show their key photo.

use crate::{
    library::{FolderNode, Scope, Source},
    organize, Photos,
};
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, ObjectFit, SharedString, Window};
use lumen_ui::{chrome, controls::symbol, theme::*};
use std::collections::HashMap;

/// Shown even when empty (as Photos keeps them; Imported and Duplicates load lazily).
const ALWAYS: [Scope; 6] = [Scope::Favorites, Scope::Imported, Scope::ToSort, Scope::Duplicates, Scope::Hidden, Scope::Deleted];
/// What the Types and Utilities rows hold.
const TYPES: [Scope; 4] = [Scope::Videos, Scope::Screenshots, Scope::Raw, Scope::Edited];
const UTILITIES: [Scope; 4] = [Scope::Duplicates, Scope::Rejected, Scope::Hidden, Scope::Deleted];
/// How far the rows inside an unfolded one are set in.
const INDENT: f32 = 14.;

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
                .pl(px(2. + INDENT * (n.depth + 1) as f32))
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

    pub fn scope_count(&mut self, s: Scope) -> Option<usize> {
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
            Scope::ToSort => 22,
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

    fn row_open(&self, row: &str) -> bool {
        self.opened.iter().any(|o| o == row)
    }

    fn toggle_row(&mut self, row: &'static str, cx: &mut Context<Self>) {
        match self.opened.iter().position(|o| o == row) {
            Some(i) => {
                self.opened.remove(i);
            }
            None => self.opened.push(row.into()),
        }
        self.remember();
        cx.notify();
    }

    /// A row that unfolds into a list. Folded, it is lit while the current place is inside.
    fn fold_row(&self, name: &'static str, icon: &str, holds_current: bool, trail: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let open = self.row_open(name);
        let lit = holds_current && !open;
        let glyph = symbol(icon, 16., if lit { pal().accent } else { pal().text_dim });
        chrome::sidebar_item_with(SharedString::from(format!("fold-{name}")), glyph, name, lit)
            .children(trail)
            .child(div().flex_none().mr(px(-2.)).child(symbol(if open { "go-down" } else { "go-next" }, 10., pal().text_dim)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(name, cx)))
            .into_any_element()
    }

    /// A small + at the end of a heading or row.
    fn plus(&self, id: &'static str, tip: String, f: impl Fn(&mut Photos, &mut Context<Photos>) + 'static, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_none()
            .size(px(20.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(pal().hover)))
            .child(symbol("list-add", 13., pal().text_dim))
            .tooltip(lumen_ui::controls::tip(tip))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                f(this, cx)
            }))
    }

    fn album_row(&mut self, id: i64, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.album(id)?.clone();
        let current = self.scope == Scope::Album(id) && !(self.board_active() && self.row_open("Boards"));
        let icon = self.album_icon(a.cover_id.as_deref(), current, scale);
        let row = chrome::sidebar_item_with(("album", id as usize), icon, a.name.clone(), current)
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
        Some(row.into_any_element())
    }

    fn board_rows(&mut self, scale: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (i, b) in self.boards_shown().into_iter().enumerate() {
            let id = b.id;
            let album = b.album_id;
            let current = self.board_showing(&b);
            let icon = match b.cover_id.as_deref().and_then(|c| self.lib.get(c)).cloned().and_then(|it| self.thumbs.get(&it, (18.0 * scale) as u32)) {
                Some(t) => img(t).size(px(18.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element(),
                None => symbol("board-frame", 16., if current { pal().accent } else { pal().text_dim }),
            };
            let row = chrome::sidebar_item_with(("board", i), icon, b.name.clone(), current)
                .pl(px(8. + INDENT))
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
            out.push(row.into_any_element());
        }
        out
    }

    /// Album boards are made empty on first look; they show once something is on them.
    pub fn boards_shown(&self) -> Vec<crate::api::BoardInfo> {
        self.boards.list.iter().filter(|b| b.album_id.is_none() || b.photos > 0 || self.board_showing(b)).cloned().collect()
    }

    fn gallery_rows(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let galleries = self.share.galleries.clone().unwrap_or_default();
        let mut out = Vec::new();
        for (i, g) in galleries.iter().enumerate() {
            let album = g.album_id;
            let n = if g.live < g.total { format!("{} / {}", group(g.live as usize), group(g.total as usize)) } else { group(g.live as usize) };
            let gid = g.id;
            let syncing = self.activity.publish.iter().find(|p| p.0 == gid).copied();
            let changed = self.activity.changed.get(&gid).copied().filter(|n| *n > 0 && syncing.is_none());
            let label = match (syncing, changed) {
                (Some((_, done, total)), _) => sync_label(done as usize, total as usize, window),
                (None, Some(c)) => changed_pill(c as usize)
                    .id(("gal-sync", i))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba((pal().accent << 8) | 0x44)))
                    .tooltip(lumen_ui::controls::tip("Sync now: renders and uploads the changed photos"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.sync_gallery_now(gid, cx);
                    }))
                    .into_any_element(),
                (None, None) => div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(n).into_any_element(),
            };
            // the album's own row shows the selection
            let row = chrome::sidebar_item_with(("gallery", i), symbol("globe", 16., pal().text_dim), g.title.clone(), false)
                .pl(px(8. + INDENT))
                .child(label)
                .tooltip(lumen_ui::controls::tip(g.url.clone()))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.album_menu(album, ev, w, cx)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Album(album), cx)));
            out.push(row.into_any_element());
        }
        out
    }

    /// What the folded Galleries row says: an upload, how many have changes, else how many.
    fn galleries_label(&self, window: &Window) -> AnyElement {
        let galleries = self.share.galleries.as_deref().unwrap_or_default();
        let busy: Vec<_> = self.activity.publish.iter().filter(|p| galleries.iter().any(|g| g.id == p.0)).collect();
        if !busy.is_empty() {
            return sync_label(busy.iter().map(|p| p.1 as usize).sum(), busy.iter().map(|p| p.2 as usize).sum(), window);
        }
        match galleries.iter().filter(|g| self.activity.changed.get(&g.id).is_some_and(|n| *n > 0)).count() {
            0 => count_label(Some(galleries.len())).into_any_element(),
            n => changed_pill(n).into_any_element(),
        }
    }

    pub fn sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let mut body = chrome::sidebar_scroll("sidebar");
        for s in [Scope::Library, Scope::Favorites, Scope::Imported, Scope::ToSort] {
            body = body.children(self.scope_row(s, cx));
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

        let pinned: Vec<i64> = self.org.albums.iter().filter(|a| a.pinned).map(|a| a.id).collect();
        let recent = self.side_albums();
        if !pinned.is_empty() {
            body = body.child(self.section("Pinned", true, None, cx));
            if !self.folded("Pinned") {
                for id in &pinned {
                    body = body.children(self.album_row(*id, scale, cx));
                }
            }
        }
        let add = self.plus("new-album", crate::commands::tip_text(&crate::NewAlbum), |t, cx| t.start_new_album(cx), cx).mt(px(10.)).mr(px(14.)).into_any_element();
        body = body.child(self.section("Recent Albums", true, Some(add), cx));
        if !self.folded("Recent Albums") {
            for id in &recent {
                body = body.children(self.album_row(*id, scale, cx));
            }
        }

        body = body.child(div().flex_none().h(px(1.)).mx(px(18.)).my(px(9.)).bg(rgba(pal().separator)));

        // lit for an album that has no row above
        let elsewhere = matches!(self.scope, Scope::Album(id) if !pinned.contains(&id) && !recent.contains(&id));
        let all = self.scope == Scope::Albums || elsewhere;
        let glyph = symbol(Scope::Albums.symbol(), 16., if all { pal().accent } else { pal().text_dim });
        let n = self.org.albums.len();
        body = body.child(
            chrome::sidebar_item_with("all-albums", glyph, "All Albums", all)
                .child(count_label((n > 0).then_some(n)))
                .tooltip(lumen_ui::controls::tip(format!("{}; drop photos here to choose an album", crate::commands::tip_text(&crate::ShowAlbums))))
                .drag_over::<organize::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
                .on_drop(cx.listener(|this, d: &organize::Dragged, _, cx| {
                    let ids = d.ids.borrow().clone();
                    this.open_picker_for(ids, cx);
                }))
                .on_click(cx.listener(|this, _, _, cx| this.set_scope(Scope::Albums, cx))),
        );

        let boards = self.boards_shown().len();
        let trail = match self.row_open("Boards") {
            true => self.plus("new-board", crate::commands::tip_text(&crate::NewBoard), |t, cx| t.new_board(cx), cx).into_any_element(),
            false => count_label((boards > 0).then_some(boards)).into_any_element(),
        };
        body = body.child(self.fold_row("Boards", "board-frame", matches!(self.scope, Scope::Board(_)), Some(trail), cx));
        if self.row_open("Boards") {
            body = body.children(self.board_rows(scale, cx));
        }

        let folders = self.folder_nodes().iter().filter(|n| n.depth == 0).count();
        if folders > 0 {
            let trail = count_label(Some(folders)).into_any_element();
            body = body.child(self.fold_row("Folders", "folder", matches!(self.scope, Scope::Folder(_)), Some(trail), cx));
            if self.row_open("Folders") {
                body = body.children(self.folder_rows(cx));
            }
        }

        if self.share.galleries.as_ref().is_some_and(|g| !g.is_empty()) {
            let trail = self.galleries_label(window);
            body = body.child(self.fold_row("Galleries", "globe", false, Some(trail), cx));
            if self.row_open("Galleries") {
                body = body.children(self.gallery_rows(window, cx));
            }
        }

        for (name, icon, scopes) in [("Types", "image-x-generic", TYPES), ("Utilities", "user-trash", UTILITIES)] {
            body = body.child(self.fold_row(name, icon, scopes.contains(&self.scope), None, cx));
            if self.row_open(name) {
                for s in scopes {
                    body = body.children(self.scope_row(s, cx).map(|r| div().pl(px(INDENT)).child(r)));
                }
            }
        }
        chrome::sidebar_pane(window).child(body)
    }
}

/// An upload: a spinner and how far it is.
fn sync_label(done: usize, total: usize, window: &Window) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(11.))
        .text_color(rgb(pal().text_dim))
        .child(lumen_ui::controls::spinner(10., pal().text_dim, window))
        .child(if total > 0 { format!("{} / {}", group(done), group(total)) } else { "…".into() })
        .into_any_element()
}

fn changed_pill(n: usize) -> gpui::Div {
    div()
        .flex_none()
        .px(px(7.))
        .h(px(18.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgba((pal().accent << 8) | 0x26))
        .text_size(px(10.5))
        .text_color(rgb(pal().accent))
        .child(format!("{} changed", group(n)))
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
