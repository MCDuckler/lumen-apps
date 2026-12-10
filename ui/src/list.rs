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
use lumen_motion::{presets, Params, Spring};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Default)]
struct Motion {
    /// The row under the pointer (from the rows' hover).
    hovered: Option<usize>,
    hot_y: Option<Spring>,
    hot_a: Option<Spring>,
    /// The selection's top, the row it heads for, how far it has come in (a jump fades in
    /// where it lands), and the row it left fading out.
    top: Option<Spring>,
    sel: Option<usize>,
    pop: Option<Spring>,
    ghost: Option<(f32, Spring)>,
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
    /// The selection's top and bottom, while one row is selected, and its opacity.
    pub sel: Option<(f32, f32)>,
    pub sel_a: f32,
    /// The row the selection left after a jump: its top and opacity, fading.
    pub ghost: Option<(f32, f32)>,
}

/// A step to a row next door (the arrow keys): a short slide, no stretch.
const SLIDE: Params = Params::new(0.14, 1.0);
/// A jump: the selection comes in where it lands, the old one goes, both quickly.
const POP: Params = Params::new(0.10, 1.0);
const GHOST: Params = Params::new(0.12, 1.0);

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
        // the selection, the way macOS's: to the row next door it slides, short and crisp;
        // farther, it is there at once (fading in) and the row it left lets go of it
        match selected {
            None => {
                m.top = None;
                m.sel = None;
                m.pop = None;
            }
            Some(i) => {
                let t = i as f32 * ROW_H;
                match (&mut m.top, m.sel) {
                    (Some(top), Some(was)) if was != i => {
                        if i.abs_diff(was) <= 2 {
                            top.params = SLIDE;
                            top.target = t;
                        } else {
                            m.ghost = Some((top.value, { let mut g = Spring::new(1.0, GHOST); g.target = 0.0; g }));
                            m.top = Some(Spring::new(t, SLIDE));
                            m.pop = Some({ let mut p = Spring::new(0.35, POP); p.target = 1.0; p });
                        }
                    }
                    (Some(_), Some(_)) => {}
                    _ => m.top = Some(Spring::new(t, SLIDE)),
                }
                m.sel = Some(i);
            }
        }
        if m.ghost.as_ref().is_some_and(|(_, a)| a.settled()) {
            m.ghost = None;
        }
        let mut moving = false;
        for s in [m.hot_y.as_mut(), m.hot_a.as_mut(), m.top.as_mut(), m.pop.as_mut(), m.ghost.as_mut().map(|g| &mut g.1)].into_iter().flatten() {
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
        let sel = m.top.as_ref().map(|t| (t.value, t.value + ROW_H));
        let sel_a = m.pop.as_ref().map_or(1.0, |p| p.value.clamp(0.0, 1.0));
        let ghost = m.ghost.as_ref().map(|(y, a)| (*y, a.value.clamp(0.0, 1.0))).filter(|g| g.1 > 0.02);
        (Glide { key: key.clone(), hover, sel, sel_a, ghost }, moving)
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
    let fill = if active { pal().accent } else { pal().sel_inactive };
    if let Some((y, a)) = g.ghost
        && y >= y0 - 0.5
        && y < y0 + ROW_H - 0.5
    {
        d = d.child(div().absolute().left_0().right_0().top(px(y - y0)).h(px(ROW_H)).rounded(px(6.)).bg(rgb(fill)).opacity(0.4 * a));
    }
    if let Some((t, b)) = g.sel
        && t >= y0 - 0.5
        && t < y0 + ROW_H - 0.5
    {
        // coming in after a jump: a touch inset as well as faint, settling to the row
        let inset = (1.0 - g.sel_a) * 4.0;
        d = d.child(div().absolute().left(px(inset)).right(px(inset)).top(px(t - y0)).h(px(b - t)).rounded(px(6.)).bg(rgb(fill)).opacity(g.sel_a));
    }
    d
}

/// The hover's grey: a touch stronger than the theme's control hover, to read on stripes.
fn hover_grey() -> u32 {
    let h = pal().hover;
    let a = (h & 0xff).max(0x0d);
    (h & 0xffffff00) | (a * 2).min(0xff)
}
