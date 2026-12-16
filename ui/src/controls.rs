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
    segmented_core(id, symbols.iter().map(|s| Seg::Symbol(s)).collect(), SEG_W, selected, on_select, window)
}

/// [`segmented`] with words for segments (a view switcher: "Decks · Board · Show"), each
/// `seg_w` wide.
pub fn segmented_text(
    id: impl Into<SharedString>,
    labels: &[&str],
    seg_w: f32,
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &Window,
) -> Stateful<Div> {
    segmented_core(id, labels.iter().map(|s| Seg::Text(SharedString::from(s.to_string()))).collect(), seg_w, selected, on_select, window)
}

enum Seg {
    Symbol(&'static str),
    Text(SharedString),
}

fn segmented_core(
    id: impl Into<SharedString>,
    labels: Vec<Seg>,
    seg_w: f32,
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &Window,
) -> Stateful<Div> {
    let key: SharedString = id.into();
    let lens_key: SharedString = format!("{key}/lens").into();
    let n = labels.len().max(1);
    let on_select = std::rc::Rc::new(on_select);
    // Where the lens should be: the selection, or under the pointer while dragged.
    let (left, right, held) = interact::with(window, &key, |c| {
        let target = match (c.pressed, c.press_at, c.drag_at, c.bounds) {
            (true, Some(p0), Some(p), Some(b)) if (f32::from(p.x - p0.x)).abs() > 3.0 => {
                // Past the ends the lens follows less and less (rubber band), out of the track.
                let raw = (f32::from(p.x - b.origin.x) - SEG_PAD) / seg_w - 0.5;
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
    let x0 = SEG_PAD + left.min(right) * seg_w - gw / 2.0;
    let w = (right - left).abs() * seg_w + seg_w + gw;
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
    for (i, s) in labels.into_iter().enumerate() {
        let ink = if i == selected { pal().text } else { pal().text_dim };
        let inner = match s {
            Seg::Symbol(name) => symbol(name, 16., ink),
            Seg::Text(t) => div().text_size(px(12.)).font_weight(if i == selected { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL }).text_color(rgb(ink)).child(t).into_any_element(),
        };
        row = row.child(div().w(px(seg_w)).h(px(26.)).flex().items_center().justify_center().child(inner));
    }
    // A release picks the segment under the pointer (a click, or the end of a drag).
    let k = key.clone();
    let row = row.on_mouse_up(MouseButton::Left, move |ev: &gpui::MouseUpEvent, window, cx| {
        let b = interact::with(window, &k, |c| c.bounds);
        if let Some(b) = b {
            let i = ((f32::from(ev.position.x - b.origin.x) - SEG_PAD) / seg_w).floor().clamp(0.0, n as f32 - 1.0) as usize;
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
/// popover under the pointer (lines split on '\n'). It clears the pointer by a cursor's
/// height (GPUI puts it 1 px off), above or below, so it does not cover the control hovered,
/// and the glass of controls it does cover is left out meanwhile (`glass::occluder`):
/// Lumen draws that glass above everything the app paints.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        // Transparent above and below: GPUI flips a tip above the pointer near the window's
        // foot, so the gap must be on both sides.
        div().py(px(TIP_GAP)).child(
        div()
            .relative()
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
            .child(glass::occluder()),
        )
    }
}

/// How far a tip's box stays from the pointer: about a cursor's height.
const TIP_GAP: f32 = 18.;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| -> u32 {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Steps control `key`'s springs every frame it is painted (for controls whose glass comes
/// and goes, so `glass::region_live` is not always there to do it).
fn driver(key: SharedString) -> AnyElement {
    gpui::canvas(|_, _, _| (), move |bounds, _, window: &mut Window, _| {
        interact::step(window, &key, bounds);
    })
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

const SW_W: f32 = 40.;
const SW_H: f32 = 24.;
const SW_KW: f32 = 24.;
const SW_KH: f32 = 20.;

thread_local! {
    /// Switches being held: where the press started and where the pointer is (window x), and
    /// whether it moved far enough to be a drag.
    static SWITCH_DRAG: std::cell::RefCell<std::collections::HashMap<SharedString, (f32, f32, bool)>> = Default::default();
}

/// A Tahoe switch: an accent track (grey off) and a white knob that, held, swells into a
/// clear Lumen glass lens over the track, and slides across stretching as it goes (leading
/// edge first, as the segmented lens). As MacShell's LiquidSwitch and macOS: a click flips it;
/// held, the knob follows the pointer (the track colour with it) and settles on the side it is
/// let go nearer to. `on_change` gets the new value when it changes.
pub fn switch(id: impl Into<SharedString>, on: bool, window: &Window, on_change: impl Fn(bool, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let key: SharedString = id.into();
    let lens_key: SharedString = format!("{key}/lens").into();
    let travel = SW_W - SW_KW - 4.0;
    // Dragged: the knob's place under the pointer (0..1), else none.
    let dragged = SWITCH_DRAG.with(|d| d.borrow().get(&key).copied()).filter(|d| d.2).and_then(|(_, x, _)| {
        let b = interact::with(window, &key, |c| c.bounds)?;
        Some(((x - f32::from(b.origin.x) - 2.0 - SW_KW / 2.0) / travel).clamp(0.0, 1.0))
    });
    let (l, r, held, tint) = interact::with(window, &key, |c| {
        let t = if on { 1.0 } else { 0.0 };
        if let Some(p) = dragged {
            // Under the finger: no lag, no stretch; let go, the springs carry on from here.
            for name in ["l", "r", "tint"] {
                c.spring(name, p, presets::RELEASE);
                if let Some(s) = c.extra.get_mut(name) {
                    s.value = p;
                    s.velocity = 0.0;
                }
            }
        }
        let up = t >= c.peek("l").unwrap_or(t);
        let (lead, trail) = (presets::LENS_LEAD, presets::LENS_TRAIL);
        let l = c.spring("l", dragged.unwrap_or(t), if up { trail } else { lead });
        let r = c.spring("r", dragged.unwrap_or(t), if up { lead } else { trail });
        let h = c.spring("held", if c.pressed { 1.0 } else { 0.0 }, if c.pressed { presets::PRESS } else { presets::RELEASE });
        let tint = c.spring("tint", dragged.unwrap_or(t), presets::RELEASE);
        (l, r, h.max(0.0), tint.clamp(0.0, 1.0))
    });
    let (gw, gh) = (10.0 * held, 8.0 * held);
    let x0 = 2.0 + l.min(r) * travel - gw / 2.0;
    let w = SW_KW + (r - l).abs() * travel + gw;
    let h = SW_KH + gh;
    let off = if pal().dark { 0x3a3a3e } else { 0xe1e1e6 };
    let glassy = glass::available();
    let knob = div()
        .absolute()
        .left(px(x0))
        .top(px((SW_H - h) / 2.0))
        .w(px(w))
        .h(px(h))
        .rounded_full()
        // solid white at rest; held, the white melts into glass (without Lumen it stays)
        .bg(gpui::rgba(0xffffff00 | ((if glassy { 1.0 - 0.9 * held } else { 1.0 }) * 255.0) as u32))
        .when(held < 0.5, |d| d.shadow_sm())
        .when(glassy && held > 0.02, |d| d.child(glass::region_live(h / 2.0, glass::Material::Control, lens_key)));
    // While held: follow the pointer anywhere in the window, decide on release (anywhere).
    let on_change = std::rc::Rc::new(on_change);
    let k1 = key.clone();
    let follow = gpui::canvas(|_, _, _| (), move |bounds, _, window: &mut Window, _| {
        interact::step(window, &k1, bounds);
        if !SWITCH_DRAG.with(|d| d.borrow().contains_key(&k1)) {
            return;
        }
        let k = k1.clone();
        window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, _| {
            if phase != gpui::DispatchPhase::Capture {
                return;
            }
            let x = f32::from(ev.position.x);
            let moved = SWITCH_DRAG.with(|d| {
                let mut d = d.borrow_mut();
                let Some(e) = d.get_mut(&k) else { return false };
                e.1 = x;
                e.2 |= (x - e.0).abs() > 4.0;
                e.2
            });
            if moved {
                window.refresh();
            }
        });
        let k = k1.clone();
        let f = on_change.clone();
        window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
            if phase != gpui::DispatchPhase::Capture || ev.button != gpui::MouseButton::Left {
                return;
            }
            let Some((_, x, dragging)) = SWITCH_DRAG.with(|d| d.borrow_mut().remove(&k)) else { return };
            let v = if dragging {
                let b = interact::with(window, &k, |c| c.bounds);
                b.is_some_and(|b| x - f32::from(b.origin.x) > SW_W / 2.0)
            } else {
                !on
            };
            if v != on {
                f(v, window, cx);
            }
            window.refresh();
        });
    })
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let k2 = key.clone();
    let d = div()
        .id(key.clone())
        .relative()
        .flex_none()
        .w(px(SW_W))
        .h(px(SW_H))
        .rounded_full()
        .cursor_pointer()
        .bg(rgb(mix(off, pal().accent, tint)))
        .child(follow)
        .child(knob);
    // After attach: GPUI runs an element's mouse listeners last-added first, and attach's
    // press stops propagation (it would swallow this one, and the switch never flipped).
    interact::attach(d, key).on_mouse_down(gpui::MouseButton::Left, move |ev: &gpui::MouseDownEvent, window, _| {
        let x = f32::from(ev.position.x);
        SWITCH_DRAG.with(|d| d.borrow_mut().insert(k2.clone(), (x, x, false)));
        window.refresh();
    })
}

/// A Tahoe slider: a thin track filled with the accent up to `value` (0..1) and a white
/// pill knob that turns into a Lumen glass lens while held and dragged. `on_change` gets the
/// new value as the knob is pressed and dragged (anywhere in the window once held).
pub fn slider(id: impl Into<SharedString>, value: f32, width: f32, window: &Window, on_change: impl Fn(f32, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    const KW: f32 = 22.;
    const KH: f32 = 14.;
    const H: f32 = 24.;
    let key: SharedString = id.into();
    let lens_key: SharedString = format!("{key}/lens").into();
    let on_change = std::rc::Rc::new(on_change);
    let value = value.clamp(0.0, 1.0);
    let held = interact::with(window, &key, |c| c.spring("held", if c.pressed { 1.0 } else { 0.0 }, if c.pressed { presets::PRESS } else { presets::RELEASE })).max(0.0);
    let travel = width - KW;
    let (gw, gh) = (12.0 * held, 10.0 * held);
    let (kw, kh) = (KW + gw, KH + gh);
    let cx0 = KW / 2.0 + value * travel;
    let glassy = glass::available();
    let pick = |x: f32, b: gpui::Bounds<gpui::Pixels>| ((x - f32::from(b.origin.x) - KW / 2.0) / (f32::from(b.size.width) - KW)).clamp(0.0, 1.0);
    // pressed: the value jumps under the pointer; held: it follows anywhere in the window
    let (k1, k2, c1, c2) = (key.clone(), key.clone(), on_change.clone(), on_change.clone());
    let follow = gpui::canvas(|_, _, _| (), move |bounds, _, window: &mut Window, _| {
        interact::step(window, &k1, bounds);
        if interact::pressed(window, &k1) {
            let k = k1.clone();
            let f = c1.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble && interact::pressed(window, &k) {
                    if let Some(b) = interact::with(window, &k, |c| c.bounds) {
                        f(pick(f32::from(ev.position.x), b), window, cx);
                    }
                }
            });
        }
    })
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let knob = div()
        .absolute()
        .left(px(cx0 - kw / 2.0))
        .top(px((H - kh) / 2.0))
        .w(px(kw))
        .h(px(kh))
        .rounded_full()
        .bg(gpui::rgba(0xffffff00 | ((if glassy { 1.0 - 0.9 * held } else { 1.0 }) * 255.0) as u32))
        .when(held < 0.5, |d| d.shadow_sm().border_1().border_color(rgba(pal().hairline)))
        .when(glassy && held > 0.02, |d| d.child(glass::region_live(kh / 2.0, glass::Material::Control, lens_key)));
    let track_bg = if pal().dark { 0x48484c } else { 0xd8d8de };
    let d = div()
        .id(key.clone())
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(H))
        .cursor_pointer()
        .child(div().absolute().left(px(KW / 2.0 - 2.0)).right(px(KW / 2.0 - 2.0)).top(px(H / 2.0 - 2.0)).h(px(4.)).rounded_full().bg(rgb(track_bg)))
        .child(div().absolute().left(px(KW / 2.0 - 2.0)).top(px(H / 2.0 - 2.0)).w(px(value * travel + 4.0)).h(px(4.)).rounded_full().bg(rgb(pal().accent)))
        .child(follow)
        .child(knob)
        .capture_any_mouse_down(move |ev, window, cx| {
            if ev.button == MouseButton::Left {
                if let Some(b) = interact::with(window, &k2, |c| c.bounds) {
                    c2(pick(f32::from(ev.position.x), b), window, cx);
                }
            }
        });
    interact::attach(d, key)
}

/// A glass push button with a text label (and an optional leading symbol), 28 px tall.
pub fn button(id: impl Into<SharedString>, symbol_name: Option<&str>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    capsule(id)
        .h(px(28.))
        .px(px(13.))
        .gap(px(6.))
        .cursor_pointer()
        .children(symbol_name.map(|s| symbol(s, 14., pal().text)))
        .child(div().text_size(px(13.)).text_color(rgb(pal().text)).child(label))
}

/// The prominent button of a group (Play, Done): accent glass, white label.
pub fn button_prominent(id: impl Into<SharedString>, symbol_name: Option<&str>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    capsule(id)
        .h(px(28.))
        .px(px(14.))
        .gap(px(6.))
        .cursor_pointer()
        .bg(rgb(pal().accent))
        .children(symbol_name.map(|s| symbol(s, 14., 0xffffff)))
        .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(0xffffff)).child(label))
}

/// A round glass button with one symbol (transport, a toolbar action), `size` px across.
pub fn round_button(id: impl Into<SharedString>, symbol_name: &str, size: f32, symbol_size: f32) -> Stateful<Div> {
    let key: SharedString = id.into();
    let d = div()
        .id(key.clone())
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .when(!glass::available(), |d| d.bg(rgba(pal().capsule)).border_1().border_color(rgba(pal().hairline)))
        .child(glass::region_live(size / 2.0, glass::Material::Control, key.clone()))
        .child(symbol(symbol_name, symbol_size, pal().text));
    interact::attach(d, key)
}

/// A pop-up button (a choice of several): the chosen one and an up-down chevron in glass.
/// Open a [`crate::menu`] from its `.on_click` with the choices (the chosen one checked).
pub fn popup_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    capsule(id)
        .h(px(26.))
        .pl(px(12.))
        .pr(px(8.))
        .gap(px(6.))
        .cursor_pointer()
        .child(div().text_size(px(13.)).text_color(rgb(pal().text)).child(label))
        .child(symbol("go-down", 12., pal().text_dim))
}

/// An activity spinner: 8 dots round a circle, the bright one going round (~1 turn/s).
/// Animates from the clock and asks for the next frame, so it only costs while it's shown.
pub fn spinner(size: f32, color: u32, window: &Window) -> AnyElement {
    window.request_animation_frame();
    spinner_frame(size, color)
}

/// [`spinner`] as it is now, without asking for the next frame (the caller does, once, for
/// many spinners).
pub fn spinner_frame(size: f32, color: u32) -> AnyElement {
    use std::sync::OnceLock;
    use std::time::Instant;
    static T0: OnceLock<Instant> = OnceLock::new();
    let phase = T0.get_or_init(Instant::now).elapsed().as_secs_f32() % 1.0;
    let dot = (size * 0.2).max(2.0);
    let r = (size - dot) / 2.0;
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .children((0..8).map(|i| {
            let a = i as f32 / 8.0;
            let ang = a * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            // brightness falls off behind the leading dot
            let lag = (phase - a).rem_euclid(1.0);
            let alpha = 0.18 + 0.82 * (1.0 - lag).powi(3);
            div()
                .absolute()
                .left(px(r + r * ang.cos()))
                .top(px(r + r * ang.sin()))
                .size(px(dot))
                .rounded_full()
                .bg(rgb(color))
                .opacity(alpha)
        }))
        .into_any_element()
}
