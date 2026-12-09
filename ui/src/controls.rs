//! Small controls: toolbar capsules and their buttons, tinted symbols, icons, placeholders.

use crate::{glass, icons, interact, theme::*};
use gpui::{div, img, prelude::*, px, rgb, rgba, svg, AnyElement, App, Div, MouseButton, SharedString, Stateful, Window};
use lumen_motion::presets;
use std::path::PathBuf;

/// A themed symbolic icon (`name` without "-symbolic") tinted with `color`.
pub fn symbol(name: &str, size: f32, color: u32) -> AnyElement {
    match icons::themed(&format!("{name}-symbolic"), size as u16) {
        Some(p) => svg().path(p).size(px(size)).text_color(rgb(color)).into_any_element(),
        None => div().size(px(size)).into_any_element(),
    }
}

/// A full-colour icon file; a soft square when there is none.
pub fn icon(path: Option<PathBuf>, size: f32) -> AnyElement {
    match path {
        Some(p) => img(p).size(px(size)).into_any_element(),
        None => div().size(px(size)).rounded(px(size / 6.)).bg(rgba(pal().placeholder)).into_any_element(),
    }
}

/// A Tahoe toolbar capsule holding capsule buttons: real Lumen control glass (drawn over the
/// app, refracting what lies under it) that responds to the pointer (see [`crate::interact`]);
/// without Lumen, a soft fill and hairline. `id` names the control (its interaction state).
pub fn capsule(id: impl Into<SharedString>) -> Stateful<Div> {
    const H: f32 = 32.;
    let key: SharedString = id.into();
    let d = div()
        .id(key.clone())
        .relative()
        .flex()
        .items_center()
        .h(px(H))
        .px(px(5.))
        .gap(px(0.))
        .rounded_full()
        .when(!glass::available(), |d| d.bg(rgba(pal().capsule)).border_1().border_color(rgba(pal().hairline)))
        .child(glass::region_live(H / 2., glass::Material::Control, key.clone()));
    interact::attach(d, key)
}

/// A button inside a capsule showing a symbol; `on` marks the chosen one of a segmented group.
pub fn capsule_button(id: &'static str, symbol_name: &str, enabled: bool, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(SEG_W))
        .h(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(on, |d| d.bg(rgba(pal().pressed)))
        .child(symbol(symbol_name, 16., if enabled { pal().text } else { pal().text_disabled }))
}

const SEG_W: f32 = 34.;
const SEG_PAD: f32 = 5.;

/// A segmented control (the icons/list switcher): a capsule whose selection is its own glass
/// lens. Clicking a segment slides the lens there, stretching as it goes (leading edge ahead,
/// trailing edge behind); pressing grows it into a clear lens; dragging moves it with the
/// pointer and it settles on the nearest segment when let go.
pub fn segmented(
    id: impl Into<SharedString>,
    symbols: &[&'static str],
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &Window,
) -> Stateful<Div> {
    let key: SharedString = id.into();
    let lens_key: SharedString = format!("{key}/lens").into();
    let n = symbols.len().max(1);
    let on_select = std::rc::Rc::new(on_select);
    // Where the lens should be: the selection, or under the pointer while dragged.
    let (left, right, held) = interact::with(window, &key, |c| {
        let target = match (c.pressed, c.press_at, c.drag_at, c.bounds) {
            (true, Some(p0), Some(p), Some(b)) if (f32::from(p.x - p0.x)).abs() > 3.0 => {
                // Past the ends the lens follows less and less (rubber band), out of the track.
                let raw = (f32::from(p.x - b.origin.x) - SEG_PAD) / SEG_W - 0.5;
                let hi = n as f32 - 1.0;
                if raw < 0.0 { -0.7 * (raw / 0.7).tanh().abs() } else if raw > hi { hi + 0.7 * ((raw - hi) / 0.7).tanh() } else { raw }
            }
            _ => selected as f32,
        };
        let cur = c.peek("l").unwrap_or(target);
        let up = target >= cur;
        let (lead, trail) = (presets::LENS_LEAD, presets::LENS_TRAIL);
        let l = c.spring("l", target, if up { trail } else { lead });
        let r = c.spring("r", target, if up { lead } else { trail });
        let h = c.spring("held", if c.pressed { 1.0 } else { 0.0 }, if c.pressed { presets::PRESS } else { presets::RELEASE });
        (l, r, h)
    });
    // Out past an end, the lens melts out of the track (one piece of glass with a liquid neck)
    // instead of a lens sitting on it.
    let out = (-left.min(right)).max(left.max(right) - (n as f32 - 1.0));
    let group = if out > 0.12 { 1 } else { 0 };
    interact::with(window, &key, |c| c.group = group);
    interact::with(window, &lens_key, |c| c.group = group);
    let (gw, gh) = (8.0 * held, 4.0 * held);
    let x0 = SEG_PAD + left.min(right) * SEG_W - gw / 2.0;
    let w = (right - left).abs() * SEG_W + SEG_W + gw;
    let lens = div()
        .absolute()
        .left(px(x0))
        .top(px(3.0 - gh / 2.0))
        .w(px(w))
        .h(px(26.0 + gh))
        .rounded_full()
        .when(!glass::available(), |d| d.bg(rgba(pal().pressed)))
        .child(glass::region_live((26.0 + gh) / 2.0, glass::Material::Control, lens_key));
    let mut row = div()
        .id(key.clone())
        .relative()
        .flex()
        .items_center()
        .h(px(32.))
        .px(px(SEG_PAD))
        .rounded_full()
        .when(!glass::available(), |d| d.bg(rgba(pal().capsule)).border_1().border_color(rgba(pal().hairline)))
        .child(glass::region_live(16.0, glass::Material::Control, key.clone()))
        .child(lens);
    for (i, s) in symbols.iter().enumerate() {
        row = row.child(
            div()
                .w(px(SEG_W))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .child(symbol(s, 16., if i == selected { pal().text } else { pal().text_dim })),
        );
    }
    // A release picks the segment under the pointer (a click, or the end of a drag).
    let k = key.clone();
    let row = row.on_mouse_up(MouseButton::Left, move |ev: &gpui::MouseUpEvent, window, cx| {
        let b = interact::with(window, &k, |c| c.bounds);
        if let Some(b) = b {
            let i = ((f32::from(ev.position.x - b.origin.x) - SEG_PAD) / SEG_W).floor().clamp(0.0, n as f32 - 1.0) as usize;
            on_select(i, window, cx);
        }
    });
    interact::attach(row, key)
}

/// Centred dim text filling its parent (empty folder, errors).
pub fn placeholder(text: impl Into<gpui::SharedString>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .text_color(rgb(pal().text_dim))
        .child(text.into())
        .into_any_element()
}

/// A hover tip's words, for `.tooltip(tip("…"))` on an element with an id: a small solid
/// popover under the pointer (lines split on '\n').
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(360.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(7.))
            .bg(rgba(pal().menu_solid))
            .border_1()
            .border_color(rgba(pal().separator))
            .shadow_md()
            .text_size(px(11.5))
            .text_color(rgb(pal().text))
            .flex()
            .flex_col()
            .children(self.0.split('\n').map(|l| div().child(SharedString::from(l.to_string()))).collect::<Vec<_>>())
    }
}
