//! Remembered choices: ~/.config/lumen/photos.conf, `key=value` lines.

use crate::{layout::Arrange, library::Source};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub size: (f32, f32),
    pub arrange: Arrange,
    pub tile: f32,
    pub source: Source,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { size: (1180., 760.), arrange: Arrange::Square, tile: 150., source: Source::All }
    }
}

fn path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|c| c.join("lumen/photos.conf"))
}

pub fn parse(text: &str) -> Settings {
    let mut s = Settings::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match (k.trim(), v.trim()) {
            ("size", v) => {
                if let Some((w, h)) = v.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))) {
                    s.size = (w.clamp(560., 5000.), h.clamp(380., 3000.));
                }
            }
            ("arrange", "justified") => s.arrange = Arrange::Justified,
            ("arrange", _) => s.arrange = Arrange::Square,
            ("tile", v) => s.tile = v.parse::<f32>().unwrap_or(150.).clamp(crate::MIN_TILE, crate::MAX_TILE),
            ("source", "camera") => s.source = Source::Camera,
            ("source", "pictures") => s.source = Source::Pictures,
            ("source", _) => s.source = Source::All,
            _ => {}
        }
    }
    s
}

pub fn format(s: &Settings) -> String {
    format!(
        "size={}x{}\narrange={}\ntile={:.0}\nsource={}\n",
        s.size.0.round(),
        s.size.1.round(),
        match s.arrange {
            Arrange::Square => "square",
            Arrange::Justified => "justified",
        },
        s.tile,
        match s.source {
            Source::All => "all",
            Source::Camera => "camera",
            Source::Pictures => "pictures",
        }
    )
}

pub fn load() -> Settings {
    parse(&path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default())
}

pub fn save(s: &Settings) {
    let Some(p) = path() else { return };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, format(s));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let s = Settings { size: (1400., 900.), arrange: Arrange::Justified, tile: 220., source: Source::Pictures };
        assert_eq!(parse(&format(&s)), s);
        assert_eq!(parse("tile=99999\nsize=10x10"), Settings { tile: crate::MAX_TILE, size: (560., 380.), ..Default::default() });
    }
}
