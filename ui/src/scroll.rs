//! Smooth scrolling for GPUI lists, as macOS scrolls:
//!
//! - **Touchpad:** content follows the fingers 1:1 (GPUI triples touchpad deltas; undone here),
//!   and after the fingers lift it keeps gliding with their speed and slows down smoothly
//!   (momentum; Wayland's axis_stop is dropped by GPUI, so a pause in events counts as a lift).
//! - **Mouse wheel:** a notch moves a fixed distance, eased in over ~0.2 s instead of jumping,
//!   and quick notches add up.
//!
//! Put [`smooth`] as an overlay over a scrolling element (a `uniform_list` with
//! `track_scroll`): it takes the wheel events in the capture phase, before the list, and moves
//! the list's [`ScrollHandle`] itself each frame. Programmatic scrolls (scroll to the cursor)
//! still work: they win over a running animation.

use gpui::{canvas, point, prelude::*, px, AnyElement, Bounds, DispatchPhase, Pixels, ScrollDelta, ScrollHandle, ScrollEvent, SharedString, Window};
use std::{cell::RefCell, collections::HashMap, time::Instant};

/// Touchpad: GPUI multiplies Wayland's axis values by 3; content should move a bit faster than
/// the fingers at 1:1 on a high-dpi panel, as macOS's default does.
const TOUCH_GAIN: f32 = 1.4 / 3.0;
/// Mouse wheel: px per line (GPUI reports 3 lines a notch).
const LINE_PX: f32 = 30.0;
/// Wheel easing time constant (s).
const WHEEL_TAU: f32 = 0.065;
/// Momentum: the glide's speed halves about every 0.23 s (iOS's "normal" deceleration).
const FLING_TAU: f32 = 0.33;
/// No touchpad event for this long = the fingers lifted.
const LIFT_GAP: f32 = 0.02;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Idle,
    Touch,
    Fling,
    Wheel,
}

struct State {
    mode: Mode,
    /// Scroll position (px from the top, >= 0) and where a wheel scroll is heading.
    pos: f32,
    target: f32,
    vel: f32,
    /// What we last gave the handle, to notice someone else scrolling.
    applied: Option<f32>,
    last_event: Option<Instant>,
    last_step: Option<Instant>,
    /// Recent touchpad moves (when, px), for the lift speed.
    samples: Vec<(Instant, f32)>,
}

impl Default for State {
    fn default() -> Self {
        State { mode: Mode::Idle, pos: 0.0, target: 0.0, vel: 0.0, applied: None, last_event: None, last_step: None, samples: Vec::new() }
    }
}

thread_local! {
    static STATES: RefCell<HashMap<SharedString, State>> = RefCell::new(HashMap::new());
}

fn with<R>(key: &SharedString, f: impl FnOnce(&mut State) -> R) -> R {
    STATES.with(|s| f(s.borrow_mut().entry(key.clone()).or_default()))
}

/// The smooth-scrolling overlay for the element scrolled by `handle` (see the module docs).
/// `key` names the scroller (one per list).
pub fn smooth(handle: ScrollHandle, key: impl Into<SharedString>) -> AnyElement {
    let key: SharedString = key.into();
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            if step(&key, &handle) {
                window.request_animation_frame();
            }
            let (key, handle) = (key.clone(), handle.clone());
            window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !bounds.contains(&ev.position) {
                    return;
                }
                cx.stop_propagation();
                event(&key, &handle, ev);
                window.refresh();
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

fn max_of(handle: &ScrollHandle) -> f32 {
    f32::from(handle.max_offset().y).max(0.0)
}

fn event(key: &SharedString, handle: &ScrollHandle, ev: &ScrollEvent) {
    let max = max_of(handle);
    let now = Instant::now();
    with(key, |s| {
        sync(s, handle);
        match ev.delta {
            ScrollDelta::Pixels(d) => {
                // Content follows the fingers; a running glide or wheel ease stops.
                let dy = -f32::from(d.y) * TOUCH_GAIN;
                if s.mode != Mode::Touch {
                    s.samples.clear();
                }
                s.mode = Mode::Touch;
                s.pos = (s.pos + dy).clamp(0.0, max);
                s.target = s.pos;
                s.samples.push((now, dy));
                s.samples.retain(|(t, _)| now.duration_since(*t).as_secs_f32() < 0.12);
            }
            ScrollDelta::Lines(l) => {
                let dy = -l.y * LINE_PX;
                if s.mode != Mode::Wheel {
                    s.target = s.pos;
                }
                s.mode = Mode::Wheel;
                s.target = (s.target + dy).clamp(0.0, max);
                if lumen_motion::reduced_motion() {
                    s.pos = s.target;
                }
            }
        }
        s.last_event = Some(now);
    });
    apply(key, handle);
}

/// Takes over the handle's position when someone else moved it (or we are idle).
fn sync(s: &mut State, handle: &ScrollHandle) {
    let actual = -f32::from(handle.offset().y);
    let moved = s.applied.is_none_or(|a| (a - actual).abs() > 1.0);
    if s.mode == Mode::Idle || moved {
        if moved && s.mode != Mode::Idle {
            s.mode = Mode::Idle;
        }
        s.pos = actual;
        s.target = actual;
    }
}

fn apply(key: &SharedString, handle: &ScrollHandle) {
    let pos = with(key, |s| {
        s.applied = Some(s.pos);
        s.pos
    });
    let x = handle.offset().x;
    handle.set_offset(point(x, px(-pos)));
}

/// One frame: advances a glide or wheel ease. True while it still moves.
fn step(key: &SharedString, handle: &ScrollHandle) -> bool {
    let max = max_of(handle);
    let now = Instant::now();
    let moving = with(key, |s| {
        let dt = s.last_step.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.05);
        s.last_step = Some(now);
        sync(s, handle);
        match s.mode {
            Mode::Idle => false,
            Mode::Touch => {
                let quiet = s.last_event.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
                if quiet < LIFT_GAP {
                    return true;
                }
                // Lifted: glide on with the speed of the last ~0.1 s of finger motion.
                let recent: Vec<_> = s.samples.iter().filter(|(t, _)| now.duration_since(*t).as_secs_f32() < 0.1 + LIFT_GAP).collect();
                let v = match (recent.first(), recent.last()) {
                    (Some(a), Some(b)) if recent.len() >= 2 => {
                        let span = b.0.duration_since(a.0).as_secs_f32().max(1.0 / 60.0);
                        recent.iter().skip(1).map(|(_, d)| d).sum::<f32>() / span
                    }
                    _ => 0.0,
                };
                s.samples.clear();
                if v.abs() > 60.0 && !lumen_motion::reduced_motion() {
                    s.vel = v.clamp(-12000.0, 12000.0);
                    s.mode = Mode::Fling;
                    true
                } else {
                    s.mode = Mode::Idle;
                    false
                }
            }
            Mode::Fling => {
                s.pos += s.vel * dt;
                s.vel *= (-dt / FLING_TAU).exp();
                if s.pos <= 0.0 || s.pos >= max || s.vel.abs() < 8.0 {
                    s.pos = s.pos.clamp(0.0, max);
                    s.mode = Mode::Idle;
                }
                s.target = s.pos;
                true
            }
            Mode::Wheel => {
                s.pos += (s.target - s.pos) * (1.0 - (-dt / WHEEL_TAU).exp());
                if (s.target - s.pos).abs() < 0.5 {
                    s.pos = s.target;
                    s.mode = Mode::Idle;
                }
                true
            }
        }
    });
    if moving {
        apply(key, handle);
    }
    if log() {
        let (m, p) = with(key, |s| (s.mode, s.pos));
        eprintln!("scroll {key} t={:.3} {m:?} pos={p:.1}", t0().elapsed().as_secs_f64());
    }
    moving
}

/// LUMEN_UI_SCROLL_LOG: each frame's position on stderr (motion tests).
fn log() -> bool {
    use std::sync::OnceLock;
    static L: OnceLock<bool> = OnceLock::new();
    *L.get_or_init(|| std::env::var_os("LUMEN_UI_SCROLL_LOG").is_some())
}

fn t0() -> Instant {
    use std::sync::OnceLock;
    static T: OnceLock<Instant> = OnceLock::new();
    *T.get_or_init(Instant::now)
}
