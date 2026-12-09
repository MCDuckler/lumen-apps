//! Real Liquid Glass from Lumen for controls drawn by GPUI (see `glass_lumen`). Off Linux
//! there is no Lumen: `available()` stays false, regions are empty elements, and controls
//! draw their solid look.

#[cfg(target_os = "linux")]
#[path = "glass_lumen.rs"]
mod imp;

#[cfg(not(target_os = "linux"))]
mod imp {
    use gpui::{div, prelude::*, AnyElement};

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

    pub fn available() -> bool {
        false
    }
    pub fn region(_radius: f32) -> AnyElement {
        div().into_any_element()
    }
    pub fn region_of(_radius: f32, _material: Material) -> AnyElement {
        div().into_any_element()
    }
    pub fn region_live(_radius: f32, _material: Material, _key: gpui::SharedString) -> AnyElement {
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
