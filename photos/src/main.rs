//! Lumen Photos: the photo library on GPUI, with Photoshopper3000 as its engine.
//!
//! Plans: ../plans/photos.md (built phases), ../plans/photos-complete.md (parity + UI revision). The look and window frame come from lumen-ui.

mod activity;
mod albums;
mod board;
mod dev;
mod batch_film;
mod compare;
mod stock_compare;
mod perf;
mod picker;
mod frames;
mod goto;
mod select;
mod api;
mod card;
mod commands;
mod bring_in;
mod browse;
mod stacks;
mod crop;
mod dates;
mod editor;
mod layout;
mod places;
mod rail;
mod library;
mod looks;
mod organize;
mod settings;
mod share;
mod sidebar;
mod toolbar;
mod find;
mod search;
mod thumbs;
mod tools;
mod view;
mod viewer;

use gpui::{actions, prelude::*, App, Context, FocusHandle, ScrollHandle, Window};
use layout::{Arrange, Dir, Layout, Rect};
use library::{Item, Library, Scope, Source};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

actions!(
    photos,
    [
        SelectAll, InvertSelection, SelectEdited, SelectUnrated, SelectFavourites, SelectRejected, PageUp, PageDown, SelectPageUp, SelectPageDown, SelectToStart, SelectToEnd, GoStart, GoEnd, Deselect, Up, Down, Left, Right, SelectUp, SelectDown, SelectLeft, SelectRight, ZoomIn,
        ZoomOut, LevelYears, LevelMonths, LevelAll, ToggleArrange, Favorite, Hide, Reject, Rate0, Rate1, Rate2,
        Rate3, Rate4, Rate5, Trash, Restore, Open, Close, Quit, ToggleZoom, ToggleInfo, EditPhoto, NewAlbum,
        AddToAlbum, RemoveFromAlbum, RenameAlbum, DeleteAlbum, Undo, Redo, ShowInFiles, TrashForce, SheetConfirm,
        SheetCancel, RotateLeft, RotateRight, CopyAdjustments, PasteAdjustments, Cull, ToggleStrip, ToggleUnrated,
        ExportPhotos, CopyPhotos, SetWallpaper, OpenDefault, PublishAlbum, CopyGalleryLink, AirDropGalleryLink, OpenGallery, SyncGallery, GalleryOptions,
        GalleryQr, Unpublish, Search, Keywords, ToggleRatings, ToggleSidebar, ShowShortcuts, GoBack, GoForward,
        ArrangeSquare, ArrangeJustified, SourceAll, SourceCamera, SourcePictures, CompareEdit, SplitEdit, CropMode, LooksMode, ConvertLutsToFilm, UndoFilmConversion, AdjustDates, ToggleStacks, CycleFrame, ShowActivity, ComparePhotos, ShowSimilar, KeepOnlyInBurst,
        OpenSettings, ImportCard, DenoisePhotos, MakeSlideshow, PresetApply, PresetUpdate, PresetApplyLinked, PresetRename, PresetDelete, ToggleBoard, NewBoard, ShowAlbums, GoTo, AlbumsByName, AlbumsByRecent, AlbumsBySize
    ]
);

/// Tile size range for All Photos (px): past the ends zooming moves to Months / back.
pub const MIN_TILE: f32 = 44.;
pub const MAX_TILE: f32 = 520.;
/// Below this, sections are months instead of days (and the headers smaller).
pub const MONTH_SECTIONS_BELOW: f32 = 90.;
/// A day's header, and the pinned one under the toolbar.
pub const HEADER_H: f32 = 44.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Level {
    Years,
    Months,
    #[default]
    All,
}

#[derive(Debug, Clone)]
pub enum Status {
    Starting,
    /// First run: which folder holds the photos? With what went wrong last time.
    Welcome(std::path::PathBuf, Option<String>),
    Loading(usize),
    Ready,
    Offline(String),
}

/// A Years/Months card: one section of the view.
#[derive(Debug, Clone)]
pub struct Card {
    pub key: String,
    pub count: usize,
    /// The key photo (library index).
    pub item: usize,
    /// Position of the section's first photo in the All Photos view.
    pub first: usize,
}

impl Card {
    /// The library index of the section's first photo.
    pub fn item_first(&self, view: &[usize]) -> Option<usize> {
        view.get(self.first).copied()
    }
}

enum Msg {
    Thumb(thumbs::Done),
    Event(api::Event),
}

/// A failed action, run again from the notice's Retry button.
pub type Retry = std::rc::Rc<dyn Fn(&mut Photos, &mut Context<Photos>)>;

pub struct Photos {
    pub lib: Library,
    pub status: Status,
    pub scope: Scope,
    pub source: Source,
    pub level: Level,
    pub arrange: Arrange,
    pub tile: f32,
    /// Library indices shown (All Photos), and the cards of the Years/Months levels.
    pub view: Vec<usize>,
    pub cards: Vec<Card>,
    view_dirty: bool,
    pub layout: Layout,
    layout_key: Option<(i32, i32, i32, Arrange, Level, u64)>,
    view_gen: u64,
    pub scroll: ScrollHandle,
    /// The grid's viewport (window coords) at the last paint.
    pub viewport: std::rc::Rc<std::cell::Cell<Rect>>,
    pub sel: HashSet<String>,
    /// Keyboard cursor and range anchor (positions in `view`).
    pub cursor: Option<usize>,
    pub anchor: Option<usize>,
    pub thumbs: thumbs::Thumbs,
    pub focus: FocusHandle,
    /// Tile rects drawn last frame (viewport coords) and an animation from them.
    pub drawn: HashMap<String, Rect>,
    /// The scroll position of that frame.
    pub drawn_at: f32,
    pub anim_from: HashMap<String, Rect>,
    pub anim_t0: Option<Instant>,
    /// Scroll to keep a position put after the next layout: (pos, frac x, frac y, pointer y in viewport).
    pending_anchor: Option<(usize, f32, f32, f32)>,
    /// Where every place was left, and the photo to go to once it is laid out.
    places: places::Places,
    pending_place: Option<places::Anchor>,
    /// The photo Years/Months was opened from, and the scroll position it opened at.
    level_from: Option<(Option<places::Anchor>, f32)>,
    before_search: Option<places::BeforeSearch>,
    /// The time rail (when the view has one), the pointer on it, and a drag along it.
    pub rail: Option<rail::Rail>,
    pub rail_hover: Option<f32>,
    pub rail_drag: Option<f32>,
    /// When the level last changed (fade-in).
    pub level_t0: Instant,
    /// Memory cards that are in: (id, name, new photos once counted).
    pub sd_cards: Vec<(String, String, Option<u64>)>,
    /// The import page's pictures, and how it was left: files of a pair, tile width.
    pub card_pics: card::CardPics,
    pub import_as: (card::Format, f32),
    /// Folders being read: (files done, of how many).
    pub scanning: Option<(u64, u64)>,
    pub notice: Option<String>,
    /// What the Retry button next to that notice runs (only while it shows that text).
    pub notice_retry: Option<(String, Retry)>,
    /// Trash asked for photos that are in a published gallery: click again to confirm.
    pub confirm_trash: Option<Vec<String>>,
    pub win_size: (f32, f32),
    save_due: Option<Instant>,
    cache_dirty: bool,
    pub viewer: Option<viewer::Viewer>,
    /// The info pane was open last time (the next photo opens with it).
    pub viewer_info: bool,
    /// The filmstrip was showing last time.
    pub viewer_strip: bool,
    pub previews: viewer::Previews,
    /// Edit mode (in the viewer).
    pub editor: Option<editor::Editor>,
    /// Inspector groups folded away.
    pub edit_folded: HashSet<String>,
    pub looks: looks::Looks,
    pub activity: activity::Activity,
    /// A visible grid tile is waiting for its thumbnail (its badge spins).
    pub tiles_waiting: bool,
    pub org: organize::Organize,
    pub share: share::Share,
    pub find: find::Find,
    /// Section keys per position when the view has its own grouping (duplicates).
    pub group_keys: Option<Vec<String>>,
    /// Sort and filter of the grid (C1); `unfiltered` = the place before the filter.
    pub sort: browse::Sort,
    pub filter: browse::Filter,
    pub unfiltered: Vec<usize>,
    /// Burst stacks (C3) and whether to fold them.
    pub stacks: stacks::Stacks,
    pub stack_bursts: bool,
    pub show_ratings: bool,
    /// Print frame around photos (a viewing mode).
    pub frame: frames::Frame,
    pub frames: frames::Cache,
    dev_started: bool,
    /// A rubber band or paint selection in progress, and whether the last one moved (its
    /// trailing click must not clear the selection).
    pub sweep: Option<select::Sweep>,
    pub sweep_ended: bool,
    pub compare: Option<compare::Compare>,
    pub stock_cmp: Option<stock_compare::StockCompare>,
    /// The selection the viewer was opened from (restored when it closes).
    pub sel_before_viewer: Option<HashSet<String>>,
    /// Space went down in the grid at this time: held long, its release closes the viewer.
    pub space_peek: Option<std::time::Instant>,
    /// Space is down (last event): its auto-repeats must not toggle the viewer.
    pub space_down: Option<std::time::Instant>,
    pub keys_sub: Option<gpui::Subscription>,
    sidebar_on: bool,
    pub folded: Vec<String>,
    /// Sidebar rows folded open (Boards, Folders, …).
    pub opened: Vec<String>,
    pub counts: sidebar::Counts,
    pub folder_tree: sidebar::FolderTree,
    /// Folders unfolded in the sidebar (`folder_key`s).
    pub open_dirs: HashSet<u64>,
    /// Places visited (Alt+← / Alt+→).
    back: Vec<Scope>,
    forward: Vec<Scope>,
    tx: futures::channel::mpsc::UnboundedSender<Msg>,
    /// Boards (Freeform-style canvases): the sidebar's list and the open one.
    pub boards: board::view::Boards,
    /// The Albums page.
    pub albums: albums::Overview,
}

impl Photos {
    fn new(cx: &mut Context<Self>) -> Self {
        let saved = settings::load();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Msg>();
        let ttx = tx.clone();
        let thumbs = thumbs::Thumbs::new(192, move |d| ttx.unbounded_send(Msg::Thumb(d)).is_ok());
        let cached = Library::load_cache(api::base());
        let places = places::Places::load(api::base());
        let (scope, place) = (places.last(), places.get(places.last()));
        let mut p = Photos {
            status: if cached.is_some() { Status::Ready } else { Status::Starting },
            lib: cached.unwrap_or_default(),
            scope,
            source: saved.source,
            level: if saved.sort.by_date() { place.level } else { Level::All },
            arrange: saved.arrange,
            tile: saved.tile,
            view: Vec::new(),
            cards: Vec::new(),
            view_dirty: true,
            layout: Layout::default(),
            layout_key: None,
            view_gen: 0,
            scroll: ScrollHandle::new(),
            viewport: Default::default(),
            sel: HashSet::new(),
            cursor: None,
            anchor: None,
            thumbs,
            focus: cx.focus_handle(),
            drawn: HashMap::new(),
            drawn_at: 0.0,
            anim_from: HashMap::new(),
            anim_t0: None,
            pending_anchor: None,
            pending_place: place.at,
            places,
            level_from: None,
            before_search: None,
            rail: None,
            rail_hover: None,
            rail_drag: None,
            level_t0: Instant::now() - Duration::from_secs(1),
            sd_cards: Vec::new(),
            card_pics: Default::default(),
            import_as: (saved.import_format, saved.import_tile),
            scanning: None,
            notice: None,
            notice_retry: None,
            confirm_trash: None,
            win_size: saved.size,
            save_due: None,
            cache_dirty: false,
            viewer: None,
            viewer_info: false,
            viewer_strip: false,
            previews: Default::default(),
            editor: None,
            edit_folded: HashSet::new(),
            looks: Default::default(),
            activity: Default::default(),
            tiles_waiting: false,
            org: Default::default(),
            share: Default::default(),
            find: Default::default(),
            group_keys: None,
            sort: saved.sort,
            filter: place.filter,
            unfiltered: Vec::new(),
            stacks: stacks::Stacks::default(),
            stack_bursts: saved.stacks,
            show_ratings: saved.ratings,
            frame: saved.frame,
            frames: Default::default(),
            dev_started: false,
            sweep: None,
            sweep_ended: false,
            compare: None,
            stock_cmp: None,
            sel_before_viewer: None,
            space_peek: None,
            space_down: None,
            keys_sub: None,
            sidebar_on: saved.sidebar,
            folded: saved.folded.clone(),
            opened: saved.opened.clone(),
            counts: Default::default(),
            folder_tree: Default::default(),
            open_dirs: HashSet::new(),
            back: Vec::new(),
            forward: Vec::new(),
            tx,
            boards: Default::default(),
            albums: albums::Overview { sort: saved.albums_sort, card: saved.albums_card, ..Default::default() },
        };
        p.org.recent = saved.recent_albums.clone();
        p.org.used = saved.used_albums.clone();
        p.org.side = saved.used_albums.clone();
        // Messages from the workers and the event stream, applied on the UI thread.
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(Some(m)) = rx.try_recv().map(Some) {
                    batch.push(m);
                }
                if this.update(cx, |this, cx| this.handle(batch, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        p.connect(cx);
        p.housekeeping(cx);
        p
    }

    /// Starts the server if needed, brings the library up to date, then follows the events.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let have = !self.lib.items.is_empty();
        let (head, copy_of) = (self.lib.head, self.lib.id);
        let tx = self.tx.clone();
        cx.spawn(async move |this, cx| {
            let ex = cx.background_executor().clone();
            let up = ex.spawn(async { api::ensure_server() }).await;
            if up {
                let _ = this.update(cx, |t, cx| {
                    t.watch_activity(cx);
                    // developer switch for driving the app in tests (no mouse): opens a sheet
                    match std::env::var("P3K_DEV_SHEET").as_deref() {
                        Ok("film-convert") => t.start_film_convert(cx),
                        Ok("film-revert") => t.start_film_revert(cx),
                        _ => {}
                    }
                    if let Some(pos) = std::env::var("P3K_DEV_OPEN").ok().and_then(|v| v.parse::<usize>().ok()) {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                            let _ = this.update(cx, |t, cx| t.open_viewer(pos, cx));
                        })
                        .detach();
                    }
                });
            }
            if !up {
                let _ = this.update(cx, |t, cx| {
                    t.status = Status::Offline("Its engine didn't start. Quit and open Photoshopper3000 again; engine.log in ~/.local/state/photoshopper3000 says why.".into());
                    cx.notify();
                });
                return;
            }
            if let Some(folder) = ex.spawn(async { api::first_run() }).await {
                let _ = this.update(cx, |t, cx| {
                    t.status = Status::Welcome(folder, None);
                    cx.notify();
                });
                return;
            }
            // Catch up from the change log when the cached copy is close; else fetch all.
            let mut caught_up = false;
            let id = ex.spawn(async { api::library_id() }).await;
            let _ = this.update(cx, |t, cx| t.check_places(id, cx));
            if have && id == copy_of {
                if let Ok(rows) = ex.spawn(async move { api::changes_since(head) }).await {
                    if rows.len() < 20_000 {
                        let _ = this.update(cx, |t, cx| {
                            t.apply_changes(rows, cx);
                            t.status = Status::Ready;
                        });
                        caught_up = true;
                    }
                }
            }
            if !caught_up {
                let _ = this.update(cx, |t, cx| {
                    t.status = Status::Loading(0);
                    cx.notify();
                });
                let (ptx, mut prx) = futures::channel::mpsc::unbounded::<usize>();
                let fetch = ex.spawn(async move { api::fetch_all(move |n| drop(ptx.unbounded_send(n))) });
                let progress = {
                    let this = this.clone();
                    let mut cx2 = cx.clone();
                    async move {
                        use futures::StreamExt;
                        while let Some(n) = prx.next().await {
                            let _ = this.update(&mut cx2, |t, cx| {
                                t.status = Status::Loading(n);
                                cx.notify();
                            });
                        }
                    }
                };
                let (res, _) = futures::join!(fetch, progress);
                match res {
                    Ok((items, head)) => {
                        let _ = this.update(cx, |t, cx| {
                            t.lib = Library::new(items, head);
                            t.lib.id = id;
                            t.status = Status::Ready;
                            t.view_dirty = true;
                            t.cache_dirty = true;
                            cx.notify();
                        });
                    }
                    Err(e) => {
                        let _ = this.update(cx, |t, cx| {
                            t.status = Status::Offline(e.to_string());
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            let since = this.update(cx, |t, cx| {
                // opened on a folder that is gone since
                if let Scope::Folder(k) = t.scope {
                    if t.folder_path(k).is_none() {
                        t.set_scope(Scope::Library, cx);
                    }
                }
                t.load_albums(cx);
                t.load_boards(cx);
                t.load_galleries(cx);
                t.load_keywords(cx);
                t.load_cards(cx);
                t.lib.head
            })
            .unwrap_or(0);
            api::listen(since, move |ev| tx.unbounded_send(Msg::Event(ev)).is_ok());
        })
        .detach();
    }

    /// The welcome screen's folder picker.
    fn pick_library(&mut self, cx: &mut Context<Self>) {
        let ask = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose".into()) });
        cx.spawn(async move |this, cx| {
            let r = ask.await;
            let _ = this.update(cx, |t, cx| {
                let Status::Welcome(folder, error) = &mut t.status else { return };
                match r {
                    Ok(Ok(Some(p))) => {
                        if let Some(p) = p.into_iter().next() {
                            (*folder, *error) = (p, None);
                        }
                    }
                    Ok(Err(e)) => *error = Some(format!("The folder picker didn't open: {e}")),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn accept_library(&mut self, cx: &mut Context<Self>) {
        let Status::Welcome(folder, _) = &self.status else { return };
        let folder = folder.clone();
        cx.spawn(async move |this, cx| {
            let f = folder.clone();
            let r = cx.background_executor().spawn(async move { api::choose_library(&f) }).await;
            let _ = this.update(cx, |t, cx| {
                match r {
                    Ok(()) => {
                        t.status = Status::Starting;
                        t.connect(cx);
                    }
                    Err(e) => t.status = Status::Welcome(folder, Some(e.to_string())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves the window size and the library copy a while after they change.
    fn housekeeping(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let job = this.update(cx, |t, _| {
                if t.save_due.is_some_and(|d| Instant::now() >= d) {
                    t.save_due = None;
                    settings::save(&t.settings());
                }
                t.keep_place();
                t.places.save();
                if t.cache_dirty && matches!(t.status, Status::Ready) {
                    t.cache_dirty = false;
                    return Some((t.lib.items.clone(), t.lib.head, t.lib.id));
                }
                None
            });
            match job {
                Ok(Some((items, head, id))) => {
                    cx.background_executor().spawn(async move { Library::save_cache(items, head, id, api::base()) }).await.ok();
                }
                Ok(None) => {}
                Err(_) => break,
            }
        })
        .detach();
    }

    fn settings(&self) -> settings::Settings {
        settings::Settings {
            size: self.win_size,
            arrange: self.arrange,
            tile: self.tile,
            source: self.source,
            ratings: self.show_ratings,
            frame: self.frame,
            sidebar: self.sidebar_on,
            folded: self.folded.clone(),
            opened: self.opened.clone(),
            sort: self.sort,
            stacks: self.stack_bursts,
            albums_sort: self.albums.sort,
            albums_card: self.albums.card,
            recent_albums: self.org.recent.clone(),
            used_albums: self.org.used.clone(),
            import_format: self.import_as.0,
            import_tile: self.import_as.1,
        }
    }

    pub fn sidebar_shown(&self) -> bool {
        self.sidebar_on
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_on = !self.sidebar_on;
        self.layout_key = None;
        self.viewport.set(Rect::default());
        self.remember();
        cx.notify();
    }

    pub fn remember(&mut self) {
        self.save_due = Some(Instant::now() + Duration::from_secs(1));
    }

    fn handle(&mut self, batch: Vec<Msg>, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        let mut redraw = false;
        for m in batch {
            match m {
                Msg::Thumb(d) => {
                    if let Some(old) = self.thumbs.insert(d) {
                        cx.drop_image(old, None);
                    }
                    redraw = true;
                }
                Msg::Event(api::Event::Change(v)) => rows.push(v),
                Msg::Event(api::Event::Thumb(id)) => self.thumbs.retry(&id),
                Msg::Event(api::Event::Resync) => {
                    self.lib.head = 0;
                    self.connect(cx);
                }
                Msg::Event(api::Event::Hello(head)) => {
                    self.thumbs.retry_failed();
                    redraw = true;
                    if matches!(self.status, Status::Offline(_)) {
                        self.status = Status::Ready;
                        redraw = true;
                    }
                    if head < self.lib.head {
                        // The server's log is behind our copy (another library): start over.
                        self.lib.head = 0;
                        self.connect(cx);
                    }
                }
                Msg::Event(api::Event::Scan) => {
                    redraw |= self.scanning.take().is_some();
                }
                Msg::Event(api::Event::Scanning(done, of)) => {
                    self.scanning = Some((done, of));
                    redraw = true;
                }
                Msg::Event(api::Event::Cards) => self.load_cards(cx),
                Msg::Event(api::Event::Disconnected) => {
                    if !matches!(self.status, Status::Offline(_)) {
                        self.status = Status::Offline("Lost the connection to the library; reconnecting…".into());
                        redraw = true;
                    }
                }
            }
        }
        if !rows.is_empty() {
            if matches!(self.status, Status::Offline(_)) {
                self.status = Status::Ready;
            }
            self.apply_changes(rows, cx);
            return;
        }
        if redraw {
            cx.notify();
        }
    }

    fn apply_changes(&mut self, rows: Vec<serde_json::Value>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        self.album_changes(&rows, cx);
        self.board_changes(&rows, cx);
        self.edit_changed_elsewhere(&rows, cx);
        let follow = self.lib.apply(&rows);
        self.view_dirty = true;
        self.cache_dirty = true;
        if !follow.fetch.is_empty() {
            let ids = follow.fetch;
            cx.spawn(async move |this, cx| {
                if let Ok(items) = cx.background_executor().spawn(async move { api::items(&ids) }).await {
                    let _ = this.update(cx, |t, cx| {
                        t.lib.upsert(items);
                        t.view_dirty = true;
                        t.cache_dirty = true;
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ view

    /// Recomputes what is shown after the library, scope or source changed. Keeps the
    /// selection of photos still shown.
    pub fn refresh_view(&mut self) {
        if !self.view_dirty {
            return;
        }
        self.view_dirty = false;
        let manual = matches!(self.scope, Scope::Album(a) if self.album(a).and_then(|x| x.order_mode.as_deref()) == Some("manual"));
        // photos came or went, or a filter changed: the grid stays at the photo it shows
        if self.pending_place.is_none() && self.pending_anchor.is_none() && self.level == Level::All && self.sort.by_date() && self.group_keys.is_none() && !manual && !self.view.is_empty() {
            self.pending_place = self.top_photo();
        }
        self.group_keys = None;
        self.albums.facts.clear();
        // the board shows: its photos in reading order are what the viewer walks through
        if let Some(order) = self.board_view_order() {
            self.view = order;
            self.unfiltered = self.view.clone();
            self.view_gen += 1;
            let shown: HashSet<&str> = self.view.iter().map(|&i| self.lib.items[i].id.as_str()).collect();
            self.sel.retain(|id| shown.contains(id.as_str()));
            if self.cursor.is_some_and(|c| c >= self.view.len()) {
                self.cursor = None;
            }
            self.cards = Vec::new();
            self.layout_key = None;
            self.sync_viewer();
            return;
        }
        self.view = match self.scope {
            Scope::Album(id) => self.org.members.get(&id).map(|m| self.lib.view_members(self.scope, m, manual, self.source)).unwrap_or_default(),
            Scope::Board(_) | Scope::Albums => Vec::new(),
            Scope::Folder(key) => match self.folder_path(key) {
                Some(dir) => self.lib.view_folder(self.scope, &dir, self.source),
                None => Vec::new(),
            },
            Scope::Duplicates => {
                let groups = self.org.dups.clone().unwrap_or_default();
                let flat: Vec<String> = groups.iter().flatten().cloned().collect();
                let v = self.lib.view_members(self.scope, &flat, true, Source::All);
                let group_of: HashMap<&str, usize> = groups.iter().enumerate().flat_map(|(g, ids)| ids.iter().map(move |id| (id.as_str(), g))).collect();
                self.group_keys = Some(v.iter().map(|&i| format!("dup:{}", group_of.get(self.lib.items[i].id.as_str()).copied().unwrap_or(0))).collect());
                v
            }
            Scope::Imported => {
                let batches = self.org.imports.clone().unwrap_or_default();
                let mut v = Vec::new();
                let mut keys = Vec::new();
                for (b, (_, _, ids)) in batches.iter().enumerate() {
                    let part = self.lib.view_members(self.scope, ids, false, self.source);
                    keys.extend(std::iter::repeat_n(format!("imp:{b}"), part.len()));
                    v.extend(part);
                }
                self.group_keys = Some(keys);
                v
            }
            s => self.lib.view(s, self.source),
        };
        self.unfiltered = self.view.clone();
        if self.filter.active() {
            let keep: Vec<bool> = self.view.iter().map(|&i| self.filter.admits(&self.lib.items[i])).collect();
            let mut k = keep.iter();
            self.view.retain(|_| *k.next().unwrap());
            if let Some(g) = self.group_keys.as_mut() {
                let mut k = keep.iter();
                g.retain(|_| *k.next().unwrap());
            }
        }
        // the collections with their own grouping keep their order
        if !matches!(self.scope, Scope::Duplicates | Scope::Imported) && !(manual && self.sort == browse::Sort::Newest) {
            if let Some(keys) = browse::order(&self.lib.items, &mut self.view, self.sort) {
                self.group_keys = Some(keys);
            }
        }
        if !matches!(self.scope, Scope::Duplicates | Scope::Imported | Scope::Deleted | Scope::Rejected) {
            self.fold_stacks();
        }
        self.apply_search();
        self.view_gen += 1;
        // the selection outlives filters and searches; photos that left the collection drop out
        let shown: HashSet<&str> = self.unfiltered.iter().map(|&i| self.lib.items[i].id.as_str()).collect();
        self.sel.retain(|id| shown.contains(id.as_str()));
        if self.cursor.is_some_and(|c| c >= self.view.len()) {
            self.cursor = None;
        }
        self.cards = self.make_cards();
        self.layout_key = None;
        self.sync_viewer();
    }

    fn make_cards(&self) -> Vec<Card> {
        let key = |it: &Item| -> String {
            match self.level {
                Level::Years => it.year_key().to_string(),
                _ => it.month_key().to_string(),
            }
        };
        let mut out: Vec<Card> = Vec::new();
        for (pos, &i) in self.view.iter().enumerate() {
            let it = &self.lib.items[i];
            let k = key(it);
            match out.last_mut() {
                Some(c) if c.key == k => {
                    c.count += 1;
                    let best = &self.lib.items[c.item];
                    if (it.favorite, it.rating) > (best.favorite, best.rating) {
                        c.item = i;
                    }
                }
                _ => out.push(Card { key: k, count: 1, item: i, first: pos }),
            }
        }
        out
    }

    pub fn item_at(&self, pos: usize) -> Option<&Item> {
        self.view.get(pos).map(|&i| &self.lib.items[i])
    }

    /// Lays the grid out for `width` if anything changed; applies a pending zoom anchor.
    pub fn ensure_layout(&mut self, width: f32, height: f32) {
        let _s = crate::perf::span("layout");
        self.refresh_view();
        let key = (width.round() as i32, height.round() as i32, (self.tile * 4.0).round() as i32, self.arrange, self.level, self.view_gen);
        if self.layout_key == Some(key) {
            return;
        }
        self.layout_key = Some(key);
        self.rail = None;
        let base = layout::Params {
            width,
            tile: self.tile,
            tile_aspect: 1.0,
            gap: 2.0,
            pad: 14.0,
            header_h: HEADER_H,
            top: self.edge_h() + 4.0,
            bottom: 24.0,
        };
        self.layout = match self.level {
            Level::All => {
                let aspects: Vec<f32> = self.view.iter().map(|&i| self.lib.items[i].aspect()).collect();
                let months = self.tile < MONTH_SECTIONS_BELOW && self.group_keys.is_none();
                let secs = if let Some(keys) = &self.group_keys {
                    layout::sections_by(keys.iter().map(|k| k.as_str()))
                } else {
                    layout::sections_by(self.view.iter().map(|&i| {
                    let it = &self.lib.items[i];
                    if months {
                        it.month_key()
                    } else {
                        it.day_key()
                    }
                    }))
                };
                let p = layout::Params { ..base };
                // the time rail takes its strip when the place is long and in date order
                let months = if self.sort.by_date() && self.group_keys.is_none() { rail::months(self.view.iter().map(|&i| self.lib.items[i].month_key())) } else { None };
                let l = layout::build(&aspects, secs.clone(), self.arrange, layout::Params { width: width - if months.is_some() { rail::RAIL_W } else { 0.0 }, ..p });
                match months {
                    Some(m) if l.height > 2.0 * height => {
                        self.rail = Some(rail::Rail::new(m, &l, self.rail_box(height).1));
                        l
                    }
                    Some(_) => layout::build(&aspects, secs, self.arrange, p),
                    None => l,
                }
            }
            Level::Months | Level::Years => {
                let years = self.level == Level::Years;
                let p = layout::Params {
                    tile: if years { 240.0 } else { 220.0 },
                    tile_aspect: if years { 1.5 } else { 1.0 },
                    gap: 14.0,
                    pad: 20.0,
                    header_h: 0.0,
                    ..base
                };
                let n = self.cards.len();
                let one = vec![layout::Section { key: String::new(), start: 0, len: n }];
                layout::build(&vec![1.0; n], one, Arrange::Square, p)
            }
        };
        self.settle_place(height);
    }

    /// What covers the grid's top: the toolbar and the filter chips.
    pub fn edge_h(&self) -> f32 {
        lumen_ui::theme::TOOLBAR_H + self.chips_h()
    }

    pub fn scroll_y(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    /// Zooms All Photos by `factor` around a point of the viewport (None: its centre). Past the
    /// smallest tile it moves out to Months (then Years); Months/Years zoom in back.
    pub fn zoom(&mut self, factor: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        if self.in_albums() {
            return self.zoom_albums(factor, cx);
        }
        let vp = self.viewport.get();
        let (px, py) = at.unwrap_or((vp.w / 2.0, vp.h / 2.0));
        let content = (px, py + self.scroll_y());
        match self.level {
            Level::All => {
                let next = (self.tile * factor).clamp(MIN_TILE, MAX_TILE);
                if factor < 1.0 && self.tile <= MIN_TILE + 0.5 {
                    // Out to Months, keeping the month under the pointer in view.
                    let pos = self.layout.nearest(content.0, content.1);
                    self.set_level(Level::Months, cx);
                    if let Some(pos) = pos {
                        if let Some(ci) = self.cards.iter().rposition(|c| c.first <= pos) {
                            self.pending_anchor = Some((ci, 0.5, 0.5, py));
                        }
                    }
                    return;
                }
                if (next - self.tile).abs() < 0.01 {
                    return;
                }
                if let Some(pos) = self.layout.hit(content.0, content.1).or_else(|| self.layout.nearest(content.0, content.1)) {
                    if let Some(r) = self.layout.rect(pos) {
                        let fy = ((content.1 - r.y) / r.h).clamp(0.0, 1.0);
                        let fx = ((content.0 - r.x) / r.w).clamp(0.0, 1.0);
                        self.pending_anchor = Some((pos, fx, fy, py));
                    }
                }
                self.start_tile_animation();
                self.tile = next;
                self.remember();
            }
            Level::Months | Level::Years => {
                // Card levels zoom in steps: a deliberate gesture moves a level.
                let hit = self.layout.hit(content.0, content.1).or_else(|| self.layout.nearest(content.0, content.1));
                if factor > 1.06 {
                    match self.level {
                        Level::Years => {
                            let first = hit.and_then(|ci| self.cards.get(ci)).map(|c| c.first);
                            self.set_level(Level::Months, cx);
                            if let Some(f) = first {
                                if let Some(ci) = self.cards.iter().position(|c| c.first >= f) {
                                    self.pending_anchor = Some((ci, 0.5, 0.5, py));
                                }
                            }
                        }
                        _ => {
                            let first = hit.and_then(|ci| self.cards.get(ci)).map(|c| c.first);
                            self.set_level(Level::All, cx);
                            if let Some(f) = first {
                                self.pending_anchor = Some((f, 0.5, 0.0, py.min(200.0)));
                            }
                        }
                    }
                } else if factor < 0.94 && self.level == Level::Months {
                    let first = hit.and_then(|ci| self.cards.get(ci)).map(|c| c.first);
                    self.set_level(Level::Years, cx);
                    if let Some(f) = first {
                        if let Some(ci) = self.cards.iter().rposition(|c| c.first <= f) {
                            self.pending_anchor = Some((ci, 0.5, 0.5, py));
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn set_level(&mut self, level: Level, cx: &mut Context<Self>) {
        if level == self.level {
            return;
        }
        self.move_level(level);
        self.viewer = None;
        if level == Level::All && self.tile <= MIN_TILE + 1.0 {
            self.tile = 64.0;
        }
        self.cards = self.make_cards();
        self.layout_key = None;
        self.level_t0 = Instant::now();
        self.anim_from.clear();
        self.anim_t0 = None;
        self.cursor = None;
        cx.notify();
    }

    /// Tiles glide from where they are drawn now to their new places.
    fn start_tile_animation(&mut self) {
        if lumen_motion::reduced_motion() {
            return;
        }
        self.anim_from = self.drawn.clone();
        self.anim_t0 = Some(Instant::now());
    }

    pub fn set_arrange(&mut self, a: Arrange, cx: &mut Context<Self>) {
        if a == self.arrange {
            return;
        }
        let vp = self.viewport.get();
        let content_y = self.scroll_y() + vp.h / 3.0;
        if let Some(pos) = self.layout.nearest(vp.w / 2.0, content_y) {
            self.pending_anchor = Some((pos, 0.5, 0.0, vp.h / 3.0));
        }
        self.start_tile_animation();
        self.arrange = a;
        self.remember();
        cx.notify();
    }

    pub fn set_scope(&mut self, s: Scope, cx: &mut Context<Self>) {
        if s == self.scope {
            return;
        }
        self.back.push(self.scope);
        if self.back.len() > 50 {
            self.back.remove(0);
        }
        self.forward.clear();
        self.go_to(s, cx);
    }

    /// Shows `s` without touching the back/forward history.
    fn go_to(&mut self, s: Scope, cx: &mut Context<Self>) {
        self.keep_place();
        if self.board_open() {
            self.close_board(cx);
        }
        // a search for an album's name must not go on to filter its photos (nor the other way)
        if self.in_albums() != (s == Scope::Albums) {
            self.close_search(cx);
        }
        self.org.menu_album = None;
        if let Scope::Album(id) = s {
            self.use_album(id);
        }
        self.scope = s;
        self.viewer = None;
        self.sel_before_viewer = None;
        match s {
            Scope::Board(id) => self.open_board(Some(id), None, cx),
            Scope::Album(id) if !self.org.members.contains_key(&id) => self.load_members(id, cx),
            Scope::Albums => self.load_all_members(cx),
            Scope::Duplicates => self.load_duplicates(cx),
            Scope::Imported => self.load_imports(cx),
            _ => {}
        }
        self.sel.clear();
        self.cursor = None;
        self.view_dirty = true;
        self.confirm_trash = None;
        let mut p = self.places.get(s);
        if self.search_moves(&p) {
            p = places::Place { filter: p.filter, ..Default::default() };
        }
        self.show_place(p);
        cx.notify();
    }

    pub fn set_source(&mut self, s: Source, cx: &mut Context<Self>) {
        if s == self.source {
            return;
        }
        self.source = s;
        self.view_dirty = true;
        self.remember();
        cx.notify();
    }

    // ------------------------------------------------------------ selection

    pub fn click(&mut self, pos: usize, ev: &gpui::ClickEvent, cx: &mut Context<Self>) {
        self.notice = None;
        self.confirm_trash = None;
        if self.level != Level::All {
            // A card opens its month (or year) in All Photos.
            if let Some(c) = self.cards.get(pos).cloned() {
                let target = if self.level == Level::Years { Level::Months } else { Level::All };
                self.set_level(target, cx);
                let ci = if target == Level::Months { self.cards.iter().position(|k| k.first >= c.first) } else { Some(c.first) };
                if let Some(p) = ci {
                    self.pending_anchor = Some((p, 0.5, 0.0, 120.0));
                }
            }
            return;
        }
        let Some(id) = self.item_at(pos).map(|i| i.id.clone()) else { return };
        let m = ev.modifiers();
        if ev.click_count() >= 2 && !m.control && !m.shift {
            self.sel = HashSet::from([id]);
            self.cursor = Some(pos);
            self.open_selected(cx);
        } else if m.control && m.shift {
            // add a range without dropping what is selected
            let a = self.anchor.or(self.cursor).unwrap_or(pos);
            let (lo, hi) = (a.min(pos), a.max(pos));
            let more: Vec<String> = (lo..=hi).filter_map(|p| self.item_at(p).map(|i| i.id.clone())).collect();
            self.sel.extend(more);
            self.cursor = Some(pos);
        } else if m.control {
            if !self.sel.remove(&id) {
                self.sel.insert(id);
            }
            self.cursor = Some(pos);
            self.anchor = Some(pos);
        } else if m.shift {
            let a = self.anchor.or(self.cursor).unwrap_or(pos);
            self.select_range(a, pos);
            self.cursor = Some(pos);
        } else {
            self.sel = HashSet::from([id]);
            self.cursor = Some(pos);
            self.anchor = Some(pos);
        }
        cx.notify();
    }

    fn select_range(&mut self, a: usize, b: usize) {
        let (lo, hi) = (a.min(b), a.max(b));
        self.sel = (lo..=hi).filter_map(|p| self.item_at(p).map(|i| i.id.clone())).collect();
    }

    pub fn selected_ids(&self) -> Vec<String> {
        // In view order, so batch operations read naturally.
        self.view.iter().map(|&i| &self.lib.items[i].id).filter(|id| self.sel.contains(*id)).cloned().collect()
    }

    fn step(&mut self, dir: Dir, extend: bool, cx: &mut Context<Self>) {
        if self.in_albums() {
            return self.step_albums(dir, cx);
        }
        if self.level != Level::All || self.view.is_empty() {
            return;
        }
        let next = match self.cursor {
            None => Some(0),
            Some(c) => self.layout.neighbour(c, dir),
        };
        let Some(next) = next else { return };
        if extend {
            let a = self.anchor.or(self.cursor).unwrap_or(next);
            self.anchor = Some(a);
            self.select_range(a, next);
        } else if let Some(id) = self.item_at(next).map(|i| i.id.clone()) {
            self.sel = HashSet::from([id]);
            self.anchor = Some(next);
        }
        self.cursor = Some(next);
        self.reveal(next);
        cx.notify();
    }

    /// Scrolls so `pos` is fully in view.
    pub fn reveal(&mut self, pos: usize) {
        let Some(r) = self.layout.rect(pos) else { return };
        let vp = self.viewport.get();
        let top = self.scroll_y();
        let head = self.edge_h() + HEADER_H;
        // the floating selection bar covers the bottom
        let foot = if self.bar_shown() { 64.0 } else { 0.0 };
        let off = if r.y - head < top {
            r.y - head - 8.0
        } else if r.y + r.h > top + vp.h - foot {
            r.y + r.h - vp.h + foot + 12.0
        } else {
            return;
        };
        self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-off.max(0.0))));
    }

    /// Opens the photo under the keyboard cursor (or the first selected) in the viewer.
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if self.level != Level::All {
            return;
        }
        let pos = self.cursor.filter(|&c| self.item_at(c).is_some_and(|i| self.sel.contains(&i.id))).or_else(|| {
            self.view.iter().position(|&i| self.sel.contains(&self.lib.items[i].id))
        });
        if let Some(p) = pos {
            self.open_viewer(p, cx);
        }
    }

    // ------------------------------------------------------------ edits

    /// Runs a write against the server for the selection; the change comes back through the
    /// event stream and updates the view (applied locally at once too, for snappiness).
    fn write(&mut self, local: impl Fn(&mut Item), call: impl Fn(Vec<String>) -> Result<(), api::ApiError> + Send + Sync + 'static, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            if let Some(&i) = self.view.iter().find(|&&i| self.lib.items[i].id == *id) {
                local(&mut self.lib.items[i]);
            }
        }
        self.view_dirty = true;
        self.cache_dirty = true;
        cx.notify();
        // the change shows already: a failed send offers to send it again
        self.server(move || call(ids.clone()), cx);
    }

    /// Shows a failure in the status bar; `retry` puts a Retry button next to it.
    pub fn failed(&mut self, msg: String, retry: Option<Retry>, cx: &mut Context<Self>) {
        self.notice_retry = retry.map(|r| (msg.clone(), r));
        self.notice = Some(msg);
        cx.notify();
    }

    /// The Retry button: runs the failed action again.
    pub fn retry_notice(&mut self, cx: &mut Context<Self>) {
        let Some((text, r)) = self.notice_retry.take() else { return };
        if self.notice.as_deref() == Some(text.as_str()) {
            self.notice = None;
        }
        r(self, cx);
        cx.notify();
    }

    pub fn rate(&mut self, r: i32, cx: &mut Context<Self>) {
        let culling = self.viewer.as_ref().is_some_and(|v| v.cull);
        self.rate_only(r, cx);
        // Culling moves on, unless the photo leaves the view (a reject outside Rejected, any
        // rating where only unrated ones show): the next one then takes its place by itself.
        let leaves = (r < 0 && self.scope != Scope::Rejected) || (r != 0 && (self.scope == Scope::ToSort || self.filter.unrated));
        if culling && !leaves {
            self.cull_advance(cx);
        }
    }

    pub(crate) fn rate_only(&mut self, r: i32, cx: &mut Context<Self>) {
        let old: Vec<(String, i32)> = self.selected_ids().into_iter().filter_map(|id| Some((id.clone(), self.lib.get(&id)?.rating))).collect();
        if !old.is_empty() {
            self.record(organize::Op::Rating(old));
        }
        self.write(move |it| it.rating = r, move |ids| api::set_rating(&ids, r), cx);
    }

    fn on_favorite(&mut self, _: &Favorite, _: &mut Window, cx: &mut Context<Self>) {
        // Favourite all unless all already are (then unfavourite), as Photos does.
        let ids = self.selected_ids();
        let all = !ids.is_empty() && ids.iter().all(|id| self.lib.get(id).is_some_and(|i| i.favorite));
        let to = !all;
        let old: Vec<(String, bool)> = ids.iter().filter_map(|id| Some((id.clone(), self.lib.get(id)?.favorite))).collect();
        if !old.is_empty() {
            self.record(organize::Op::Favorite(old));
        }
        self.write(move |it| it.favorite = to, move |ids| api::set_flags(&ids, Some(to), None), cx);
    }

    fn on_hide(&mut self, _: &Hide, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.scope != Scope::Hidden;
        let old: Vec<(String, bool)> = self.selected_ids().into_iter().filter_map(|id| Some((id.clone(), self.lib.get(&id)?.hidden))).collect();
        if !old.is_empty() {
            let n = old.len();
            self.record(organize::Op::Hidden(old));
            if to {
                self.toast(format!("Hid {}", if n == 1 { "1 photo".to_string() } else { format!("{n} photos") }), true, cx);
            }
        }
        self.write(move |it| it.hidden = to, move |ids| api::set_flags(&ids, None, Some(to)), cx);
    }

    fn on_reject(&mut self, _: &Reject, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.scope == Scope::Rejected { 0 } else { -1 };
        self.rate(to, cx);
    }

    /// Delete: in an album it takes the photos out of the album (Shift+Delete deletes them).
    fn on_trash(&mut self, _: &Trash, w: &mut Window, cx: &mut Context<Self>) {
        if let Scope::Album(a) = self.scope {
            let ids = self.selected_ids();
            return self.remove_from_album(a, ids, cx);
        }
        self.on_trash_force(&TrashForce, w, cx)
    }

    fn on_trash_force(&mut self, _: &TrashForce, _: &mut Window, cx: &mut Context<Self>) {
        if self.scope == Scope::Deleted {
            return;
        }
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let force = self.confirm_trash.as_ref().is_some_and(|c| *c == ids);
        self.confirm_trash = None;
        cx.spawn(async move |this, cx| {
            let ids2 = ids.clone();
            let res = cx.background_executor().spawn(async move { api::trash(&ids2, force) }).await;
            let _ = this.update(cx, |t, cx| {
                match res {
                    Ok(api::TrashResult::Done { failed }) => {
                        t.notice = (failed > 0).then(|| format!("{failed} couldn't be moved to the trash"));
                        t.sel.clear();
                        let n = ids.len();
                        t.record(organize::Op::Restore(ids));
                        t.toast(format!("Moved {} to Recently Deleted", if n == 1 { "1 photo".to_string() } else { format!("{n} photos") }), true, cx);
                    }
                    Ok(api::TrashResult::Published(p)) => {
                        t.notice = Some(format!(
                            "{} of these {} in a published gallery. Press Delete again to move them to Recently Deleted anyway (the gallery keeps them).",
                            p.len(),
                            if p.len() == 1 { "is" } else { "are" }
                        ));
                        t.confirm_trash = Some(ids);
                    }
                    Err(e) => t.notice = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_restore(&mut self, _: &Restore, _: &mut Window, cx: &mut Context<Self>) {
        if self.scope != Scope::Deleted {
            return;
        }
        let ids = self.selected_ids();
        if !ids.is_empty() {
            let n = ids.len();
            self.record(organize::Op::Trash(ids));
            self.toast(format!("Recovered {}", if n == 1 { "1 photo".to_string() } else { format!("{n} photos") }), true, cx);
        }
        self.write(
            |it| it.deleted_at = None,
            |ids| match api::restore(&ids) {
                Ok(0) => Ok(()),
                Ok(n) => Err(api::ApiError::Bad(format!("{n} couldn't be put back"))),
                Err(e) => Err(e),
            },
            cx,
        );
    }

    pub fn resized(&mut self, w: f32, h: f32) {
        if (w, h) != self.win_size {
            self.win_size = (w, h);
            self.remember();
        }
    }
}

impl Photos {
    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.level == Level::All && self.viewer.is_none() {
            self.sel = self.view.iter().map(|&i| self.lib.items[i].id.clone()).collect();
            cx.notify();
        }
    }
    fn select_where(&mut self, f: impl Fn(&library::Item) -> bool, cx: &mut Context<Self>) {
        if self.level == Level::All && self.viewer.is_none() {
            self.sel = self.view.iter().map(|&i| &self.lib.items[i]).filter(|it| f(it)).map(|it| it.id.clone()).collect();
            cx.notify();
        }
    }
    fn on_invert_selection(&mut self, _: &InvertSelection, _: &mut Window, cx: &mut Context<Self>) {
        let cur = std::mem::take(&mut self.sel);
        self.select_where(|it| !cur.contains(&it.id), cx);
        if self.level != Level::All || self.viewer.is_some() {
            self.sel = cur;
        }
    }
    fn on_select_edited(&mut self, _: &SelectEdited, _: &mut Window, cx: &mut Context<Self>) {
        self.select_where(|it| it.has_edit, cx)
    }
    fn on_select_unrated(&mut self, _: &SelectUnrated, _: &mut Window, cx: &mut Context<Self>) {
        self.select_where(|it| it.rating == 0, cx)
    }
    fn on_select_favourites(&mut self, _: &SelectFavourites, _: &mut Window, cx: &mut Context<Self>) {
        self.select_where(|it| it.favorite, cx)
    }
    fn on_select_rejected(&mut self, _: &SelectRejected, _: &mut Window, cx: &mut Context<Self>) {
        self.select_where(|it| it.rating < 0, cx)
    }
    /// Page Up / Down: the cursor a screen up or down (Shift: extend the selection).
    fn page(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.in_albums() {
            return self.page_albums(down, cx);
        }
        if self.level != Level::All || self.viewer.is_some() || self.view.is_empty() {
            return;
        }
        let from = self.cursor.unwrap_or(0).min(self.view.len() - 1);
        let Some(r) = self.layout.rect(from) else { return };
        let step = (self.viewport.get().h * 0.85).max(r.h);
        let y = r.y + r.h / 2.0 + if down { step } else { -step };
        let to = match self.layout.nearest(r.center().0, y) {
            Some(p) if p != from => p,
            _ => if down { self.view.len() - 1 } else { 0 },
        };
        if extend {
            let a = self.anchor.or(self.cursor).unwrap_or(from);
            self.anchor = Some(a);
            self.select_range(a, to);
        } else if let Some(id) = self.item_at(to).map(|i| i.id.clone()) {
            self.sel = HashSet::from([id]);
            self.anchor = Some(to);
        }
        self.cursor = Some(to);
        self.reveal(to);
        cx.notify();
    }
    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.page(false, false, cx)
    }
    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.page(true, false, cx)
    }
    fn on_select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.page(false, true, cx)
    }
    fn on_select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.page(true, true, cx)
    }
    /// Home / End (Shift: extend the selection to there).
    fn jump_end(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        if self.in_albums() {
            return self.jump_albums(end, cx);
        }
        if self.level != Level::All || self.viewer.is_some() || self.view.is_empty() {
            return;
        }
        let to = if end { self.view.len() - 1 } else { 0 };
        if extend {
            let a = self.anchor.or(self.cursor).unwrap_or(to);
            self.anchor = Some(a);
            self.select_range(a, to);
        } else if let Some(id) = self.item_at(to).map(|i| i.id.clone()) {
            self.sel = HashSet::from([id]);
            self.anchor = Some(to);
        }
        self.cursor = Some(to);
        self.reveal(to);
        cx.notify();
    }
    fn on_select_to_start(&mut self, _: &SelectToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_end(false, true, cx)
    }
    fn on_select_to_end(&mut self, _: &SelectToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_end(true, true, cx)
    }
    fn on_go_start(&mut self, _: &GoStart, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_end(false, false, cx)
    }
    fn on_go_end(&mut self, _: &GoEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_end(true, false, cx)
    }
    fn on_deselect(&mut self, _: &Deselect, _: &mut Window, cx: &mut Context<Self>) {
        if self.comparing() {
            return self.close_compare(cx);
        }
        if self.stock_comparing() {
            return self.close_stock_compare(cx);
        }
        if self.editing() && self.cropping() {
            return self.set_edit_tab(editor::Tab::Adjust, cx);
        }
        if self.editing() {
            self.end_edit(cx);
            return;
        }
        if self.viewer_open() {
            self.close_viewer(cx);
            return;
        }
        if self.sel.is_empty() && (self.find.field.is_some() || self.find.searching()) {
            self.close_search(cx);
            return;
        }
        self.sel.clear();
        self.confirm_trash = None;
        self.notice = None;
        cx.notify();
    }
    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() {
            return;
        }
        self.step(Dir::Up, false, cx)
    }
    fn on_down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() {
            return;
        }
        self.step(Dir::Down, false, cx)
    }
    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.comparing() {
            return self.compare_focus(-1, cx);
        }
        if self.viewer.is_some() {
            return self.step_viewer(-1, cx);
        }
        self.step(Dir::Left, false, cx)
    }
    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.comparing() {
            return self.compare_focus(1, cx);
        }
        if self.viewer.is_some() {
            return self.step_viewer(1, cx);
        }
        self.step(Dir::Right, false, cx)
    }
    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(Dir::Up, true, cx)
    }
    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(Dir::Down, true, cx)
    }
    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(Dir::Left, true, cx)
    }
    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(Dir::Right, true, cx)
    }
    fn on_zoom_in(&mut self, _: &ZoomIn, w: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() {
            return self.viewer_zoom_by(1.5, w, cx);
        }
        self.zoom(1.25, None, cx)
    }
    fn on_zoom_out(&mut self, _: &ZoomOut, w: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() {
            return self.viewer_zoom_by(1.0 / 1.5, w, cx);
        }
        self.zoom(0.8, None, cx)
    }
    fn on_toggle_zoom(&mut self, _: &ToggleZoom, w: &mut Window, cx: &mut Context<Self>) {
        if self.comparing() {
            return self.compare_toggle_zoom(cx);
        }
        if self.viewer.is_some() {
            self.viewer_toggle_zoom(None, w, cx)
        }
    }
    fn on_toggle_info(&mut self, _: &ToggleInfo, _: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_none() {
            self.open_selected(cx);
            if self.viewer.is_none() {
                return;
            }
            if self.viewer.as_ref().is_some_and(|v| v.info) {
                return;
            }
        }
        self.toggle_info(cx)
    }
    fn on_edit(&mut self, _: &EditPhoto, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return self.end_edit(cx);
        }
        if self.viewer.is_none() {
            self.open_selected(cx);
        }
        self.start_edit(cx)
    }
    fn on_preset_apply(&mut self, _: &PresetApply, _: &mut Window, cx: &mut Context<Self>) {
        self.on_preset_action(0, cx)
    }
    fn on_preset_update(&mut self, _: &PresetUpdate, _: &mut Window, cx: &mut Context<Self>) {
        self.on_preset_action(1, cx)
    }
    fn on_preset_apply_linked(&mut self, _: &PresetApplyLinked, _: &mut Window, cx: &mut Context<Self>) {
        self.on_preset_action(2, cx)
    }
    fn on_preset_rename(&mut self, _: &PresetRename, _: &mut Window, cx: &mut Context<Self>) {
        self.on_preset_action(3, cx)
    }
    fn on_preset_delete(&mut self, _: &PresetDelete, _: &mut Window, cx: &mut Context<Self>) {
        self.on_preset_action(4, cx)
    }
    fn on_adjust_dates(&mut self, _: &AdjustDates, _: &mut Window, cx: &mut Context<Self>) {
        self.start_adjust_dates(cx)
    }
    fn on_crop_mode(&mut self, _: &CropMode, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing() {
            if self.viewer.is_none() {
                self.open_selected(cx);
            }
            self.start_edit(cx);
        }
        let to = if self.cropping() { editor::Tab::Adjust } else { editor::Tab::Crop };
        self.set_edit_tab(to, cx)
    }
    fn on_looks_mode(&mut self, _: &LooksMode, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editing() {
            if self.viewer.is_none() {
                self.open_selected(cx);
            }
            self.start_edit(cx);
        }
        let looks = self.editor.as_ref().is_some_and(|e| e.tab == editor::Tab::Looks);
        self.set_edit_tab(if looks { editor::Tab::Adjust } else { editor::Tab::Looks }, cx)
    }
    fn on_convert_luts(&mut self, _: &ConvertLutsToFilm, _: &mut Window, cx: &mut Context<Self>) {
        self.start_film_convert(cx)
    }
    fn on_undo_film_conversion(&mut self, _: &UndoFilmConversion, _: &mut Window, cx: &mut Context<Self>) {
        self.start_film_revert(cx)
    }
    fn on_split_edit(&mut self, _: &SplitEdit, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() && !self.cropping() {
            self.toggle_split(cx)
        }
    }
    fn on_compare_edit(&mut self, _: &CompareEdit, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            self.toggle_compare(cx)
        }
    }
    fn on_years(&mut self, _: &LevelYears, _: &mut Window, cx: &mut Context<Self>) {
        self.set_level(Level::Years, cx)
    }
    fn on_months(&mut self, _: &LevelMonths, _: &mut Window, cx: &mut Context<Self>) {
        self.set_level(Level::Months, cx)
    }
    fn on_all(&mut self, _: &LevelAll, _: &mut Window, cx: &mut Context<Self>) {
        self.set_level(Level::All, cx)
    }
    fn on_toggle_arrange(&mut self, _: &ToggleArrange, _: &mut Window, cx: &mut Context<Self>) {
        let a = if self.arrange == Arrange::Square { Arrange::Justified } else { Arrange::Square };
        self.set_arrange(a, cx)
    }
    fn on_rotate_left(&mut self, _: &RotateLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return self.turn_photo(-90, cx);
        }
        self.rotate(-90, cx)
    }
    fn on_rotate_right(&mut self, _: &RotateRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return self.turn_photo(90, cx);
        }
        self.rotate(90, cx)
    }
    fn on_copy_adjustments(&mut self, _: &CopyAdjustments, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_adjustments(cx)
    }
    fn on_paste_adjustments(&mut self, _: &PasteAdjustments, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_adjustments(cx)
    }
    fn on_cull(&mut self, _: &Cull, _: &mut Window, cx: &mut Context<Self>) {
        self.open_cull(cx)
    }
    fn on_toggle_strip(&mut self, _: &ToggleStrip, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_strip(cx)
    }
    fn on_toggle_unrated(&mut self, _: &ToggleUnrated, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_unrated(cx)
    }

    fn on_new_album(&mut self, _: &NewAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.start_new_album(cx)
    }
    fn on_add_to_album(&mut self, _: &AddToAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(cx)
    }
    fn on_remove_from_album(&mut self, _: &RemoveFromAlbum, _: &mut Window, cx: &mut Context<Self>) {
        if let Scope::Album(a) = self.scope {
            let ids = self.selected_ids();
            self.remove_from_album(a, ids, cx);
        }
    }
    fn on_rename_album(&mut self, _: &RenameAlbum, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = self.gesture_album() {
            self.start_rename_album(a, cx);
        }
    }
    fn on_delete_album(&mut self, _: &DeleteAlbum, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(album) = self.gesture_album() {
            self.org.sheet = Some(organize::Sheet::ConfirmDelete { album });
            cx.notify();
        }
    }
    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return self.edit_undo(cx);
        }
        self.undo(cx)
    }
    fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return self.edit_redo(cx);
        }
        self.redo(cx)
    }
    fn on_search(&mut self, _: &Search, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx)
    }
    fn on_keywords(&mut self, _: &Keywords, _: &mut Window, cx: &mut Context<Self>) {
        self.open_keywords(cx)
    }
    fn on_export_photos(&mut self, _: &ExportPhotos, _: &mut Window, cx: &mut Context<Self>) {
        self.open_export(cx)
    }
    fn on_copy_photos(&mut self, _: &CopyPhotos, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_photos(cx)
    }
    fn on_set_wallpaper(&mut self, _: &SetWallpaper, _: &mut Window, cx: &mut Context<Self>) {
        self.set_wallpaper(cx)
    }
    fn on_open_default(&mut self, _: &OpenDefault, _: &mut Window, _: &mut Context<Self>) {
        self.open_default()
    }
    fn on_publish_album(&mut self, _: &PublishAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.start_publish(cx)
    }
    fn on_copy_gallery_link(&mut self, _: &CopyGalleryLink, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_gallery_link(cx)
    }
    fn on_airdrop_gallery_link(&mut self, _: &AirDropGalleryLink, _: &mut Window, cx: &mut Context<Self>) {
        self.airdrop_gallery_link(cx)
    }
    fn on_open_gallery(&mut self, _: &OpenGallery, _: &mut Window, _: &mut Context<Self>) {
        self.open_gallery()
    }
    fn on_sync_gallery(&mut self, _: &SyncGallery, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_gallery(cx)
    }
    fn on_gallery_qr(&mut self, _: &GalleryQr, _: &mut Window, cx: &mut Context<Self>) {
        self.show_gallery_qr(cx)
    }
    fn on_unpublish(&mut self, _: &Unpublish, _: &mut Window, cx: &mut Context<Self>) {
        self.start_unpublish(cx)
    }

    fn on_show_in_files(&mut self, _: &ShowInFiles, _: &mut Window, _: &mut Context<Self>) {
        let id = self.viewer.as_ref().map(|v| v.id.clone()).or_else(|| self.selected_ids().into_iter().next());
        if let Some(dir) = id.and_then(|id| self.lib.get(&id)?.path.clone()).and_then(|p| std::path::Path::new(&p).parent().map(|d| d.to_path_buf())) {
            share::reveal(&dir);
        }
    }
    /// Enter while a sheet is open or one of our fields has the keyboard.
    fn on_sheet_confirm(&mut self, _: &SheetConfirm, window: &mut Window, cx: &mut Context<Self>) {
        if self.org.sheet.is_some() {
            return self.sheet_confirm(cx);
        }
        self.submit_field(window, cx)
    }
    /// Escape while a sheet is open or one of our fields has the keyboard.
    fn on_sheet_cancel(&mut self, _: &SheetCancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.org.sheet.is_some() {
            return self.card_back(cx);
        }
        self.leave_field(window, cx)
    }

    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if self.in_albums() {
            return self.open_album_at_cursor(cx);
        }
        if self.comparing() {
            return self.compare_pick(cx);
        }
        if self.viewer_open() {
            return self.close_viewer(cx);
        }
        self.open_selected(cx)
    }
    fn on_toggle_ratings(&mut self, _: &ToggleRatings, _: &mut Window, cx: &mut Context<Self>) {
        self.show_ratings = !self.show_ratings;
        self.remember();
        cx.notify();
    }
    /// The photo shown, or the one selected: a filter for what was taken around it.
    fn on_show_similar(&mut self, _: &ShowSimilar, _: &mut Window, cx: &mut Context<Self>) {
        let id = match &self.viewer {
            Some(v) => Some(v.id.clone()),
            None => {
                let ids = self.selected_ids();
                if ids.len() == 1 { ids.into_iter().next() } else { self.cursor.and_then(|c| self.item_at(c)).map(|i| i.id.clone()) }
            }
        };
        let Some(it) = id.and_then(|id| self.lib.get(&id)) else {
            self.toast("Select one photo to show similar ones", false, cx);
            return;
        };
        self.filter.similar = Some(browse::Similar::of(it));
        let id = it.id.clone();
        if self.viewer.is_some() {
            self.close_viewer(cx);
        }
        self.sel = HashSet::from([id]);
        self.cursor = None;
        self.view_dirty = true;
        self.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
        cx.notify();
    }
    fn on_compare_photos(&mut self, _: &ComparePhotos, _: &mut Window, cx: &mut Context<Self>) {
        if self.comparing() {
            return self.close_compare(cx);
        }
        self.start_compare(cx)
    }
    fn on_show_activity(&mut self, _: &ShowActivity, _: &mut Window, cx: &mut Context<Self>) {
        self.activity.popover = !self.activity.popover;
        cx.notify();
    }
    fn on_cycle_frame(&mut self, _: &CycleFrame, _: &mut Window, cx: &mut Context<Self>) {
        self.frame = self.frame.next();
        self.remember();
        self.toast(self.frame.label(), false, cx);
        cx.notify();
    }
    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(cx)
    }
    fn on_show_shortcuts(&mut self, _: &ShowShortcuts, _: &mut Window, cx: &mut Context<Self>) {
        self.org.sheet = Some(organize::Sheet::Shortcuts);
        cx.notify();
    }
    fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if self.viewer_open() {
            return self.close_viewer(cx);
        }
        if let Some(s) = self.back.pop() {
            self.forward.push(self.scope);
            self.go_to(s, cx);
        }
    }
    fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.forward.pop() {
            self.back.push(self.scope);
            self.go_to(s, cx);
        }
    }
    fn on_arrange_square(&mut self, _: &ArrangeSquare, _: &mut Window, cx: &mut Context<Self>) {
        self.set_arrange(Arrange::Square, cx)
    }
    fn on_arrange_justified(&mut self, _: &ArrangeJustified, _: &mut Window, cx: &mut Context<Self>) {
        self.set_arrange(Arrange::Justified, cx)
    }
    fn on_source_all(&mut self, _: &SourceAll, _: &mut Window, cx: &mut Context<Self>) {
        self.set_source(Source::All, cx)
    }
    fn on_source_camera(&mut self, _: &SourceCamera, _: &mut Window, cx: &mut Context<Self>) {
        self.set_source(Source::Camera, cx)
    }
    fn on_source_pictures(&mut self, _: &SourcePictures, _: &mut Window, cx: &mut Context<Self>) {
        self.set_source(Source::Pictures, cx)
    }
    fn on_toggle_stacks(&mut self, _: &ToggleStacks, _: &mut Window, cx: &mut Context<Self>) {
        self.stack_bursts = !self.stack_bursts;
        self.view_dirty = true;
        self.remember();
        cx.notify();
    }
    fn on_keep_only(&mut self, _: &KeepOnlyInBurst, _: &mut Window, cx: &mut Context<Self>) {
        self.keep_only(cx)
    }
    fn on_set_sort(&mut self, a: &browse::SetSort, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort(browse::Sort::ALL[a.0.min(4)], cx)
    }
    fn on_set_filter(&mut self, a: &browse::SetFilter, _: &mut Window, cx: &mut Context<Self>) {
        self.set_filter(a.0.clone(), cx)
    }
    fn on_toggle_board(&mut self, _: &ToggleBoard, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_album_board(cx)
    }
    fn on_show_albums(&mut self, _: &ShowAlbums, _: &mut Window, cx: &mut Context<Self>) {
        self.set_scope(Scope::Albums, cx)
    }
    fn on_albums_by_name(&mut self, _: &AlbumsByName, _: &mut Window, cx: &mut Context<Self>) {
        self.set_album_sort(albums::AlbumSort::Name, cx)
    }
    fn on_albums_by_recent(&mut self, _: &AlbumsByRecent, _: &mut Window, cx: &mut Context<Self>) {
        self.set_album_sort(albums::AlbumSort::Recent, cx)
    }
    fn on_albums_by_size(&mut self, _: &AlbumsBySize, _: &mut Window, cx: &mut Context<Self>) {
        self.set_album_sort(albums::AlbumSort::Size, cx)
    }
    /// Whether Back and Forward have somewhere to go.
    pub fn can_go(&self) -> (bool, bool) {
        (!self.back.is_empty(), !self.forward.is_empty())
    }
    fn on_new_board(&mut self, _: &NewBoard, _: &mut Window, cx: &mut Context<Self>) {
        self.new_board(cx)
    }
    fn on_close(&mut self, _: &Close, window: &mut Window, _: &mut Context<Self>) {
        settings::save(&self.settings());
        self.keep_place();
        self.places.save();
        window.remove_window();
    }
}

macro_rules! rate_actions {
    ($($a:ident => $n:expr),*) => {
        impl Photos { $(
            #[allow(non_snake_case)]
            fn $a(&mut self, _: &$a, _: &mut Window, cx: &mut Context<Self>) { self.rate($n, cx) }
        )* }
    };
}
rate_actions!(Rate0 => 0, Rate1 => 1, Rate2 => 2, Rate3 => 3, Rate4 => 4, Rate5 => 5);

fn main() {
    let saved = settings::load();
    let (w, h) = saved.size;
    lumen_ui::app::application().run(move |cx: &mut App| {
        commands::bind_keys(cx);
        board::view::bind_keys(cx);
        lumen_ui::app::init(cx);
        lumen_ui::input::bind_keys(cx);
        lumen_ui::menu::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let options = lumen_ui::app::window_options("dev.lumen.Photos", w, h, cx);
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                lumen_ui::app::watch_appearance(window);
                let p = Photos::new(cx);
                window.focus(&p.focus, cx);
                cx.observe_window_bounds(window, |this: &mut Photos, window, _| {
                    let s = window.window_bounds().get_bounds().size;
                    if !window.is_maximized() && !window.is_fullscreen() {
                        this.resized(f32::from(s.width), f32::from(s.height));
                    }
                })
                .detach();
                p
            })
        })
        .detach();
        cx.activate(true);
    });
}
