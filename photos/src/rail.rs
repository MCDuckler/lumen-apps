//! The time rail on the grid's right edge: one mark per month (longer for more photos), years
//! as labels. Pointing at it names the month, pressing or dragging goes there. It shows in
//! date order, when the place is long enough to need it.
//!
//! Months are spaced evenly, not by their size, so a month of ten photos is as easy to hit as
//! one of a thousand; within a month the pointer moves through its photos.

use crate::{layout::{Layout, RowKind}, library, view::group, Photos};
use gpui::{canvas, div, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Window};
use lumen_ui::theme::*;

/// Its strip beside the photos.
pub const RAIL_W: f32 = 50.0;
/// Below the pinned date, and above the window's rounded corner.
const ABOVE: f32 = 12.0;
const BELOW: f32 = 22.0;
/// Room for a year's label, and the most a month takes.
const LABEL_H: f32 = 20.0;
const MAX_STEP: f32 = 20.0;
/// Marks closer than this run together: only some are drawn.
const MIN_MARK: f32 = 4.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Month {
    /// "YYYY:MM" ("" = no date).
    pub key: String,
    pub count: usize,
    /// Position of its first photo in the view, and where it starts in the content.
    pub first: usize,
    pub y: f32,
}

/// The months of a view in date order; None when they are not (or there is just one).
pub fn months<'a>(keys: impl Iterator<Item = &'a str>) -> Option<Vec<Month>> {
    let mut out: Vec<Month> = Vec::new();
    for (pos, k) in keys.enumerate() {
        match out.last_mut() {
            Some(m) if m.key == k => m.count += 1,
            _ => out.push(Month { key: k.to_string(), count: 1, first: pos, y: 0.0 }),
        }
    }
    let (down, up) = (out.windows(2).all(|w| w[0].key > w[1].key), out.windows(2).all(|w| w[0].key < w[1].key));
    (out.len() > 1 && (down || up)).then_some(out)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rail {
    pub months: Vec<Month>,
    /// Where each month's mark starts, and how far apart they are.
    ys: Vec<f32>,
    step: f32,
    labels: Vec<(f32, String)>,
    /// The content's end.
    end: f32,
}

impl Rail {
    /// Spreads `months` over `height`; `layout` says where they start in the content.
    pub fn new(mut months: Vec<Month>, layout: &Layout, height: f32) -> Rail {
        for m in &mut months {
            m.y = start_of(layout, m.first);
        }
        let year = |m: &Month| m.key.get(..4).unwrap_or("–").to_string();
        let years = months.iter().enumerate().filter(|(i, m)| *i == 0 || year(&months[i - 1]) != year(m)).count();
        let n = months.len() as f32;
        // many years: the labels no longer get room of their own
        let own = (height - years as f32 * LABEL_H) / n >= MIN_MARK;
        let step = if own { ((height - years as f32 * LABEL_H) / n).min(MAX_STEP) } else { (height / n).min(MAX_STEP) };
        let (mut y, mut ys, mut labels) = (0.0, Vec::new(), Vec::<(f32, String)>::new());
        for (i, m) in months.iter().enumerate() {
            if i == 0 || year(&months[i - 1]) != year(m) {
                if own || labels.last().is_none_or(|(at, _)| y - at >= LABEL_H * 0.8) {
                    labels.push((y, year(m)));
                }
                if own {
                    y += LABEL_H;
                }
            }
            ys.push(y);
            y += step;
        }
        Rail { months, ys, step, labels, end: layout.height }
    }

    /// The month at `y` on the rail, and how far into it.
    pub fn at(&self, y: f32) -> (usize, f32) {
        let i = self.ys.partition_point(|s| *s <= y).saturating_sub(1);
        (i, ((y - self.ys.get(i).copied().unwrap_or(0.0)) / self.step.max(0.01)).clamp(0.0, 1.0))
    }

    fn span(&self, i: usize) -> (f32, f32) {
        let a = self.months.get(i).map_or(0.0, |m| m.y);
        (a, self.months.get(i + 1).map_or(self.end.max(a), |m| m.y))
    }

    /// Rail → content.
    pub fn content(&self, y: f32) -> f32 {
        let (i, f) = self.at(y);
        let (a, b) = self.span(i);
        a + (b - a) * f
    }

    /// Content → rail.
    pub fn mark(&self, content: f32) -> f32 {
        let i = self.months.partition_point(|m| m.y <= content).saturating_sub(1);
        let (a, b) = self.span(i);
        self.ys.get(i).copied().unwrap_or(0.0) + self.step * ((content - a) / (b - a).max(1.0)).clamp(0.0, 1.0)
    }
}

/// Where the section holding `pos` starts: its header, when `pos` is its first photo.
fn start_of(l: &Layout, pos: usize) -> f32 {
    let Some(&row) = l.row_of.get(pos) else { return 0.0 };
    let row = row as usize;
    match row.checked_sub(1).and_then(|k| l.rows.get(k)) {
        Some(r) if matches!(r.kind, RowKind::Header(_)) => r.y,
        _ => l.rows.get(row).map_or(0.0, |r| r.y),
    }
}

impl Photos {
    /// Top and height of the rail inside the grid.
    pub fn rail_box(&self, grid_h: f32) -> (f32, f32) {
        let top = self.edge_h() + crate::HEADER_H + ABOVE;
        (top, (grid_h - top - BELOW).max(40.0))
    }

    /// Goes to `y` on the rail.
    fn rail_to(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(r) = &self.rail else { return };
        let max = (self.layout.height - self.viewport.get().h).max(0.0);
        let to = if y <= 0.0 { 0.0 } else { (r.content(y) - self.edge_h()).clamp(0.0, max) };
        self.scroll.set_offset(gpui::point(px(0.), px(-to)));
        cx.notify();
    }

    pub fn rail_el(&self, grid_h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.rail.as_ref()?;
        let (top, h) = self.rail_box(grid_h);
        let most = r.months.iter().map(|m| m.count).max().unwrap_or(1).max(1) as f32;
        let ink = |a: u32| rgba((pal().text << 8) | a);
        // the mark: under the pointer while dragging, else where the grid is
        let here = match self.rail_drag {
            Some(y) => y.clamp(0.0, h),
            None => r.mark(self.scroll_y() + self.edge_h() + 1.0),
        };
        let mut marks: Vec<AnyElement> = Vec::new();
        let mut last = f32::MIN;
        for (m, y) in r.months.iter().zip(&r.ys) {
            let mid = y + r.step.min(8.0) / 2.0;
            if y - last < MIN_MARK || r.labels.iter().any(|(at, _)| (mid - at - LABEL_H * 0.4).abs() < LABEL_H * 0.4 + 1.0) {
                continue;
            }
            last = *y;
            // square root: a small month stays visible beside a big one
            let w = 5.0 + 19.0 * (m.count as f32 / most).sqrt();
            marks.push(div().absolute().right(px(10.)).top(px(mid - 1.0)).w(px(w)).h(px(2.)).rounded_full().bg(ink(0x55)).into_any_element());
        }
        let labels = r.labels.iter().map(|(y, t)| {
            div().absolute().right(px(10.)).top(px(*y)).text_size(px(11.)).line_height(px(16.)).font_weight(gpui::FontWeight::BOLD).child(t.clone())
        });
        let drag = self.rail_drag.is_some();
        let bubble = self.rail_drag.or(self.rail_hover).map(|y| {
            let y = y.clamp(0.0, h);
            let m = &r.months[r.at(y).0];
            div()
                .absolute()
                .right(px(RAIL_W - 6.))
                .top(px((y - 20.0).clamp(0.0, (h - 40.0).max(0.0))))
                .px(px(12.))
                .py(px(5.))
                .rounded(px(12.))
                .shadow_lg()
                .whitespace_nowrap()
                .map(|d| if drag { d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)) } else { d.bg(rgba(pal().menu_solid)).border_1().border_color(rgba(pal().separator)) })
                .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::BOLD).child(library::month_title(&m.key)))
                .child(div().text_size(px(11.)).child(format!("{} {}", group(m.count), if m.count == 1 { "photo" } else { "photos" })))
        });
        let entity = cx.entity();
        let pointer = canvas(
            |_, _, _| (),
            move |b: Bounds<Pixels>, _, window: &mut Window, _| {
                let y_in = move |p: gpui::Point<Pixels>| f32::from(p.y - b.origin.y) - ABOVE;
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left || !b.contains(&ev.position) {
                        return;
                    }
                    cx.stop_propagation();
                    e.update(cx, |t, cx| {
                        t.rail_drag = Some(y_in(ev.position));
                        t.rail_to(y_in(ev.position), cx);
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let (inside, y) = (b.contains(&ev.position), y_in(ev.position));
                    e.update(cx, |t, cx| {
                        if t.rail_drag.is_some() && ev.pressed_button == Some(MouseButton::Left) {
                            t.rail_drag = Some(y);
                            return t.rail_to(y, cx);
                        }
                        let hover = (inside && ev.pressed_button.is_none()).then_some(y);
                        // the button went up outside the window
                        let ended = t.rail_drag.take().is_some();
                        if ended || t.rail_hover != hover {
                            t.rail_hover = hover;
                            cx.notify();
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                        return;
                    }
                    let hover = b.contains(&ev.position).then(|| y_in(ev.position));
                    e.update(cx, |t, cx| {
                        if t.rail_drag.take().is_some() {
                            t.rail_hover = hover;
                            cx.stop_propagation();
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full();
        Some(
            div()
                .id("rail")
                .absolute()
                .right_0()
                .top(px(top - ABOVE))
                .w(px(RAIL_W))
                .h(px(h + ABOVE + BELOW))
                .occlude()
                .cursor_pointer()
                .child(pointer)
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(ABOVE))
                        .h(px(h))
                        .children(marks)
                        .children(labels)
                        .child(div().absolute().right(px(2.)).top(px((here - 8.0).clamp(0.0, (h - 16.0).max(0.0)))).w(px(4.)).h(px(16.)).rounded_full().bg(rgb(pal().accent)))
                        .children(bubble),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{build, sections_by, Arrange, Params};

    fn rail(keys: &[&str], h: f32) -> Rail {
        let l = build(&vec![1.0; keys.len()], sections_by(keys.iter().copied()), Arrange::Square, Params { width: 400., tile: 90., tile_aspect: 1., gap: 2., pad: 10., header_h: 40., top: 56., bottom: 20. });
        Rail::new(months(keys.iter().copied()).unwrap(), &l, h)
    }

    #[test]
    fn only_in_date_order() {
        assert_eq!(months(["2026:05", "2026:05", "2025:01"].into_iter()).unwrap().iter().map(|m| (m.count, m.first)).collect::<Vec<_>>(), [(2, 0), (1, 2)]);
        assert!(months(["2025:01", "2026:05"].into_iter()).is_some(), "oldest first");
        assert!(months(["2026:05", "2025:01", "2026:05"].into_iter()).is_none(), "by rating or by hand");
        assert!(months(["2026:05", "2026:05"].into_iter()).is_none(), "one month needs no rail");
    }

    #[test]
    fn there_and_back() {
        let r = rail(&["2026:05", "2026:05", "2026:05", "2026:05", "2026:05", "2026:03", "2025:01"], 600.);
        assert_eq!(r.labels.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["2026", "2025"]);
        assert_eq!(r.months[0].y, 56.0, "a month starts at its header");
        for (i, m) in r.months.iter().enumerate() {
            assert_eq!(r.at(r.ys[i] + 0.1).0, i);
            assert!((r.content(r.ys[i]) - m.y).abs() < 0.01);
        }
        for c in [56., 100., 170., 260., 300.] {
            assert!((r.content(r.mark(c)) - c).abs() < 0.5, "{c}");
        }
        assert_eq!(r.at(-30.).0, 0);
        assert_eq!(r.at(9999.).0, 2);
    }

    #[test]
    fn thirty_years_fit() {
        let keys: Vec<String> = (0..360).map(|i| format!("{}:{:02}", 2026 - i / 12, 12 - i % 12)).collect();
        let r = rail(&keys.iter().map(|s| s.as_str()).collect::<Vec<_>>(), 500.);
        assert!(r.ys.last().unwrap() + r.step <= 500.5);
        assert!(r.labels.windows(2).all(|w| w[1].0 - w[0].0 >= 16.0));
        assert_eq!(r.at(499.9).0, 359);
    }
}
