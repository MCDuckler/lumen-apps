//! Crop & rotate in Edit mode (C): the whole photo (turned and straightened) with the crop drawn
//! on it: drag a corner or an edge to size it, inside it to move it; rule-of-thirds lines while
//! dragging. The inspector has the aspect ratios, Straighten and the 90° turns.

use crate::editor::{Tab, PANEL_W};
use crate::layout::Rect;
use crate::Photos;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, CursorStyle, MouseButton, MouseDownEvent, Window};
use lumen_ui::controls::{symbol, tip};
use lumen_ui::theme::pal;
use p3k_render::Crop;

const MIN: f32 = 0.03;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    fn cursor(self) -> CursorStyle {
        match self {
            Handle::Move => CursorStyle::OpenHand,
            Handle::N | Handle::S => CursorStyle::ResizeUpDown,
            Handle::E | Handle::W => CursorStyle::ResizeLeftRight,
            Handle::NE | Handle::SW => CursorStyle::ResizeUpRightDownLeft,
            Handle::NW | Handle::SE => CursorStyle::ResizeUpLeftDownRight,
        }
    }
    fn left(self) -> bool {
        matches!(self, Handle::W | Handle::NW | Handle::SW)
    }
    fn right(self) -> bool {
        matches!(self, Handle::E | Handle::NE | Handle::SE)
    }
    fn top(self) -> bool {
        matches!(self, Handle::N | Handle::NE | Handle::NW)
    }
    fn bottom(self) -> bool {
        matches!(self, Handle::S | Handle::SE | Handle::SW)
    }
}

/// The aspect presets: (label, width / height in pixels; None = free, 0 = the photo's own).
pub const ASPECTS: [(&str, Option<f32>); 6] = [("Free", None), ("Original", Some(0.0)), ("Square", Some(1.0)), ("4:5", Some(0.8)), ("3:2", Some(1.5)), ("16:9", Some(16.0 / 9.0))];

/// `c0` dragged by (dx, dy) (fractions of the photo) on `h`; `rn` = the locked width/height
/// in the crop's own (normalised) units.
pub fn drag(c0: Crop, h: Handle, dx: f32, dy: f32, rn: Option<f32>) -> Crop {
    if h == Handle::Move {
        return Crop { x: (c0.x + dx).clamp(0.0, 1.0 - c0.w), y: (c0.y + dy).clamp(0.0, 1.0 - c0.h), ..c0 };
    }
    let (mut l, mut t, mut r, mut b) = (c0.x, c0.y, c0.x + c0.w, c0.y + c0.h);
    if h.left() {
        l = (l + dx).clamp(0.0, r - MIN);
    }
    if h.right() {
        r = (r + dx).clamp(l + MIN, 1.0);
    }
    if h.top() {
        t = (t + dy).clamp(0.0, b - MIN);
    }
    if h.bottom() {
        b = (b + dy).clamp(t + MIN, 1.0);
    }
    let Some(rn) = rn else { return Crop { x: l, y: t, w: r - l, h: b - t } };
    // locked: size from the dragged dimension, anchored at the opposite side (centred along
    // an edge drag), then shrunk to fit the photo
    let (mut w, mut hh) = if matches!(h, Handle::N | Handle::S) { ((b - t) * rn, b - t) } else { (r - l, (r - l) / rn) };
    let ax = if h.left() { c0.x + c0.w } else if h.right() { c0.x } else { c0.x + c0.w / 2.0 };
    let ay = if h.top() { c0.y + c0.h } else if h.bottom() { c0.y } else { c0.y + c0.h / 2.0 };
    // room from the anchor in the directions the crop grows
    let room_x = if h.left() { ax } else if h.right() { 1.0 - ax } else { 2.0 * ax.min(1.0 - ax) };
    let room_y = if h.top() { ay } else if h.bottom() { 1.0 - ay } else { 2.0 * ay.min(1.0 - ay) };
    let k = (room_x / w).min(room_y / hh).min(1.0);
    w *= k;
    hh *= k;
    let x = if h.left() { ax - w } else if h.right() { ax } else { ax - w / 2.0 };
    let y = if h.top() { ay - hh } else if h.bottom() { ay } else { ay - hh / 2.0 };
    Crop { x, y, w, h: hh }
}

/// The largest crop of width/height `rn` (normalised units) inside the photo, centred where
/// `c` is centred (as far as it fits).
pub fn fit(c: Crop, rn: f32) -> Crop {
    let (w, h) = if rn >= 1.0 { (1.0, 1.0 / rn) } else { (rn, 1.0) };
    let (cx, cy) = (c.x + c.w / 2.0, c.y + c.h / 2.0);
    Crop { x: (cx - w / 2.0).clamp(0.0, 1.0 - w), y: (cy - h / 2.0).clamp(0.0, 1.0 - h), w, h }
}

/// The crop after the photo turns 90° clockwise (`deg` = 90) or counter-clockwise (-90).
pub fn turn(c: Crop, deg: i32) -> Crop {
    if deg.rem_euclid(360) == 90 {
        Crop { x: 1.0 - (c.y + c.h), y: c.x, w: c.h, h: c.w }
    } else {
        Crop { x: c.y, y: 1.0 - (c.x + c.w), w: c.h, h: c.w }
    }
}

pub struct CropDrag {
    handle: Handle,
    start: (f32, f32),
    c0: Crop,
    rect: Rect,
}

impl Photos {
    pub fn cropping(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.tab == Tab::Crop)
    }

    /// The crop's width/height lock in normalised units (None: free).
    fn crop_rn(&self) -> Option<f32> {
        let e = self.editor.as_ref()?;
        let a = e.crop_aspect?;
        let (w, h) = e.image().map(|r| r.size).unwrap_or((3, 2));
        let photo = w as f32 / h.max(1) as f32;
        let px = if a == 0.0 { photo } else if e.crop_portrait && a != 1.0 { 1.0 / a } else { a };
        Some(px / photo)
    }

    pub fn set_crop_aspect(&mut self, a: Option<f32>, portrait: bool, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        e.crop_aspect = a;
        e.crop_portrait = portrait;
        if let Some(rn) = self.crop_rn() {
            self.edit_set(|r| r.crop = fit(r.crop, rn), cx);
        }
        cx.notify();
    }

    pub fn turn_photo(&mut self, deg: i32, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.crop_portrait = !e.crop_portrait;
        }
        self.edit_set(
            |r| {
                r.rotation = (r.rotation + deg).rem_euclid(360);
                if !r.crop.is_full() {
                    r.crop = turn(r.crop, deg);
                }
            },
            cx,
        );
    }

    pub fn reset_geometry(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.crop_aspect = None;
        }
        self.edit_set(
            |r| {
                r.crop = Crop::default();
                r.straighten = 0.0;
                r.rotation = 0;
            },
            cx,
        );
    }

    fn crop_down(&mut self, h: Handle, ev: &MouseDownEvent, rect: Rect, cx: &mut Context<Self>) {
        let at = (f32::from(ev.position.x), f32::from(ev.position.y));
        let Some(e) = self.editor.as_mut() else { return };
        e.push_undo();
        e.crop_drag = Some(CropDrag { handle: h, start: at, c0: e.recipe.crop, rect });
        cx.notify();
    }

    fn crop_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let rn = self.crop_rn();
        let Some(e) = self.editor.as_mut() else { return };
        let Some(d) = e.crop_drag.as_ref() else { return };
        let (dx, dy) = ((x - d.start.0) / d.rect.w.max(1.0), (y - d.start.1) / d.rect.h.max(1.0));
        e.recipe.crop = drag(d.c0, d.handle, dx, dy, rn);
        cx.notify();
    }

    fn crop_up(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.crop_drag.take().is_none() {
            return;
        }
        e.drop_noop_undo();
        self.edit_saved_change(cx);
    }

    /// The crop drawn over the photo (`rect`: where the photo is, content coords).
    pub fn crop_overlay(&self, rect: Rect, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.editor.as_ref() else { return div().into_any_element() };
        let c = e.recipe.crop;
        let dragging = e.crop_drag.is_some();
        let (x, y, w, h) = (rect.x + c.x * rect.w, rect.y + c.y * rect.h, c.w * rect.w, c.h * rect.h);
        let shade = |l: f32, t: f32, ww: f32, hh: f32| div().absolute().left(px(l)).top(px(t)).w(px(ww.max(0.0))).h(px(hh.max(0.0))).bg(rgba(0x000000a0));
        let line = |l: f32, t: f32, ww: f32, hh: f32| div().absolute().left(px(l)).top(px(t)).w(px(ww)).h(px(hh)).bg(rgba(0xffffff80));
        let mut kids: Vec<AnyElement> = vec![
            shade(rect.x, rect.y, rect.w, y - rect.y).into_any_element(),
            shade(rect.x, y + h, rect.w, rect.y + rect.h - y - h).into_any_element(),
            shade(rect.x, y, x - rect.x, h).into_any_element(),
            shade(x + w, y, rect.x + rect.w - x - w, h).into_any_element(),
            div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).border_1().border_color(rgba(0xffffffe0)).into_any_element(),
        ];
        if dragging {
            for i in 1..3 {
                let f = i as f32 / 3.0;
                kids.push(line(x + w * f, y, 1.0, h).into_any_element());
                kids.push(line(x, y + h * f, w, 1.0).into_any_element());
            }
        }
        // corner marks
        const L: f32 = 20.;
        const T: f32 = 3.;
        for (cx0, cy0, sx, sy) in [(x, y, 1.0, 1.0), (x + w, y, -1.0, 1.0), (x, y + h, 1.0, -1.0), (x + w, y + h, -1.0, -1.0)] {
            let hx = if sx > 0.0 { cx0 - T } else { cx0 - L + T };
            let vy = if sy > 0.0 { cy0 - T } else { cy0 - L + T };
            kids.push(div().absolute().left(px(hx)).top(px(if sy > 0.0 { cy0 - T } else { cy0 })).w(px(L)).h(px(T)).bg(rgb(0xffffff)).into_any_element());
            kids.push(div().absolute().left(px(if sx > 0.0 { cx0 - T } else { cx0 })).top(px(vy)).w(px(T)).h(px(L)).bg(rgb(0xffffff)).into_any_element());
        }
        // hit areas: the inside moves; edges and corners size
        const G: f32 = 14.;
        let hits = [
            (Handle::Move, x + G, y + G, w - 2.0 * G, h - 2.0 * G),
            (Handle::N, x + G, y - G, w - 2.0 * G, 2.0 * G),
            (Handle::S, x + G, y + h - G, w - 2.0 * G, 2.0 * G),
            (Handle::W, x - G, y + G, 2.0 * G, h - 2.0 * G),
            (Handle::E, x + w - G, y + G, 2.0 * G, h - 2.0 * G),
            (Handle::NW, x - G, y - G, 2.0 * G, 2.0 * G),
            (Handle::NE, x + w - G, y - G, 2.0 * G, 2.0 * G),
            (Handle::SW, x - G, y + h - G, 2.0 * G, 2.0 * G),
            (Handle::SE, x + w - G, y + h - G, 2.0 * G, 2.0 * G),
        ];
        for (i, (hd, l, t, ww, hh)) in hits.into_iter().enumerate() {
            kids.push(
                div()
                    .id(("crop-hit", i))
                    .absolute()
                    .left(px(l))
                    .top(px(t))
                    .w(px(ww.max(1.0)))
                    .h(px(hh.max(1.0)))
                    .cursor(hd.cursor())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.crop_down(hd, ev, rect, cx)
                    }))
                    .into_any_element(),
            );
        }
        if dragging {
            let this = cx.entity().downgrade();
            kids.push(
                gpui::canvas(|_, _, _| (), move |_, _, window: &mut Window, _| {
                    let t1 = this.clone();
                    window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            let _ = t1.update(cx, |t, cx| t.crop_move(f32::from(ev.position.x), f32::from(ev.position.y), cx));
                        }
                    });
                    let t2 = this.clone();
                    window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            let _ = t2.update(cx, |t, cx| t.crop_up(cx));
                        }
                    });
                })
                .absolute()
                .size_0()
                .into_any_element(),
            );
        }
        div().id("crop-overlay").absolute().inset_0().children(kids).into_any_element()
    }

    /// The Crop tab of the inspector.
    pub fn crop_panel(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(e) = self.editor.as_ref() else { return Vec::new() };
        let (aspect, portrait) = (e.crop_aspect, e.crop_portrait);
        let dim = pal().text_dim;
        let mut out: Vec<AnyElement> = Vec::new();
        out.push(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Aspect Ratio").into_any_element());
        out.push(
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(ASPECTS.iter().enumerate().map(|(i, (label, a))| {
                    let a = *a;
                    let on = aspect == a;
                    div()
                        .id(("crop-aspect", i))
                        .px(px(8.))
                        .h(px(26.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                        .when(!on, |d| d.bg(rgba(pal().hover)))
                        .child(*label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let p = this.editor.as_ref().is_some_and(|e| e.crop_portrait);
                            this.set_crop_aspect(a, p, cx)
                        }))
                }))
                .into_any_element(),
        );
        if aspect.is_some_and(|a| a != 0.0 && a != 1.0) {
            out.push(
                div()
                    .flex()
                    .gap(px(5.))
                    .children([(false, "Landscape"), (true, "Portrait")].into_iter().map(|(p, label)| {
                        let on = portrait == p;
                        div()
                            .id(gpui::SharedString::from(format!("crop-orient-{label}")))
                            .px(px(10.))
                            .h(px(26.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(rgba(pal().selected)))
                            .when(!on, |d| d.text_color(rgb(dim)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let a = this.editor.as_ref().and_then(|e| e.crop_aspect);
                                this.set_crop_aspect(a, p, cx)
                            }))
                    }))
                    .into_any_element(),
            );
        }
        out.push(div().pt(px(6.)).text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Straighten").into_any_element());
        out.push(self.straighten_slider(cx));
        out.push(
            div()
                .flex()
                .gap(px(6.))
                .pt(px(6.))
                .child(lumen_ui::controls::button("crop-left", Some("object-rotate-left"), "Turn Left").tooltip(tip("Turn 90° left")).on_click(cx.listener(|this, _, _, cx| this.turn_photo(-90, cx))))
                .child(lumen_ui::controls::button("crop-right", Some("object-rotate-right"), "Turn Right").tooltip(tip("Turn 90° right")).on_click(cx.listener(|this, _, _, cx| this.turn_photo(90, cx))))
                .into_any_element(),
        );
        out.push(
            div()
                .pt(px(4.))
                .child(lumen_ui::controls::button("crop-reset", Some("edit-undo"), "Reset Crop & Rotation").on_click(cx.listener(|this, _, _, cx| this.reset_geometry(cx))))
                .into_any_element(),
        );
        out.push(
            div()
                .pt(px(4.))
                .w(px(PANEL_W - 30.0))
                .flex()
                .items_start()
                .gap(px(6.))
                .text_size(px(11.))
                .text_color(rgb(dim))
                .child(div().flex_none().pt(px(1.)).child(symbol("dialog-information", 12., dim)))
                .child(div().flex_1().min_w_0().child("Drag the corners or edges; drag inside to move. Alt-drag Straighten for fine steps."))
                .into_any_element(),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Crop, b: Crop) -> bool {
        (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4 && (a.w - b.w).abs() < 1e-4 && (a.h - b.h).abs() < 1e-4
    }

    #[test]
    fn free_drags_and_clamps() {
        let c = Crop::default();
        let d = drag(c, Handle::NW, 0.1, 0.2, None);
        assert!(close(d, Crop { x: 0.1, y: 0.2, w: 0.9, h: 0.8 }));
        // moving stays inside
        let m = drag(Crop { x: 0.1, y: 0.1, w: 0.5, h: 0.5 }, Handle::Move, 0.9, -0.5, None);
        assert!(close(m, Crop { x: 0.5, y: 0.0, w: 0.5, h: 0.5 }));
        // can't invert
        let s = drag(Crop { x: 0.2, y: 0.2, w: 0.3, h: 0.3 }, Handle::E, -0.9, 0.0, None);
        assert!((s.w - MIN).abs() < 1e-4);
    }

    #[test]
    fn locked_keeps_ratio_and_fits() {
        let c = Crop { x: 0.2, y: 0.2, w: 0.4, h: 0.4 };
        let d = drag(c, Handle::SE, 0.3, 0.0, Some(1.0));
        assert!((d.w - d.h).abs() < 1e-4);
        assert!(d.x + d.w <= 1.0001 && d.y + d.h <= 1.0001);
        assert!((d.x - 0.2).abs() < 1e-4 && (d.y - 0.2).abs() < 1e-4);
        // an edge drag centres the other dimension
        let n = drag(c, Handle::N, 0.0, -0.1, Some(2.0));
        assert!((n.w / n.h - 2.0).abs() < 1e-3);
        assert!(((n.x + n.w / 2.0) - 0.4).abs() < 1e-4);
        // fit: the largest square centred
        let f = fit(Crop::default(), 1.0 / 1.5);
        assert!(close(f, Crop { x: (1.0 - 1.0 / 1.5) / 2.0, y: 0.0, w: 1.0 / 1.5, h: 1.0 }));
    }

    #[test]
    fn turning_round_trips() {
        let c = Crop { x: 0.1, y: 0.2, w: 0.3, h: 0.4 };
        assert!(close(turn(turn(c, 90), -90), c));
        assert!(close(turn(turn(turn(turn(c, 90), 90), 90), 90), c));
        // top-left corner region ends up top-right after a clockwise turn
        let t = turn(Crop { x: 0.0, y: 0.0, w: 0.2, h: 0.1 }, 90);
        assert!(close(t, Crop { x: 0.9, y: 0.0, w: 0.1, h: 0.2 }));
    }
}
