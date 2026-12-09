//! Interactive glass controls (macOS Tahoe): hover brightens the glass and turns its rim toward
//! the pointer, pressing makes it grow, glow from the press point and bulge, releasing springs
//! back with one bounce. Lumen draws the light (lumen_glass_v1 v7 `set_region_state`); the
//! control animates the numbers with lumen-motion springs.
//!
//! State lives here per (window, control key). Event handlers ([`attach`]) record hover and
//! press; the control's glass region steps the springs while it paints ([`step`]) and asks for
//! another frame only while something still moves.

use gpui::{prelude::*, Bounds, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, SharedString, Stateful, Div, Window, WindowId};
use lumen_motion::{presets, Params, Spring};
use std::{cell::RefCell, collections::HashMap, time::Instant};

const SHIMMER_T: f32 = 0.55;

pub struct Ctl {
    hover: Spring,
    press: Spring,
    lx: Spring,
    ly: Spring,
    pub pressed: bool,
    /// Where the press started (window px) and where the pointer is now while held.
    pub press_at: Option<gpui::Point<Pixels>>,
    pub drag_at: Option<gpui::Point<Pixels>>,
    last: Option<Instant>,
    pub bounds: Option<Bounds<Pixels>>,
    /// Extra springs a control keeps (segment lens edges...).
    pub extra: HashMap<&'static str, Spring>,
    /// Glass group (lumen_glass_v1 v8): controls in the same non-zero group melt together.
    pub group: u32,
    /// When the last press was let go (the rim shimmer runs from then).
    released: Option<Instant>,
}

impl Ctl {
    fn new() -> Ctl {
        Ctl {
            hover: Spring::new(0.0, presets::HOVER),
            press: Spring::new(0.0, presets::PRESS),
            lx: Spring::new(0.0, presets::POINTER),
            ly: Spring::new(0.0, presets::POINTER),
            pressed: false,
            press_at: None,
            drag_at: None,
            last: None,
            bounds: None,
            extra: HashMap::new(),
            group: 0,
            released: None,
        }
    }

    /// A control's own spring `name` heading for `target` (created there) with `params`.
    pub fn spring(&mut self, name: &'static str, target: f32, params: Params) -> f32 {
        let s = self.extra.entry(name).or_insert_with(|| Spring::new(target, params));
        s.target = target;
        s.params = params;
        s.value
    }

    pub fn peek(&self, name: &'static str) -> Option<f32> {
        self.extra.get(name).map(|s| s.value)
    }
}

/// One frame of a control's interaction, as the glass wants it.
#[derive(Clone, Copy, Default, Debug)]
pub struct Frame {
    pub hover: f32,
    pub press: f32,
    /// Light point relative to the control's top-left corner (logical px).
    pub light: (f32, f32),
    /// Release shimmer progress 0..1 (0 = none).
    pub shimmer: f32,
}

thread_local! {
    static CTLS: RefCell<HashMap<(WindowId, SharedString), Ctl>> = RefCell::new(HashMap::new());
}

fn wid(window: &Window) -> WindowId {
    Window::window_handle(window).window_id()
}

/// Runs `f` on control `key`'s state (created idle).
pub fn with<R>(window: &Window, key: &SharedString, f: impl FnOnce(&mut Ctl) -> R) -> R {
    CTLS.with(|c| f(c.borrow_mut().entry((wid(window), key.clone())).or_insert_with(Ctl::new)))
}

/// Gives `d` the handlers that drive control `key`: hover and pointer movement redraw, a left
/// press starts the press (light at the press point), a release anywhere ends it.
pub fn attach(d: Stateful<Div>, key: SharedString) -> Stateful<Div> {
    let (k1, k2, k3, k4) = (key.clone(), key.clone(), key.clone(), key);
    d.on_hover(|_, window, _| window.refresh())
        .on_mouse_move(move |ev, window, _| {
            with(window, &k1, |c| {
                if c.pressed {
                    c.drag_at = Some(ev.position);
                }
            });
            window.refresh();
        })
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            // A control is not part of the window-drag area it sits in (the toolbar).
            cx.stop_propagation();
            with(window, &k2, |c| {
                c.pressed = true;
                c.press_at = Some(ev.position);
                c.drag_at = Some(ev.position);
                if let Some(b) = c.bounds {
                    // The light jumps to the press point (the glow starts where you pressed).
                    c.lx.value = f32::from(ev.position.x - b.origin.x);
                    c.ly.value = f32::from(ev.position.y - b.origin.y);
                    c.lx.target = c.lx.value;
                    c.ly.target = c.ly.value;
                }
            });
            window.refresh();
        })
        .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, window, _| release(window, &k3))
        .on_mouse_up_out(MouseButton::Left, move |_: &MouseUpEvent, window, _| release(window, &k4))
}

fn release(window: &mut Window, key: &SharedString) {
    with(window, key, |c| {
        if c.pressed {
            c.released = Some(Instant::now());
        }
        c.pressed = false;
        c.press_at = None;
        c.drag_at = None;
    });
    window.refresh();
}

/// Steps control `key`'s springs to now (call once per frame, from its paint) for a control
/// at `bounds`; requests the next frame while anything moves.
pub fn step(window: &mut Window, key: &SharedString, bounds: Bounds<Pixels>) -> Frame {
    let mouse = window.mouse_position();
    let inside = bounds.contains(&mouse);
    let (frame, moving) = with(window, key, |c| {
        c.bounds = Some(bounds);
        let now = Instant::now();
        let dt = c.last.map_or(0.0, |l| (now - l).as_secs_f32());
        c.last = Some(now);
        c.hover.target = if inside || c.pressed { 1.0 } else { 0.0 };
        // Down quickly, back up with a bounce.
        c.press.params = if c.pressed { presets::PRESS } else { presets::RELEASE };
        c.press.target = if c.pressed { 1.0 } else { 0.0 };
        if inside || c.pressed {
            c.lx.target = f32::from(mouse.x - bounds.origin.x);
            c.ly.target = f32::from(mouse.y - bounds.origin.y);
        }
        // Values read while rendering were stepped after: a step that changed anything (even
        // one that snapped to rest, as with reduced motion) needs one more frame to be seen.
        let mut changed = false;
        for s in [&mut c.hover, &mut c.press, &mut c.lx, &mut c.ly].into_iter().chain(c.extra.values_mut()) {
            let before = s.value;
            s.step(dt);
            changed |= s.value != before;
        }
        // The shimmer: 0.55 s, easing out, from the release.
        let shimmer = match c.released.map(|r| r.elapsed().as_secs_f32() / SHIMMER_T) {
            Some(u) if u < 1.0 && !lumen_motion::reduced_motion() => 1.0 - (1.0 - u) * (1.0 - u),
            _ => {
                c.released = None;
                0.0
            }
        };
        changed |= shimmer > 0.0;
        let moving = changed || !(c.hover.settled() && c.press.settled() && c.lx.settled() && c.ly.settled() && c.extra.values().all(Spring::settled));
        (Frame { hover: c.hover.value.clamp(0.0, 1.0), press: c.press.value.max(0.0), light: (c.lx.value, c.ly.value), shimmer }, moving)
    });
    if moving {
        window.request_animation_frame();
    }
    frame
}

/// A free-standing spring `key` heading for `target`, stepped to now (for things that are not
/// glass controls: overlays, cards). Asks for frames while it moves.
pub fn animate(window: &Window, key: &SharedString, target: f32, params: Params) -> f32 {
    let (v, moving) = with(window, key, |c| {
        let now = Instant::now();
        let dt = c.last.map_or(0.0, |l| (now - l).as_secs_f32());
        c.last = Some(now);
        let s = c.extra.entry("v").or_insert_with(|| Spring::new(0.0, params));
        s.target = target;
        s.params = params;
        s.step(dt);
        (s.value, !s.settled())
    });
    if moving {
        window.request_animation_frame();
    } else {
        // Idle: the next start must not count the pause as a frame.
        with(window, key, |c| c.last = None);
    }
    v
}

/// Whether control `key` is held right now.
pub fn pressed(window: &Window, key: &SharedString) -> bool {
    CTLS.with(|c| c.borrow().get(&(wid(window), key.clone())).is_some_and(|c| c.pressed))
}

/// Control `key`'s values now, without stepping (for layout during render).
pub fn current(window: &Window, key: &SharedString) -> Frame {
    CTLS.with(|c| {
        c.borrow().get(&(wid(window), key.clone())).map_or(Frame::default(), |c| Frame {
            hover: c.hover.value.clamp(0.0, 1.0),
            press: c.press.value.max(0.0),
            light: (c.lx.value, c.ly.value),
            shimmer: 0.0,
        })
    })
}
