//! Palette (dark, matching Lumen's shell and GTK CSS) and metrics.

pub const WINDOW_BG: u32 = 0x1e1e1e;
pub const SIDEBAR_BG: u32 = 0x2a2a2c;
pub const TEXT: u32 = 0xf5f5f7;
pub const TEXT_DIM: u32 = 0x98989d;
pub const TEXT_DISABLED: u32 = 0x5a5a5e;
pub const ACCENT: u32 = 0x0a84ff;
/// Selection while the window is inactive.
pub const SEL_INACTIVE: u32 = 0x464649;
/// RGBA.
pub const HAIRLINE: u32 = 0xffffff12;
pub const HOVER: u32 = 0xffffff0d;
pub const PRESSED: u32 = 0xffffff1f;
pub const STRIPE: u32 = 0xffffff08;
pub const CAPSULE: u32 = 0xffffff0f;

pub const FONT: &str = "Inter";
/// Code and text previews (SF Mono's stand-in).
pub const FONT_MONO: &str = "Adwaita Mono";

/// Lumen's window corner radius (it clips there).
pub const WINDOW_RADIUS: f32 = 26.;
/// Gap between the window edge and the floating sidebar pane.
pub const INSET: f32 = 8.;
/// Concentric with the window corner.
pub const PANE_RADIUS: f32 = WINDOW_RADIUS - INSET;
pub const SIDEBAR_W: f32 = 200.;
pub const TOOLBAR_H: f32 = 52.;
pub const ROW_H: f32 = 24.;
pub const STATUS_H: f32 = 28.;
