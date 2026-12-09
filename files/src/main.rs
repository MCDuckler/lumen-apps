//! Lumen Files: a Finder-style file browser on GPUI.
//!
//! The look and window frame come from lumen-ui, shared by all Lumen apps.
//! Plan: ../plans/files.md.

mod icons;
mod model;
mod selection;
mod settings;
mod view;

use gpui::{
    actions, prelude::*, App, ClickEvent, Context, FocusHandle, KeyBinding, KeyDownEvent,
    ScrollStrategy, Task, UniformListScrollHandle, Window,
};
use model::{Entry, Place, Sort, SortKey};
use selection::Selection;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

actions!(
    files,
    [
        Open, Parent, Back, Forward, ToggleHidden, IconView, ListView, SelectAll, Deselect, Up,
        Down, Left, Right, SelectUp, SelectDown, SelectLeft, SelectRight, Close, Quit
    ]
);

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
        };
        f.load(dir, select, cx);
        f.watch_places(cx);
        f
    }

    /// Lists `dir` on a background thread; the newest request wins. `select` names an entry to
    /// select once listed (the folder we came out of, going up).
    fn load(&mut self, dir: PathBuf, select: Option<PathBuf>, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let same = dir == self.dir;
        let hidden = self.show_hidden;
        let sort = self.sort;
        if !same {
            self.dir = dir.clone();
            self.entries.clear();
            self.sel.clear();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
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
                let keep: Vec<PathBuf> = if same {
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
                this.sel.clear();
                for p in keep.iter().chain(select.iter()) {
                    if let Some(i) = this.entries.iter().position(|e| &e.path == p) {
                        this.sel.toggle(i);
                        this.reveal(i);
                    }
                }
                this.loading = None;
                cx.notify();
            });
        }));
        cx.notify();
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
        settings::save(&settings::Settings { mode: self.mode, sort: self.sort, hidden: self.show_hidden });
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
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let picked: Vec<Entry> = self.selected_entries().cloned().collect();
        if let Some(d) = picked.iter().find(|e| e.is_dir) {
            let p = d.path.clone();
            self.go(p, cx);
            return;
        }
        for e in picked {
            spawn_detached("xdg-open", &e.path);
        }
    }

    pub fn click(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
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
    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = ev.keystroke.modifiers;
        if m.control || m.alt || m.platform {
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
    let start = start.or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
    lumen_ui::app::application().run(move |cx: &mut App| {
        bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let options = lumen_ui::app::window_options("dev.lumen.Files", 1000., 640., cx);
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let f = Files::new(start.clone(), select.clone(), cx);
                window.focus(&f.focus, cx);
                f
            })
        })
        .detach();
        cx.activate(true);
    });
}
