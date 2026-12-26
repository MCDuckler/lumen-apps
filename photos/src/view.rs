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
    controls::symbol,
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
    fn grid(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The grid fills the main column; its size comes from the window (exact bounds are
        // measured below for pointer maths).
        let vs = window.viewport_size();
        let side = if self.sidebar_shown() { SIDEBAR_W + INSET } else { 0. };
        let (vw, vh) = (f32::from(vs.width) - INSET * 2. - side, f32::from(vs.height));
        let vp = self.viewport.get();
        if vp.w < 1.0 {
            self.viewport.set(Rect { x: INSET + side, y: 0., w: vw, h: vh });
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
        self.sweep_autoscroll(window);
        if self.anim_t0.is_some() || level_fade < 1.0 {
            window.request_animation_frame();
        }
        let active = window.is_window_active();
        let today = chrono::Local::now().date_naive();

        let mut drawn = std::collections::HashMap::new();
        let mut children: Vec<AnyElement> = Vec::new();
        self.tiles_waiting = false;
        let rows = self.layout.visible(top - OVERSCAN, top + vh + OVERSCAN);
        for ri in rows {
            let row = self.layout.rows[ri].clone();
            match row.kind {
                RowKind::Header(si) => {
                    children.push(self.header_row(si, today, cx).id(("hdr", si)).left(px(0.)).top(px(row.y)).h(px(row.h)).into_any_element());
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
        self.drawn_at = top;
        if self.tiles_waiting || self.thumbs.pending_visible() {
            // the tiles' loading badges spin (and appear once their 400 ms pass), at a
            // gentle frame rate: a thumbnail rebuild can last hours
            self.tick_soon(cx);
        }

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
                        if std::mem::take(&mut this.sweep_ended) {
                            return;
                        }
                        if !this.sel.is_empty() {
                            this.sel.clear();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            // room below the last row for the selection bar
                            .h(px(self.layout.height + if self.sel.is_empty() || viewing { 0.0 } else { 64.0 }))
                            .opacity(level_fade)
                            .children(children)
                            .children(self.band_el()),
                    ),
            )
            .child(measure)
            .when(!viewing, |d| d.child(self.sweep_handlers(cx)))
            .when(!viewing, |d| d.children(self.rail_el(vh, cx)))
            .children(self.selection_bar(cx))
            .when(!viewing && self.org.sheet.is_none(), |d| d.child(zoomer).child(lumen_ui::scroll::smooth(self.scroll.clone(), "photos-grid")))
            .into_any_element()
    }

    /// A section's title, facts and Select, as wide as the photos.
    fn header_row(&self, si: usize, today: chrono::NaiveDate, cx: &mut Context<Self>) -> gpui::Div {
        let s = &self.layout.sections[si];
        let months = self.tile < crate::MONTH_SECTIONS_BELOW;
        let sorted = crate::browse::section_title(&s.key);
        let title = if let Some(t) = sorted.clone() {
            t
        } else if s.key.starts_with("imp:") {
            self.import_title(&s.key)
        } else if s.key.starts_with("dup:") {
            format!("{} copies", s.len)
        } else if months {
            library::month_title(&s.key)
        } else {
            library::day_title(&s.key, today)
        };
        let place = if sorted.is_some() || s.key.starts_with("imp:") || s.key.starts_with("dup:") { None } else { self.section_place(s.start, s.len) };
        let facts = match place {
            Some(p) => format!("{} · {}", p, group_photos(self.frames_in(s.start..s.start + s.len))),
            None => group_photos(self.frames_in(s.start..s.start + s.len)),
        };
        let check = (self.level == Level::All && sorted.is_none()).then(|| self.section_check(si, cx));
        div()
            .group("hdr")
            .absolute()
            .left_0()
            .right(px(if self.rail.is_some() { crate::rail::RAIL_W } else { 0. }))
            .px(px(16.))
            .flex()
            .items_end()
            .gap(px(8.))
            .pb(px(8.))
            .child(div().flex_none().text_size(px(if months { 15. } else { 17. })).font_weight(gpui::FontWeight::BOLD).child(title))
            .child(div().min_w_0().truncate().text_size(px(12.)).text_color(rgb(pal().text_dim)).pb(px(1.)).child(facts))
            .child(div().flex_1())
            .children(check)
    }

    /// The section under the toolbar (its header scrolled away), and the next one with how
    /// far its header still is from the top, when it is pushing the first one out.
    fn pinned(&self) -> Option<(usize, Option<(usize, f32)>)> {
        if self.level != Level::All || self.viewer.is_some() || self.compare.is_some() || self.in_albums() || self.board_active() || self.view.is_empty() {
            return None;
        }
        // a header resting at the very top counts as pinned (rounding)
        let top = self.scroll_y() + self.edge_h() + 0.5;
        let header = |r: &crate::layout::Row| if let RowKind::Header(si) = r.kind { Some((si, r.y - top)) } else { None };
        let rows = &self.layout.rows;
        let i = rows.partition_point(|r| r.y <= top);
        let (si, _) = rows[..i].iter().rev().find_map(header)?;
        let next = rows[i..].iter().take_while(|r| r.y < top + crate::HEADER_H).find_map(header);
        Some((si, next))
    }

    /// Height of the pinned date (0: the grid shows its own).
    pub fn pinned_h(&self) -> f32 {
        if self.pinned().is_some() { crate::HEADER_H } else { 0.0 }
    }

    fn pinned_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (si, next) = self.pinned()?;
        let today = chrono::Local::now().date_naive();
        let row = |t: &Self, si: usize, y: f32, cx: &mut Context<Self>| t.header_row(si, today, cx).id(("pin", si)).top(px(y)).h(px(crate::HEADER_H));
        let now = row(self, si, next.map_or(0.0, |(_, y)| y - crate::HEADER_H), cx);
        let next = next.map(|(si, y)| row(self, si, y, cx));
        Some(div().id("pinned").relative().h(px(crate::HEADER_H)).overflow_hidden().occlude().child(now).children(next).into_any_element())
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
        let waiting = self.thumbs.waiting(&it);
        if waiting {
            self.tiles_waiting = true;
        }
        let selected = self.sel.contains(&it.id);
        let cursor = self.cursor == Some(pos);
        let small = r.w < 70.0;
        let show_ratings = self.show_ratings || self.viewer.as_ref().is_some_and(|v| v.cull);
        let stack = if small { None } else { self.stack_badge(&it.id, cx) };
        // print frame: paper mat around the photo, inside the tile
        let framed = self.frame != crate::frames::Frame::Off && r.w >= 48.0;
        let (photo, behind, above) = if framed {
            let mat = self.frame.tile_mat(r.w, r.h);
            let ir = Rect { x: mat, y: mat, w: r.w - 2.0 * mat, h: r.h - 2.0 * mat };
            let (b, a) = crate::frames::layers(self.frame, &mut self.frames, &it.id, it.film.as_deref(), ir, mat, scale);
            let p = div().absolute().left(px(ir.x)).top(px(ir.y)).w(px(ir.w)).h(px(ir.h)).overflow_hidden().children(thumb.map(|t| img(t).size_full().object_fit(ObjectFit::Cover)));
            (p.into_any_element(), b, a)
        } else {
            (div().size_full().children(thumb.map(|t| img(t).size_full().object_fit(ObjectFit::Cover))).into_any_element(), Vec::new(), Vec::new())
        };
        Some(
            div()
                .id(("t", pos))
                .group("tile")
                .absolute()
                .left(px(r.x))
                .top(px(r.y + top))
                .w(px(r.w))
                .h(px(r.h))
                .opacity(fade)
                .overflow_hidden()
                .bg(rgba(pal().placeholder))
                .children(behind)
                .child(photo)
                .children(above)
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
                        let stars = div()
                            .absolute()
                            .top(px(5.))
                            .right(px(6.))
                            .px(px(5.))
                            .rounded_full()
                            .bg(rgba(0x00000066))
                            .text_size(px(10.))
                            .text_color(rgb(0xffffff))
                            .child("★".repeat(it.rating as usize));
                        d.child(if show_ratings { stars } else { stars.opacity(0.).group_hover("tile", |s| s.opacity(1.)) })
                    })
                })
                .when(selected, |d| {
                    let c = if active { pal().accent } else { pal().sel_inactive };
                    // big tiles show the check circle top left (tile_check); small ones a badge
                    d.child(div().absolute().inset_0().border(px(3.)).border_color(rgb(c))).when(small, |d| {
                        d.child(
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
                })
                .when(cursor && !selected, |d| d.child(div().absolute().inset_0().border_1().border_color(rgba(pal().accent_ring))))
                .children(stack)
                .when(!small, |d| d.child(self.tile_check(pos, selected, cx)))
                .when(waiting && r.w >= 40.0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(5.))
                            .left(px(5.))
                            .size(px(20.))
                            .rounded_full()
                            .bg(rgba(0x00000080))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(lumen_ui::controls::spinner_frame(12., 0xffffff)),
                    )
                })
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
                        .bottom_0()
                        .h(px((r.h * 0.45).clamp(70., 140.)))
                        .rounded_b(px(14.))
                        .bg(gpui::linear_gradient(0., gpui::linear_color_stop(rgba(0x000000a8), 0.), gpui::linear_color_stop(rgba(0x00000000), 1.))),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(16.))
                        .bottom(px(12.))
                        .flex()
                        .flex_col()
                        .text_color(rgb(0xffffff))
                        .child(div().text_size(px(if years { 28. } else { 19. })).font_weight(gpui::FontWeight::BOLD).child(title))
                        .child(div().text_size(px(12.)).opacity(0.9).child(group_photos(card.count))),
                )
                .on_click(cx.listener(move |this, ev, _, cx| {
                    cx.stop_propagation();
                    this.click(ci, ev, cx);
                }))
                .into_any_element(),
        )
    }

}

impl Photos {
    /// Where a section's photos come from: the most common folder name among them, without
    /// a leading import date ("2027-12-06 EllenTattoo" → "EllenTattoo"). None for a mix
    /// without a majority or for date-only folders.
    fn section_place(&self, start: usize, len: usize) -> Option<String> {
        let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let n = len.min(200);
        for pos in start..start + n {
            let Some(path) = self.item_at(pos).and_then(|i| i.path.as_deref()) else { continue };
            let Some(dir) = std::path::Path::new(path).parent().and_then(|d| d.file_name()).and_then(|d| d.to_str()) else { continue };
            *seen.entry(dir).or_default() += 1;
        }
        let (dir, c) = seen.into_iter().max_by_key(|(_, c)| *c)?;
        if c * 2 < n {
            return None;
        }
        let name = strip_date(dir);
        // "4", "001": numbered card folders say nothing.
        name.chars().any(|c| c.is_alphabetic()).then(|| name.to_string())
    }
}

/// "2027-12-06 EllenTattoo" → "EllenTattoo"; "2026-08-29" → ""; "Screenshots" stays.
fn strip_date(dir: &str) -> &str {
    let b = dir.as_bytes();
    let dated = b.len() >= 10 && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if dated {
        dir[10..].trim_start_matches([' ', '_', '-'])
    } else {
        dir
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

pub use crate::sidebar::group;

/// A centred icon, title and hint for a view with nothing in it.
pub(crate) fn empty_state(icon: &str, title: &str, hint: &str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .pt(px(TOOLBAR_H))
        .child(symbol(icon, 44., pal().text_dim))
        .child(div().mt(px(6.)).text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string()))
        .when(!hint.is_empty(), |d| d.child(div().max_w(px(360.)).text_center().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(hint.to_string())))
        .into_any_element()
}

impl Photos {
    /// First run: the folder with the photos.
    fn welcome_el(&self, folder: &std::path::Path, error: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let shown = match dirs::home_dir().and_then(|h| folder.strip_prefix(h).ok().map(|p| p.display().to_string())) {
            Some(p) if p.is_empty() => "Home".to_string(),
            Some(p) => p,
            None => folder.display().to_string(),
        };
        let line = |t: &str| div().max_w(px(400.)).text_center().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(t.to_string());
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(symbol("emblem-photos", 52., pal().text_dim))
            .child(div().mt(px(6.)).text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Welcome to Photoshopper3000"))
            .child(line("Where are your photos? The folder and everything in it is shown here. Your files stay where they are, and edits never change them."))
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(symbol("folder", 16., pal().text_dim))
                    .child(div().max_w(px(280.)).truncate().text_size(px(14.)).child(shown))
                    .child(lumen_ui::controls::button("welcome-folder", None, "Change…").on_click(cx.listener(|t, _, _, cx| t.pick_library(cx)))),
            )
            .child(div().mt(px(14.)).child(lumen_ui::controls::button_prominent("welcome-go", None, "Use This Folder").on_click(cx.listener(|t, _, _, cx| t.accept_library(cx)))))
            .when_some(error, |d, e| d.child(div().mt(px(6.)).child(line(e))))
            .into_any_element()
    }

    /// What an empty view says: still loading, nothing found (with what to try), or empty.
    fn empty_view(&self) -> AnyElement {
        let loading = match self.scope {
            Scope::Duplicates => self.org.dups.is_none(),
            Scope::Imported => self.org.imports.is_none(),
            Scope::Album(a) => !self.org.members.contains_key(&a),
            _ => false,
        };
        if loading {
            return empty_state(self.scope.symbol(), &format!("Loading {}…", self.place_name()), "");
        }
        if self.find.searching() {
            return empty_state("edit-find", "No Results", "Try a year (2025), a month (august), a camera (a7 iii), a rating (★4), “fav”, “video”, a keyword or a file name.");
        }
        let source_hint = match self.source {
            Source::All => "",
            Source::Camera => "Showing the camera library only (View › Both Libraries shows everything).",
            Source::Pictures => "Showing the Pictures folders only (View › Both Libraries shows everything).",
        };
        let (icon, title, hint) = match self.scope {
            Scope::Favorites => ("emblem-favorite", "No Favourites", "Press . on a photo to make it a favourite."),
            Scope::ToSort => ("view-list", "All Sorted", "Every photo has a rating or was rejected."),
            Scope::Deleted => ("user-trash", "No Recently Deleted Items", "Deleted photos stay here for 30 days, then go to the system trash."),
            Scope::Hidden => ("view-conceal", "No Hidden Items", "Hide a photo with Ctrl+L: it leaves the library but stays in its albums."),
            Scope::Rejected => ("window-close", "No Rejected Photos", "Press X while culling to reject a photo."),
            Scope::Duplicates => ("edit-copy", "No Duplicates", "No two photos in the library have the same content."),
            Scope::Videos => ("camera-video", "No Videos", source_hint),
            Scope::Screenshots => ("screenshot-recorded", "No Screenshots", source_hint),
            Scope::Album(_) => ("folder-pictures", "This Album Is Empty", "Drag photos onto the album in the sidebar, or use Add to Album (Ctrl+Shift+A)."),
            _ => ("emblem-photos", "No Photos", source_hint),
        };
        empty_state(icon, title, hint)
    }

    /// An error or question under the toolbar, until dismissed or replaced.
    fn notice_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.notice.clone()?;
        Some(
            div()
                .mx(px(10.))
                .mb(px(6.))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(rgba((pal().danger << 8) | 0x26))
                .text_size(px(12.))
                .child(symbol("dialog-warning", 14., pal().danger))
                .child(div().flex_1().min_w_0().child(text.clone()))
                .when(self.notice_retry.as_ref().is_some_and(|(t, _)| *t == text), |d| {
                    d.child(
                        div()
                            .id("notice-retry")
                            .px(px(8.))
                            .h(px(20.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .hover(|s| s.bg(rgba(pal().hover)))
                            .child("Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.retry_notice(cx))),
                    )
                })
                .child(
                    div()
                        .id("notice-close")
                        .cursor_pointer()
                        .child(symbol("window-close", 12., pal().text_dim))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            this.confirm_trash = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

fn group_photos(n: usize) -> String {
    format!("{} {}", group(n), if n == 1 { "photo" } else { "photos" })
}

impl Render for Photos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::perf::begin_frame();
        self.sync_meta_fields(cx);
        {
            let _s = crate::perf::span("view");
            self.refresh_view();
        }
        self.run_dev_script(window, cx);
        self.watch_keys(cx);
        self.thumbs.begin_frame();
        self.frames.begin_frame();
        let content = match (&self.status, self.lib.items.is_empty()) {
            _ if self.board_active() => {
                let _s = crate::perf::span("board");
                self.board_el(window, cx)
            }
            (Status::Welcome(folder, error), _) => self.welcome_el(folder, error.as_deref(), cx),
            (Status::Starting, true) => empty_state("emblem-photos", "Starting the library…", ""),
            (Status::Loading(n), true) => empty_state("emblem-photos", "Loading the library…", &group_photos(*n)),
            (Status::Offline(e), true) => empty_state("network-offline", "Photos can't reach the library", e),
            _ if self.in_albums() => self.albums_el(window, cx),
            _ if self.view.is_empty() => self.empty_view(),
            _ => {
                let _s = crate::perf::span("grid");
                self.grid(window, cx)
            }
        };
        let viewer = {
            let _s = crate::perf::span("viewer");
            self.viewer_el(window, cx)
        };
        // built before end_frame: its album covers ask for thumbnails too
        let sidebar = {
            let _s = crate::perf::span("sidebar");
            self.sidebar_shown().then(|| self.sidebar(window, cx).into_any_element())
        };
        let toast = self.toast_el(cx);
        let popover = self.activity_popover(window, cx);
        let compare = {
            let _s = crate::perf::span("compare");
            self.compare_el(window, cx)
        };
        let sheet = {
            let _s = crate::perf::span("sheets");
            self.picker_covers(window.scale_factor(), cx);
            self.goto_covers(window.scale_factor(), cx);
            self.card_pictures(window, cx);
            self.sheet_el(window, cx)
        };
        if let Some(f) = self.org.focus_next.take() {
            window.focus(&f, cx);
        }
        if let Some(text) = self.org.search_next.take() {
            cx.defer_in(window, move |t, window, cx| t.search_for(&text, window, cx));
        }
        if let Some(a) = self.org.run_next.take() {
            cx.defer_in(window, |_, window, cx| window.dispatch_action(a, cx));
        }
        self.thumbs.end_frame();
        for old in self.thumbs.evict() {
            cx.drop_image(old, Some(window));
        }
        for old in self.frames.evict() {
            cx.drop_image(old, Some(window));
        }
        if self.frames.pending() {
            window.request_animation_frame();
        }
        crate::perf::end_frame();
        chrome::window_root(window)
            .drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(rgba(pal().accent_drop)))
            .on_drop(cx.listener(|this, p: &gpui::ExternalPaths, _, cx| this.on_files_dropped(p, cx)))
            .key_context(if self.org.sheet.is_some() || self.typing(window, cx) {
                "PhotosSheet"
            } else if self.board_active() && self.viewer.is_none() && self.compare.is_none() {
                "Photos board"
            } else {
                "Photos"
            })
            .on_action(cx.listener(Self::on_board_cmd))
            .on_action(cx.listener(Self::on_open_board))
            .on_action(cx.listener(Self::on_board_row))
            .on_action(cx.listener(Self::on_add_to_board))
            .on_action(cx.listener(Self::on_put_in_album))
            .on_action(cx.listener(Self::on_toggle_board))
            .on_action(cx.listener(Self::on_new_board))
            .on_action(cx.listener(Self::on_show_albums))
            .on_action(cx.listener(Self::on_go_to))
            .on_action(cx.listener(Self::on_albums_by_name))
            .on_action(cx.listener(Self::on_albums_by_recent))
            .on_action(cx.listener(Self::on_albums_by_size))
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
            // Loupe: hold Space in the grid to look, release to go back (a tap still opens).
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| {
                if ev.keystroke.key != "space" {
                    return;
                }
                this.space_down = None;
                if let Some(t) = this.space_peek.take() {
                    if t.elapsed() > std::time::Duration::from_millis(350) && this.viewer_open() && !this.editing() {
                        this.close_viewer(cx);
                    }
                }
            }))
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
            .on_action(cx.listener(|t: &mut Photos, _: &crate::OpenSettings, _, cx| t.open_settings(cx)))
            .on_action(cx.listener(|t: &mut Photos, _: &crate::ImportCard, _, cx| t.open_first_card(cx)))
            .on_action(cx.listener(|t: &mut Photos, a: &crate::bring_in::OpenCard, _, cx| t.open_card(a.0.clone(), a.1.clone(), cx)))
            .on_action(cx.listener(|t: &mut Photos, a: &crate::bring_in::MountCard, _, cx| t.mount_card(a.0.clone(), a.1.clone(), cx)))
            .on_action(cx.listener(|t: &mut Photos, a: &crate::bring_in::PickImport, _, cx| t.pick_import(a.0, cx)))
            .on_action(cx.listener(Self::on_card_do))
            .on_action(cx.listener(Self::on_album_do))
            .on_action(cx.listener(|t: &mut Photos, _: &crate::DenoisePhotos, _, cx| t.open_denoise(cx)))
            .on_action(cx.listener(|t: &mut Photos, _: &crate::MakeSlideshow, _, cx| t.open_slideshow(cx)))
            .on_action(cx.listener(|t: &mut Photos, _: &crate::GalleryOptions, _, cx| t.open_gallery_options(cx)))
            .on_action(cx.listener(Self::on_export_photos))
            .on_action(cx.listener(Self::on_copy_photos))
            .on_action(cx.listener(Self::on_set_wallpaper))
            .on_action(cx.listener(Self::on_open_default))
            .on_action(cx.listener(Self::on_publish_album))
            .on_action(cx.listener(Self::on_copy_gallery_link))
            .on_action(cx.listener(Self::on_airdrop_gallery_link))
            .on_action(cx.listener(Self::on_open_gallery))
            .on_action(cx.listener(Self::on_sync_gallery))
            .on_action(cx.listener(Self::on_gallery_qr))
            .on_action(cx.listener(Self::on_unpublish))
            .on_action(cx.listener(Self::on_search))
            .on_action(cx.listener(Self::on_keywords))
            .on_action(cx.listener(Self::on_toggle_zoom))
            .on_action(cx.listener(Self::on_toggle_info))
            .on_action(cx.listener(Self::on_edit))
            .on_action(cx.listener(Self::on_compare_edit))
            .on_action(cx.listener(Self::on_split_edit))
            .on_action(cx.listener(Self::on_crop_mode))
            .on_action(cx.listener(Self::on_looks_mode))
            .on_action(cx.listener(Self::on_convert_luts))
            .on_action(cx.listener(Self::on_undo_film_conversion))
            .on_action(cx.listener(Self::on_set_sort))
            .on_action(cx.listener(Self::on_toggle_stacks))
            .on_action(cx.listener(Self::on_cycle_frame))
            .on_action(cx.listener(Self::on_show_activity))
            .on_action(cx.listener(Self::on_compare_photos))
            .on_action(cx.listener(Self::on_show_similar))
            .on_action(cx.listener(Self::on_batch_film))
            .on_action(cx.listener(Self::on_invert_selection))
            .on_action(cx.listener(Self::on_select_edited))
            .on_action(cx.listener(Self::on_select_unrated))
            .on_action(cx.listener(Self::on_select_favourites))
            .on_action(cx.listener(Self::on_select_to_start))
            .on_action(cx.listener(Self::on_select_to_end))
            .on_action(cx.listener(Self::on_go_start))
            .on_action(cx.listener(Self::on_go_end))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_select_page_up))
            .on_action(cx.listener(Self::on_select_page_down))
            .on_action(cx.listener(Self::on_select_rejected))
            .on_action(cx.listener(Self::on_keep_only))
            .on_action(cx.listener(Self::on_set_filter))
            .on_action(cx.listener(Self::on_adjust_dates))
            .on_action(cx.listener(Self::on_preset_apply))
            .on_action(cx.listener(Self::on_preset_update))
            .on_action(cx.listener(Self::on_preset_apply_linked))
            .on_action(cx.listener(Self::on_preset_rename))
            .on_action(cx.listener(Self::on_preset_delete))
            .on_action(cx.listener(Self::on_toggle_ratings))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_show_shortcuts))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(Self::on_arrange_square))
            .on_action(cx.listener(Self::on_arrange_justified))
            .on_action(cx.listener(Self::on_source_all))
            .on_action(cx.listener(Self::on_source_camera))
            .on_action(cx.listener(Self::on_source_pictures))
            .children(sidebar)
            .child(
                chrome::main_column()
                    .child(
                        // The grid runs under the toolbar (Tahoe's scroll edge).
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(content)
                            .child(
                                chrome::scroll_edge()
                                    .child(self.toolbar(window, cx))
                                    .children(self.chips_el(cx))
                                    .children(self.pinned_el(cx))
                                    .children(self.notice_el(cx))
                                    .child(chrome::scroll_edge_fade()),
                            )
                            .children(viewer)
                            .children(compare)
                            .children(popover)
                            .children(toast),
                    ),
            )
            .relative()
            .children(sheet)
    }
}
