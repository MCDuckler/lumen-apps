//! Selecting many photos in the grid: a rubber band from empty space, painting a run of
//! photos from a tile's check circle, a whole day from its header, and the floating bar of
//! actions for the selection.

use crate::{AddToAlbum, Deselect, ExportPhotos, Favorite, Trash};
use crate::layout::Rect;
use crate::{Level, Photos};
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Window};
use lumen_ui::controls::{capsule, capsule_button, symbol, tip};
use lumen_ui::theme::pal;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Replace,
    Add,
    Remove,
}

#[derive(Clone, Debug)]
pub enum Kind {
    /// From a content point.
    Band { start: (f32, f32), mode: Mode },
    /// From a tile's check circle: everything between it and the tile under the pointer.
    Paint { from: usize, adding: bool },
}

#[derive(Clone, Debug)]
pub struct Sweep {
    pub kind: Kind,
    base: HashSet<String>,
    /// Pointer in window coords, and in content coords.
    pointer: (f32, f32),
    pub cur: (f32, f32),
    pub moved: bool,
}

/// Pointer travel before a press on empty space becomes a band (else it is a click).
const SLOP: f32 = 4.0;
/// Auto-scroll band at the viewport's top and bottom edge.
const EDGE: f32 = 48.0;

impl Photos {
    /// Window → content coords for the grid.
    fn content_pt(&self, x: f32, y: f32) -> (f32, f32) {
        let vp = self.viewport.get();
        (x - vp.x, y - vp.y + self.scroll_y())
    }

    fn sweeping_allowed(&self) -> bool {
        self.viewer.is_none() && self.compare.is_none() && self.level == Level::All && self.org.sheet.is_none()
    }

    /// Starts painting from tile `pos`'s check circle.
    pub fn start_paint(&mut self, pos: usize, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(id) = self.item_at(pos).map(|i| i.id.clone()) else { return };
        let adding = !self.sel.contains(&id);
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.sweep = Some(Sweep { kind: Kind::Paint { from: pos, adding }, base: self.sel.clone(), pointer: (x, y), cur: self.content_pt(x, y), moved: true });
        self.anchor = Some(pos);
        self.cursor = Some(pos);
        self.apply_sweep();
        cx.notify();
    }

    /// The selection the sweep makes now.
    fn apply_sweep(&mut self) {
        let Some(s) = self.sweep.clone() else { return };
        let ids: Vec<String> = match &s.kind {
            Kind::Band { start, .. } => {
                let r = Rect { x: start.0.min(s.cur.0), y: start.1.min(s.cur.1), w: (start.0 - s.cur.0).abs(), h: (start.1 - s.cur.1).abs() };
                self.layout.in_rect(r).into_iter().filter_map(|p| self.item_at(p).map(|i| i.id.clone())).collect()
            }
            Kind::Paint { from, .. } => {
                let to = self.layout.hit(s.cur.0, s.cur.1).or_else(|| self.layout.nearest(s.cur.0, s.cur.1)).unwrap_or(*from);
                let (a, b) = ((*from).min(to), (*from).max(to));
                (a..=b).filter_map(|p| self.item_at(p).map(|i| i.id.clone())).collect()
            }
        };
        let mode = match s.kind {
            Kind::Band { mode, .. } => mode,
            Kind::Paint { adding: true, .. } => Mode::Add,
            Kind::Paint { adding: false, .. } => Mode::Remove,
        };
        self.sel = match mode {
            Mode::Replace => ids.into_iter().collect(),
            Mode::Add => s.base.iter().cloned().chain(ids).collect(),
            Mode::Remove => {
                let drop: HashSet<String> = ids.into_iter().collect();
                s.base.iter().filter(|i| !drop.contains(*i)).cloned().collect()
            }
        };
    }

    /// Scrolls while the pointer sits near the top or bottom edge during a sweep.
    pub fn sweep_autoscroll(&mut self, window: &mut Window) {
        let Some(s) = self.sweep.as_ref().filter(|s| s.moved) else { return };
        let vp = self.viewport.get();
        let top = vp.y + lumen_ui::theme::TOOLBAR_H;
        let y = s.pointer.1;
        let v = if y < top + EDGE {
            -((top + EDGE - y) / EDGE).min(2.0)
        } else if y > vp.y + vp.h - EDGE {
            ((y - (vp.y + vp.h - EDGE)) / EDGE).min(2.0)
        } else {
            0.0
        };
        if v == 0.0 {
            return;
        }
        let max = (self.layout.height - vp.h).max(0.0);
        let cur = self.scroll_y();
        let next = (cur + v * 18.0).clamp(0.0, max);
        if (next - cur).abs() > 0.1 {
            self.scroll.set_offset(gpui::point(px(0.0), px(-next)));
            let (px_, py_) = s.pointer;
            let c = self.content_pt(px_, py_);
            if let Some(s) = self.sweep.as_mut() {
                s.cur = c;
            }
            self.apply_sweep();
        }
        window.request_animation_frame();
    }

    /// The grid's pointer handling for sweeps (a canvas paints it, so it sees every event).
    pub fn sweep_handlers(&self, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        gpui::canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !bounds.contains(&ev.position) {
                        return;
                    }
                    e.update(cx, |t, cx| {
                        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                        let vp = t.viewport.get();
                        if !t.sweeping_allowed() || y < vp.y + lumen_ui::theme::TOOLBAR_H + t.chips_h() || t.sweep.is_some() {
                            return;
                        }
                        let c = t.content_pt(x, y);
                        if t.layout.hit(c.0, c.1).is_some() {
                            return; // a tile: its own click / drag
                        }
                        let m = ev.modifiers;
                        let mode = if m.control && m.shift {
                            Mode::Remove
                        } else if m.control || m.shift {
                            Mode::Add
                        } else {
                            Mode::Replace
                        };
                        t.sweep = Some(Sweep { kind: Kind::Band { start: c, mode }, base: t.sel.clone(), pointer: (x, y), cur: c, moved: false });
                        cx.notify();
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |t, cx| {
                        let Some(s) = t.sweep.as_ref() else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            t.end_sweep(cx);
                            return;
                        }
                        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
                        let far = (x - s.pointer.0).hypot(y - s.pointer.1) > SLOP;
                        let c = t.content_pt(x, y);
                        if let Some(s) = t.sweep.as_mut() {
                            // until the pointer leaves the slop it is still a click
                            if !s.moved && !far {
                                return;
                            }
                            s.moved = true;
                            s.pointer = (x, y);
                            s.cur = c;
                        }
                        t.apply_sweep();
                        cx.notify();
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                        return;
                    }
                    e.update(cx, |t, cx| {
                        if t.sweep.is_some() {
                            t.end_sweep(cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    fn end_sweep(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.sweep.take() else { return };
        // a band that moved swallows the click that follows (which would clear the selection)
        self.sweep_ended = s.moved;
        if let Kind::Band { .. } = s.kind {
            if !s.moved && s.kind_mode() == Some(Mode::Replace) {
                self.sel.clear();
            }
        }
        cx.notify();
    }

    /// The band's rectangle (content coords), drawn over the tiles.
    pub fn band_el(&self) -> Option<AnyElement> {
        let s = self.sweep.as_ref().filter(|s| s.moved)?;
        let Kind::Band { start, .. } = s.kind else { return None };
        let r = Rect { x: start.0.min(s.cur.0), y: start.1.min(s.cur.1), w: (start.0 - s.cur.0).abs(), h: (start.1 - s.cur.1).abs() };
        Some(
            div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded(px(3.))
                .bg(rgba((pal().accent << 8) | 0x1c))
                .border_1()
                .border_color(rgba((pal().accent << 8) | 0xcc))
                .into_any_element(),
        )
    }

    /// The check circle on a tile (shown on hover, or always while something is selected).
    pub fn tile_check(&self, pos: usize, selected: bool, cx: &mut Context<Self>) -> AnyElement {
        let any = !self.sel.is_empty();
        let c = div()
            .id(("chk", pos))
            .absolute()
            .top(px(6.))
            .left(px(6.))
            .size(px(22.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(selected, |d| d.bg(rgb(pal().accent)).border_1().border_color(rgb(0xffffff)).child(symbol("object-select", 12., 0xffffff)))
            .when(!selected, |d| d.bg(rgba(0x00000040)).border(px(1.5)).border_color(rgba(0xffffffe0)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_paint(pos, ev, cx);
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
            .tooltip(tip("Select (drag to select a run)"));
        if any || selected {
            c.into_any_element()
        } else {
            c.opacity(0.).group_hover("tile", |s| s.opacity(1.)).into_any_element()
        }
    }

    /// "Select" at the right end of a section header: selects (or deselects) the whole day.
    pub fn section_check(&self, si: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = self.layout.sections.get(si) else { return div().into_any_element() };
        let ids: Vec<String> = (s.start..s.start + s.len).filter_map(|p| self.item_at(p).map(|i| i.id.clone())).collect();
        let n = ids.iter().filter(|i| self.sel.contains(*i)).count();
        let all = n == ids.len() && n > 0;
        let some = n > 0;
        let circle = div()
            .size(px(16.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(all, |d| d.bg(rgb(pal().accent)).child(symbol("object-select", 10., 0xffffff)))
            .when(!all && some, |d| d.border(px(1.5)).border_color(rgb(pal().accent)).child(div().size(px(7.)).rounded_full().bg(rgb(pal().accent))))
            .when(!some, |d| d.border(px(1.5)).border_color(rgb(pal().text_dim)));
        div()
            .id(("hchk", si))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .h(px(24.))
            .mb(px(-3.))
            .rounded_full()
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(rgb(if some { pal().accent } else { pal().text_dim }))
            .hover(|s| s.bg(rgba(pal().hover)))
            .child(if all { "Deselect" } else { "Select" })
            .child(circle)
            .when(!some, |d| d.opacity(0.).group_hover("hdr", |s| s.opacity(1.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if all {
                    for i in &ids {
                        this.sel.remove(i);
                    }
                } else {
                    this.sel.extend(ids.iter().cloned());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// The floating bar of actions for the selection.
    pub fn bar_shown(&self) -> bool {
        !(self.sel.is_empty() || self.viewer.is_some() || self.compare.is_some() || self.level != Level::All)
    }

    pub fn selection_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.bar_shown() {
            return None;
        }
        let ids = self.selected_ids();
        let n = ids.len();
        if n == 0 {
            return None; // everything selected is out of view
        }
        let all_fav = !ids.is_empty() && ids.iter().all(|id| self.lib.get(id).is_some_and(|i| i.favorite));
        let sep = || div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(rgba(pal().separator));
        let stars = div().flex().items_center().children((1..=5).map(|r| {
            div()
                .id(("bar-star", r as usize))
                .px(px(2.))
                .h(px(26.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(14.))
                .text_color(rgb(pal().text_dim))
                .hover(|s| s.text_color(rgb(0xf5b301)))
                .child("★")
                .tooltip(tip(format!("Rate {}", "★".repeat(r as usize))))
                .on_click(cx.listener(move |this, _, _, cx| this.rate(r, cx)))
        }));
        // the bar floats over photos: a solid backing keeps it legible whatever is under it
        let bar = capsule("sel-bar")
            .bg(rgba(pal().menu_solid))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_lg()
            .child(div().px(px(10.)).text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} selected", crate::activity::thousands(n as u64))))
            .child(sep())
            .child(
                capsule_button("bar-fav", "emblem-favorite", true, all_fav)
                    .tooltip(tip(if all_fav { "Unfavourite" } else { "Favourite" }))
                    .on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Favorite), cx))),
            )
            .child(stars)
            .child(sep())
            .child(capsule_button("bar-album", "list-add", true, false).tooltip(tip("Add to Album…")).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(AddToAlbum), cx))))
            .child(
                capsule_button("bar-film", "applications-graphics", true, false)
                    .tooltip(tip("Film…"))
                    .on_click(cx.listener(|this, ev: &gpui::ClickEvent, w, cx| {
                        let at = ev.position();
                        let menu = this.film_menu(true);
                        let items = match menu {
                            lumen_ui::menu::Item::Submenu { items, .. } => items,
                            m => vec![m],
                        };
                        lumen_ui::menu::open(w, at, items, cx);
                    })),
            )
            .child(capsule_button("bar-export", "document-save", true, false).tooltip(tip("Export…")).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(ExportPhotos), cx))))
            .child(capsule_button("bar-trash", "user-trash", true, false).tooltip(tip("Delete")).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Trash), cx))))
            .child(sep())
            .child(capsule_button("bar-clear", "window-close", true, false).tooltip(tip("Deselect (Esc)")).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Deselect), cx))));
        Some(div().absolute().bottom(px(18.)).left_0().right_0().flex().justify_center().child(bar.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())).into_any_element())
    }
}

impl Sweep {
    fn kind_mode(&self) -> Option<Mode> {
        match self.kind {
            Kind::Band { mode, .. } => Some(mode),
            Kind::Paint { .. } => None,
        }
    }
}
