//! Context menus: a native popup window (xdg_popup, anchored to the parent and grabbing input)
//! on Lumen's slab glass, frosted from the window under it, as GTK popovers are. Items dispatch
//! the app's own actions to the parent window, so menu and shortcuts stay one thing.
//! Submenus cascade as child popups (macOS): hover or Right opens, Left or Escape goes back.

use crate::{glass, theme::*};
use gpui::{
    actions, div, point, popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*, px, rgb, rgba, size, Action, AnyWindowHandle, App, Bounds, Context, FocusHandle,
    KeyBinding, Pixels, Point, SharedString, Task, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};
use lumen_motion::{presets, Spring};
use std::{cell::RefCell, time::Instant};

actions!(lumen_menu, [MenuUp, MenuDown, MenuLeft, MenuRight, MenuConfirm, MenuDismiss]);

pub enum Item {
    Action { label: SharedString, shortcut: Option<SharedString>, action: Box<dyn Action>, enabled: bool, checked: bool },
    /// A row that opens a nested menu beside it.
    Submenu { label: SharedString, items: Vec<Item>, enabled: bool },
    Separator,
}

impl Clone for Item {
    fn clone(&self) -> Item {
        match self {
            Item::Action { label, shortcut, action, enabled, checked } => Item::Action {
                label: label.clone(),
                shortcut: shortcut.clone(),
                action: action.boxed_clone(),
                enabled: *enabled,
                checked: *checked,
            },
            Item::Submenu { label, items, enabled } => Item::Submenu { label: label.clone(), items: items.clone(), enabled: *enabled },
            Item::Separator => Item::Separator,
        }
    }
}

impl Item {
    /// A submenu row; disabled when it has nothing in it.
    pub fn sub(label: impl Into<SharedString>, items: Vec<Item>) -> Item {
        let enabled = items.iter().any(|i| !matches!(i, Item::Separator));
        Item::Submenu { label: label.into(), items, enabled }
    }
    pub fn new(label: impl Into<SharedString>, action: impl Action) -> Item {
        Item::Action { label: label.into(), shortcut: None, action: Box::new(action), enabled: true, checked: false }
    }
    /// The key shown on the right ("F2", "Ctrl+D").
    pub fn key(mut self, k: &str) -> Item {
        if let Item::Action { shortcut, .. } = &mut self {
            *shortcut = Some(k.to_string().into());
        }
        self
    }
    pub fn enabled(mut self, on: bool) -> Item {
        match &mut self {
            Item::Action { enabled, .. } => *enabled = on,
            Item::Submenu { enabled, .. } => *enabled &= on,
            Item::Separator => {}
        }
        self
    }
    pub fn checked(mut self, on: bool) -> Item {
        if let Item::Action { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }
}

const ROW_H: f32 = 24.;
const SEP_H: f32 = 9.;
const PAD: f32 = 5.;
const RADIUS: f32 = 12.;
/// Hover this long on a submenu row to open it (and off it to close the open one).
const SUB_DELAY_MS: u64 = 160;

thread_local! {
    /// The open menu windows, the root first, each later one a child of the one before.
    static OPEN: RefCell<Vec<AnyWindowHandle>> = const { RefCell::new(Vec::new()) };
}

pub fn bind_keys(cx: &mut App) {
    let c = Some("Menu");
    cx.bind_keys([
        KeyBinding::new("up", MenuUp, c),
        KeyBinding::new("down", MenuDown, c),
        KeyBinding::new("left", MenuLeft, c),
        KeyBinding::new("right", MenuRight, c),
        KeyBinding::new("enter", MenuConfirm, c),
        KeyBinding::new("space", MenuConfirm, c),
        KeyBinding::new("escape", MenuDismiss, c),
    ]);
}

/// Closes the open menu, if any (call on clicks inside the app: the grab only covers others).
pub fn close(cx: &mut App) {
    close_above(0, cx);
}

/// Removes the menu windows from `depth` up, the innermost first (xdg_popups must go in
/// reverse order, or the compositor ends the connection).
fn close_above(depth: usize, cx: &mut App) {
    let gone: Vec<AnyWindowHandle> = OPEN.with(|o| {
        let mut o = o.borrow_mut();
        let keep = depth.min(o.len());
        o.split_off(keep)
    });
    for h in gone.into_iter().rev() {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
}

pub fn is_open() -> bool {
    OPEN.with(|o| !o.borrow().is_empty())
}

/// Width and height a list of items needs (logical px).
fn measure(items: &[Item]) -> (f32, f32) {
    let longest = items
        .iter()
        .filter_map(|i| match i {
            Item::Action { label, shortcut, .. } => Some(label.chars().count() + shortcut.as_ref().map_or(0, |s| s.chars().count() + 4)),
            Item::Submenu { label, .. } => Some(label.chars().count() + 4),
            Item::Separator => None,
        })
        .max()
        .unwrap_or(10);
    let w = (longest as f32 * 7.2 + 56.).clamp(180., 380.);
    let h = items.iter().map(|i| if matches!(i, Item::Separator) { SEP_H } else { ROW_H }).sum::<f32>() + PAD * 2.;
    (w, h)
}

/// Opens a menu at `at` (parent window coordinates). Call from the mouse-down handler that
/// opens it: the input grab needs the button still pressed.
pub fn open(parent: &Window, at: Point<Pixels>, items: Vec<Item>, cx: &mut App) {
    close(cx);
    let root = parent.window_handle();
    let anchor = PopupOptions {
        parent: root,
        anchor_rect: Bounds::new(at, size(px(1.), px(1.))),
        anchor: PopupAnchor::TopLeft,
        gravity: PopupGravity::BottomRight,
        constraint_adjustment: PopupConstraintAdjustment::FLIP_X
            | PopupConstraintAdjustment::FLIP_Y
            | PopupConstraintAdjustment::SLIDE_X
            | PopupConstraintAdjustment::SLIDE_Y,
        offset: point(px(0.), px(0.)),
        grab: true,
    };
    open_level(anchor, items, root, None, false, cx);
}

/// Opens one menu window (the root or a submenu) and records it on the stack.
fn open_level(popup: PopupOptions, items: Vec<Item>, root: AnyWindowHandle, parent: Option<(WindowHandle<Menu>, usize)>, keyboard: bool, cx: &mut App) {
    let (w, h) = measure(&items);
    let depth = parent.map_or(0, |_| OPEN.with(|o| o.borrow().len()));
    let options = WindowOptions {
        kind: WindowKind::AnchoredPopup(popup),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(w), px(h))))),
        window_background: WindowBackgroundAppearance::Transparent,
        focus: true,
        show: true,
        ..crate::app::paced(Default::default())
    };
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let mut m = Menu {
                items,
                hovered: None,
                focus: cx.focus_handle(),
                root,
                parent,
                depth,
                child: None,
                opening: None,
                want: None,
                timer: None,
                size: (w, h),
                open: Spring { target: 1.0, ..Spring::new(0.0, presets::MORPH) },
                hot_y: None,
                hot_a: Spring::new(0.0, presets::FADE),
                last: None,
            };
            // Opened from the keyboard: the first item is picked, as on macOS.
            if keyboard {
                m.hovered = (0..m.items.len()).find(|&i| m.enabled(i));
            }
            // Test hook (no input headless): open this row's submenu at once.
            if depth == 0 {
                if let Some(row) = std::env::var("LUMEN_UI_MENU_SUB").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&r| m.is_sub(r)) {
                    m.hovered = Some(row);
                    m.want = Some(row);
                }
            }
            window.focus(&m.focus, cx);
            m
        })
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = opening.await {
            let any: AnyWindowHandle = handle.into();
            let still_wanted = cx.update(|cx| match parent {
                None => true,
                // The parent closed or moved on while this one opened: drop it.
                Some((p, i)) => p.read_with(cx, |m, _| m.opening == Some(i)).unwrap_or(false),
            });
            if !still_wanted {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                return;
            }
            OPEN.with(|o| {
                let mut o = o.borrow_mut();
                o.truncate(depth);
                o.push(any);
            });
            if let Some((p, i)) = parent {
                let _ = p.update(cx, |m, _, cx| {
                    m.child = Some((i, handle));
                    m.opening = None;
                    cx.notify();
                });
            }
        }
    })
    .detach();
}

struct Menu {
    items: Vec<Item>,
    hovered: Option<usize>,
    focus: FocusHandle,
    /// The app window the actions go to.
    root: AnyWindowHandle,
    /// The menu this one is a submenu of, and the row it hangs off.
    parent: Option<(WindowHandle<Menu>, usize)>,
    /// Place on the OPEN stack.
    depth: usize,
    /// The open submenu: its row and window.
    child: Option<(usize, WindowHandle<Menu>)>,
    /// The submenu whose window is being made.
    opening: Option<usize>,
    /// The hover timer asked for this row's submenu (render opens it: that needs the window).
    want: Option<usize>,
    /// Hover pause before a submenu opens or the open one closes.
    timer: Option<Task<()>>,
    /// The menu's full size (logical px).
    size: (f32, f32),
    /// Opening: 0 -> 1 (MORPH), the panel growing out of the anchor corner.
    open: Spring,
    /// The hover highlight's top (it slides between rows) and opacity.
    hot_y: Option<Spring>,
    hot_a: Spring,
    last: Option<Instant>,
}

impl Menu {
    /// Top of row `i` inside the list.
    fn row_y(&self, i: usize) -> f32 {
        PAD + self.items[..i].iter().map(|it| if matches!(it, Item::Separator) { SEP_H } else { ROW_H }).sum::<f32>()
    }

    /// Steps the springs; true while something moves.
    fn animate(&mut self) -> bool {
        let now = Instant::now();
        let dt = self.last.map_or(0.0, |l| (now - l).as_secs_f32());
        self.last = Some(now);
        let hot = self.hovered.filter(|&i| self.enabled(i));
        self.hot_a.target = hot.is_some() as u8 as f32;
        if let Some(i) = hot {
            let y = self.row_y(i);
            match &mut self.hot_y {
                // The first highlight appears in place; later ones slide.
                None => self.hot_y = Some(Spring::new(y, presets::HOVER)),
                Some(s) => s.target = y,
            }
        }
        let mut moving = false;
        for s in [Some(&mut self.open), Some(&mut self.hot_a), self.hot_y.as_mut()].into_iter().flatten() {
            s.step(dt);
            moving |= !s.settled();
        }
        moving
    }

    fn enabled(&self, i: usize) -> bool {
        matches!(self.items.get(i), Some(Item::Action { enabled: true, .. } | Item::Submenu { enabled: true, .. }))
    }

    fn is_sub(&self, i: usize) -> bool {
        matches!(self.items.get(i), Some(Item::Submenu { enabled: true, .. }))
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        let n = self.items.len() as isize;
        let mut i = self.hovered.map_or(if d > 0 { -1 } else { n }, |h| h as isize);
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if self.enabled(i as usize) {
                self.hovered = Some(i as usize);
                self.timer = None;
                if self.child.is_some_and(|c| c.0 != i as usize) {
                    self.close_child(cx);
                }
                cx.notify();
                return;
            }
        }
    }

    /// Closes the open submenu (and anything below it).
    fn close_child(&mut self, cx: &mut Context<Self>) {
        self.opening = None;
        if self.child.take().is_some() {
            let depth = self.depth + 1;
            cx.defer(move |cx| close_above(depth, cx));
        }
    }

    /// Opens row `i`'s submenu beside it.
    fn open_sub(&mut self, i: usize, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening == Some(i) {
            return;
        }
        if self.child.is_some_and(|c| c.0 == i) {
            if keyboard {
                // Already open (from hover): move into it.
                if let Some((_, h)) = self.child {
                    let _ = h.update(cx, |m, window, cx| {
                        if m.hovered.is_none() {
                            m.hovered = (0..m.items.len()).find(|&j| m.enabled(j));
                        }
                        window.focus(&m.focus, cx);
                        cx.notify();
                    });
                }
            }
            return;
        }
        self.close_child(cx);
        let Some(Item::Submenu { items, enabled: true, .. }) = self.items.get(i) else { return };
        let items = items.clone();
        let me: WindowHandle<Menu> = window.window_handle().downcast::<Menu>().expect("menu window");
        let popup = PopupOptions {
            parent: me.into(),
            // The row, so the submenu lines up beside it (or flips to the left side).
            anchor_rect: Bounds::new(point(px(PAD), px(self.row_y(i))), size(px(self.size.0 - 2. * PAD), px(ROW_H))),
            anchor: PopupAnchor::TopRight,
            gravity: PopupGravity::BottomRight,
            constraint_adjustment: PopupConstraintAdjustment::FLIP_X | PopupConstraintAdjustment::SLIDE_Y | PopupConstraintAdjustment::SLIDE_X,
            offset: point(px(PAD - 1.), px(-PAD)),
            grab: true,
        };
        let root = self.root;
        // Marks the row as wanted until the window exists (open_level checks it).
        self.opening = Some(i);
        cx.defer(move |cx| open_level(popup, items, root, Some((me, i)), keyboard, cx));
    }

    /// Hover moved to row `i` (None: off the rows).
    fn hover(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered == i {
            return;
        }
        self.hovered = i;
        cx.notify();
        let child_row = self.child.map(|c| c.0);
        let want_sub = i.filter(|&i| self.is_sub(i));
        self.timer = None;
        self.want = None;
        if want_sub.is_some() && want_sub == child_row {
            return; // back on the open one: keep it
        }
        if want_sub.is_none() && child_row.is_none() {
            return;
        }
        // Open the hovered submenu / close the open one after a short pause, so crossing other
        // rows on the way into a submenu does not snap it shut.
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(SUB_DELAY_MS)).await;
            let _ = this.update(cx, |this, cx| {
                if this.hovered != i {
                    return;
                }
                this.timer = None;
                match want_sub {
                    Some(row) => this.want = Some(row),
                    None => this.close_child(cx),
                }
                cx.notify();
            });
        });
        self.timer = Some(task);
    }

    /// The pointer is inside the open submenu: keep it, and its row lit.
    fn pointer_in_child(&mut self, cx: &mut Context<Self>) {
        if let Some((row, _)) = self.child {
            self.timer = None;
            if self.hovered != Some(row) {
                self.hovered = Some(row);
                cx.notify();
            }
        }
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.items.get(i) {
            Some(Item::Submenu { enabled: true, .. }) => self.open_sub(i, true, window, cx),
            Some(Item::Action { action, enabled: true, .. }) => {
                let action = action.boxed_clone();
                let root = self.root;
                cx.defer(move |cx| {
                    close(cx);
                    let _ = root.update(cx, |_, window, cx| window.dispatch_action(action, cx));
                });
            }
            _ => {}
        }
    }

    /// Escape / Left in a submenu: back to the parent; Escape in the root: close.
    fn back(&mut self, all: bool, cx: &mut Context<Self>) {
        let depth = if all { 0 } else { self.depth };
        let parent = self.parent;
        cx.defer(move |cx| {
            close_above(depth, cx);
            if let (false, Some((p, _))) = (all, parent) {
                let _ = p.update(cx, |m, window, cx| {
                    m.child = None;
                    window.focus(&m.focus, cx);
                    cx.notify();
                });
            }
        });
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A submenu asked to open by the hover timer (opening needs the window).
        if let Some(row) = self.want.take().filter(|&r| self.hovered == Some(r)) {
            self.open_sub(row, false, window, cx);
        }
        if self.animate() {
            window.request_animation_frame();
        }
        let t = self.open.value;
        let (w, h) = self.size;
        // Grows from 92 % (width) and 80 % (height) at the anchor corner, overshooting a hair.
        let (pw, ph) = (w * (0.92 + 0.08 * t), h * (0.80 + 0.20 * t));
        let mut list = div().flex().flex_col().p(px(PAD)).opacity(t.clamp(0.0, 1.0));
        let open_row = self.child.map(|c| c.0);
        for (i, item) in self.items.iter().enumerate() {
            list = list.child(match item {
                Item::Separator => div().h(px(SEP_H)).flex().items_center().px(px(8.)).child(div().h(px(1.)).w_full().bg(rgba(pal().separator))).into_any_element(),
                Item::Action { label, enabled, .. } | Item::Submenu { label, enabled, .. } => {
                    let hot = (self.hovered == Some(i) || open_row == Some(i)) && *enabled;
                    let (shortcut, checked, sub) = match item {
                        Item::Action { shortcut, checked, .. } => (shortcut.clone(), *checked, false),
                        _ => (None, false, true),
                    };
                    let dim = if hot { rgba(0xffffffcc) } else { rgba((pal().text << 8) | 0x66) };
                    div()
                        .id(i)
                        .h(px(ROW_H))
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .gap(px(6.))
                        .rounded(px(7.))
                        .text_size(px(13.))
                        .text_color(rgb(if *enabled { pal().text } else { pal().text_disabled }))
                        .child(div().w(px(12.)).text_size(px(11.)).child(if checked { "✓" } else { "" }))
                        .child(div().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone()))
                        .when_some(shortcut, |d, k| d.child(div().text_color(dim).child(k)))
                        .when(sub, |d| d.child(div().text_color(if *enabled { dim } else { rgb(pal().text_disabled).into() }).text_size(px(12.)).child("›")))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            this.hover(Some(i), cx);
                            if let Some((p, _)) = this.parent {
                                cx.defer(move |cx| {
                                    let _ = p.update(cx, |m, _, cx| m.pointer_in_child(cx));
                                });
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
                        .into_any_element()
                }
            });
        }
        let lit = open_row.or(self.hovered);
        let highlight = self.hot_y.as_ref().filter(|_| self.hot_a.value > 0.01 || open_row.is_some()).map(|y| {
            div()
                .absolute()
                .left(px(PAD))
                .top(px(y.value))
                .w(px(w - 2. * PAD))
                .h(px(ROW_H))
                .rounded(px(7.))
                .bg(rgb(pal().accent))
                .opacity(if open_row.is_some() && lit == open_row { 1.0 } else { self.hot_a.value.clamp(0.0, 1.0) } * t.clamp(0.0, 1.0))
        });
        let panel = div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(pw.min(w)))
            .h(px(ph.min(h)))
            .overflow_hidden()
            .rounded(px(RADIUS))
            // A light veil over the glass; the hairline is Lumen's rim.
            .bg(rgba(if glass::available() { pal().menu_glass } else { pal().menu_solid }))
            .child(glass::region_of(RADIUS, glass::Material::Slab))
            .children(highlight)
            .child(div().absolute().top_0().left_0().w(px(w)).child(list));
        div()
            .key_context("Menu")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &MenuDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &MenuRight, window, cx| {
                if let Some(i) = this.hovered.filter(|&i| this.is_sub(i)) {
                    this.open_sub(i, true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MenuLeft, _, cx| {
                if this.depth > 0 {
                    this.back(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MenuConfirm, window, cx| {
                if let Some(i) = this.hovered {
                    this.activate(i, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MenuDismiss, _, cx| {
                let all = this.depth == 0;
                this.back(all, cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // A click in a submenu lands in its own window, not here. A click in the parent
                // menu closes just this level; anywhere else everything.
                let depth = this.depth;
                let parent = this.parent;
                cx.defer(move |cx| {
                    close_above(depth, cx);
                    if let Some((p, _)) = parent {
                        let _ = p.update(cx, |m, _, cx| {
                            m.child = None;
                            cx.notify();
                        });
                    }
                });
            }))
            .relative()
            .size_full()
            .font_family(FONT)
            .child(panel)
            .child(glass::layer())
    }
}
