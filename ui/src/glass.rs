//! Liquid Glass for controls drawn by GPUI. On Lumen, the real thing: Lumen draws it over the
//! app, refracting what the app drew (see `glass_lumen`). Everywhere else (Windows, macOS,
//! other Linux desktops) the app paints the same glass itself, without the bending
//! (`glass_painted`). `LUMEN_UI_GLASS=lumen|painted|solid` pins one (`solid`: the plain look
//! controls draw without glass; `LUMEN_UI_NO_GLASS=1` is the same).
//!
//! `available()`: control glass is drawn (Lumen's or painted): controls leave out their solid
//! fill. `on_lumen()`: Lumen's glass, which also lies behind menus (frosted from what is under
//! the window), is there.

#[path = "glass_painted.rs"]
mod painted;

/// What draws the glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Lumen, if it is there (else painted).
    Auto,
    Lumen,
    Painted,
    Solid,
}

/// The glass asked for by the environment.
pub fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        if std::env::var_os("LUMEN_UI_NO_GLASS").is_some_and(|v| v != "0") {
            return Mode::Solid;
        }
        match std::env::var("LUMEN_UI_GLASS").as_deref() {
            Ok("lumen") => Mode::Lumen,
            Ok("painted") => Mode::Painted,
            Ok("solid") => Mode::Solid,
            _ => Mode::Auto,
        }
    })
}

#[cfg(target_os = "linux")]
#[path = "glass_lumen.rs"]
mod imp;

#[cfg(not(target_os = "linux"))]
mod imp {
    use gpui::{canvas, div, prelude::*, AnyElement, Bounds, Pixels, Window};

    /// The glass materials Lumen knows (lumen_glass_v1 `material`), for the same calls everywhere.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Material {
        Slab = 0,
        Bar = 1,
        Clear = 2,
        Button = 3,
        Panel = 4,
        Sidebar = 5,
        Window = 6,
        Flat = 7,
        Control = 8,
    }

    /// No Lumen here: control glass is painted unless the plain look is asked for.
    pub fn available() -> bool {
        super::mode() != super::Mode::Solid
    }
    pub fn on_lumen() -> bool {
        false
    }
    pub fn region(_radius: f32) -> AnyElement {
        div().into_any_element()
    }
    pub fn region_of(_radius: f32, _material: Material) -> AnyElement {
        div().into_any_element()
    }
    /// Steps control `key`'s springs and paints its glass (see `glass_painted`).
    pub fn region_live(radius: f32, material: Material, key: gpui::SharedString) -> AnyElement {
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let f = crate::interact::step(window, &key, bounds);
                if material == Material::Control && available() {
                    super::paint_grown(window, bounds, radius, f);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }
    /// Painted glass is drawn in order, so overlays cover it by themselves.
    pub fn occluder() -> AnyElement {
        div().into_any_element()
    }
    pub fn layer() -> AnyElement {
        div().into_any_element()
    }
    pub fn layer_hidden(_hidden: bool) -> AnyElement {
        div().into_any_element()
    }
}

pub use imp::*;

/// Paints a control's glass, grown a little while pressed (2 px a side, as Lumen's).
fn paint_grown(window: &mut gpui::Window, bounds: gpui::Bounds<gpui::Pixels>, radius: f32, f: crate::interact::Frame) {
    let grow = 2.0 * f.press;
    let b = gpui::Bounds::new(
        gpui::point(bounds.origin.x - gpui::px(grow), bounds.origin.y - gpui::px(grow)),
        gpui::size(bounds.size.width + gpui::px(2.0 * grow), bounds.size.height + gpui::px(2.0 * grow)),
    );
    let f = crate::interact::Frame { light: (f.light.0 + grow, f.light.1 + grow), ..f };
    painted::paint(window, b, radius + grow, f);
}
