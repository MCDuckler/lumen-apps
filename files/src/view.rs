//! Drawing Files with lumen-ui: sidebar places, toolbar, icon grid / list (both virtualized),
//! path bar.

use crate::{
    dnd, icons,
    model::{self, SortKey},
    Files, ViewMode,
};
use gpui::{div, img, prelude::*, ExternalPaths, ObjectFit, px, rgb, rgba, uniform_list, AnyElement, Context, MouseButton, MouseDownEvent, SharedString, Window};
use lumen_ui::{
    chrome,
    controls::{capsule, capsule_button, icon, placeholder, symbol},
    list,
    theme::*,
};
use crate::quicklook::Preview;
use std::path::PathBuf;

const GRID_PAD: f32 = 14.;
const TILE_W: f32 = 104.;
const TILE_H: f32 = 112.;
const COL_DATE: f32 = 170.;
const COL_SIZE: f32 = 90.;
const COL_KIND: f32 = 130.;
/// The list's column header (under the toolbar, in the scroll edge).
const HEADER_H: f32 = 26.;

impl Files {
    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut pane = chrome::sidebar_pane(window);
        let mut last_section = "";
        for (i, place) in self.places.iter().enumerate() {
            if place.section != last_section {
                last_section = place.section;
                pane = pane.child(chrome::sidebar_section(place.section, i == 0));
            }
            let current = place.path.as_ref() == Some(&self.dir);
            pane = pane.child(
                chrome::sidebar_item(("place", i), place.icon, place.name.clone(), current)
                    .when(!place.path.is_some(), |d| d.text_color(rgb(pal().text_dim)))
                    .when(place.ejectable, |d| {
                        d.child(div().flex_1()).child(
                            div()
                                .id(("eject", i))
                                .p(px(3.))
                                .rounded_full()
                                .hover(|s| s.bg(rgba(pal().hover)))
                                .child(lumen_ui::controls::symbol("media-eject", 12., pal().text_dim))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.eject_place(i, cx);
                                })),
                        )
                    })
                    .when_some(place.path.clone(), |d, target| drop_target(d, target, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_place(i, cx))),
            );
        }
        pane
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icons_on = self.mode == ViewMode::Icons;
        chrome::toolbar()
            .child(
                capsule("nav")
                    .child(
                        capsule_button("back", "go-previous", !self.back.is_empty(), false)
                            .on_click(cx.listener(|this, _, w, cx| this.on_back(&crate::Back, w, cx))),
                    )
                    .child(
                        capsule_button("fwd", "go-next", !self.forward.is_empty(), false)
                            .on_click(cx.listener(|this, _, w, cx| this.on_forward(&crate::Forward, w, cx))),
                    ),
            )
            .child(chrome::title(match &self.search {
                Some(s) if !s.query.trim().is_empty() => format!("Searching “{}”", folder_name(&self.dir)),
                _ => folder_name(&self.dir),
            }))
            .child(div().flex_1())
            .when(self.in_trash(), |d| {
                d.child(
                    capsule("trash").child(
                        div()
                            .id("empty-trash")
                            .h(px(26.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .text_size(px(12.))
                            .text_color(rgb(if self.empty_armed { pal().danger } else { pal().text }))
                            .hover(|s| s.bg(rgba(pal().hover)))
                            .child(if self.empty_armed { "Empty Trash? Click again" } else { "Empty Trash" })
                            .on_click(cx.listener(|this, _, _, cx| this.empty_trash_clicked(cx))),
                    ),
                )
            })
            .child({
                // One capsule morphing between the search button and the field: the width
                // springs (MORPH), the field and its close button fade in once there is room.
                let open = self.search.is_some();
                let key: gpui::SharedString = "search".into();
                let w = lumen_ui::interact::with(window, &key, |c| {
                    c.spring("w", if open { 220. } else { 44. }, lumen_motion::presets::MORPH)
                });
                let reveal = ((w - 90.) / 110.).clamp(0., 1.);
                let mut cap = capsule(key)
                    .w(px(w))
                    .gap(px(6.))
                    .overflow_hidden()
                    // Clear of the glass bezel, which bends what lies in it.
                    .pl(px(14.))
                    .pr(px(10.))
                    .child(div().flex_none().child(symbol("system-search", 16., if open { pal().text_dim } else { pal().text })));
                if let (Some(s), true) = (&self.search, reveal > 0.) {
                    cap = cap
                        .child(div().flex_1().min_w_0().overflow_hidden().opacity(reveal).child(s.input.clone()))
                        .child(
                            div()
                                .id("search-close")
                                .flex_none()
                                .rounded_full()
                                .opacity(reveal)
                                .hover(|d| d.bg(rgba(pal().hover)))
                                .child(symbol("window-close", 12., pal().text_dim))
                                .on_click(cx.listener(|this, _, _, cx| this.end_search(cx))),
                        );
                }
                if !open {
                    cap = cap.cursor_pointer().on_click(cx.listener(|this, _, w, cx| this.on_find(&crate::Find, w, cx)));
                }
                cap
            })
            .child(lumen_ui::controls::segmented(
                "view",
                &["view-grid", "view-list"],
                if icons_on { 0 } else { 1 },
                {
                    let l = cx.listener(|this: &mut Files, i: &usize, _, cx| this.set_mode(if *i == 0 { ViewMode::Icons } else { ViewMode::List }, cx));
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ))
    }

    fn tile(&self, i: usize, thumb: Option<std::path::PathBuf>, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.entries[i];
        let selected = self.sel.contains(i);
        let folder = e.is_dir.then(|| e.path.clone());
        div()
            .id(("tile", i))
            .on_drag(dnd::Dragged::new(cx.weak_entity(), i), |d, at, w, cx| d.start(at, w, cx))
            .external_drag_payload(|d: &dnd::Dragged, _, _| d.external())
            .when_some(folder, |d, target| drop_target(d, target, cx))
            .w(px(TILE_W))
            .h(px(TILE_H))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .pt(px(6.))
            .child(
                div()
                    .size(px(72.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .relative()
                    .when(selected, |d| d.bg(rgba(pal().selected)))
                    .child({
                        // Where this icon is: Quick Look grows out of it.
                        let (rects, path) = (self.tile_rects.clone(), e.path.clone());
                        gpui::canvas(move |b, _, _| { rects.borrow_mut().insert(path, b); }, |_, _, _, _| {}).absolute().size_full()
                    })
                    .child(match thumb {
                        Some(t) => img(t).size(px(62.)).object_fit(ObjectFit::Contain).into_any_element(),
                        None => icon(icons::for_entry(e, 64), 60.),
                    }),
            )
            .child(match self.rename_field(e) {
                Some(field) => div().w(px(TILE_W - 4.)).child(field).into_any_element(),
                None => div()
                    .max_w(px(TILE_W - 6.))
                    .px(px(5.))
                    .rounded(px(5.))
                    .text_size(px(12.))
                    .text_center()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_color(rgb(pal().text))
                    .when(selected, |d| d.bg(rgb(if active { pal().accent } else { pal().sel_inactive })))
                    .when(e.is_link, |d| d.italic())
                    .child(tile_label(&e.name))
                    .into_any_element(),
            })
            .on_click(cx.listener(move |this, ev, _, cx| {
                cx.stop_propagation();
                this.click(i, ev, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.context_menu(Some(i), ev.position, window, cx);
            }))
            .into_any_element()
    }

    fn icon_view(&self, cols: usize, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.entries.len().div_ceil(cols);
        let list = uniform_list(
            "grid",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let active = window.is_window_active();
                range
                    .map(|r| {
                        let mut row = div().flex().px(px(GRID_PAD));
                        for i in r * cols..((r + 1) * cols).min(this.entries.len()) {
                            let thumb = this.thumb(i, cx);
                            row = row.child(this.tile(i, thumb, active, cx));
                        }
                        row.into_any_element()
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .pt(px(TOOLBAR_H + 4.));
        self.smooth_scrolling(list)
    }

    fn list_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sorted = |key| (self.sort.key == key).then_some(self.sort.ascending);
        list::header()
            .child(list::header_cell("h-name", "Name", sorted(SortKey::Name)).flex_1().pl(px(32.)).on_click(cx.listener(|t, _, _, cx| t.set_sort(SortKey::Name, cx))))
            .child(list::header_cell("h-date", "Date Modified", sorted(SortKey::Modified)).w(px(COL_DATE)).on_click(cx.listener(|t, _, _, cx| t.set_sort(SortKey::Modified, cx))))
            .child(list::header_cell("h-size", "Size", sorted(SortKey::Size)).w(px(COL_SIZE)).justify_end().on_click(cx.listener(|t, _, _, cx| t.set_sort(SortKey::Size, cx))))
            .child(list::header_cell("h-kind", "Kind", sorted(SortKey::Kind)).w(px(COL_KIND)).pl(px(16.)).on_click(cx.listener(|t, _, _, cx| t.set_sort(SortKey::Kind, cx))))
    }

    fn list_row(&self, i: usize, thumb: Option<std::path::PathBuf>, active: bool, g: &list::Glide, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.entries[i];
        let selected = self.sel.contains(i);
        let folder = e.is_dir.then(|| e.path.clone());
        list::glide_row(g, i, selected, active, i % 2 == 1)
            .on_drag(dnd::Dragged::new(cx.weak_entity(), i), |d, at, w, cx| d.start(at, w, cx))
            .external_drag_payload(|d: &dnd::Dragged, _, _| d.external())
            .when_some(folder, |d, target| drop_target(d, target, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .child(match thumb {
                        Some(t) => img(t).size(px(16.)).object_fit(ObjectFit::Contain).into_any_element(),
                        None => icon(icons::for_entry(e, 16), 16.),
                    })
                    .child(match self.rename_field(e) {
                        Some(field) => div().flex_1().child(field).into_any_element(),
                        None => div().truncate().when(e.is_link, |d| d.italic()).child(e.name.clone()).into_any_element(),
                    }),
            )
            .child(list::cell(COL_DATE, selected).child(model::human_date(e.modified)))
            .child(list::cell(COL_SIZE, selected).flex().justify_end().child(if e.is_dir { "--".to_string() } else { model::human_size(e.size) }))
            .child(list::cell(COL_KIND, selected).pl(px(16.)).child(model::kind(e)))
            .on_click(cx.listener(move |this, ev, _, cx| {
                cx.stop_propagation();
                this.click(i, ev, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.context_menu(Some(i), ev.position, window, cx);
            }))
            .into_any_element()
    }

    fn list_view(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .child(
                uniform_list(
                    "list",
                    self.entries.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                        let active = window.is_window_active();
                        // the highlights slide: one row selected (several draw their own)
                        let one = (this.sel.len() == 1).then(|| this.sel.set.iter().next().copied()).flatten();
                        let g = list::glide(window, "files-list", one);
                        range
                            .map(|i| {
                                let thumb = this.thumb(i, cx);
                                this.list_row(i, thumb, active, &g, cx)
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .px(px(10.))
                .pt(px(TOOLBAR_H + HEADER_H + 2.)),
            )
            .child(lumen_ui::scroll::smooth(self.scroll.0.borrow().base_handle.clone(), "files-list"))
            .into_any_element()
    }

    /// A scrolling list with lumen-ui's smooth scrolling over it.
    fn smooth_scrolling(&self, list: impl IntoElement) -> AnyElement {
        div()
            .relative()
            .size_full()
            .child(list)
            .child(lumen_ui::scroll::smooth(self.scroll.0.borrow().base_handle.clone(), "files-list"))
            .into_any_element()
    }

    /// The name field when `e` is being renamed.
    fn rename_field(&self, e: &model::Entry) -> Option<AnyElement> {
        let r = self.renaming.as_ref().filter(|r| r.path == e.path)?;
        Some(r.input.clone().into_any_element())
    }

    fn path_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(g) = &self.goto {
            return chrome::status_bar().child(div().flex_1().child(g.input.clone()));
        }
        // Searching: where the selected result lives.
        let at = match (self.searching(), self.sel.cursor.and_then(|c| self.entries.get(c))) {
            (true, Some(e)) => e.path.parent().map(PathBuf::from).unwrap_or_else(|| self.dir.clone()),
            _ => self.dir.clone(),
        };
        let mut crumbs = div().flex_1().flex().items_center().gap(px(2.)).min_w_0().overflow_hidden();
        let parts: Vec<PathBuf> = at.ancestors().map(PathBuf::from).collect::<Vec<_>>().into_iter().rev().collect();
        let last = parts.len().saturating_sub(1);
        for (n, p) in parts.into_iter().enumerate() {
            if n > 0 {
                crumbs = crumbs.child(div().text_color(rgb(pal().text_disabled)).child("›"));
            }
            let name: SharedString = folder_name(&p).into();
            crumbs = crumbs.child(
                div()
                    .id(("crumb", n))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .rounded(px(4.))
                    .text_color(rgb(if n == last { pal().text } else { pal().text_dim }))
                    .hover(|s| s.bg(rgba(pal().hover)))
                    .child(icon(lumen_ui::icons::themed_path(if n == 0 { "drive-harddisk" } else { "folder" }, 16), 14.))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(p.clone(), cx))),
            );
        }
        let n = self.entries.len();
        let running = self.search.as_ref().is_some_and(|s| s.running);
        let status = match self.sel.len() {
            _ if running => "Searching…".to_string(),
            0 if self.searching() && n >= model::SEARCH_MAX => format!("First {n} results"),
            0 if self.searching() => format!("{n} result{}", if n == 1 { "" } else { "s" }),
            0 => format!("{n} item{}", if n == 1 { "" } else { "s" }),
            s => format!("{s} of {n} selected"),
        };
        let (status, warn) = match (&self.busy, &self.notice) {
            (Some(b), _) => (b.clone(), false),
            (None, Some(n)) => (n.clone(), true),
            (None, None) => (status, false),
        };
        chrome::status_bar()
            .child(crumbs)
            .child(div().flex_none().max_w(px(360.)).truncate().when(warn, |d| d.text_color(rgb(pal().text))).child(status))
    }
}

pub fn folder_name(p: &std::path::Path) -> String {
    if dirs::home_dir().as_deref() == Some(p) {
        return std::env::var("USER").unwrap_or_else(|_| "Home".into());
    }
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Computer".into())
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_focus(window, cx);
        self.test_menu(window, cx);
        if self.quicklook.is_some() {
            self.sync_quicklook(cx);
        }
        let content_w = f32::from(window.viewport_size().width) - INSET * 3. - SIDEBAR_W - GRID_PAD * 2.;
        self.cols = ((content_w / TILE_W).floor() as usize).max(1);
        let content = if let Some(err) = &self.error {
            placeholder(format!("Can't open this folder: {err}"))
        } else if self.entries.is_empty() {
            placeholder(if self.loading.is_some() { "" } else { "Folder is empty" })
        } else {
            match self.mode {
                ViewMode::Icons => self.icon_view(self.cols, cx),
                ViewMode::List => self.list_view(cx),
            }
        };
        chrome::window_root(window)
            .key_context("Files")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_parent))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_forward))
            .on_action(cx.listener(Self::on_toggle_hidden))
            .on_action(cx.listener(Self::on_icon_view))
            .on_action(cx.listener(Self::on_list_view))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_deselect))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_close))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_trash))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_duplicate))
            .on_action(cx.listener(Self::on_copy_path))
            .on_action(cx.listener(Self::on_open_terminal))
            .on_action(cx.listener(Self::on_put_back))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_goto))
            .on_action(cx.listener(Self::on_empty_trash))
            .on_action(cx.listener(Self::on_extract))
            .on_action(cx.listener(Self::on_compress))
            .on_action(cx.listener(Self::on_open_with))
            .on_action(cx.listener(Self::on_quicklook))
            .on_action(cx.listener(Self::on_make_alias))
            .on_action(cx.listener(Self::on_paste_into))
            .on_action(cx.listener(Self::on_sort_by))
            .on_action(cx.listener(Self::on_sort_ascending))
            .on_action(cx.listener(Self::on_sort_descending))
            .on_action(cx.listener(Self::on_new_document))
            .on_action(cx.listener(Self::on_add_to_sidebar))
            .on_action(cx.listener(Self::on_set_wallpaper))
            .on_action(cx.listener(Self::on_show_enclosing))
            .on_any_mouse_down(|ev, _, cx| {
                if ev.button == MouseButton::Left && lumen_ui::menu::is_open() {
                    lumen_ui::menu::close(cx);
                }
            })
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.sidebar(window, cx))
            .child(
                chrome::main_column()
                    .child(
                        // The view runs under the toolbar (Tahoe): the toolbar and the list
                        // header float over it in the scroll edge.
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("content")
                                    .size_full()
                                    .when(!self.searching() && !self.in_trash(), |d| {
                                        let here = self.dir.clone();
                                        d.on_drop(cx.listener({
                                            let here = here.clone();
                                            move |this, d: &dnd::Dragged, window, cx| this.on_drop_internal(here.clone(), d, window, cx)
                                        }))
                                        .on_drop(cx.listener(move |this, d: &ExternalPaths, window, cx| this.on_drop_external(here.clone(), d, window, cx)))
                                    })
                                    .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                        this.context_menu(None, ev.position, window, cx);
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_rename(cx);
                                        this.sel.clear();
                                        this.empty_armed = false;
                                        cx.notify();
                                    }))
                                    .child(content),
                            )
                            .child(
                                chrome::scroll_edge()
                                    .child(self.toolbar(window, cx))
                                    .when(self.mode == ViewMode::List && !self.entries.is_empty(), |d| d.child(self.list_header(cx)))
                                    .child(chrome::scroll_edge_fade()),
                            ),
                    )
                    .child(self.path_bar(cx)),
            )
            .relative()
            .when_some(self.quicklook_overlay(window, cx), |d, o| d.child(o))
            .child(lumen_ui::glass::layer_hidden(self.quicklook.is_some()))
    }
}

impl Files {
    /// Frees the texture of the decoded image Quick Look no longer shows (GPUI keeps them until
    /// told, and paging through a card of raws would pile them up).
    fn free_ql_image(&self, cx: &mut Context<Self>) {
        let now = match self.ql_last.borrow().as_ref().and_then(|q| q.preview.as_ref()) {
            Some(Preview::Decoded(i)) => Some(i.clone()),
            _ => None,
        };
        let old = self.ql_image.replace(now.clone());
        if let Some(old) = old.filter(|o| now.is_none_or(|n| n.id != o.id)) {
            // Once this frame is drawn: the window is away from the app while it renders.
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }

    /// Quick Look: a card over the dimmed window; a click outside closes it.
    fn quicklook_overlay(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The card grows out of the tile's icon and shrinks back into it (MORPH); the preview
        // fades in once the shape is most of the way there.
        if let Some(q) = &self.quicklook {
            *self.ql_last.borrow_mut() = Some(q.clone());
        }
        let open = self.quicklook.is_some();
        let t = lumen_ui::interact::animate(window, &"quicklook".into(), open as u8 as f32, lumen_motion::presets::MORPH);
        if !open && t < 0.01 {
            self.ql_last.borrow_mut().take();
            self.free_ql_image(cx);
            return None;
        }
        self.free_ql_image(cx);
        let last = self.ql_last.borrow();
        let q = last.as_ref()?;
        let e = self.entries.iter().find(|e| e.path == q.path)?;
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (w, h) = ((vw * 0.72).min(980.), (vh * 0.8).min(780.));
        let (x1, y1) = ((vw - w) / 2., (vh - h) / 2.);
        let (x0, y0, w0, h0) = match self.tile_rects.borrow().get(&q.path) {
            Some(b) => (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)),
            None => (vw / 2. - 36., vh / 2. - 36., 72., 72.),
        };
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        let reveal = ((t - 0.45) / 0.55).clamp(0., 1.);
        let meta = if e.is_dir {
            model::kind(e).to_string()
        } else {
            format!("{} · {}", model::kind(e), model::human_size(e.size))
        };
        // The card less its border, title bar and padding. The box carries its own aspect ratio:
        // GPUI would set the image's, and the layout then raises the height to width / ratio,
        // which cuts off portrait images.
        let (iw, ih) = ((lerp(w0, w) - 34.).max(1.), (lerp(h0, h) - 78.).max(1.));
        let fitted = |mut i: gpui::Img| {
            i.style().aspect_ratio = Some(iw / ih);
            i.w(px(iw)).h(px(ih)).object_fit(ObjectFit::Contain).into_any_element()
        };
        let body: AnyElement = match &q.preview {
            None => div().into_any_element(),
            Some(Preview::Image(p)) => fitted(img(p.clone())),
            Some(Preview::Decoded(i)) => fitted(img(i.clone())),
            Some(Preview::Text(t)) => div()
                .id("ql-text")
                .size_full()
                .overflow_y_scroll()
                .rounded(px(8.))
                .bg(rgb(pal().field_bg))
                .p(px(14.))
                .font_family(FONT_MONO)
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(rgb(pal().text))
                .child(t.clone())
                .into_any_element(),
            Some(Preview::Info) => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(icon(icons::for_entry(e, 128), 128.))
                .child(div().pt(px(8.)).text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(e.name.clone()))
                .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(meta.clone()))
                .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(format!("Modified {}", model::human_date(e.modified))))
                .into_any_element(),
        };
        let card = div()
            .id("ql-card")
            .absolute()
            .left(px(lerp(x0, x1)))
            .top(px(lerp(y0, y1)))
            .w(px(lerp(w0, w).max(1.)))
            .h(px(lerp(h0, h).max(1.)))
            .flex()
            .flex_col()
            .rounded(px(lerp(10., PANE_RADIUS)))
            .bg(rgb(pal().popover_bg))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_lg()
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(rgba(pal().hairline))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child(e.name.clone()))
                    .child(div().flex_none().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(meta))
                    .child(
                        div()
                            .id("ql-open")
                            .flex_none()
                            .px(px(12.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(rgba(pal().capsule))
                            .hover(|d| d.bg(rgba(pal().pressed)))
                            .text_size(px(12.))
                            .child(if e.is_dir { "Open" } else { "Open with Default App" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quicklook = None;
                                this.open_selected(cx);
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().p(px(16.)).opacity(reveal).child(body));
        Some(
            div()
                .id("ql")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(px(WINDOW_RADIUS))
                .bg(gpui::rgba((0x7a as f32 * t.clamp(0., 1.)) as u32))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.quicklook = None;
                    cx.notify();
                }))
                .child(card)
                .into_any_element(),
        )
    }
}

/// Makes an element take drops for folder `target`: highlighted while something that can go
/// there hovers, moving (Ctrl: copying) it there on release. Stops the drop reaching the view
/// behind (which would drop into the open folder).
fn drop_target(d: gpui::Stateful<gpui::Div>, target: PathBuf, cx: &mut Context<Files>) -> gpui::Stateful<gpui::Div> {
    let t1 = target.clone();
    let t2 = target.clone();
    let t3 = target;
    d.can_drop(move |v, _, _| dnd::is_target(&t1, v))
        .drag_over::<dnd::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
        .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
        .on_drop(cx.listener(move |this, d: &dnd::Dragged, window, cx| {
            cx.stop_propagation();
            this.on_drop_internal(t2.clone(), d, window, cx);
        }))
        .on_drop(cx.listener(move |this, d: &ExternalPaths, window, cx| {
            cx.stop_propagation();
            this.on_drop_external(t3.clone(), d, window, cx);
        }))
}

/// A tile's name as Finder sets it: two lines at most, long names shortened in the middle
/// (keeping the extension), and break chances after `_ - .` and inside long runs, so
/// "portal_citymap_clouds_preview.jpg" wraps instead of running past the tile.
pub fn tile_label(name: &str) -> String {
    const MAX: usize = 24;
    let chars: Vec<char> = name.chars().collect();
    let short: Vec<char> = if chars.len() > MAX {
        let tail = 9.min(chars.len() / 2);
        chars[..MAX - tail - 1].iter().copied().chain(['…']).chain(chars[chars.len() - tail..].iter().copied()).collect()
    } else {
        chars
    };
    let mut out = String::new();
    let mut run = 0;
    for c in short {
        out.push(c);
        run += 1;
        if c.is_whitespace() {
            run = 0;
        } else if matches!(c, '_' | '-' | '.' | '…') || run >= 11 {
            out.push('\u{200b}');
            run = 0;
        }
    }
    out
}
