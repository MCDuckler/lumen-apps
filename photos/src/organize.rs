//! Organising: albums (Photoshopper's, so they can feed published galleries), duplicates,
//! undo/redo of every library change, the context menus, sheets (new album, rename, confirm,
//! album picker) and dragging photos onto albums or out to other apps.
//!
//! Albums are the publish gesture in Photoshopper: adding a photo to an album that feeds a
//! gallery puts it online, deleting such an album takes the gallery down. Both say so first.

use crate::{api, library::Scope, Photos};
use gpui::{
    div, prelude::*, px, rgb, rgba, App, Context, Entity, ExternalDragPayload, FileDragPaths, FocusHandle, Focusable,
    MouseButton, MouseDownEvent, Pixels, Point, Render, Subscription, WeakEntity, Window,
};
use lumen_ui::{
    controls::{button, button_prominent, symbol},
    input::{InputEvent, TextInput},
    menu::Item as MenuItem,
    theme::*,
};
use serde_json::Value;
use std::cell::RefCell;
use std::sync::Arc;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A change that can be made again: what Ctrl+Z does is the op recorded for the last change.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Rating(Vec<(String, i32)>),
    Favorite(Vec<(String, bool)>),
    Hidden(Vec<(String, bool)>),
    Trash(Vec<String>),
    Restore(Vec<String>),
    AlbumAdd(i64, Vec<String>),
    AlbumRemove(i64, Vec<String>),
    /// Turn these photos by `deg` (±90).
    Rotate(Vec<String>, i32),
    /// Pasted adjustments: `undoing` puts each photo's own recipe back (None = unedited),
    /// otherwise the paste is laid on again.
    Recipes { olds: Vec<(String, Option<(Value, Option<i64>)>)>, paste: Value, fields: Vec<String>, undoing: bool },
    /// Give (`add`) or take away a keyword; `ids` = only the photos it changes.
    Keyword { ids: Vec<String>, keyword: String, add: bool },
    /// Each photo's caption (None = none).
    Caption(Vec<(String, Option<String>)>),
    /// Sets each photo's recipe (None: no edit); `other` is what they had before.
    RecipeSwap { set: Vec<(String, Option<(Value, Option<i64>)>)>, other: Vec<(String, Option<(Value, Option<i64>)>)> },
    /// Capture dates moved by this many seconds.
    ShiftDates(Vec<String>, i64),
    /// Board items set to these states (None = not on the board).
    Board { board: i64, items: Vec<(String, Option<crate::board::Item>)> },
}

/// Recipe fields that belong to one photo (its framing and output): never copied.
pub const OWN_FIELDS: [&str; 3] = ["crop", "rotation", "export"];

impl Op {
    pub fn label(&self) -> &'static str {
        match self {
            Op::Rating(_) => "Rating",
            Op::Favorite(_) => "Favourite",
            Op::Hidden(_) => "Hide",
            Op::Trash(_) => "Recover",
            Op::Restore(_) => "Delete",
            Op::AlbumAdd(..) => "Remove from Album",
            Op::AlbumRemove(..) => "Add to Album",
            Op::ShiftDates(..) => "Adjust Date",
            Op::Rotate(..) => "Rotate",
            Op::Recipes { undoing: true, .. } => "Paste Adjustments",
            Op::Recipes { .. } => "Undo Paste",
            Op::Keyword { add: true, .. } => "Remove Keyword",
            Op::Keyword { .. } => "Add Keyword",
            Op::Caption(_) => "Caption",
            Op::RecipeSwap { .. } => "Film Change",
            Op::Board { .. } => "Board Change",
        }
    }
}

/// Groups `(id, value)` pairs by value: one request per distinct value.
pub fn group_by<V: Copy + PartialEq>(pairs: &[(String, V)]) -> Vec<(V, Vec<String>)> {
    let mut out: Vec<(V, Vec<String>)> = Vec::new();
    for (id, v) in pairs {
        match out.iter_mut().find(|(k, _)| k == v) {
            Some((_, ids)) => ids.push(id.clone()),
            None => out.push((*v, vec![id.clone()])),
        }
    }
    out
}

pub struct Toast {
    pub text: String,
    pub undo: bool,
    pub at: Instant,
    /// A finished export: [Show in Files] opens this folder.
    pub reveal: Option<PathBuf>,
    /// Work in progress: stays until replaced.
    pub sticky: bool,
}

pub enum Sheet {
    NewAlbum { input: Entity<TextInput>, ids: Vec<String>, _sub: Subscription },
    Rename { album: i64, input: Entity<TextInput>, _sub: Subscription },
    RenameBoard { board: i64, input: Entity<TextInput>, _sub: Subscription },
    ConfirmDeleteBoard { board: i64 },
    ConfirmFrameAlbums { jobs: Vec<crate::board::view::FrameAlbum> },
    ConfirmDelete { album: i64 },
    /// Add to Album.
    Picker(crate::picker::Picker),
    /// Go To (Ctrl+P).
    GoTo(crate::goto::Palette),
    Export { ids: Vec<String> },
    Publish { album: i64, input: Entity<TextInput>, _sub: Subscription },
    Unpublish { gallery: i64 },
    /// The gallery link as a QR code: `width`² modules, row-major, true = dark.
    GalleryQr { title: String, url: String, width: usize, dark: Vec<bool> },
    Keywords { ids: Vec<String>, input: Entity<TextInput>, _sub: Subscription },
    /// Every shortcut, by group (from the command table).
    Shortcuts,
    /// Name a new preset (None) or rename one.
    PresetName { preset: Option<i64>, input: Entity<TextInput>, _sub: Subscription },
    PresetApplyLinked { preset: i64, count: usize },
    /// Adjust Date & Time: `first`/`last` = the earliest and latest capture dates.
    AdjustDates { ids: Vec<String>, first: chrono::NaiveDateTime, last: chrono::NaiveDateTime, adjusted: Vec<String>, input: Entity<TextInput>, _sub: Subscription },
    /// Convert LUT Looks to Film: the server's count (None: still counting), the stock, and
    /// whether exposure resets.
    FilmConvert { plan: Option<serde_json::Value>, stock: String, reset_exposure: bool },
    Tool(crate::tools::Tool),
    /// Undo Film Conversion (the backup it restores).
    FilmRevert { backup: String },
}

#[derive(Default)]
pub struct Organize {
    pub albums: Vec<api::Album>,
    pub members: HashMap<i64, Vec<String>>,
    members_pending: HashSet<i64>,
    /// Goes up with every album change: members fetched before one are stale.
    members_gen: u64,
    pub dups: Option<Vec<Vec<String>>>,
    /// Albums photos were last added to, newest first.
    pub recent: Vec<i64>,
    /// Albums used last (opened or added to), newest first.
    pub used: Vec<i64>,
    /// The sidebar's Recent Albums in the order they show: it only changes for an album that
    /// is not among them, so rows don't move under the pointer.
    pub side: Vec<i64>,
    /// A command picked in Go To: runs once the window has the keyboard again.
    pub run_next: Option<Box<dyn gpui::Action>>,
    /// Text Go To hands on to the photo search.
    pub search_next: Option<String>,
    pub undo: Vec<Op>,
    pub redo: Vec<Op>,
    pub toast: Option<Toast>,
    pub sheet: Option<Sheet>,
    /// The album a sidebar context menu was opened on.
    pub menu_album: Option<i64>,
    pub focus_next: Option<FocusHandle>,
    /// Copied adjustments (a recipe).
    pub clipboard: Option<Value>,
    /// Recently Imported: (label, when, photo ids), newest first.
    pub imports: Option<Vec<(String, f64, Vec<String>)>>,
}

const TOAST_FOR: Duration = Duration::from_secs(6);
const UNDO_DEPTH: usize = 100;

impl Photos {
    pub fn album(&self, id: i64) -> Option<&api::Album> {
        self.org.albums.iter().find(|a| a.id == id)
    }

    /// The title of what is shown.
    pub fn place_name(&self) -> String {
        match self.scope {
            Scope::Album(id) => self.album(id).map(|a| a.name.clone()).unwrap_or_else(|| "Album".into()),
            Scope::Folder(key) => self.folder_tree.name(key).unwrap_or_else(|| "Folder".into()),
            Scope::Board(id) => self.board_name(id),
            s => s.name().to_string(),
        }
    }

    pub fn load_albums(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async { api::albums() }).await;
            let _ = this.update(cx, |t, cx| match res {
                Err(e) => t.load_failed("the albums", e, |t, cx| t.load_albums(cx), cx),
                Ok(a) => {
                    t.org.albums = a;
                    t.albums.loaded = true;
                    t.refresh_goto(cx);
                    // the menus tick the albums a photo is in; the Albums page shows dates
                    t.load_all_members(cx);
                    if let Scope::Album(id) = t.scope {
                        if t.album(id).is_none() {
                            t.set_scope(Scope::Library, cx);
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load_members(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.org.members_pending.insert(id) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::album_members(id) }).await;
            let _ = this.update(cx, |t, cx| {
                t.org.members_pending.remove(&id);
                match res {
                    Ok(m) => {
                        t.org.members.insert(id, m);
                        t.view_dirty = true;
                        cx.notify();
                    }
                    Err(e) => {
                        let again: crate::Retry = std::rc::Rc::new(move |t: &mut Photos, cx: &mut Context<Photos>| t.load_members(id, cx));
                        t.failed(format!("Couldn't load the album: {e}"), Some(again), cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The members of every album not loaded yet (dates and skimming on the Albums page), in one
    /// go. What fails stays out: those cards just show less.
    pub fn load_all_members(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.org.albums.iter().map(|a| a.id).filter(|id| !self.org.members.contains_key(id) && !self.org.members_pending.contains(id)).collect();
        if ids.is_empty() {
            return;
        }
        self.org.members_pending.extend(&ids);
        let gen = self.org.members_gen;
        cx.spawn(async move |this, cx| {
            let ids2 = ids.clone();
            let got: Vec<(i64, Vec<String>)> =
                cx.background_executor().spawn(async move { ids2.into_iter().filter_map(|id| Some((id, api::album_members(id).ok()?))).collect() }).await;
            let _ = this.update(cx, |t, cx| {
                for id in &ids {
                    t.org.members_pending.remove(id);
                }
                if t.org.members_gen != gen {
                    // an album changed meanwhile: fetch again
                    if let Scope::Album(a) = t.scope {
                        t.load_members(a, cx);
                    }
                    return t.load_all_members(cx);
                }
                t.org.members.extend(got);
                t.view_dirty = true;
                // opened before its members came, and they didn't: this one reports the error
                if let Scope::Album(a) = t.scope {
                    if !t.org.members.contains_key(&a) {
                        t.load_members(a, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_duplicates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async { api::duplicates() }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(g) => {
                    t.org.dups = Some(g);
                    t.view_dirty = true;
                    cx.notify();
                }
                Err(e) => t.load_failed("the duplicates", e, |t, cx| t.load_duplicates(cx), cx),
            });
        })
        .detach();
    }

    /// Album rows of the change log: refresh the list and the members that changed.
    pub fn album_changes(&mut self, rows: &[Value], cx: &mut Context<Self>) {
        let mut touched = HashSet::new();
        let mut any = false;
        for r in rows {
            let kind = r["kind"].as_str().unwrap_or("");
            if matches!(kind, "album" | "album_delete" | "album_add" | "album_remove") {
                any = true;
                if let Some(a) = r["album_id"].as_i64() {
                    touched.insert(a);
                }
            }
        }
        if !any {
            return;
        }
        self.org.members_gen += 1;
        self.load_albums(cx);
        for a in touched {
            if self.org.members.remove(&a).is_some() || self.scope == Scope::Album(a) {
                self.load_members(a, cx);
            }
        }
        if self.scope == Scope::Duplicates {
            self.load_duplicates(cx);
        }
    }

    // ------------------------------------------------------------------ undo

    pub fn record(&mut self, op: Op) {
        self.org.undo.push(op);
        if self.org.undo.len() > UNDO_DEPTH {
            self.org.undo.remove(0);
        }
        self.org.redo.clear();
    }

    pub fn toast(&mut self, text: impl Into<String>, undo: bool, cx: &mut Context<Self>) {
        self.show_toast(Toast { text: text.into(), undo, at: Instant::now(), reveal: None, sticky: false }, cx);
    }

    pub fn show_toast(&mut self, toast: Toast, cx: &mut Context<Self>) {
        self.org.toast = Some(toast);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FOR + Duration::from_millis(50)).await;
            let _ = this.update(cx, |t, cx| {
                if t.org.toast.as_ref().is_some_and(|x| !x.sticky && x.at.elapsed() >= TOAST_FOR) {
                    t.org.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.org.undo.pop() else { return };
        let label = op.label();
        let inv = self.apply_op(op, cx);
        self.org.redo.push(inv);
        self.toast(format!("Undid {label}"), false, cx);
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.org.redo.pop() else { return };
        let inv = self.apply_op(op, cx);
        self.org.undo.push(inv);
        self.toast("Redone", false, cx);
    }

    /// Makes the change `op` describes (locally at once, then on the server) and returns the op
    /// that takes it back.
    pub fn apply_op(&mut self, op: Op, cx: &mut Context<Self>) -> Op {
        let op = match op {
            Op::Board { board, items } => return self.apply_board_op(board, items, cx),
            op => op,
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let inv = match &op {
            Op::Rating(p) => Op::Rating(p.iter().filter_map(|(id, _)| Some((id.clone(), self.lib.get(id)?.rating))).collect()),
            Op::Favorite(p) => Op::Favorite(p.iter().filter_map(|(id, _)| Some((id.clone(), self.lib.get(id)?.favorite))).collect()),
            Op::Hidden(p) => Op::Hidden(p.iter().filter_map(|(id, _)| Some((id.clone(), self.lib.get(id)?.hidden))).collect()),
            Op::Trash(ids) => Op::Restore(ids.clone()),
            Op::Restore(ids) => Op::Trash(ids.clone()),
            Op::AlbumAdd(a, ids) => Op::AlbumRemove(*a, ids.clone()),
            Op::AlbumRemove(a, ids) => Op::AlbumAdd(*a, ids.clone()),
            Op::Rotate(ids, d) => Op::Rotate(ids.clone(), -d),
            Op::ShiftDates(ids, s) => Op::ShiftDates(ids.clone(), -s),
            Op::Recipes { olds, paste, fields, undoing } => Op::Recipes { olds: olds.clone(), paste: paste.clone(), fields: fields.clone(), undoing: !undoing },
            Op::Keyword { ids, keyword, add } => Op::Keyword { ids: ids.clone(), keyword: keyword.clone(), add: !add },
            Op::Caption(p) => Op::Caption(p.iter().filter_map(|(id, _)| Some((id.clone(), self.lib.get(id)?.caption.clone()))).collect()),
            Op::RecipeSwap { set, other } => Op::RecipeSwap { set: other.clone(), other: set.clone() },
            Op::Board { .. } => unreachable!(),
        };
        // locally
        let lib = &mut self.lib;
        match &op {
            Op::Rating(p) => p.iter().for_each(|(id, v)| lib.edit(id, |it| it.rating = *v)),
            Op::Favorite(p) => p.iter().for_each(|(id, v)| lib.edit(id, |it| it.favorite = *v)),
            Op::Hidden(p) => p.iter().for_each(|(id, v)| lib.edit(id, |it| it.hidden = *v)),
            Op::Trash(ids) => ids.iter().for_each(|id| lib.edit(id, |it| it.deleted_at = Some(now))),
            Op::Restore(ids) => ids.iter().for_each(|id| lib.edit(id, |it| it.deleted_at = None)),
            Op::AlbumAdd(a, ids) => {
                if let Some(m) = self.org.members.get_mut(a) {
                    m.extend(ids.iter().filter(|id| !m.contains(id)).cloned().collect::<Vec<_>>());
                }
            }
            Op::AlbumRemove(a, ids) => {
                if let Some(m) = self.org.members.get_mut(a) {
                    m.retain(|id| !ids.contains(id));
                }
            }
            // A quarter turn swaps the tile's sides now; the server's edit brings the rest.
            Op::Rotate(ids, d) if d % 180 != 0 => ids.iter().for_each(|id| lib.edit(id, |it| std::mem::swap(&mut it.w, &mut it.h))),
            Op::Rotate(..) | Op::Recipes { .. } | Op::RecipeSwap { .. } | Op::Board { .. } => {}
            Op::Keyword { ids, keyword, add } => ids.iter().for_each(|id| {
                lib.edit(id, |it| {
                    let k = keyword.to_lowercase();
                    it.keywords.retain(|x| x.to_lowercase() != k);
                    if *add {
                        it.keywords.push(keyword.clone());
                    }
                })
            }),
            Op::Caption(p) => p.iter().for_each(|(id, c)| lib.edit(id, |it| it.caption = c.clone())),
            Op::ShiftDates(ids, s) => ids.iter().for_each(|id| {
                lib.edit(id, |it| {
                    if let Some(new) = it.capture_dt.as_deref().and_then(|d| crate::dates::shifted(d, *s)) {
                        if it.capture_dt_camera.is_none() {
                            it.capture_dt_camera = it.capture_dt.clone();
                        }
                        if it.capture_dt_camera.as_deref() == Some(new.as_str()) {
                            it.capture_dt_camera = None;
                        }
                        it.capture_dt = Some(new);
                    }
                })
            }),
        }
        self.view_dirty = true;
        self.cache_dirty = true;
        cx.notify();
        self.server(
            move || match &op {
                Op::Rating(p) => group_by(&p).into_iter().try_for_each(|(v, ids)| api::set_rating(&ids, v)),
                Op::Favorite(p) => group_by(&p).into_iter().try_for_each(|(v, ids)| api::set_flags(&ids, Some(v), None)),
                Op::Hidden(p) => group_by(&p).into_iter().try_for_each(|(v, ids)| api::set_flags(&ids, None, Some(v))),
                Op::Trash(ids) => api::trash(&ids, true).map(|_| ()),
                Op::Restore(ids) => api::restore(&ids).map(|_| ()),
                Op::AlbumAdd(a, ids) => api::album_add(*a, ids),
                Op::Keyword { ids, keyword, add } => {
                    let k = vec![keyword.clone()];
                    if *add { api::set_meta(&ids, None, &k, &[]) } else { api::set_meta(&ids, None, &[], &k) }
                }
                Op::Caption(p) => {
                    // One request per distinct caption.
                    let mut groups: Vec<(Option<String>, Vec<String>)> = Vec::new();
                    for (id, c) in p.iter().cloned() {
                        match groups.iter_mut().find(|(k, _)| *k == c) {
                            Some((_, ids)) => ids.push(id),
                            None => groups.push((c, vec![id])),
                        }
                    }
                    groups.into_iter().try_for_each(|(c, ids)| api::set_meta(&ids, Some(c.as_deref().unwrap_or("")), &[], &[]))
                }
                Op::AlbumRemove(a, ids) => api::album_remove(*a, ids),
                Op::Board { .. } => Ok(()),
                Op::ShiftDates(ids, s) => api::shift_dates(ids, Some(*s)),
                Op::Rotate(ids, d) => ids.iter().try_for_each(|id| {
                    let (mut r, preset) = api::get_edit(id)?.unwrap_or((serde_json::json!({}), None));
                    let cur = r["rotation"].as_i64().unwrap_or(0) as i32;
                    r["rotation"] = ((cur + *d).rem_euclid(360)).into();
                    api::put_edit(id, &r, preset)
                }),
                Op::RecipeSwap { set, .. } => set.iter().try_for_each(|(id, r)| match r {
                    Some((r, p)) => api::put_edit(id, r, *p),
                    None => api::clear_edit(id),
                }),
                Op::Recipes { olds, paste, fields, undoing } => {
                    if *undoing {
                        olds.iter().try_for_each(|(id, old)| match old {
                            Some((r, p)) => api::put_edit(id, r, *p),
                            None => api::clear_edit(id),
                        })
                    } else {
                        let ids: Vec<String> = olds.iter().map(|(id, _)| id.clone()).collect();
                        api::merge_edit(&ids, paste, fields)
                    }
                }
            },
            cx,
        );
        inv
    }

    /// Runs a server call off the UI thread; a failure shows in the status bar.
    /// A failure offers to run it again.
    pub fn server(&mut self, f: impl Fn() -> Result<(), api::ApiError> + Send + Sync + 'static, cx: &mut Context<Self>) {
        self.server_call(Arc::new(f), cx)
    }

    fn server_call(&mut self, f: Arc<dyn Fn() -> Result<(), api::ApiError> + Send + Sync>, cx: &mut Context<Self>) {
        let g = f.clone();
        cx.spawn(async move |this, cx| {
            if let Err(e) = cx.background_executor().spawn(async move { g() }).await {
                let _ = this.update(cx, |t, cx| {
                    let again: crate::Retry = std::rc::Rc::new(move |t: &mut Photos, cx: &mut Context<Photos>| t.server_call(f.clone(), cx));
                    t.failed(e.to_string(), Some(again), cx);
                });
            }
        })
        .detach();
    }

    /// A load that failed: say so, with a Retry that runs `again`.
    fn load_failed(&mut self, what: &str, e: api::ApiError, again: fn(&mut Photos, &mut Context<Photos>), cx: &mut Context<Self>) {
        self.failed(format!("Couldn't load {what}: {e}"), Some(std::rc::Rc::new(move |t: &mut Photos, cx: &mut Context<Photos>| again(t, cx))), cx);
    }

    // ------------------------------------------------------------------ adjustments

    /// The photos an edit gesture applies to: the one in the viewer, else the selection
    /// (videos can't be edited).
    pub fn edit_targets(&self) -> Vec<String> {
        let ids = match &self.viewer {
            Some(v) => vec![v.id.clone()],
            None => self.selected_ids(),
        };
        ids.into_iter().filter(|id| self.lib.get(id).is_some_and(|i| !i.is_video())).collect()
    }

    pub fn rotate(&mut self, deg: i32, cx: &mut Context<Self>) {
        let ids = self.edit_targets();
        if ids.is_empty() {
            return;
        }
        let inv = self.apply_op(Op::Rotate(ids, deg), cx);
        self.record(inv);
        if let Some(v) = self.viewer.as_mut() {
            v.reset_zoom();
        }
    }

    pub fn copy_adjustments(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.edit_targets().into_iter().next() else { return };
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::get_edit(&id) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(Some((r, _))) => {
                    t.org.clipboard = Some(r);
                    t.toast("Copied adjustments", false, cx);
                }
                Ok(None) => t.toast("This photo has no adjustments to copy", false, cx),
                Err(e) => {
                    t.notice = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lays the copied adjustments over the selection (each keeps its own crop and turn).
    pub fn paste_adjustments(&mut self, cx: &mut Context<Self>) {
        let Some(paste) = self.org.clipboard.clone() else {
            self.toast("Copy adjustments first (Ctrl+Shift+C)", false, cx);
            return;
        };
        let ids = self.edit_targets();
        if ids.is_empty() {
            return;
        }
        let fields: Vec<String> = paste.as_object().map(|o| o.keys().filter(|k| !OWN_FIELDS.contains(&k.as_str())).cloned().collect()).unwrap_or_default();
        if fields.is_empty() {
            self.toast("The copied adjustments only turn or crop", false, cx);
            return;
        }
        let n = ids.len();
        cx.spawn(async move |this, cx| {
            // What each photo had: the undo.
            let res = cx
                .background_executor()
                .spawn(async move {
                    let olds = ids.iter().map(|id| Ok((id.clone(), api::get_edit(id)?))).collect::<Result<Vec<_>, api::ApiError>>()?;
                    let ids: Vec<String> = olds.iter().map(|(id, _)| id.clone()).collect();
                    api::merge_edit(&ids, &paste, &fields)?;
                    Ok::<_, api::ApiError>(Op::Recipes { olds, paste, fields, undoing: true })
                })
                .await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(op) => {
                    t.record(op);
                    t.toast(format!("Pasted adjustments onto {}", if n == 1 { "1 photo".to_string() } else { format!("{n} photos") }), true, cx);
                }
                Err(e) => {
                    t.notice = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load_imports(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async { api::imports() }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(v) => {
                    t.org.imports = Some(v);
                    t.view_dirty = true;
                    cx.notify();
                }
                Err(e) => t.load_failed("the imports", e, |t, cx| t.load_imports(cx), cx),
            });
        })
        .detach();
    }

    /// "EllenTattoo · 6 December" for an import section key ("imp:N").
    pub fn import_title(&self, key: &str) -> String {
        let i: usize = key.trim_start_matches("imp:").parse().unwrap_or(0);
        let Some((label, at, _)) = self.org.imports.as_ref().and_then(|v| v.get(i)) else { return "Import".into() };
        let when = chrono::DateTime::from_timestamp(*at as i64, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%-d %B %Y").to_string())
            .unwrap_or_default();
        format!("{label} · {when}")
    }

    // ------------------------------------------------------------------ albums

    /// Adds photos to an album (undoable); says so when that publishes them.
    pub fn add_to_album(&mut self, album: i64, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let Some(a) = self.album(album).cloned() else { return };
        self.note_album(album);
        let have: HashSet<&String> = self.org.members.get(&album).map(|m| m.iter().collect()).unwrap_or_default();
        let new: Vec<String> = ids.into_iter().filter(|id| !have.contains(id)).collect();
        if new.is_empty() {
            self.toast(format!("Already in “{}”", a.name), false, cx);
            return;
        }
        let n = new.len();
        let inv = self.apply_op(Op::AlbumAdd(album, new), cx);
        self.record(inv);
        let what = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
        let text = if a.published > 0 {
            format!("Added {what} to “{}” (its published gallery updates)", a.name)
        } else {
            format!("Added {what} to “{}”", a.name)
        };
        self.toast(text, true, cx);
    }

    pub fn remove_from_album(&mut self, album: i64, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let n = ids.len();
        let inv = self.apply_op(Op::AlbumRemove(album, ids), cx);
        self.record(inv);
        self.sel.clear();
        let name = self.album(album).map(|a| a.name.clone()).unwrap_or_default();
        self.toast(format!("Removed {} from “{name}”", if n == 1 { "1 photo".into() } else { format!("{n} photos") }), true, cx);
    }

    fn unique_album_name(&self, base: &str) -> String {
        let taken: HashSet<String> = self.org.albums.iter().map(|a| a.name.to_lowercase()).collect();
        if !taken.contains(&base.to_lowercase()) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base} {n}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap()
    }

    pub fn start_new_album(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        let name = self.unique_album_name("New Album");
        let input = cx.new(|cx| TextInput::new(name, "Album name", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {}
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        self.org.sheet = Some(Sheet::NewAlbum { input, ids, _sub: sub });
        cx.notify();
    }

    pub fn start_rename_album(&mut self, album: i64, cx: &mut Context<Self>) {
        let Some(name) = self.album(album).map(|a| a.name.clone()) else { return };
        let input = cx.new(|cx| TextInput::new(name, "Album name", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {}
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        self.org.sheet = Some(Sheet::Rename { album, input, _sub: sub });
        cx.notify();
    }

    pub fn close_sheet(&mut self, cx: &mut Context<Self>) {
        if self.org.sheet.take().is_some() {
            self.org.focus_next = Some(self.focus.clone());
            cx.notify();
        }
    }

    /// Makes an album of `ids`; `go` = and shows it.
    pub fn create_album(&mut self, name: String, ids: Vec<String>, go: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let n2 = name.clone();
            let res = cx.background_executor().spawn(async move { api::create_album(&n2) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(a) => {
                    let id = a.id;
                    t.org.albums.push(a);
                    t.org.albums.sort_by_key(|a| a.name.to_lowercase());
                    t.org.members.insert(id, Vec::new());
                    if !ids.is_empty() {
                        let n = ids.len();
                        t.apply_op(Op::AlbumAdd(id, ids), cx);
                        t.toast(format!("New album “{name}” with {n} {}", if n == 1 { "photo" } else { "photos" }), false, cx);
                    }
                    t.note_album(id);
                    if go {
                        t.set_scope(Scope::Album(id), cx);
                    }
                    cx.notify();
                }
                Err(api::ApiError::Status(409, _)) => {
                    t.notice = Some(format!("There is already an album called “{name}”."));
                    cx.notify();
                }
                Err(e) => {
                    t.notice = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Enter / the sheet's main button.
    pub fn sheet_confirm(&mut self, cx: &mut Context<Self>) {
        if self.card_keeps_enter() {
            return cx.notify();
        }
        let Some(sheet) = self.org.sheet.take() else { return };
        self.org.focus_next = Some(self.focus.clone());
        match sheet {
            Sheet::Shortcuts => {}
            Sheet::Tool(t) => self.tool_confirm(t, cx),
            Sheet::PresetName { preset, input, .. } => {
                let name = input.read(cx).text().trim().to_string();
                self.finish_preset_name(preset, name, cx);
            }
            Sheet::PresetApplyLinked { preset, .. } => self.finish_apply_linked(preset, cx),
            Sheet::FilmConvert { plan, stock, reset_exposure } => {
                if plan.is_none() {
                    // still counting: keep the sheet
                    self.org.sheet = Some(Sheet::FilmConvert { plan, stock, reset_exposure });
                    return;
                }
                self.finish_film_convert(stock, reset_exposure, cx);
            }
            Sheet::FilmRevert { .. } => self.finish_film_revert(cx),
            Sheet::AdjustDates { ids, first, input, .. } => {
                let text = input.read(cx).text().to_string();
                self.finish_adjust_dates(ids, first, &text, cx);
            }
            Sheet::NewAlbum { input, ids, .. } => {
                let name = input.read(cx).text().trim().to_string();
                if name.is_empty() {
                    return;
                }
                self.create_album(name, ids, true, cx);
            }
            Sheet::Export { ids } => self.start_export(ids, cx),
            Sheet::Publish { album, input, .. } => {
                let title = input.read(cx).text().trim().to_string();
                self.publish(album, title, cx);
            }
            Sheet::Unpublish { gallery } => self.unpublish(gallery, cx),
            Sheet::GalleryQr { url, .. } => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                self.toast("Link copied", false, cx);
            }
            // Done: a keyword still in the field is added first.
            Sheet::Keywords { ids, input, .. } => {
                let text = input.read(cx).text().to_string();
                self.set_keyword(ids, &text, true, cx);
            }
            Sheet::RenameBoard { board, input, .. } => {
                let name = input.read(cx).text().to_string();
                self.rename_board(board, name, cx);
            }
            Sheet::ConfirmDeleteBoard { board } => self.delete_board(board, cx),
            Sheet::ConfirmFrameAlbums { jobs } => self.make_frame_albums(jobs, cx),
            Sheet::Rename { album, input, .. } => {
                let name = input.read(cx).text().trim().to_string();
                if name.is_empty() || self.album(album).is_some_and(|a| a.name == name) {
                    return;
                }
                if let Some(a) = self.org.albums.iter_mut().find(|a| a.id == album) {
                    a.name = name.clone();
                }
                cx.notify();
                self.server(move || api::rename_album(album, &name), cx);
            }
            Sheet::ConfirmDelete { album } => {
                self.org.albums.retain(|a| a.id != album);
                self.org.members.remove(&album);
                if self.scope == Scope::Album(album) {
                    self.set_scope(Scope::Library, cx);
                }
                cx.spawn(async move |this, cx| {
                    let res = cx.background_executor().spawn(async move { api::delete_album(album) }).await;
                    let _ = this.update(cx, |t, cx| {
                        match res {
                            Ok(gone) if !gone.is_empty() => t.toast(format!("Album deleted; its gallery {} is offline", gone.join(", ")), false, cx),
                            Ok(_) => t.toast("Album deleted (the photos stay in the library)", false, cx),
                            Err(e) => {
                                t.notice = Some(e.to_string());
                                t.load_albums(cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Sheet::Picker(p) => self.finish_picker(p, cx),
            Sheet::GoTo(p) => self.finish_goto(p, cx),
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ menus

    pub fn tile_menu(&mut self, pos: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::*;
        let Some(it) = self.item_at(pos).cloned() else { return };
        if !self.sel.contains(&it.id) {
            self.sel = HashSet::from([it.id.clone()]);
            self.cursor = Some(pos);
            self.anchor = Some(pos);
        }
        cx.notify();
        let ids = self.selected_ids();
        let n = ids.len();
        let all_fav = ids.iter().all(|id| self.lib.get(id).is_some_and(|i| i.favorite));
        let deleted = self.scope == Scope::Deleted;
        use crate::commands::{item, item_as};
        let in_album = matches!(self.scope, Scope::Album(_));
        let editable = !it.is_video();
        let mut items = vec![
            item(Open).enabled(n == 1),
            item(ToggleInfo).enabled(n == 1),
            item(crate::ShowSimilar).enabled(n == 1),
            item_as("Edit", EditPhoto).enabled(n == 1 && editable),
            MenuItem::Separator,
        ];
        if deleted {
            items.push(item(Restore));
        } else {
            let rating = if n == 1 { it.rating } else { -2 };
            items.extend([
                MenuItem::sub(
                    "Rate",
                    vec![
                        item(Rate5).checked(rating == 5),
                        item(Rate4).checked(rating == 4),
                        item(Rate3).checked(rating == 3),
                        item(Rate2).checked(rating == 2),
                        item(Rate1).checked(rating == 1),
                        MenuItem::Separator,
                        item(Rate0).checked(rating == 0),
                    ],
                ),
                item_as(if all_fav { "Unfavourite" } else { "Favourite" }, Favorite),
                item_as(if self.scope == Scope::Rejected { "Unreject" } else { "Reject" }, Reject),
                item_as(if self.scope == Scope::Hidden { "Unhide" } else { "Hide" }, Hide),
                MenuItem::Separator,
                self.add_to_album_menu(&ids),
                self.add_to_board_menu(),
            ]);
            if in_album {
                items.push(item(RemoveFromAlbum).key("Delete"));
            }
            items.extend([
                item(crate::Keywords),
                MenuItem::Separator,
                MenuItem::sub("Share", self.share_items()),
                MenuItem::Separator,
                item(RotateLeft).enabled(editable),
                item(RotateRight).enabled(editable),
                item(CopyAdjustments).enabled(n == 1 && editable),
                item(PasteAdjustments).enabled(self.org.clipboard.is_some() && editable),
                self.film_menu(editable),
            ]);
        }
        items.extend([MenuItem::Separator, item(ShowInFiles).enabled(n == 1)]);
        if !deleted {
            let label = if n == 1 { "Delete Photo" } else { "Delete Photos" };
            items.extend([MenuItem::Separator, if in_album { item_as(label, TrashForce) } else { item_as(label, Trash) }]);
        }
        lumen_ui::menu::open(window, at, items, cx);
    }

    pub fn board_row_menu(&mut self, board: i64, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = vec![MenuItem::new("Open", crate::board::view::OpenBoard(board))];
        // an album's board is named after its album
        if self.boards.list.iter().any(|b| b.id == board && b.album_id.is_none()) {
            items.push(MenuItem::new("Rename Board…", crate::board::view::BoardRowCmd(board, 0)));
        }
        items.extend([MenuItem::Separator, MenuItem::new("Delete Board…", crate::board::view::BoardRowCmd(board, 1))]);
        lumen_ui::menu::open(window, at, items, cx);
    }

    pub fn start_rename_board(&mut self, board: i64, cx: &mut Context<Self>) {
        let name = self.board_name(board);
        let input = cx.new(|cx| TextInput::new(name, "Board name", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {}
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        self.org.sheet = Some(Sheet::RenameBoard { board, input, _sub: sub });
        cx.notify();
    }

    pub fn album_menu(&mut self, album: i64, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.org.menu_album = Some(album);
        let published = self.album(album).is_some_and(|a| a.published > 0);
        use crate::albums::AlbumDo;
        let (pinned, chosen) = self.album(album).map_or((false, false), |a| (a.pinned, a.cover_chosen));
        let mut items = vec![MenuItem::new(if pinned { "Unpin" } else { "Pin to Top" }, AlbumDo::Pin(album, !pinned)), MenuItem::new("Rename Album…", crate::RenameAlbum)];
        if let Some(photo) = self.skimmed(album) {
            items.push(MenuItem::new("Use This Photo as Cover", AlbumDo::Cover(album, Some(photo))));
        }
        if chosen {
            items.push(MenuItem::new("Automatic Cover", AlbumDo::Cover(album, None)));
        }
        items.extend(self.gallery_items(album));
        items.extend([
            MenuItem::Separator,
            MenuItem::new(if published { "Delete Album and Its Gallery…" } else { "Delete Album…" }, crate::DeleteAlbum),
        ]);
        lumen_ui::menu::open(window, ev.position, items, cx);
    }

    // ------------------------------------------------------------------ drawing

    pub fn toast_el(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = self.org.toast.as_ref()?;
        let fade = if t.sticky { 1.0 } else { (1.0 - (t.at.elapsed().as_secs_f32() - (TOAST_FOR.as_secs_f32() - 0.3)) / 0.3).clamp(0.0, 1.0) };
        let reveal = t.reveal.clone();
        Some(
            div()
                .absolute()
                // above the selection bar when it shows
                .bottom(px(if self.bar_shown() { 70. } else { 16. }))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("toast")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded_full()
                        .bg(rgb(pal().popover_bg))
                        .border_1()
                        .border_color(rgba(pal().hairline))
                        .shadow_lg()
                        .opacity(fade)
                        .text_size(px(13.))
                        .child(t.text.clone())
                        .when(t.undo && !self.org.undo.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("toast-undo")
                                    .text_color(rgb(pal().accent))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .child("Undo")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.org.toast = None;
                                        this.undo(cx);
                                    })),
                            )
                        })
                        .children(reveal.map(|dir| {
                            div()
                                .id("toast-reveal")
                                .text_color(rgb(pal().accent))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .child("Show in Files")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.org.toast = None;
                                    crate::share::reveal(&dir);
                                    cx.notify();
                                }))
                        })),
                )
                .into_any_element(),
        )
    }

    pub fn sheet_el(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let sheet = self.org.sheet.as_ref()?;
        if let Sheet::Tool(crate::tools::Tool::Card(c)) = sheet {
            return Some(self.card_page(c, window, cx));
        }
        let tool_ok;
        let (title, body, ok, danger): (String, gpui::AnyElement, &str, bool) = match sheet {
            Sheet::Tool(t) => {
                tool_ok = t.ok();
                (t.title(), self.tool_body(t, window, cx), tool_ok.as_str(), false)
            }
            Sheet::NewAlbum { input, ids, .. } => (
                "New Album".into(),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(input.clone())
                    .when(!ids.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(format!("With the {} selected {}.", ids.len(), if ids.len() == 1 { "photo" } else { "photos" })))
                    })
                    .into_any_element(),
                "Create",
                false,
            ),
            Sheet::Rename { input, .. } => ("Rename Album".into(), input.clone().into_any_element(), "Rename", false),
            Sheet::RenameBoard { input, .. } => ("Rename Board".into(), input.clone().into_any_element(), "Rename", false),
            Sheet::ConfirmDeleteBoard { board } => (
                format!("Delete “{}”?", self.board_name(*board)).into(),
                div().w(px(360.)).text_size(px(13.)).text_color(rgb(pal().text_dim)).child("The board and its notes go; the photos on it stay in the library and their albums.").into_any_element(),
                "Delete Board",
                true,
            ),
            Sheet::ConfirmFrameAlbums { jobs } => ("Make Albums from Frames?".into(), self.frame_albums_body(jobs), "Make Albums", false),
            Sheet::PresetName { preset, input, .. } => (
                if preset.is_some() { "Rename Preset".into() } else { "Save as Preset".into() },
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(input.clone())
                    .when(preset.is_none(), |d| {
                        d.child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child("All of this photo's adjustments and its film look; crop and rotation stay with the photo."))
                    })
                    .into_any_element(),
                if preset.is_some() { "Rename" } else { "Save" },
                false,
            ),
            Sheet::AdjustDates { ids, first, last, adjusted, input, .. } => self.adjust_dates_body(ids, *first, *last, adjusted, input, cx),
            Sheet::FilmConvert { plan, stock, reset_exposure } => self.film_convert_body(plan, stock, *reset_exposure, window, cx),
            Sheet::FilmRevert { backup } => (
                "Undo Film Conversion?".into(),
                div()
                    .w(px(400.))
                    .text_size(px(13.))
                    .text_color(rgb(pal().text_dim))
                    .child(format!(
                        "Every photo and preset the conversion changed gets its recipe back exactly as it was (LUT, exposure, preset links), and the galleries sync on their own again. Edits made to those photos since are lost. Backup: {backup}"
                    ))
                    .into_any_element(),
                "Undo Conversion",
                true,
            ),
            Sheet::PresetApplyLinked { count, .. } => (
                format!("Update {count} {}?", if *count == 1 { "Photo" } else { "Photos" }),
                div()
                    .text_size(px(13.))
                    .text_color(rgb(pal().text_dim))
                    .child("These photos still have this preset's look unchanged. They get the preset as it is now.")
                    .into_any_element(),
                "Update",
                false,
            ),
            Sheet::ConfirmDelete { album } => {
                let a = self.album(*album);
                let name = a.map(|a| a.name.clone()).unwrap_or_default();
                let text = if a.is_some_and(|a| a.published > 0) {
                    "Its published gallery goes offline too (the link stops working). The photos stay in the library."
                } else {
                    "The photos stay in the library."
                };
                (format!("Delete “{name}”?"), div().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(text).into_any_element(), "Delete", true)
            }
            Sheet::GoTo(p) => return Some(self.goto_el(p, window, cx)),
            Sheet::Picker(p) => {
                let n = p.ids.len();
                let (body, ok) = self.picker_body(p, cx);
                (if n == 1 { "Add to Album".into() } else { format!("Add {n} Photos to Album") }, body, ok, false)
            }
            Sheet::Export { ids } => (
                format!("Export {} {}", ids.len(), if ids.len() == 1 { "Photo" } else { "Photos" }),
                self.export_body(window, cx),
                "Export",
                false,
            ),
            Sheet::Publish { input, .. } => (
                "Publish as a Gallery".into(),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(input.clone())
                    .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(
                        "Anyone with the link can see the album's photos (rejected ones stay out). Photos you add later are published too.",
                    ))
                    .into_any_element(),
                "Publish",
                false,
            ),
            Sheet::Keywords { ids, input, .. } => (
                format!("Keywords for {} {}", ids.len(), if ids.len() == 1 { "Photo" } else { "Photos" }),
                self.keywords_body(ids, input, cx),
                "Done",
                false,
            ),
            Sheet::Shortcuts => ("Keyboard Shortcuts".into(), shortcuts_body(), "Done", false),
            Sheet::GalleryQr { title, url, width, dark } => (
                format!("“{title}”"),
                qr_body(url, *width, dark.clone()),
                "Copy Link",
                false,
            ),
            Sheet::Unpublish { gallery } => {
                let title = self.share.galleries.iter().flatten().find(|g| g.id == *gallery).map(|g| g.title.clone()).unwrap_or_default();
                (
                    format!("Take “{title}” offline?"),
                    div().text_size(px(13.)).text_color(rgb(pal().text_dim)).child("The link stops working and the published copies are deleted. The album and its photos stay.").into_any_element(),
                    "Take Offline",
                    true,
                )
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x00000055))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_sheet(cx)))
                .child(
                    div()
                        .id("sheet")
                        .w(px(match sheet {
                            Sheet::Shortcuts => 720.,
                            Sheet::Tool(t) => t.width(),
                            Sheet::Picker(_) => 420.,
                            _ => 380.,
                        }))
                        .p(px(18.))
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .rounded(px(14.))
                        .bg(rgb(pal().popover_bg))
                        .border_1()
                        .border_color(rgba(pal().hairline))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(cx.listener(|this, ev, _, cx| this.picker_key(ev, cx)))
                        .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).child(title))
                        .child(body)
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .when(!matches!(sheet, Sheet::Shortcuts | Sheet::Tool(crate::tools::Tool::Settings(_))), |d| d.child(button("sheet-cancel", None, "Cancel").on_click(cx.listener(|this, _, _, cx| this.close_sheet(cx)))))
                                .when(!ok.is_empty(), |d| {
                                    let b = button_prominent("sheet-ok", None, ok.to_string());
                                    let b = if danger { b.bg(rgb(pal().danger)) } else { b };
                                    d.child(b.on_click(cx.listener(|this, _, _, cx| this.sheet_confirm(cx))))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Two columns of command groups, each row "title …… key".
fn shortcuts_body() -> gpui::AnyElement {
    use crate::commands::{key_label, COMMANDS, GROUPS};
    let col = |groups: &[&str]| {
        div().flex_1().flex().flex_col().gap(px(10.)).children(groups.iter().map(|g| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(pal().text_dim)).child(g.to_string()))
                .children(COMMANDS.iter().filter(|c| c.group == *g && !c.keys.is_empty()).map(|c| {
                    div()
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .child(div().flex_1().truncate().child(c.title))
                        .child(div().text_color(rgb(pal().text_dim)).child(c.keys.iter().take(2).map(|k| key_label(k)).collect::<Vec<_>>().join("   ")))
                }))
        }))
    };
    // Split the groups into two columns of about equal height (groups stay whole).
    let rows = |g: &&str| 1 + COMMANDS.iter().filter(|c| c.group == *g && !c.keys.is_empty()).count();
    let total: usize = GROUPS.iter().map(rows).sum();
    let mut acc = 0;
    let half = GROUPS.iter().position(|g| {
        acc += rows(g);
        acc * 2 >= total
    }).map_or(GROUPS.len(), |i| i + 1);
    div()
        .id("shortcuts")
        .max_h(px(560.))
        .overflow_y_scroll()
        .flex()
        .gap(px(28.))
        .child(col(&GROUPS[..half]))
        .child(col(&GROUPS[half..]))
        .into_any_element()
}

// ---------------------------------------------------------------------- drag

/// Photos being dragged: onto a sidebar album, or out of the window (other apps get the
/// files; RAWs are left out, few apps read them).
pub struct Dragged {
    pub source: WeakEntity<Photos>,
    pub pos: usize,
    pub ids: RefCell<Vec<String>>,
    paths: RefCell<Vec<PathBuf>>,
}

impl Dragged {
    pub fn new(source: WeakEntity<Photos>, pos: usize) -> Dragged {
        Dragged { source, pos, ids: RefCell::new(Vec::new()), paths: RefCell::new(Vec::new()) }
    }

    pub fn start(&self, _: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
        let (ids, paths) = self
            .source
            .upgrade()
            .map(|p| {
                let p = p.read(cx);
                let Some(it) = p.item_at(self.pos) else { return (Vec::new(), Vec::new()) };
                let ids = if p.sel.contains(&it.id) { p.selected_ids() } else { vec![it.id.clone()] };
                let paths = ids
                    .iter()
                    .filter_map(|id| p.lib.get(id))
                    .filter(|i| i.kind != "raw")
                    .filter_map(|i| i.path.as_ref().map(PathBuf::from))
                    .filter(|p| p.exists())
                    .collect();
                (ids, paths)
            })
            .unwrap_or_default();
        let label = if ids.len() == 1 { "1 photo".to_string() } else { format!("{} photos", ids.len()) };
        *self.ids.borrow_mut() = ids;
        *self.paths.borrow_mut() = paths;
        cx.new(|_| DragPreview { label })
    }

    pub fn external(&self) -> Option<ExternalDragPayload> {
        let paths = self.paths.borrow();
        (!paths.is_empty()).then(|| ExternalDragPayload::Files(FileDragPaths::new(paths.iter().map(|p| (p.clone(), false)))))
    }
}

pub struct DragPreview {
    label: String,
}

impl DragPreview {
    pub fn new(label: String) -> DragPreview {
        DragPreview { label }
    }
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(5.))
            .rounded_full()
            .bg(rgba(pal().menu_solid))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_md()
            .font_family(FONT)
            .text_size(px(12.))
            .text_color(rgb(pal().text))
            .child(symbol("view-grid", 13., pal().accent))
            .child(self.label.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grouping() {
        let g = group_by(&[("a".to_string(), 3), ("b".to_string(), 0), ("c".to_string(), 3)]);
        assert_eq!(g, vec![(3, vec!["a".to_string(), "c".to_string()]), (0, vec!["b".to_string()])]);
    }
}

/// The QR code on a white card (with the 4-module quiet zone scanners want), the link under it.
pub fn qr_body(url: &str, width: usize, dark: Vec<bool>) -> gpui::AnyElement {
    const SIDE: f32 = 240.;
    let n = width + 8;
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .child(
            div().size(px(SIDE)).rounded(px(10.)).bg(rgb(0xffffff)).child(
                gpui::canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        // Whole device pixels per module, centred, so edges stay crisp.
                        let scale = window.scale_factor();
                        let m = ((f32::from(b.size.width) * scale / n as f32).floor() / scale).max(1. / scale);
                        let side = m * width as f32;
                        let x0 = f32::from(b.origin.x) + ((f32::from(b.size.width) - side) / 2. * scale).round() / scale;
                        let y0 = f32::from(b.origin.y) + ((f32::from(b.size.height) - side) / 2. * scale).round() / scale;
                        for (i, _) in dark.iter().enumerate().filter(|(_, d)| **d) {
                            let (x, y) = ((i % width) as f32, (i / width) as f32);
                            let r = gpui::Bounds::new(gpui::point(px(x0 + x * m), px(y0 + y * m)), gpui::size(px(m), px(m)));
                            window.paint_quad(gpui::fill(r, rgb(0x000000)));
                        }
                    },
                )
                .size_full(),
            ),
        )
        .child(div().max_w_full().text_size(px(12.)).text_color(rgb(pal().text_dim)).text_center().child(url.to_string()))
        .into_any_element()
}
