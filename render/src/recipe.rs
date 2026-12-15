//! The edit recipe: a serde mirror of the server's `EditRecipe` (app/models.py). Unknown
//! fields are ignored and missing ones take the server's defaults, so any recipe the server
//! stores loads here and round-trips (the editor writes back only what it knows).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }
    }
}

impl Crop {
    pub fn is_full(&self) -> bool {
        self.x <= 1e-4 && self.y <= 1e-4 && self.w >= 0.9999 && self.h >= 0.9999
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LutSpec {
    pub name: String,
    #[serde(default = "one")]
    pub amount: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSpec {
    pub format: String,
    pub quality: u8,
    pub long_edge: Option<u32>,
}

impl Default for ExportSpec {
    fn default() -> Self {
        ExportSpec { format: "jpeg".into(), quality: 95, long_edge: None }
    }
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recipe {
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub wb_temp: i32,
    pub wb_tint: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub sharpening: f32,
    pub grain_amount: f32,
    pub grain_size: f32,
    pub grain_roughness: f32,
    pub dehaze: f32,
    pub bw_amount: f32,
    pub bw_mixer: Vec<f32>,
    pub vignette_amount: f32,
    pub vignette_feather: f32,
    pub vignette_midpoint: f32,
    pub vignette_roundness: f32,
    pub matte: f32,
    pub split_shadow_hex: String,
    pub split_shadow_sat: f32,
    pub split_highlight_hex: String,
    pub split_highlight_sat: f32,
    pub split_balance: f32,
    pub halation_amount: f32,
    pub halation_radius: f32,
    pub bloom_amount: f32,
    pub bloom_threshold: f32,
    pub bloom_radius: f32,
    pub light_leak: Option<String>,
    pub light_leak_amount: f32,
    pub film_border: Option<String>,
    pub date_stamp: bool,
    pub date_stamp_text: Option<String>,
    pub rotation: i32,
    pub tone_curve: Vec<f32>,
    pub hsl: Vec<f32>,
    pub crop: Crop,
    pub lut: Option<LutSpec>,
    pub export: ExportSpec,
}

impl Default for Recipe {
    fn default() -> Self {
        Recipe {
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            wb_temp: 5500,
            wb_tint: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
            sharpening: 0.0,
            grain_amount: 0.0,
            grain_size: 1.0,
            grain_roughness: 0.0,
            dehaze: 0.0,
            bw_amount: 0.0,
            bw_mixer: vec![0.0; 8],
            vignette_amount: 0.0,
            vignette_feather: 0.5,
            vignette_midpoint: 0.5,
            vignette_roundness: 0.5,
            matte: 0.0,
            split_shadow_hex: "#1f3a7a".into(),
            split_shadow_sat: 0.0,
            split_highlight_hex: "#f0c878".into(),
            split_highlight_sat: 0.0,
            split_balance: 0.0,
            halation_amount: 0.0,
            halation_radius: 0.5,
            bloom_amount: 0.0,
            bloom_threshold: 0.7,
            bloom_radius: 0.5,
            light_leak: None,
            light_leak_amount: 0.5,
            film_border: None,
            date_stamp: false,
            date_stamp_text: None,
            rotation: 0,
            tone_curve: vec![0.0, 0.25, 0.5, 0.75, 1.0],
            hsl: vec![0.0; 24],
            crop: Crop::default(),
            lut: None,
            export: ExportSpec::default(),
        }
    }
}

impl Recipe {
    pub fn from_json(v: &serde_json::Value) -> Recipe {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }

    /// True when the tone sliders, colour, effects and geometry are all neutral.
    pub fn is_identity(&self) -> bool {
        let d = Recipe::default();
        Recipe { export: d.export.clone(), sharpening: 0.0, ..self.clone() } == d
    }
}

/// "#rgb" / "#rrggbb" → 0..1 RGB; grey for anything else (as the server).
pub fn hex_rgb(hex: &str) -> [f32; 3] {
    let s = hex.trim_start_matches('#');
    let s: String = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_string() };
    if s.len() != 6 {
        return [0.5; 3];
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).map(|v| v as f32 / 255.0);
    match (p(0), p(2), p(4)) {
        (Ok(r), Ok(g), Ok(b)) => [r, g, b],
        _ => [0.5; 3],
    }
}
