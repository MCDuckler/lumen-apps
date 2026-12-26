//! Every place keeps where it was left: the photo at the top, Years/Months/All, and its
//! filters. Going back, coming again and starting the app bring them back.
//!
//! A place is remembered by a photo, not by a distance, so it holds when the window, the tile
//! size or the library changed meanwhile; if that photo is gone, by its date.

use crate::{browse::Filter, library::{Item, Scope}, Level, Photos};
use gpui::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// So near the top counts as the top: new photos then show up in view.
const TOP: f32 = 8.0;
/// Places kept in the file.
const KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub id: String,
    /// Its date when it was remembered.
    pub dt: Option<String>,
    /// How far below the grid's top edge it was.
    pub y: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// None: at the top.
    pub at: Option<Anchor>,
    pub level: Level,
    pub filter: Filter,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    server: String,
    library: i64,
    last: Option<Scope>,
    /// Oldest first.
    places: Vec<(Scope, Place)>,
}

#[derive(Default)]
pub struct Places {
    f: File,
    written: String,
}

/// Places the file keeps (what is hidden or deleted stays out of it).
fn kept(s: Scope) -> bool {
    !matches!(s, Scope::Hidden | Scope::Deleted | Scope::Rejected | Scope::Duplicates | Scope::Imported | Scope::Board(_))
}

fn path() -> Option<std::path::PathBuf> {
    dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("lumen-photos/places.json"))
}

impl Places {
    pub fn load(server: &str) -> Places {
        let f = path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice::<File>(&b).ok()).filter(|f| f.server == server);
        Places { f: f.unwrap_or_else(|| File { server: server.into(), ..Default::default() }), written: String::new() }
    }

    pub fn last(&self) -> Scope {
        self.f.last.unwrap_or(Scope::Library)
    }

    pub fn get(&self, s: Scope) -> Place {
        self.f.places.iter().find(|(k, _)| *k == s).map(|(_, p)| p.clone()).unwrap_or_default()
    }

    pub fn set(&mut self, s: Scope, p: Place) {
        self.f.places.retain(|(k, _)| *k != s);
        self.f.places.push((s, p));
        if kept(s) {
            self.f.last = Some(s);
        }
    }

    /// The server's library: true if these places are from another one (they are forgotten).
    pub fn is_other(&mut self, library: i64) -> bool {
        let other = self.f.library != library && !self.f.places.is_empty();
        if other {
            self.f.places.clear();
            self.f.last = None;
        }
        self.f.library = library;
        other
    }

    fn json(&self) -> String {
        let all: Vec<_> = self.f.places.iter().filter(|(s, _)| kept(*s)).cloned().collect();
        let places = all[all.len().saturating_sub(KEEP)..].to_vec();
        serde_json::to_string(&File { server: self.f.server.clone(), library: self.f.library, last: self.f.last, places }).unwrap_or_default()
    }

    /// Writes the file if anything changed.
    pub fn save(&mut self) {
        let s = self.json();
        let Some(p) = path().filter(|_| s != self.written) else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("part");
        if std::fs::write(&tmp, &s).and_then(|_| std::fs::rename(&tmp, &p)).is_ok() {
            self.written = s;
        }
    }
}

/// Where `a` is in `view`: the photo itself, else (in date order) the first one not newer than
/// it was (`newest` first; the other way round for oldest first).
pub fn find(items: &[Item], view: &[usize], index: Option<usize>, a: &Anchor, by_date: bool, newest: bool) -> Option<usize> {
    if let Some(i) = index.filter(|&i| !by_date || items[i].capture_dt == a.dt) {
        if let Some(p) = view.iter().position(|&v| v == i) {
            return Some(p);
        }
    }
    let dt = a.dt.as_deref().filter(|_| by_date && !view.is_empty())?;
    let past = |i: usize| {
        let d = items[i].capture_dt.as_deref().unwrap_or("");
        if newest { d <= dt } else { d >= dt }
    };
    Some(view.iter().position(|&i| past(i)).unwrap_or(view.len() - 1))
}

/// The search started from here: where the grid was, and what was selected.
pub struct BeforeSearch {
    pub place: Place,
    sel: HashSet<String>,
}

impl Photos {
    fn anchor_of(&self, i: usize, y: f32) -> Option<Anchor> {
        self.lib.items.get(i).map(|it| Anchor { id: it.id.clone(), dt: it.capture_dt.clone(), y })
    }

    /// The first photo in view and where it is, from the last frame (so it holds while the
    /// library changes under it). None: at the top.
    pub fn top_photo(&self) -> Option<Anchor> {
        let top = self.scroll_y();
        if top < TOP {
            return None;
        }
        // the frame may have been drawn at another scroll position
        let moved = self.drawn_at - top;
        let edge = self.edge_h() + crate::HEADER_H;
        self.drawn
            .iter()
            .map(|(id, r)| (id, r.x, r.y + moved, r.h))
            .filter(|(_, _, y, h)| y + h * 0.6 > edge)
            .min_by(|a, b| a.2.total_cmp(&b.2).then(a.1.total_cmp(&b.1)))
            .map(|(id, _, y, _)| Anchor { id: id.clone(), dt: self.lib.get(id).and_then(|i| i.capture_dt.clone()), y })
    }

    /// Where the grid is now, on any level.
    fn at_now(&self) -> Option<Anchor> {
        // not there yet: still loading
        if let Some(a) = &self.pending_place {
            return Some(a.clone());
        }
        if self.level == Level::All {
            return self.top_photo();
        }
        let y = self.scroll_y();
        match &self.level_from {
            // still where the level opened: the exact photo it was opened from
            Some((a, at)) if (at - y).abs() < 2.0 => a.clone(),
            // the card as far down the window as the window is down the content
            _ if y < TOP => None,
            _ => {
                let vp = self.viewport.get();
                let max = (self.layout.height - vp.h).max(1.0);
                let ci = self.layout.nearest(vp.w / 2.0, y + vp.h * (y / max).min(1.0))?;
                self.anchor_of(self.cards.get(ci)?.item_first(&self.view)?, self.edge_h() + crate::HEADER_H)
            }
        }
    }

    fn here(&self) -> Place {
        match &self.before_search {
            Some(b) => Place { filter: self.filter.clone(), ..b.place.clone() },
            None => Place { at: self.at_now(), level: self.level, filter: self.filter.clone() },
        }
    }

    /// Notes where the current place is.
    pub fn keep_place(&mut self) {
        // boards and the Albums page have no photo to hold on to
        if self.board_active() || matches!(self.scope, Scope::Board(_)) {
            return;
        }
        let p = if self.in_albums() { Place::default() } else { self.here() };
        self.places.set(self.scope, p);
    }

    /// Puts the grid where `p` was; the next layout finds the photo.
    pub fn show_place(&mut self, p: Place) {
        self.filter = p.filter;
        self.level = if self.sort.by_date() { p.level } else { Level::All };
        self.pending_place = p.at;
        self.level_from = None;
        self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
    }

    /// Another level, on the same date.
    pub fn move_level(&mut self, level: Level) {
        let at = self.at_now();
        self.level = level;
        self.level_from = (level != Level::All).then(|| (at.clone(), 0.0));
        self.pending_place = at;
        self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
    }

    /// After a layout: scrolls to the place asked for, once its photos are there.
    pub fn settle_place(&mut self, height: f32) {
        if self.view.is_empty() {
            return;
        }
        let max = (self.layout.height - height).max(0.0);
        if let Some(a) = self.pending_place.take() {
            let pos = find(&self.lib.items, &self.view, self.lib.index_of(&a.id), &a, self.sort.by_date() && self.group_keys.is_none(), self.sort != crate::browse::Sort::Oldest);
            let to = pos.and_then(|pos| match self.level {
                Level::All => self.layout.rect(pos).map(|r| r.y - a.y),
                _ => self.layout.rect(self.cards.iter().rposition(|c| c.first <= pos)?).map(|r| r.y - self.edge_h() - 24.0),
            });
            if let Some(to) = to {
                self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-to.clamp(0.0, max))));
            }
        }
        // asked for a card (zoomed or clicked into a level): that is where the level opened
        if let Some((pos, _, fy, py)) = self.pending_anchor.take() {
            if let Some(r) = self.layout.rect(pos) {
                self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-(r.y + fy * r.h - py).clamp(0.0, max))));
                if self.level != Level::All {
                    let a = self.cards.get(pos).and_then(|c| c.item_first(&self.view)).and_then(|i| self.anchor_of(i, self.edge_h() + crate::HEADER_H));
                    self.level_from = Some((a, 0.0));
                }
            }
        }
        let y = self.scroll_y();
        if let Some(l) = self.level_from.as_mut().filter(|l| l.1 == 0.0) {
            l.1 = y;
        }
    }

    pub fn search_starts(&mut self) {
        if self.before_search.is_none() && !self.in_albums() {
            self.before_search = Some(BeforeSearch { place: self.here(), sel: self.sel.clone() });
        }
    }

    /// Back to where the search began, or, if a found photo was picked, to that photo.
    pub fn search_ends(&mut self) {
        let Some(b) = self.before_search.take() else { return };
        let picked = (b.sel != self.sel).then(|| self.view.iter().copied().find(|&i| self.sel.contains(&self.lib.items[i].id))).flatten();
        match picked.and_then(|i| self.anchor_of(i, self.viewport.get().h / 3.0)) {
            Some(a) => {
                self.level = Level::All;
                self.pending_place = Some(a);
            }
            None => self.show_place(Place { filter: self.filter.clone(), ..b.place }),
        }
    }

    /// Going to another place while a search is on: that place is what it returns to.
    pub fn search_moves(&mut self, to: &Place) -> bool {
        let Some(b) = self.before_search.as_mut() else { return false };
        b.place = to.clone();
        b.sel.clear();
        true
    }

    /// The places are another library's: start at the Library.
    pub fn check_places(&mut self, library: i64, cx: &mut Context<Self>) {
        if self.places.is_other(library) {
            self.show_place(Place::default());
            self.scope = Scope::Library;
            self.view_dirty = true;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<Item> {
        // newest first, as the library keeps them
        ["2026:05:03", "2026:05:02", "2026:05:01", "2025:01:01"].iter().enumerate().map(|(i, d)| serde_json::from_value(serde_json::json!({"id": format!("p{i}"), "capture_dt": format!("{d} 10:00:00")})).unwrap()).collect()
    }

    #[test]
    fn finds_the_photo_or_its_date() {
        let it = items();
        let a = |id: &str, dt: &str| Anchor { id: id.into(), dt: Some(format!("{dt} 10:00:00")), y: 90. };
        let all = [0, 1, 2, 3];
        assert_eq!(find(&it, &all, Some(2), &a("p2", "2026:05:01"), true, true), Some(2));
        // filtered out: the next older one; gone from the library: the same
        assert_eq!(find(&it, &[0, 2, 3], Some(1), &a("p1", "2026:05:02"), true, true), Some(1));
        assert_eq!(find(&it, &all, None, &a("gone", "2025:12:24"), true, true), Some(3));
        assert_eq!(find(&it, &all, None, &a("gone", "2001:01:01"), true, true), Some(3), "older than all: the last");
        // its date was changed: stay at the old date, don't run after it
        assert_eq!(find(&it, &all, Some(3), &a("p3", "2026:05:02"), true, true), Some(1));
        // oldest first
        assert_eq!(find(&it, &[3, 2, 0], Some(1), &a("p1", "2026:05:02"), true, false), Some(2));
        // by rating there is no date to go by
        assert_eq!(find(&it, &[0, 2, 3], Some(1), &a("p1", "2026:05:02"), false, true), None);
        assert_eq!(find(&it, &[], None, &a("p1", "2026:05:02"), true, true), None);
    }

    #[test]
    fn the_file_keeps_places_but_not_hidden_ones() {
        let mut p = Places { f: File { server: "s".into(), library: 7, ..Default::default() }, ..Default::default() };
        let here = Place { at: Some(Anchor { id: "a".into(), dt: None, y: 12.5 }), level: Level::Months, filter: Filter { min_rating: 4, kind: Some(crate::browse::Kind::Raw), camera: Some("X".into()), ..Default::default() } };
        p.set(Scope::Album(3), here.clone());
        p.set(Scope::Hidden, here.clone());
        let f: File = serde_json::from_str(&p.json()).unwrap();
        assert_eq!((f.last, f.library, f.places), (Some(Scope::Album(3)), 7, vec![(Scope::Album(3), here.clone())]));
        assert_eq!(p.get(Scope::Hidden), here, "kept while the app runs");
        for i in 0..300 {
            p.set(Scope::Folder(i), Place::default());
        }
        assert_eq!(serde_json::from_str::<File>(&p.json()).unwrap().places.len(), KEEP);
        assert!(!p.is_other(7));
        assert!(p.is_other(8));
        assert_eq!((p.last(), p.get(Scope::Album(3))), (Scope::Library, Place::default()));
    }
}
