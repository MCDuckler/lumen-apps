//! Compare 2–4 selected photos side by side: zoom and pan move all of them together, the
//! focused one takes ratings, Enter keeps it and rejects the others.

use crate::layout::Rect;
use crate::Photos;
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ScrollDelta, ScrollEvent, Window};
use lumen_ui::controls::symbol;
use lumen_ui::theme::{pal, TOOLBAR_H};
use std::collections::HashSet;

pub struct Compare {
    pub ids: Vec<String>,
    pub focus: usize,
    /// Shared zoom (1 = fit) and pan (fraction of the fitted image, from its centre).
    zoom: f32,
    pan: (f32, f32),
    drag: Option<((f32, f32), (f32, f32))>,
    /// The selection before comparing (restored on close).
    before: HashSet<String>,
}

const MAX_ZOOM: f32 = 8.0;

impl Photos {
    pub fn comparing(&self) -> bool {
        self.compare.is_some()
    }

    pub fn start_compare(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if !(2..=4).contains(&ids.len()) {
            self.toast("Select 2 to 4 photos to compare", false, cx);
            return;
        }
        for id in &ids {
            if let Some(it) = self.lib.get(id) {
                let (stamp, edited) = (it.edited_at, it.has_edit);
                self.load_preview(id.clone(), stamp, edited, cx);
            }
        }
        let before = self.sel.clone();
        self.sel = HashSet::from([ids[0].clone()]);
        self.compare = Some(Compare { ids, focus: 0, zoom: 1.0, pan: (0.0, 0.0), drag: None, before });
        cx.notify();
    }

    pub fn close_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.compare.take() {
            self.sel = c.before.into_iter().filter(|id| self.lib.get(id).is_some()).collect();
        }
        cx.notify();
    }

    pub fn compare_focus(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(c) = self.compare.as_mut() else { return };
        let n = c.ids.len() as i32;
        c.focus = ((c.focus as i32 + delta).rem_euclid(n)) as usize;
        self.sel = HashSet::from([c.ids[c.focus].clone()]);
        cx.notify();
    }

    fn compare_focus_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(c) = self.compare.as_mut() else { return };
        c.focus = i;
        self.sel = HashSet::from([c.ids[i].clone()]);
        cx.notify();
    }

    /// Enter: keep the focused photo, reject the others.
    pub fn compare_pick(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.compare.as_ref() else { return };
        let keep = c.ids[c.focus].clone();
        let others: HashSet<String> = c.ids.iter().filter(|i| **i != keep).cloned().collect();
        self.sel = others;
        self.rate_only(-1, cx);
        self.sel = HashSet::from([keep]);
        self.toast("Kept the focused photo, rejected the others (Ctrl+Z undoes)", false, cx);
        cx.notify();
    }

    pub fn compare_toggle_zoom(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.compare.as_mut() {
            c.zoom = if c.zoom > 1.0 { 1.0 } else { 3.0 };
            if c.zoom == 1.0 {
                c.pan = (0.0, 0.0);
            }
            cx.notify();
        }
    }

    fn compare_wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(c) = self.compare.as_mut() else { return };
        let dy = match ev.delta {
            ScrollDelta::Lines(l) => l.y * 0.12,
            ScrollDelta::Pixels(p) => f32::from(p.y) * 0.004,
        };
        c.zoom = (c.zoom * dy.exp()).clamp(1.0, MAX_ZOOM);
        if c.zoom == 1.0 {
            c.pan = (0.0, 0.0);
        }
        cx.notify();
    }

    pub fn compare_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.compare.as_ref()?;
        let (ids, focus, zoom, pan) = (c.ids.clone(), c.focus, c.zoom, c.pan);
        let vs = window.viewport_size();
        let (w, h) = (f32::from(vs.width), f32::from(vs.height));
        let n = ids.len();
        let (cols, rows) = if n == 4 { (2, 2) } else { (n, 1) };
        let top = TOOLBAR_H;
        let foot = 34.0;
        let gap = 8.0;
        let cw = (w - gap * (cols as f32 + 1.0)) / cols as f32;
        let ch = (h - top - gap * (rows as f32 + 1.0)) / rows as f32;
        let scale = window.scale_factor();
        let mut panes = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            let cell = Rect { x: gap + col as f32 * (cw + gap), y: top + gap + row as f32 * (ch + gap), w: cw, h: ch };
            let area = Rect { x: 0.0, y: 0.0, w: cell.w, h: cell.h - foot };
            let it = self.lib.get(id).cloned();
            let a = self.previews.aspect(id).or_else(|| it.as_ref().map(|i| i.aspect())).unwrap_or(1.5);
            let fit = crate::viewer::contain(a, area);
            let (iw, ih) = (fit.w * zoom, fit.h * zoom);
            let x = area.w / 2.0 - iw / 2.0 - pan.0 * iw;
            let y = area.h / 2.0 - ih / 2.0 - pan.1 * ih;
            let need = (iw.max(ih) * scale) as u32;
            let image = self.image_for(id, need.min(1024));
            let fresh = it.as_ref().is_some_and(|it| self.previews.ready(id, it.edited_at));
            let on = i == focus;
            let rating = it.as_ref().map(|i| i.rating).unwrap_or(0);
            let name = it.as_ref().map(|i| i.filename.clone()).unwrap_or_default();
            let label = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(foot))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(rgb(if on { 0xffffff } else { 0xb0b0b0 }))
                .child(name)
                .child(if rating < 0 {
                    div().text_color(rgb(pal().danger)).child("Rejected").into_any_element()
                } else {
                    div().text_color(rgb(0xf5b301)).child("★".repeat(rating.max(0) as usize)).into_any_element()
                })
                .when(it.as_ref().is_some_and(|i| i.favorite), |d| d.child(symbol("emblem-favorite", 12., 0xff5a6a)));
            panes.push(
                div()
                    .id(("cmp", i))
                    .absolute()
                    .left(px(cell.x))
                    .top(px(cell.y))
                    .w(px(cell.w))
                    .h(px(cell.h))
                    .rounded(px(6.))
                    .when(on, |d| d.border_2().border_color(rgb(pal().accent)))
                    .when(!on, |d| d.border_2().border_color(rgba(0x00000000)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .w(px(area.w))
                            .h(px(area.h))
                            .overflow_hidden()
                            .child(div().absolute().left(px(x)).top(px(y)).w(px(iw)).h(px(ih)).children(image.map(|i| img(i).size_full().object_fit(ObjectFit::Fill))))
                            .when(rating < 0, |d| d.opacity(0.45))
                            .when(!fresh, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(8.))
                                        .right(px(8.))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .px(px(8.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .bg(rgba(0x000000a0))
                                        .text_size(px(11.))
                                        .text_color(rgb(0xffffff))
                                        .child(lumen_ui::controls::spinner(10., 0xffffff, window))
                                        .child("Loading…"),
                                )
                            }),
                    )
                    .child(label)
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.compare_wheel(ev, cx)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.compare_focus_at(i, cx);
                            if ev.click_count >= 2 {
                                return this.compare_toggle_zoom(cx);
                            }
                            if let Some(c) = this.compare.as_mut() {
                                c.drag = Some(((f32::from(ev.position.x), f32::from(ev.position.y)), c.pan));
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let Some(c) = this.compare.as_mut() else { return };
                        let Some((start, pan0)) = c.drag else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            c.drag = None;
                            return;
                        }
                        // pan as a fraction of the zoomed image: the same region in every pane
                        let (dx, dy) = (f32::from(ev.position.x) - start.0, f32::from(ev.position.y) - start.1);
                        let lim = (0.5 - 0.5 / c.zoom).max(0.0);
                        c.pan = ((pan0.0 - dx / (iw.max(1.0))).clamp(-lim, lim), (pan0.1 - dy / (ih.max(1.0))).clamp(-lim, lim));
                        cx.notify();
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                        if let Some(c) = this.compare.as_mut() {
                            c.drag = None;
                        }
                    }))
                    .into_any_element(),
            );
        }
        let hint = "Click or ←/→ to focus · 1–5 rate · X reject · Enter keep focused, reject others · Z / double-click / scroll zoom · Esc done";
        Some(
            div()
                .id("compare")
                .occlude()
                .absolute()
                // the whole window, the sidebar too (the main column starts at the viewport's x)
                .left(px(-self.viewport.get().x))
                .top_0()
                .w(px(w))
                .h(px(h))
                .bg(rgb(crate::viewer::VIEWER_BG))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(TOOLBAR_H))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(18.))
                        .text_color(rgb(0xffffff))
                        .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("Compare {n} photos")))
                        .child(div().flex_1().truncate().text_size(px(11.)).text_color(rgb(0x9a9a9a)).child(hint))
                        .child(
                            div()
                                .id("cmp-done")
                                .px(px(12.))
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .bg(rgb(pal().accent))
                                .text_size(px(12.))
                                .cursor_pointer()
                                .child("Done")
                                .on_click(cx.listener(|this, _, _, cx| this.close_compare(cx))),
                        ),
                )
                .children(panes)
                .into_any_element(),
        )
    }
}
