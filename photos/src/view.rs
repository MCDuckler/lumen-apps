//! Drawing Photos with lumen-ui: sidebar collections, toolbar, the zoomable grid (only the
//! visible rows are built), Years/Months cards, status bar.

use crate::{
    layout::{Arrange, Rect, RowKind},
    library::{self, Scope, Source},
    organize, Level, Photos, Status,
};
use gpui::{
    canvas, div, img, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, DispatchPhase, MouseButton, ObjectFit,
    Pixels, ScrollDelta, ScrollEvent, Window,
};
use lumen_ui::{
    chrome,
    controls::{capsule, capsule_button, placeholder, symbol, tip},
    theme::*,
};
use std::time::Instant;

/// How long tiles glide to new places after a zoom or a layout switch.
const GLIDE_S: f32 = 0.22;
/// Extra content built above and below the viewport.
const OVERSCAN: f32 = 400.0;

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn lerp(a: Rect, b: Rect, t: f32) -> Rect {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Rect { x: m(a.x, b.x), y: m(a.y, b.y), w: m(a.w, b.w), h: m(a.h, b.h) }
}

impl Photos {
    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |s: Scope, cx: &mut Context<Self>| {
            let n = match s {
                Scope::Duplicates => self.org.dups.as_ref().map_or(0, |g| g.len()),
                Scope::Imported => 0,
                _ => self.lib.count(s, self.source),
            };
            let idx = Scope::ALL.iter().position(|x| *x == s).unwrap_or(99);
            chrome::sidebar_item(("scope", idx), s.symbol(), s.name(), self.scope == s)
                .child(div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(if n > 0 { group(n) } else { String::new() }))
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(s, cx)))
        };
        chrome::sidebar_pane(window).child(
            chrome::sidebar_scroll("sidebar")
                .child(chrome::sidebar_section("Photos", true))
                .child(row(Scope::Library, cx))
                .child(chrome::sidebar_section("Collections", false))
                .children([Scope::Favorites, Scope::Videos, Scope::Screenshots, Scope::Raw, Scope::Edited, Scope::Rejected].map(|s| row(s, cx)))
                .child(chrome::sidebar_section("Other", false))
                .child(row(Scope::Imported, cx))
                .child(row(Scope::Duplicates, cx))
                .children([Scope::Hidden, Scope::Deleted].map(|s| row(s, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(chrome::sidebar_section("Albums", false).flex_1())
                        .child(
                            div()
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
                                .tooltip(lumen_ui::controls::tip("New Album (Ctrl+N)"))
                                .on_click(cx.listener(|this, _, _, cx| this.start_new_album(cx))),
                        ),
                )
                .children(self.org.albums.iter().enumerate().map(|(i, a)| {
                    let id = a.id;
                    let current = self.scope == Scope::Album(id);
                    chrome::sidebar_item(("album", i), "folder", a.name.clone(), current)
                        .when(a.published > 0, |d| d.child(div().flex_none().child(symbol("emblem-shared", 12., pal().text_dim))))
                        .child(div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(if a.count > 0 { group(a.count) } else { String::new() }))
                        .drag_over::<organize::Dragged>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
                        .on_drop(cx.listener(move |this, d: &organize::Dragged, _, cx| {
                            let ids = d.ids.borrow().clone();
                            this.add_to_album(id, ids, cx);
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.album_menu(id, ev, w, cx)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Album(id), cx)))
                }))
                .when(self.share.galleries.as_ref().is_some_and(|g| !g.is_empty()), |d| d.child(chrome::sidebar_section("Galleries", false)))
                .children(self.share.galleries.iter().flatten().enumerate().map(|(i, g)| {
                    let album = g.album_id;
                    let current = self.scope == Scope::Album(album);
                    let n = if g.live < g.total { format!("{} / {}", group(g.live as usize), group(g.total as usize)) } else { group(g.live as usize) };
                    chrome::sidebar_item(("gallery", i), "emblem-shared", g.title.clone(), current)
                        .child(div().flex_none().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(n))
                        .tooltip(lumen_ui::controls::tip(g.url.clone()))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev, w, cx| this.album_menu(album, ev, w, cx)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_scope(Scope::Album(album), cx)))
                })),
        )
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let level = match self.level {
            Level::Years => 0,
            Level::Months => 1,
            Level::All => 2,
        };
        let source = match self.source {
            Source::All => 0,
            Source::Camera => 1,
            Source::Pictures => 2,
        };
        let tb = chrome::toolbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(chrome::title(self.place_name()))
                    .child(div().text_size(px(11.)).text_color(rgb(pal().text_dim)).truncate().child(self.subtitle())),
            )
            .child(div().flex_1());
        let searching = self.find.field.is_some();
        let tb = match self.search_field() {
            Some(f) => tb.child(f),
            None => tb.child(
                capsule("search").child(
                    capsule_button("search-btn", "edit-find", true, false)
                        .tooltip(tip("Search (Ctrl+F)"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_search(w, cx))),
                ),
            ),
        };
        let tb = if self.scope == Scope::Library && !searching {
            tb.child(lumen_ui::controls::segmented_text(
                "level",
                &["Years", "Months", "All Photos"],
                78.,
                level,
                {
                    let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                        this.set_level([Level::Years, Level::Months, Level::All][*i], cx)
                    });
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ))
        } else {
            tb
        };
        tb.child(lumen_ui::controls::segmented_text(
            "source",
            &["All", "Camera", "Pictures"],
            68.,
            source,
            {
                let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| this.set_source([Source::All, Source::Camera, Source::Pictures][*i], cx));
                move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
            },
            window,
        ))
        .when(self.level == Level::All, |d| {
            d.child(lumen_ui::controls::segmented(
                "arrange",
                &["view-grid", "view-queue"],
                if self.arrange == Arrange::Square { 0 } else { 1 },
                {
                    let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                        this.set_arrange(if *i == 0 { Arrange::Square } else { Arrange::Justified }, cx)
                    });
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ))
            .child(
                capsule("share").child(
                    capsule_button("share-btn", "document-send", !self.sel.is_empty(), false)
                        .tooltip(tip("Share (Export, Copy, Wallpaper…)"))
                        .on_click(cx.listener(|this, _, w, cx| {
                            let at = w.mouse_position();
                            this.share_menu(at, w, cx)
                        })),
                ),
            )
            .child({
                // log scale: equal slider steps feel like equal zoom steps
                let (lo, hi) = (crate::MIN_TILE.ln(), crate::MAX_TILE.ln());
                let v = (self.tile.ln() - lo) / (hi - lo);
                let l = cx.listener(move |this: &mut Photos, v: &f32, _, cx| {
                    let target = (lo + v * (hi - lo)).exp();
                    let f = target / this.tile;
                    this.zoom(f, None, cx);
                });
                lumen_ui::controls::slider("zoom", v, 90., window, move |v, w, cx| l(&v, w, cx))
            })
        })
    }

    /// The date range at the top of the view ("August 2026").
    fn subtitle(&self) -> String {
        if let Some(s) = self.search_subtitle() {
            return s;
        }
        match &self.status {
            Status::Starting => return "Starting the library…".into(),
            Status::Loading(n) => return format!("Loading the library… {}", group(*n)),
            Status::Offline(_) if self.lib.items.is_empty() => return "Offline".into(),
            _ => {}
        }
        if let Scope::Album(a) = self.scope {
            if let Some(g) = self.gallery_of(a) {
                return if g.live < g.total {
                    format!("Gallery · publishing {} of {}", group(g.live as usize), group(g.total as usize))
                } else {
                    format!("Gallery · {} online", group(g.live as usize))
                };
            }
        }
        let top = self.scroll_y() + TOOLBAR_H + 10.0;
        let r = self.layout.visible(top, top + 1.0);
        let pos = self.layout.rows[r.start.min(self.layout.rows.len().saturating_sub(1))..]
            .iter()
            .find_map(|row| match &row.kind {
                RowKind::Tiles { first, .. } => Some(*first),
                _ => None,
            });
        let Some(pos) = pos else { return String::new() };
        let key = match self.level {
            Level::All => self.item_at(pos).map(|i| i.month_key().to_string()),
            _ => self.cards.get(pos).map(|c| c.key.get(..7).unwrap_or(&c.key).to_string()),
        };
        match (self.level, key) {
            (Level::Years, Some(k)) => k.get(..4).unwrap_or("").to_string(),
            (_, Some(k)) if !k.is_empty() => library::month_title(&k),
            _ => String::new(),
        }
    }

    fn grid(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The grid fills the main column; its size comes from the window (exact bounds are
        // measured below for pointer maths).
        let vs = window.viewport_size();
        let (vw, vh) = (f32::from(vs.width) - INSET * 3. - SIDEBAR_W, f32::from(vs.height));
        let vp = self.viewport.get();
        if vp.w < 1.0 {
            self.viewport.set(Rect { x: INSET * 2. + SIDEBAR_W, y: 0., w: vw, h: vh });
        }
        self.ensure_layout(vw, vh);
        let scale = window.scale_factor();
        let top = self.scroll_y();
        let now = Instant::now();
        let t = self.anim_t0.map(|t0| now.duration_since(t0).as_secs_f32() / GLIDE_S);
        let glide = t.map(ease);
        if t.is_some_and(|t| t >= 1.0) {
            self.anim_t0 = None;
            self.anim_from.clear();
        }
        let level_fade = ease(now.duration_since(self.level_t0).as_secs_f32() / 0.18);
        if self.anim_t0.is_some() || level_fade < 1.0 {
            window.request_animation_frame();
        }
        let active = window.is_window_active();
        let today = chrono::Local::now().date_naive();

        let mut drawn = std::collections::HashMap::new();
        let mut children: Vec<AnyElement> = Vec::new();
        let rows = self.layout.visible(top - OVERSCAN, top + vh + OVERSCAN);
        for ri in rows {
            let row = self.layout.rows[ri].clone();
            match row.kind {
                RowKind::Header(si) => {
                    let s = &self.layout.sections[si];
                    let months = self.tile < crate::MONTH_SECTIONS_BELOW;
                    let title = if s.key.starts_with("imp:") {
                        self.import_title(&s.key)
                    } else if s.key.starts_with("dup:") {
                        format!("{} copies", s.len)
                    } else if months {
                        library::month_title(&s.key)
                    } else {
                        library::day_title(&s.key, today)
                    };
                    children.push(
                        div()
                            .absolute()
                            .left(px(16.))
                            .top(px(row.y))
                            .h(px(row.h))
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .pb(px(8.))
                            .child(div().text_size(px(if months { 15. } else { 17. })).font_weight(gpui::FontWeight::BOLD).child(title))
                            .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).pb(px(1.)).child(group_photos(s.len)))
                            .into_any_element(),
                    );
                }
                RowKind::Tiles { first, xs, ws } => {
                    for (j, (x, w)) in xs.iter().zip(&ws).enumerate() {
                        let pos = first + j;
                        let target = Rect { x: *x, y: row.y, w: *w, h: row.h };
                        let el = match self.level {
                            Level::All => self.tile_el(pos, target, top, glide, scale, active, &mut drawn, cx),
                            _ => self.card_el(pos, target, scale, cx),
                        };
                        children.extend(el);
                    }
                }
            }
        }
        self.drawn = drawn;

        let entity = cx.entity();
        let viewport = self.viewport.clone();
        let measure = canvas(
            move |b: Bounds<Pixels>, _, _| {
                viewport.set(Rect { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height) })
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        // Ctrl+scroll (and pinch-as-ctrl-scroll) zooms around the pointer. Painted before the
        // smooth-scroll overlay so it sees the event first in the capture phase.
        let zoomer = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let entity = entity.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || !bounds.contains(&ev.position) || !(ev.modifiers.control || ev.modifiers.platform) {
                        return;
                    }
                    cx.stop_propagation();
                    let f = match ev.delta {
                        ScrollDelta::Lines(l) => 1.12f32.powf(l.y),
                        ScrollDelta::Pixels(p) => (f32::from(p.y) * 0.006).exp(),
                    };
                    let at = (f32::from(ev.position.x - bounds.origin.x), f32::from(ev.position.y - bounds.origin.y));
                    entity.update(cx, |t, cx| t.zoom(f, Some(at), cx));
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let viewing = self.viewer.is_some();
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("grid")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.sel.is_empty() {
                            this.sel.clear();
                            cx.notify();
                        }
                    }))
                    .child(div().relative().w_full().h(px(self.layout.height)).opacity(level_fade).children(children)),
            )
            .child(measure)
            .when(!viewing, |d| d.child(zoomer).child(lumen_ui::scroll::smooth(self.scroll.clone(), "photos-grid")))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn tile_el(
        &mut self,
        pos: usize,
        target: Rect,
        top: f32,
        glide: Option<f32>,
        scale: f32,
        active: bool,
        drawn: &mut std::collections::HashMap<String, Rect>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let it = self.item_at(pos)?.clone();
        // Tiles glide in viewport coordinates: the scroll moved with the zoom anchor.
        let vt = Rect { y: target.y - top, ..target };
        let (r, fade) = match (glide, self.anim_from.get(&it.id)) {
            (Some(g), Some(from)) => (lerp(*from, vt, g), 1.0),
            (Some(g), None) => (vt, g),
            _ => (vt, 1.0),
        };
        drawn.insert(it.id.clone(), r);
        let a = it.aspect();
        let need = r.w.max(r.h) * scale * if self.arrange == Arrange::Square { a.max(1.0 / a) } else { 1.0 };
        let thumb = self.thumbs.get(&it, need as u32);
        let selected = self.sel.contains(&it.id);
        let cursor = self.cursor == Some(pos);
        let small = r.w < 70.0;
        Some(
            div()
                .id(("t", pos))
                .absolute()
                .left(px(r.x))
                .top(px(r.y + top))
                .w(px(r.w))
                .h(px(r.h))
                .opacity(fade)
                .overflow_hidden()
                .bg(rgba(pal().placeholder))
                .children(thumb.map(|t| img(t).size_full().object_fit(ObjectFit::Cover)))
                .when(it.rating < 0 && self.scope != Scope::Rejected, |d| d.opacity(0.4))
                .when(!small, |d| {
                    d.when(it.is_video(), |d| {
                        d.child(
                            badge_row(true).child(div().flex_1()).child(
                                div().text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(0xffffff)).child(it.duration.map(library::duration_label).unwrap_or_default()),
                            ),
                        )
                    })
                    .when(it.favorite, |d| d.child(badge_row(false).child(symbol("emblem-favorite", 13., 0xffffff))))
                    .when(it.rating > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(5.))
                                .right(px(6.))
                                .px(px(5.))
                                .rounded_full()
                                .bg(rgba(0x00000066))
                                .text_size(px(10.))
                                .text_color(rgb(0xffffff))
                                .child("★".repeat(it.rating as usize)),
                        )
                    })
                })
                .when(selected, |d| {
                    let c = if active { pal().accent } else { pal().sel_inactive };
                    d.child(div().absolute().inset_0().border(px(3.)).border_color(rgb(c))).child(
                        div()
                            .absolute()
                            .bottom(px(6.))
                            .right(px(6.))
                            .size(px(18.))
                            .rounded_full()
                            .bg(rgb(c))
                            .border_1()
                            .border_color(rgb(0xffffff))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(symbol("object-select", 11., 0xffffff)),
                    )
                })
                .when(cursor && !selected, |d| d.child(div().absolute().inset_0().border_1().border_color(rgba(pal().accent_ring))))
                .on_click(cx.listener(move |this, ev, _, cx| {
                    cx.stop_propagation();
                    this.click(pos, ev, cx);
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    this.tile_menu(pos, ev.position, w, cx);
                }))
                .on_drag(organize::Dragged::new(cx.weak_entity(), pos), |d, at, w, cx| d.start(at, w, cx))
                .external_drag_payload(|d: &organize::Dragged, _, _| d.external())
                .into_any_element(),
        )
    }

    fn card_el(&mut self, ci: usize, r: Rect, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.cards.get(ci)?.clone();
        let it = self.lib.items.get(card.item)?.clone();
        let a = it.aspect();
        let need = r.w.max(r.h) * scale * a.max(1.0 / a);
        let thumb = self.thumbs.get(&it, need as u32);
        let years = self.level == Level::Years;
        let title = if years { card.key.get(..4).unwrap_or("").to_string() } else { library::month_title(&card.key) };
        Some(
            div()
                .id(("c", ci))
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(rgba(pal().placeholder))
                .cursor_pointer()
                .children(thumb.map(|t| img(t).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover)))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .h(px(80.))
                        .rounded_t(px(14.))
                        .bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgba(0x00000080), 0.), gpui::linear_color_stop(rgba(0x00000000), 1.))),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(14.))
                        .top(px(10.))
                        .flex()
                        .flex_col()
                        .text_color(rgb(0xffffff))
                        .child(div().text_size(px(if years { 26. } else { 17. })).font_weight(gpui::FontWeight::BOLD).child(title))
                        .child(div().text_size(px(12.)).opacity(0.85).child(group_photos(card.count))),
                )
                .on_click(cx.listener(move |this, ev, _, cx| {
                    cx.stop_propagation();
                    this.click(ci, ev, cx);
                }))
                .into_any_element(),
        )
    }

    fn status_line(&self) -> String {
        if let Some(n) = &self.notice {
            return n.clone();
        }
        if let Some(v) = &self.viewer {
            let it = self.lib.get(&v.id);
            let dims = it.and_then(|i| Some(format!(" · {} × {}", i.w?, i.h?))).unwrap_or_default();
            return format!("{} of {}{dims}", group(v.pos + 1), group(self.view.len()));
        }
        if let Status::Offline(e) = &self.status {
            return e.clone();
        }
        let n = self.view.len();
        let videos = self.view.iter().filter(|&&i| self.lib.items[i].is_video()).count();
        let mut s = if videos > 0 && videos < n {
            format!("{} photos, {} videos", group(n - videos), group(videos))
        } else if videos == n && n > 0 {
            format!("{} videos", group(n))
        } else {
            group_photos(n)
        };
        if !self.sel.is_empty() {
            s = format!("{} selected of {s}", group(self.sel.len()));
        }
        if std::env::var_os("LUMEN_PHOTOS_TRACE").is_some() {
            let (imgs, mb) = self.thumbs.stats();
            s = format!("{s} · {imgs} thumbs, {mb} MB");
        }
        s
    }
}

fn badge_row(bottom: bool) -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .when(bottom, |d| d.bottom_0())
        .when(!bottom, |d| d.bottom_0())
        .h(px(26.))
        .px(px(7.))
        .flex()
        .items_center()
        .gap(px(4.))
        .bg(gpui::linear_gradient(0., gpui::linear_color_stop(rgba(0x00000070), 0.), gpui::linear_color_stop(rgba(0x00000000), 1.)))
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

fn group_photos(n: usize) -> String {
    format!("{} {}", group(n), if n == 1 { "photo" } else { "photos" })
}

impl Render for Photos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_meta_fields(cx);
        self.refresh_view();
        self.thumbs.begin_frame();
        let content = match (&self.status, self.lib.items.is_empty()) {
            (Status::Starting, true) => placeholder("Starting the library…"),
            (Status::Loading(n), true) => placeholder(format!("Loading the library… {}", group(*n))),
            (Status::Offline(e), true) => placeholder(format!("Photos can't reach the library. {e}")),
            _ if self.view.is_empty() && self.find.searching() => placeholder("No Results"),
            _ if self.view.is_empty() => placeholder(match self.scope {
                Scope::Favorites => "No Favourites",
                Scope::Deleted => "No Recently Deleted Items",
                Scope::Hidden => "No Hidden Items",
                _ => "No Photos",
            }),
            _ => self.grid(window, cx),
        };
        let viewer = self.viewer_el(window, cx);
        let toast = self.toast_el(cx);
        let sheet = self.sheet_el(window, cx);
        if let Some(f) = self.org.focus_next.take() {
            window.focus(&f, cx);
        }
        self.thumbs.end_frame();
        for old in self.thumbs.evict() {
            cx.drop_image(old, Some(window));
        }
        chrome::window_root()
            .drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
            .on_drop(cx.listener(|this, p: &gpui::ExternalPaths, _, cx| this.on_files_dropped(p, cx)))
            .key_context(if self.org.sheet.is_some() || self.typing(window, cx) { "PhotosSheet" } else { "Photos" })
            .track_focus(&self.focus)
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
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_years))
            .on_action(cx.listener(Self::on_months))
            .on_action(cx.listener(Self::on_all))
            .on_action(cx.listener(Self::on_toggle_arrange))
            .on_action(cx.listener(Self::on_favorite))
            .on_action(cx.listener(Self::on_hide))
            .on_action(cx.listener(Self::on_reject))
            .on_action(cx.listener(Self::Rate0))
            .on_action(cx.listener(Self::Rate1))
            .on_action(cx.listener(Self::Rate2))
            .on_action(cx.listener(Self::Rate3))
            .on_action(cx.listener(Self::Rate4))
            .on_action(cx.listener(Self::Rate5))
            .on_action(cx.listener(Self::on_trash))
            .on_action(cx.listener(Self::on_restore))
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_close))
            .on_action(cx.listener(Self::on_trash_force))
            .on_action(cx.listener(Self::on_new_album))
            .on_action(cx.listener(Self::on_add_to_album))
            .on_action(cx.listener(Self::on_remove_from_album))
            .on_action(cx.listener(Self::on_rename_album))
            .on_action(cx.listener(Self::on_delete_album))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_show_in_files))
            .on_action(cx.listener(Self::on_sheet_confirm))
            .on_action(cx.listener(Self::on_sheet_cancel))
            .on_action(cx.listener(Self::on_rotate_left))
            .on_action(cx.listener(Self::on_rotate_right))
            .on_action(cx.listener(Self::on_copy_adjustments))
            .on_action(cx.listener(Self::on_paste_adjustments))
            .on_action(cx.listener(Self::on_cull))
            .on_action(cx.listener(Self::on_toggle_strip))
            .on_action(cx.listener(Self::on_toggle_unrated))
            .on_action(cx.listener(Self::on_export_photos))
            .on_action(cx.listener(Self::on_copy_photos))
            .on_action(cx.listener(Self::on_set_wallpaper))
            .on_action(cx.listener(Self::on_open_default))
            .on_action(cx.listener(Self::on_publish_album))
            .on_action(cx.listener(Self::on_copy_gallery_link))
            .on_action(cx.listener(Self::on_open_gallery))
            .on_action(cx.listener(Self::on_sync_gallery))
            .on_action(cx.listener(Self::on_gallery_qr))
            .on_action(cx.listener(Self::on_unpublish))
            .on_action(cx.listener(Self::on_search))
            .on_action(cx.listener(Self::on_keywords))
            .on_action(cx.listener(Self::on_toggle_zoom))
            .on_action(cx.listener(Self::on_toggle_info))
            .on_action(cx.listener(Self::on_edit))
            .child(self.sidebar(window, cx))
            .child(
                chrome::main_column()
                    .child(
                        // The grid runs under the toolbar (Tahoe's scroll edge).
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(content)
                            .child(chrome::scroll_edge().child(self.toolbar(window, cx)).child(chrome::scroll_edge_fade()))
                            .children(viewer)
                            .children(toast),
                    )
                    .child(chrome::status_bar().child(div().flex_1().truncate().child(self.status_line()))),
            )
            .relative()
            .children(sheet)
    }
}
