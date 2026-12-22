//! Lumen Files: a Finder-style file browser on GPUI.
//!
//! The look and window frame come from lumen-ui, shared by all Lumen apps.
//! Plan: ../plans/files.md.

mod apps;
mod archive;
mod dnd;
mod icons;
mod model;
mod quicklook;
mod raw;
mod ops;
mod selection;
mod settings;
mod thumbs;
mod view;

use gpui::{
    actions, prelude::*, App, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    KeyBinding, KeyDownEvent, ScrollStrategy, Subscription, Task, UniformListScrollHandle, Window,
};
use lumen_ui::input::{InputEvent, TextInput};
use model::{Entry, Place, Sort, SortKey};
use selection::Selection;
use std::time::SystemTime;
use std::collections::HashMap;
use std::sync::{atomic::{AtomicU64, Ordering}, Arc};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

actions!(
    files,
    [
        Open, Parent, Back, Forward, ToggleHidden, IconView, ListView, SelectAll, Deselect, Up,
        Down, Left, Right, SelectUp, SelectDown, SelectLeft, SelectRight, Close, Quit, Rename,
        NewFolder, MoveToTrash, CopyItems, CutItems, PasteItems, Duplicate, CopyPath, OpenTerminal,
        PutBack, EmptyTrash, Find, GoToFolder, QuickLook, MakeAlias, ExtractHere, AddToSidebar,
        SetWallpaper, ShowEnclosing, PasteInto, SortAscending, SortDescending
    ]
);

/// Open With: the app at this index of `Files::open_with`.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = files, no_json)]
pub struct OpenWithApp(pub usize);

/// Compress the selection as `archive::FORMATS[i]`.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = files, no_json)]
pub struct Compress(pub usize);

/// Sort by key (0 name, 1 date, 2 size, 3 kind).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = files, no_json)]
pub struct SortBy(pub usize);

/// New document from `Files::templates[i]` (None in the list = an empty file).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = files, no_json)]
pub struct NewDocument(pub usize);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Icons,
    List,
}

pub struct Files {
    places: Vec<Place>,
    dir: PathBuf,
    /// Sorted, as shown.
    entries: Vec<Entry>,
    sort: Sort,
    mode: ViewMode,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    sel: Selection,
    show_hidden: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Icon-grid columns at the last render (for arrow keys).
    cols: usize,
    loading: Option<Task<()>>,
    generation: u64,
    error: Option<String>,
    typeahead: (String, Instant),
    /// The inline name field while renaming.
    pub renaming: Option<Renaming>,
    /// Focus to move on the next render (it needs the window).
    focus_next: Option<FocusHandle>,
    /// Start renaming this path once the listing shows it (a new folder).
    rename_after_load: Option<PathBuf>,
    /// Copied or cut paths (true = cut).
    clipboard: Option<(Vec<PathBuf>, bool)>,
    /// A message for the status bar (errors of file operations).
    pub notice: Option<String>,
    /// What runs in the background ("Copying 3 items…").
    pub busy: Option<String>,
    /// Empty Trash asked once; the second click empties.
    pub empty_armed: bool,
    /// Select these once the next listing arrives (what a file operation made).
    pending_select: Vec<PathBuf>,
    /// Watches the open folder (inotify): changes from elsewhere reload it.
    watcher: Option<notify::RecommendedWatcher>,
    /// Thumbnails asked for: path → (mtime it was made for, the thumbnail once known).
    thumbs: HashMap<PathBuf, (Option<SystemTime>, Option<PathBuf>)>,
    /// Waiting to be made, newest request last (served first: what is on screen now).
    thumb_queue: Vec<(PathBuf, Option<SystemTime>)>,
    thumb_workers: usize,
    pub search: Option<Search>,
    pub goto: Option<GoTo>,
    /// Mirrors `generation` for background work that checks it while running.
    live_generation: Arc<AtomicU64>,
    /// Window size to remember (logical px), saved shortly after it stops changing.
    pub win_size: (f32, f32),
    save_pending: bool,
    pub quicklook: Option<quicklook::QuickLook>,
    /// What Quick Look showed last (it stays on screen while it closes) and where each tile's
    /// icon was drawn (the card grows out of it).
    pub ql_last: std::cell::RefCell<Option<quicklook::QuickLook>>,
    /// The decoded image last drawn there, to free its texture once another (or none) is.
    ql_image: std::cell::RefCell<Option<std::sync::Arc<gpui::RenderImage>>>,
    pub tile_rects: std::rc::Rc<std::cell::RefCell<HashMap<std::path::PathBuf, gpui::Bounds<gpui::Pixels>>>>,
    /// `clipboard` went to the system clipboard too (so another app's copy replaces it).
    clipboard_shared: bool,
    /// What the last context menu offered under Open With (its items carry indices).
    open_with: Vec<apps::App>,
    /// New Document's choices at the last context menu: None = empty file, else a template.
    templates: Vec<Option<PathBuf>>,
}

/// The toolbar search: results from the open folder and everything below it.
pub struct Search {
    pub input: Entity<TextInput>,
    pub query: String,
    pub running: bool,
    _sub: Subscription,
}

/// Ctrl+L: the path bar as a field.
pub struct GoTo {
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

pub struct Renaming {
    pub path: PathBuf,
    pub input: Entity<TextInput>,
    _sub: Subscription,
}

impl Files {
    fn new(dir: PathBuf, select: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let saved = settings::load();
        let mut f = Files {
            places: model::places(),
            dir: PathBuf::new(),
            entries: Vec::new(),
            sort: saved.sort,
            mode: saved.mode,
            back: Vec::new(),
            forward: Vec::new(),
            sel: Selection::default(),
            show_hidden: saved.hidden,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            cols: 1,
            loading: None,
            generation: 0,
            error: None,
            typeahead: (String::new(), Instant::now()),
            renaming: None,
            focus_next: None,
            rename_after_load: None,
            clipboard: None,
            notice: None,
            busy: None,
            empty_armed: false,
            pending_select: Vec::new(),
            watcher: None,
            thumbs: HashMap::new(),
            thumb_queue: Vec::new(),
            thumb_workers: 0,
            search: None,
            goto: None,
            live_generation: Arc::new(AtomicU64::new(0)),
            win_size: saved.size,
            save_pending: false,
            quicklook: None,
            ql_image: Default::default(),
            ql_last: Default::default(),
            tile_rects: Default::default(),
            clipboard_shared: false,
            open_with: Vec::new(),
            templates: Vec::new(),
        };
        f.load(dir, select, cx);
        f.watch_places(cx);
        f
    }

    /// Lists `dir` on a background thread; the newest request wins. `select` names an entry to
    /// select once listed (the folder we came out of, going up).
    fn load(&mut self, dir: PathBuf, select: Option<PathBuf>, cx: &mut Context<Self>) {
        let same = dir == self.dir;
        if same && self.searching() {
            // A file operation while results are shown: search again rather than list.
            self.run_search(cx);
            return;
        }
        self.generation += 1;
        self.live_generation.store(self.generation, Ordering::Relaxed);
        let generation = self.generation;
        let hidden = self.show_hidden;
        let sort = self.sort;
        if !same {
            self.dir = dir.clone();
            self.entries.clear();
            self.sel.clear();
            self.renaming = None;
            self.empty_armed = false;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.watch(&dir, cx);
            self.thumb_queue.clear();
            self.thumbs.clear();
            self.search = None;
            self.goto = None;
            self.save_settings();
        }
        let started = Instant::now();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let listing = cx
                .background_executor()
                .spawn(async move {
                    model::list(&dir, hidden).map(|mut v| {
                        model::sort(&mut v, sort);
                        v
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let mut keep: Vec<PathBuf> = if same {
                    this.sel.set.iter().filter_map(|&i| this.entries.get(i)).map(|e| e.path.clone()).collect()
                } else {
                    Vec::new()
                };
                match listing {
                    Ok(v) => {
                        this.entries = v;
                        this.error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e.to_string());
                    }
                }
                if std::env::var_os("LUMEN_FILES_TRACE").is_some() {
                    eprintln!("lumen-files: listed {} entries in {:?}", this.entries.len(), started.elapsed());
                }
                this.sel.clear();
                let made = std::mem::take(&mut this.pending_select);
                if !made.is_empty() {
                    keep = made;
                }
                for p in keep.iter().chain(select.iter()) {
                    if let Some(i) = this.entries.iter().position(|e| &e.path == p) {
                        this.sel.toggle(i);
                        this.reveal(i);
                    }
                }
                this.loading = None;
                if this.renaming.as_ref().is_some_and(|r| !this.entries.iter().any(|e| e.path == r.path)) {
                    this.renaming = None;
                }
                if let Some(p) = this.rename_after_load.take() {
                    if let Some(i) = this.entries.iter().position(|e| e.path == p) {
                        this.sel.only(i);
                        this.reveal(i);
                        this.start_rename(i, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The thumbnail of entry `i` if made; otherwise asks for it (from the visible rows, so
    /// what is on screen comes first).
    pub fn thumb(&mut self, i: usize, cx: &mut Context<Self>) -> Option<PathBuf> {
        let e = self.entries.get(i)?;
        match self.thumbs.get(&e.path) {
            Some((m, t)) if *m == e.modified => return t.clone(),
            _ => {}
        }
        if !thumbs::wanted(&e.path, e.is_dir, e.size) {
            return None;
        }
        self.thumbs.insert(e.path.clone(), (e.modified, None));
        self.thumb_queue.push((e.path.clone(), e.modified));
        while self.thumb_workers < 2 {
            self.thumb_workers += 1;
            cx.spawn(async move |this, cx| {
                loop {
                    let Ok(Some((path, mtime))) = this.update(cx, |t, _| t.thumb_queue.pop()) else { break };
                    let p = path.clone();
                    let made = cx.background_executor().spawn(async move { thumbs::get(&p, mtime) }).await;
                    let alive = this.update(cx, |t, cx| {
                        if made.is_some() {
                            if let Some(slot) = t.thumbs.get_mut(&path).filter(|s| s.0 == mtime) {
                                slot.1 = made;
                                cx.notify();
                            }
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
                let _ = this.update(cx, |t, _| t.thumb_workers -= 1);
            })
            .detach();
        }
        None
    }

    /// Watches `dir`; changes made elsewhere reload it (debounced, keeping the selection).
    fn watch(&mut self, dir: &std::path::Path, cx: &mut Context<Self>) {
        use futures::StreamExt;
        use notify::Watcher;
        self.watcher = None;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let Ok(mut w) = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            if ev.is_ok_and(|e| !e.kind.is_access()) {
                let _ = tx.unbounded_send(());
            }
        }) else {
            return;
        };
        if w.watch(dir, notify::RecursiveMode::NonRecursive).is_err() {
            return;
        }
        self.watcher = Some(w);
        let watched = dir.to_path_buf();
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                // Let a burst (a copy, an extraction) settle.
                cx.background_executor().timer(Duration::from_millis(200)).await;
                while rx.try_recv().is_ok() {}
                let alive = this.update(cx, |this, cx| {
                    if this.dir == watched && this.renaming.is_none() && !this.searching() {
                        this.reload(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Re-reads the sidebar places every few seconds (drives come and go).
    fn watch_places(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let places = cx.background_executor().spawn(async { model::places() }).await;
            let alive = this.update(cx, |this, cx| {
                if this.places != places {
                    this.places = places;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    /// Opens a sidebar place; a drive that is not mounted is mounted first (udisksctl).
    pub fn open_place(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(place) = self.places.get(i).cloned() else { return };
        if let Some(path) = place.path {
            self.go(path, cx);
            return;
        }
        let Some(dev) = place.device else { return };
        self.error = None;
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { std::process::Command::new("udisksctl").args(["mount", "-b", &dev]).output() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.places = model::places();
                match out {
                    // "Mounted /dev/x at /run/media/user/Label"
                    Ok(o) if o.status.success() => {
                        let text = String::from_utf8_lossy(&o.stdout);
                        if let Some(at) = text.split(" at ").nth(1) {
                            this.go(PathBuf::from(at.trim().trim_end_matches('.')), cx);
                        }
                    }
                    Ok(o) => this.error = Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Unmounts a drive (udisksctl); leaves it first if the window is inside.
    pub fn eject_place(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(place) = self.places.get(i).cloned() else { return };
        let (Some(dev), Some(mount)) = (place.device, place.path) else { return };
        if self.dir.starts_with(&mount) {
            if let Some(home) = dirs::home_dir() {
                self.go(home, cx);
            }
        }
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { std::process::Command::new("udisksctl").args(["unmount", "-b", &dev]).output() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(o) = &out {
                    if !o.status.success() {
                        this.error = Some(String::from_utf8_lossy(&o.stderr).trim().to_string());
                    }
                }
                this.places = model::places();
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if dir == self.dir {
            return;
        }
        self.back.push(self.dir.clone());
        self.forward.clear();
        self.load(dir, None, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let d = self.dir.clone();
        self.load(d, None, cx);
    }

    fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let selected: Vec<PathBuf> = self.selected_entries().map(|e| e.path.clone()).collect();
        self.sort = if self.sort.key == key {
            Sort { key, ascending: !self.sort.ascending }
        } else {
            Sort { key, ascending: key == SortKey::Name || key == SortKey::Kind }
        };
        model::sort(&mut self.entries, self.sort);
        self.save_settings();
        self.sel.clear();
        for p in selected {
            if let Some(i) = self.entries.iter().position(|e| e.path == p) {
                self.sel.toggle(i);
            }
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.save_settings();
        if let Some(c) = self.sel.cursor {
            self.reveal(c);
        }
        cx.notify();
    }

    fn save_settings(&self) {
        settings::save(&settings::Settings {
            mode: self.mode,
            sort: self.sort,
            hidden: self.show_hidden,
            size: self.win_size,
            last_dir: Some(self.dir.clone()).filter(|d| !d.as_os_str().is_empty()),
        });
    }

    /// The window was resized: remember it once it settles.
    pub fn resized(&mut self, w: f32, h: f32, cx: &mut Context<Self>) {
        if (w, h) == self.win_size {
            return;
        }
        self.win_size = (w, h);
        if !self.save_pending {
            self.save_pending = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                let _ = this.update(cx, |this, _| {
                    this.save_pending = false;
                    this.save_settings();
                });
            })
            .detach();
        }
    }

    fn selected_entries(&self) -> impl Iterator<Item = &Entry> {
        self.sel.set.iter().filter_map(|&i| self.entries.get(i))
    }

    /// Scrolls the entry into view.
    fn reveal(&self, i: usize) {
        let row = match self.mode {
            ViewMode::Icons => i / self.cols.max(1),
            ViewMode::List => i,
        };
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    /// Opens what is selected: a folder is entered, files go to their default app.
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let picked: Vec<Entry> = self.selected_entries().cloned().collect();
        if let Some(d) = picked.iter().find(|e| e.is_dir) {
            let p = d.path.clone();
            self.go(p, cx);
            return;
        }
        // Archives unpack beside themselves (Finder, Nautilus); the rest go to their app.
        let (unpack, open): (Vec<Entry>, Vec<Entry>) = picked.into_iter().partition(|e| archive::opens_by_extracting(&e.path));
        for e in open {
            spawn_detached("xdg-open", &e.path);
        }
        if !unpack.is_empty() {
            self.extract(unpack.into_iter().map(|e| e.path).collect(), cx);
        }
    }

    pub fn click(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        if self.renaming.as_ref().is_some_and(|r| Some(&r.path) == self.entries.get(i).map(|e| &e.path)) {
            return; // a click into the name field being edited
        }
        self.commit_rename(cx);
        self.notice = None;
        let m = ev.modifiers();
        if ev.click_count() >= 2 && !m.control && !m.shift {
            self.sel.only(i);
            self.open_selected(cx);
        } else if m.control {
            self.sel.toggle(i);
        } else if m.shift {
            self.sel.extend_to(i);
        } else {
            self.sel.only(i);
        }
        cx.notify();
    }

    fn step(&mut self, dx: isize, dy: isize, extend: bool, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let delta = match self.mode {
            ViewMode::Icons => dx + dy * self.cols as isize,
            ViewMode::List if dy != 0 => dy,
            ViewMode::List => return,
        };
        if let Some(i) = self.sel.step(delta, self.entries.len(), extend) {
            self.reveal(i);
            cx.notify();
        }
    }

    // ── Actions ──────────────────────────────────────────────────────────────────────────
    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        self.open_selected(cx);
    }
    fn on_parent(&mut self, _: &Parent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.dir.parent().map(PathBuf::from) else { return };
        let came_from = self.dir.clone();
        self.back.push(self.dir.clone());
        self.forward.clear();
        self.load(parent, Some(came_from), cx);
    }
    fn on_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.back.pop() {
            let came_from = self.dir.clone();
            self.forward.push(came_from.clone());
            self.load(d, Some(came_from), cx);
        }
    }
    fn on_forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.forward.pop() {
            self.back.push(self.dir.clone());
            self.load(d, None, cx);
        }
    }
    fn on_toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.save_settings();
        self.reload(cx);
    }
    fn on_icon_view(&mut self, _: &IconView, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::Icons, cx);
    }
    fn on_list_view(&mut self, _: &ListView, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::List, cx);
    }
    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.sel.all(self.entries.len());
        cx.notify();
    }
    fn on_deselect(&mut self, _: &Deselect, _: &mut Window, cx: &mut Context<Self>) {
        if self.quicklook.take().is_some() {
            cx.notify();
            return;
        }
        self.sel.clear();
        cx.notify();
    }
    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.step(0, -1, false, cx);
    }
    fn on_down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.step(0, 1, false, cx);
    }
    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, 0, false, cx);
    }
    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, 0, false, cx);
    }
    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(0, -1, true, cx);
    }
    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(0, 1, true, cx);
    }
    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, 0, true, cx);
    }
    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, 0, true, cx);
    }
    fn on_close(&mut self, _: &Close, window: &mut Window, _: &mut Context<Self>) {
        window.remove_window();
    }

    /// Type-to-select: letters typed within a second of each other pick the first name that
    /// starts with them.
    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return; // typing into a field
        }
        let m = ev.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        if ev.keystroke.key == "space" && !m.shift {
            self.toggle_quicklook(cx);
            return;
        }
        let Some(ch) = ev.keystroke.key_char.as_deref().filter(|c| c.chars().all(|c| !c.is_control() && c != ' ')) else {
            return;
        };
        if self.typeahead.1.elapsed() > Duration::from_secs(1) {
            self.typeahead.0.clear();
        }
        self.typeahead.0.push_str(&ch.to_lowercase());
        self.typeahead.1 = Instant::now();
        let prefix = self.typeahead.0.clone();
        if let Some(i) = self.entries.iter().position(|e| e.name.to_lowercase().starts_with(&prefix)) {
            self.sel.only(i);
            self.reveal(i);
            cx.notify();
        }
    }
}

// ── File operations ──────────────────────────────────────────────────────────────────────
impl Files {
    pub fn in_trash(&self) -> bool {
        self.dir == model::trash_dir()
    }

    /// Inline rename of entry `i`: a name field with the name's stem selected (Finder).
    fn start_rename(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i) else { return };
        let name = e.name.to_string();
        let stem = if e.is_dir { name.len() } else { ops::split_ext(&name).0.len() };
        let input = cx.new(|cx| {
            let mut t = TextInput::new(name.clone(), "", cx);
            t.select(0..stem, cx);
            t
        });
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.commit_rename(cx),
            InputEvent::Cancel => this.cancel_rename(cx),
            InputEvent::Changed => {}
        });
        self.focus_next = Some(input.read(cx).focus_handle(cx));
        self.renaming = Some(Renaming { path: e.path.clone(), input, _sub: sub });
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            self.focus_next = Some(self.focus.clone());
            cx.notify();
        }
    }

    pub fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.renaming.take() else { return };
        self.focus_next = Some(self.focus.clone());
        let name = r.input.read(cx).text().to_string();
        match ops::rename(&r.path, &name) {
            Ok(to) => {
                let d = self.dir.clone();
                self.load(d, Some(to), cx);
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
        cx.notify();
    }

    /// Runs a file operation on the background executor, then reloads selecting what it made.
    fn run_op(&mut self, what: String, op: impl FnOnce() -> std::io::Result<Vec<PathBuf>> + Send + 'static, cx: &mut Context<Self>) {
        self.busy = Some(what);
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                let made = match result {
                    Ok(made) => made,
                    Err(e) => {
                        this.notice = Some(e.to_string());
                        Vec::new()
                    }
                };
                let d = this.dir.clone();
                this.load(d, None, cx);
                // select what was made once listed
                if !made.is_empty() {
                    this.pending_select = made;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries().map(|e| e.path.clone()).collect()
    }

    pub fn on_rename(&mut self, _: &Rename, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(i), 1) = (self.sel.cursor.filter(|c| self.sel.contains(*c)), self.sel.len()) {
            if !self.in_trash() {
                self.start_rename(i, cx);
            }
        }
    }

    pub fn on_new_folder(&mut self, _: &NewFolder, _: &mut Window, cx: &mut Context<Self>) {
        if self.in_trash() {
            return;
        }
        match ops::new_folder(&self.dir) {
            Ok(p) => {
                self.rename_after_load = Some(p);
                self.reload(cx);
            }
            Err(e) => {
                self.notice = Some(e.to_string());
                cx.notify();
            }
        }
    }

    pub fn on_trash(&mut self, _: &MoveToTrash, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if self.in_trash() {
            self.notice = Some("Items in the Trash go with Empty Trash".into());
            cx.notify();
            return;
        }
        let n = paths.len();
        self.run_op(format!("Moving {n} item{} to the Trash…", plural(n)), move || ops::trash(&paths).map(|_| Vec::new()), cx);
    }

    fn copy_or_cut(&mut self, cut: bool, window: &Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        // Other apps get files (uri-list, GNOME's list, the image itself) and terminals the
        // quoted paths; without that clipboard, the paths as text.
        let shared = lumen_ui::clipboard::copy_files(window, &paths, cut);
        if !shared {
            let text: Vec<String> = paths.iter().map(|p| lumen_ui::clipboard::shell_quote(&p.to_string_lossy())).collect();
            cx.write_to_clipboard(ClipboardItem::new_string(text.join(" ")));
        }
        self.clipboard_shared = shared;
        let n = paths.len();
        self.notice = Some(format!("{n} item{} {}", plural(n), if cut { "cut" } else { "copied" }));
        self.clipboard = Some((paths, cut));
        cx.notify();
    }

    pub fn on_copy(&mut self, _: &CopyItems, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_or_cut(false, window, cx);
    }

    pub fn on_cut(&mut self, _: &CutItems, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_or_cut(true, window, cx);
    }

    pub fn on_paste(&mut self, _: &PasteItems, _: &mut Window, cx: &mut Context<Self>) {
        if self.in_trash() {
            return;
        }
        // Something copied elsewhere since: that, not our old copy.
        if self.clipboard_shared && !lumen_ui::clipboard::owns() {
            self.clipboard = None;
            self.clipboard_shared = false;
        }
        let (paths, cut) = match self.clipboard.clone() {
            Some(c) => c,
            None => {
                let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
                (ops::paths_from_text(&text), false)
            }
        };
        if paths.is_empty() {
            return;
        }
        if cut {
            self.clipboard = None;
        }
        let dir = self.dir.clone();
        let n = paths.len();
        let what = format!("{} {n} item{}…", if cut { "Moving" } else { "Copying" }, plural(n));
        self.run_op(what, move || ops::transfer(&paths, &dir, cut), cx);
    }

    pub fn on_duplicate(&mut self, _: &Duplicate, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() || self.in_trash() {
            return;
        }
        let dir = self.dir.clone();
        let n = paths.len();
        self.run_op(format!("Duplicating {n} item{}…", plural(n)), move || ops::transfer(&paths, &dir, false), cx);
    }

    pub fn empty_trash_clicked(&mut self, cx: &mut Context<Self>) {
        if !self.empty_armed {
            self.empty_armed = true;
            cx.notify();
            return;
        }
        self.empty_armed = false;
        self.run_op("Emptying the Trash…".into(), || ops::empty_trash().map(|_| Vec::new()), cx);
    }

    /// Moves focus where asked (from render, which has the window).
    pub fn apply_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.focus_next.take() {
            window.focus(&f, cx);
        }
    }
}

// ── Context menu ─────────────────────────────────────────────────────────────────────────
impl Files {
    /// Right-click on entry `i` (or on empty space): Finder's menu, on Lumen glass.
    pub fn context_menu(&mut self, i: Option<usize>, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use lumen_ui::menu::Item;
        self.commit_rename(cx);
        match i {
            Some(i) if !self.sel.contains(i) => self.sel.only(i),
            Some(_) => {}
            None => self.sel.clear(),
        }
        cx.notify();
        let n = self.sel.len();
        let trash = self.in_trash();
        let picked: Vec<Entry> = self.selected_entries().cloned().collect();
        let can_paste = self.clipboard.is_some() || cx.read_from_clipboard().and_then(|c| c.text()).is_some_and(|t| !ops::paths_from_text(&t).is_empty());
        let items = if n > 0 && trash {
            vec![
                Item::new("Put Back", PutBack),
                Item::new("Quick Look", QuickLook).key("Space").enabled(n == 1),
                Item::Separator,
                Item::new("Copy", CopyItems).key("Ctrl+C"),
                Item::new("Copy Path", CopyPath),
                Item::Separator,
                Item::new("Empty Trash…", EmptyTrash),
            ]
        } else if n > 0 {
            let first = &picked[0];
            let one = n == 1;
            let all_dirs = picked.iter().all(|e| e.is_dir);
            let any_dir = picked.iter().any(|e| e.is_dir);
            // Open With: apps for the first item's type (all files of one type, as Finder).
            let mime = apps::mime_of(&first.path, first.is_dir);
            let same_kind = picked.iter().all(|e| e.is_dir == first.is_dir && e.ext() == first.ext());
            self.open_with = if same_kind && !(any_dir && !one) { apps::for_mime(&mime) } else { Vec::new() };
            let mut with: Vec<Item> = self
                .open_with
                .iter()
                .enumerate()
                .map(|(k, a)| Item::new(if k == 0 { format!("{} (default)", a.name) } else { a.name.clone() }, OpenWithApp(k)))
                .collect();
            if with.len() > 1 {
                with.insert(1, Item::Separator);
            }
            let name = |e: &Entry| -> String {
                let s = e.name.to_string();
                if s.chars().count() > 28 { format!("{}…", s.chars().take(27).collect::<String>()) } else { s }
            };
            let compress_label = if one { format!("Compress “{}”", name(first)) } else { format!("Compress {n} Items") };
            let formats: Vec<Item> = archive::FORMATS.iter().enumerate().map(|(k, (label, _))| Item::new(*label, Compress(k))).collect();
            let extractable = picked.iter().all(|e| !e.is_dir && archive::can_extract(&e.path));
            let image = one && !first.is_dir && thumbs::in_process(&first.ext());
            let mut v = vec![
                Item::new("Open", Open).key("Enter"),
                Item::sub("Open With", with),
                Item::new("Quick Look", QuickLook).key("Space"),
                Item::Separator,
            ];
            if extractable {
                v.push(Item::new(if one { "Extract Here".to_string() } else { format!("Extract {n} Archives Here") }, ExtractHere));
            }
            v.extend([
                Item::sub(compress_label, formats),
                Item::Separator,
                Item::new("Rename…", Rename).key("F2").enabled(one),
                Item::new("Duplicate", Duplicate).key("Ctrl+D"),
                Item::new("Make Alias", MakeAlias),
                Item::new("Move to Trash", MoveToTrash).key("Delete"),
                Item::Separator,
                Item::new("Copy", CopyItems).key("Ctrl+C"),
                Item::new("Cut", CutItems).key("Ctrl+X"),
            ]);
            if one && first.is_dir {
                v.push(Item::new("Paste Into Folder", PasteInto).enabled(can_paste));
            }
            v.push(Item::new(if one { "Copy Path" } else { "Copy Paths" }, CopyPath));
            v.push(Item::Separator);
            if self.searching() && one {
                v.push(Item::new("Show in Enclosing Folder", ShowEnclosing));
            }
            if image {
                v.push(Item::new("Set as Wallpaper", SetWallpaper));
            }
            if one && all_dirs {
                v.push(Item::new("Add to Sidebar", AddToSidebar).enabled(!model::is_bookmarked(&self.places, &first.path)));
            }
            if one && all_dirs {
                v.push(Item::new("Open in Terminal", OpenTerminal));
            }
            if matches!(v.last(), Some(Item::Separator)) {
                v.pop();
            }
            v
        } else if trash {
            vec![Item::new("Empty Trash…", EmptyTrash).enabled(!self.entries.is_empty())]
        } else {
            self.templates = std::iter::once(None).chain(templates().into_iter().map(Some)).collect();
            let docs: Vec<Item> = self
                .templates
                .iter()
                .enumerate()
                .map(|(k, t)| match t {
                    None => Item::new("Empty File", NewDocument(k)),
                    Some(p) => Item::new(archive::stem(p), NewDocument(k)),
                })
                .collect();
            let docs = if docs.len() > 1 {
                let mut d = docs;
                d.insert(1, Item::Separator);
                d
            } else {
                docs
            };
            let k = self.sort.key;
            let sort = vec![
                Item::new("Name", SortBy(0)).checked(k == SortKey::Name),
                Item::new("Date Modified", SortBy(1)).checked(k == SortKey::Modified),
                Item::new("Size", SortBy(2)).checked(k == SortKey::Size),
                Item::new("Kind", SortBy(3)).checked(k == SortKey::Kind),
                Item::Separator,
                Item::new("Ascending", SortAscending).checked(self.sort.ascending),
                Item::new("Descending", SortDescending).checked(!self.sort.ascending),
            ];
            vec![
                Item::new("New Folder", NewFolder).key("Ctrl+Shift+N"),
                Item::sub("New Document", docs),
                Item::new("Paste", PasteItems).key("Ctrl+V").enabled(can_paste),
                Item::Separator,
                Item::new("as Icons", IconView).key("Ctrl+1").checked(self.mode == ViewMode::Icons),
                Item::new("as List", ListView).key("Ctrl+2").checked(self.mode == ViewMode::List),
                Item::sub("Sort By", sort),
                Item::new("Show Hidden Files", ToggleHidden).key("Ctrl+H").checked(self.show_hidden),
                Item::Separator,
                Item::new("Select All", SelectAll).key("Ctrl+A").enabled(!self.entries.is_empty()),
                Item::new("Copy Path", CopyPath),
                Item::new("Add to Sidebar", AddToSidebar).enabled(!model::is_bookmarked(&self.places, &self.dir)),
                Item::new("Open in Terminal", OpenTerminal),
            ]
        };
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// Test hook (headless has no input): LUMEN_FILES_MENU="X,Y[,NAME]" right-clicks at X,Y
    /// once the folder is listed, on the entry NAME if given (else empty space). With
    /// LUMEN_UI_MENU_SUB=ROW lumen-ui then opens that row's submenu.
    fn test_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if DONE.with(|d| d.get()) || self.entries.is_empty() {
            return;
        }
        let Ok(spec) = std::env::var("LUMEN_FILES_MENU") else {
            DONE.with(|d| d.set(true));
            return;
        };
        DONE.with(|d| d.set(true));
        let mut parts = spec.splitn(3, ',');
        let (Some(x), Some(y)) = (parts.next().and_then(|v| v.parse::<f32>().ok()), parts.next().and_then(|v| v.parse::<f32>().ok())) else { return };
        let i = parts.next().and_then(|n| self.entries.iter().position(|e| e.name.as_ref() == n));
        let at = gpui::point(gpui::px(x), gpui::px(y));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update_in(cx, |this, window, cx| this.context_menu(i, at, window, cx));
        })
        .detach();
    }

    /// Unpacks archives next to themselves, one after the other.
    fn extract(&mut self, archives: Vec<PathBuf>, cx: &mut Context<Self>) {
        let n = archives.len();
        let what = if n == 1 {
            format!("Extracting “{}”…", archives[0].file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
        } else {
            format!("Extracting {n} archives…")
        };
        self.run_op(what, move || {
            let mut made = Vec::new();
            for a in &archives {
                let dest = a.parent().unwrap_or(std::path::Path::new("/"));
                made.push(archive::extract(a, dest)?);
            }
            Ok(made)
        }, cx);
    }

    pub fn on_extract(&mut self, _: &ExtractHere, _: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.selected_entries().filter(|e| !e.is_dir && archive::can_extract(&e.path)).map(|e| e.path.clone()).collect();
        if !paths.is_empty() {
            self.extract(paths, cx);
        }
    }

    pub fn on_compress(&mut self, a: &Compress, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        let Some((_, suffix)) = archive::FORMATS.get(a.0) else { return };
        if paths.is_empty() || self.in_trash() {
            return;
        }
        let dest = paths[0].parent().map(PathBuf::from).unwrap_or_else(|| self.dir.clone());
        let n = paths.len();
        let what = if n == 1 {
            format!("Compressing “{}”…", paths[0].file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
        } else {
            format!("Compressing {n} items…")
        };
        self.run_op(what, move || archive::compress(&paths, &dest, suffix).map(|p| vec![p]), cx);
    }

    pub fn on_open_with(&mut self, a: &OpenWithApp, _: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.open_with.get(a.0).cloned() else { return };
        let paths = self.selected_paths();
        if let Err(e) = apps::launch(&app, &paths) {
            self.notice = Some(format!("Couldn't start {}: {e}", app.name));
            cx.notify();
        }
    }

    pub fn on_quicklook(&mut self, _: &QuickLook, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_quicklook(cx);
    }

    /// Finder's alias = a symlink "name alias" beside the original.
    pub fn on_make_alias(&mut self, _: &MakeAlias, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() || self.in_trash() {
            return;
        }
        self.run_op("Making aliases…".into(), move || {
            let mut made = Vec::new();
            for p in &paths {
                let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { continue };
                let name = name.to_string_lossy();
                let (stem, ext) = if p.is_dir() { (name.as_ref(), "") } else { ops::split_ext(&name) };
                let to = ops::free_name(dir, &format!("{stem} alias{ext}"));
                std::os::unix::fs::symlink(p, &to)?;
                made.push(to);
            }
            Ok(made)
        }, cx);
    }

    pub fn on_paste_into(&mut self, _: &PasteInto, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.selected_entries().find(|e| e.is_dir).map(|e| e.path.clone()) else { return };
        // Paste with the folder as the open one, then back.
        let here = std::mem::replace(&mut self.dir, target);
        self.on_paste(&PasteItems, window, cx);
        self.dir = here;
    }

    pub fn on_sort_by(&mut self, a: &SortBy, _: &mut Window, cx: &mut Context<Self>) {
        let key = [SortKey::Name, SortKey::Modified, SortKey::Size, SortKey::Kind][a.0.min(3)];
        if key != self.sort.key {
            self.set_sort(key, cx);
        }
    }

    pub fn on_sort_ascending(&mut self, _: &SortAscending, _: &mut Window, cx: &mut Context<Self>) {
        if !self.sort.ascending {
            self.set_sort(self.sort.key, cx);
        }
    }

    pub fn on_sort_descending(&mut self, _: &SortDescending, _: &mut Window, cx: &mut Context<Self>) {
        if self.sort.ascending {
            self.set_sort(self.sort.key, cx);
        }
    }

    pub fn on_new_document(&mut self, a: &NewDocument, _: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.templates.get(a.0).cloned() else { return };
        if self.in_trash() {
            return;
        }
        let made = match &t {
            None => {
                let p = ops::free_name(&self.dir, "untitled");
                std::fs::File::create_new(&p).map(|_| p)
            }
            Some(src) => {
                let name = src.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "untitled".into());
                let p = ops::free_name(&self.dir, &name);
                std::fs::copy(src, &p).map(|_| p)
            }
        };
        match made {
            Ok(p) => {
                self.rename_after_load = Some(p);
                self.reload(cx);
            }
            Err(e) => {
                self.notice = Some(e.to_string());
                cx.notify();
            }
        }
    }

    pub fn on_add_to_sidebar(&mut self, _: &AddToSidebar, _: &mut Window, cx: &mut Context<Self>) {
        let dir = self.selected_entries().find(|e| e.is_dir).map(|e| e.path.clone()).unwrap_or_else(|| self.dir.clone());
        match model::add_bookmark(&dir) {
            Ok(()) => {
                self.places = model::places();
                self.notice = Some(format!("“{}” added to the sidebar", dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| dir.display().to_string())));
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
        cx.notify();
    }

    /// GNOME's wallpaper keys (Lumen follows them with `wallpaper = gnome`).
    pub fn on_set_wallpaper(&mut self, _: &SetWallpaper, _: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_entries().next().map(|e| e.path.clone()) else { return };
        let uri = format!("file://{}", p.display());
        let ok = ["picture-uri", "picture-uri-dark"].iter().all(|k| {
            std::process::Command::new("gsettings").args(["set", "org.gnome.desktop.background", k, &uri]).status().is_ok_and(|s| s.success())
        });
        self.notice = Some(if ok { "Wallpaper set".into() } else { "Couldn't set the wallpaper".into() });
        cx.notify();
    }

    pub fn on_show_enclosing(&mut self, _: &ShowEnclosing, _: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_entries().next().map(|e| e.path.clone()) else { return };
        let Some(dir) = p.parent().map(PathBuf::from) else { return };
        self.end_search(cx);
        self.back.push(std::mem::take(&mut self.dir));
        self.forward.clear();
        self.load(dir, Some(p), cx);
    }

    pub fn on_copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let mut paths: Vec<String> = self.selected_paths().iter().map(|p| p.display().to_string()).collect();
        if paths.is_empty() {
            paths.push(self.dir.display().to_string()); // on empty space: the open folder
        }
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
            self.notice = Some(if paths.len() == 1 { "Path copied".into() } else { format!("{} paths copied", paths.len()) });
            cx.notify();
        }
    }

    /// A terminal in the selected folder (or the open one): $TERMINAL, else the first found.
    pub fn on_open_terminal(&mut self, _: &OpenTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let dir = self.selected_entries().find(|e| e.is_dir).map(|e| e.path.clone()).unwrap_or_else(|| self.dir.clone());
        let candidates: Vec<String> = std::env::var("TERMINAL").ok().into_iter().chain(["alacritty", "kitty", "foot", "ptyxis", "gnome-terminal", "konsole", "xterm"].map(String::from)).collect();
        let started = candidates.iter().any(|t| {
            std::process::Command::new(t).current_dir(&dir).spawn().map(|mut c| {
                std::thread::spawn(move || {
                    let _ = c.wait();
                });
            }).is_ok()
        });
        if !started {
            self.notice = Some("No terminal found (set $TERMINAL)".into());
            cx.notify();
        }
    }

    pub fn on_put_back(&mut self, _: &PutBack, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() || !self.in_trash() {
            return;
        }
        let n = paths.len();
        self.run_op(format!("Putting back {n} item{}…", plural(n)), move || ops::put_back(&paths).map(|_| Vec::new()), cx);
    }

    pub fn on_empty_trash(&mut self, _: &EmptyTrash, _: &mut Window, cx: &mut Context<Self>) {
        // From the menu: the toolbar button's second step (asks once more there).
        if !self.in_trash() {
            return;
        }
        self.empty_armed = true;
        self.notice = Some("Click “Empty Trash? Click again” to remove everything for good".into());
        cx.notify();
    }
}

// ── Quick Look ───────────────────────────────────────────────────────────────────────────
impl Files {
    pub fn toggle_quicklook(&mut self, cx: &mut Context<Self>) {
        if self.quicklook.take().is_none() {
            self.sync_quicklook(cx);
        }
        cx.notify();
    }

    /// While open, the preview follows the selection (arrow keys page through the folder).
    pub fn sync_quicklook(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.sel.cursor.and_then(|c| self.entries.get(c)).cloned() else {
            self.quicklook = None;
            return;
        };
        if self.quicklook.as_ref().is_some_and(|q| q.path == e.path) {
            return;
        }
        self.quicklook = Some(quicklook::QuickLook { path: e.path.clone(), preview: None });
        cx.spawn(async move |this, cx| {
            let path = e.path.clone();
            let preview = cx.background_executor().spawn(async move { quicklook::load(&e) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(q) = this.quicklook.as_mut().filter(|q| q.path == path) {
                    q.preview = Some(preview);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

// ── Search and Go to Folder ──────────────────────────────────────────────────────────────
impl Files {
    /// Results are shown instead of the folder.
    pub fn searching(&self) -> bool {
        self.search.as_ref().is_some_and(|s| !s.query.trim().is_empty())
    }

    pub fn on_find(&mut self, _: &Find, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_rename(cx);
        if let Some(s) = &self.search {
            self.focus_next = Some(s.input.read(cx).focus_handle(cx));
            cx.notify();
            return;
        }
        let input = cx.new(|cx| TextInput::new("", "Search", cx).bare());
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Changed => {
                let q = input.read(cx).text().to_string();
                if let Some(s) = &mut this.search {
                    s.query = q;
                }
                this.run_search(cx);
            }
            // Enter: on to the results, first one selected.
            InputEvent::Submit => {
                if this.sel.len() == 0 && !this.entries.is_empty() {
                    this.sel.only(0);
                }
                this.focus_next = Some(this.focus.clone());
                cx.notify();
            }
            InputEvent::Cancel => this.end_search(cx),
        });
        self.focus_next = Some(input.read(cx).focus_handle(cx));
        self.search = Some(Search { input, query: String::new(), running: false, _sub: sub });
        cx.notify();
    }

    /// Back to the folder.
    pub fn end_search(&mut self, cx: &mut Context<Self>) {
        let had = self.searching();
        let keep: Vec<PathBuf> = self.selected_entries().map(|e| e.path.clone()).collect();
        self.search = None;
        self.focus_next = Some(self.focus.clone());
        if had {
            // Something picked among the results: its folder, with it selected.
            match keep.as_slice() {
                [one] if one.parent().is_some_and(|p| p != self.dir) => {
                    let parent = one.parent().unwrap().to_path_buf();
                    self.back.push(self.dir.clone());
                    self.forward.clear();
                    self.load(parent, Some(one.clone()), cx);
                }
                _ => {
                    let d = self.dir.clone();
                    self.load(d, keep.into_iter().next(), cx);
                }
            }
        }
        cx.notify();
    }

    /// (Re)starts the search for the current query, a moment after typing pauses.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.search else { return };
        let query = s.query.trim().to_string();
        self.generation += 1;
        self.live_generation.store(self.generation, Ordering::Relaxed);
        let generation = self.generation;
        if query.is_empty() {
            s.running = false;
            let d = self.dir.clone();
            self.load(d, None, cx);
            return;
        }
        s.running = true;
        let (root, hidden, sort) = (self.dir.clone(), self.show_hidden, self.sort);
        let live = self.live_generation.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if live.load(Ordering::Relaxed) != generation {
                return;
            }
            let found = cx
                .background_executor()
                .spawn(async move {
                    let mut v = model::search(&root, &query, hidden, || live.load(Ordering::Relaxed) != generation);
                    model::sort(&mut v, sort);
                    v
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.entries = found;
                this.error = None;
                this.sel.clear();
                this.loading = None;
                if let Some(s) = &mut this.search {
                    s.running = false;
                }
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn on_goto(&mut self, _: &GoToFolder, _: &mut Window, cx: &mut Context<Self>) {
        let shown = match dirs::home_dir().and_then(|h| self.dir.strip_prefix(&h).ok().map(PathBuf::from)) {
            Some(rest) if rest.as_os_str().is_empty() => "~/".to_string(),
            Some(rest) => format!("~/{}/", rest.display()),
            None => format!("{}/", self.dir.display()).replace("//", "/"),
        };
        let input = cx.new(|cx| {
            let mut t = TextInput::new(shown.clone(), "Go to folder", cx);
            t.select(0..shown.len(), cx);
            t
        });
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                this.goto_path(&text, cx);
            }
            InputEvent::Cancel => {
                this.goto = None;
                this.focus_next = Some(this.focus.clone());
                cx.notify();
            }
            InputEvent::Changed => {}
        });
        self.focus_next = Some(input.read(cx).focus_handle(cx));
        self.goto = Some(GoTo { input, _sub: sub });
        cx.notify();
    }

    fn goto_path(&mut self, text: &str, cx: &mut Context<Self>) {
        let p = expand_path(text.trim(), &self.dir);
        self.goto = None;
        self.focus_next = Some(self.focus.clone());
        if p.is_dir() {
            self.go(p, cx);
        } else if p.exists() {
            // A file: its folder, with it selected.
            if let Some(parent) = p.parent().map(PathBuf::from) {
                self.back.push(self.dir.clone());
                self.forward.clear();
                self.load(parent, Some(p), cx);
            }
        } else {
            self.notice = Some(format!("No folder “{}”", text.trim()));
        }
        cx.notify();
    }
}

/// `~`, `~/x`, absolute, or relative to `base`; `file://` accepted.
pub fn expand_path(text: &str, base: &std::path::Path) -> PathBuf {
    let text = text.strip_prefix("file://").map(model::percent_decode).unwrap_or_else(|| text.to_string());
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let p = if text == "~" {
        home
    } else if let Some(rest) = text.strip_prefix("~/") {
        home.join(rest)
    } else {
        base.join(&text)
    };
    // Lexically tidy `.`/`..` so the path bar shows a clean path.
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// New Document's templates: the files in the user's Templates folder (Nautilus).
fn templates() -> Vec<PathBuf> {
    let Some(dir) = dirs::template_dir().filter(|t| Some(t) != dirs::home_dir().as_ref()) else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect())
        .unwrap_or_default();
    v.sort();
    v.truncate(20);
    v
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub fn spawn_detached(program: &str, arg: &std::path::Path) {
    if let Ok(mut c) = std::process::Command::new(program).arg(arg).spawn() {
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

fn bind_keys(cx: &mut App) {
    let c = Some("Files");
    cx.bind_keys([
        KeyBinding::new("enter", Open, c),
        KeyBinding::new("ctrl-f", Find, c),
        KeyBinding::new("ctrl-l", GoToFolder, c),
        KeyBinding::new("ctrl-o", Open, c),
        KeyBinding::new("alt-down", Open, c),
        KeyBinding::new("backspace", Parent, c),
        KeyBinding::new("alt-up", Parent, c),
        KeyBinding::new("alt-left", Back, c),
        KeyBinding::new("ctrl-[", Back, c),
        KeyBinding::new("alt-right", Forward, c),
        KeyBinding::new("ctrl-]", Forward, c),
        KeyBinding::new("ctrl-h", ToggleHidden, c),
        KeyBinding::new("ctrl-1", IconView, c),
        KeyBinding::new("ctrl-2", ListView, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("escape", Deselect, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("ctrl-w", Close, c),
        KeyBinding::new("f2", Rename, c),
        KeyBinding::new("ctrl-shift-n", NewFolder, c),
        KeyBinding::new("delete", MoveToTrash, c),
        KeyBinding::new("ctrl-c", CopyItems, c),
        KeyBinding::new("ctrl-x", CutItems, c),
        KeyBinding::new("ctrl-v", PasteItems, c),
        KeyBinding::new("ctrl-d", Duplicate, c),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
}

fn main() {
    // lumen-files [FOLDER | file://URI] | --select PATH (open PATH's folder with it selected)
    let args: Vec<String> = std::env::args().skip(1).collect();
    let clean = |a: &str| PathBuf::from(a.strip_prefix("file://").unwrap_or(a));
    let (start, select) = match args.as_slice() {
        [flag, p, ..] if flag == "--select" => {
            let p = clean(p);
            (p.parent().map(PathBuf::from), Some(p))
        }
        [p, ..] => (Some(clean(p)).filter(|p| p.is_dir()), None),
        [] => (None, None),
    };
    let saved = settings::load();
    let start = start
        .or_else(|| saved.last_dir.clone().filter(|d| d.is_dir()))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));
    let (w, h) = saved.size;
    lumen_ui::app::application().run(move |cx: &mut App| {
        bind_keys(cx);
        lumen_ui::app::init(cx);
        lumen_ui::input::bind_keys(cx);
        lumen_ui::menu::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let options = lumen_ui::app::window_options("dev.lumen.Files", w, h, cx);
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                lumen_ui::app::watch_appearance(window);
                let f = Files::new(start.clone(), select.clone(), cx);
                window.focus(&f.focus, cx);
                cx.observe_window_bounds(window, |this: &mut Files, window, cx| {
                    let s = window.window_bounds().get_bounds().size;
                    if !window.is_maximized() && !window.is_fullscreen() {
                        this.resized(f32::from(s.width), f32::from(s.height), cx);
                    }
                })
                .detach();
                f
            })
        })
        .detach();
        cx.activate(true);
    });
}
