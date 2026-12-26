//! A one-line text field (rename, go to folder, search, passwords), grown from GPUI's input
//! example (Apache-2.0): IME, selection by keys and mouse, words, undo, clipboard, a context
//! menu, a blinking caret, scrolling when the text is longer than the field. Enter and Escape
//! emit [`InputEvent`]s. Register the keys once with [`bind_keys`]. What edits do to the text
//! is in [`crate::edit`].

use crate::{
    controls::symbol,
    edit::{self, Kind, Line},
    menu,
    theme::*,
};
use gpui::{
    actions, div, fill, point, prelude::*, px, relative, rgb, rgba, size, App, Bounds, BoxShadow,
    ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, ShapedLine, SharedString, Style, Task, TextRun,
    UTF16Selection, UnderlineStyle, Window,
};
use std::{
    cell::Cell,
    ops::Range,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// The text field's keys (context "TextInput", above the app's own).
pub fn bind_keys(cx: &mut App) {
    // GNOME's caret and paste settings, ready before the first field is.
    std::thread::spawn(prefs);
    let c = Some("TextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
        KeyBinding::new("ctrl-delete", DeleteWordRight, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("ctrl-a", SelectAll, c),
        KeyBinding::new("ctrl-v", Paste, c),
        KeyBinding::new("shift-insert", Paste, c),
        KeyBinding::new("ctrl-c", Copy, c),
        KeyBinding::new("ctrl-insert", Copy, c),
        KeyBinding::new("ctrl-x", Cut, c),
        KeyBinding::new("ctrl-z", Undo, c),
        KeyBinding::new("ctrl-shift-z", Redo, c),
        KeyBinding::new("ctrl-y", Redo, c),
        KeyBinding::new("tab", NextField, c),
        KeyBinding::new("shift-tab", PreviousField, c),
        KeyBinding::new("enter", Submit, c),
        KeyBinding::new("escape", Cancel, c),
    ]);
}

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteSelection,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        NextField,
        PreviousField,
        Submit,
        Cancel,
    ]
);

/// How the desktop wants carets and middle clicks (GNOME's settings; its defaults elsewhere).
struct Prefs {
    /// Half a blink; None: carets stay on.
    blink: Option<Duration>,
    /// Blinking ends after this long without a key.
    blink_for: Duration,
    /// A middle click pastes the primary selection.
    primary_paste: bool,
}

fn prefs() -> &'static Prefs {
    static PREFS: OnceLock<Prefs> = OnceLock::new();
    PREFS.get_or_init(|| {
        let out = if cfg!(target_os = "linux") {
            std::process::Command::new("gsettings").args(["list-recursively", "org.gnome.desktop.interface"]).output().ok()
        } else {
            None
        };
        parse_prefs(&out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
    })
}

/// From `gsettings list-recursively` lines ("org.gnome.desktop.interface cursor-blink true").
fn parse_prefs(list: &str) -> Prefs {
    let get = |key: &str| list.lines().find_map(|l| l.split_once(' ')?.1.strip_prefix(key)?.strip_prefix(' ')).map(str::trim);
    let num = |key: &str, default: u64| get(key).and_then(|v| v.parse().ok()).unwrap_or(default);
    Prefs {
        blink: (get("cursor-blink") != Some("false")).then(|| Duration::from_millis(num("cursor-blink-time", 1200).max(200) / 2)),
        blink_for: Duration::from_secs(num("cursor-blink-timeout", 10)),
        primary_paste: get("gtk-enable-primary-paste") == Some("true"),
    }
}

thread_local! {
    /// The focus is moving by Tab: the field it reaches selects its text.
    static TABBED: Cell<bool> = const { Cell::new(false) };
}

/// What a drag of the mouse selects by.
#[derive(Clone)]
enum Drag {
    Characters,
    /// Whole words, from the one double-clicked.
    Words(Range<usize>),
}

/// A one-line text field.
pub struct TextInput {
    focus_handle: FocusHandle,
    line: Line,
    placeholder: SharedString,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled to the left.
    scroll: Pixels,
    drag: Option<Drag>,
    /// The pointer's x in the drag, and the task that scrolls while it is past an edge.
    drag_x: Pixels,
    drag_task: Option<Task<()>>,
    /// Focused in an active window, as last drawn.
    live: bool,
    /// Its context menu took the window's keyboard, which Lumen gives back with the next key
    /// only: until then (or the blinking ends) the field still counts as live.
    held: bool,
    /// The window was active, as last drawn.
    active: bool,
    caret_on: bool,
    blink_task: Option<Task<()>>,
    bare: bool,
    /// Larger text: the one field of a palette.
    large: bool,
    /// A clear button while there is text.
    search: bool,
    /// Tab goes from and to this field.
    tab: bool,
    /// A password: shown as dots, never copied.
    secret: bool,
    /// The password is shown for now (the eye button).
    revealed: bool,
}

/// What a [`TextInput`] tells its owner (subscribe with `cx.subscribe`).
#[derive(Clone, Debug)]
pub enum InputEvent {
    /// Enter.
    Submit,
    /// Escape.
    Cancel,
    /// The text changed.
    Changed,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(text: impl Into<SharedString>, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        TextInput {
            focus_handle: cx.focus_handle(),
            line: Line::new(text.into()),
            placeholder: placeholder.into(),
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll: px(0.),
            drag: None,
            drag_x: px(0.),
            drag_task: None,
            live: false,
            held: false,
            active: false,
            caret_on: true,
            blink_task: None,
            bare: false,
            large: false,
            search: false,
            tab: false,
            secret: false,
            revealed: false,
        }
    }

    /// No box of its own: for a field that sits in a capsule (the toolbar search).
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Larger text, for the one field a palette is about.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    /// A search field: a button clears it while there is text.
    pub fn search(mut self) -> Self {
        self.search = true;
        self
    }

    /// One of a form's fields: Tab and Shift+Tab go between them.
    pub fn tab(mut self) -> Self {
        self.tab = true;
        self.focus_handle = self.focus_handle.clone().tab_index(0).tab_stop(true);
        self
    }

    /// A password field: its text shown as dots, until its eye button is pressed.
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self.line.history = false;
        self
    }

    pub fn text(&self) -> SharedString {
        self.line.text().clone()
    }

    /// Replaces the text (the caret at its end), telling the owner it changed.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.line.reset(text.into());
        self.marked_range = None;
        self.revealed = false;
        cx.emit(InputEvent::Changed);
        self.wake_caret(cx);
    }

    /// Selects the byte range (clamped), e.g. a file name's stem for renaming.
    pub fn select(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.line.select(range, false);
        self.wake_caret(cx);
    }

    fn masked(&self) -> bool {
        self.secret && !self.revealed
    }

    // ── The caret ────────────────────────────────────────────────────────────────────────

    /// Shows the caret and starts its blinking over: after every key and click.
    fn wake_caret(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        self.blink_task = match (self.live, prefs().blink) {
            (true, Some(half)) => Some(cx.spawn(async move |this, cx| {
                let start = Instant::now();
                loop {
                    cx.background_executor().timer(half).await;
                    let done = this.update(cx, |t, cx| {
                        // It stops lit.
                        let done = start.elapsed() >= prefs().blink_for;
                        t.caret_on = done || !t.caret_on;
                        t.held &= !done;
                        cx.notify();
                        done
                    });
                    if done.unwrap_or(true) {
                        break;
                    }
                }
            })),
            _ => None,
        };
        cx.notify();
    }

    /// Follows the focus (called while drawing: owners make fields without a window at hand).
    fn follow_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window);
        let active = window.is_window_active();
        let returned = active && !std::mem::replace(&mut self.active, active);
        self.held &= focused && !returned;
        let live = focused && (active || menu::is_open() || self.held);
        if live == self.live {
            return;
        }
        self.live = live;
        if live {
            if TABBED.take() {
                self.line.select(0..self.line.text().len(), false);
            }
            self.wake_caret(cx);
        } else {
            self.blink_task = None;
        }
    }

    // ── Keys ─────────────────────────────────────────────────────────────────────────────

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Submit);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Cancel);
    }

    fn next_field(&mut self, _: &NextField, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_by_tab(true, window, cx);
    }

    fn previous_field(&mut self, _: &PreviousField, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_by_tab(false, window, cx);
    }

    fn leave_by_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tab {
            return cx.propagate();
        }
        if forward { window.focus_next(cx) } else { window.focus_prev(cx) }
        TABBED.set(!self.focus_handle.is_focused(window));
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.line.selection();
        let to = if s.is_empty() { edit::prev(self.line.text(), s.start) } else { s.start };
        self.move_to(to, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.line.selection();
        let to = if s.is_empty() { edit::next(self.line.text(), s.end) } else { s.end };
        self.move_to(to, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(edit::prev(self.line.text(), self.line.caret()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(edit::next(self.line.text(), self.line.caret()), window, cx);
    }

    /// Where the word to the left starts. A password doesn't tell where its words are.
    fn left_word(&self) -> usize {
        if self.masked() { 0 } else { edit::word_left(self.line.text(), self.line.caret()) }
    }

    fn right_word(&self) -> usize {
        let text = self.line.text();
        if self.masked() { text.len() } else { edit::word_right(text, self.line.caret()) }
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.left_word(), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.right_word(), window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.left_word(), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.right_word(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.line.text().len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line.text().len(), window, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line.text().len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(edit::prev(self.line.text(), self.line.caret()), Kind::Delete, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(edit::next(self.line.text(), self.line.caret()), Kind::Delete, window, cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.left_word(), Kind::Other, window, cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(self.right_word(), Kind::Other, window, cx);
    }

    fn delete_selection(&mut self, _: &DeleteSelection, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(self.line.selection(), "", Kind::Other, window, cx);
    }

    /// Deletes the selection, or without one from the caret to `to`.
    fn delete_to(&mut self, to: usize, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.line.selection();
        if !s.is_empty() {
            return self.edit(s, "", Kind::Other, window, cx);
        }
        if to == s.start {
            return window.play_system_bell();
        }
        self.edit(to.min(s.start)..to.max(s.start), "", kind, window, cx);
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.line.undo() {
            self.changed(window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.line.redo() {
            self.changed(window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert(&text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // A password stays in its field.
        if !self.secret && !self.line.selection().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.line.selected().to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.line.selection().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.line.selected().to_string()));
            self.edit(self.line.selection(), "", Kind::Other, window, cx);
        }
    }

    /// Pasted text, in place of the selection.
    fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(self.line.selection(), &edit::one_line(text), Kind::Other, window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(0..self.line.text().len(), "", Kind::Other, window, cx);
        window.focus(&self.focus_handle, cx);
    }

    fn edit(&mut self, range: Range<usize>, new: &str, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.line.replace(range, new, kind);
        self.changed(window, cx);
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Changed);
        self.wake_caret(cx);
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.line.move_to(offset);
        self.selection_changed(window, cx);
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.line.extend_to(offset);
        self.selection_changed(window, cx);
    }

    fn selection_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus_handle);
        self.wake_caret(cx);
    }

    // ── The mouse ────────────────────────────────────────────────────────────────────────

    /// Takes the focus on a press. A press in a field that has it is the field's alone: what
    /// lies under it (a file's tile) must not open or be dragged.
    fn pressed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if menu::is_open() {
            menu::close(cx);
        }
        if self.focus_handle.is_focused(window) {
            cx.stop_propagation();
        } else {
            window.focus(&self.focus_handle, cx);
        }
        window.prevent_default();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pressed(window, cx);
        window.request_virtual_keyboard();
        self.drag_x = event.position.x;
        let at = self.index_at(event.position.x);
        match event.click_count {
            1 if event.modifiers.shift => {
                self.drag = Some(Drag::Characters);
                self.select_to(at, window, cx);
            }
            1 => {
                self.drag = Some(Drag::Characters);
                self.move_to(at, window, cx);
            }
            2 if !self.masked() => {
                let word = edit::word_at(self.line.text(), self.character_at(event.position.x));
                self.line.select(word.clone(), false);
                self.drag = Some(Drag::Words(word));
                self.selection_changed(window, cx);
            }
            _ => {
                self.drag = None;
                self.select_all(&SelectAll, window, cx);
            }
        }
    }

    fn on_middle_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !prefs().primary_paste {
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            self.pressed(window, cx);
            self.line.move_to(self.index_at(event.position.x));
            self.insert(&text, window, cx);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (event, window, cx);
    }

    fn on_right_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pressed(window, cx);
        cx.stop_propagation();
        // Outside the selection the caret goes where the click is.
        let at = self.index_at(event.position.x);
        let s = self.line.selection();
        if !(s.start..=s.end).contains(&at) {
            self.move_to(at, window, cx);
        }
        let some = !self.line.selection().is_empty();
        let paste = cx.read_from_clipboard().and_then(|item| item.text()).is_some_and(|t| !t.is_empty());
        let items = vec![
            menu::Item::new("Undo", Undo).key("Ctrl+Z").enabled(self.line.can_undo()),
            menu::Item::new("Redo", Redo).key("Ctrl+Shift+Z").enabled(self.line.can_redo()),
            menu::Item::Separator,
            menu::Item::new("Cut", Cut).key("Ctrl+X").enabled(some && !self.secret),
            menu::Item::new("Copy", Copy).key("Ctrl+C").enabled(some && !self.secret),
            menu::Item::new("Paste", Paste).key("Ctrl+V").enabled(paste),
            menu::Item::new("Delete", DeleteSelection).enabled(some),
            menu::Item::Separator,
            menu::Item::new("Select All", SelectAll).key("Ctrl+A").enabled(!self.line.text().is_empty()),
        ];
        menu::open(window, event.position, items, cx);
        self.held = true;
    }

    /// The pointer moved with the button down, anywhere in the window.
    fn on_drag(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        if x == self.drag_x {
            return;
        }
        self.drag_x = x;
        self.drag_select(window, cx);
        let outside = self.last_bounds.is_some_and(|b| x < b.left() || x > b.right());
        if !outside {
            self.drag_task = None;
        } else if self.drag_task.is_none() {
            // Held past an edge the text scrolls on, faster the farther out.
            self.drag_task = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if this.update_in(cx, |t, window, cx| t.drag_select(window, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn drag_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = (self.line.selection(), self.line.reversed());
        match self.drag.clone() {
            Some(Drag::Characters) => self.line.extend_to(self.index_at(self.drag_x)),
            Some(Drag::Words(first)) => {
                let word = edit::word_at(self.line.text(), self.character_at(self.drag_x));
                self.line.select(first.start.min(word.start)..first.end.max(word.end), word.start < first.start);
            }
            None => {}
        }
        if before != (self.line.selection(), self.line.reversed()) {
            self.selection_changed(window, cx);
        }
    }

    fn end_drag(&mut self, _cx: &mut Context<Self>) {
        self.drag = None;
        self.drag_task = None;
        #[cfg(target_os = "linux")]
        if !self.secret && !self.line.selection().is_empty() {
            _cx.write_to_primary(ClipboardItem::new_string(self.line.selected().to_string()));
        }
    }

    // ── Where things are ─────────────────────────────────────────────────────────────────

    /// The caret place nearest to `x` (window coordinates).
    fn index_at(&self, x: Pixels) -> usize {
        self.locate(x, |line, x| line.closest_index_for_x(x))
    }

    /// The character under `x`.
    fn character_at(&self, x: Pixels) -> usize {
        self.locate(x, |line, x| line.index_for_x(x).unwrap_or(line.text.len()))
    }

    fn locate(&self, x: Pixels, find: impl Fn(&ShapedLine, Pixels) -> usize) -> usize {
        match (&self.last_bounds, &self.last_layout) {
            (Some(b), Some(line)) if !self.line.text().is_empty() => self.from_shown(find(line, x - b.left() + self.scroll)),
            _ => 0,
        }
    }

    /// An offset of the text in what is shown of it (a password's dots), and back.
    fn to_shown(&self, at: usize) -> usize {
        if self.masked() { edit::to_mask(self.line.text(), at) } else { at }
    }

    fn from_shown(&self, at: usize) -> usize {
        if self.masked() { edit::from_mask(self.line.text(), at) } else { at.min(self.line.text().len()) }
    }

    /// The text as drawn. Always one line: GPUI cannot shape a break.
    fn shown(&self) -> SharedString {
        let text = self.line.text();
        if self.masked() {
            edit::mask(text).into()
        } else if text.contains(['\n', '\r', '\t']) {
            // Same length, so offsets hold.
            text.replace(['\n', '\r', '\t'], " ").into()
        } else {
            text.clone()
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.line.text().chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.line.text().chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        // Input methods don't get to read a password.
        if self.secret {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.line.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.line.selection()),
            reversed: self.line.reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.line.select(self.range_from_utf16(&range_utf16), false);
        self.selection_changed(window, cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.line.text().encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        // The composed text stands: what comes next is another undo step.
        self.line.select(self.line.selection(), self.line.reversed());
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = if self.marked_range.is_some() { Kind::Commit } else { Kind::Type };
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.line.selection());
        self.edit(range, new_text, kind, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.line.selection());

        self.line.replace(range.clone(), new_text, Kind::Compose);
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        if let Some(selected) = new_selected_range_utf16 {
            self.line.select_composing(self.range_from_utf16(
                &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                    ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
            ));
        }
        self.changed(window, cx);
        self.marked_range = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.shown() {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let x = |at| bounds.left() + last_layout.x_for_index(self.to_shown(at)) - self.scroll;
        Some(Bounds::from_corners(point(x(range.start), bounds.top()), point(x(range.end), bounds.bottom())))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        (self.last_layout.as_ref()?.text == self.shown()).then(|| self.offset_to_utf16(self.index_at(point.x)))
    }
}

/// The caret's width.
const CARET_W: Pixels = px(1.5);

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let style = window.text_style();
        let (display_text, text_color) = if input.line.text().is_empty() {
            let hint = input.placeholder.replace(['\n', '\r', '\t'], " ");
            (SharedString::from(hint), Hsla::from(rgb(pal().text_dim)))
        } else {
            (input.shown(), style.color)
        };
        let selection = input.line.selection();
        let (selection, caret) = (input.to_shown(selection.start)..input.to_shown(selection.end), input.to_shown(input.line.caret()));
        let marked_range = input.marked_range.as_ref().map(|r| input.to_shown(r.start)..input.to_shown(r.end));
        let (focused, live, caret_on, scroll) = (input.focus_handle.is_focused(window), input.live, input.caret_on, input.scroll);

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = marked_range {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        // Scrolled just so far that the caret shows; back to the start without the focus.
        let caret_x = line.x_for_index(caret);
        let scroll = if focused {
            let most = (line.width() + CARET_W - bounds.size.width).max(px(0.));
            scroll.max(caret_x + CARET_W - bounds.size.width).min(caret_x).min(most).max(px(0.))
        } else {
            px(0.)
        };
        self.input.update(cx, |input, _| input.scroll = scroll);

        let left = bounds.left() - scroll;
        let (selection, cursor) = if !focused {
            (None, None)
        } else if selection.is_empty() {
            let h = px(16.).min(bounds.size.height);
            let at = point(left + caret_x, bounds.top() + (bounds.size.height - h) / 2.);
            let caret = fill(Bounds::new(at, size(CARET_W, h)), rgb(pal().accent)).corner_radii(CARET_W / 2.);
            (None, (live && caret_on).then_some(caret))
        } else {
            let color = match (live, pal().dark) {
                (true, _) => pal().accent_text_sel,
                (false, true) => 0xffffff33,
                (false, false) => 0x00000026,
            };
            let area = Bounds::from_corners(
                point(left + line.x_for_index(selection.start), bounds.top()),
                point(left + line.x_for_index(selection.end), bounds.bottom()),
            );
            (Some(fill(area, rgba(color)).corner_radii(px(2.))), None)
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let line = prepaint.line.take().unwrap();
        let origin = bounds.origin - point(self.input.read(cx).scroll, px(0.));
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            let _ = line.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        });

        // A drag goes on outside the field.
        if self.input.read(cx).drag.is_some() {
            let input = self.input.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    input.update(cx, |t, cx| match ev.pressed_button {
                        Some(MouseButton::Left) => t.on_drag(ev.position.x, window, cx),
                        _ => t.end_drag(cx),
                    });
                }
            });
            let input = self.input.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    input.update(cx, |t, cx| t.end_drag(cx));
                }
            });
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window, cx);
        let ring = self.live;
        let button = if self.secret {
            Some(if self.revealed { "view-conceal" } else { "view-reveal" })
        } else {
            (self.search && !self.line.text().is_empty()).then_some("window-close")
        };
        div()
            .flex()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_selection))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::next_field))
            .on_action(cx.listener(Self::previous_field))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .h(px(if self.large { 28. } else { 22. }))
            .items_center()
            .when(!self.bare, |d| {
                d.px(px(6.))
                    .rounded(px(5.))
                    .bg(rgb(pal().field_bg))
                    .border_1()
                    .border_color(if ring { rgba(pal().accent_ring) } else { rgba(pal().hairline) })
                    .when(ring, |d| {
                        let soft = Hsla::from(rgba(pal().accent_ring)).opacity(0.25);
                        d.shadow(vec![BoxShadow::new(px(0.), px(0.), soft).spread_radius(px(2.5))])
                    })
            })
            .text_size(px(if self.large { 18. } else { 13. }))
            .line_height(px(if self.large { 24. } else { 18. }))
            .text_color(rgb(pal().text))
            .child(div().flex_1().min_w_0().child(TextElement { input: cx.entity() }))
            .children(button.map(|name| {
                div()
                    .id(("input-button", cx.entity_id()))
                    .flex_none()
                    .ml(px(4.))
                    .p(px(2.))
                    .rounded_full()
                    .cursor_default()
                    .hover(|d| d.bg(rgba(pal().hover)))
                    .child(symbol(name, 12., pal().text_dim))
                    // Not a click into the text.
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|t, _, window, cx| {
                        if t.secret {
                            t.revealed = !t.revealed;
                            cx.notify();
                        } else {
                            t.clear(window, cx);
                        }
                    }))
            }))
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_settings() {
        let p = parse_prefs(
            "org.gnome.desktop.interface cursor-blink true\norg.gnome.desktop.interface cursor-blink-time 1000\norg.gnome.desktop.interface cursor-blink-timeout 5\norg.gnome.desktop.interface gtk-enable-primary-paste true\n",
        );
        assert_eq!((p.blink, p.blink_for, p.primary_paste), (Some(Duration::from_millis(500)), Duration::from_secs(5), true));
        assert_eq!(parse_prefs("org.gnome.desktop.interface cursor-blink false").blink, None);
        let none = parse_prefs("");
        assert_eq!((none.blink, none.primary_paste), (Some(Duration::from_millis(600)), false));
    }
}
