//! Real Liquid Glass from Lumen for controls drawn by GPUI.
//!
//! Elements register where they are painted (`region`), a `layer` element painted last sends the
//! frame's set to Lumen as lumen_glass_v1 `control` regions on GPUI's own wl_surface. Lumen draws
//! that glass on top of the surface, refracting what the app drew under it, clear in the middle.
//! Regions are double-buffered and sent before GPUI commits the frame, so they move with it.
//!
//! The protocol objects live on a second wayland-client connection sharing GPUI's wl_display
//! (they must be on the surface's display). Without Lumen (no lumen_glass_manager_v1 v6) nothing
//! is sent and `available()` stays false: controls then draw a solid look of their own.

pub use lumen_protocols::client::lumen_glass_v1::Material;
use gpui::{canvas, prelude::*, AnyElement, Bounds, Pixels, Window, WindowId};
use lumen_protocols::client::{
    lumen_glass_manager_v1::LumenGlassManagerV1,
    lumen_glass_v1::{self, LumenGlassV1},
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::{cell::RefCell, collections::HashMap};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_surface::WlSurface},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};

/// Lumen's version with the `control` material.
const VERSION: u32 = 6;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: u32,
    material: Material,
    /// v7 set_region_state: hover, press (0..1), light point (logical px from the corner).
    interact: Option<[f32; 4]>,
    /// v8 set_region_group (0 = none).
    group: u32,
    /// v8 set_region_shimmer progress (0 = none).
    shimmer: f32,
}

struct Attached {
    conn: Connection,
    queue: EventQueue<State>,
    glass: LumenGlassV1,
    sent: Vec<Rect>,
}

#[derive(Default)]
struct PerWindow {
    /// None until tried; Some(None) = no Lumen glass here.
    attached: Option<Option<Attached>>,
    /// This frame's regions, each with its place in paint order (see `next_seq`).
    frame: Vec<(u32, Rect)>,
    /// This frame's overlays (tooltips, popovers, sheets): place in paint order and
    /// left, top, right, bottom.
    occluders: Vec<(u32, [f32; 4])>,
    /// Counts this frame's regions and occluders in prepaint, which runs in paint order for
    /// the whole frame (tree, deferred draws, tooltip) before anything is painted.
    seq: u32,
}

/// The next place in this frame's paint order (called in prepaint).
fn next_seq(window: &Window) -> u32 {
    WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        let pw = w.entry(Window::window_handle(window).window_id()).or_default();
        // A window without a `layer` never flushes: don't let its frames pile up.
        if pw.seq >= 20_000 {
            pw.seq = 0;
            pw.frame.clear();
            pw.occluders.clear();
        }
        pw.seq += 1;
        pw.seq
    })
}

fn push(window: &Window, seq: u32, r: Rect) {
    WINDOWS.with(|w| w.borrow_mut().entry(Window::window_handle(window).window_id()).or_default().frame.push((seq, r)));
}

thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, PerWindow>> = RefCell::new(HashMap::new());
    /// Lumen's glass is attached (known after the first frame).
    static AVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether attaching was tried yet.
    static TRIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

use super::Mode;

/// Whether control glass is drawn for this app: Lumen's, or painted by the app where there is
/// no Lumen (known after its first frame; until then controls draw their solid look).
pub fn available() -> bool {
    on_lumen() || painted()
}

/// Whether Lumen draws glass for this app (controls, and behind menus).
pub fn on_lumen() -> bool {
    AVAILABLE.with(|a| a.get()) && matches!(super::mode(), Mode::Auto | Mode::Lumen)
}

/// Whether the app paints control glass itself: asked for, or no Lumen here.
fn painted() -> bool {
    match super::mode() {
        Mode::Painted => true,
        Mode::Auto => TRIED.with(|t| t.get()) && !AVAILABLE.with(|a| a.get()),
        Mode::Lumen | Mode::Solid => false,
    }
}

/// An invisible element filling its parent that registers the parent's bounds as control
/// glass with corner `radius` (logical px). Put it inside a `.relative()` control.
pub fn region(radius: f32) -> AnyElement {
    region_of(radius, Material::Control)
}

/// Like [`region`] with another material: `Material::Slab` behind a menu window (Lumen draws
/// it under the surface, frosted from what is below, the parent window included).
pub fn region_of(radius: f32, material: Material) -> AnyElement {
    canvas(
        |_, window: &mut Window, _| next_seq(window),
        move |bounds: Bounds<Pixels>, seq, window: &mut Window, _| {
            let Some((x, y, w, h, radius)) = clipped(window, f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height), radius) else { return };
            push(window, seq, Rect { x, y, w, h, radius, material, interact: None, group: 0, shimmer: 0.0 });
        },
    )
    // Pinned to the corner: an absolute child without an inset starts after the parent's
    // padding, which shifted every capsule's glass right by its padding.
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// The glass of interactive control `key` (see [`crate::interact`]): like [`region_of`], and
/// each frame it steps the control's springs, grows a little while pressed (2 px a side) and
/// tells Lumen where the pointer light is. Without Lumen glass it paints a soft highlight.
pub fn region_live(radius: f32, material: Material, key: gpui::SharedString) -> AnyElement {
    canvas(
        |_, window: &mut Window, _| next_seq(window),
        move |bounds: Bounds<Pixels>, seq, window: &mut Window, _| {
            let f = crate::interact::step(window, &key, bounds);
            let group = crate::interact::with(window, &key, |c| c.group);
            let grow = 2.0 * f.press;
            let Some((x, y, w, h, rad)) = clipped(
                window,
                f32::from(bounds.origin.x) - grow,
                f32::from(bounds.origin.y) - grow,
                f32::from(bounds.size.width) + 2.0 * grow,
                f32::from(bounds.size.height) + 2.0 * grow,
                radius + grow,
            ) else {
                return;
            };
            let r = Rect {
                x,
                y,
                w,
                h,
                radius: rad,
                material,
                interact: Some([f.hover, f.press, f.light.0 + grow, f.light.1 + grow]),
                group,
                shimmer: f.shimmer,
            };
            if painted() {
                if material == Material::Control {
                    super::paint_grown(window, bounds, radius, f);
                }
                return;
            }
            push(window, seq, r);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// An invisible element filling its parent that marks the parent as an overlay painted over
/// the app's controls (a tooltip, a popover, a sheet). Lumen draws control glass above the
/// surface, where nothing the app paints can cover it, so the glass of every control painted
/// before this overlay and touching it is left out while the overlay is there; controls on
/// the overlay itself (painted after it) keep theirs. Put it inside the overlay's `.relative()`
/// box (the opaque part, not a transparent margin).
pub fn occluder() -> AnyElement {
    canvas(
        |bounds: Bounds<Pixels>, window: &mut Window, _| {
            let seq = next_seq(window);
            let (x, y, w, h) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height));
            if let Some((x, y, w, h, _)) = clipped(window, x, y, w, h, 0.0) {
                let id = Window::window_handle(window).window_id();
                WINDOWS.with(|ws| ws.borrow_mut().entry(id).or_default().occluders.push((seq, [x as f32, y as f32, (x + w) as f32, (y + h) as f32])));
            }
        },
        |_, _, _, _| (),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// A region cut to what the element may paint (GPUI's content mask: a scrolling list, a
/// clipped panel). Lumen draws glass over the whole surface, so a control scrolled out of
/// its list would otherwise float over whatever is above it. None when nothing is left.
fn clipped(window: &Window, x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<(i32, i32, i32, i32, u32)> {
    let m = window.content_mask().bounds;
    let (mx, my) = (f32::from(m.origin.x), f32::from(m.origin.y));
    let (mr, mb) = (mx + f32::from(m.size.width), my + f32::from(m.size.height));
    let (l, t, r, b) = (x.max(mx), y.max(my), (x + w).min(mr), (y + h).min(mb));
    if r - l < 2.0 || b - t < 2.0 {
        return None;
    }
    let radius = radius.min((r - l) / 2.0).min((b - t) / 2.0);
    Some((l.round() as i32, t.round() as i32, (r - l).round() as i32, (b - t).round() as i32, radius.round() as u32))
}

/// The element that sends the frame's regions: the last child of the window's root.
pub fn layer() -> AnyElement {
    layer_hidden(false)
}

/// [`layer`] that can withdraw this frame's glass, for a modal overlay drawn over the controls
/// (Lumen draws control glass above the app, where a dimming layer cannot reach it).
pub fn layer_hidden(hidden: bool) -> AnyElement {
    canvas(|_, _, _| (), move |_, _, window: &mut Window, _| flush(window, hidden)).absolute().size_full().into_any_element()
}

fn flush(window: &mut Window, hidden: bool) {
    let id = Window::window_handle(window).window_id();
    WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        let pw = w.entry(id).or_default();
        let occluders = std::mem::take(&mut pw.occluders);
        pw.seq = 0;
        let mut frame: Vec<Rect> = std::mem::take(&mut pw.frame)
            .into_iter()
            // Control glass is drawn over the surface: under a later overlay it would cover
            // the overlay. Glass under the surface (slab, window, sidebar) is covered by it.
            .filter(|(seq, r)| {
                r.material != Material::Control
                    || !occluders.iter().any(|(o, [l, t, rr, b])| {
                        *o > *seq && (r.x as f32) < *rr && (r.x + r.w) as f32 > *l && (r.y as f32) < *b && (r.y + r.h) as f32 > *t
                    })
            })
            .map(|(_, r)| r)
            .collect();
        if hidden {
            frame.clear();
        }
        if pw.attached.is_none() {
            pw.attached = Some(attach(window));
            AVAILABLE.with(|a| a.set(pw.attached.as_ref().is_some_and(|a| a.is_some())));
            if !TRIED.with(|t| t.replace(true)) {
                // Now known: draw again with Lumen's glass or the painted one.
                window.request_animation_frame();
            }
        }
        if !on_lumen() {
            frame.clear();
        }
        let Some(Some(a)) = pw.attached.as_mut() else { return };
        if a.sent == frame {
            return;
        }
        a.glass.clear();
        let (v7, v8) = (a.glass.version() >= 7, a.glass.version() >= 8);
        for r in &frame {
            a.glass.add_region(r.x, r.y, r.w.max(0), r.h.max(0), r.radius, r.material);
            if let (true, Some([h, p, lx, ly])) = (v7, r.interact) {
                if h > 0.001 || p > 0.001 || r.shimmer > 0.0 {
                    a.glass.set_region_state((h * 1000.0) as u32, (p * 1000.0).min(1000.0) as u32, lx as f64, ly as f64);
                }
            }
            if v8 && r.group != 0 {
                a.glass.set_region_group(r.group);
            }
            if v8 && r.shimmer > 0.0 && r.shimmer < 1.0 {
                a.glass.set_region_shimmer((r.shimmer * 1000.0) as u32);
            }
        }
        a.sent = frame;
        let _ = a.conn.flush();
        let _ = a.queue.dispatch_pending(&mut State);
    });
}

fn attach(window: &Window) -> Option<Attached> {
    // LUMEN_UI_GLASS=solid|painted (or LUMEN_UI_NO_GLASS=1): no Lumen glass (for comparisons).
    if matches!(super::mode(), Mode::Solid | Mode::Painted) {
        return None;
    }
    let RawDisplayHandle::Wayland(d) = HasDisplayHandle::display_handle(window).ok()?.as_raw() else {
        return None;
    };
    let RawWindowHandle::Wayland(w) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    // Safety: GPUI owns the wl_display and the wl_surface and keeps both alive as long as the
    // window, which outlives this state (it lives on GPUI's thread for the window's life).
    let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
    let qh = queue.handle();
    let manager: LumenGlassManagerV1 = globals.bind(&qh, VERSION..=8, ()).ok()?;
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), w.surface.as_ptr().cast()) }.ok()?;
    let surface = WlSurface::from_id(&conn, id).ok()?;
    let glass = manager.get_glass(&surface, &qh, ());
    let _ = conn.flush();
    Some(Attached { conn, queue, glass, sent: Vec::new() })
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<LumenGlassManagerV1, ()> for State {
    fn event(_: &mut Self, _: &LumenGlassManagerV1, _: <LumenGlassManagerV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<LumenGlassV1, ()> for State {
    fn event(_: &mut Self, _: &LumenGlassV1, _: lumen_glass_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
