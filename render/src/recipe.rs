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

/// Physical film simulation (the server's `FilmSpec`; see `crate::film`). Exposure and white
/// balance act before the film, the other sliders on the print; LUT, halation and bloom don't
/// apply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilmSpec {
    pub stock: String,
    /// None: the stock's own print paper
    pub paper: Option<String>,
    pub auto_exposure: bool,
    /// negative over/under exposure, stops (the print is re-balanced)
    pub negative_ev: f32,
    /// print exposure, stops
    pub print_ev: f32,
    /// enlarger filtration shift from neutral, Kodak CC (+Y bluer, +M greener print)
    pub y_filter: f32,
    pub m_filter: f32,
    pub contrast: f32,
    pub couplers: f32,
    pub halation: f32,
    pub grain: f32,
    pub grain_size: f32,
    /// long edge of the frame on film, mm
    pub format_mm: f32,
    /// diffusion filter (bloom): "" (none), "promist", "black_promist", "glimmer"
    pub diffusion: String,
    pub diffusion_amount: f32,
    pub diffusion_size: f32,
}

impl Default for FilmSpec {
    fn default() -> Self {
        FilmSpec {
            stock: "kodak_portra_400".into(),
            paper: None,
            auto_exposure: true,
            negative_ev: 0.0,
            print_ev: 0.0,
            y_filter: 0.0,
            m_filter: 0.0,
            contrast: 1.0,
            couplers: 1.0,
            halation: 1.0,
            grain: 1.0,
            grain_size: 1.0,
            format_mm: 36.0,
            diffusion: String::new(),
            diffusion_amount: 0.5,
            diffusion_size: 1.0,
        }
    }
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
    /// Fine rotation, degrees clockwise (after `rotation`, before the crop).
    pub straighten: f32,
    pub tone_curve: Vec<f32>,
    pub hsl: Vec<f32>,
    pub crop: Crop,
    pub lut: Option<LutSpec>,
    pub film: Option<FilmSpec>,
    pub export: ExportSpec,
    /// Fields this build doesn't know (a newer server's): kept so a save doesn't drop them.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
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
            straighten: 0.0,
            tone_curve: vec![0.0, 0.25, 0.5, 0.75, 1.0],
            hsl: vec![0.0; 24],
            crop: Crop::default(),
            lut: None,
            film: None,
            export: ExportSpec::default(),
            extra: serde_json::Map::new(),
        }
    }
}

impl Recipe {
    pub fn from_json(v: &serde_json::Value) -> Recipe {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }

    /// As JSON for the server, numbers written the way they read (0.3, not 0.30000001192…).
    pub fn to_json(&self) -> serde_json::Value {
        fn clean(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Number(n) if n.is_f64() => {
                    let f = n.as_f64().unwrap_or(0.0);
                    if let Some(c) = (f as f32).to_string().parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
                        *n = c;
                    }
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(clean),
                serde_json::Value::Object(o) => o.values_mut().for_each(clean),
                _ => {}
            }
        }
        let mut v = serde_json::to_value(self).unwrap_or_default();
        clean(&mut v);
        v
    }

    /// True when the tone sliders, colour, effects and geometry are all neutral.
    pub fn is_identity(&self) -> bool {
        let d = Recipe::default();
        Recipe { export: d.export.clone(), sharpening: 0.0, extra: d.extra.clone(), ..self.clone() } == d
    }
}

/// 0..1 RGB → "#rrggbb".
pub fn rgb_hex(c: [f32; 3]) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_unknown_fields() {
        let v = serde_json::json!({"exposure": 0.5, "straighten": 1.5});
        let r = Recipe::from_json(&v);
        assert_eq!(r.exposure, 0.5);
        assert_eq!(serde_json::to_value(&r).unwrap()["straighten"], 1.5);
        assert!(!r.is_identity());
        assert!(Recipe::default().is_identity());
        assert_eq!(rgb_hex(hex_rgb("#1f3a7a")), "#1f3a7a");
        let r = Recipe { exposure: 2.99, contrast: 0.3, ..Recipe::default() };
        let j = r.to_json();
        assert_eq!(j["exposure"].to_string(), "2.99");
        assert_eq!(j["contrast"].to_string(), "0.3");
        assert_eq!(j["wb_temp"], 5500);
    }
}
