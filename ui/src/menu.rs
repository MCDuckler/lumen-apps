//! Context menus: a native popup window (xdg_popup, anchored to the parent and grabbing input)
//! on Lumen's slab glass, frosted from the window under it, as GTK popovers are. Items dispatch
//! the app's own actions to the parent window, so menu and shortcuts stay one thing.

use crate::{glass, theme::*};
use gpui::{
    actions, div, point, popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
    prelude::*, px, rgb, rgba, size, Action, AnyWindowHandle, App, Bounds, Context, FocusHandle,
    KeyBinding, Pixels, Point, SharedString, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions,
};
use lumen_motion::{presets, Spring};
use std::{cell::RefCell, time::Instant};

actions!(lumen_menu, [MenuUp, MenuDown, MenuConfirm, MenuDismiss]);

pub enum Item {
    Action { label: SharedString, shortcut: Option<SharedString>, action: Box<dyn Action>, enabled: bool, checked: bool },
    Separator,
}

impl Item {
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
        if let Item::Action { enabled, .. } = &mut self {
            *enabled = on;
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

thread_local! {
    static OPEN: RefCell<Option<AnyWindowHandle>> = const { RefCell::new(None) };
}

pub fn bind_keys(cx: &mut App) {
    let c = Some("Menu");
    cx.bind_keys([
        KeyBinding::new("up", MenuUp, c),
        KeyBinding::new("down", MenuDown, c),
        KeyBinding::new("enter", MenuConfirm, c),
        KeyBinding::new("escape", MenuDismiss, c),
    ]);
}

/// Closes the open menu, if any (call on clicks inside the app: the grab only covers others).
pub fn close(cx: &mut App) {
    if let Some(h) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = h.update(cx, |_, window, _| window.remove_window());
    }
}

pub fn is_open() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}

/// Opens a menu at `at` (parent window coordinates). Call from the mouse-down handler that
/// opens it: the input grab needs the button still pressed.
pub fn open(parent: &Window, at: Point<Pixels>, items: Vec<Item>, cx: &mut App) {
    close(cx);
    let longest = items
        .iter()
        .filter_map(|i| match i {
            Item::Action { label, shortcut, .. } => Some(label.len() + shortcut.as_ref().map_or(0, |s| s.len() + 4)),
            Item::Separator => None,
        })
        .max()
        .unwrap_or(10);
    let w = (longest as f32 * 7.2 + 56.).clamp(180., 360.);
    let h = items.iter().map(|i| if matches!(i, Item::Separator) { SEP_H } else { ROW_H }).sum::<f32>() + PAD * 2.;
    let parent_handle = parent.window_handle();
    let options = WindowOptions {
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent: parent_handle,
            anchor_rect: Bounds::new(at, size(px(1.), px(1.))),
            anchor: PopupAnchor::TopLeft,
            gravity: PopupGravity::BottomRight,
            constraint_adjustment: PopupConstraintAdjustment::FLIP_X
                | PopupConstraintAdjustment::FLIP_Y
                | PopupConstraintAdjustment::SLIDE_X
                | PopupConstraintAdjustment::SLIDE_Y,
            offset: point(px(0.), px(0.)),
            grab: true,
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(w), px(h))))),
        window_background: WindowBackgroundAppearance::Transparent,
        focus: true,
        show: true,
        ..crate::app::paced(Default::default())
    };
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let m = Menu {
                items,
                hovered: None,
                focus: cx.focus_handle(),
                parent: parent_handle,
                size: (w, h),
                open: Spring { target: 1.0, ..Spring::new(0.0, presets::MORPH) },
                hot_y: None,
                hot_a: Spring::new(0.0, presets::FADE),
                last: None,
            };
            window.focus(&m.focus, cx);
            m
        })
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = opening.await {
            let any: AnyWindowHandle = handle.into();
            OPEN.with(|o| *o.borrow_mut() = Some(any));
            let _ = cx.update(|_| ());
        }
    })
    .detach();
}

struct Menu {
    items: Vec<Item>,
    hovered: Option<usize>,
    focus: FocusHandle,
    parent: AnyWindowHandle,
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
        matches!(self.items.get(i), Some(Item::Action { enabled: true, .. }))
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        let n = self.items.len() as isize;
        let mut i = self.hovered.map_or(if d > 0 { -1 } else { n }, |h| h as isize);
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if self.enabled(i as usize) {
                self.hovered = Some(i as usize);
                cx.notify();
                return;
            }
        }
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Action { action, enabled: true, .. }) = self.items.get(i) else { return };
        let action = action.boxed_clone();
        let parent = self.parent;
        OPEN.with(|o| o.borrow_mut().take());
        window.remove_window();
        cx.defer(move |cx| {
            let _ = parent.update(cx, |_, window, cx| window.dispatch_action(action, cx));
        });
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.animate() {
            window.request_animation_frame();
        }
        let t = self.open.value;
        let (w, h) = self.size;
        // Grows from 92 % (width) and 80 % (height) at the anchor corner, overshooting a hair.
        let (pw, ph) = (w * (0.92 + 0.08 * t), h * (0.80 + 0.20 * t));
        let mut list = div().flex().flex_col().p(px(PAD)).opacity(t.clamp(0.0, 1.0));
        for (i, item) in self.items.iter().enumerate() {
            list = list.child(match item {
                Item::Separator => div().h(px(SEP_H)).flex().items_center().px(px(8.)).child(div().h(px(1.)).w_full().bg(rgba(pal().separator))).into_any_element(),
                Item::Action { label, shortcut, enabled, checked, .. } => {
                    let hot = self.hovered == Some(i) && *enabled;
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
                        .child(div().w(px(12.)).text_size(px(11.)).child(if *checked { "✓" } else { "" }))
                        .child(div().flex_1().child(label.clone()))
                        .when_some(shortcut.clone(), |d, k| d.child(div().text_color(if hot { rgba(0xffffffcc) } else { rgba((pal().text << 8) | 0x66) }).child(k)))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if this.hovered != Some(i) {
                                this.hovered = Some(i);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| this.activate(i, window, cx)))
                        .into_any_element()
                }
            });
        }
        let highlight = self.hot_y.as_ref().filter(|_| self.hot_a.value > 0.01).map(|y| {
            div()
                .absolute()
                .left(px(PAD))
                .top(px(y.value))
                .w(px(w - 2. * PAD))
                .h(px(ROW_H))
                .rounded(px(7.))
                .bg(rgb(pal().accent))
                .opacity(self.hot_a.value.clamp(0.0, 1.0) * t.clamp(0.0, 1.0))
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
            .on_action(cx.listener(|this, _: &MenuConfirm, window, cx| {
                if let Some(i) = this.hovered {
                    this.activate(i, window, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &MenuDismiss, window, _| {
                OPEN.with(|o| o.borrow_mut().take());
                window.remove_window();
            }))
            .on_mouse_down_out(cx.listener(|_, _, window, _| {
                OPEN.with(|o| o.borrow_mut().take());
                window.remove_window();
            }))
            .relative()
            .size_full()
            .font_family(FONT)
            .child(panel)
            .child(glass::layer())
    }
}
