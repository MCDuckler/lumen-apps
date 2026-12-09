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
    frame: Vec<Rect>,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, PerWindow>> = RefCell::new(HashMap::new());
    static AVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether Lumen draws control glass for this app (known after its first frame).
pub fn available() -> bool {
    AVAILABLE.with(|a| a.get())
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
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let r = Rect {
                x: f32::from(bounds.origin.x).round() as i32,
                y: f32::from(bounds.origin.y).round() as i32,
                w: f32::from(bounds.size.width).round() as i32,
                h: f32::from(bounds.size.height).round() as i32,
                radius: radius.round() as u32,
                material,
            };
            WINDOWS.with(|w| w.borrow_mut().entry(Window::window_handle(window).window_id()).or_default().frame.push(r));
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
        let mut frame = std::mem::take(&mut pw.frame);
        if hidden {
            frame.clear();
        }
        if pw.attached.is_none() {
            pw.attached = Some(attach(window));
            AVAILABLE.with(|a| a.set(pw.attached.as_ref().is_some_and(|a| a.is_some())));
        }
        let Some(Some(a)) = pw.attached.as_mut() else { return };
        if a.sent == frame {
            return;
        }
        a.glass.clear();
        for r in &frame {
            a.glass.add_region(r.x, r.y, r.w.max(0), r.h.max(0), r.radius, r.material);
        }
        a.sent = frame;
        let _ = a.conn.flush();
        let _ = a.queue.dispatch_pending(&mut State);
    });
}

fn attach(window: &Window) -> Option<Attached> {
    // LUMEN_UI_NO_GLASS=1: the solid fallback, as without Lumen (for comparisons).
    if std::env::var_os("LUMEN_UI_NO_GLASS").is_some_and(|v| v != "0") {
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
    let manager: LumenGlassManagerV1 = globals.bind(&qh, VERSION..=VERSION, ()).ok()?;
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
