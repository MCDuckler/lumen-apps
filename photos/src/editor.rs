//! Edit mode: the photo on the left, the inspector on the right, rendered live on this machine
//! by p3k-render (the server's own pipeline, ported) from the server's base preview. Edits
//! save themselves a moment after each change; Done (Esc, E) leaves, Revert puts back what the
//! photo had when editing began.

use crate::api;
use crate::layout::Rect;
use crate::viewer::{histogram, Hist};
use crate::Photos;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, MouseDownEvent, RenderImage, ScrollDelta, ScrollEvent, Window};
use lumen_ui::controls::{capsule, capsule_button, symbol, tip};
use lumen_ui::theme::pal;
use p3k_render::overlay::{leak_params, LeakParams, Rgba8};
use p3k_render::film::{FilmPipeline, LinearImage};
use p3k_render::{lut::Lut, recipe::hex_rgb, recipe::rgb_hex, recipe::FilmSpec, Image, Recipe};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PANEL_W: f32 = 300.;
const SAVE_AFTER: Duration = Duration::from_millis(500);

// ------------------------------------------------------------------ the fields

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Group {
    Light,
    Colour,
    Mix,
    Bw,
    Detail,
    Effects,
    Split,
    Overlays,
}

impl Group {
    const ALL: [Group; 8] = [Group::Light, Group::Colour, Group::Mix, Group::Bw, Group::Split, Group::Effects, Group::Overlays, Group::Detail];

    fn title(self) -> &'static str {
        match self {
            Group::Light => "Light",
            Group::Colour => "Colour",
            Group::Mix => "Colour Mix",
            Group::Bw => "Black & White",
            Group::Detail => "Detail",
            Group::Effects => "Effects",
            Group::Split => "Split Toning",
            Group::Overlays => "Film Extras",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Group::Light => "light",
            Group::Colour => "colour",
            Group::Mix => "mix",
            Group::Bw => "bw",
            Group::Detail => "detail",
            Group::Effects => "effects",
            Group::Split => "split",
            Group::Overlays => "overlays",
        }
    }

    /// The recipe with this group's adjustments put back to neutral.
    fn neutral(self, r: &mut Recipe) {
        let d = Recipe::default();
        match self {
            Group::Mix => r.hsl = d.hsl,
            Group::Bw => {
                r.bw_amount = 0.0;
                r.bw_mixer = d.bw_mixer;
            }
            Group::Overlays => {
                r.light_leak = None;
                r.light_leak_amount = d.light_leak_amount;
                r.film_border = None;
                r.date_stamp = false;
                r.date_stamp_text = None;
            }
            Group::Split => {
                r.split_shadow_hex = d.split_shadow_hex;
                r.split_shadow_sat = 0.0;
                r.split_highlight_hex = d.split_highlight_hex;
                r.split_highlight_sat = 0.0;
                r.split_balance = 0.0;
            }
            g => {
                for f in FIELDS.iter().filter(|f| f.group == g) {
                    (f.set)(r, f.def);
                }
                if g == Group::Light {
                    r.tone_curve = d.tone_curve;
                }
            }
        }
    }

    fn edited(self, r: &Recipe) -> bool {
        let mut n = r.clone();
        self.neutral(&mut n);
        n != *r
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fmt {
    /// -1..1 shown as -100..+100
    Percent,
    /// 0..1 shown as 0..100
    Amount,
    Ev,
    Kelvin,
    Plain,
}

pub struct Field {
    pub key: &'static str,
    label: &'static str,
    group: Group,
    /// A sub-heading starts here (Effects has several parts).
    part: Option<&'static str>,
    min: f32,
    max: f32,
    def: f32,
    fmt: Fmt,
    /// Shown only while this other field is away from neutral (an effect's own settings).
    needs: Option<&'static str>,
    get: fn(&Recipe) -> f32,
    set: fn(&mut Recipe, f32),
}

macro_rules! field {
    ($key:ident, $label:expr, $group:ident, $part:expr, $min:expr, $max:expr, $def:expr, $fmt:ident) => {
        field!($key, $label, $group, $part, $min, $max, $def, $fmt, None)
    };
    ($key:ident, $label:expr, $group:ident, $part:expr, $min:expr, $max:expr, $def:expr, $fmt:ident, $needs:expr) => {
        Field {
            key: stringify!($key),
            label: $label,
            group: Group::$group,
            part: $part,
            min: $min,
            max: $max,
            def: $def,
            fmt: Fmt::$fmt,
            needs: $needs,
            get: |r| r.$key as f32,
            set: |r, v| r.$key = v as _,
        }
    };
}

pub static FIELDS: &[Field] = &[
    field!(exposure, "Exposure", Light, None, -5.0, 5.0, 0.0, Ev),
    field!(brightness, "Brightness", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(contrast, "Contrast", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(highlights, "Highlights", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(shadows, "Shadows", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(whites, "Whites", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(blacks, "Blacks", Light, None, -1.0, 1.0, 0.0, Percent),
    field!(wb_temp, "Temperature", Colour, None, 2000.0, 12000.0, 5500.0, Kelvin),
    field!(wb_tint, "Tint", Colour, None, -1.0, 1.0, 0.0, Percent),
    field!(vibrance, "Vibrance", Colour, None, -1.0, 1.0, 0.0, Percent),
    field!(saturation, "Saturation", Colour, None, -1.0, 1.0, 0.0, Percent),
    field!(bw_amount, "Amount", Bw, None, 0.0, 1.0, 0.0, Amount),
    field!(split_shadow_sat, "Shadows", Split, None, 0.0, 1.0, 0.0, Amount),
    field!(split_highlight_sat, "Highlights", Split, None, 0.0, 1.0, 0.0, Amount),
    field!(split_balance, "Balance", Split, None, -1.0, 1.0, 0.0, Percent),
    field!(vignette_amount, "Amount", Effects, Some("Vignette"), -1.0, 1.0, 0.0, Percent),
    field!(vignette_midpoint, "Size", Effects, None, 0.0, 1.0, 0.5, Amount, Some("vignette_amount")),
    field!(vignette_feather, "Feather", Effects, None, 0.0, 1.0, 0.5, Amount, Some("vignette_amount")),
    field!(vignette_roundness, "Roundness", Effects, None, 0.0, 1.0, 0.5, Amount, Some("vignette_amount")),
    field!(matte, "Fade", Effects, Some("Film"), 0.0, 1.0, 0.0, Amount),
    field!(grain_amount, "Grain", Effects, None, 0.0, 1.0, 0.0, Amount),
    field!(grain_size, "Grain Size", Effects, None, 0.5, 4.0, 1.0, Plain, Some("grain_amount")),
    field!(grain_roughness, "Grain Colour", Effects, None, 0.0, 1.0, 0.0, Amount, Some("grain_amount")),
    field!(halation_amount, "Halation", Effects, Some("Glow"), 0.0, 1.0, 0.0, Amount),
    field!(halation_radius, "Halation Radius", Effects, None, 0.0, 1.0, 0.5, Amount, Some("halation_amount")),
    field!(bloom_amount, "Bloom", Effects, None, 0.0, 1.0, 0.0, Amount),
    field!(bloom_threshold, "Bloom Threshold", Effects, None, 0.0, 1.0, 0.7, Amount, Some("bloom_amount")),
    field!(bloom_radius, "Bloom Radius", Effects, None, 0.0, 1.0, 0.5, Amount, Some("bloom_amount")),
    field!(light_leak_amount, "Leak Strength", Overlays, None, 0.0, 1.0, 0.5, Amount),
    field!(sharpening, "Sharpening", Detail, None, 0.0, 1.0, 0.0, Amount),
    field!(dehaze, "Dehaze", Detail, None, -1.0, 1.0, 0.0, Percent),
];

/// Fields film mode does itself (its grain, halation and the print's glow): hidden while a
/// film is on.
const FILM_REPLACES: &[&str] = &["grain_amount", "grain_size", "grain_roughness", "halation_amount", "halation_radius", "bloom_amount", "bloom_threshold", "bloom_radius"];

/// A film-mode slider (the recipe's `film` block), shown in Looks while a film is on.
pub struct FilmField {
    pub label: &'static str,
    min: f32,
    max: f32,
    def: f32,
    show: fn(f32) -> String,
    get: fn(&FilmSpec) -> f32,
    set: fn(&mut FilmSpec, f32),
}

fn signed(n: i32) -> String {
    if n > 0 { format!("+{n}") } else { n.to_string() }
}

fn ev(v: f32) -> String {
    format!("{}{:.2}", if v > 0.005 { "+" } else { "" }, v)
}

pub static FILM_FIELDS: &[FilmField] = &[
    FilmField { label: "Print Exposure", min: -2.0, max: 2.0, def: 0.0, show: ev, get: |f| f.print_ev, set: |f, v| f.print_ev = (v * 100.0).round() / 100.0 },
    // +Y filtration prints bluer, +M greener: the sliders read the other way round
    FilmField { label: "Warmth", min: -40.0, max: 40.0, def: 0.0, show: |v| signed(v.round() as i32), get: |f| -f.y_filter, set: |f, v| f.y_filter = -v.round() },
    FilmField { label: "Tint", min: -40.0, max: 40.0, def: 0.0, show: |v| signed(v.round() as i32), get: |f| -f.m_filter, set: |f, v| f.m_filter = -v.round() },
    FilmField { label: "Negative Exposure", min: -3.0, max: 3.0, def: 0.0, show: ev, get: |f| f.negative_ev, set: |f, v| f.negative_ev = (v * 100.0).round() / 100.0 },
    FilmField { label: "Contrast", min: 0.5, max: 1.6, def: 1.0, show: |v| signed(((v - 1.0) * 100.0).round() as i32), get: |f| f.contrast, set: |f, v| f.contrast = (v * 100.0).round() / 100.0 },
    FilmField { label: "Colour Interaction", min: 0.0, max: 2.0, def: 1.0, show: |v| ((v * 100.0).round() as i32).to_string(), get: |f| f.couplers, set: |f, v| f.couplers = (v * 100.0).round() / 100.0 },
    FilmField { label: "Halation", min: 0.0, max: 4.0, def: 1.0, show: |v| ((v * 100.0).round() as i32).to_string(), get: |f| f.halation, set: |f, v| f.halation = (v * 100.0).round() / 100.0 },
    FilmField { label: "Grain", min: 0.0, max: 2.0, def: 1.0, show: |v| ((v * 100.0).round() as i32).to_string(), get: |f| f.grain, set: |f, v| f.grain = (v * 100.0).round() / 100.0 },
    FilmField { label: "Grain Size", min: 0.5, max: 3.0, def: 1.0, show: |v| format!("{v:.2}×"), get: |f| f.grain_size, set: |f, v| f.grain_size = (v * 100.0).round() / 100.0 },
    // shown while a bloom filter is on (FILM_BLOOM_FIELDS)
    FilmField { label: "Bloom Strength", min: 0.0, max: 1.0, def: 0.5, show: |v| ((v * 100.0).round() as i32).to_string(), get: |f| f.diffusion_amount, set: |f, v| f.diffusion_amount = (v * 100.0).round() / 100.0 },
    FilmField { label: "Bloom Size", min: 0.25, max: 4.0, def: 1.0, show: |v| format!("{v:.2}×"), get: |f| f.diffusion_size, set: |f, v| f.diffusion_size = (v * 100.0).round() / 100.0 },
];

/// FILM_FIELDS indices of the bloom filter's own sliders.
pub const FILM_BLOOM_FIELDS: std::ops::Range<usize> = 9..11;

/// The bloom (diffusion) filters: recipe value, name, what it does.
pub const BLOOM_FILTERS: &[(&str, &str, &str)] = &[
    ("", "Off", "No filter"),
    ("promist", "Pro-Mist", "Soft glow around lights, slightly lifted blacks"),
    ("black_promist", "Black Pro-Mist", "Glow around highlights only; blacks stay deep"),
    ("glimmer", "Glimmerglass", "A tight sparkle around the brightest points"),
];

/// The 8 hue bands of Colour Mix and the B&W mixer (the server's order).
const BANDS: [(&str, u32); 8] = [
    ("Red", 0xff453a),
    ("Orange", 0xff9f0a),
    ("Yellow", 0xffd60a),
    ("Green", 0x30d158),
    ("Aqua", 0x40c8e0),
    ("Blue", 0x0a84ff),
    ("Purple", 0xbf5af2),
    ("Magenta", 0xff375f),
];

/// A slider's value as people read it.
fn show(f: &Field, v: f32) -> String {
    match f.fmt {
        Fmt::Percent => {
            let n = (v * 100.0).round() as i32;
            if n > 0 { format!("+{n}") } else { n.to_string() }
        }
        Fmt::Amount => ((v * 100.0).round() as i32).to_string(),
        Fmt::Ev => format!("{}{:.2}", if v > 0.005 { "+" } else { "" }, v),
        Fmt::Kelvin => format!("{} K", ((v / 50.0).round() * 50.0) as i32),
        Fmt::Plain => format!("{v:.1}"),
    }
}

/// Stored values are rounded so recipes stay tidy (and equal when they look equal).
fn tidy(f: &Field, v: f32) -> f32 {
    let v = v.clamp(f.min, f.max);
    match f.fmt {
        Fmt::Kelvin => (v / 10.0).round() * 10.0,
        Fmt::Ev => (v * 100.0).round() / 100.0,
        _ => (v * 1000.0).round() / 1000.0,
    }
}

// ------------------------------------------------------------------ state

/// Which slider is being dragged: a recipe field, or a band value of Colour Mix / B&W, or a
/// split-tone hue.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Knob {
    Field(usize),
    /// band, 0 = hue / 1 = sat / 2 = lum
    Hsl(usize, usize),
    Bw(usize),
    /// false = shadows, true = highlights
    SplitHue(bool),
    LookAmount,
    Straighten,
    /// Tone-curve point 0..4 (output level at input 0, ¼, ½, ¾, 1).
    Curve(usize),
    /// A film-mode slider (FILM_FIELDS)
    Film(usize),
}

impl Knob {
    fn range(self) -> (f32, f32, f32) {
        match self {
            Knob::Field(i) => (FIELDS[i].min, FIELDS[i].max, FIELDS[i].def),
            Knob::SplitHue(_) => (0.0, 360.0, 0.0),
            Knob::LookAmount => (0.0, 1.0, 1.0),
            Knob::Straighten => (-45.0, 45.0, 0.0),
            Knob::Curve(i) => (0.0, 1.0, i as f32 * 0.25),
            Knob::Film(i) => (FILM_FIELDS[i].min, FILM_FIELDS[i].max, FILM_FIELDS[i].def),
            _ => (-1.0, 1.0, 0.0),
        }
    }

    fn get(self, r: &Recipe) -> f32 {
        match self {
            Knob::Field(i) => (FIELDS[i].get)(r),
            Knob::Hsl(b, c) => r.hsl.get(b * 3 + c).copied().unwrap_or(0.0),
            Knob::Bw(b) => r.bw_mixer.get(b).copied().unwrap_or(0.0),
            Knob::SplitHue(hi) => hue_of(&if hi { &r.split_highlight_hex } else { &r.split_shadow_hex }),
            Knob::LookAmount => r.lut.as_ref().map(|l| l.amount).unwrap_or(1.0),
            Knob::Straighten => r.straighten,
            Knob::Curve(i) => r.tone_curve.get(i).copied().unwrap_or(i as f32 * 0.25),
            Knob::Film(i) => r.film.as_ref().map(|f| (FILM_FIELDS[i].get)(f)).unwrap_or(FILM_FIELDS[i].def),
        }
    }

    fn set(self, r: &mut Recipe, v: f32) {
        let (lo, hi, _) = self.range();
        let v = v.clamp(lo, hi);
        match self {
            Knob::Field(i) => (FIELDS[i].set)(r, tidy(&FIELDS[i], v)),
            Knob::Hsl(b, c) => {
                r.hsl.resize(24, 0.0);
                r.hsl[b * 3 + c] = (v * 1000.0).round() / 1000.0;
            }
            Knob::Bw(b) => {
                r.bw_mixer.resize(8, 0.0);
                r.bw_mixer[b] = (v * 1000.0).round() / 1000.0;
            }
            Knob::SplitHue(high) => {
                let hex = if high { &mut r.split_highlight_hex } else { &mut r.split_shadow_hex };
                *hex = with_hue(hex, v);
            }
            Knob::LookAmount => {
                if let Some(l) = r.lut.as_mut() {
                    l.amount = (v * 1000.0).round() / 1000.0;
                }
            }
            Knob::Straighten => r.straighten = (v * 10.0).round() / 10.0,
            Knob::Curve(i) => {
                if r.tone_curve.len() != 5 {
                    r.tone_curve = Recipe::default().tone_curve;
                }
                r.tone_curve[i] = (v * 1000.0).round() / 1000.0;
            }
            Knob::Film(i) => {
                if let Some(f) = r.film.as_mut() {
                    (FILM_FIELDS[i].set)(f, v);
                }
            }
        }
    }

    fn reset(self, r: &mut Recipe) {
        match self {
            Knob::SplitHue(high) => {
                let d = Recipe::default();
                if high {
                    r.split_highlight_hex = d.split_highlight_hex;
                } else {
                    r.split_shadow_hex = d.split_shadow_hex;
                }
            }
            k => k.set(r, k.range().2),
        }
    }
}

fn hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let [r, g, b] = c;
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let h = if d == 0.0 {
        0.0
    } else if mx == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if mx == 0.0 { 0.0 } else { d / mx }, mx)
}

fn from_hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

fn hue_of(hex: &str) -> f32 {
    hsv(hex_rgb(hex)).0
}

/// The same colour turned to hue `h` (its saturation and brightness kept; a grey gets some).
fn with_hue(hex: &str, h: f32) -> String {
    let (_, s, v) = hsv(hex_rgb(hex));
    rgb_hex(from_hsv(h, if s < 0.05 { 0.6 } else { s }, if v < 0.05 { 0.5 } else { v }))
}

/// Tracks that pick a colour show it: the colours along the track, left to right.
fn track_colours(k: Knob) -> Option<Vec<u32>> {
    let hue = |h: f32| {
        let [r, g, b] = from_hsv(h.rem_euclid(360.0), 0.85, 0.95);
        ((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (b * 255.0) as u32
    };
    let centre = |b: usize| [0.0, 30.0, 55.0, 120.0, 180.0, 215.0, 270.0, 315.0][b];
    match k {
        Knob::Field(i) => match FIELDS[i].key {
            "wb_temp" => Some(vec![0x3d7bff, 0xb8c6d8, 0xffb347]),
            "wb_tint" => Some(vec![0x34c759, 0xb8b8b8, 0xe040c8]),
            "saturation" | "vibrance" => Some(vec![0x8e8e93, 0xff3b30, 0xffcc00, 0x34c759, 0x007aff]),
            _ => None,
        },
        Knob::SplitHue(_) => Some((0..=6).map(|i| hue(i as f32 * 60.0)).collect()),
        Knob::Hsl(b, 0) => Some((0..=4).map(|i| hue(centre(b) - 30.0 + i as f32 * 15.0)).collect()),
        Knob::Hsl(b, 1) => Some(vec![0x8e8e93, hue(centre(b))]),
        Knob::Hsl(b, _) => Some(vec![0x000000, hue(centre(b)), 0xffffff]),
        // Warmth: blue → amber; Tint: green → magenta
        Knob::Film(1) => Some(vec![0x3d7bff, 0xb8c6d8, 0xffb347]),
        Knob::Film(2) => Some(vec![0x34c759, 0xb8b8b8, 0xe040c8]),
        Knob::Bw(_) | Knob::LookAmount | Knob::Straighten | Knob::Curve(_) | Knob::Film(_) => None,
    }
}

/// A track drawn as gradient segments between `colours`.
fn gradient_track(colours: &[u32], w: f32) -> impl IntoElement {
    let n = colours.len().saturating_sub(1).max(1);
    let seg = w / n as f32;
    div().absolute().inset_0().rounded_full().overflow_hidden().flex().children(colours.windows(2).map(move |p| {
        div().w(px(seg)).h_full().bg(gpui::linear_gradient(
            90.,
            gpui::linear_color_stop(rgb(p[0]), 0.),
            gpui::linear_color_stop(rgb(p[1]), 1.),
        ))
    }))
}

fn hex_u32(hex: &str) -> u32 {
    let [r, g, b] = hex_rgb(hex);
    ((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (b * 255.0) as u32
}

pub struct Rendered {
    pub img: Arc<RenderImage>,
    pub size: (u32, u32),
    pub hist: Hist,
}

struct Drag {
    knob: Knob,
    x0: f32,
    v0: f32,
    /// Track width (px) the drag maps to the knob's whole range.
    w: f32,
    /// Up/down instead of left/right (the curve's points).
    vertical: bool,
    y0: f32,
}

pub struct Editor {
    pub id: String,
    pub recipe: Recipe,
    /// What the photo had when editing began (None: unedited). Revert goes back to it.
    opened: Option<Recipe>,
    /// A preset link: the preset and the recipe it gave (the link holds while they match).
    preset: Option<(i64, Recipe)>,
    /// The last recipe written to the server.
    saved: Option<Recipe>,
    save_gen: u64,
    undo: Vec<Recipe>,
    redo: Vec<Recipe>,
    base: Option<Arc<Image>>,
    /// The base scaled for the screen (long edge), reused while it fits.
    work: Option<Arc<Image>>,
    pub shown: Option<Rendered>,
    before: Option<Rendered>,
    busy: bool,
    again: bool,
    want_le: usize,
    pub compare: bool,
    /// Before/after split: the divider's place across the photo (None: off), and a drag
    /// in progress (window x of the photo's left edge, its width).
    pub split: Option<f32>,
    pub split_drag: Option<(f32, f32)>,
    /// Where the divider was drawn (stage x of the divider, photo left, photo width).
    pub split_at: std::cell::Cell<Option<(f32, f32, f32)>>,
    pub error: Option<String>,
    drag: Option<Drag>,
    bypass: HashSet<Group>,
    band: usize,
    luts: HashMap<String, Arc<Lut>>,
    lut_loading: HashSet<String>,
    wheel_at: Option<Instant>,
    /// A look or preset the pointer is over: previewed, not applied.
    pub hover: Option<crate::looks::Hover>,
    pub tab: Tab,
    /// Crop: the locked aspect (w/h in pixels; 0 = the photo's own; None = free), turned
    /// upright, and a drag in progress.
    pub crop_aspect: Option<f32>,
    pub crop_portrait: bool,
    pub crop_drag: Option<crate::crop::CropDrag>,
    /// Overlay assets by "kind/name" (None: loading or missing) and the choices.
    assets: HashMap<String, Option<Arc<Rgba8>>>,
    overlay_names: Option<Option<(Vec<String>, Vec<String>)>>,
    /// Film mode: the linear base (loaded the first time a film recipe shows), its copy at
    /// the screen size, and the simulation's stage cache.
    pub film_base: Option<Arc<FilmBase>>,
    film_work: Option<Arc<LinearImage>>,
    film_pipe: Arc<Mutex<FilmPipeline>>,
    film_loading: bool,
    /// When the render in flight started (the loading pill shows after a moment).
    busy_since: Option<Instant>,
}

/// The film simulation's input: `/base_linear` and the frame's meter reading.
pub struct FilmBase {
    pub lin: LinearImage,
    pub auto_ev: f64,
}

/// What a render needs for film mode.
struct FilmJob {
    base: Arc<FilmBase>,
    work: Option<Arc<LinearImage>>,
    pipe: Arc<Mutex<FilmPipeline>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Adjust,
    Looks,
    Crop,
}

impl Editor {
    fn new(id: String) -> Editor {
        Editor {
            id,
            recipe: Recipe::default(),
            opened: None,
            preset: None,
            saved: None,
            save_gen: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            base: None,
            work: None,
            shown: None,
            before: None,
            busy: false,
            again: false,
            want_le: 0,
            compare: false,
            split: None,
            split_drag: None,
            split_at: Default::default(),
            error: None,
            drag: None,
            bypass: HashSet::new(),
            band: 0,
            luts: HashMap::new(),
            lut_loading: HashSet::new(),
            wheel_at: None,
            hover: None,
            tab: Tab::Adjust,
            crop_aspect: None,
            crop_portrait: false,
            crop_drag: None,
            assets: HashMap::new(),
            overlay_names: None,
            film_base: None,
            film_work: None,
            film_pipe: Arc::new(Mutex::new(FilmPipeline::default())),
            film_loading: false,
            busy_since: None,
        }
    }

    /// What the editor is waiting for, if anything worth showing (None: up to date).
    pub fn waiting_for(&self) -> Option<&'static str> {
        if self.error.is_some() {
            return None;
        }
        if self.base.is_none() {
            return Some("Loading photo…");
        }
        let film = self.recipe.film.is_some() || matches!(self.hover, Some(crate::looks::Hover::Film(_)));
        if film && self.film_base.is_none() {
            return Some("Loading film data…");
        }
        if self.recipe.lut.as_ref().is_some_and(|l| self.lut_loading.contains(&l.name)) {
            return Some("Loading look…");
        }
        if self.busy && self.busy_since.is_some_and(|t| t.elapsed() > Duration::from_millis(250)) {
            return Some(if film { "Developing film…" } else { "Applying…" });
        }
        None
    }

    /// Something in flight (the caller keeps frames coming so the pill appears on time).
    pub fn in_flight(&self) -> bool {
        self.busy || self.base.is_none() || self.film_loading
    }

    /// What gets rendered and saved: the recipe without the bypassed groups.
    pub(crate) fn effective(&self) -> Recipe {
        let mut r = self.recipe.clone();
        for g in &self.bypass {
            g.neutral(&mut r);
        }
        r
    }

    /// An undo point before a drag (dropped again if the drag changes nothing).
    pub fn push_undo(&mut self) {
        self.undo.push(self.recipe.clone());
        self.redo.clear();
    }

    pub fn drop_noop_undo(&mut self) {
        if self.undo.last() == Some(&self.recipe) {
            self.undo.pop();
        }
    }

    pub fn work_image(&self) -> Option<Arc<Image>> {
        self.work.clone()
    }

    pub fn add_lut(&mut self, name: String, l: Arc<Lut>) {
        if self.luts.len() > 6 {
            self.luts.clear();
        }
        self.luts.insert(name, l);
    }

    pub fn link_preset(&mut self, id: i64, r: Recipe) {
        self.preset = Some((id, r));
    }

    /// The preset this photo still looks like exactly.
    pub fn linked_preset(&self) -> Option<i64> {
        self.preset.as_ref().filter(|(_, r)| *r == self.effective()).map(|p| p.0)
    }

    /// The original, for the split view.
    pub fn before_img(&self) -> Option<Arc<RenderImage>> {
        self.before.as_ref().map(|r| r.img.clone())
    }

    /// The image to show now and its pixel size.
    pub fn image(&self) -> Option<&Rendered> {
        if self.compare { self.before.as_ref().or(self.shown.as_ref()) } else { self.shown.as_ref() }
    }
}

fn hist_of(rgb: &[u8]) -> Hist {
    let mut bins = [[0u32; 64]; 3];
    for p in rgb.chunks_exact(3).step_by(3) {
        for c in 0..3 {
            bins[c][(p[c] >> 2) as usize] += 1;
        }
    }
    Hist::from_bins(&bins)
}

/// Renders `recipe` on the base scaled to `le` (reusing `work` when it already is).
/// What the overlays need, resolved (assets loaded).
#[derive(Clone, Default)]
pub struct Ov {
    leak: Option<(Arc<Rgba8>, f32, LeakParams)>,
    border: Option<Arc<Rgba8>>,
    stamp: Option<String>,
}

fn stamp_font() -> Option<&'static [u8]> {
    static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| std::fs::read(p3k_render::overlay::STAMP_FONT).ok()).as_deref()
}

fn render_job(base: Arc<Image>, work: Option<Arc<Image>>, le: usize, recipe: Recipe, lut: Option<Arc<Lut>>, ov: Ov, film: Option<FilmJob>) -> (Arc<Image>, Option<Arc<LinearImage>>, Rendered) {
    // the base scaled as the server scales it for a preview (same pixels in, same look out)
    let size = p3k_render::resize::thumbnail_size(base.w, base.h, le);
    let work = match work {
        Some(w) if (w.w, w.h) == size => w,
        _ => Arc::new(base.thumbnail(le)),
    };
    // film mode: the simulation on the linear base at the same size, then the rest on the print
    let mut film_work = None;
    let film_out = match (recipe.film.is_some(), film) {
        (true, Some(f)) => {
            let lsize = p3k_render::resize::thumbnail_size(f.base.lin.w, f.base.lin.h, le);
            let lw = match f.work {
                Some(w) if (w.w, w.h) == lsize => w,
                _ => Arc::new(f.base.lin.thumbnail(le)),
            };
            let out = f.pipe.lock().ok().and_then(|mut p| p3k_render::film::render_recipe(&lw, 1, &recipe, f.base.auto_ev, &mut p));
            film_work = Some(lw);
            out
        }
        _ => None,
    };
    let out = film_out.unwrap_or_else(|| p3k_render::render(&work, &recipe, lut.as_deref()));
    let mut rgb8 = out.to_rgb8();
    p3k_render::sharpen::output(&mut rgb8, out.w, out.h, recipe.sharpening);
    if let Some((leak, amount, p)) = &ov.leak {
        p3k_render::overlay::light_leak(&mut rgb8, out.w, out.h, leak, *amount, p);
    }
    if let Some(b) = &ov.border {
        p3k_render::overlay::film_border(&mut rgb8, out.w, out.h, b);
    }
    if let (Some(t), Some(f)) = (&ov.stamp, stamp_font()) {
        p3k_render::overlay::date_stamp(&mut rgb8, out.w, out.h, t, f);
    }
    let hist = hist_of(&rgb8);
    let mut bgra = vec![255u8; out.w * out.h * 4];
    for (o, c) in bgra.chunks_exact_mut(4).zip(rgb8.chunks_exact(3)) {
        o[0] = c[2];
        o[1] = c[1];
        o[2] = c[0];
    }
    let frame = image::RgbaImage::from_raw(out.w as u32, out.h as u32, bgra).expect("frame size");
    let img = Arc::new(RenderImage::new([image::Frame::new(frame)]));
    (work, film_work, Rendered { img, size: (out.w as u32, out.h as u32), hist })
}

// ------------------------------------------------------------------ session

impl Photos {
    pub fn editing(&self) -> bool {
        self.editor.is_some() && self.viewer_open()
    }

    /// Edit mode for the viewer's photo.
    pub fn start_edit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.viewer.as_ref().filter(|v| v.closing.is_none()).map(|v| v.id.clone()) else { return };
        if self.lib.get(&id).is_none_or(|i| i.is_video() || i.deleted_at.is_some()) {
            return;
        }
        if self.editor.as_ref().is_some_and(|e| e.id == id) {
            return;
        }
        self.flush_edit(cx);
        if let Some(v) = self.viewer.as_mut() {
            v.info = false;
            v.reset_zoom();
        }
        self.editor = Some(Editor::new(id.clone()));
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let edit = api::get_edit(&id2).map_err(|e| e.to_string())?;
                    let bytes = api::base_image(&id2).map_err(|e| e.to_string())?;
                    let im = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
                    Ok::<_, String>((edit, Image::from_dynamic(&im)))
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.editor.as_mut().filter(|e| e.id == id) else { return };
                match got {
                    Ok((edit, base)) => {
                        if let Some((v, preset)) = edit {
                            let r = Recipe::from_json(&v);
                            e.opened = Some(r.clone());
                            e.saved = Some(r.clone());
                            e.preset = preset.map(|p| (p, r.clone()));
                            e.recipe = r;
                        }
                        e.base = Some(Arc::new(base));
                        t.render_edit(cx);
                    }
                    Err(err) => e.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Another client (the PWA, the phone) saved or reverted the photo being edited: take its
    /// recipe, unless this editor has a change of its own still to save (that one wins when it
    /// saves). The remote change can be undone.
    pub fn edit_changed_elsewhere(&mut self, rows: &[serde_json::Value], cx: &mut Context<Self>) {
        let Some(id) = self.editor.as_ref().map(|e| e.id.clone()) else { return };
        let hit = rows.iter().any(|r| {
            matches!(r["kind"].as_str(), Some("edit" | "edit_delete")) && r["photo_id"].as_str() == Some(id.as_str()) && r["origin"].as_str() != Some(api::client_id())
        });
        if !hit {
            return;
        }
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let Ok(edit) = cx.background_executor().spawn(async move { api::get_edit(&id2) }).await else { return };
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.editor.as_mut().filter(|e| e.id == id) else { return };
                let saved = e.saved.clone().unwrap_or_default();
                if e.drag.is_some() || e.crop_drag.is_some() || e.effective() != saved {
                    return;
                }
                let (r, preset) = match edit {
                    Some((v, p)) => (Recipe::from_json(&v), p),
                    None => (Recipe::default(), None),
                };
                if r == e.recipe {
                    return;
                }
                e.undo.push(std::mem::replace(&mut e.recipe, r.clone()));
                e.redo.clear();
                e.saved = Some(r.clone());
                e.preset = preset.map(|p| (p, r));
                e.bypass.clear();
                t.render_edit(cx);
                t.toast("Updated with changes from another device", false, cx);
            });
        })
        .detach();
    }

    /// Leaves Edit mode (the edit is saved).
    pub fn end_edit(&mut self, cx: &mut Context<Self>) {
        self.flush_edit(cx);
        if let Some(e) = self.editor.take() {
            for r in [e.shown, e.before].into_iter().flatten() {
                cx.drop_image(r.img, None);
            }
        }
        cx.notify();
    }

    /// Puts the recipe the photo had when editing began back (and stays in Edit).
    pub fn revert_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let to = e.opened.clone().unwrap_or_default();
        if to == e.recipe {
            return;
        }
        e.undo.push(e.recipe.clone());
        e.redo.clear();
        e.recipe = to;
        self.edit_changed(true, cx);
    }

    /// Back to the original photo (no adjustments at all).
    pub fn reset_all_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.recipe.is_identity() {
            return;
        }
        e.undo.push(e.recipe.clone());
        e.redo.clear();
        // keep what isn't an adjustment (export settings, unknown fields)
        e.recipe = Recipe { export: e.recipe.export.clone(), extra: e.recipe.extra.clone(), ..Recipe::default() };
        e.bypass.clear();
        self.edit_changed(true, cx);
    }

    pub fn edit_undo(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let Some(r) = e.undo.pop() else { return };
        e.redo.push(std::mem::replace(&mut e.recipe, r));
        self.edit_changed(true, cx);
    }

    pub fn edit_redo(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let Some(r) = e.redo.pop() else { return };
        e.undo.push(std::mem::replace(&mut e.recipe, r));
        self.edit_changed(true, cx);
    }

    pub fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.compare = !e.compare;
            e.split = None;
            cx.notify();
        }
    }

    pub fn toggle_split(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.split = if e.split.is_some() { None } else { Some(0.5) };
            e.compare = false;
            e.split_drag = None;
            cx.notify();
        }
    }

    pub fn edit_set(&mut self, f: impl FnOnce(&mut Recipe), cx: &mut Context<Self>) {
        self.edit_apply(f, cx)
    }

    /// The preview changed but not the recipe (a look hovered): render only.
    pub fn preview_changed(&mut self, cx: &mut Context<Self>) {
        self.render_edit(cx);
        cx.notify();
    }

    /// What the photo shows: the recipe with a hovered look or preset on it.
    fn preview_recipe(&self) -> Option<Recipe> {
        use crate::looks::Hover;
        let e = self.editor.as_ref()?;
        let mut r = e.effective();
        match &e.hover {
            Some(Hover::Lut(name)) => {
                let amount = r.lut.as_ref().map(|l| l.amount).unwrap_or(1.0);
                r.lut = Some(p3k_render::recipe::LutSpec { name: name.clone(), amount });
                r.film = None;
            }
            Some(Hover::Film(stock)) => {
                let mut f = r.film.clone().unwrap_or_default();
                if f.stock != *stock {
                    f.stock = stock.clone();
                    f.paper = None;
                }
                r.film = Some(f);
            }
            Some(Hover::Preset(id)) => {
                if let Some(p) = self.looks.presets.iter().flatten().find(|p| p.id == *id) {
                    let mut pr = Recipe::from_json(&p.recipe);
                    pr.rotation = r.rotation;
                    pr.crop = r.crop;
                    r = pr;
                }
            }
            None => {}
        }
        if e.tab == Tab::Crop {
            r.crop = p3k_render::Crop::default();
        }
        Some(r)
    }

    /// After a drag that changed the recipe: render and save.
    pub fn edit_saved_change(&mut self, cx: &mut Context<Self>) {
        self.edit_changed(true, cx);
    }

    /// Switches the inspector tab (leaving Crop renders the crop).
    pub fn set_edit_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.tab == tab {
            return;
        }
        let was_crop = e.tab == Tab::Crop;
        e.tab = tab;
        e.hover = None;
        if let Some(v) = self.viewer.as_mut() {
            v.reset_zoom();
        }
        if was_crop || tab == Tab::Crop {
            self.render_edit(cx);
        }
        if tab == Tab::Looks {
            self.load_film_base(cx);
        }
        cx.notify();
    }

    /// One discrete change (not a drag step): undo point, render, save soon.
    fn edit_apply(&mut self, f: impl FnOnce(&mut Recipe), cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let before = e.recipe.clone();
        f(&mut e.recipe);
        if e.recipe == before {
            return;
        }
        e.undo.push(before);
        e.redo.clear();
        self.edit_changed(true, cx);
    }

    /// The recipe changed: render it, and save it a moment later (`save`).
    fn edit_changed(&mut self, save: bool, cx: &mut Context<Self>) {
        if let Some(e) = self.editor.as_mut() {
            e.compare = false;
        }
        self.render_edit(cx);
        if save {
            self.save_soon(cx);
        }
        cx.notify();
    }

    fn save_soon(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        e.save_gen += 1;
        let (n, id) = (e.save_gen, e.id.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |t, cx| {
                if t.editor.as_ref().is_some_and(|e| e.id == id && e.save_gen == n && e.drag.is_none()) {
                    t.flush_edit(cx);
                }
            });
        })
        .detach();
    }

    /// Writes the recipe now if it changed since the last save (an all-neutral one clears the
    /// edit).
    pub fn flush_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.base.is_none() {
            return;
        }
        let r = e.effective();
        let unchanged = match &e.saved {
            Some(s) => *s == r,
            None => r.is_identity(),
        };
        if unchanged {
            return;
        }
        e.saved = Some(r.clone());
        // a preset link survives only while the photo still has exactly the preset's look
        // (the server drops the link on a save without it: a manual change)
        let preset = e.preset.as_ref().filter(|(_, p)| *p == r).map(|p| p.0);
        let id = e.id.clone();
        let clear = r.is_identity() && r.extra.is_empty();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if clear {
                        api::clear_edit(&id)
                    } else {
                        api::put_edit(&id, &r.to_json(), preset)
                    }
                })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |t, cx| t.toast(format!("Couldn't save the edit: {err}"), false, cx));
            }
        })
        .detach();
    }

    /// The long edge to render at: the photo's size on screen (zoom included), in steps so a
    /// small resize doesn't rescale.
    fn edit_le(&self, window: &Window) -> usize {
        let (_, fit) = self.stage();
        let zoom = self.viewer.as_ref().map(|v| v.zoom).unwrap_or(1.0);
        let px = fit.w.max(fit.h) * window.scale_factor() * zoom;
        (((px / 256.0).ceil() * 256.0) as usize).clamp(512, 4096)
    }

    /// Re-renders when the photo's size on screen changed.
    pub fn edit_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        let le = self.edit_le(window);
        let Some(e) = self.editor.as_mut() else { return };
        let base_le = e.base.as_ref().map(|b| b.w.max(b.h)).unwrap_or(0);
        if e.base.is_some() && le.min(base_le) != e.want_le.min(base_le) {
            e.want_le = le;
            self.render_edit(cx);
        }
    }

    /// Renders the current recipe (one render at a time; changes meanwhile render next).
    fn render_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let Some(base) = e.base.clone() else { return };
        if e.busy {
            e.again = true;
            return;
        }
        let Some(recipe) = self.preview_recipe() else { return };
        // a look not loaded yet: fetch it, render without it meanwhile
        let lut = match &recipe.lut {
            Some(spec) => match self.editor.as_ref().and_then(|e| e.luts.get(&spec.name).cloned()).or_else(|| self.cached_lut(&spec.name)) {
                Some(l) => Some(l),
                None => {
                    self.load_lut(spec.name.clone(), cx);
                    None
                }
            },
            None => None,
        };
        let ov = self.resolve_overlays(&recipe, cx);
        let e = self.editor.as_mut().unwrap();
        if e.want_le == 0 {
            e.want_le = 1536;
        }
        e.busy = true;
        e.busy_since = Some(Instant::now());
        e.again = false;
        let (id, le, work) = (e.id.clone(), e.want_le, e.work.clone());
        let need_before = e.before.is_none();
        let film = match (&recipe.film, &e.film_base) {
            (Some(_), Some(b)) => Some(FilmJob { base: b.clone(), work: e.film_work.clone(), pipe: e.film_pipe.clone() }),
            _ => None,
        };
        if recipe.film.is_some() && e.film_base.is_none() {
            self.load_film_base(cx);
        }
        cx.spawn(async move |this, cx| {
            let b2 = base.clone();
            let (work, film_work, shown) = cx.background_executor().spawn(async move { render_job(b2, work, le, recipe, lut, ov, film) }).await;
            let before = if need_before {
                let w = work.clone();
                Some(cx.background_executor().spawn(async move { render_job(base, Some(w), le, Recipe::default(), None, Ov::default(), None).2 }).await)
            } else {
                None
            };
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.editor.as_mut().filter(|e| e.id == id) else {
                    cx.drop_image(shown.img, None);
                    return;
                };
                e.busy = false;
                e.busy_since = None;
                e.work = Some(work);
                if film_work.is_some() {
                    e.film_work = film_work;
                }
                if let Some(old) = e.shown.replace(shown) {
                    cx.drop_image(old.img, None);
                }
                if let Some(b) = before {
                    if let Some(old) = e.before.replace(b) {
                        cx.drop_image(old.img, None);
                    }
                }
                if e.again {
                    t.render_edit(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads the film simulation's linear base (once per photo) and meters it; renders again
    /// when it arrives.
    pub fn load_film_base(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.film_base.is_some() || e.film_loading {
            return;
        }
        e.film_loading = true;
        let id = e.id.clone();
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let bytes = api::base_linear(&id2).map_err(|e| e.to_string())?;
                    let lin = LinearImage::from_png(&bytes)?;
                    let auto_ev = p3k_render::film::auto_exposure_ev(&lin.px, lin.w, lin.h);
                    Ok::<_, String>(FilmBase { lin, auto_ev })
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.editor.as_mut().filter(|e| e.id == id) else { return };
                e.film_loading = false;
                match got {
                    Ok(b) => {
                        e.film_base = Some(Arc::new(b));
                        t.render_edit(cx);
                        t.film_base_arrived(cx);
                    }
                    Err(err) => t.toast(format!("Couldn't load the film base: {err}"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The overlays for a render: the assets that are loaded (others start loading and
    /// render again when they arrive). None while cropping (the frame is the whole photo).
    fn resolve_overlays(&mut self, r: &Recipe, cx: &mut Context<Self>) -> Ov {
        let Some(e) = self.editor.as_ref() else { return Ov::default() };
        if e.tab == Tab::Crop {
            return Ov::default();
        }
        let id = e.id.clone();
        let mut ov = Ov::default();
        if let Some(name) = &r.light_leak {
            match self.overlay_asset("leaks", name, cx) {
                Some(img) => ov.leak = Some((img, r.light_leak_amount, leak_params(&id, name))),
                None => {}
            }
        }
        if let Some(name) = &r.film_border {
            ov.border = self.overlay_asset("borders", name, cx);
        }
        if r.date_stamp {
            let dt = self.lib.get(&id).and_then(|i| i.capture_dt.clone());
            let today = chrono_today();
            ov.stamp = Some(p3k_render::overlay::stamp_text(r.date_stamp_text.as_deref(), dt.as_deref(), today));
        }
        ov
    }

    fn overlay_asset(&mut self, kind: &'static str, name: &str, cx: &mut Context<Self>) -> Option<Arc<Rgba8>> {
        let key = format!("{kind}/{name}");
        let e = self.editor.as_mut()?;
        if let Some(a) = e.assets.get(&key) {
            return a.clone();
        }
        e.assets.insert(key.clone(), None);
        let name = name.to_string();
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async move { api::overlay_png(kind, &name).ok().and_then(|b| Rgba8::from_png(&b)) }).await;
            let _ = this.update(cx, |t, cx| {
                let ok = got.is_some();
                if let Some(e) = t.editor.as_mut() {
                    e.assets.insert(key, got.map(Arc::new));
                }
                if ok {
                    t.render_edit(cx);
                }
            });
        })
        .detach();
        None
    }

    /// The overlay choices (leaks, borders), fetched once per edit session.
    fn overlay_names(&mut self, cx: &mut Context<Self>) -> Option<(Vec<String>, Vec<String>)> {
        let e = self.editor.as_mut()?;
        if e.overlay_names.is_none() {
            e.overlay_names = Some(None);
            cx.spawn(async move |this, cx| {
                let got = cx.background_executor().spawn(async move { (api::overlay_names("leaks").unwrap_or_default(), api::overlay_names("borders").unwrap_or_default()) }).await;
                let _ = this.update(cx, |t, cx| {
                    if let Some(e) = t.editor.as_mut() {
                        e.overlay_names = Some(Some(got));
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        e.overlay_names.clone().flatten()
    }

    fn load_lut(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if !e.lut_loading.insert(name.clone()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let n2 = name.clone();
            let got = cx.background_executor().spawn(async move { api::lut_png(&n2).ok().and_then(|b| Lut::from_png(&b).ok()) }).await;
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.editor.as_mut() else { return };
                match got {
                    Some(l) => {
                        e.add_lut(name, Arc::new(l));
                        t.render_edit(cx);
                    }
                    None => t.toast(format!("Couldn't load the look “{name}”"), false, cx),
                }
            });
        })
        .detach();
    }

    pub fn auto_edit(&mut self, light_only: bool, cx: &mut Context<Self>) {
        let Some(id) = self.editor.as_ref().map(|e| e.id.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let got = cx.background_executor().spawn(async move { api::auto_adjust(&id2, light_only) }).await;
            let _ = this.update(cx, |t, cx| match got {
                Ok(s) => {
                    if t.editor.as_ref().is_some_and(|e| e.id == id) {
                        t.edit_apply(
                            |r| {
                                let mut v = serde_json::to_value(&*r).unwrap_or_default();
                                if let (Some(dst), Some(src)) = (v.as_object_mut(), s.as_object()) {
                                    for (k, x) in src {
                                        dst.insert(k.clone(), x.clone());
                                    }
                                }
                                *r = Recipe::from_json(&v);
                            },
                            cx,
                        );
                    }
                }
                Err(e) => t.toast(format!("Auto didn't work: {e}"), false, cx),
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ sliders

    fn knob_down(&mut self, knob: Knob, ev: &MouseDownEvent, w: f32, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if ev.click_count >= 2 {
            let before = e.recipe.clone();
            knob.reset(&mut e.recipe);
            if e.recipe != before {
                e.undo.push(before);
                e.redo.clear();
                self.edit_changed(true, cx);
            }
            return;
        }
        e.undo.push(e.recipe.clone());
        e.redo.clear();
        let vertical = matches!(knob, Knob::Curve(_));
        e.drag = Some(Drag { knob, x0: f32::from(ev.position.x), y0: f32::from(ev.position.y), v0: knob.get(&e.recipe), w, vertical });
        cx.notify();
    }

    fn knob_move(&mut self, x: f32, y: f32, fine: bool, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        let Some(d) = e.drag.as_ref() else { return };
        let (lo, hi, _) = d.knob.range();
        let k = if fine { 0.1 } else { 1.0 };
        let delta = if d.vertical { d.y0 - y } else { x - d.x0 };
        let v = d.v0 + delta / d.w.max(1.0) * (hi - lo) * k;
        let knob = d.knob;
        let old = knob.get(&e.recipe);
        knob.set(&mut e.recipe, v);
        if (knob.get(&e.recipe) - old).abs() > 1e-6 {
            self.edit_changed(false, cx);
        }
    }

    fn knob_up(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        if e.drag.take().is_none() {
            return;
        }
        // a press without a change leaves no undo step
        if e.undo.last() == Some(&e.recipe) {
            e.undo.pop();
        }
        self.save_soon(cx);
        cx.notify();
    }

    fn knob_wheel(&mut self, knob: Knob, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = match ev.delta {
            ScrollDelta::Lines(l) => -l.y,
            ScrollDelta::Pixels(p) => -f32::from(p.y) / 40.0,
        };
        if dy.abs() < 0.01 {
            return;
        }
        let (lo, hi, _) = knob.range();
        let step = (hi - lo) / 200.0 * if ev.modifiers.alt || ev.modifiers.shift { 0.2 } else { 1.0 };
        let Some(e) = self.editor.as_mut() else { return };
        let before = e.recipe.clone();
        knob.set(&mut e.recipe, knob.get(&before) + dy * step);
        if e.recipe != before {
            // a run of wheel steps is one undo step
            if e.wheel_at.is_none_or(|t| t.elapsed() > Duration::from_millis(800)) {
                e.undo.push(before);
                e.redo.clear();
            }
            e.wheel_at = Some(Instant::now());
            self.edit_changed(true, cx);
        }
    }

    // ------------------------------------------------------------------ drawing

    pub fn edit_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let e = self.editor.as_ref();
        let (can_undo, can_redo) = e.map(|e| (!e.undo.is_empty(), !e.redo.is_empty())).unwrap_or_default();
        let compare = e.is_some_and(|e| e.compare);
        let split = e.is_some_and(|e| e.split.is_some());
        let changed = e.is_some_and(|e| e.opened.clone().unwrap_or_default() != e.recipe);
        let edited = e.is_some_and(|e| !e.recipe.is_identity());
        let name = e.and_then(|e| self.lib.get(&e.id)).map(|i| i.filename.clone()).unwrap_or_default();
        let text_button = |id: &'static str, label: &'static str, on: bool, enabled: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded_full()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when(enabled, |d| d.cursor_pointer())
                .when(!enabled, |d| d.opacity(0.4))
                .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                .child(label)
        };
        lumen_ui::chrome::toolbar()
            .child(div().pl(px(8.)).pr(px(4.)).child(lumen_ui::chrome::traffic_lights(window)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_shrink(1.)
                    .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child("Edit"))
                    .child(div().text_size(px(11.)).text_color(rgba(0xffffffa0)).truncate().child(name)),
            )
            .child(div().flex_1())
            .child(
                capsule("e-auto").child(
                    text_button("e-auto-btn", "Auto", false, true)
                        .tooltip(tip("Automatic adjustments (right-click: light only)"))
                        .on_click(cx.listener(|this, _, _, cx| this.auto_edit(false, cx)))
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.auto_edit(true, cx))),
                ),
            )
            .child(
                capsule("e-compare")
                    .child(
                        text_button("e-compare-btn", "Before", compare, edited)
                            .tooltip(tip("Show the original (\\)"))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_compare(cx))),
                    )
                    .child(
                        text_button("e-split-btn", "Split", split, edited)
                            .tooltip(tip("Before and after side by side, drag the divider (Shift+M)"))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_split(cx))),
                    ),
            )
            .child(
                capsule("e-history")
                    .child(
                        capsule_button("e-undo", "edit-undo", can_undo, false)
                            .tooltip(tip("Undo (Ctrl+Z)"))
                            .on_click(cx.listener(|this, _, _, cx| this.edit_undo(cx))),
                    )
                    .child(
                        capsule_button("e-redo", "edit-redo", can_redo, false)
                            .tooltip(tip("Redo (Ctrl+Shift+Z)"))
                            .on_click(cx.listener(|this, _, _, cx| this.edit_redo(cx))),
                    ),
            )
            .child(
                capsule("e-revert").child(
                    text_button("e-revert-btn", "Revert", false, changed)
                        .tooltip(tip("Undo everything since Edit began"))
                        .on_click(cx.listener(|this, _, _, cx| this.revert_edit(cx))),
                ),
            )
            .child(
                lumen_ui::controls::button_prominent("e-done", None, "Done")
                    .tooltip(tip("Done (Esc)"))
                    .on_click(cx.listener(|this, _, _, cx| this.end_edit(cx))),
            )
            .child(div().w(px(6.)))
    }

    /// The inspector: histogram, then the adjustment groups.
    pub fn inspector(&mut self, area: Rect, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.editor.as_ref() else { return div().into_any_element() };
        let recipe = e.recipe.clone();
        let dragging = e.drag.as_ref().map(|d| d.knob);
        let mut body: Vec<AnyElement> = Vec::new();
        match (&e.error, e.image()) {
            (Some(err), _) => body.push(div().text_size(px(12.)).text_color(rgb(pal().danger)).child(format!("Couldn't open the photo for editing: {err}")).into_any_element()),
            (None, Some(r)) => body.push(histogram(&r.hist).into_any_element()),
            (None, None) => body.push(div().h(px(70.)).flex().items_center().justify_center().text_size(px(12.)).text_color(rgb(pal().text_dim)).child("Loading…").into_any_element()),
        }
        if recipe.light_leak.is_some() || recipe.film_border.is_some() || recipe.date_stamp {
            body.push(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(pal().text_dim))
                    .child("This edit has overlays (light leak, film border or date stamp): they show in exports, not here yet.")
                    .into_any_element(),
            );
        }
        let tab = e.tab;
        let this = cx.entity().downgrade();
        body.push(
            div()
                .flex()
                .justify_center()
                .child(lumen_ui::controls::segmented_text(
                    "e-tabs",
                    &["Adjust", "Looks", "Crop"],
                    (PANEL_W - 40.0) / 3.0,
                    match tab {
                        Tab::Adjust => 0,
                        Tab::Looks => 1,
                        Tab::Crop => 2,
                    },
                    move |i, _, cx| {
                        let _ = this.update(cx, |t, cx| t.set_edit_tab([Tab::Adjust, Tab::Looks, Tab::Crop][i.min(2)], cx));
                    },
                    window,
                ))
                .into_any_element(),
        );
        if tab == Tab::Looks {
            body.extend(self.looks_el(window, cx));
        } else if tab == Tab::Crop {
            body.extend(self.crop_panel(cx));
        } else {
            for g in Group::ALL {
                body.push(self.group_el(g, &recipe, dragging, cx));
            }
        }
        // while a slider is held, follow the pointer anywhere in the window
        if dragging.is_some() {
            let this = cx.entity().downgrade();
            body.push(
                gpui::canvas(|_, _, _| (), move |_, _, window: &mut Window, _| {
                    let t1 = this.clone();
                    window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            let fine = ev.modifiers.alt || ev.modifiers.shift;
                            let _ = t1.update(cx, |t, cx| t.knob_move(f32::from(ev.position.x), f32::from(ev.position.y), fine, cx));
                        }
                    });
                    let t2 = this.clone();
                    window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Capture {
                            let _ = t2.update(cx, |t, cx| t.knob_up(cx));
                        }
                    });
                })
                .absolute()
                .size_0()
                .into_any_element(),
            );
        }
        div()
            .id("e-inspector")
            .absolute()
            .top(px(area.y))
            .right(px(10.))
            .bottom(px(10.))
            .w(px(PANEL_W))
            .text_color(rgb(pal().text))
            .bg(rgb(pal().popover_bg))
            .rounded(px(14.))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_lg()
            .overflow_y_scroll()
            .occlude()
            .p(px(14.))
            // the column inside the scroll area: children keep their height (a flex column the
            // size of the panel would squeeze them when the groups overflow it)
            .child(div().flex().flex_col().gap(px(10.)).children(body))
            .into_any_element()
    }

    fn group_el(&mut self, g: Group, r: &Recipe, dragging: Option<Knob>, cx: &mut Context<Self>) -> AnyElement {
        let folded = self.edit_folded.contains(g.key());
        let e = self.editor.as_ref().unwrap();
        let off = e.bypass.contains(&g);
        let edited = g.edited(r);
        let band = e.band;
        let dim = pal().text_dim;
        let header = div()
            .id(("e-group", g as usize))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(26.))
            .cursor_pointer()
            .child(symbol(if folded { "pan-end" } else { "pan-down" }, 12., dim))
            .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).when(off, |d| d.text_color(rgb(dim))).child(g.title()))
            .when(edited, |d| d.child(div().size(px(6.)).rounded_full().bg(rgb(if off { dim } else { pal().accent }))))
            .child(div().flex_1())
            .when(edited, |d| {
                d.child(
                    div()
                        .id(("e-reset", g as usize))
                        .px(px(6.))
                        .h(px(20.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .text_size(px(11.))
                        .text_color(rgb(dim))
                        .hover(|s| s.bg(rgba(pal().hover)))
                        .child("Reset")
                        .tooltip(tip(format!("Reset {}", g.title())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.edit_apply(|r| g.neutral(r), cx);
                            if let Some(e) = this.editor.as_mut() {
                                e.bypass.remove(&g);
                            }
                        })),
                )
                .child(
                    div()
                        .id(("e-bypass", g as usize))
                        .size(px(20.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(rgba(pal().hover)))
                        .child(symbol(if off { "view-conceal" } else { "view-reveal" }, 13., if off { dim } else { pal().text }))
                        .tooltip(tip(if off { "Turn on" } else { "Turn off (compare)" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(e) = this.editor.as_mut() {
                                if !e.bypass.remove(&g) {
                                    e.bypass.insert(g);
                                }
                            }
                            this.edit_changed(true, cx);
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.edit_folded.remove(g.key()) {
                    this.edit_folded.insert(g.key().to_string());
                }
                cx.notify();
            }));
        let mut rows: Vec<AnyElement> = Vec::new();
        if !folded {
            match g {
                Group::Mix => {
                    rows.push(self.swatches("e-mix", band, |i| r.hsl.get(i * 3..i * 3 + 3).is_some_and(|v| v.iter().any(|x| x.abs() > 1e-4)), cx));
                    for (c, label) in ["Hue", "Saturation", "Luminance"].into_iter().enumerate() {
                        let k = Knob::Hsl(band, c);
                        rows.push(self.slider_row(k, label, (k.get(r) * 100.0).round() as i32, r, dragging, None, cx));
                    }
                }
                Group::Bw => {
                    let i = FIELDS.iter().position(|f| f.key == "bw_amount").unwrap();
                    rows.push(self.field_row(i, r, dragging, cx));
                    if r.bw_amount > 0.0 {
                        for (b, (name, color)) in BANDS.iter().enumerate() {
                            let k = Knob::Bw(b);
                            rows.push(self.slider_row(k, name, (k.get(r) * 100.0).round() as i32, r, dragging, Some(*color), cx));
                        }
                    }
                }
                Group::Overlays => rows.extend(self.overlays_rows(r, dragging, cx)),
                Group::Split => {
                    for (high, label) in [(false, "Shadow Hue"), (true, "Highlight Hue")] {
                        let k = Knob::SplitHue(high);
                        let hex = if high { &r.split_highlight_hex } else { &r.split_shadow_hex };
                        rows.push(self.slider_row(k, label, k.get(r).round() as i32, r, dragging, Some(hex_u32(hex)), cx));
                        let key = if high { "split_highlight_sat" } else { "split_shadow_sat" };
                        let i = FIELDS.iter().position(|f| f.key == key).unwrap();
                        rows.push(self.field_row(i, r, dragging, cx));
                    }
                    let i = FIELDS.iter().position(|f| f.key == "split_balance").unwrap();
                    rows.push(self.field_row(i, r, dragging, cx));
                }
                g => {
                    let on = |key: &str| FIELDS.iter().find(|f| f.key == key).is_some_and(|f| ((f.get)(r) - f.def).abs() > 1e-4);
                    let film = r.film.is_some();
                    for (i, f) in FIELDS.iter().enumerate().filter(|(_, f)| f.group == g && f.needs.is_none_or(|n| on(n)) && !(film && FILM_REPLACES.contains(&f.key))) {
                        if let Some(p) = f.part {
                            rows.push(div().pt(px(4.)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(dim)).child(p.to_uppercase()).into_any_element());
                        }
                        rows.push(self.field_row(i, r, dragging, cx));
                    }
                    if g == Group::Light {
                        rows.push(div().pt(px(4.)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(dim)).child("TONE CURVE").into_any_element());
                        rows.push(self.curve_el(r, cx));
                    }
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .pb(px(4.))
            .border_b_1()
            .border_color(rgba(pal().hairline))
            .when(off, |d| d.opacity(0.55))
            .child(header)
            .children(rows)
            .into_any_element()
    }

    /// The tone curve: 5 points at fixed inputs, drag up/down (Alt: fine), double-click resets
    /// one; the photo's luminance histogram behind it.
    fn curve_el(&self, r: &Recipe, cx: &mut Context<Self>) -> AnyElement {
        const W: f32 = PANEL_W - 32.0;
        const H: f32 = 150.0;
        const DOT: f32 = 12.0;
        let ys: Vec<f32> = (0..5).map(|i| Knob::Curve(i).get(r)).collect();
        let hist = self.editor.as_ref().and_then(|e| e.shown.as_ref()).map(|s| s.hist.clone());
        let accent = pal().accent;
        let grid = pal().hairline;
        let ys2 = ys.clone();
        let canvas = gpui::canvas(
            |_, _, _| (),
            move |b, _, window: &mut Window, _| {
                let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                let pt = |x: f32, y: f32| gpui::point(px(ox + x), px(oy + y));
                // histogram (luminance), faint
                if let Some(h) = &hist {
                    let lum = h.lum();
                    let peak = lum.iter().copied().fold(1.0f32, f32::max);
                    let n = lum.len().max(1);
                    let mut pb = gpui::PathBuilder::fill();
                    pb.move_to(pt(0.0, H));
                    for (i, v) in lum.iter().enumerate() {
                        pb.line_to(pt(i as f32 / (n - 1).max(1) as f32 * W, H - (v / peak).sqrt() * H * 0.9));
                    }
                    pb.line_to(pt(W, H));
                    pb.close();
                    if let Ok(p) = pb.build() {
                        window.paint_path(p, gpui::rgba(0xffffff14));
                    }
                }
                // grid: quarters + the neutral diagonal
                for i in 1..4 {
                    let f = i as f32 / 4.0;
                    for (a, c) in [((f * W, 0.0), (f * W, H)), ((0.0, f * H), (W, f * H))] {
                        let mut pb = gpui::PathBuilder::stroke(px(1.));
                        pb.move_to(pt(a.0, a.1));
                        pb.line_to(pt(c.0, c.1));
                        if let Ok(p) = pb.build() {
                            window.paint_path(p, gpui::rgba(grid));
                        }
                    }
                }
                let mut pb = gpui::PathBuilder::stroke(px(1.));
                pb.move_to(pt(0.0, H));
                pb.line_to(pt(W, 0.0));
                if let Ok(p) = pb.build() {
                    window.paint_path(p, gpui::rgba(0xffffff26));
                }
                // the curve
                let mut pb = gpui::PathBuilder::stroke(px(2.));
                for (i, y) in ys2.iter().enumerate() {
                    let p = pt(i as f32 * 0.25 * W, (1.0 - y) * H);
                    if i == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if let Ok(p) = pb.build() {
                    window.paint_path(p, gpui::rgb(accent));
                }
            },
        )
        .absolute()
        .inset_0();
        div()
            .relative()
            .w(px(W))
            .h(px(H))
            .rounded(px(6.))
            .bg(rgba(0x0000002a))
            .child(canvas)
            .children(ys.iter().enumerate().map(|(i, y)| {
                let k = Knob::Curve(i);
                div()
                    .id(("e-curve", i))
                    .absolute()
                    .left(px(i as f32 * 0.25 * W - DOT / 2.0))
                    .top(px((1.0 - y) * H - DOT / 2.0))
                    .size(px(DOT))
                    .rounded_full()
                    .bg(rgb(0xffffff))
                    .border_2()
                    .border_color(rgb(accent))
                    .cursor(gpui::CursorStyle::ResizeUpDown)
                    .tooltip(tip(format!("Input {}%: drag up or down, double-click to reset", i * 25)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.knob_down(k, ev, H, cx)
                    }))
            }))
            .into_any_element()
    }

    fn overlays_rows(&mut self, r: &Recipe, dragging: Option<Knob>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dim = pal().text_dim;
        let (leaks, borders) = self.overlay_names(cx).unwrap_or_default();
        let pretty = |n: &str| {
            let s = n.trim_end_matches(".png").replace('-', " ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        };
        let chips = |id: &'static str, names: &[String], current: Option<&String>, set: fn(&mut Recipe, Option<String>), cx: &mut Context<Self>| {
            let mut all: Vec<(String, Option<String>)> = vec![("None".into(), None)];
            all.extend(names.iter().map(|n| (pretty(n), Some(n.clone()))));
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(all.into_iter().enumerate().map(|(i, (label, v))| {
                    let on = v.as_ref() == current;
                    div()
                        .id((id, i))
                        .px(px(9.))
                        .h(px(24.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                        .when(!on, |d| d.bg(rgba(pal().hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let v = v.clone();
                            this.edit_apply(move |r| set(r, v), cx)
                        }))
                }))
                .into_any_element()
        };
        let sub = |t: &'static str| div().pt(px(4.)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(dim)).child(t.to_uppercase()).into_any_element();
        let mut rows = vec![sub("Light Leak"), chips("e-leak", &leaks, r.light_leak.as_ref(), |r, v| r.light_leak = v, cx)];
        if r.light_leak.is_some() {
            let i = FIELDS.iter().position(|f| f.key == "light_leak_amount").unwrap();
            rows.push(self.field_row(i, r, dragging, cx));
        }
        rows.push(sub("Border"));
        rows.push(chips("e-border", &borders, r.film_border.as_ref(), |r, v| r.film_border = v, cx));
        rows.push(sub("Date Stamp"));
        let on = r.date_stamp;
        rows.push(
            div()
                .flex()
                .gap(px(5.))
                .children([(false, "Off"), (true, "Capture Date")].into_iter().map(|(v, label)| {
                    let sel = on == v;
                    div()
                        .id(gpui::SharedString::from(format!("e-stamp-{v}")))
                        .px(px(9.))
                        .h(px(24.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(sel, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                        .when(!sel, |d| d.bg(rgba(pal().hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| this.edit_apply(move |r| r.date_stamp = v, cx)))
                }))
                .into_any_element(),
        );
        if let Some(t) = r.date_stamp_text.as_ref().filter(|_| on) {
            rows.push(div().text_size(px(11.)).text_color(rgb(dim)).child(format!("Custom text: {t}")).into_any_element());
        }
        rows
    }

    /// The 8 hue bands; click one to adjust it (a dot marks the adjusted ones).
    fn swatches(&self, id: &'static str, current: usize, adjusted: impl Fn(usize) -> bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .justify_between()
            .py(px(4.))
            .children(BANDS.iter().enumerate().map(|(i, (name, color))| {
                div()
                    .id((id, i))
                    .relative()
                    .size(px(24.))
                    .rounded_full()
                    .bg(rgb(*color))
                    .cursor_pointer()
                    .when(i == current, |d| d.border_2().border_color(rgb(pal().text)))
                    .when(adjusted(i), |d| d.child(div().absolute().bottom(px(-7.)).left(px(10.)).size(px(4.)).rounded_full().bg(rgb(pal().text))))
                    .tooltip(tip(*name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(e) = this.editor.as_mut() {
                            e.band = i;
                        }
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    pub fn straighten_slider(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.editor.as_ref() else { return div().into_any_element() };
        let r = e.recipe.clone();
        let dragging = e.drag.as_ref().map(|d| d.knob);
        let v = r.straighten;
        self.slider_row_text(Knob::Straighten, "Angle", format!("{}{v:.1}°", if v > 0.05 { "+" } else { "" }), &r, dragging, None, cx)
    }

    /// The film look's strength (in Looks).
    pub fn look_amount_slider(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.editor.as_ref() else { return div().into_any_element() };
        let r = e.recipe.clone();
        let dragging = e.drag.as_ref().map(|d| d.knob);
        let n = (Knob::LookAmount.get(&r) * 100.0).round() as i32;
        self.slider_row_text(Knob::LookAmount, "Amount", n.to_string(), &r, dragging, None, cx)
    }

    pub fn film_row(&self, i: usize, r: &Recipe, dragging: Option<Knob>, cx: &mut Context<Self>) -> AnyElement {
        let k = Knob::Film(i);
        let label = (FILM_FIELDS[i].show)(k.get(r));
        self.slider_row_text(k, FILM_FIELDS[i].label, label, r, dragging, None, cx)
    }

    /// The slider being dragged, if any.
    pub fn edit_dragging(&self) -> Option<Knob> {
        self.editor.as_ref().and_then(|e| e.drag.as_ref().map(|d| d.knob))
    }

    fn field_row(&self, i: usize, r: &Recipe, dragging: Option<Knob>, cx: &mut Context<Self>) -> AnyElement {
        let f = &FIELDS[i];
        let k = Knob::Field(i);
        let v = k.get(r);
        let label = show(f, v);
        self.slider_row_text(k, f.label, label, r, dragging, None, cx)
    }

    fn slider_row(&self, k: Knob, label: &str, n: i32, r: &Recipe, dragging: Option<Knob>, tint: Option<u32>, cx: &mut Context<Self>) -> AnyElement {
        let text = match k {
            Knob::SplitHue(_) => format!("{n}°"),
            _ if n > 0 => format!("+{n}"),
            _ => n.to_string(),
        };
        self.slider_row_text(k, label, text, r, dragging, tint, cx)
    }

    /// A label, the value, and a track filled from the neutral point to the value. Drag
    /// anywhere on the row (Alt or Shift: fine), scroll to nudge, double-click to reset.
    fn slider_row_text(&self, k: Knob, label: &str, value: String, r: &Recipe, dragging: Option<Knob>, tint: Option<u32>, cx: &mut Context<Self>) -> AnyElement {
        const TRACK: f32 = PANEL_W - 32.0;
        let (lo, hi, def) = k.range();
        let v = k.get(r);
        let pos = |x: f32| ((x - lo) / (hi - lo)).clamp(0.0, 1.0) * TRACK;
        let (a, b) = (pos(def.min(v)), pos(def.max(v)));
        let changed = match k {
            Knob::SplitHue(_) => false,
            _ => (v - def).abs() > 1e-4,
        };
        let held = dragging == Some(k);
        let accent = tint.unwrap_or(pal().accent);
        let colours = track_colours(k);
        let key = format!("{k:?}");
        div()
            .id(gpui::SharedString::from(format!("e-row-{key}")))
            .flex()
            .flex_col()
            .gap(px(3.))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .flex()
                    .text_size(px(12.))
                    .child(div().flex_1().when(tint.is_some(), |d| d.flex().items_center().gap(px(6.)).child(div().size(px(8.)).rounded_full().bg(rgb(accent)))).child(label.to_string()))
                    .child(div().text_color(rgb(if changed || held { pal().text } else { pal().text_dim })).child(value)),
            )
            .child(
                div()
                    .relative()
                    .w(px(TRACK))
                    .h(px(4.))
                    .rounded_full()
                    .bg(rgba(pal().hairline))
                    .when_some(colours, |d, c| d.child(gradient_track(&c, TRACK)))
                    .when(track_colours(k).is_none(), |d| d.child(div().absolute().left(px(a)).w(px((b - a).max(0.0))).top_0().bottom_0().rounded_full().bg(rgb(accent))))
                    .child(
                        div()
                            .absolute()
                            .left(px(pos(v) - 5.0))
                            .top(px(-3.))
                            .size(px(10.))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgba(0x00000030))
                            .when(held, |d| d.size(px(12.)).top(px(-4.)).left(px(pos(v) - 6.0))),
                    ),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.knob_down(k, ev, TRACK, cx)
            }))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                // only a deliberate scroll with a modifier nudges: plain scrolling scrolls the panel
                if ev.modifiers.control || ev.modifiers.alt {
                    cx.stop_propagation();
                    this.knob_wheel(k, ev, cx)
                }
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_match_recipe_defaults() {
        let d = Recipe::default();
        for f in FIELDS {
            assert_eq!((f.get)(&d), f.def, "{}", f.key);
            assert!(f.min <= f.def && f.def <= f.max, "{}", f.key);
        }
        for g in Group::ALL {
            assert!(!g.edited(&d), "{g:?}");
        }
    }

    #[test]
    fn knobs_set_and_reset() {
        let mut r = Recipe::default();
        let i = FIELDS.iter().position(|f| f.key == "wb_temp").unwrap();
        Knob::Field(i).set(&mut r, 6543.0);
        assert_eq!(r.wb_temp, 6540);
        assert!(Group::Colour.edited(&r));
        Knob::Hsl(2, 1).set(&mut r, 0.5);
        assert_eq!(r.hsl[7], 0.5);
        Knob::SplitHue(true).set(&mut r, 200.0);
        assert!((hue_of(&r.split_highlight_hex) - 200.0).abs() < 2.0);
        Group::Mix.neutral(&mut r);
        Group::Colour.neutral(&mut r);
        Group::Split.neutral(&mut r);
        assert!(r.is_identity());
    }

    #[test]
    fn labels() {
        let f = |k: &str| FIELDS.iter().find(|f| f.key == k).unwrap();
        assert_eq!(show(f("exposure"), 0.5), "+0.50");
        assert_eq!(show(f("contrast"), -0.25), "-25");
        assert_eq!(show(f("wb_temp"), 6540.0), "6550 K");
        assert_eq!(show(f("grain_amount"), 0.3), "30");
    }
}

/// Today's (year, month, day), local time (the stamp's fallback, as the server does).
fn chrono_today() -> (i32, u32, u32) {
    use chrono::Datelike;
    let d = chrono::Local::now().date_naive();
    (d.year(), d.month(), d.day())
}
