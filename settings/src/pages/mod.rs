//! The pages. Each `render` returns the page's column; controls change the system at once
//! (there is no Apply button, as on macOS).

mod input;
mod look;
mod net;
mod power;
mod security;
mod sound;
pub mod storage;
mod system;

use crate::{Page, Settings};
use gpui::{prelude::*, AnyElement, Context, SharedString, Stateful, Div, Window};

pub fn render(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    match s.page {
        Page::Wifi => net::wifi(s, window, cx),
        Page::Network => net::network(s, window, cx),
        Page::Bluetooth => net::bluetooth(s, window, cx),
        Page::Notifications => sound::notifications(s, window, cx),
        Page::Sound => sound::sound(s, window, cx),
        Page::Focus => sound::focus(s, window, cx),
        Page::Appearance => look::appearance(s, window, cx),
        Page::MenuBar => look::menubar(s, window, cx),
        Page::Wallpaper => look::wallpaper(s, window, cx),
        Page::Dock => look::dock(s, window, cx),
        Page::Displays => look::displays(s, window, cx),
        Page::Battery => power::battery(s, window, cx),
        Page::Lock => security::lock(s, window, cx),
        Page::Users => security::users(s, window, cx),
        Page::Privacy => security::privacy(s, window, cx),
        Page::AirDrop => security::airdrop(s, window, cx),
        Page::Keyboard => input::keyboard(s, window, cx),
        Page::Trackpad => input::trackpad(s, window, cx),
        Page::Apps => system::apps(s, window, cx),
        Page::DateTime => system::datetime(s, window, cx),
        Page::Region => system::region(s, window, cx),
        Page::Storage => storage::storage(s, window, cx),
        Page::About => system::about(s, window, cx),
    }
}

/// The page header for `p`.
pub fn header(p: Page, sub: &str) -> gpui::Div {
    crate::widgets::page_header(p.symbol(), p.color(), p.title(), sub)
}

/// A switch that runs `f` on the settings when clicked.
pub fn toggle(id: impl Into<SharedString>, on: bool, window: &Window, cx: &mut Context<Settings>, f: impl Fn(&mut Settings, bool, &mut Context<Settings>) + 'static) -> Stateful<Div> {
    let e = cx.entity().downgrade();
    lumen_ui::controls::switch(id, on, window, move |v, _, cx| {
        let _ = e.update(cx, |t, cx| {
            f(t, v, cx);
            cx.notify();
        });
    })
}

/// A switch bound to a settings.conf flag.
pub fn conf_toggle(key: &'static str, default: bool, s: &Settings, window: &Window, cx: &mut Context<Settings>) -> Stateful<Div> {
    let on = s.conf.flag(key, default);
    toggle(format!("conf-{key}"), on, window, cx, move |t, v, _| t.conf.set_flag(key, v))
}

/// Segmented words; `f` gets the index picked.
pub fn seg(id: impl Into<SharedString>, labels: &[&str], selected: usize, window: &Window, cx: &mut Context<Settings>, f: impl Fn(&mut Settings, usize, &mut Context<Settings>) + 'static) -> Stateful<Div> {
    let w = labels.iter().map(|l| l.chars().count()).max().unwrap_or(4) as f32 * 7.2 + 22.0;
    let e = cx.entity().downgrade();
    lumen_ui::controls::segmented_text(id, labels, w.max(54.0), selected, move |i, _, cx| {
        let _ = e.update(cx, |t, cx| {
            f(t, i, cx);
            cx.notify();
        });
    }, window)
}

/// Segmented words bound to a settings.conf key: (label, value) pairs.
pub fn conf_seg(key: &'static str, opts: &'static [(&'static str, &'static str)], default: &str, s: &Settings, window: &Window, cx: &mut Context<Settings>) -> Stateful<Div> {
    let cur = s.conf.str(key, default);
    let sel = opts.iter().position(|o| o.1 == cur).unwrap_or(usize::MAX);
    let labels: Vec<&str> = opts.iter().map(|o| o.0).collect();
    seg(format!("seg-{key}"), &labels, sel, window, cx, move |t, i, _| t.conf.set(key, opts[i].1))
}

/// A slider; `f` gets the value (0..1) as it is dragged.
pub fn slide(id: impl Into<SharedString>, value: f32, width: f32, window: &Window, cx: &mut Context<Settings>, f: impl Fn(&mut Settings, f32, &mut Context<Settings>) + 'static) -> Stateful<Div> {
    let e = cx.entity().downgrade();
    lumen_ui::controls::slider(id, value, width, window, move |v, _, cx| {
        let _ = e.update(cx, |t, cx| {
            f(t, v, cx);
            cx.notify();
        });
    })
}

/// A push button running `f`.
pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &mut Context<Settings>, f: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static) -> Stateful<Div> {
    lumen_ui::controls::button(id, None, label).on_click(cx.listener(move |t, _, w, cx| {
        f(t, w, cx);
        cx.notify();
    }))
}

pub fn prominent(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &mut Context<Settings>, f: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static) -> Stateful<Div> {
    lumen_ui::controls::button_prominent(id, None, label).on_click(cx.listener(move |t, _, w, cx| {
        f(t, w, cx);
        cx.notify();
    }))
}

/// "…" while `key` runs, its error after it failed, else `rest`.
pub fn state_or(s: &Settings, key: &str, rest: AnyElement) -> AnyElement {
    if s.busy.contains_key(key) {
        crate::widgets::busy().into_any_element()
    } else if let Some((e, _)) = s.errors.get(key) {
        crate::widgets::error(e.clone()).into_any_element()
    } else {
        rest
    }
}

/// An element that is nothing.
pub fn none() -> AnyElement {
    gpui::div().into_any_element()
}

/// A text field in a fixed width box.
pub fn field_box(f: gpui::Entity<lumen_ui::input::TextInput>, w: f32) -> Div {
    gpui::div().w(gpui::px(w)).child(f)
}
