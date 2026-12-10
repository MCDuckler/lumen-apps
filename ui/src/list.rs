//! Finder-style lists: rows with stripes and a rounded selection, sortable column headers.

use crate::theme::*;
use gpui::{div, prelude::*, px, rgb, rgba, Div, ElementId, FontWeight, SharedString, Stateful};

/// One row, full width. `stripe` for every other row; `active` = window active.
pub fn row(id: impl Into<ElementId>, selected: bool, active: bool, stripe: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .h(px(ROW_H))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(rgb(pal().text))
        .when(selected, |d| d.bg(rgb(if active { pal().accent } else { pal().sel_inactive })))
        .when(!selected && stripe, |d| d.bg(rgba(pal().stripe)))
}

/// A secondary cell of a row (dim unless the row is selected), truncated.
pub fn cell(width: f32, selected: bool) -> Div {
    div().w(px(width)).px(px(6.)).text_color(rgb(if selected { pal().text } else { pal().text_dim })).truncate()
}

/// The header strip over the rows.
pub fn header() -> Div {
    div().flex_none().flex().h(px(26.)).mx(px(10.)).border_b_1().border_color(rgba(pal().hairline))
}

/// A header cell; `sorted` = Some(ascending) on the column the list is sorted by.
pub fn header_cell(id: &'static str, label: impl Into<SharedString>, sorted: Option<bool>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .h_full()
        .px(px(6.))
        .text_size(px(11.))
        .font_weight(if sorted.is_some() { FontWeight::BOLD } else { FontWeight::MEDIUM })
        .text_color(rgb(pal().text_dim))
        .hover(|s| s.text_color(rgb(pal().text)))
        .child(label.into())
        .when_some(sorted, |d, asc| d.child(if asc { "⌃" } else { "⌄" }))
}

// ---- Gliding highlights -------------------------------------------------------------------
//
// A list's grey hover highlight slides from row to row on a spring, as a context menu's does,
// fading in where the pointer comes in and out where it leaves; its selection (one row) slides
// too, its leading edge running ahead and its trailing edge catching up, so it stretches as it
// goes. The springs live here, by window and list; each row draws whatever part of them is on
// it ([`glide_row`]).

use gpui::{App, Window, WindowId};
use lumen_motion::{presets, Spring};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Default)]
struct Motion {
    /// The row under the pointer (from the rows' hover).
    hovered: Option<usize>,
    hot_y: Option<Spring>,
    hot_a: Option<Spring>,
    /// The selection's top and bottom edges, and the row it heads for.
    top: Option<Spring>,
    bottom: Option<Spring>,
    sel: Option<usize>,
    last: Option<Instant>,
}

thread_local! {
    static MOTION: RefCell<HashMap<(WindowId, SharedString), Motion>> = RefCell::new(HashMap::new());
}

fn motion<R>(window: &Window, key: &SharedString, f: impl FnOnce(&mut Motion) -> R) -> R {
    let id = Window::window_handle(window).window_id();
    MOTION.with(|m| f(m.borrow_mut().entry((id, key.clone())).or_default()))
}

/// Where a list's highlights are this frame (content coordinates, rows [`ROW_H`] apart from
/// the list's first row).
#[derive(Clone, Debug)]
pub struct Glide {
    pub key: SharedString,
    /// The hover highlight's top and its opacity.
    pub hover: Option<(f32, f32)>,
    /// The selection's top and bottom, while one row is selected.
    pub sel: Option<(f32, f32)>,
}

/// Steps list `key`'s highlights to now: `selected` the one selected row (None for none, or
/// for several: those rows then draw their own). Call once per render, before the rows.
pub fn glide(window: &mut Window, key: impl Into<SharedString>, selected: Option<usize>) -> Glide {
    let key = key.into();
    let (g, moving) = motion(window, &key, |m| {
        let now = Instant::now();
        let dt = m.last.map_or(0.0, |l| (now - l).as_secs_f32());
        m.last = Some(now);
        // hover: the first one appears in place, later ones slide
        if let Some(i) = m.hovered {
            let y = i as f32 * ROW_H;
            match &mut m.hot_y {
                Some(s) if m.hot_a.as_ref().is_some_and(|a| a.value > 0.02) => s.target = y,
                _ => m.hot_y = Some(Spring::new(y, presets::HOVER)),
            }
        }
        let a = m.hot_a.get_or_insert_with(|| Spring::new(0.0, presets::FADE));
        a.target = m.hovered.is_some() as u8 as f32;
        // the selection: the edge it heads to leads, the other trails
        match selected {
            None => {
                m.top = None;
                m.bottom = None;
                m.sel = None;
            }
            Some(i) => {
                let (t, b) = (i as f32 * ROW_H, (i + 1) as f32 * ROW_H);
                match (&mut m.top, &mut m.bottom, m.sel) {
                    (Some(top), Some(bottom), Some(was)) if was != i => {
                        let down = i > was;
                        top.params = if down { presets::LENS_TRAIL } else { presets::LENS_LEAD };
                        bottom.params = if down { presets::LENS_LEAD } else { presets::LENS_TRAIL };
                        top.target = t;
                        bottom.target = b;
                    }
                    (Some(_), Some(_), Some(_)) => {}
                    _ => {
                        m.top = Some(Spring::new(t, presets::LENS_LEAD));
                        m.bottom = Some(Spring::new(b, presets::LENS_LEAD));
                    }
                }
                m.sel = Some(i);
            }
        }
        let mut moving = false;
        for s in [m.hot_y.as_mut(), m.hot_a.as_mut(), m.top.as_mut(), m.bottom.as_mut()].into_iter().flatten() {
            s.step(dt);
            moving |= !s.settled();
        }
        if !moving {
            m.last = None;
        }
        let hover = match (&m.hot_y, &m.hot_a) {
            (Some(y), Some(a)) if a.value > 0.01 => Some((y.value, a.value.clamp(0.0, 1.0))),
            _ => None,
        };
        let sel = match (&m.top, &m.bottom) {
            (Some(t), Some(b)) => Some((t.value, b.value.max(t.value + 4.0))),
            _ => None,
        };
        (Glide { key: key.clone(), hover, sel }, moving)
    });
    if moving {
        window.request_animation_frame();
    }
    g
}

/// Row `i` of a list whose highlights glide ([`glide`]): as [`row`], its hover and (one row
/// selected) its selection drawn by the springs, the parts of them on this row.
pub fn glide_row(g: &Glide, i: usize, selected: bool, active: bool, stripe: bool) -> Stateful<Div> {
    let y0 = i as f32 * ROW_H;
    let key = g.key.clone();
    let mut d = div()
        .id((SharedString::from(format!("{}-row", g.key)), i))
        .relative()
        .w_full()
        .flex()
        .items_center()
        .h(px(ROW_H))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(rgb(pal().text))
        .when(!selected && stripe, |d| d.bg(rgba(pal().stripe)))
        // several selected: each its own
        .when(selected && g.sel.is_none(), |d| d.bg(rgb(if active { pal().accent } else { pal().sel_inactive })))
        .on_hover(move |on, window: &mut Window, _: &mut App| {
            motion(window, &key, |m| {
                if *on {
                    m.hovered = Some(i);
                } else if m.hovered == Some(i) {
                    m.hovered = None;
                }
            });
            window.refresh();
        });
    // the highlights the row under them draws (it paints under the next row's words)
    if let Some((y, a)) = g.hover
        && y >= y0 - 0.5
        && y < y0 + ROW_H - 0.5
    {
        d = d.child(div().absolute().left_0().right_0().top(px(y - y0)).h(px(ROW_H)).rounded(px(6.)).bg(rgba(hover_grey())).opacity(a));
    }
    if let Some((t, b)) = g.sel
        && t >= y0 - 0.5
        && t < y0 + ROW_H - 0.5
    {
        d = d.child(div().absolute().left_0().right_0().top(px(t - y0)).h(px(b - t)).rounded(px(6.)).bg(rgb(if active { pal().accent } else { pal().sel_inactive })));
    }
    d
}

/// The hover's grey: a touch stronger than the theme's control hover, to read on stripes.
fn hover_grey() -> u32 {
    let h = pal().hover;
    let a = (h & 0xff).max(0x0d);
    (h & 0xffffff00) | (a * 2).min(0xff)
}
