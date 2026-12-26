//! Palettes and metrics.
//!
//! Colours come from the current [`Palette`]: Lumen dark (matching Lumen's shell and GTK CSS),
//! Lumen light, or rekordbox's matte greys (WetOwl's performance pages). Read them with
//! [`pal()`]; an app picks one with [`set_mode`] (following the system by default: call
//! [`follow_system`] when the window's appearance changes). Colours are 0xRRGGBB for `rgb`
//! or 0xRRGGBBAA for `rgba`, as the fields say.

use std::cell::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub name: &'static str,
    pub dark: bool,
    /// RGB.
    pub window_bg: u32,
    pub sidebar_bg: u32,
    /// Text fields and the content well.
    pub field_bg: u32,
    /// Popovers, sheets, solid menus, Quick Look panels.
    pub popover_bg: u32,
    pub text: u32,
    pub text_dim: u32,
    pub text_disabled: u32,
    pub accent: u32,
    /// Selection while the window is inactive.
    pub sel_inactive: u32,
    pub danger: u32,
    /// RGBA.
    pub hairline: u32,
    pub hover: u32,
    pub pressed: u32,
    pub stripe: u32,
    pub capsule: u32,
    /// The current sidebar row, a selected tile.
    pub selected: u32,
    /// A placeholder square (an icon not found).
    pub placeholder: u32,
    pub separator: u32,
    /// Menu backgrounds: over Lumen glass, and solid.
    pub menu_glass: u32,
    pub menu_solid: u32,
    /// Accent with alpha: a drop target, a focused field's ring, a text selection.
    pub accent_drop: u32,
    pub accent_ring: u32,
    pub accent_text_sel: u32,
    /// A traffic light of an inactive window.
    pub light_off: u32,
}

pub const DARK: Palette = Palette {
    name: "lumen-dark",
    dark: true,
    window_bg: 0x1e1e1e,
    sidebar_bg: 0x2a2a2c,
    field_bg: 0x1c1c1e,
    popover_bg: 0x2c2c2e,
    text: 0xf5f5f7,
    text_dim: 0x98989d,
    text_disabled: 0x5a5a5e,
    accent: 0x0a84ff,
    sel_inactive: 0x464649,
    danger: 0xff6961,
    hairline: 0xffffff12,
    hover: 0xffffff0d,
    pressed: 0xffffff1f,
    stripe: 0xffffff08,
    capsule: 0xffffff0f,
    selected: 0xffffff1a,
    placeholder: 0xffffff14,
    separator: 0xffffff1f,
    menu_glass: 0x1c1c1e40,
    menu_solid: 0x2c2c2ef5,
    accent_drop: 0x0a84ff59,
    accent_ring: 0x0a84ffd9,
    accent_text_sel: 0x0a84ffb3,
    light_off: 0xffffff26,
};

pub const LIGHT: Palette = Palette {
    name: "lumen-light",
    dark: false,
    window_bg: 0xffffff,
    sidebar_bg: 0xf2f2f5,
    field_bg: 0xffffff,
    popover_bg: 0xf6f6f6,
    text: 0x1d1d1f,
    text_dim: 0x6e6e73,
    text_disabled: 0xb0b0b5,
    accent: 0x007aff,
    sel_inactive: 0xdcdcdc,
    danger: 0xff3b30,
    hairline: 0x0000001a,
    hover: 0x0000000a,
    pressed: 0x00000017,
    stripe: 0x00000008,
    capsule: 0x0000000d,
    selected: 0x00000014,
    placeholder: 0x00000012,
    separator: 0x0000001a,
    menu_glass: 0xffffff60,
    menu_solid: 0xf6f6f6f5,
    accent_drop: 0x007aff40,
    accent_ring: 0x007affcc,
    accent_text_sel: 0x007aff55,
    light_off: 0x8080804d, // also seen on the black viewer
};

/// rekordbox's matte: near-black ground, solid grey controls, its blue.
pub const REKORDBOX: Palette = Palette {
    name: "rekordbox",
    dark: true,
    window_bg: 0x141416,
    sidebar_bg: 0x1c1c1f,
    field_bg: 0x0e0e10,
    popover_bg: 0x2a2a2e,
    text: 0xe6e6e8,
    text_dim: 0x8e8e94,
    text_disabled: 0x505056,
    accent: 0x1c70de,
    sel_inactive: 0x3a3a40,
    danger: 0xc8342c,
    hairline: 0xffffff10,
    hover: 0xffffff0c,
    pressed: 0xffffff1c,
    stripe: 0xffffff06,
    capsule: 0x2a2a2eff,
    selected: 0x1c70de55,
    placeholder: 0xffffff12,
    separator: 0xffffff1a,
    menu_glass: 0x2a2a2ef5,
    menu_solid: 0x2a2a2ef5,
    accent_drop: 0x1c70de59,
    accent_ring: 0x1c70ded9,
    accent_text_sel: 0x1c70deb3,
    light_off: 0xffffff26,
};

/// Which palette: the system's light or dark, one of them pinned, or rekordbox's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
    Rekordbox,
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::System) };
    static SYSTEM_DARK: Cell<bool> = const { Cell::new(true) };
    static CURRENT: Cell<Palette> = const { Cell::new(DARK) };
    /// The system accent (GNOME's `accent-color`, which Lumen Settings sets), if not blue.
    static ACCENT: Cell<Option<Accent>> = const { Cell::new(None) };
}

/// The palette in use, with the system's accent colour.
pub fn pal() -> Palette {
    CURRENT.with(|c| c.get())
}

/// GNOME's accent names (org.gnome.desktop.interface accent-color), drawn in macOS's accent
/// colours: (name, dark, light).
pub const ACCENTS: [(&str, u32, u32); 9] = [
    ("blue", 0x0a84ff, 0x007aff),
    ("teal", 0x40c8e0, 0x30b0c7),
    ("green", 0x30d158, 0x28cd41),
    ("yellow", 0xffd60a, 0xffcc00),
    ("orange", 0xff9f0a, 0xff9500),
    ("red", 0xff453a, 0xff3b30),
    ("pink", 0xff375f, 0xff2d55),
    ("purple", 0xbf5af2, 0xaf52de),
    ("slate", 0x98989d, 0x8e8e93),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent(usize);

impl Accent {
    pub fn from_name(name: &str) -> Option<Accent> {
        let n = name.trim().trim_matches('\'');
        ACCENTS.iter().position(|a| a.0 == n).map(Accent)
    }
    pub fn rgb(self, dark: bool) -> u32 {
        let a = ACCENTS[self.0];
        if dark { a.1 } else { a.2 }
    }
}

/// Uses `accent` (None = the palette's own) from now on.
pub fn set_accent(accent: Option<Accent>) {
    ACCENT.with(|a| a.set(accent));
    resolve();
}

pub fn mode() -> Mode {
    MODE.with(|m| m.get())
}

fn resolve() {
    let mut p = match mode() {
        Mode::System => {
            if SYSTEM_DARK.with(|d| d.get()) {
                DARK
            } else {
                LIGHT
            }
        }
        Mode::Light => LIGHT,
        Mode::Dark => DARK,
        Mode::Rekordbox => REKORDBOX,
    };
    // rekordbox keeps its own blue (WetOwl's pages match the hardware).
    if let Some(a) = ACCENT.with(|a| a.get()).filter(|_| p.name != REKORDBOX.name) {
        let c = a.rgb(p.dark);
        let alpha = |x: u32| x & 0xff;
        p.accent = c;
        p.accent_drop = c << 8 | alpha(p.accent_drop);
        p.accent_ring = c << 8 | alpha(p.accent_ring);
        p.accent_text_sel = c << 8 | alpha(p.accent_text_sel);
    }
    CURRENT.with(|c| c.set(p));
}

/// Picks the palette (windows redraw it on their next frame: `cx.refresh_windows()`).
pub fn set_mode(m: Mode) {
    MODE.with(|c| c.set(m));
    resolve();
}

/// The system's appearance (GPUI's `window_appearance`, from the portal on Linux and the
/// registry on Windows): used while the mode is `System`.
pub fn follow_system(appearance: gpui::WindowAppearance) {
    let dark = matches!(appearance, gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
    SYSTEM_DARK.with(|d| d.set(dark));
    resolve();
}

/// The app's font, bundled ([`crate::fonts`]) so it is the same everywhere.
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
