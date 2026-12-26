//! Sort and filter (C1): how the current place is ordered and narrowed. Runs on the local copy
//! of the library, so it is instant. Sorting by date keeps the day sections; the other orders
//! get their own (★★★★★ … for rating, Edited / Not Edited, A–Z). Active filters show as
//! chips under the toolbar, each with ×; the View menu sets them.

use crate::library::Item;
use crate::Photos;
use gpui::{div, prelude::*, px, rgb, rgba, Action, AnyElement, Context};
use lumen_ui::controls::{symbol, tip};
use lumen_ui::menu::Item as MenuItem;
use lumen_ui::theme::pal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
    Rating,
    Edited,
    Name,
}

impl Sort {
    pub const ALL: [Sort; 5] = [Sort::Newest, Sort::Oldest, Sort::Rating, Sort::Edited, Sort::Name];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Newest => "Newest First",
            Sort::Oldest => "Oldest First",
            Sort::Rating => "Rating",
            Sort::Edited => "Recently Edited",
            Sort::Name => "File Name",
        }
    }

    /// Day sections only make sense in date order.
    pub fn by_date(self) -> bool {
        matches!(self, Sort::Newest | Sort::Oldest)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Kind {
    Photos,
    Videos,
    Raw,
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    /// Only ★N and up (0: off).
    pub min_rating: i32,
    pub unrated: bool,
    /// Some(true): only edited, Some(false): only unedited.
    pub edited: Option<bool>,
    pub kind: Option<Kind>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub favorites: bool,
    /// "*any" = any film, "*none" = no film, else a stock.
    pub film: Option<String>,
    /// Photos taken around the same time or place as one photo.
    #[serde(skip)]
    pub similar: Option<Similar>,
}

/// "Show Similar": the burst, the minutes around it, and the same spot that day.
#[derive(Clone, PartialEq, Debug)]
pub struct Similar {
    pub id: String,
    pub name: String,
    t: Option<i64>,
    day: String,
    gps: Option<[f64; 2]>,
}

/// Within this many seconds of the photo.
const SIMILAR_S: i64 = 10 * 60;
/// Within this many metres, the same day.
const SIMILAR_M: f64 = 150.0;

impl Similar {
    pub fn of(it: &Item) -> Similar {
        Similar { id: it.id.clone(), name: it.filename.clone(), t: seconds(it.capture_dt.as_deref()), day: it.day_key().to_string(), gps: it.gps }
    }

    fn admits(&self, it: &Item) -> bool {
        if it.id == self.id {
            return true;
        }
        if let (Some(a), Some(b)) = (self.t, seconds(it.capture_dt.as_deref())) {
            if (a - b).abs() <= SIMILAR_S {
                return true;
            }
        }
        match (self.gps, it.gps) {
            (Some(a), Some(b)) => it.day_key() == self.day && metres(a, b) <= SIMILAR_M,
            _ => false,
        }
    }
}

/// "2026:02:23 19:08:13" / "2026-02-23T19:08:13…" → seconds since 1970 (no time zone: only
/// differences matter).
pub fn seconds(dt: Option<&str>) -> Option<i64> {
    let n: Vec<i64> = dt?.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).take(6).map(|s| s.parse().unwrap_or(0)).collect();
    if n.len() < 3 {
        return None;
    }
    let (y, m, d) = (n[0], n[1], n[2]);
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let g = |i: usize| n.get(i).copied().unwrap_or(0);
    Some(days * 86400 + g(3) * 3600 + g(4) * 60 + g(5))
}

fn metres(a: [f64; 2], b: [f64; 2]) -> f64 {
    let r = 6_371_000.0;
    let (la1, la2) = (a[0].to_radians(), b[0].to_radians());
    let dla = la2 - la1;
    let dlo = (b[1] - a[1]).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

impl Filter {
    pub fn active(&self) -> bool {
        *self != Filter::default()
    }

    pub fn admits(&self, it: &Item) -> bool {
        (self.min_rating == 0 || it.rating >= self.min_rating)
            && (!self.unrated || it.rating == 0)
            && self.edited.is_none_or(|e| it.has_edit == e)
            && match self.kind {
                None => true,
                Some(Kind::Photos) => it.kind != "video",
                Some(Kind::Videos) => it.kind == "video",
                Some(Kind::Raw) => it.kind == "raw",
            }
            && self.camera.as_ref().is_none_or(|c| it.camera.as_ref() == Some(c))
            && self.lens.as_ref().is_none_or(|l| it.lens.as_ref() == Some(l))
            && (!self.favorites || it.favorite)
            && match self.film.as_deref() {
                None => true,
                Some("*any") => it.film.is_some(),
                Some("*none") => it.film.is_none(),
                Some(s) => it.film.as_deref() == Some(s),
            }
            && self.similar.as_ref().is_none_or(|s| s.admits(it))
    }

    /// The chips: (label, which part to clear).
    pub fn chips(&self) -> Vec<(String, Part)> {
        let mut out = Vec::new();
        if self.min_rating > 0 {
            out.push((format!("{}{}", "★".repeat(self.min_rating as usize), if self.min_rating < 5 { " and up" } else { "" }), Part::Rating));
        }
        if self.unrated {
            out.push(("Unrated".into(), Part::Unrated));
        }
        if let Some(e) = self.edited {
            out.push((if e { "Edited" } else { "Not Edited" }.into(), Part::Edited));
        }
        if let Some(k) = self.kind {
            out.push((
                match k {
                    Kind::Photos => "Photos Only",
                    Kind::Videos => "Videos Only",
                    Kind::Raw => "RAW Only",
                }
                .into(),
                Part::Kind,
            ));
        }
        if let Some(c) = &self.camera {
            out.push((camera_name(c), Part::Camera));
        }
        if let Some(l) = &self.lens {
            out.push((l.clone(), Part::Lens));
        }
        if self.favorites {
            out.push(("Favourites".into(), Part::Favorites));
        }
        match self.film.as_deref() {
            None => {}
            Some("*any") => out.push(("Film Simulation".into(), Part::Film)),
            Some("*none") => out.push(("No Film".into(), Part::Film)),
            Some(s) => out.push((p3k_render::film::label(s).to_string(), Part::Film)),
        }
        if let Some(s) = &self.similar {
            out.push((format!("Similar to {}", s.name), Part::Similar));
        }
        out
    }

    pub fn clear(&mut self, p: Part) {
        match p {
            Part::Rating => self.min_rating = 0,
            Part::Unrated => self.unrated = false,
            Part::Edited => self.edited = None,
            Part::Kind => self.kind = None,
            Part::Camera => self.camera = None,
            Part::Lens => self.lens = None,
            Part::Favorites => self.favorites = false,
            Part::Film => self.film = None,
            Part::Similar => self.similar = None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Rating,
    Unrated,
    Edited,
    Kind,
    Camera,
    Lens,
    Favorites,
    Film,
    Similar,
}

/// "SONY ILCE-7M3" → "Sony α7 III" style names for the cameras this library has; others as-is.
pub fn camera_name(c: &str) -> String {
    let known = [("ILCE-7M2", "Sony α7 II"), ("ILCE-7M3", "Sony α7 III"), ("ILCE-7M4", "Sony α7 IV"), ("ILCE-7RM3", "Sony α7R III")];
    known.iter().find(|(k, _)| c.contains(k)).map(|(_, v)| v.to_string()).unwrap_or_else(|| c.to_string())
}

/// Orders `view` (library indices, newest first) by `sort`; returns section keys for the
/// orders that don't use day sections.
pub fn order(items: &[Item], view: &mut Vec<usize>, sort: Sort) -> Option<Vec<String>> {
    match sort {
        Sort::Newest => None,
        Sort::Oldest => {
            view.reverse();
            None
        }
        Sort::Rating => {
            // stable: newest first within a rating
            view.sort_by_key(|&i| std::cmp::Reverse(items[i].rating.max(0)));
            Some(view.iter().map(|&i| format!("rat:{}", items[i].rating.max(0))).collect())
        }
        Sort::Edited => {
            view.sort_by(|&a, &b| {
                let (x, y) = (&items[a], &items[b]);
                y.has_edit.cmp(&x.has_edit).then(y.edited_at.unwrap_or(0.0).total_cmp(&x.edited_at.unwrap_or(0.0)))
            });
            Some(view.iter().map(|&i| format!("ed:{}", items[i].has_edit as u8)).collect())
        }
        Sort::Name => {
            view.sort_by_cached_key(|&i| items[i].filename.to_lowercase());
            Some(view.iter().map(|_| "name:".to_string()).collect())
        }
    }
}

/// A section title for a sort key, or None (a date or other key).
pub fn section_title(key: &str) -> Option<String> {
    if let Some(r) = key.strip_prefix("rat:") {
        let n: usize = r.parse().unwrap_or(0);
        return Some(if n == 0 { "Unrated".into() } else { "★".repeat(n) });
    }
    if let Some(e) = key.strip_prefix("ed:") {
        return Some(if e == "1" { "Edited" } else { "Not Edited" }.into());
    }
    if key == "name:" {
        return Some("By File Name".into());
    }
    None
}

/// Sort / filter choices from a menu (they carry a value, so one action each kind).
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct SetSort(pub usize);

#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct SetFilter(pub FilterChoice);

#[derive(Clone, PartialEq, Deserialize, Debug)]
pub enum FilterChoice {
    MinRating(i32),
    Unrated,
    Edited(Option<bool>),
    Kind(Option<u8>),
    Camera(Option<String>),
    Lens(Option<String>),
    Favorites,
    Film(Option<String>),
    Clear,
}

impl Photos {
    pub fn set_sort(&mut self, s: Sort, cx: &mut Context<Self>) {
        if self.sort == s {
            return;
        }
        self.sort = s;
        // other orders mix days and months: show every photo
        if !s.by_date() && self.level != crate::Level::All {
            self.level = crate::Level::All;
        }
        if !s.by_date() {
            self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        self.view_dirty = true;
        self.remember();
        cx.notify();
    }

    pub fn set_filter(&mut self, c: FilterChoice, cx: &mut Context<Self>) {
        let f = &mut self.filter;
        match c {
            FilterChoice::MinRating(n) => {
                f.min_rating = if f.min_rating == n { 0 } else { n };
                f.unrated = false;
            }
            FilterChoice::Unrated => {
                f.unrated = !f.unrated;
                f.min_rating = 0;
            }
            FilterChoice::Edited(e) => f.edited = if f.edited == e { None } else { e },
            FilterChoice::Kind(k) => {
                let k = k.map(|k| [Kind::Photos, Kind::Videos, Kind::Raw][k as usize % 3]);
                f.kind = if f.kind == k { None } else { k };
            }
            FilterChoice::Camera(c) => f.camera = if f.camera == c { None } else { c },
            FilterChoice::Lens(l) => f.lens = if f.lens == l { None } else { l },
            FilterChoice::Favorites => f.favorites = !f.favorites,
            FilterChoice::Film(s) => f.film = if f.film == s { None } else { s },
            FilterChoice::Clear => *f = Filter::default(),
        }
        self.view_dirty = true;
        cx.notify();
    }

    /// The Sort By and Filter submenus of the View menu.
    pub fn browse_menu_items(&self) -> Vec<MenuItem> {
        let sort = MenuItem::sub(
            "Sort By",
            Sort::ALL
                .iter()
                .enumerate()
                .map(|(i, s)| MenuItem::Action { label: s.label().into(), shortcut: None, action: Box::new(SetSort(i)), enabled: true, checked: self.sort == *s })
                .collect(),
        );
        let f = &self.filter;
        let act = |label: String, c: FilterChoice, checked: bool| MenuItem::Action { label: label.into(), shortcut: None, action: Box::new(SetFilter(c)), enabled: true, checked };
        let mut rows = vec![];
        for n in (1..=5).rev() {
            rows.push(act(format!("{}{}", "★".repeat(n as usize), if n < 5 { " and Up" } else { "" }), FilterChoice::MinRating(n), f.min_rating == n));
        }
        rows.push(act("Unrated".into(), FilterChoice::Unrated, f.unrated));
        rows.push(MenuItem::Separator);
        rows.push(act("Edited".into(), FilterChoice::Edited(Some(true)), f.edited == Some(true)));
        rows.push(act("Not Edited".into(), FilterChoice::Edited(Some(false)), f.edited == Some(false)));
        rows.push(act("Favourites".into(), FilterChoice::Favorites, f.favorites));
        // film: any, none, and the stocks used here
        let mut stocks: std::collections::HashMap<String, usize> = Default::default();
        for &i in &self.unfiltered {
            if let Some(s) = &self.lib.items[i].film {
                *stocks.entry(s.clone()).or_default() += 1;
            }
        }
        let mut film_rows = vec![
            act("Any Film Simulation".into(), FilterChoice::Film(Some("*any".into())), f.film.as_deref() == Some("*any")),
            act("No Film".into(), FilterChoice::Film(Some("*none".into())), f.film.as_deref() == Some("*none")),
        ];
        if !stocks.is_empty() {
            film_rows.push(MenuItem::Separator);
            let mut v: Vec<_> = stocks.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            for (s, n) in v {
                film_rows.push(act(format!("{} ({})", p3k_render::film::label(&s), crate::view::group(n)), FilterChoice::Film(Some(s.clone())), f.film.as_ref() == Some(&s)));
            }
        }
        rows.push(MenuItem::sub("Film", film_rows));
        rows.push(MenuItem::Separator);
        for (i, k) in ["Photos Only", "Videos Only", "RAW Only"].into_iter().enumerate() {
            let kind = [Kind::Photos, Kind::Videos, Kind::Raw][i];
            rows.push(act(k.into(), FilterChoice::Kind(Some(i as u8)), f.kind == Some(kind)));
        }
        // cameras and lenses this place has, most used first
        let (cams, lenses) = self.place_gear();
        if !cams.is_empty() {
            rows.push(MenuItem::Separator);
            rows.push(MenuItem::sub(
                "Camera",
                cams.into_iter().map(|(c, n)| act(format!("{} ({})", camera_name(&c), crate::view::group(n)), FilterChoice::Camera(Some(c.clone())), f.camera.as_ref() == Some(&c))).collect(),
            ));
        }
        if !lenses.is_empty() {
            rows.push(MenuItem::sub(
                "Lens",
                lenses.into_iter().map(|(l, n)| act(format!("{l} ({})", crate::view::group(n)), FilterChoice::Lens(Some(l.clone())), f.lens.as_ref() == Some(&l))).collect(),
            ));
        }
        if f.active() {
            rows.push(MenuItem::Separator);
            rows.push(act("Clear Filters".into(), FilterChoice::Clear, false));
        }
        vec![sort, MenuItem::sub("Filter", rows)]
    }

    /// (camera, count) and (lens, count) over the place before filtering, most used first.
    fn place_gear(&self) -> (Vec<(String, usize)>, Vec<(String, usize)>) {
        let mut cams: std::collections::HashMap<String, usize> = Default::default();
        let mut lenses: std::collections::HashMap<String, usize> = Default::default();
        for &i in &self.unfiltered {
            let it = &self.lib.items[i];
            if let Some(c) = it.camera.as_ref().filter(|c| !c.trim().is_empty()) {
                *cams.entry(c.clone()).or_default() += 1;
            }
            if let Some(l) = it.lens.as_ref().filter(|l| !l.trim().is_empty()) {
                *lenses.entry(l.clone()).or_default() += 1;
            }
        }
        let top = |m: std::collections::HashMap<String, usize>| {
            let mut v: Vec<_> = m.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            v.truncate(20);
            v
        };
        (top(cams), top(lenses))
    }

    /// Height of the chip bar under the toolbar (0: none).
    pub fn chips_h(&self) -> f32 {
        if self.filter.active() && self.viewer.is_none() && !self.in_albums() {
            34.0
        } else {
            0.0
        }
    }

    /// The active filters as chips, with × each and Clear All.
    pub fn chips_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.chips_h() == 0.0 {
            return None;
        }
        let chips = self.filter.chips();
        let many = chips.len() > 1;
        Some(
            div()
                .h(px(self.chips_h()))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(6.))
                .children(chips.into_iter().enumerate().map(|(i, (label, part))| {
                    div()
                        .id(("chip", i))
                        .h(px(24.))
                        .pl(px(10.))
                        .pr(px(4.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .bg(rgba((pal().accent << 8) | 0x33))
                        .text_size(px(12.))
                        .child(label)
                        .child(
                            div()
                                .id(("chip-x", i))
                                .size(px(18.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(pal().hover)))
                                .child(symbol("window-close", 10., pal().text))
                                .tooltip(tip("Remove this filter"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.filter.clear(part);
                                    this.view_dirty = true;
                                    cx.notify();
                                })),
                        )
                }))
                .when(many, |d| {
                    d.child(
                        div()
                            .id("chips-clear")
                            .px(px(8.))
                            .text_size(px(12.))
                            .text_color(rgb(pal().accent))
                            .cursor_pointer()
                            .child("Clear All")
                            .on_click(cx.listener(|this, _, _, cx| this.set_filter(FilterChoice::Clear, cx))),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, rating: i32, edited: bool, name: &str) -> Item {
        let mut it: Item = serde_json::from_value(serde_json::json!({"id": id, "filename": name})).unwrap();
        it.rating = rating;
        it.has_edit = edited;
        it.edited_at = edited.then_some(rating as f64);
        it
    }

    #[test]
    fn filters_and_orders() {
        let items = vec![item("a", 5, true, "b.jpg"), item("b", 0, false, "C.jpg"), item("c", 3, true, "a.jpg"), item("d", 5, false, "d.jpg")];
        let f = Filter { min_rating: 4, ..Default::default() };
        assert_eq!(items.iter().filter(|i| f.admits(i)).count(), 2);
        let f = Filter { unrated: true, ..Default::default() };
        assert_eq!(items.iter().filter(|i| f.admits(i)).map(|i| i.id.as_str()).collect::<Vec<_>>(), ["b"]);
        let mut v = vec![0, 1, 2, 3];
        let keys = order(&items, &mut v, Sort::Rating).unwrap();
        assert_eq!(v, [0, 3, 2, 1]);
        assert_eq!(keys[0], "rat:5");
        let mut v = vec![0, 1, 2, 3];
        order(&items, &mut v, Sort::Name);
        assert_eq!(v, [2, 0, 1, 3]);
        let mut v = vec![0, 1, 2, 3];
        order(&items, &mut v, Sort::Edited);
        assert_eq!(v, [0, 2, 1, 3]);
        assert_eq!(section_title("rat:3").as_deref(), Some("★★★"));
        assert_eq!(camera_name("SONY ILCE-7M3"), "Sony α7 III");
    }
    #[test]
    fn film_and_favourite_filters() {
        let mut a: Item = serde_json::from_str(r#"{"id":"a"}"#).unwrap();
        let mut b = a.clone();
        a.film = Some("kodak_portra_160".into());
        b.favorite = true;
        let f = |film: Option<&str>, fav: bool| Filter { film: film.map(Into::into), favorites: fav, ..Default::default() };
        assert!(f(Some("*any"), false).admits(&a) && !f(Some("*any"), false).admits(&b));
        assert!(f(Some("*none"), false).admits(&b) && !f(Some("*none"), false).admits(&a));
        assert!(f(Some("kodak_portra_160"), false).admits(&a) && !f(Some("kodak_ektar_100"), false).admits(&a));
        assert!(f(None, true).admits(&b) && !f(None, true).admits(&a));
    }


    #[test]
    fn similar_is_the_minutes_and_the_spot() {
        let mk = |id: &str, dt: &str, gps: Option<[f64; 2]>| {
            let mut it = item(id, 0, false, id);
            it.capture_dt = Some(dt.into());
            it.gps = gps;
            it
        };
        let at = [31.10, -7.90];
        let me = mk("a", "2026:02:23 19:08:13", Some(at));
        let f = Filter { similar: Some(Similar::of(&me)), ..Default::default() };
        assert!(f.admits(&me));
        assert!(f.admits(&mk("burst", "2026-02-23T19:08:14", None)));
        assert!(f.admits(&mk("minutes", "2026:02:23 19:17:00", None)));
        assert!(!f.admits(&mk("later", "2026:02:23 19:30:00", None)));
        assert!(f.admits(&mk("spot", "2026:02:23 23:00:00", Some([31.1005, -7.9004]))));
        assert!(!f.admits(&mk("next day", "2026:02:24 19:08:13", Some(at))));
        assert!(!f.admits(&mk("far", "2026:02:23 22:00:00", Some([31.2, -7.9]))));
        assert_eq!(seconds(Some("1970:01:02 00:00:01")), Some(86401));
    }
}
