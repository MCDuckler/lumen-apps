//! Remembered choices: ~/.config/lumen/photos.conf, `key=value` lines.

use crate::{albums::{self, AlbumSort}, browse::Sort, card::{self, Format}, layout::Arrange, library::Source};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub size: (f32, f32),
    pub arrange: Arrange,
    pub tile: f32,
    pub source: Source,
    /// Star ratings drawn on grid tiles (else only on hover).
    pub ratings: bool,
    pub sidebar: bool,
    /// Sidebar sections folded shut ("Pinned", "Recent Albums", …).
    pub folded: Vec<String>,
    /// Sidebar rows that hold a list, folded open ("Folders", "Boards", …).
    pub opened: Vec<String>,
    pub sort: Sort,
    /// Fold bursts into stacks.
    pub stacks: bool,
    /// Print frame around photos (grid and viewer).
    pub frame: crate::frames::Frame,
    /// The Albums page: order and cover size.
    pub albums_sort: AlbumSort,
    pub albums_card: f32,
    /// Albums photos were last added to, newest first.
    pub recent_albums: Vec<i64>,
    /// Albums used last (opened or added to), newest first: the sidebar's Recent Albums.
    pub used_albums: Vec<i64>,
    /// Import from a card: files of a RAW + JPEG pair, tile width.
    pub import_format: Format,
    pub import_tile: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { size: (1180., 760.), arrange: Arrange::Square, tile: 150., source: Source::All, ratings: false, sidebar: true, folded: Vec::new(), opened: Vec::new(), sort: Sort::Newest, stacks: true, frame: Default::default(), albums_sort: AlbumSort::Recent, albums_card: albums::DEFAULT_CARD, recent_albums: Vec::new(), used_albums: Vec::new(), import_format: Format::Raw, import_tile: 170. }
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
            ("ratings", v) => s.ratings = v == "1",
            ("sidebar", v) => s.sidebar = v != "0",
            ("sort", v) => s.sort = Sort::ALL.into_iter().find(|x| format!("{x:?}").to_lowercase() == v).unwrap_or_default(),
            ("stacks", v) => s.stacks = v != "0",
            ("frame", v) => s.frame = crate::frames::Frame::parse(v),
            ("albums_order", v) => s.albums_sort = AlbumSort::parse(v),
            ("albums_card", v) => s.albums_card = v.parse::<f32>().unwrap_or(albums::DEFAULT_CARD).clamp(albums::MIN_CARD, albums::MAX_CARD),
            ("recent_albums", v) => s.recent_albums = v.split(',').filter_map(|x| x.trim().parse().ok()).collect(),
            ("import_format", v) => s.import_format = Format::parse(v),
            ("import_tile", v) => s.import_tile = v.parse::<f32>().unwrap_or(170.).clamp(card::MIN_TILE, card::MAX_TILE),
            ("used_albums", v) => s.used_albums = v.split(',').filter_map(|x| x.trim().parse().ok()).collect(),
            ("opened", v) => s.opened = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect(),
            ("folded", v) => s.folded = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect(),
            _ => {}
        }
    }
    s
}

pub fn format(s: &Settings) -> String {
    format!(
        "size={}x{}\narrange={}\ntile={:.0}\nsource={}\nratings={}\nsidebar={}\nfolded={}\nopened={}\nsort={}\nstacks={}\nframe={}\nalbums_order={}\nalbums_card={:.0}\nrecent_albums={}\nused_albums={}\nimport_format={}\nimport_tile={:.0}\n",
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
        },
        s.ratings as u8,
        s.sidebar as u8,
        s.folded.join(","),
        s.opened.join(","),
        format!("{:?}", s.sort).to_lowercase(),
        s.stacks as u8,
        s.frame.key(),
        s.albums_sort.key(),
        s.albums_card,
        s.recent_albums.iter().map(i64::to_string).collect::<Vec<_>>().join(","),
        s.used_albums.iter().map(i64::to_string).collect::<Vec<_>>().join(","),
        s.import_format.key(),
        s.import_tile,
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
        let s = Settings { size: (1400., 900.), arrange: Arrange::Justified, tile: 220., source: Source::Pictures, ratings: true, sidebar: false, folded: vec!["Pinned".into(), "Recent Albums".into()], opened: vec!["Folders".into()], sort: Sort::Rating, stacks: false, frame: crate::frames::Frame::Darkroom, albums_sort: AlbumSort::Size, albums_card: 260., recent_albums: vec![7, 3], used_albums: vec![9, 7], import_format: Format::Both, import_tile: 210. };
        assert_eq!(parse(&format(&s)), s);
        assert_eq!(parse("tile=99999\nsize=10x10"), Settings { tile: crate::MAX_TILE, size: (560., 380.), ..Default::default() });
    }
}
