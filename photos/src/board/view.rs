//! Drawing and driving the open board: one canvas paints the photos (straight from the
//! thumbnail cache) and the shapes; text, notes and frame titles are elements on top. The
//! canvas listens to the pointer itself (hit testing in the model), so a board with thousands
//! of photos is one element, not thousands.
//!
//! Every change is a gesture: it changes the model at once, and when the gesture ends the
//! items it touched go out as ops (batched, sent shortly after) and onto the app's undo stack
//! as one `Op::Board`.

use super::*;
use crate::{api, library::Scope, organize, Photos};
use gpui::{
    Focusable, canvas, div, point, prelude::*, px, rgb, rgba, size, Action, AnyElement, Bounds, Context, Corners, CursorStyle, DispatchPhase, Entity,
    HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent, SharedString, Subscription,
    Window,
};
use lumen_ui::{
    controls::symbol,
    input::{InputEvent, TextInput},
    menu::Item as MenuItem,
    theme::*,
};
use serde::Deserialize;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Sends batched ops this long after the last change.
const FLUSH_AFTER: Duration = Duration::from_millis(350);
/// Pointer travel (screen px) before a press becomes a drag.
const SLOP: f32 = 3.0;
const HANDLE: f32 = 9.0;
const TRAY_H: f32 = 118.0;
const MINI_W: f32 = 184.0;
const MINI_H: f32 = 120.0;
const GUIDE: u32 = 0xff375fff;
pub const NOTE_COLORS: [&str; 6] = ["#ffd60a", "#ff9f0a", "#ff6482", "#30d158", "#64d2ff", "#bf5af2"];
const INK: [&str; 6] = ["#1d1d1f", "#ff375f", "#0a84ff", "#30d158", "#ff9f0a", "#ffffff"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Tool {
    Select,
    Hand,
    Text,
    Note,
    Frame,
    Shape,
    Arrow,
    Pen,
}

impl Tool {
    pub const ALL: [Tool; 8] = [Tool::Select, Tool::Hand, Tool::Frame, Tool::Text, Tool::Note, Tool::Shape, Tool::Arrow, Tool::Pen];
    fn symbol(self) -> &'static str {
        match self {
            Tool::Select => "board-select",
            Tool::Hand => "board-hand",
            Tool::Text => "board-text",
            Tool::Note => "board-note",
            Tool::Frame => "board-frame",
            Tool::Shape => "board-shape",
            Tool::Arrow => "board-arrow",
            Tool::Pen => "board-pen",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select (V)",
            Tool::Hand => "Hand (H, or hold Space)",
            Tool::Text => "Text (T)",
            Tool::Note => "Note (N)",
            Tool::Frame => "Frame (F): drag a group area",
            Tool::Shape => "Shape (S)",
            Tool::Arrow => "Arrow (A)",
            Tool::Pen => "Pen (P)",
        }
    }
}

/// Everything the board does, for keys and menus alike.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub enum Cmd {
    Tool(Tool),
    Delete,
    Nudge(i8, i8, bool),
    Duplicate,
    GroupInFrame,
    Ungroup,
    Forward,
    Backward,
    ToFront,
    ToBack,
    FitAll,
    FitSelection,
    ActualSize,
    SelectAll,
    Escape,
    Arrange(u8),
    Align(u8),
    SortIntoFrames(u8),
    PlaceAll,
    ToggleTray,
    ToggleMinimap,
    ToggleOutline,
    Find,
    /// 0 PNG, 1 PDF, 2 JPEG; the selected frame only when one is selected
    Export(u8),
    CopyImage,
    ToggleSnap,
    SetAlbumOrder,
    UseDateOrder,
    FramesToAlbums,
    NewAlbumFromSelection,
    RemoveUnplacedFromAlbum,
    Background(u8),
    Color(u8),
    ResetSize,
    ResetCrop,
    EditText,
    OpenPhoto,
    TraySource(i64),
}

#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub struct BoardCmd(pub Cmd);

#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub struct OpenBoard(pub i64);

/// Puts the selected photos on a free board (0: a new one).
#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub struct AddToBoard(pub i64);

/// A sidebar board row's menu: 0 rename, 1 delete.
#[derive(Clone, PartialEq, Deserialize, gpui::Action)]
#[action(namespace = photos, no_json)]
pub struct BoardRowCmd(pub i64, pub u8);

/// Keys that act on the board (key context `board`, bound after the app's own keys so they win
/// where they overlap, e.g. Delete takes a photo off the board instead of deleting it).
pub fn bind_keys(cx: &mut gpui::App) {
    use gpui::{KeyBinding, KeyBindingContextPredicate};
    let ctx = Some(Rc::new(KeyBindingContextPredicate::parse("board").unwrap()));
    let mut out = Vec::new();
    let mut k = |key: &str, cmd: Cmd| {
        if let Ok(b) = KeyBinding::load(key, Box::new(BoardCmd(cmd)), ctx.clone(), false, None, cx) {
            out.push(b);
        }
    };
    for (key, cmd) in [
        ("v", Cmd::Tool(Tool::Select)),
        ("h", Cmd::Tool(Tool::Hand)),
        ("t", Cmd::Tool(Tool::Text)),
        ("n", Cmd::Tool(Tool::Note)),
        ("f", Cmd::Tool(Tool::Frame)),
        ("s", Cmd::Tool(Tool::Shape)),
        ("a", Cmd::Tool(Tool::Arrow)),
        ("p", Cmd::Tool(Tool::Pen)),
        ("delete", Cmd::Delete),
        ("backspace", Cmd::Delete),
        ("ctrl-d", Cmd::Duplicate),
        ("ctrl-g", Cmd::GroupInFrame),
        ("ctrl-shift-g", Cmd::Ungroup),
        ("ctrl-]", Cmd::Forward),
        ("ctrl-[", Cmd::Backward),
        ("ctrl-shift-]", Cmd::ToFront),
        ("ctrl-shift-[", Cmd::ToBack),
        ("shift-1", Cmd::FitAll),
        ("!", Cmd::FitAll),
        ("shift-2", Cmd::FitSelection),
        ("@", Cmd::FitSelection),
        ("shift-0", Cmd::ActualSize),
        (")", Cmd::ActualSize),
        ("ctrl-a", Cmd::SelectAll),
        ("escape", Cmd::Escape),
        ("ctrl-alt-t", Cmd::Arrange(0)),
        ("ctrl-shift-t", Cmd::ToggleTray),
        ("ctrl-shift-m", Cmd::ToggleMinimap),
        ("ctrl-shift-o", Cmd::ToggleOutline),
        ("ctrl-f", Cmd::Find),
        ("ctrl-enter", Cmd::EditText),
    ] {
        k(key, cmd);
    }
    for (key, dx, dy) in [("left", -1, 0), ("right", 1, 0), ("up", 0, -1), ("down", 0, 1)] {
        k(key, Cmd::Nudge(dx, dy, false));
        k(&format!("shift-{key}"), Cmd::Nudge(dx, dy, true));
    }
    cx.bind_keys(out);
}

enum Drag {
    Pan { start: (f32, f32), cam: Camera },
    Move { start: (f32, f32), screen: (f32, f32), orig: Vec<Item>, moved: bool, clicked: Option<String> },
    Resize { handle: u8, orig: Vec<Item>, bbox: R, aspect: bool },
    Band { start: (f32, f32), cur: (f32, f32), base: HashSet<String> },
    Create { kind: Kind, start: (f32, f32), cur: (f32, f32) },
    Pen { pts: Vec<(f32, f32)> },
    Mini,
}

/// The open board.
pub struct BoardView {
    pub id: i64,
    pub album: Option<i64>,
    pub name: String,
    pub bg: String,
    pub m: Model,
    pub cam: Camera,
    cam_anim: Option<(Camera, Camera, Instant)>,
    pub sel: HashSet<String>,
    pub tool: Tool,
    drag: Option<Drag>,
    guides: Vec<Guide>,
    pending: Vec<Pending>,
    sending: bool,
    flush_at: Option<Instant>,
    pub loaded: bool,
    reload: bool,
    pub tray: bool,
    tray_src: Option<i64>,
    tray_sel: HashSet<String>,
    pub minimap: bool,
    pub outline: bool,
    /// The outline's search field, what it found (reading order) and the one shown last.
    find: Option<(Entity<TextInput>, Subscription)>,
    hits: Vec<String>,
    hit_at: usize,
    pub snap: bool,
    edit: Option<(String, Option<Item>, Entity<TextInput>, Subscription)>,
    /// The canvas' window origin and size at the last paint.
    origin: Rc<std::cell::Cell<(f32, f32)>>,
    pub size: (f32, f32),
    space: bool,
    hover: Option<(f32, f32)>,
}

/// Boards the sidebar lists and the open one.
#[derive(Default)]
pub struct Boards {
    pub list: Vec<api::BoardInfo>,
    pub open: Option<BoardView>,
    loading_list: bool,
}

/// Photos dragged from the tray onto the canvas.
pub struct TrayDragged {
    pub ids: Vec<String>,
}

impl BoardView {
    fn new(id: i64, album: Option<i64>, name: String) -> BoardView {
        BoardView {
            id,
            album,
            name,
            bg: "dots".into(),
            m: Model::default(),
            cam: Camera::default(),
            cam_anim: None,
            sel: HashSet::new(),
            tool: Tool::Select,
            drag: None,
            guides: Vec::new(),
            pending: Vec::new(),
            sending: false,
            flush_at: None,
            loaded: false,
            reload: false,
            tray: true,
            tray_src: album,
            tray_sel: HashSet::new(),
            minimap: true,
            outline: false,
            find: None,
            hits: Vec::new(),
            hit_at: 0,
            snap: true,
            edit: None,
            origin: Rc::new(std::cell::Cell::new((0.0, 0.0))),
            size: (800.0, 600.0),
            space: false,
            hover: None,
        }
    }

    fn fly_to(&mut self, to: Camera) {
        self.cam_anim = Some((self.cam, to, Instant::now()));
    }

    fn fit(&mut self, r: Option<R>, animate: bool) {
        self.fit_max(r, animate, 2.0)
    }

    /// As fit, zooming in no closer than `max` (1 = actual size).
    fn fit_max(&mut self, r: Option<R>, animate: bool, max: f32) {
        let Some(r) = r else { return };
        let bottom = if self.tray { TRAY_H } else { 0.0 } + 70.0;
        // the outline panel covers the left edge
        let left = if self.outline { 264.0 } else { 0.0 };
        let area = ((self.size.0 - left).max(100.0), (self.size.1 - TOOLBAR_H - bottom).max(100.0));
        let mut c = Camera::fit(r, area, 40.0, max);
        c.y -= TOOLBAR_H / c.zoom;
        c.x -= left / c.zoom;
        if animate {
            self.fly_to(c)
        } else {
            self.cam = c
        }
    }

    fn states(&self, ids: &[String]) -> Vec<(String, Option<Item>)> {
        ids.iter().map(|id| (id.clone(), self.m.get(id).cloned())).collect()
    }

    fn selected_items(&self) -> Vec<&Item> {
        self.m.items.iter().filter(|i| self.sel.contains(&i.id)).collect()
    }

    fn sel_bounds(&self) -> Option<R> {
        self.m.bounds(Some(&self.sel))
    }

    /// The resize handle (0 = top left, clockwise) under a screen point.
    fn handle_at(&self, p: (f32, f32)) -> Option<u8> {
        if self.sel.is_empty() || self.sel.iter().all(|id| self.m.get(id).is_some_and(|i| i.kind == Kind::Arrow)) {
            return None;
        }
        let r = self.cam.rect_to_screen(self.sel_bounds()?);
        let corners = [(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (r.x, r.bottom())];
        corners.iter().position(|c| (c.0 - p.0).abs() <= HANDLE && (c.1 - p.1).abs() <= HANDLE).map(|i| i as u8)
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}


/// Things the canvas paints, in screen coordinates relative to its origin.
enum Paint {
    Quad { r: R, color: u32, radius: f32, border: Option<(f32, u32)> },
    Image { r: R, img_r: R, img: std::sync::Arc<gpui::RenderImage>, radius: f32 },
    Line { pts: Vec<(f32, f32)>, width: f32, color: u32 },
    Fill { pts: Vec<(f32, f32)>, color: u32 },
}

fn ellipse_pts(r: R) -> Vec<(f32, f32)> {
    let (cx, cy) = r.center();
    (0..=48).map(|i| {
        let a = i as f32 / 48.0 * std::f32::consts::TAU;
        (cx + a.cos() * r.w / 2.0, cy + a.sin() * r.h / 2.0)
    }).collect()
}

fn arrow_head(a: (f32, f32), b: (f32, f32), len: f32) -> Vec<(f32, f32)> {
    let ang = (b.1 - a.1).atan2(b.0 - a.0);
    let l = (b.0 + (ang + 2.65).cos() * len, b.1 + (ang + 2.65).sin() * len);
    let r = (b.0 + (ang - 2.65).cos() * len, b.1 + (ang - 2.65).sin() * len);
    vec![b, l, r]
}

/// An album a frame would make (`album` None) or add to, with the photos it doesn't have yet.
#[derive(Debug, Clone)]
pub struct FrameAlbum {
    pub title: String,
    pub album: Option<i64>,
    /// That album feeds an online gallery.
    pub published: bool,
    pub photos: Vec<String>,
}

impl Photos {
    // ------------------------------------------------------------------ open / close

    pub fn board_open(&self) -> bool {
        self.boards.open.is_some()
    }

    /// The board shows instead of the grid (album board or a free board).
    pub fn board_active(&self) -> bool {
        self.boards.open.as_ref().is_some_and(|b| match self.scope {
            Scope::Album(a) => b.album == Some(a),
            Scope::Board(id) => b.id == id,
            _ => false,
        })
    }

    /// `b` is the board on screen.
    pub fn board_showing(&self, b: &api::BoardInfo) -> bool {
        match b.album_id {
            Some(a) => self.scope == Scope::Album(a) && self.board_active(),
            None => self.scope == Scope::Board(b.id),
        }
    }

    /// Goes to a board of the list: a free one is its own place, an album's opens in its album.
    pub fn show_board(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(a) = self.boards.list.iter().find(|b| b.id == id).and_then(|b| b.album_id) else {
            return self.set_scope(Scope::Board(id), cx);
        };
        self.set_scope(Scope::Album(a), cx);
        if !self.board_active() {
            self.open_board(None, Some(a), cx);
        }
    }

    pub fn load_boards(&mut self, cx: &mut Context<Self>) {
        if self.boards.loading_list {
            return;
        }
        self.boards.loading_list = true;
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async { api::boards() }).await;
            let _ = this.update(cx, |t, cx| {
                t.boards.loading_list = false;
                if let Ok(list) = res {
                    t.boards.list = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Album ⇄ its board (Ctrl+4 / the toolbar switch).
    pub fn toggle_album_board(&mut self, cx: &mut Context<Self>) {
        let Scope::Album(a) = self.scope else {
            self.toast("Open an album to lay it out on its board", false, cx);
            return;
        };
        if self.board_active() {
            self.close_board(cx);
        } else {
            self.open_board(None, Some(a), cx);
        }
    }

    /// Opens a free board (`id`) or an album's board (`album`).
    pub fn open_board(&mut self, id: Option<i64>, album: Option<i64>, cx: &mut Context<Self>) {
        self.close_board(cx);
        let name = album.and_then(|a| self.album(a).map(|x| x.name.clone())).or_else(|| id.and_then(|i| self.boards.list.iter().find(|b| b.id == i).map(|b| b.name.clone()))).unwrap_or_default();
        let mut v = BoardView::new(id.unwrap_or(0), album, name);
        if album.is_none() {
            v.tray = false;
        }
        self.boards.open = Some(v);
        self.viewer = None;
        self.sel.clear();
        self.view_dirty = true;
        if let Some(a) = album {
            if !self.org.members.contains_key(&a) {
                self.load_members(a, cx);
            }
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { match album { Some(a) => api::album_board(a), None => api::board(id.unwrap_or(0)) } }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(b) => t.board_loaded(b, true, cx),
                Err(e) => {
                    t.boards.open = None;
                    t.view_dirty = true;
                    t.failed(format!("Couldn't open the board: {e}"), None, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn board_loaded(&mut self, b: Board, first: bool, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.album.is_some() && v.album != b.album_id || v.album.is_none() && v.id != 0 && v.id != b.id {
            return; // another board was opened meanwhile
        }
        v.id = b.id;
        v.bg = b.bg.clone();
        if !b.name.is_empty() {
            v.name = b.name.clone();
        }
        let pending: HashSet<String> = v.pending.iter().map(|p| p.id.clone()).collect();
        let mut items = merge(&v.m, b.items, &pending);
        if let Some((id, _, _, _)) = &v.edit {
            // the text being typed stays as typed
            if let Some(local) = v.m.get(id).cloned() {
                items.retain(|i| i.id != *id);
                items.push(local);
            }
        }
        v.m = Model::new(items);
        v.sel.retain(|id| v.m.get(id).is_some());
        if first {
            v.loaded = true;
            match b.camera {
                Some(c) if c.zoom > 0.0 => v.cam = c,
                _ => {
                    let r = v.m.bounds(None);
                    v.fit(r.or(Some(R::new(0.0, 0.0, 800.0, 500.0))), false);
                }
            }
        }
        self.board_sync_sel();
        self.view_dirty = true;
        cx.notify();
    }

    /// Sends what's left and remembers where the camera was.
    pub fn close_board(&mut self, cx: &mut Context<Self>) {
        let Some(mut v) = self.boards.open.take() else { return };
        self.board_finish_edit_in(&mut v, cx);
        if v.find.is_some() || v.edit.is_some() {
            self.org.focus_next = Some(self.focus.clone()); // their fields go with the board
        }
        let ops: Vec<serde_json::Value> = v.pending.drain(..).map(|p| p.op()).collect();
        let (id, cam) = (v.id, v.cam);
        if id != 0 {
            self.server(
                move || {
                    if !ops.is_empty() {
                        api::board_ops(id, &ops)?;
                    }
                    api::patch_board(id, &serde_json::json!({"camera": {"x": cam.x, "y": cam.y, "zoom": cam.zoom}}))
                },
                cx,
            );
        }
        self.sel.clear();
        self.view_dirty = true;
        self.load_boards(cx);
        cx.notify();
    }

    pub fn new_board(&mut self, cx: &mut Context<Self>) {
        let taken: HashSet<String> = self.boards.list.iter().map(|b| b.name.to_lowercase()).collect();
        let name = std::iter::once("Untitled Board".to_string()).chain((2..).map(|n| format!("Untitled Board {n}"))).find(|n| !taken.contains(&n.to_lowercase())).unwrap();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::create_board(&name) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(b) => {
                    t.boards.list.insert(0, api::BoardInfo { id: b.id, name: b.name.clone(), album_id: None, photos: 0, cover_id: None });
                    t.set_scope(Scope::Board(b.id), cx);
                }
                Err(e) => t.failed(format!("Couldn't make a board: {e}"), None, cx),
            });
        })
        .detach();
    }

    pub fn delete_board(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.scope == Scope::Board(id) {
            self.boards.open = None;
            self.set_scope(Scope::Library, cx);
        } else if self.boards.open.as_ref().is_some_and(|v| v.id == id) {
            self.boards.open = None; // an album's board: its grid shows again
            self.sel.clear();
            self.view_dirty = true;
        }
        self.boards.list.retain(|b| b.id != id);
        self.server(move || api::delete_board(id), cx);
        self.toast("Board deleted", false, cx);
        cx.notify();
    }

    pub fn rename_board(&mut self, id: i64, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Some(b) = self.boards.list.iter_mut().find(|b| b.id == id) {
            b.name = name.clone();
        }
        if let Some(v) = self.boards.open.as_mut().filter(|v| v.id == id) {
            v.name = name.clone();
        }
        self.server(move || api::patch_board(id, &serde_json::json!({"name": name})), cx);
        cx.notify();
    }

    /// The board name for the toolbar.
    pub fn board_name(&self, id: i64) -> String {
        self.boards
            .open
            .as_ref()
            .filter(|v| v.id == id)
            .map(|v| v.name.clone())
            .or_else(|| self.boards.list.iter().find(|b| b.id == id).map(|b| b.name.clone()))
            .unwrap_or_else(|| "Board".into())
    }

    /// The board's photos in reading order (library indices): the view the viewer, culling and
    /// compare walk through while the board is showing.
    pub fn board_view_order(&self) -> Option<Vec<usize>> {
        if !self.board_active() {
            return None;
        }
        let v = self.boards.open.as_ref()?;
        let mut seen = HashSet::new();
        Some(
            reading_order(&v.m)
                .into_iter()
                .filter_map(|id| v.m.get(&id)?.photo_id.clone())
                .filter(|p| seen.insert(p.clone()))
                .filter_map(|p| self.lib.index_of(&p))
                .filter(|&i| self.lib.items[i].deleted_at.is_none())
                .collect(),
        )
    }

    /// Photo selection = the photos of the selected items (ratings, albums, share act on it).
    fn board_sync_sel(&mut self) {
        let Some(v) = self.boards.open.as_ref() else { return };
        self.sel = v.selected_items().iter().filter_map(|i| i.photo_id.clone()).collect();
        self.cursor = None;
    }

    fn board_select(&mut self, ids: HashSet<String>, cx: &mut Context<Self>) {
        if let Some(v) = self.boards.open.as_mut() {
            v.sel = ids;
        }
        self.board_sync_sel();
        cx.notify();
    }

    /// Selects the board items showing these photos (e.g. after the viewer closes).
    pub fn board_select_photos(&mut self, photos: &HashSet<String>, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_ref() else { return };
        let ids: HashSet<String> = v.m.items_of_photos(photos).into_iter().collect();
        self.board_select(ids, cx);
    }

    // ------------------------------------------------------------------ changes

    /// Ends a gesture: what changed goes to the server and onto the undo stack.
    /// `before` = the touched items' states before the gesture (None = didn't exist).
    fn board_commit(&mut self, before: Vec<(String, Option<Item>)>, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let ts = now();
        let mut changed = Vec::new();
        for (id, old) in &before {
            let cur = v.m.get(id).cloned();
            if cur == *old {
                continue;
            }
            v.pending.retain(|p| p.id != *id);
            v.pending.push(Pending { id: id.clone(), state: cur, ts });
            changed.push((id.clone(), old.clone()));
        }
        if changed.is_empty() {
            return;
        }
        let board = v.id;
        self.record(organize::Op::Board { board, items: changed });
        self.board_schedule_flush(cx);
        self.view_dirty = true;
        cx.notify();
    }

    /// Undo / redo of a board change: sets the items back and returns the op that redoes it.
    pub fn apply_board_op(&mut self, board: i64, items: Vec<(String, Option<Item>)>, cx: &mut Context<Self>) -> organize::Op {
        let ts = now();
        match self.boards.open.as_mut().filter(|v| v.id == board) {
            Some(v) => {
                let inv = v.states(&items.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>());
                for (id, st) in &items {
                    v.m.set(id, st.clone());
                    v.pending.retain(|p| p.id != *id);
                    v.pending.push(Pending { id: id.clone(), state: st.clone(), ts });
                }
                v.sel.retain(|id| v.m.get(id).is_some());
                self.board_sync_sel();
                self.board_schedule_flush(cx);
                self.view_dirty = true;
                cx.notify();
                organize::Op::Board { board, items: inv }
            }
            None => {
                // the board isn't open: send it as is (its inverse is unknown here, so redo
                // can't restore; the op still undoes)
                let ops: Vec<serde_json::Value> = items.iter().map(|(id, st)| Pending { id: id.clone(), state: st.clone(), ts }.op()).collect();
                self.server(move || api::board_ops(board, &ops).map(|_| ()), cx);
                organize::Op::Board { board, items: Vec::new() }
            }
        }
    }

    fn board_schedule_flush(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let first = v.flush_at.is_none();
        v.flush_at = Some(Instant::now() + FLUSH_AFTER);
        if !first {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FLUSH_AFTER).await;
                let done = this
                    .update(cx, |t, cx| {
                        let Some(v) = t.boards.open.as_mut() else { return true };
                        match v.flush_at {
                            Some(at) if Instant::now() >= at => {
                                v.flush_at = None;
                                t.board_flush(cx);
                                true
                            }
                            Some(_) => false,
                            None => true,
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn board_flush(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.sending || v.pending.is_empty() || v.id == 0 {
            return;
        }
        // a drag in progress keeps changing these: send when it ends
        if v.drag.is_some() {
            return self.board_schedule_flush(cx);
        }
        v.sending = true;
        let batch: Vec<Pending> = v.pending.clone();
        let ops: Vec<serde_json::Value> = batch.iter().map(|p| p.op()).collect();
        let id = v.id;
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::board_ops(id, &ops) }).await;
            let _ = this.update(cx, |t, cx| {
                let Some(v) = t.boards.open.as_mut().filter(|v| v.id == id) else { return };
                v.sending = false;
                match res {
                    Ok(ans) => {
                        // sent: drop exactly what went (a newer write to the same item stays)
                        v.pending.retain(|p| !batch.iter().any(|b| b.id == p.id && b.ts == p.ts));
                        let errors = ans["errors"].as_array().map(|a| a.len()).unwrap_or(0);
                        if errors > 0 {
                            let first = ans["errors"][0]["error"].as_str().unwrap_or("").to_string();
                            t.toast(format!("The board didn't take {errors} change(s): {first}"), false, cx);
                            t.board_reload(cx);
                        }
                        if !v_pending_empty(t) {
                            t.board_schedule_flush(cx);
                        }
                    }
                    Err(e) => {
                        let again: crate::Retry = Rc::new(|t: &mut Photos, cx: &mut Context<Photos>| t.board_flush(cx));
                        t.failed(format!("Couldn't save the board: {e}"), Some(again), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn board_reload(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.reload || v.id == 0 {
            return;
        }
        v.reload = true;
        let id = v.id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let res = cx.background_executor().spawn(async move { api::board(id) }).await;
            let _ = this.update(cx, |t, cx| {
                if let Some(v) = t.boards.open.as_mut() {
                    v.reload = false;
                }
                if let Ok(b) = res {
                    t.board_loaded(b, false, cx);
                }
            });
        })
        .detach();
    }

    /// Change-log rows: another client changed the open board, or the album's members.
    pub fn board_changes(&mut self, rows: &[serde_json::Value], cx: &mut Context<Self>) {
        let mut list = false;
        let mut reload = false;
        let open = self.boards.open.as_ref().map(|v| (v.id, v.album));
        for r in rows {
            let kind = r["kind"].as_str().unwrap_or("");
            let mine = r["origin"].as_str() == Some(api::client_id());
            match kind {
                "board" | "board_delete" => list = true,
                "board_items" if !mine => {
                    if open.is_some_and(|(id, _)| r["payload"]["board_id"].as_i64() == Some(id)) {
                        reload = true;
                    }
                    list = true;
                }
                // the server takes removed members off the album's board
                "album_remove" | "album_delete" if open.is_some_and(|(_, a)| a.is_some() && r["album_id"].as_i64() == a) => reload = true,
                _ => {}
            }
            if kind == "board_delete" && open.is_some_and(|(id, _)| r["payload"]["board_id"].as_i64() == Some(id)) {
                self.boards.open = None;
                if matches!(self.scope, Scope::Board(_)) {
                    self.set_scope(Scope::Library, cx);
                }
                self.view_dirty = true;
            }
        }
        if reload {
            self.board_reload(cx);
        }
        if list {
            self.load_boards(cx);
        }
    }

    // ------------------------------------------------------------------ commands

    pub fn on_board_cmd(&mut self, a: &BoardCmd, window: &mut Window, cx: &mut Context<Self>) {
        self.board_cmd(a.0.clone(), window, cx)
    }

    pub fn on_open_board(&mut self, a: &OpenBoard, _: &mut Window, cx: &mut Context<Self>) {
        self.show_board(a.0, cx)
    }

    pub fn on_board_row(&mut self, a: &BoardRowCmd, _: &mut Window, cx: &mut Context<Self>) {
        match a.1 {
            0 => self.start_rename_board(a.0, cx),
            _ => {
                self.org.sheet = Some(organize::Sheet::ConfirmDeleteBoard { board: a.0 });
                cx.notify();
            }
        }
    }

    pub fn board_cmd(&mut self, c: Cmd, _window: &mut Window, cx: &mut Context<Self>) {
        self.board_cmd_nowin(c, cx)
    }

    pub fn board_cmd_nowin(&mut self, c: Cmd, cx: &mut Context<Self>) {
        if self.boards.open.is_none() {
            return;
        }
        match c {
            Cmd::Tool(t) => {
                let v = self.boards.open.as_mut().unwrap();
                v.tool = t;
                cx.notify();
            }
            Cmd::Escape => {
                let v = self.boards.open.as_mut().unwrap();
                if v.tool != Tool::Select {
                    v.tool = Tool::Select;
                } else if !v.sel.is_empty() {
                    v.sel.clear();
                    self.board_sync_sel();
                }
                cx.notify();
            }
            Cmd::Delete => self.board_delete(cx),
            Cmd::Nudge(dx, dy, big) => {
                let v = self.boards.open.as_mut().unwrap();
                let step = if big { 10.0 } else { 1.0 };
                if v.sel.is_empty() {
                    let k = if big { 400.0 } else { 80.0 } / v.cam.zoom;
                    v.cam.x += dx as f32 * k;
                    v.cam.y += dy as f32 * k;
                    return cx.notify();
                }
                let ids = v.m.with_children(&v.sel);
                let before = v.states(&ids);
                for id in &ids {
                    if let Some(it) = v.m.get_mut(id) {
                        it.translate(dx as f32 * step, dy as f32 * step);
                    }
                }
                self.board_commit(before, cx);
            }
            Cmd::Duplicate => self.board_duplicate(cx),
            Cmd::GroupInFrame => self.board_group(cx),
            Cmd::Ungroup => self.board_ungroup(cx),
            Cmd::Forward | Cmd::Backward | Cmd::ToFront | Cmd::ToBack => self.board_z(c, cx),
            Cmd::FitAll => {
                let v = self.boards.open.as_mut().unwrap();
                let r = v.m.bounds(None);
                v.fit(r, true);
                cx.notify();
            }
            Cmd::FitSelection => {
                let v = self.boards.open.as_mut().unwrap();
                let r = v.sel_bounds().or_else(|| v.m.bounds(None));
                v.fit(r, true);
                cx.notify();
            }
            Cmd::ActualSize => {
                let v = self.boards.open.as_mut().unwrap();
                let mut to = v.cam;
                to.zoom_at(1.0 / v.cam.zoom, (v.size.0 / 2.0, v.size.1 / 2.0));
                v.fly_to(to);
                cx.notify();
            }
            Cmd::SelectAll => {
                let all = self.boards.open.as_ref().unwrap().m.items.iter().filter(|i| i.kind != Kind::Frame).map(|i| i.id.clone()).collect();
                self.board_select(all, cx);
            }
            Cmd::Arrange(how) => {
                // several frames selected: each one arranges what it holds
                let v = self.boards.open.as_ref().unwrap();
                let frames: Vec<String> = v.sel.iter().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Frame)).cloned().collect();
                if frames.len() > 1 && frames.len() == v.sel.len() {
                    let keep = v.sel.clone();
                    for f in frames {
                        self.boards.open.as_mut().unwrap().sel = HashSet::from([f]);
                        self.board_arrange(how, cx);
                    }
                    self.boards.open.as_mut().unwrap().sel = keep;
                    self.board_sync_sel();
                } else {
                    self.board_arrange(how, cx)
                }
            }
            Cmd::Align(how) => self.board_align(how, cx),
            Cmd::SortIntoFrames(by) => self.board_sort_into_frames(by, cx),
            Cmd::PlaceAll => {
                let ids = self.board_unplaced();
                if ids.is_empty() {
                    self.toast("Everything is on the board", false, cx);
                } else {
                    let at = free_spot(&self.boards.open.as_ref().unwrap().m);
                    self.board_place(ids, at, true, cx);
                }
            }
            Cmd::ToggleTray => {
                let v = self.boards.open.as_mut().unwrap();
                v.tray = !v.tray;
                cx.notify();
            }
            Cmd::ToggleOutline => {
                let v = self.boards.open.as_mut().unwrap();
                v.outline = !v.outline;
                if !v.outline {
                    v.find = None;
                    v.hits.clear();
                    // the search field may have had the keyboard
                    self.org.focus_next = Some(self.focus.clone());
                }
                cx.notify();
            }
            Cmd::Find => self.board_find(cx),
            Cmd::Export(f) => self.board_export(Some(f), cx),
            Cmd::CopyImage => self.board_export(None, cx),
            Cmd::ToggleMinimap => {
                let v = self.boards.open.as_mut().unwrap();
                v.minimap = !v.minimap;
                cx.notify();
            }
            Cmd::ToggleSnap => {
                let v = self.boards.open.as_mut().unwrap();
                v.snap = !v.snap;
                let on = v.snap;
                self.toast(if on { "Snapping on" } else { "Snapping off" }, false, cx);
            }
            Cmd::SetAlbumOrder => self.board_set_album_order(cx),
            Cmd::UseDateOrder => {
                let Some(a) = self.boards.open.as_ref().and_then(|v| v.album) else { return };
                self.board_order_mode(a, "date", cx);
            }
            Cmd::FramesToAlbums => self.board_frames_to_albums(cx),
            Cmd::NewAlbumFromSelection => self.start_new_album(cx),
            Cmd::RemoveUnplacedFromAlbum => {
                let Some(a) = self.boards.open.as_ref().and_then(|v| v.album) else { return };
                let ids = self.board_unplaced();
                if ids.is_empty() {
                    return self.toast("Every photo of the album is on the board", false, cx);
                }
                let n = ids.len();
                self.apply_and_record(organize::Op::AlbumRemove(a, ids), cx);
                self.toast(format!("Removed {n} photo(s) that weren't on the board from the album"), true, cx);
            }
            Cmd::Background(i) => {
                let v = self.boards.open.as_mut().unwrap();
                v.bg = ["plain", "dots", "grid"][(i as usize).min(2)].to_string();
                let (id, bg) = (v.id, v.bg.clone());
                self.server(move || api::patch_board(id, &serde_json::json!({"bg": bg})), cx);
                cx.notify();
            }
            Cmd::Color(i) => {
                let v = self.boards.open.as_mut().unwrap();
                let ids: Vec<String> = v.sel.iter().cloned().collect();
                let before = v.states(&ids);
                for id in &ids {
                    if let Some(it) = v.m.get_mut(id) {
                        let pal: &[&str] = if it.kind == Kind::Note { &NOTE_COLORS } else { &INK };
                        if it.kind != Kind::Photo && it.kind != Kind::Frame {
                            it.data["color"] = serde_json::json!(pal[(i as usize) % pal.len()]);
                        }
                    }
                }
                self.board_commit(before, cx);
            }
            Cmd::ResetSize => {
                let v = self.boards.open.as_mut().unwrap();
                let ids: Vec<String> = v.sel.iter().cloned().collect();
                let before = v.states(&ids);
                for id in &ids {
                    let Some(it) = v.m.get(id).cloned() else { continue };
                    if it.kind != Kind::Photo {
                        continue;
                    }
                    let a = it.photo_id.as_deref().and_then(|p| self.lib.get(p)).map(|i| i.aspect()).unwrap_or(it.w / it.h.max(1.0));
                    let (w, h) = fit_edge(a, PHOTO_EDGE);
                    if let Some(m) = v.m.get_mut(id) {
                        m.w = w;
                        m.h = h;
                        m.data.as_object_mut().map(|o| o.remove("crop"));
                    }
                }
                self.board_commit(before, cx);
            }
            Cmd::ResetCrop => {
                let v = self.boards.open.as_mut().unwrap();
                let ids: Vec<String> = v.sel.iter().cloned().collect();
                let before = v.states(&ids);
                for id in &ids {
                    if let Some(m) = v.m.get_mut(id) {
                        m.data.as_object_mut().map(|o| o.remove("crop"));
                    }
                }
                self.board_commit(before, cx);
            }
            Cmd::EditText => {
                let id = self.boards.open.as_ref().and_then(|v| (v.sel.len() == 1).then(|| v.sel.iter().next().cloned()).flatten());
                if let Some(id) = id {
                    self.board_edit_text(id, cx);
                }
            }
            Cmd::OpenPhoto => self.open_selected_photo(cx),
            Cmd::TraySource(a) => {
                let v = self.boards.open.as_mut().unwrap();
                v.tray_src = Some(a);
                v.tray = true;
                if !self.org.members.contains_key(&a) {
                    self.load_members(a, cx);
                }
                cx.notify();
            }
        }
    }

    fn apply_and_record(&mut self, op: organize::Op, cx: &mut Context<Self>) {
        let inv = self.apply_op(op, cx);
        self.record(inv);
    }

    fn open_selected_photo(&mut self, cx: &mut Context<Self>) {
        self.refresh_view();
        let pos = self.view.iter().position(|&i| self.sel.contains(&self.lib.items[i].id));
        if let Some(p) = pos {
            self.open_viewer(p, cx);
        }
    }

    fn board_delete(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.sel.is_empty() {
            return;
        }
        // a frame goes alone; what was in it stays where it is
        let ids: Vec<String> = v.sel.iter().cloned().collect();
        let kids: Vec<String> = ids.iter().flat_map(|f| v.m.children(f)).filter(|k| !v.sel.contains(k)).collect();
        let mut touched = ids.clone();
        touched.extend(kids.iter().cloned());
        let before = v.states(&touched);
        for k in &kids {
            if let Some(it) = v.m.get_mut(k) {
                it.parent = None;
            }
        }
        for id in &ids {
            v.m.set(id, None);
        }
        let photos = before.iter().filter(|(id, st)| ids.contains(id) && st.as_ref().is_some_and(|i| i.kind == Kind::Photo)).count();
        let album = v.album.is_some();
        v.sel.clear();
        self.board_sync_sel();
        self.board_commit(before, cx);
        if photos > 0 && album {
            self.toast(format!("{photos} photo(s) back in the tray (still in the album)"), true, cx);
        }
    }

    fn board_duplicate(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let mut new_sel = HashSet::new();
        let mut before = Vec::new();
        let mut z = v.m.top_z();
        let copies: Vec<Item> = v.selected_items().into_iter().filter(|i| i.kind != Kind::Photo || v.album.is_none()).cloned().collect();
        for mut it in copies {
            z += 1.0;
            it.id = new_id();
            it.z = z;
            it.translate(24.0, 24.0);
            before.push((it.id.clone(), None));
            new_sel.insert(it.id.clone());
            v.m.set(&it.id.clone(), Some(it));
        }
        if new_sel.is_empty() {
            return self.toast("Photos are on an album's board once; duplicate works on notes, text and shapes", false, cx);
        }
        v.sel = new_sel;
        self.board_sync_sel();
        self.board_commit(before, cx);
    }

    fn board_group(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let Some(b) = v.sel_bounds() else { return };
        let ids: Vec<String> = v.sel.iter().cloned().collect();
        let fr = Item {
            id: new_id(),
            kind: Kind::Frame,
            photo_id: None,
            x: b.x - GAP,
            y: b.y - GAP,
            w: b.w + 2.0 * GAP,
            h: b.h + 2.0 * GAP,
            rot: 0.0,
            z: v.m.bottom_z() - 1.0,
            parent: None,
            data: serde_json::json!({"title": "Group"}),
        };
        let mut before = v.states(&ids);
        before.push((fr.id.clone(), None));
        let fid = fr.id.clone();
        for id in &ids {
            if let Some(it) = v.m.get_mut(id) {
                if it.kind != Kind::Frame {
                    it.parent = Some(fid.clone());
                }
            }
        }
        v.m.set(&fid, Some(fr));
        v.sel = HashSet::from([fid.clone()]);
        self.board_sync_sel();
        self.board_commit(before, cx);
        self.board_edit_text(fid, cx);
    }

    fn board_ungroup(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let frames: Vec<String> = v.sel.iter().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Frame)).cloned().collect();
        if frames.is_empty() {
            return;
        }
        let kids: Vec<String> = frames.iter().flat_map(|f| v.m.children(f)).collect();
        let mut touched = frames.clone();
        touched.extend(kids.iter().cloned());
        let before = v.states(&touched);
        for k in &kids {
            if let Some(it) = v.m.get_mut(k) {
                it.parent = None;
            }
        }
        for f in &frames {
            v.m.set(f, None);
        }
        v.sel = kids.into_iter().collect();
        self.board_sync_sel();
        self.board_commit(before, cx);
    }

    fn board_z(&mut self, c: Cmd, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let ids: Vec<String> = v.m.items.iter().filter(|i| v.sel.contains(&i.id)).map(|i| i.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let before = v.states(&ids);
        let (top, bottom) = (v.m.top_z(), v.m.bottom_z());
        for (n, id) in ids.iter().enumerate() {
            let n = n as f32;
            if let Some(it) = v.m.get_mut(id) {
                it.z = match c {
                    Cmd::ToFront => top + 1.0 + n,
                    Cmd::ToBack => bottom - ids.len() as f32 + n,
                    Cmd::Forward => it.z + 1.5,
                    _ => it.z - 1.5,
                };
            }
        }
        v.m.resort();
        self.board_commit(before, cx);
    }

    /// Album members (or the tray source album's photos) not on the board yet, by date.
    pub fn board_unplaced(&self) -> Vec<String> {
        let Some(v) = self.boards.open.as_ref() else { return Vec::new() };
        let Some(src) = v.tray_src.or(v.album) else { return Vec::new() };
        let Some(members) = self.org.members.get(&src) else { return Vec::new() };
        let on = v.m.photo_ids();
        let mut out: Vec<&crate::library::Item> =
            members.iter().filter(|id| !on.contains(*id)).filter_map(|id| self.lib.get(id)).filter(|i| i.deleted_at.is_none()).collect();
        out.sort_by(|a, b| a.capture_dt.cmp(&b.capture_dt).then(a.id.cmp(&b.id)));
        out.into_iter().map(|i| i.id.clone()).collect()
    }

    /// Puts photos on the board at `at` (world): a grid, or one by one in a row.
    pub fn board_place(&mut self, ids: Vec<String>, at: (f32, f32), select: bool, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let on = v.m.photo_ids();
        let list: Vec<(String, f32)> = ids.iter().filter(|id| !on.contains(*id) || v.album.is_none()).map(|id| (id.clone(), self.lib.get(id).map(|i| i.aspect()).unwrap_or(1.5))).collect();
        if list.is_empty() {
            return;
        }
        let width = natural_width(list.len(), PHOTO_EDGE, 1.8);
        let placed = arrange(&list, at, width, PHOTO_EDGE, Arrange::Grid);
        let mut z = v.m.top_z();
        let mut before = Vec::new();
        let mut new_sel = HashSet::new();
        let skip = HashSet::new();
        for (pid, r) in placed {
            z += 1.0;
            let mut it = photo_item(&pid, r.w / r.h.max(1.0), (r.x, r.y), z);
            it.w = r.w;
            it.h = r.h;
            it.parent = v.m.frame_at(&r, &skip);
            before.push((it.id.clone(), None));
            new_sel.insert(it.id.clone());
            v.m.set(&it.id.clone(), Some(it));
        }
        v.tray_sel.clear();
        if select {
            v.sel = new_sel;
        }
        self.board_sync_sel();
        self.board_commit(before, cx);
    }

    /// Arrange: 0 grid, 1 rows, 2 pile, 3 by date (rows), 4 by rating (rows). Applies to the
    /// selection, or inside a selected frame, or to the whole board's loose photos.
    fn board_arrange(&mut self, how: u8, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        // what to arrange and where
        let frame = (v.sel.len() == 1).then(|| v.sel.iter().next().cloned()).flatten().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Frame));
        let targets: Vec<String> = if let Some(f) = &frame {
            v.m.children(f).into_iter().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Photo)).collect()
        } else if !v.sel.is_empty() {
            v.sel.iter().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Photo)).cloned().collect()
        } else {
            v.m.items.iter().filter(|i| i.kind == Kind::Photo && i.parent.is_none()).map(|i| i.id.clone()).collect()
        };
        if targets.is_empty() {
            return;
        }
        let order: HashMap<String, usize> = reading_order(&v.m).into_iter().enumerate().map(|(i, id)| (id, i)).collect();
        let mut list: Vec<(String, f32, i32, String)> = targets
            .iter()
            .filter_map(|id| {
                let it = v.m.get(id)?;
                let lib = it.photo_id.as_deref().and_then(|p| self.lib.get(p));
                Some((id.clone(), it.w / it.h.max(1.0), lib.map(|l| l.rating).unwrap_or(0), lib.and_then(|l| l.capture_dt.clone()).unwrap_or_default()))
            })
            .collect();
        match how {
            3 => list.sort_by(|a, b| a.3.cmp(&b.3)),
            4 => list.sort_by(|a, b| b.2.cmp(&a.2).then(a.3.cmp(&b.3))),
            _ => list.sort_by_key(|x| order.get(&x.0).copied().unwrap_or(usize::MAX)),
        }
        let area = match &frame {
            Some(f) => v.m.get(f).map(|i| i.rect()).unwrap(),
            None => v.m.bounds(Some(&targets.iter().cloned().collect())).unwrap_or_default(),
        };
        let edge = list.iter().filter_map(|x| v.m.get(&x.0)).map(|i| i.w.max(i.h)).sum::<f32>() / list.len() as f32;
        let edge = edge.clamp(80.0, 800.0);
        let width = if frame.is_some() { (area.w - 2.0 * GAP).max(edge) } else { natural_width(list.len(), edge, 1.6) };
        let origin = if frame.is_some() { (area.x + GAP, area.y + GAP) } else { (area.x, area.y) };
        let style = match how {
            1 | 3 | 4 => Arrange::Rows,
            2 => Arrange::Pile,
            _ => Arrange::Grid,
        };
        let items: Vec<(String, f32)> = list.iter().map(|x| (x.0.clone(), x.1)).collect();
        let placed = arrange(&items, origin, width, edge, style);
        let mut ids = targets.clone();
        if let Some(f) = &frame {
            ids.push(f.clone());
        }
        let before = v.states(&ids);
        let mut z = v.m.top_z();
        for (id, r) in &placed {
            z += 1.0;
            if let Some(it) = v.m.get_mut(id) {
                let dx = r.x - it.x;
                let dy = r.y - it.y;
                it.translate(dx, dy);
                it.w = r.w;
                it.h = r.h;
                if style == Arrange::Pile {
                    it.z = z;
                }
            }
        }
        // the frame grows (or shrinks) around what it holds
        if let Some(f) = &frame {
            let inner = placed.iter().map(|(_, r)| *r).reduce(|a, b| a.union(&b));
            if let (Some(inner), Some(fr)) = (inner, v.m.get_mut(f)) {
                fr.w = (inner.right() - fr.x + GAP).max(fr.w.min(inner.right() - fr.x + GAP));
                fr.h = inner.bottom() - fr.y + GAP;
            }
        }
        v.m.resort();
        self.board_commit(before, cx);
    }

    fn board_align(&mut self, how: u8, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let rects: Vec<(String, R)> = v.selected_items().iter().map(|i| (i.id.clone(), i.rect())).collect();
        if rects.len() < 2 {
            return;
        }
        let a = [Align::Left, Align::CenterX, Align::Right, Align::Top, Align::CenterY, Align::Bottom, Align::SpreadX, Align::SpreadY][(how as usize).min(7)];
        let moves = align(&rects, a);
        let sel: HashSet<String> = rects.iter().map(|(id, _)| id.clone()).collect();
        let all = v.m.with_children(&sel);
        let before = v.states(&all);
        for (id, (x, y)) in moves {
            let Some(it) = v.m.get(&id).cloned() else { continue };
            let (dx, dy) = (x - it.x, y - it.y);
            let mv = v.m.with_children(&HashSet::from([id]));
            for m in mv {
                if let Some(o) = v.m.get_mut(&m) {
                    o.translate(dx, dy);
                }
            }
        }
        self.board_commit(before, cx);
    }

    /// Sorts the photos (selection, or every loose photo plus the unplaced ones on an album
    /// board) into new frames: 0 by rating, 1 by day, 2 by camera, 3 by month.
    fn board_sort_into_frames(&mut self, by: u8, cx: &mut Context<Self>) {
        // unplaced photos join in (that's the point on a fresh album board)
        let unplaced = if self.boards.open.as_ref().is_some_and(|v| v.sel.is_empty()) { self.board_unplaced() } else { Vec::new() };
        if !unplaced.is_empty() {
            let at = free_spot(&self.boards.open.as_ref().unwrap().m);
            self.board_place(unplaced, at, false, cx);
        }
        // groupings that need more than one photo at a time: (sort key, title) per photo id
        let pre: HashMap<String, (String, String)> = match by {
            5 => self.board_burst_keys(),
            6 => self.board_colour_keys(),
            _ => HashMap::new(),
        };
        let Some(v) = self.boards.open.as_mut() else { return };
        // nothing selected: the loose photos; none loose either: everything (a regroup)
        let mut regroup = false;
        let ids: Vec<String> = if v.sel.is_empty() {
            let loose: Vec<String> = v.m.items.iter().filter(|i| i.kind == Kind::Photo && i.parent.is_none()).map(|i| i.id.clone()).collect();
            if loose.is_empty() {
                regroup = true;
                v.m.items.iter().filter(|i| i.kind == Kind::Photo).map(|i| i.id.clone()).collect()
            } else {
                loose
            }
        } else {
            v.sel.iter().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Photo)).cloned().collect()
        };
        if ids.is_empty() {
            return;
        }
        let old_frames: Vec<String> = if regroup { v.m.items.iter().filter(|i| i.kind == Kind::Frame).map(|i| i.id.clone()).collect() } else { Vec::new() };
        let mut groups: Vec<(String, String, Vec<(String, f32)>)> = Vec::new(); // (sort key, title, items)
        for id in &ids {
            let it = v.m.get(id).unwrap();
            let lib = it.photo_id.as_deref().and_then(|p| self.lib.get(p));
            let (key, title) = match by {
                0 => {
                    let r = lib.map(|l| l.rating).unwrap_or(0);
                    let t = match r {
                        r if r < 0 => "Rejected".to_string(),
                        0 => "Unrated".to_string(),
                        r => "★".repeat(r as usize),
                    };
                    (format!("{:02}", 10 - r), t)
                }
                1 | 3 => {
                    let dt = lib.and_then(|l| l.capture_dt.clone()).unwrap_or_default();
                    let k = if by == 1 { dt.get(..10).unwrap_or("").to_string() } else { dt.get(..7).unwrap_or("").to_string() };
                    let t = if k.is_empty() {
                        "No Date".to_string()
                    } else if by == 1 {
                        crate::library::day_title(&k.replace(':', "-"), chrono::Local::now().date_naive())
                    } else {
                        crate::library::month_title(&k.replace(':', "-"))
                    };
                    (k, t)
                }
                4 => {
                    let l = lib.and_then(|l| l.lens.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| "Unknown Lens".into());
                    (l.clone(), l)
                }
                5 | 6 => it.photo_id.as_deref().and_then(|p| pre.get(p).cloned()).unwrap_or_else(|| ("~".into(), if by == 5 { "Singles".into() } else { "Not Loaded Yet".into() })),
                _ => {
                    let c = lib.and_then(|l| l.camera.clone()).unwrap_or_else(|| "Unknown Camera".into());
                    (c.clone(), c)
                }
            };
            let entry = (id.clone(), it.w / it.h.max(1.0));
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.2.push(entry),
                None => groups.push((key, title, vec![entry])),
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        let origin = match v.m.bounds(Some(&ids.iter().cloned().collect())) {
            Some(b) => (b.x, b.y),
            None => (0.0, 0.0),
        };
        let laid = arrange_groups(&groups.into_iter().map(|(_, t, i)| (t, i)).collect::<Vec<_>>(), origin, PHOTO_EDGE, 5200.0);
        // everything else on the board moves out of the way (below the new frames)
        let total = laid.iter().map(|(_, f, _)| *f).reduce(|a, b| a.union(&b));
        let mut before = v.states(&ids);
        let moving: HashSet<String> = ids.iter().cloned().collect();
        if let Some(t) = total {
            let others: Vec<String> = v.m.items.iter().filter(|i| !moving.contains(&i.id) && i.parent.is_none()).map(|i| i.id.clone()).collect();
            let hit: Vec<String> = others.iter().filter(|id| v.m.get(id).is_some_and(|i| i.rect().intersects(&t.inflate(FRAME_PAD)))).cloned().collect();
            if !hit.is_empty() {
                let all = v.m.with_children(&hit.iter().cloned().collect());
                let dy = t.bottom() + FRAME_PAD * 3.0 - hit.iter().filter_map(|id| v.m.get(id)).map(|i| i.y).fold(f32::MAX, f32::min);
                before.extend(v.states(&all));
                for id in all {
                    if let Some(it) = v.m.get_mut(&id) {
                        it.translate(0.0, dy);
                    }
                }
            }
        }
        let mut z = v.m.bottom_z();
        let mut new_frames = HashSet::new();
        for (title, fr, items) in laid {
            z -= 1.0;
            let fid = new_id();
            before.push((fid.clone(), None));
            v.m.set(&fid, Some(Item { id: fid.clone(), kind: Kind::Frame, photo_id: None, x: fr.x, y: fr.y, w: fr.w, h: fr.h, rot: 0.0, z, parent: None, data: serde_json::json!({"title": title}) }));
            for (id, r) in items {
                if let Some(it) = v.m.get_mut(&id) {
                    it.set_rect(r);
                    it.parent = Some(fid.clone());
                }
            }
            new_frames.insert(fid);
        }
        // a regroup leaves the old frames empty: they go (notes or text in them stay)
        for f in old_frames {
            if v.m.children(&f).is_empty() {
                before.extend(v.states(std::slice::from_ref(&f)));
                v.m.set(&f, None);
            }
        }
        v.sel = new_frames;
        let r = v.sel_bounds();
        v.fit(r, true);
        self.board_sync_sel();
        self.board_commit(before, cx);
    }

    /// The album's order becomes the board's reading order (its gallery follows).
    fn board_set_album_order(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.boards.open.as_ref().and_then(|v| v.album) else {
            return self.toast("Only an album's board sets an album order", false, cx);
        };
        let ids: Vec<String> = self.board_view_order().unwrap_or_default().into_iter().map(|i| self.lib.items[i].id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let n = ids.len();
        let unplaced = self.board_unplaced().len();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::set_album_order(a, &ids) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(members) => {
                    t.org.members.insert(a, members);
                    if let Some(al) = t.org.albums.iter_mut().find(|x| x.id == a) {
                        al.order_mode = Some("manual".into());
                    }
                    let tail = if unplaced > 0 { format!("; {unplaced} not on the board follow at the end") } else { String::new() };
                    let gallery = if t.gallery_of(a).is_some() { " The gallery follows on its next sync." } else { "" };
                    t.toast(format!("The album's order is now the board's ({n} photos{tail}).{gallery}"), false, cx);
                    t.view_dirty = true;
                }
                Err(e) => t.failed(format!("Couldn't set the album order: {e}"), None, cx),
            });
        })
        .detach();
    }

    fn board_order_mode(&mut self, a: i64, mode: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::set_album_order_mode(a, mode) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(members) => {
                    t.org.members.insert(a, members);
                    if let Some(al) = t.org.albums.iter_mut().find(|x| x.id == a) {
                        al.order_mode = Some(mode.into());
                    }
                    t.toast(if mode == "date" { "The album is in date order again (the board order is kept)" } else { "The album uses its own order" }, false, cx);
                    t.view_dirty = true;
                }
                Err(e) => t.failed(format!("Couldn't change the album order: {e}"), None, cx),
            });
        })
        .detach();
    }

    /// Every named frame becomes an album (or adds to the album of that name).
    /// Asks before making albums: a frame named like an existing album (maybe a published one)
    /// adds to that album.
    fn board_frames_to_albums(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_ref() else { return };
        let picked: HashSet<&str> = v.selected_items().into_iter().filter(|i| i.kind == Kind::Frame).map(|i| i.id.as_str()).collect();
        let frames = titled_frames(&v.m, |id| picked.is_empty() || picked.contains(id));
        if frames.is_empty() {
            return self.toast("Name a frame with photos in it (double-click its title) to make an album of it", false, cx);
        }
        let board = v.id;
        cx.spawn(async move |this, cx| {
            // asked fresh: only albums opened before have their members here
            let res = cx
                .background_executor()
                .spawn(async move {
                    let albums = api::albums()?;
                    let mut jobs = Vec::new();
                    for (title, mut photos) in frames {
                        let a = albums.iter().find(|a| a.name.to_lowercase() == title.to_lowercase());
                        if let Some(a) = a {
                            let have: HashSet<String> = api::album_members(a.id)?.into_iter().collect();
                            photos.retain(|p| !have.contains(p));
                        }
                        jobs.push(FrameAlbum { title, album: a.map(|a| a.id), published: a.is_some_and(|a| a.published > 0), photos });
                    }
                    Ok::<_, api::ApiError>(jobs)
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                if t.org.sheet.is_some() || t.boards.open.as_ref().map(|v| v.id) != Some(board) {
                    return;
                }
                match res {
                    Err(e) => t.failed(format!("Couldn't look at the albums: {e}"), None, cx),
                    Ok(jobs) if jobs.iter().all(|j| j.photos.is_empty()) => t.toast("The albums already have every photo in these frames", false, cx),
                    Ok(jobs) => {
                        t.org.sheet = Some(organize::Sheet::ConfirmFrameAlbums { jobs });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// What the frames would do, one line per album.
    pub fn frame_albums_body(&self, jobs: &[FrameAlbum]) -> AnyElement {
        let line = |j: &FrameAlbum| {
            let n = j.photos.len();
            let photos = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
            let what = match j.album {
                None => format!("new album, {photos}"),
                Some(_) if n == 0 => "has them all already".to_string(),
                Some(_) => format!("already exists, adds {photos}"),
            };
            div()
                .flex()
                .flex_col()
                .child(div().text_size(px(13.)).text_color(rgb(pal().text)).truncate().child(j.title.clone()))
                .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(what))
                .when(j.published && n > 0, |d| d.child(div().text_size(px(12.)).text_color(rgb(0xff9f0a)).child("Published: its online gallery gets them too")))
        };
        div().id("frame-albums").w(px(360.)).max_h(px(320.)).overflow_y_scroll().flex().flex_col().gap(px(10.)).children(jobs.iter().map(line)).into_any_element()
    }

    pub fn make_frame_albums(&mut self, jobs: Vec<FrameAlbum>, cx: &mut Context<Self>) {
        let jobs: Vec<FrameAlbum> = jobs.into_iter().filter(|j| !j.photos.is_empty()).collect();
        let made = jobs.iter().filter(|j| j.album.is_none()).count();
        let grown = jobs.len() - made;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    for j in jobs {
                        let id = match j.album {
                            Some(id) => id,
                            None => api::create_album(&j.title)?.id,
                        };
                        api::album_add(id, &j.photos)?;
                    }
                    Ok::<(), api::ApiError>(())
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.load_albums(cx);
                match res {
                    Ok(()) => t.toast(format!("From the frames: {made} new album(s), {grown} added to"), false, cx),
                    Err(e) => t.failed(format!("Couldn't make the albums: {e}"), None, cx),
                }
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ text editing

    fn board_edit_text(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let Some(it) = v.m.get(&id).cloned() else { return };
        if !matches!(it.kind, Kind::Text | Kind::Note | Kind::Frame) {
            return;
        }
        let input = cx.new(|cx| {
            let mut i = TextInput::new(it.text().to_string(), if it.kind == Kind::Frame { "Frame name" } else { "Text" }, cx).bare();
            let n = it.text().len();
            i.select(0..n, cx);
            i
        });
        let sub = cx.subscribe(&input, |this, e, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.board_finish_edit(cx),
            InputEvent::Cancel => this.board_cancel_edit(cx),
            InputEvent::Changed => {
                let text = e.read(cx).text().to_string();
                if let Some(v) = this.boards.open.as_mut() {
                    if let Some((id, _, _, _)) = &v.edit {
                        let id = id.clone();
                        if let Some(it) = v.m.get_mut(&id) {
                            it.set_text(&text);
                        }
                    }
                }
                cx.notify();
            }
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        v.edit = Some((id, Some(it), input, sub));
        cx.notify();
    }

    pub fn board_editing_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.boards.open.as_ref().and_then(|v| v.edit.as_ref()).is_some_and(|(_, _, e, _)| e.read(cx).focus_handle(cx).is_focused(window))
    }

    pub fn board_finish_edit(&mut self, cx: &mut Context<Self>) {
        let Some(mut v) = self.boards.open.take() else { return };
        self.board_finish_edit_in(&mut v, cx);
        self.boards.open = Some(v);
        self.org.focus_next = Some(self.focus.clone());
        cx.notify();
    }

    fn board_finish_edit_in(&mut self, v: &mut BoardView, cx: &mut Context<Self>) {
        let Some((id, before, input, _)) = v.edit.take() else { return };
        let text = input.read(cx).text().to_string();
        let ts = now();
        // an empty text or note goes away; a frame keeps its (empty) title
        let gone = text.trim().is_empty() && v.m.get(&id).is_some_and(|i| matches!(i.kind, Kind::Text | Kind::Note));
        if gone {
            v.m.set(&id, None);
            v.sel.remove(&id);
        } else if let Some(it) = v.m.get_mut(&id) {
            it.set_text(&text);
            if it.kind == Kind::Text {
                let size = it.data["size"].as_f64().unwrap_or(28.0) as f32;
                it.w = (text.chars().count() as f32 * size * 0.56).max(size * 2.0);
                it.h = size * 1.35;
            }
        }
        let cur = v.m.get(&id).cloned();
        if cur != before {
            v.pending.retain(|p| p.id != id);
            v.pending.push(Pending { id: id.clone(), state: cur, ts });
            self.record(organize::Op::Board { board: v.id, items: vec![(id, before)] });
            v.flush_at = Some(Instant::now());
            // flushed by the timer started on the next change, or right here
            let ops: Vec<serde_json::Value> = v.pending.drain(..).map(|p| p.op()).collect();
            let bid = v.id;
            if bid != 0 {
                self.server(move || api::board_ops(bid, &ops).map(|_| ()), cx);
            }
            v.flush_at = None;
        }
    }

    pub fn board_cancel_edit(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let Some((id, before, _, _)) = v.edit.take() else { return };
        match before {
            Some(b) if !b.text().is_empty() || b.kind == Kind::Frame => v.m.set(&id, Some(b)),
            _ => {
                // a new, never-typed text or note
                v.m.set(&id, None);
                v.sel.remove(&id);
                v.pending.retain(|p| p.id != id);
                let bid = v.id;
                let ts = now();
                self.server(move || api::board_ops(bid, &[Pending { id: id.clone(), state: None, ts }.op()]).map(|_| ()), cx);
            }
        }
        self.org.focus_next = Some(self.focus.clone());
        cx.notify();
    }

    // ------------------------------------------------------------------ pointer

    fn board_down(&mut self, p: (f32, f32), ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.edit.is_some() {
            self.board_finish_edit(cx);
        }
        let v = self.boards.open.as_mut().unwrap();
        let w = v.cam.to_world(p);
        let m = ev.modifiers;
        if ev.button == MouseButton::Middle || (ev.button == MouseButton::Left && (v.tool == Tool::Hand || v.space)) {
            v.cam_anim = None;
            v.drag = Some(Drag::Pan { start: p, cam: v.cam });
            return cx.notify();
        }
        if ev.button == MouseButton::Right {
            let hit = v.m.hit(w, 6.0 / v.cam.zoom, 24.0 / v.cam.zoom).map(|i| i.id.clone());
            if let Some(id) = &hit {
                if !v.sel.contains(id) {
                    v.sel = HashSet::from([id.clone()]);
                    self.board_sync_sel();
                }
            }
            let at = ev.position;
            return self.board_menu(hit, w, at, window, cx);
        }
        if ev.button != MouseButton::Left {
            return;
        }
        match v.tool {
            Tool::Select | Tool::Hand => {
                if let Some(h) = v.handle_at(p) {
                    let ids = v.m.with_children(&v.sel);
                    let orig: Vec<Item> = ids.iter().filter_map(|id| v.m.get(id).cloned()).collect();
                    let aspect = v.selected_items().iter().any(|i| i.kind == Kind::Photo) != m.shift;
                    let bbox = v.sel_bounds().unwrap_or_default();
                    v.drag = Some(Drag::Resize { handle: h, orig, bbox, aspect });
                    return cx.notify();
                }
                let hit = v.m.hit(w, 6.0 / v.cam.zoom, 24.0 / v.cam.zoom).cloned();
                match hit {
                    Some(it) => {
                        if ev.click_count >= 2 {
                            v.sel = HashSet::from([it.id.clone()]);
                            self.board_sync_sel();
                            return match it.kind {
                                Kind::Photo => self.open_selected_photo(cx),
                                Kind::Text | Kind::Note | Kind::Frame => self.board_edit_text(it.id, cx),
                                _ => {}
                            };
                        }
                        let toggle = m.shift || m.control || m.platform;
                        let mut clicked = None;
                        if toggle {
                            if !v.sel.remove(&it.id) {
                                v.sel.insert(it.id.clone());
                            }
                        } else if !v.sel.contains(&it.id) {
                            v.sel = HashSet::from([it.id.clone()]);
                        } else {
                            // a click (no drag) on one of several selected keeps just that one
                            clicked = Some(it.id.clone());
                        }
                        self.board_sync_sel();
                        let v = self.boards.open.as_mut().unwrap();
                        if v.sel.contains(&it.id) {
                            let ids = v.m.with_children(&v.sel);
                            let orig = ids.iter().filter_map(|id| v.m.get(id).cloned()).collect();
                            v.drag = Some(Drag::Move { start: w, screen: p, orig, moved: false, clicked });
                        }
                    }
                    None => {
                        let base = if m.shift || m.control || m.platform { v.sel.clone() } else { HashSet::new() };
                        if base.is_empty() && !v.sel.is_empty() {
                            v.sel.clear();
                            self.board_sync_sel();
                        }
                        let v = self.boards.open.as_mut().unwrap();
                        v.drag = Some(Drag::Band { start: w, cur: w, base });
                    }
                }
            }
            Tool::Text | Tool::Note => {
                let note = v.tool == Tool::Note;
                let z = v.m.top_z() + 1.0;
                let parent = v.m.frame_at(&R::new(w.0, w.1, 1.0, 1.0), &HashSet::new());
                let it = if note {
                    Item { id: new_id(), kind: Kind::Note, photo_id: None, x: w.0 - 90.0, y: w.1 - 90.0, w: 180.0, h: 180.0, rot: 0.0, z, parent, data: serde_json::json!({"text": "", "color": NOTE_COLORS[0]}) }
                } else {
                    Item { id: new_id(), kind: Kind::Text, photo_id: None, x: w.0, y: w.1 - 18.0, w: 200.0, h: 38.0, rot: 0.0, z, parent, data: serde_json::json!({"text": "", "size": 28}) }
                };
                let id = it.id.clone();
                v.m.set(&id, Some(it));
                v.sel = HashSet::from([id.clone()]);
                v.tool = Tool::Select;
                self.board_sync_sel();
                // committed when the typing ends (an empty one just goes away)
                self.board_edit_text(id.clone(), cx);
                if let Some(v) = self.boards.open.as_mut() {
                    if let Some(e) = v.edit.as_mut() {
                        e.1 = None;
                    }
                }
            }
            Tool::Frame | Tool::Shape | Tool::Arrow => {
                let kind = match v.tool {
                    Tool::Frame => Kind::Frame,
                    Tool::Shape => Kind::Shape,
                    _ => Kind::Arrow,
                };
                v.drag = Some(Drag::Create { kind, start: w, cur: w });
            }
            Tool::Pen => v.drag = Some(Drag::Pen { pts: vec![w] }),
        }
        cx.notify();
    }

    fn board_move(&mut self, p: (f32, f32), pressed: bool, shift: bool, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        v.hover = Some(p);
        let Some(mut drag) = v.drag.take() else { return };
        if !pressed {
            v.drag = Some(drag);
            return self.board_up(cx);
        }
        let w = v.cam.to_world(p);
        match &mut drag {
            Drag::Pan { start, cam } => {
                v.cam.x = cam.x - (p.0 - start.0) / v.cam.zoom;
                v.cam.y = cam.y - (p.1 - start.1) / v.cam.zoom;
            }
            Drag::Move { start, screen, orig, moved, .. } => {
                if !*moved && (p.0 - screen.0).hypot(p.1 - screen.1) < SLOP {
                    v.drag = Some(drag);
                    return;
                }
                *moved = true;
                let (mut dx, mut dy) = (w.0 - start.0, w.1 - start.1);
                v.guides.clear();
                if v.snap && !shift {
                    let moving: HashSet<&str> = orig.iter().map(|i| i.id.as_str()).collect();
                    let sel_orig: Vec<&Item> = orig.iter().filter(|i| v.sel.contains(&i.id)).collect();
                    if let Some(b) = sel_orig.iter().map(|i| i.rect()).reduce(|a, b| a.union(&b)) {
                        let moved_b = R { x: b.x + dx, y: b.y + dy, ..b };
                        let near = moved_b.inflate(600.0 / v.cam.zoom);
                        let others: Vec<R> = v.m.items.iter().filter(|i| !moving.contains(i.id.as_str()) && i.kind != Kind::Pen && i.kind != Kind::Arrow).map(|i| i.rect()).filter(|r| r.intersects(&near)).take(400).collect();
                        let ((sx, sy), g) = snap(moved_b, &others, 6.0 / v.cam.zoom);
                        dx += sx;
                        dy += sy;
                        v.guides = g;
                    }
                }
                for o in orig.iter() {
                    if let Some(it) = v.m.get_mut(&o.id) {
                        let mut n = o.clone();
                        n.translate(dx, dy);
                        n.z = it.z;
                        *it = n;
                    }
                }
            }
            Drag::Resize { handle, orig, bbox, aspect } => {
                let b = *bbox;
                // the opposite corner stays
                let anchor = match handle {
                    0 => (b.right(), b.bottom()),
                    1 => (b.x, b.bottom()),
                    2 => (b.x, b.y),
                    _ => (b.right(), b.y),
                };
                let (mut nw, mut nh) = ((w.0 - anchor.0).abs().max(8.0), (w.1 - anchor.1).abs().max(8.0));
                if *aspect != shift {
                    let k = (nw / b.w.max(1.0)).max(nh / b.h.max(1.0));
                    nw = b.w * k;
                    nh = b.h * k;
                }
                let nx = if w.0 < anchor.0 { anchor.0 - nw } else { anchor.0 };
                let ny = if w.1 < anchor.1 { anchor.1 - nh } else { anchor.1 };
                let (kx, ky) = (nw / b.w.max(1.0), nh / b.h.max(1.0));
                for o in orig.iter() {
                    if let Some(it) = v.m.get_mut(&o.id) {
                        let r = o.rect();
                        it.set_rect(R::new(nx + (r.x - b.x) * kx, ny + (r.y - b.y) * ky, r.w * kx, r.h * ky));
                        match o.kind {
                            Kind::Text => {
                                let s = o.data["size"].as_f64().unwrap_or(28.0) as f32;
                                it.data["size"] = serde_json::json!((s * ky).clamp(6.0, 800.0));
                            }
                            Kind::Pen => {
                                let pts: Vec<serde_json::Value> = o.data["pts"].as_array().cloned().unwrap_or_default().iter().map(|q| serde_json::json!([q[0].as_f64().unwrap_or(0.0) * kx as f64, q[1].as_f64().unwrap_or(0.0) * ky as f64])).collect();
                                it.data["pts"] = serde_json::json!(pts);
                            }
                            Kind::Arrow => {
                                if let Some((a, c)) = o.arrow_pts() {
                                    let f = |q: (f32, f32)| [nx + (q.0 - b.x) * kx, ny + (q.1 - b.y) * ky];
                                    it.data["pts"] = serde_json::json!([f(a), f(c)]);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Drag::Band { start, cur, base } => {
                *cur = w;
                let r = R::span(*start, w);
                let mut s = base.clone();
                s.extend(v.m.touching(&r));
                s.extend(v.m.inside(&r));
                v.sel = s;
            }
            Drag::Create { cur, .. } => *cur = w,
            Drag::Pen { pts } => {
                if pts.last().is_none_or(|l| (l.0 - w.0).hypot(l.1 - w.1) * v.cam.zoom > 2.0) {
                    pts.push(w);
                }
            }
            Drag::Mini => {}
        }
        let band = matches!(drag, Drag::Band { .. });
        v.drag = Some(drag);
        if band {
            self.board_sync_sel();
        }
        cx.notify();
    }

    fn board_up(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let Some(drag) = v.drag.take() else { return };
        v.guides.clear();
        match drag {
            Drag::Pan { .. } | Drag::Band { .. } | Drag::Mini => {}
            Drag::Move { orig, moved, clicked, .. } => {
                if !moved {
                    if let Some(c) = clicked {
                        v.sel = HashSet::from([c]);
                        self.board_sync_sel();
                    }
                    return cx.notify();
                }
                // what moved into (or out of) a frame joins it
                let moving: HashSet<String> = orig.iter().map(|i| i.id.clone()).collect();
                let sel = v.sel.clone();
                for id in &sel {
                    let Some(it) = v.m.get(id).cloned() else { continue };
                    if it.kind == Kind::Frame {
                        continue;
                    }
                    let f = v.m.frame_at(&it.rect(), &moving);
                    if let Some(m) = v.m.get_mut(id) {
                        m.parent = f;
                    }
                }
                let before = orig.into_iter().map(|i| (i.id.clone(), Some(i))).collect();
                self.board_commit(before, cx);
            }
            Drag::Resize { orig, .. } => {
                let before = orig.into_iter().map(|i| (i.id.clone(), Some(i))).collect();
                self.board_commit(before, cx);
            }
            Drag::Create { kind, start, cur } => {
                let mut r = R::span(start, cur);
                let tiny = r.w * v.cam.zoom < 6.0 && r.h * v.cam.zoom < 6.0;
                let z = if kind == Kind::Frame { v.m.bottom_z() - 1.0 } else { v.m.top_z() + 1.0 };
                let it = match kind {
                    Kind::Arrow => {
                        let end = if tiny { (start.0 + 160.0, start.1) } else { cur };
                        r = R::span(start, end);
                        Item { id: new_id(), kind, photo_id: None, x: r.x, y: r.y, w: r.w.max(1.0), h: r.h.max(1.0), rot: 0.0, z, parent: None, data: serde_json::json!({"pts": [[start.0, start.1], [end.0, end.1]], "color": INK[0]}) }
                    }
                    _ => {
                        if tiny {
                            r = if kind == Kind::Frame { R::new(start.0, start.1, 640.0, 420.0) } else { R::new(start.0, start.1, 160.0, 120.0) };
                        }
                        let data = if kind == Kind::Frame { serde_json::json!({"title": "Frame"}) } else { serde_json::json!({"shape": "rect", "color": INK[2]}) };
                        Item { id: new_id(), kind, photo_id: None, x: r.x, y: r.y, w: r.w, h: r.h, rot: 0.0, z, parent: None, data }
                    }
                };
                let id = it.id.clone();
                let mut before = vec![(id.clone(), None)];
                // a new frame takes in whatever lies inside it
                if kind == Kind::Frame {
                    let inside: Vec<String> = v.m.inside(&r).into_iter().filter(|i| v.m.get(i).is_some_and(|x| x.kind != Kind::Frame && x.parent.is_none())).collect();
                    before.extend(v.states(&inside));
                    for i in inside {
                        if let Some(x) = v.m.get_mut(&i) {
                            x.parent = Some(id.clone());
                        }
                    }
                }
                v.m.set(&id, Some(it));
                v.sel = HashSet::from([id.clone()]);
                v.tool = Tool::Select;
                self.board_sync_sel();
                self.board_commit(before, cx);
                if kind == Kind::Frame {
                    self.board_edit_text(id, cx);
                }
            }
            Drag::Pen { pts } => {
                if pts.len() < 2 {
                    return cx.notify();
                }
                let x0 = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min);
                let y0 = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min);
                let x1 = pts.iter().map(|p| p.0).fold(f32::MIN, f32::max);
                let y1 = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max);
                let rel: Vec<[f32; 2]> = pts.iter().map(|p| [((p.0 - x0) * 10.0).round() / 10.0, ((p.1 - y0) * 10.0).round() / 10.0]).collect();
                let z = v.m.top_z() + 1.0;
                let it = Item { id: new_id(), kind: Kind::Pen, photo_id: None, x: x0, y: y0, w: (x1 - x0).max(1.0), h: (y1 - y0).max(1.0), rot: 0.0, z, parent: None, data: serde_json::json!({"pts": rel, "color": INK[1], "width": 3.0 / v.cam.zoom.max(0.25)}) };
                let id = it.id.clone();
                v.m.set(&id, Some(it));
                self.board_commit(vec![(id, None)], cx);
            }
        }
        cx.notify();
    }

    fn board_wheel(&mut self, p: (f32, f32), ev: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        v.cam_anim = None;
        let m = ev.modifiers;
        if m.control || m.platform {
            let f = match ev.delta {
                ScrollDelta::Lines(l) => 1.15f32.powf(l.y),
                ScrollDelta::Pixels(d) => (f32::from(d.y) * 0.008).exp(),
            };
            v.cam.zoom_at(f, p);
        } else {
            let (dx, dy) = match ev.delta {
                ScrollDelta::Lines(l) => (l.x * 60.0, l.y * 60.0),
                ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
            };
            let (dx, dy) = if m.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
            v.cam.x -= dx / v.cam.zoom;
            v.cam.y -= dy / v.cam.zoom;
        }
        cx.notify();
    }

    fn board_menu(&mut self, hit: Option<String>, w: (f32, f32), at: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_ref() else { return };
        let act = |label: &str, c: Cmd| MenuItem::Action { label: SharedString::from(label.to_string()), shortcut: None, action: Box::new(BoardCmd(c)), enabled: true, checked: false };
        let actk = |label: &str, key: &str, c: Cmd| MenuItem::Action { label: SharedString::from(label.to_string()), shortcut: Some(key.to_string().into()), action: Box::new(BoardCmd(c)), enabled: true, checked: false };
        let arrange = MenuItem::sub(
            "Arrange",
            vec![act("Grid", Cmd::Arrange(0)), act("Rows", Cmd::Arrange(1)), act("Pile", Cmd::Arrange(2)), MenuItem::Separator, act("Rows by Date", Cmd::Arrange(3)), act("Rows by Rating", Cmd::Arrange(4))],
        );
        let sort = MenuItem::sub("Sort into Frames", vec![act("By Rating", Cmd::SortIntoFrames(0)), act("By Day", Cmd::SortIntoFrames(1)), act("By Month", Cmd::SortIntoFrames(3)), act("By Camera", Cmd::SortIntoFrames(2)), act("By Lens", Cmd::SortIntoFrames(4)), act("By Burst", Cmd::SortIntoFrames(5)), act("By Colour", Cmd::SortIntoFrames(6))]);
        let order = |items: &mut Vec<MenuItem>| {
            items.push(MenuItem::sub(
                "Order",
                vec![actk("Bring to Front", "Ctrl+Shift+]", Cmd::ToFront), actk("Bring Forward", "Ctrl+]", Cmd::Forward), actk("Send Backward", "Ctrl+[", Cmd::Backward), actk("Send to Back", "Ctrl+Shift+[", Cmd::ToBack)],
            ))
        };
        let mut items = Vec::new();
        let kind = hit.as_ref().and_then(|id| v.m.get(id)).map(|i| i.kind);
        let n_sel = v.sel.len();
        match kind {
            Some(Kind::Photo) => {
                items.push(actk("Open", "Enter", Cmd::OpenPhoto));
                items.push(MenuItem::Separator);
                items.push(crate::commands::item(crate::AddToAlbum));
                items.push(actk("New Album from Selection…", "Ctrl+N", Cmd::NewAlbumFromSelection));
                if n_sel >= 2 {
                    items.push(crate::commands::item(crate::ComparePhotos));
                }
                items.push(MenuItem::Separator);
                if n_sel >= 2 {
                    items.push(arrange);
                    items.push(MenuItem::sub("Align", align_items()));
                    items.push(actk("Group in Frame", "Ctrl+G", Cmd::GroupInFrame));
                    items.push(sort);
                }
                items.push(act("Reset Size", Cmd::ResetSize));
                if v.selected_items().iter().any(|i| i.crop().is_some()) {
                    items.push(act("Reset Crop", Cmd::ResetCrop));
                }
                order(&mut items);
                items.push(MenuItem::Separator);
                items.push(actk(if v.album.is_some() { "Take off the Board" } else { "Remove from Board" }, "Delete", Cmd::Delete));
                if v.album.is_some() {
                    items.push(crate::commands::item(crate::RemoveFromAlbum));
                }
            }
            Some(Kind::Frame) => {
                items.push(actk("Rename Frame", "Ctrl+Enter", Cmd::EditText));
                items.push(arrange);
                items.push(act("Make Album from Frame…", Cmd::FramesToAlbums));
                items.push(actk("Ungroup (Keep Contents)", "Ctrl+Shift+G", Cmd::Ungroup));
                items.push(self.board_export_menu());
                order(&mut items);
                items.push(MenuItem::Separator);
                items.push(actk("Delete Frame", "Delete", Cmd::Delete));
            }
            Some(k) => {
                if matches!(k, Kind::Text | Kind::Note) {
                    items.push(actk("Edit Text", "Ctrl+Enter", Cmd::EditText));
                }
                let pal: &[&str] = if k == Kind::Note { &NOTE_COLORS } else { &INK };
                let names = if k == Kind::Note { ["Yellow", "Orange", "Pink", "Green", "Blue", "Purple"] } else { ["Black", "Red", "Blue", "Green", "Orange", "White"] };
                items.push(MenuItem::sub("Colour", pal.iter().enumerate().map(|(i, _)| act(names[i], Cmd::Color(i as u8))).collect()));
                items.push(actk("Duplicate", "Ctrl+D", Cmd::Duplicate));
                if n_sel >= 2 {
                    items.push(MenuItem::sub("Align", align_items()));
                    items.push(actk("Group in Frame", "Ctrl+G", Cmd::GroupInFrame));
                }
                order(&mut items);
                items.push(MenuItem::Separator);
                items.push(actk("Delete", "Delete", Cmd::Delete));
            }
            None => {
                let unplaced = self.board_unplaced().len();
                if v.album.is_some() || v.tray_src.is_some() {
                    items.push(MenuItem::Action { label: format!("Place All Unplaced ({unplaced})").into(), shortcut: None, action: Box::new(BoardCmd(Cmd::PlaceAll)), enabled: unplaced > 0, checked: false });
                }
                items.push(sort);
                items.push(arrange);
                items.push(MenuItem::Separator);
                items.push(act("Add Note Here", Cmd::Tool(Tool::Note)));
                items.push(act("Add Frame", Cmd::Tool(Tool::Frame)));
                items.push(MenuItem::Separator);
                items.push(actk("Zoom to Fit", "Shift+1", Cmd::FitAll));
                items.push(actk("Actual Size", "Shift+0", Cmd::ActualSize));
                items.push(MenuItem::sub(
                    "Background",
                    ["Plain", "Dots", "Grid"].iter().enumerate().map(|(i, l)| MenuItem::Action { label: (*l).into(), shortcut: None, action: Box::new(BoardCmd(Cmd::Background(i as u8))), enabled: true, checked: v.bg == l.to_lowercase() }).collect(),
                ));
                items.push(MenuItem::Separator);
                if v.album.is_some() {
                    items.push(act("Set Album Order from Board", Cmd::SetAlbumOrder));
                    items.push(act("Remove Unplaced Photos from Album", Cmd::RemoveUnplacedFromAlbum));
                }
                items.push(act("Make Albums from Frames…", Cmd::FramesToAlbums));
                items.push(MenuItem::Separator);
                items.push(self.board_export_menu());
            }
        }
        let _ = w;
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// The board's part of the View menu / app menu.
    pub fn board_menu_items(&self) -> Vec<MenuItem> {
        let Some(v) = self.boards.open.as_ref() else { return Vec::new() };
        let chk = |label: &str, key: Option<&str>, c: Cmd, on: bool| MenuItem::Action { label: SharedString::from(label.to_string()), shortcut: key.map(|k| SharedString::from(k.to_string())), action: Box::new(BoardCmd(c)), enabled: true, checked: on };
        let mut out = vec![
            chk("Photo Tray", Some("Ctrl+Shift+T"), Cmd::ToggleTray, v.tray),
            chk("Minimap", Some("Ctrl+Shift+M"), Cmd::ToggleMinimap, v.minimap),
            chk("Outline", Some("Ctrl+Shift+O"), Cmd::ToggleOutline, v.outline),
            chk("Find on Board…", Some("Ctrl+F"), Cmd::Find, false),
            chk("Snap to Guides", None, Cmd::ToggleSnap, v.snap),
            chk("Zoom to Fit", Some("Shift+1"), Cmd::FitAll, false),
            chk("Zoom to Selection", Some("Shift+2"), Cmd::FitSelection, false),
            MenuItem::Separator,
            self.board_export_menu(),
        ];
        if let Some(a) = v.album {
            let manual = self.album(a).and_then(|x| x.order_mode.as_deref()) == Some("manual");
            out.push(MenuItem::Separator);
            out.push(chk("Set Album Order from Board", None, Cmd::SetAlbumOrder, false));
            if manual {
                out.push(chk("Album in Date Order Again", None, Cmd::UseDateOrder, false));
            }
        }
        out
    }

    // ------------------------------------------------------------------ drawing

    pub fn board_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = window.scale_factor();
        let vs = window.viewport_size();
        let side = if self.sidebar_shown() { SIDEBAR_W + INSET } else { 0. };
        let area = (f32::from(vs.width) - INSET * 2. - side, f32::from(vs.height));
        let active = window.is_window_active();
        let show_ratings = self.show_ratings;
        let accent = if active { pal().accent } else { pal().sel_inactive };
        let dark = matches!(lumen_ui::theme::mode(), lumen_ui::theme::Mode::Dark);
        let Some(v) = self.boards.open.as_mut() else { return div().into_any_element() };
        v.size = area;
        if let Some((from, to, t0)) = v.cam_anim {
            let t = ease(t0.elapsed().as_secs_f32() / 0.32);
            let lerp = |a: f32, b: f32| a + (b - a) * t;
            // zoom in log space so the motion feels even
            let z = (from.zoom.ln() + (to.zoom.ln() - from.zoom.ln()) * t).exp();
            v.cam = Camera { x: lerp(from.x, to.x), y: lerp(from.y, to.y), zoom: z };
            if t >= 1.0 {
                v.cam = to;
                v.cam_anim = None;
            } else {
                window.request_animation_frame();
            }
        }
        let cam = v.cam;
        let z = cam.zoom;
        let vis = cam.visible(area).inflate(40.0 / z);
        let mut paint: Vec<Paint> = Vec::new();
        let mut overlays: Vec<AnyElement> = Vec::new();

        // background
        if v.bg != "plain" {
            let mut step = 24.0;
            while step * z < 14.0 {
                step *= 4.0;
            }
            let col = if dark { 0xffffff22 } else { 0x0000001f };
            let (x0, y0) = ((vis.x / step).floor() * step, (vis.y / step).floor() * step);
            let mut gx = x0;
            let grid = v.bg == "grid";
            let mut n = 0;
            while gx < vis.right() && n < 20000 {
                if grid {
                    let s = cam.to_screen((gx, 0.0));
                    paint.push(Paint::Quad { r: R::new(s.0, 0.0, 1.0, area.1), color: col, radius: 0.0, border: None });
                } else {
                    let mut gy = y0;
                    while gy < vis.bottom() && n < 20000 {
                        let s = cam.to_screen((gx, gy));
                        paint.push(Paint::Quad { r: R::new(s.0 - 1.0, s.1 - 1.0, 2.0, 2.0), color: col, radius: 1.0, border: None });
                        gy += step;
                        n += 1;
                    }
                }
                gx += step;
                n += 1;
            }
            if grid {
                let mut gy = y0;
                while gy < vis.bottom() {
                    let s = cam.to_screen((0.0, gy));
                    paint.push(Paint::Quad { r: R::new(0.0, s.1, area.0, 1.0), color: col, radius: 0.0, border: None });
                    gy += step;
                }
            }
        }

        let visible: Vec<usize> = v.m.items.iter().enumerate().filter(|(_, it)| it.rect().inflate(2.0).intersects(&vis) || it.kind == Kind::Arrow).map(|(i, _)| i).collect();
        let photos_on_screen = visible.iter().filter(|&&i| v.m.items[i].kind == Kind::Photo).count();
        let badges = photos_on_screen <= 300;
        let frame_bg = if dark { 0xffffff0c } else { 0x0000000a };
        let frame_line = if dark { 0xffffff26 } else { 0x00000024 };
        let placeholder = pal().placeholder;
        let mut waiting = false;
        for &i in &visible {
            let it = &v.m.items[i];
            let r = cam.rect_to_screen(it.rect());
            match it.kind {
                Kind::Frame => {
                    paint.push(Paint::Quad { r, color: frame_bg, radius: (10.0 * z).min(14.0), border: Some((1.0, frame_line)) });
                    // the title sits above the frame at a fixed size (like a label on a box)
                    let editing = v.edit.as_ref().is_some_and(|e| e.0 == it.id);
                    if !editing && r.w > 30.0 {
                        let n = v.m.children(&it.id).len();
                        let title = if it.text().is_empty() { "Frame".to_string() } else { it.text().to_string() };
                        overlays.push(
                            div()
                                .absolute()
                                .left(px(r.x))
                                .top(px(r.y - 22.0))
                                .max_w(px(r.w.max(60.0)))
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(if v.sel.contains(&it.id) { accent } else { pal().text_dim }))
                                .child(div().truncate().child(title))
                                .when(n > 0 && r.w > 120.0, |d| d.child(div().font_weight(gpui::FontWeight::NORMAL).child(format!("{n}"))))
                                .into_any_element(),
                        );
                    }
                }
                Kind::Photo => {
                    let lib = it.photo_id.as_deref().and_then(|p| self.lib.get(p));
                    paint.push(Paint::Quad { r: R::new(r.x, r.y + 1.5, r.w, r.h), color: 0x0000002a, radius: (4.0 * z).min(5.0), border: None });
                    let radius = (3.0 * z).clamp(0.0, 4.0);
                    match lib {
                        Some(li) if li.deleted_at.is_none() => {
                            let need = (r.w.max(r.h) * scale) as u32;
                            match self.thumbs.get(li, need.max(32)) {
                                Some(img) => {
                                    let ia = li.aspect();
                                    let img_r = match it.crop() {
                                        Some([x0, y0, x1, y1]) => {
                                            let (fw, fh) = (r.w / (x1 - x0), r.h / (y1 - y0));
                                            R::new(r.x - x0 * fw, r.y - y0 * fh, fw, fh)
                                        }
                                        None => {
                                            // cover: fill the item, centre crop
                                            let ra = r.w / r.h.max(0.01);
                                            if ia > ra { let w = r.h * ia; R::new(r.x - (w - r.w) / 2.0, r.y, w, r.h) } else { let h = r.w / ia; R::new(r.x, r.y - (h - r.h) / 2.0, r.w, h) }
                                        }
                                    };
                                    paint.push(Paint::Image { r, img_r, img, radius });
                                }
                                None => {
                                    waiting = true;
                                    paint.push(Paint::Quad { r, color: placeholder, radius, border: None });
                                }
                            }
                            if li.rating < 0 {
                                paint.push(Paint::Quad { r, color: if dark { 0x000000a8 } else { 0xffffffb0 }, radius, border: None });
                            }
                            if badges && r.w >= 70.0 {
                                let stars = (li.rating > 0 && (show_ratings || r.w >= 110.0)).then(|| "★".repeat(li.rating as usize));
                                if stars.is_some() || li.favorite || li.is_video() || li.rating < 0 {
                                    overlays.push(
                                        div()
                                            .absolute()
                                            .left(px(r.x + 5.0))
                                            .top(px(r.bottom() - 22.0))
                                            .w(px(r.w - 10.0))
                                            .h(px(18.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .when(li.favorite, |d| d.child(symbol("emblem-favorite", 12., 0xffffff)))
                                            .when(li.rating < 0, |d| d.child(div().px(px(5.)).rounded_full().bg(rgba(0xff375fcc)).text_size(px(10.)).text_color(rgb(0xffffff)).child("Rejected")))
                                            .child(div().flex_1())
                                            .children(stars.map(|s| div().px(px(5.)).rounded_full().bg(rgba(0x00000066)).text_size(px(10.)).text_color(rgb(0xffffff)).child(s)))
                                            .when(li.is_video(), |d| d.child(div().text_size(px(10.)).text_color(rgb(0xffffff)).child(li.duration.map(crate::library::duration_label).unwrap_or_default())))
                                            .into_any_element(),
                                    );
                                }
                            }
                        }
                        _ => {
                            paint.push(Paint::Quad { r, color: placeholder, radius, border: Some((1.0, frame_line)) });
                            if r.w > 60.0 {
                                overlays.push(
                                    div()
                                        .absolute()
                                        .left(px(r.x))
                                        .top(px(r.y))
                                        .w(px(r.w))
                                        .h(px(r.h))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(4.))
                                        .text_size(px(11.))
                                        .text_color(rgb(pal().text_dim))
                                        .child(symbol("image-missing", 18., pal().text_dim))
                                        .child(if lib.is_some() { "In Recently Deleted" } else { "Not in the library" })
                                        .into_any_element(),
                                );
                            }
                        }
                    }
                }
                Kind::Note => {
                    let c = it.color().unwrap_or(0xffd60a);
                    paint.push(Paint::Quad { r: R::new(r.x + 1.0, r.y + 3.0, r.w, r.h), color: 0x00000030, radius: 2.0, border: None });
                    paint.push(Paint::Quad { r, color: (c << 8) | 0xff, radius: (2.0 * z).min(4.0), border: None });
                    let fs = 18.0 * z;
                    let editing = v.edit.as_ref().is_some_and(|e| e.0 == it.id);
                    if fs >= 4.0 && !editing {
                        overlays.push(
                            div()
                                .absolute()
                                .left(px(r.x + 12.0 * z))
                                .top(px(r.y + 10.0 * z))
                                .w(px((r.w - 24.0 * z).max(1.0)))
                                .h(px((r.h - 20.0 * z).max(1.0)))
                                .overflow_hidden()
                                .text_size(px(fs))
                                .line_height(px(fs * 1.25))
                                .text_color(rgb(0x1d1d1f))
                                .child(it.text().to_string())
                                .into_any_element(),
                        );
                    }
                }
                Kind::Text => {
                    let fs = it.data["size"].as_f64().unwrap_or(28.0) as f32 * z;
                    let editing = v.edit.as_ref().is_some_and(|e| e.0 == it.id);
                    if fs >= 3.0 && !editing {
                        let c = it.color().unwrap_or(pal().text >> 8);
                        overlays.push(
                            div()
                                .absolute()
                                .left(px(r.x))
                                .top(px(r.y))
                                .min_w(px(r.w))
                                .text_size(px(fs))
                                .line_height(px(fs * 1.3))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(c))
                                .whitespace_nowrap()
                                .child(it.text().to_string())
                                .into_any_element(),
                        );
                    }
                }
                Kind::Shape => {
                    let c = it.color().unwrap_or(0x0a84ff);
                    let fill = (c << 8) | 0x2a;
                    if it.data["shape"].as_str() == Some("ellipse") {
                        let pts = ellipse_pts(r);
                        paint.push(Paint::Fill { pts: pts.clone(), color: fill });
                        paint.push(Paint::Line { pts, width: (2.0 * z).max(1.0), color: (c << 8) | 0xff });
                    } else {
                        paint.push(Paint::Quad { r, color: fill, radius: (6.0 * z).min(10.0), border: Some(((2.0 * z).max(1.0), (c << 8) | 0xff)) });
                    }
                }
                Kind::Arrow => {
                    if let Some((a, b)) = it.arrow_pts() {
                        let (a, b) = (cam.to_screen(a), cam.to_screen(b));
                        let c = (it.color().unwrap_or(0x1d1d1f) << 8) | 0xff;
                        let c = if dark && c == 0x1d1d1fff { 0xf5f5f7ff } else { c };
                        let wd = (2.5 * z).max(1.0);
                        paint.push(Paint::Line { pts: vec![a, b], width: wd, color: c });
                        paint.push(Paint::Fill { pts: arrow_head(a, b, (12.0 * z).max(6.0)), color: c });
                    }
                }
                Kind::Pen => {
                    let pts: Vec<(f32, f32)> = it.pen_pts().into_iter().map(|p| cam.to_screen(p)).collect();
                    let c = (it.color().unwrap_or(0xff375f) << 8) | 0xff;
                    let wd = it.data["width"].as_f64().unwrap_or(3.0) as f32 * z;
                    paint.push(Paint::Line { pts, width: wd.max(1.0), color: c });
                }
            }
        }
        // search hits
        for id in &v.hits {
            if let Some(it) = v.m.get(id) {
                let r = cam.rect_to_screen(it.rect()).inflate(4.0);
                paint.push(Paint::Quad { r, color: 0xffd60a1c, radius: 6.0, border: Some((2.5, 0xffd60aff)) });
            }
        }
        // selection
        for id in &v.sel {
            if let Some(it) = v.m.get(id) {
                let r = cam.rect_to_screen(it.rect()).inflate(1.5);
                paint.push(Paint::Quad { r, color: 0x00000000, radius: 4.0, border: Some((2.0, (accent << 8) | 0xff)) });
            }
        }
        if let Some(b) = v.sel_bounds().filter(|_| v.drag.is_none() || matches!(v.drag, Some(Drag::Resize { .. }))) {
            let r = cam.rect_to_screen(b);
            if v.sel.len() > 1 {
                paint.push(Paint::Quad { r: r.inflate(4.0), color: 0x00000000, radius: 2.0, border: Some((1.0, (accent << 8) | 0x99)) });
            }
            if v.handle_at((r.x, r.y)).is_some() || !v.sel.is_empty() {
                for c in [(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (r.x, r.bottom())] {
                    paint.push(Paint::Quad { r: R::new(c.0 - 5.0, c.1 - 5.0, 10.0, 10.0), color: 0xffffffff, radius: 2.0, border: Some((1.5, (accent << 8) | 0xff)) });
                }
            }
        }
        for g in &v.guides {
            let r = if g.vertical {
                let a = cam.to_screen((g.v, g.a));
                R::new(a.0 - 0.5, a.1, 1.0, (g.b - g.a) * z)
            } else {
                let a = cam.to_screen((g.a, g.v));
                R::new(a.0, a.1 - 0.5, (g.b - g.a) * z, 1.0)
            };
            paint.push(Paint::Quad { r, color: GUIDE, radius: 0.0, border: None });
        }
        match &v.drag {
            Some(Drag::Band { start, cur, .. }) => {
                let r = cam.rect_to_screen(R::span(*start, *cur));
                paint.push(Paint::Quad { r, color: (accent << 8) | 0x22, radius: 2.0, border: Some((1.0, (accent << 8) | 0xcc)) });
            }
            Some(Drag::Create { kind, start, cur }) => {
                if *kind == Kind::Arrow {
                    let (a, b) = (cam.to_screen(*start), cam.to_screen(*cur));
                    paint.push(Paint::Line { pts: vec![a, b], width: 2.0, color: (accent << 8) | 0xff });
                } else {
                    let r = cam.rect_to_screen(R::span(*start, *cur));
                    paint.push(Paint::Quad { r, color: if *kind == Kind::Frame { frame_bg } else { (accent << 8) | 0x22 }, radius: 6.0, border: Some((1.5, (accent << 8) | 0xff)) });
                }
            }
            Some(Drag::Pen { pts }) => {
                paint.push(Paint::Line { pts: pts.iter().map(|p| cam.to_screen(*p)).collect(), width: (3.0f32).max(1.0), color: 0xff375fff });
            }
            _ => {}
        }
        if waiting {
            // thumbnails arrive through the app's message loop (which redraws)
        }

        // the text field over the item being typed in
        let editor = v.edit.as_ref().and_then(|(id, _, input, _)| {
            let it = v.m.get(id)?;
            let r = cam.rect_to_screen(it.rect());
            let (x, y, w, fs) = match it.kind {
                Kind::Frame => (r.x, r.y - 24.0, r.w.max(160.0), 13.0),
                Kind::Note => (r.x + 10.0 * z, r.y + 10.0 * z, (r.w - 20.0 * z).max(80.0), (18.0 * z).max(11.0)),
                _ => (r.x, r.y, r.w.max(160.0), (it.data["size"].as_f64().unwrap_or(28.0) as f32 * z).max(11.0)),
            };
            Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .px(px(4.))
                    .rounded(px(4.))
                    .bg(rgba(pal().field_bg))
                    .border_1()
                    .border_color(rgb(accent))
                    .text_size(px(fs))
                    .text_color(rgb(if it.kind == Kind::Note { 0x1d1d1f } else { pal().text }))
                    .when(it.kind == Kind::Note, |d| d.bg(rgb(it.color().unwrap_or(0xffd60a))))
                    .child(input.clone())
                    .into_any_element(),
            )
        });

        let tool = v.tool;
        let space = v.space;
        let dragging_pan = matches!(v.drag, Some(Drag::Pan { .. }));
        let origin = v.origin.clone();
        let entity = cx.entity();
        let canvas_el = canvas(
            move |b: Bounds<Pixels>, window: &mut Window, _| {
                origin.set((f32::from(b.origin.x), f32::from(b.origin.y)));
                window.insert_hitbox(b, HitboxBehavior::Normal)
            },
            move |b: Bounds<Pixels>, hitbox, window: &mut Window, _| {
                let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                let bb = |r: &R| Bounds::new(point(px(ox + r.x), px(oy + r.y)), size(px(r.w.max(0.0)), px(r.h.max(0.0))));
                window.with_content_mask(Some(gpui::ContentMask { bounds: b }), |window| {
                    for p in &paint {
                        match p {
                            Paint::Quad { r, color, radius, border } => {
                                let (bw, bc) = border.unwrap_or((0.0, 0));
                                window.paint_quad(gpui::quad(bb(r), Corners::all(px(*radius)), rgba(*color), px(bw), rgba(bc), gpui::BorderStyle::Solid));
                            }
                            Paint::Image { r, img_r, img, radius } => {
                                let _ = window.paint_image(bb(r), bb(img_r), Corners::all(px(*radius)), img.clone(), 0, false);
                            }
                            Paint::Line { pts, width, color } => {
                                if pts.len() < 2 {
                                    continue;
                                }
                                let mut pb = gpui::PathBuilder::stroke(px(*width));
                                pb.move_to(point(px(ox + pts[0].0), px(oy + pts[0].1)));
                                for q in &pts[1..] {
                                    pb.line_to(point(px(ox + q.0), px(oy + q.1)));
                                }
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, rgba(*color));
                                }
                            }
                            Paint::Fill { pts, color } => {
                                if pts.len() < 3 {
                                    continue;
                                }
                                let mut pb = gpui::PathBuilder::fill();
                                pb.move_to(point(px(ox + pts[0].0), px(oy + pts[0].1)));
                                for q in &pts[1..] {
                                    pb.line_to(point(px(ox + q.0), px(oy + q.1)));
                                }
                                pb.close();
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, rgba(*color));
                                }
                            }
                        }
                    }
                });
                let cursor = match tool {
                    _ if dragging_pan => CursorStyle::ClosedHand,
                    _ if space => CursorStyle::OpenHand,
                    Tool::Hand => CursorStyle::OpenHand,
                    Tool::Text => CursorStyle::IBeam,
                    Tool::Select => CursorStyle::Arrow,
                    _ => CursorStyle::Crosshair,
                };
                window.set_cursor_style(cursor, &hitbox);
                let local = move |pos: gpui::Point<Pixels>| (f32::from(pos.x) - ox, f32::from(pos.y) - oy);
                let e = entity.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hb.is_hovered(window) {
                        return;
                    }
                    let p = local(ev.position);
                    if p.1 < TOOLBAR_H {
                        return; // the toolbar floats over the canvas
                    }
                    cx.stop_propagation();
                    e.update(cx, |t, cx| t.board_down(p, ev, window, cx));
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let p = local(ev.position);
                    let pressed = ev.pressed_button.is_some();
                    e.update(cx, |t, cx| {
                        if t.boards.open.as_ref().is_some_and(|v| v.drag.is_some() && !matches!(v.drag, Some(Drag::Mini))) {
                            t.board_move(p, pressed, ev.modifiers.shift, cx);
                        } else if let Some(v) = t.boards.open.as_mut() {
                            v.hover = Some(p);
                        }
                    });
                });
                let e = entity.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    e.update(cx, |t, cx| {
                        if t.boards.open.as_ref().is_some_and(|v| v.drag.is_some()) {
                            t.board_up(cx);
                        }
                    });
                });
                let e = entity.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hb.is_hovered(window) {
                        return;
                    }
                    cx.stop_propagation();
                    let p = local(ev.position);
                    e.update(cx, |t, cx| t.board_wheel(p, ev, cx));
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let loaded = v.loaded;
        let empty = loaded && v.m.len() == 0;
        let album = v.album;
        let origin = v.origin.clone();
        let tray = if v.tray { Some(self.board_tray(window, cx)) } else { None };
        let pill = self.board_pill(cx);
        let mini = self.board_minimap(cx);
        let outline = self.board_outline(cx);
        let hint = empty.then(|| {
            let text = if album.is_some() {
                "Drag photos up from the tray, or right-click › Sort into Frames to start from groups."
            } else {
                "An empty board. Choose an album in the tray (Ctrl+Shift+T) and drag photos in; add notes, text and frames from the tools below."
            };
            div()
                .absolute()
                .top(px(TOOLBAR_H + 60.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().max_w(px(420.)).text_center().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(text))
        });
        div()
            .id("board")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(rgb(pal().window_bg))
            .child(canvas_el)
            .children(overlays)
            .children(editor)
            .children(hint)
            .children((!loaded).then(|| div().absolute().top(px(TOOLBAR_H + 80.0)).left_0().right_0().flex().justify_center().child(lumen_ui::controls::spinner(18., pal().text_dim, window))))
            .children(mini)
            .children(outline)
            .child(pill)
            .children(tray)
            .on_drop(cx.listener(move |this, d: &TrayDragged, window, cx| {
                let m = window.mouse_position();
                let o = origin.get();
                let p = (f32::from(m.x) - o.0, f32::from(m.y) - o.1);
                let Some(v) = this.boards.open.as_ref() else { return };
                let w = v.cam.to_world(p);
                let ids = d.ids.clone();
                this.board_place(ids, (w.0 - PHOTO_EDGE / 2.0, w.1 - PHOTO_EDGE / 3.0), true, cx);
            }))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "space" && !ev.is_held {
                    if let Some(v) = this.boards.open.as_mut() {
                        v.space = true;
                    }
                    cx.notify();
                }
            }))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| {
                if ev.keystroke.key == "space" {
                    if let Some(v) = this.boards.open.as_mut() {
                        v.space = false;
                    }
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// The floating tool pill (bottom centre).
    fn board_pill(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let v = self.boards.open.as_ref().unwrap();
        let bottom = if v.tray { TRAY_H + 14.0 } else { 18.0 };
        let cur = v.tool;
        let zoom = (v.cam.zoom * 100.0).round() as i32;
        let mut row = div().flex().items_center().gap(px(2.)).px(px(6.)).h(px(40.)).rounded_full().bg(rgba(pal().menu_glass)).border_1().border_color(rgba(pal().hairline)).shadow_md();
        for t in Tool::ALL {
            let on = t == cur;
            row = row.child(
                div()
                    .id(SharedString::from(format!("tool-{t:?}")))
                    .size(px(30.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgb(pal().accent)))
                    .when(!on, |d| d.hover(|s| s.bg(rgba(pal().hover))))
                    .child(symbol(t.symbol(), 15., if on { 0xffffff } else { pal().text }))
                    .tooltip(lumen_ui::controls::tip(t.label()))
                    .on_click(cx.listener(move |this, _, w, cx| this.board_cmd(Cmd::Tool(t), w, cx))),
            );
        }
        row = row.child(div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(rgba(pal().hairline))).child(
            div()
                .id("board-zoom")
                .px(px(8.))
                .h(px(28.))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(pal().hover)))
                .text_size(px(12.))
                .text_color(rgb(pal().text))
                .child(format!("{zoom}%"))
                .tooltip(lumen_ui::controls::tip("Zoom to Fit (Shift+1) · Ctrl+scroll zooms · Shift+0 = 100%"))
                .on_click(cx.listener(|this, _, w, cx| this.board_cmd(Cmd::FitAll, w, cx))),
        );
        let tray_on = v.tray;
        row = row.child(
            div()
                .id("board-tray")
                .size(px(30.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(tray_on, |d| d.bg(rgba(pal().selected)))
                .hover(|s| s.bg(rgba(pal().hover)))
                .child(symbol("board-tray", 15., pal().text))
                .tooltip(lumen_ui::controls::tip("Photo Tray (Ctrl+Shift+T)"))
                .on_click(cx.listener(|this, _, w, cx| this.board_cmd(Cmd::ToggleTray, w, cx))),
        );
        div().absolute().left_0().right_0().bottom(px(bottom)).flex().justify_center().child(div().occlude().child(row)).into_any_element()
    }

    /// The tray of photos not on the board yet.
    fn board_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = window.scale_factor();
        let ids = self.board_unplaced();
        let v = self.boards.open.as_ref().unwrap();
        let src = v.tray_src.or(v.album);
        let album_board = v.album.is_some();
        let tray_sel = v.tray_sel.clone();
        let src_name = src.and_then(|a| self.album(a).map(|x| x.name.clone()));
        let loading = src.is_some_and(|a| !self.org.members.contains_key(&a));
        let n = ids.len();
        let mut strip = div().id("tray-strip").flex().items_center().gap(px(8.)).px(px(14.)).h_full().overflow_x_scroll();
        for (i, id) in ids.iter().enumerate().take(600) {
            let Some(it) = self.lib.get(id).cloned() else { continue };
            let a = it.aspect().clamp(0.5, 2.0);
            let (w, h) = (72.0 * a, 72.0);
            let img = self.thumbs.get(&it, (w.max(h) * scale) as u32);
            let on = tray_sel.contains(id);
            let id2 = id.clone();
            let drag_ids = if on { ids.iter().filter(|x| tray_sel.contains(*x)).cloned().collect() } else { vec![id.clone()] };
            strip = strip.child(
                div()
                    .id(("tray", i))
                    .flex_none()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(rgba(pal().placeholder))
                    .when(on, |d| d.border_2().border_color(rgb(pal().accent)))
                    .when(it.rating < 0, |d| d.opacity(0.45))
                    .children(img.map(|t| gpui::img(t).size_full().object_fit(gpui::ObjectFit::Cover)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        let Some(v) = this.boards.open.as_mut() else { return };
                        if ev.modifiers().shift || ev.modifiers().control {
                            if !v.tray_sel.remove(&id2) {
                                v.tray_sel.insert(id2.clone());
                            }
                        } else if ev.click_count() >= 2 {
                            let at = free_spot(&v.m);
                            let ids = vec![id2.clone()];
                            return this.board_place(ids, at, true, cx);
                        } else {
                            v.tray_sel = HashSet::from([id2.clone()]);
                        }
                        cx.notify();
                    }))
                    .on_drag(TrayDragged { ids: drag_ids }, |d, _, _, cx| cx.new(|_| organize::DragPreview::new(if d.ids.len() == 1 { "1 photo".into() } else { format!("{} photos", d.ids.len()) }))),
            );
        }
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .h(px(28.))
            .text_size(px(12.))
            .text_color(rgb(pal().text_dim))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(pal().text)).child(if album_board { "Not on the board".to_string() } else { "Add photos".to_string() }))
            .child(if loading { "Loading…".to_string() } else if src.is_none() { String::new() } else { format!("{n} photos") })
            .when(!album_board, |d| {
                d.child(
                    div()
                        .id("tray-src")
                        .px(px(8.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgba(pal().capsule))
                        .child(src_name.clone().unwrap_or_else(|| "Choose an album".into()))
                        .child(symbol("go-down", 10., pal().text_dim))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            let items: Vec<MenuItem> = this.org.albums.iter().map(|a| MenuItem::Action { label: a.name.clone().into(), shortcut: None, action: Box::new(BoardCmd(Cmd::TraySource(a.id))), enabled: true, checked: false }).collect();
                            lumen_ui::menu::open(w, ev.position, items, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .when(!tray_sel.is_empty(), |d| {
                d.child(
                    div()
                        .id("tray-place-sel")
                        .px(px(10.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgba(pal().capsule))
                        .text_color(rgb(pal().text))
                        .child(format!("Place {} Selected", tray_sel.len()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(v) = this.boards.open.as_ref() else { return };
                            let ids: Vec<String> = this.board_unplaced().into_iter().filter(|i| v.tray_sel.contains(i)).collect();
                            let at = free_spot(&v.m);
                            this.board_place(ids, at, true, cx);
                        })),
                )
            })
            .when(n > 0, |d| {
                d.child(
                    div()
                        .id("tray-place-all")
                        .px(px(10.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgb(pal().accent))
                        .text_color(rgb(0xffffff))
                        .child("Place All")
                        .on_click(cx.listener(|this, _, w, cx| this.board_cmd(Cmd::PlaceAll, w, cx))),
                )
            })
            .child(
                div()
                    .id("tray-close")
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(pal().hover)))
                    .child(symbol("window-close", 11., pal().text_dim))
                    .on_click(cx.listener(|this, _, w, cx| this.board_cmd(Cmd::ToggleTray, w, cx))),
            );
        let body: AnyElement = if n == 0 && !loading {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(rgb(pal().text_dim))
                .child(if src.is_none() { "Pick an album to take photos from." } else if album_board { "Every photo of the album is on the board." } else { "All of this album's photos are on the board." })
                .into_any_element()
        } else {
            div().flex_1().min_h_0().child(strip).into_any_element()
        };
        div()
            .id("board-tray")
            .occlude()
            .absolute()
            .left(px(10.))
            .right(px(10.))
            .bottom(px(8.))
            .h(px(TRAY_H - 16.0))
            .flex()
            .flex_col()
            .rounded(px(14.))
            .bg(rgba(pal().menu_solid))
            .border_1()
            .border_color(rgba(pal().hairline))
            .shadow_md()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// Where you are on a big board (bottom right); click or drag on it to go there.
    fn board_minimap(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.boards.open.as_ref()?;
        if !v.minimap || v.m.len() < 2 {
            return None;
        }
        let all = v.m.bounds(None)?;
        let view = v.cam.visible(v.size);
        let world = all.union(&view).inflate(40.0);
        let k = (MINI_W / world.w).min(MINI_H / world.h);
        let to_mini = move |r: R| R::new((r.x - world.x) * k, (r.y - world.y) * k, (r.w * k).max(1.5), (r.h * k).max(1.5));
        let rects: Vec<(R, u32)> = v
            .m
            .items
            .iter()
            .filter(|i| matches!(i.kind, Kind::Photo | Kind::Frame | Kind::Note))
            .take(4000)
            .map(|i| (to_mini(i.rect()), match i.kind { Kind::Frame => 0x8e8e9333, Kind::Note => 0xffd60aaa, _ => 0x8e8e93cc }))
            .collect();
        let vr = to_mini(view);
        let accent = pal().accent;
        let bottom = if v.tray { TRAY_H + 14.0 } else { 18.0 };
        let goto = move |this: &mut Photos, p: (f32, f32), cx: &mut Context<Photos>| {
            let Some(v) = this.boards.open.as_mut() else { return };
            let w = (world.x + p.0 / k, world.y + p.1 / k);
            let vis = v.cam.visible(v.size);
            v.cam_anim = None;
            v.cam.x = w.0 - vis.w / 2.0;
            v.cam.y = w.1 - vis.h / 2.0;
            cx.notify();
        };
        let goto2 = goto;
        Some(
            div()
                .id("board-mini")
                .occlude()
                .absolute()
                .right(px(14.))
                .bottom(px(bottom))
                .w(px(MINI_W + 12.0))
                .h(px(MINI_H + 12.0))
                .p(px(6.))
                .rounded(px(12.))
                .bg(rgba(pal().menu_solid))
                .border_1()
                .border_color(rgba(pal().hairline))
                .shadow_md()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b: Bounds<Pixels>, _, window: &mut Window, _| {
                            let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                            let bb = |r: &R| Bounds::new(point(px(ox + r.x), px(oy + r.y)), size(px(r.w), px(r.h)));
                            for (r, c) in &rects {
                                window.paint_quad(gpui::fill(bb(r), rgba(*c)));
                            }
                            window.paint_quad(gpui::quad(bb(&vr), Corners::all(px(2.)), rgba((accent << 8) | 0x22), px(1.5), rgba((accent << 8) | 0xff), gpui::BorderStyle::Solid));
                        },
                    )
                    .size_full(),
                )
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    // the map's own origin: the element sits bottom right of the board
                    let o = this.boards.open.as_ref().map(|v| (v.origin.get(), v.size, v.tray)).unwrap();
                    let bottom = if o.2 { TRAY_H + 14.0 } else { 18.0 };
                    let mx = o.0 .0 + o.1 .0 - 14.0 - (MINI_W + 12.0) + 6.0;
                    let my = o.0 .1 + o.1 .1 - bottom - (MINI_H + 12.0) + 6.0;
                    if let Some(v) = this.boards.open.as_mut() {
                        v.drag = Some(Drag::Mini);
                    }
                    goto(this, (f32::from(ev.position.x) - mx, f32::from(ev.position.y) - my), cx);
                }))
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    if !this.boards.open.as_ref().is_some_and(|v| matches!(v.drag, Some(Drag::Mini))) {
                        return;
                    }
                    if ev.pressed_button != Some(MouseButton::Left) {
                        if let Some(v) = this.boards.open.as_mut() {
                            v.drag = None;
                        }
                        return;
                    }
                    let o = this.boards.open.as_ref().map(|v| (v.origin.get(), v.size, v.tray)).unwrap();
                    let bottom = if o.2 { TRAY_H + 14.0 } else { 18.0 };
                    let mx = o.0 .0 + o.1 .0 - 14.0 - (MINI_W + 12.0) + 6.0;
                    let my = o.0 .1 + o.1 .1 - bottom - (MINI_H + 12.0) + 6.0;
                    goto2(this, (f32::from(ev.position.x) - mx, f32::from(ev.position.y) - my), cx);
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                    if let Some(v) = this.boards.open.as_mut() {
                        v.drag = None;
                    }
                }))
                .into_any_element(),
        )
    }
}

impl Photos {
    // ------------------------------------------------------------------ outline + find

    /// Ctrl+F on the board: the outline opens with its search field focused.
    fn board_find(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        v.outline = true;
        if v.find.is_none() {
            let input = cx.new(|cx| TextInput::new("", "Find on board", cx).search());
            let sub = cx.subscribe(&input, |this, e, ev: &InputEvent, cx| match ev {
                InputEvent::Changed => {
                    let q = e.read(cx).text().to_string();
                    this.board_search(&q, cx)
                }
                InputEvent::Submit => this.board_next_hit(cx),
                InputEvent::Cancel => this.board_close_find(cx),
            });
            v.find = Some((input, sub));
        }
        self.org.focus_next = v.find.as_ref().map(|(e, _)| e.read(cx).focus_handle(cx));
        cx.notify();
    }

    pub fn board_find_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.boards.open.as_ref().and_then(|v| v.find.as_ref()).is_some_and(|(e, _)| e.read(cx).focus_handle(cx).is_focused(window))
    }

    pub fn board_close_find(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.boards.open.as_mut() {
            v.find = None;
            v.hits.clear();
        }
        self.org.focus_next = Some(self.focus.clone());
        cx.notify();
    }

    /// What an item is called in the outline and matched against.
    fn board_label(&self, it: &Item) -> String {
        match it.kind {
            Kind::Photo => it.photo_id.as_deref().and_then(|p| self.lib.get(p)).map(|l| l.filename.clone()).unwrap_or_else(|| "Photo".into()),
            Kind::Frame => Some(it.text().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled Frame".into()),
            Kind::Note | Kind::Text => it.text().lines().next().unwrap_or("").to_string(),
            Kind::Shape => "Shape".into(),
            Kind::Arrow => "Arrow".into(),
            Kind::Pen => "Drawing".into(),
        }
    }

    fn board_search(&mut self, q: &str, cx: &mut Context<Self>) {
        let q = q.trim().to_lowercase();
        let Some(v) = self.boards.open.as_ref() else { return };
        let hits: Vec<String> = if q.is_empty() {
            Vec::new()
        } else {
            reading_order(&v.m)
                .into_iter()
                .filter(|id| {
                    let Some(it) = v.m.get(id) else { return false };
                    let mut hay = it.text().to_lowercase();
                    if let Some(l) = it.photo_id.as_deref().and_then(|p| self.lib.get(p)) {
                        hay.push(' ');
                        hay.push_str(&l.filename.to_lowercase());
                        if let Some(c) = &l.caption {
                            hay.push(' ');
                            hay.push_str(&c.to_lowercase());
                        }
                        for k in &l.keywords {
                            hay.push(' ');
                            hay.push_str(&k.to_lowercase());
                        }
                        if let Some(c) = &l.camera {
                            hay.push(' ');
                            hay.push_str(&c.to_lowercase());
                        }
                    }
                    q.split_whitespace().all(|w| hay.contains(w))
                })
                .collect()
        };
        let v = self.boards.open.as_mut().unwrap();
        if !hits.is_empty() {
            let set: HashSet<String> = hits.iter().cloned().collect();
            v.fit_max(v.m.bounds(Some(&set)), true, 1.0);
        }
        v.hits = hits;
        v.hit_at = usize::MAX;
        cx.notify();
    }

    /// Enter in the search: the next hit is selected and zoomed to.
    fn board_next_hit(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        if v.hits.is_empty() {
            return;
        }
        v.hit_at = if v.hit_at >= v.hits.len() - 1 { 0 } else { v.hit_at + 1 };
        let id = v.hits[v.hit_at].clone();
        self.board_reveal(&id, cx);
    }

    /// Selects an item and flies to it (outline rows, search hits).
    fn board_reveal(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(v) = self.boards.open.as_mut() else { return };
        let Some(r) = v.m.get(id).map(|i| i.rect()) else { return };
        v.sel = HashSet::from([id.to_string()]);
        v.fit_max(Some(r.inflate(r.w.max(r.h) * 0.15)), true, 1.0);
        self.board_sync_sel();
        cx.notify();
    }

    /// The outline: frames with their counts (and loose items), or the search hits.
    fn board_outline(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.boards.open.as_ref()?;
        if !v.outline {
            return None;
        }
        let rows: Vec<(String, &'static str, String, Option<usize>, bool)> = if v.find.as_ref().is_some_and(|(e, _)| !e.read(cx).text().trim().is_empty()) {
            v.hits
                .iter()
                .take(300)
                .enumerate()
                .filter_map(|(n, id)| {
                    let it = v.m.get(id)?;
                    Some((id.clone(), kind_symbol(it.kind), self.board_label(it), None, n == v.hit_at))
                })
                .collect()
        } else {
            let order = reading_order(&v.m);
            let mut out: Vec<(String, &'static str, String, Option<usize>, bool)> = order
                .iter()
                .filter_map(|id| v.m.get(id))
                .filter(|it| it.parent.is_none() && matches!(it.kind, Kind::Frame | Kind::Note | Kind::Text))
                .map(|it| {
                    let n = (it.kind == Kind::Frame).then(|| v.m.children(&it.id).iter().filter(|c| v.m.get(c).is_some_and(|c| c.kind == Kind::Photo)).count());
                    (it.id.clone(), kind_symbol(it.kind), self.board_label(it), n, v.sel.contains(&it.id))
                })
                .collect();
            let loose = v.m.items.iter().filter(|i| i.kind == Kind::Photo && i.parent.is_none()).count();
            if loose > 0 {
                out.push((String::new(), "board-select", "Loose photos".into(), Some(loose), false));
            }
            out
        };
        let searching = v.find.as_ref().is_some_and(|(e, _)| !e.read(cx).text().trim().is_empty());
        let input = v.find.as_ref().map(|(e, _)| e.clone());
        let top = TOOLBAR_H + 12.0;
        let mut list = div().id("board-outline-list").flex().flex_col().overflow_y_scroll().max_h(px((v.size.1 - top - 180.0).max(120.0)));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(pal().text_dim))
                    .child(if searching { "Nothing on the board matches." } else { "No frames yet. Select photos and press Ctrl+G to frame them." }),
            );
        }
        for (n, (id, sym, label, count, on)) in rows.into_iter().enumerate() {
            let target = id.clone();
            list = list.child(
                div()
                    .id(("outline-row", n))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .h(px(26.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgba(pal().selected)))
                    .hover(|s| s.bg(rgba(pal().hover)))
                    .child(symbol(sym, 13., pal().text_dim))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_size(px(12.5)).text_color(rgb(pal().text)).child(label))
                    .children(count.map(|c| div().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(c.to_string())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if target.is_empty() {
                            // loose photos: select them all and fit
                            if let Some(v) = this.boards.open.as_mut() {
                                v.sel = v.m.items.iter().filter(|i| i.kind == Kind::Photo && i.parent.is_none()).map(|i| i.id.clone()).collect();
                                let r = v.sel_bounds();
                                v.fit(r, true);
                            }
                            this.board_sync_sel();
                            cx.notify();
                        } else {
                            this.board_reveal(&target, cx)
                        }
                    })),
            );
        }
        let head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .h(px(30.))
            .mb(px(4.))
            .rounded(px(8.))
            .bg(rgba(pal().hover))
            .child(symbol("edit-find", 13., pal().text_dim))
            .child(match input {
                Some(i) => div().flex_1().child(i).into_any_element(),
                None => div()
                    .id("outline-find")
                    .flex_1()
                    .cursor_text()
                    .text_size(px(12.5))
                    .text_color(rgb(pal().text_dim))
                    .child("Find on board")
                    .on_click(cx.listener(|this, _, _, cx| this.board_find(cx)))
                    .into_any_element(),
            })
            .children(searching.then(|| div().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(format!("{}", self.boards.open.as_ref().map(|v| v.hits.len()).unwrap_or(0)))));
        Some(
            div()
                .id("board-outline")
                .occlude()
                .absolute()
                .top(px(top))
                .left(px(14.))
                .w(px(250.))
                .p(px(6.))
                .rounded(px(14.))
                .bg(rgba(pal().menu_solid))
                .border_1()
                .border_color(rgba(pal().hairline))
                .shadow_md()
                .flex()
                .flex_col()
                .child(head)
                .child(list)
                .into_any_element(),
        )
    }

    /// Export (Some: 0 PNG, 1 PDF, 2 JPEG, into Downloads) or Copy as Image (None): the
    /// selected frame, else the whole board. The server draws it (board_export.py).
    fn board_export(&mut self, fmt: Option<u8>, cx: &mut Context<Self>) {
        if self.boards.open.is_none() {
            return;
        }
        self.board_flush(cx);
        let v = self.boards.open.as_ref().unwrap();
        let frame = (v.sel.len() == 1).then(|| v.sel.iter().next().cloned()).flatten().filter(|id| v.m.get(id).is_some_and(|i| i.kind == Kind::Frame));
        let name = match &frame {
            Some(f) => v.m.get(f).map(|i| i.text().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Frame".into()),
            None => self.board_name(v.id),
        };
        let name: String = name.chars().filter(|c| !"/\\:*?\"<>|".contains(*c)).collect();
        let (id, ext) = (v.id, match fmt { Some(1) => "pdf", Some(2) => "jpg", _ => "png" });
        let what = if frame.is_some() { "frame" } else { "board" };
        self.show_toast(organize::Toast { text: format!("Drawing the {what}…"), undo: false, at: Instant::now(), reveal: None, sticky: true }, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    // pending edits first: the server draws what it has
                    std::thread::sleep(Duration::from_millis(400));
                    match fmt {
                        Some(_) => {
                            let dir = dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads"))).unwrap_or_else(std::env::temp_dir);
                            let _ = std::fs::create_dir_all(&dir);
                            let to = crate::share::unique(&dir, &format!("{name}.{ext}"));
                            api::export_board(id, ext, frame.as_deref(), 6000, "light", &to).map(|_| Some(to)).map_err(|e| e.to_string())
                        }
                        None => {
                            let to = std::env::temp_dir().join(format!("lumen-photos-board-{id}.png"));
                            api::export_board(id, "png", frame.as_deref(), 3000, "light", &to).map_err(|e| e.to_string())?;
                            let data = std::fs::read(&to).map_err(|e| e.to_string())?;
                            let _ = std::fs::remove_file(&to);
                            crate::share::wl_copy("image/png", &data).map(|_| None)
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(Some(path)) => {
                    let text = format!("Saved {} to Downloads", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    let dir = path.parent().map(|p| p.to_path_buf());
                    t.show_toast(organize::Toast { text, undo: false, at: Instant::now(), reveal: dir, sticky: false }, cx);
                }
                Ok(None) => t.toast(format!("Copied the {what} as an image"), false, cx),
                Err(e) => {
                    t.org.toast = None;
                    t.failed(format!("Couldn't export the {what}: {e}"), None, cx)
                }
            });
        })
        .detach();
    }

    /// "Export Board ›" (or "Export Frame ›" when one frame is selected).
    pub fn board_export_menu(&self) -> MenuItem {
        let frame = self.boards.open.as_ref().is_some_and(|v| v.sel.len() == 1 && v.sel.iter().next().and_then(|id| v.m.get(id)).is_some_and(|i| i.kind == Kind::Frame));
        let e = |label: &str, c: Cmd| MenuItem::new(label.to_string(), BoardCmd(c));
        MenuItem::sub(
            if frame { "Export Frame" } else { "Export Board" },
            vec![e("PNG Image", Cmd::Export(0)), e("JPEG Image", Cmd::Export(2)), e("PDF", Cmd::Export(1)), MenuItem::Separator, e("Copy as Image", Cmd::CopyImage)],
        )
    }

    /// Bursts among the board's photos (as the grid stacks them: same camera, a second
    /// apart, 3+): each burst its own group, in time order; the rest are "Singles".
    fn board_burst_keys(&self) -> HashMap<String, (String, String)> {
        let Some(v) = self.boards.open.as_ref() else { return HashMap::new() };
        let mut idx: Vec<usize> = v.m.photo_ids().iter().filter_map(|p| self.lib.index_of(p)).collect();
        idx.sort_by(|a, b| self.lib.items[*a].capture_dt.cmp(&self.lib.items[*b].capture_dt).then(self.lib.items[*a].filename.cmp(&self.lib.items[*b].filename)));
        let mut out = HashMap::new();
        for r in crate::stacks::bursts(&self.lib.items, &idx) {
            let first = &self.lib.items[idx[r.start]];
            let dt = first.capture_dt.clone().unwrap_or_default();
            let title = format!("Burst {}", dt.get(11..19).unwrap_or(""));
            for p in r {
                out.insert(self.lib.items[idx[p]].id.clone(), (format!("0{dt}"), title.clone()));
            }
        }
        out
    }

    /// Each photo's main colour, from its thumbnail: the hue that most saturated pixels share,
    /// or "Black & White / Muted" when little is saturated.
    fn board_colour_keys(&mut self) -> HashMap<String, (String, String)> {
        const NAMES: [&str; 9] = ["Red", "Orange", "Yellow", "Green", "Teal", "Blue", "Purple", "Pink", "Black & White / Muted"];
        let Some(v) = self.boards.open.as_ref() else { return HashMap::new() };
        let pids: Vec<String> = v.m.photo_ids().into_iter().collect();
        let mut out = HashMap::new();
        for pid in pids {
            let img = match self.thumbs.peek(&pid) {
                Some(i) => Some(i),
                None => match self.lib.get(&pid).cloned() {
                    Some(li) => self.thumbs.get(&li, 64),
                    None => None,
                },
            };
            let Some(bytes) = img.as_ref().and_then(|i| i.as_bytes(0)) else { continue };
            let mut votes = [0f32; 8];
            let (mut sat_sum, mut n) = (0f32, 0f32);
            // BGRA; every 7th pixel is plenty for a vote
            for px in bytes.chunks_exact(4).step_by(7) {
                let (b, g, r) = (px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
                let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
                let s = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
                n += 1.0;
                sat_sum += s;
                if s < 0.25 || mx < 0.15 {
                    continue;
                }
                let d = mx - mn;
                let h = if mx == r { ((g - b) / d).rem_euclid(6.0) } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 } * 60.0;
                let bin = match h {
                    h if h < 15.0 || h >= 340.0 => 0,
                    h if h < 40.0 => 1,
                    h if h < 70.0 => 2,
                    h if h < 160.0 => 3,
                    h if h < 195.0 => 4,
                    h if h < 255.0 => 5,
                    h if h < 290.0 => 6,
                    _ => 7,
                };
                votes[bin] += s * mx;
            }
            let bin = if n == 0.0 || sat_sum / n < 0.12 { 8 } else { votes.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap_or(8) };
            out.insert(pid, (format!("{bin}"), NAMES[bin].to_string()));
        }
        out
    }

    /// "Add to Board ›" for the photo menus: the free boards and a new one.
    pub fn add_to_board_menu(&self) -> MenuItem {
        let mut items: Vec<MenuItem> = self.boards.list.iter().filter(|b| b.album_id.is_none()).map(|b| MenuItem::new(b.name.clone(), AddToBoard(b.id))).collect();
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.push(MenuItem::new("New Board", AddToBoard(0)));
        MenuItem::sub("Add to Board", items)
    }

    pub fn on_add_to_board(&mut self, a: &AddToBoard, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        self.add_photos_to_board(a.0, ids, cx)
    }

    /// Lays photos out below what a free board holds (the open one directly, others through
    /// the server). Photos already on it are left where they are.
    pub fn add_photos_to_board(&mut self, board: i64, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        if board != 0 && self.boards.open.as_ref().is_some_and(|v| v.id == board) {
            let at = free_spot(&self.boards.open.as_ref().unwrap().m);
            return self.board_place(ids, at, true, cx);
        }
        let list: Vec<(String, f32)> = ids.iter().map(|id| (id.clone(), self.lib.get(id).map(|i| i.aspect()).unwrap_or(1.5))).collect();
        let taken: HashSet<String> = self.boards.list.iter().map(|b| b.name.to_lowercase()).collect();
        let name = std::iter::once("Untitled Board".to_string()).chain((2..).map(|n| format!("Untitled Board {n}"))).find(|n| !taken.contains(&n.to_lowercase())).unwrap();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let b = if board == 0 { api::create_board(&name)? } else { api::board(board)? };
                    let m = Model::new(b.items);
                    let on = m.photo_ids();
                    let list: Vec<(String, f32)> = list.into_iter().filter(|(p, _)| !on.contains(p)).collect();
                    let placed = arrange(&list, free_spot(&m), natural_width(list.len(), PHOTO_EDGE, 1.8), PHOTO_EDGE, Arrange::Grid);
                    let (mut z, ts) = (m.top_z(), now());
                    let ops: Vec<serde_json::Value> = placed
                        .into_iter()
                        .map(|(pid, r)| {
                            z += 1.0;
                            let mut it = photo_item(&pid, r.w / r.h.max(1.0), (r.x, r.y), z);
                            it.w = r.w;
                            it.h = r.h;
                            serde_json::json!({"op": "put", "ts": ts, "item": it.to_json()})
                        })
                        .collect();
                    if !ops.is_empty() {
                        api::board_ops(b.id, &ops)?;
                    }
                    Ok::<_, api::ApiError>((b.id, b.name, ops.len()))
                })
                .await;
            let _ = this.update(cx, |t, cx| match res {
                Ok((id, name, n)) => {
                    if board == 0 {
                        t.boards.list.insert(0, api::BoardInfo { id, name: name.clone(), album_id: None, photos: 0, cover_id: None });
                    }
                    let msg = match n {
                        0 => format!("Already on “{name}”"),
                        1 => format!("Added 1 photo to “{name}”"),
                        n => format!("Added {n} photos to “{name}”"),
                    };
                    t.toast(msg, false, cx);
                    t.load_boards(cx);
                }
                Err(e) => t.failed(format!("Couldn't add to the board: {e}"), None, cx),
            });
        })
        .detach();
    }

    /// Test scripts (dev.rs `board:NAME`).
    pub fn dev_board(&mut self, name: &str, cx: &mut Context<Self>) {
        use Cmd::*;
        let c = match name {
            "toggle" => return self.toggle_album_board(cx),
            "undo" => return self.undo(cx),
            "fit" => FitAll,
            "placeall" => PlaceAll,
            "order" => SetAlbumOrder,
            "frames2albums" => FramesToAlbums,
            "tray" => ToggleTray,
            "minimap" => ToggleMinimap,
            "selectall" => SelectAll,
            "delete" => Delete,
            "group" => GroupInFrame,
            "outline" => ToggleOutline,
            "find" => Find,
            n if n.starts_with("find:") => {
                self.board_find(cx);
                let q = n[5..].to_string();
                if let Some((e, _)) = self.boards.open.as_ref().and_then(|v| v.find.as_ref()) {
                    e.clone().update(cx, |i, cx| i.set_text(q.clone(), cx));
                }
                return self.board_search(&q, cx);
            }
            "next" => return self.board_next_hit(cx),
            "copy" => CopyImage,
            n if n.starts_with("export") => Export(n[6..].parse().unwrap_or(0)),
            n if n.starts_with("add") => return self.add_photos_to_board(n[3..].parse().unwrap_or(0), self.selected_ids(), cx),
            n if n.starts_with("sort") => SortIntoFrames(n[4..].parse().unwrap_or(0)),
            n if n.starts_with("arrange") => Arrange(n[7..].parse().unwrap_or(0)),
            n if n.starts_with("tool") => Tool(match &n[4..] {
                "note" => self::Tool::Note,
                "text" => self::Tool::Text,
                "frame" => self::Tool::Frame,
                "pen" => self::Tool::Pen,
                "arrow" => self::Tool::Arrow,
                "shape" => self::Tool::Shape,
                _ => self::Tool::Select,
            }),
            _ => return,
        };
        // commands that need no window go through here (the menus pass one)
        self.board_cmd_nowin(c, cx);
    }
}

fn kind_symbol(k: Kind) -> &'static str {
    match k {
        Kind::Photo => "board-tray",
        Kind::Frame => "board-frame",
        Kind::Note => "board-note",
        Kind::Text => "board-text",
        Kind::Shape => "board-shape",
        Kind::Arrow => "board-arrow",
        Kind::Pen => "board-pen",
    }
}

fn v_pending_empty(t: &Photos) -> bool {
    t.boards.open.as_ref().is_none_or(|v| v.pending.is_empty())
}

fn align_items() -> Vec<MenuItem> {
    let a = |label: &str, i: u8| MenuItem::Action { label: SharedString::from(label.to_string()), shortcut: None, action: Box::new(BoardCmd(Cmd::Align(i))), enabled: true, checked: false };
    vec![a("Left", 0), a("Centre", 1), a("Right", 2), MenuItem::Separator, a("Top", 3), a("Middle", 4), a("Bottom", 5), MenuItem::Separator, a("Spread Horizontally", 6), a("Spread Vertically", 7)]
}

/// Unused helper kept for the actions table: lets `Action` stay imported for the derive.
#[allow(dead_code)]
fn _is_action(a: &dyn Action) -> bool {
    a.name().starts_with("photos::")
}
