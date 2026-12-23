//! Keyboard (repeat, layouts, light, shortcuts) and Trackpad & Mouse.

use super::*;
use crate::widgets::*;
use gpui::{div, prelude::*, px, AnyElement, Context, Window};

const SHORTCUTS: &[(&str, &str)] = &[
    ("Super", "Mission Control and search"),
    ("Super+Tab", "Switch apps"),
    ("Super+L", "Lock the screen"),
    ("Super+Q", "Quit the app"),
    ("Super+W", "Close the window"),
    ("Super+C / V / X / Z / A", "Copy, paste, cut, undo, select all (as Ctrl)"),
    ("Super+Shift+3", "Screenshot to ~/Pictures/Screenshots"),
    ("Super+Shift+4", "Screenshot of a region"),
    ("Super+Shift+N", "Next AirPods noise control mode"),
    ("Super+Space", "Next keyboard layout"),
    ("Ctrl+Alt+Backspace", "Quit Lumen"),
];

pub fn keyboard(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::Keyboard, "Key repeat, layouts and shortcuts."));
    col = col.child(rows(vec![
        row("Key repeat rate", conf_seg("repeat_rate", &[("Slow", "15"), ("Normal", "25"), ("Fast", "40"), ("Fastest", "60")], "25", s, window, cx)).into_any_element(),
        row("Delay until repeat", conf_seg("repeat_delay", &[("Long", "400"), ("Normal", "200"), ("Short", "150")], "200", s, window, cx)).into_any_element(),
    ]));
    // Layouts: GNOME's input sources (the compositor watches them and applies changes live).
    let all = s.cache.layouts.get_or_insert_with(crate::sys::xkb_layouts).clone();
    let mine = s.cache.sources.get_or_insert_with(crate::sys::input_sources).clone();
    let mut v = Vec::new();
    for (i, code) in mine.iter().enumerate() {
        let desc = all.iter().find(|l| &l.0 == code).map(|l| l.1.clone()).unwrap_or_else(|| code.clone());
        let c = code.clone();
        let mut trail = div().flex().gap(px(6.));
        if i > 0 {
            let c2 = code.clone();
            trail = trail.child(button(format!("lay-up-{code}"), "Move Up", cx, move |t, _, _| {
                let mut m = t.cache.sources.clone().unwrap_or_default();
                if let Some(p) = m.iter().position(|x| *x == c2) {
                    if p > 0 {
                        m.swap(p, p - 1);
                    }
                }
                crate::sys::set_input_sources(&m);
                t.cache.sources = Some(m);
            }));
        }
        if mine.len() > 1 {
            trail = trail.child(button(format!("lay-rm-{code}"), "Remove", cx, move |t, _, _| {
                let mut m = t.cache.sources.clone().unwrap_or_default();
                m.retain(|x| *x != c);
                crate::sys::set_input_sources(&m);
                t.cache.sources = Some(m);
            }));
        }
        v.push(row_sub(desc, if i == 0 { format!("{code} · first at login") } else { code.clone() }, trail).into_any_element());
    }
    if mine.is_empty() {
        v.push(row_sub("English (US)", "us · the default; add a layout to choose", none()).into_any_element());
    }
    let f = s.field("layout-filter", "Add a layout: type to search (de, us, French…)", false, cx);
    v.push(div().p(px(10.)).child(f).into_any_element());
    let q = s.field_text("layout-filter", cx).to_lowercase();
    if q.len() >= 2 {
        for (code, desc) in all.iter().filter(|(c, d)| !mine.contains(c) && (c.to_lowercase().starts_with(&q) || d.to_lowercase().contains(&q))).take(8) {
            let c = code.clone();
            v.push(
                clickable(gpui::SharedString::from(format!("lay-add-{code}")), row_sub(desc.clone(), code.clone(), value("Add")))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        let mut m = t.cache.sources.clone().unwrap_or_default();
                        m.push(c.clone());
                        crate::sys::set_input_sources(&m);
                        t.cache.sources = Some(m);
                        t.set_field("layout-filter", "", cx);
                    }))
                    .into_any_element(),
            );
        }
    }
    col = col.child(section("Input Sources")).child(rows(v)).child(note("Changes apply right away, and the layout you last used comes back at login. The menu bar shows the layout when there is more than one."));
    if let Some((cur, max, dev)) = kbd_light() {
        col = col.child(section("Keyboard Brightness")).child(rows(vec![row("Brightness", slide("kbd-light", cur as f32 / max.max(1) as f32, 220., window, cx, move |_, v, _| set_leds(&dev, (v * max as f32).round() as u32))).into_any_element()]));
    }
    let sc = SHORTCUTS.iter().map(|(k, what)| row(what.to_string(), value(k.to_string())).into_any_element()).collect();
    col = col.child(section("Keyboard Shortcuts")).child(rows(sc));
    col.into_any_element()
}

fn kbd_light() -> Option<(u32, u32, String)> {
    let e = std::fs::read_dir("/sys/class/leds").ok()?.flatten().find(|e| e.file_name().to_string_lossy().contains("kbd_backlight"))?;
    let read = |f: &str| std::fs::read_to_string(e.path().join(f)).ok()?.trim().parse::<u32>().ok();
    Some((read("brightness")?, read("max_brightness")?, e.file_name().to_string_lossy().into_owned()))
}

fn set_leds(dev: &str, v: u32) {
    if crate::dry() {
        eprintln!("[dry] leds {dev} {v}");
        return;
    }
    let dev = dev.to_string();
    std::thread::spawn(move || {
        if let Ok(conn) = zbus::blocking::Connection::system() {
            let _ = conn.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1/session/auto", Some("org.freedesktop.login1.Session"), "SetBrightness", &("leds", dev.as_str(), v));
        }
    });
}

pub fn trackpad(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let speed: f32 = s.conf.num("pointer_speed", 0.0);
    let mut col = div().flex().flex_col().child(header(Page::Trackpad, "Pointer speed, tapping and scrolling."));
    col = col.child(rows(vec![
        row("Tracking speed", div().flex().items_center().gap(px(8.)).child(value("Slow")).child(slide("speed", (speed + 1.0) / 2.0, 200., window, cx, |t, v, _| t.conf.set("pointer_speed", &format!("{:.2}", v * 2.0 - 1.0)))).child(value("Fast"))).into_any_element(),
        row_sub("Tap to click", "Tap with one finger", conf_toggle("tap_to_click", true, s, window, cx)).into_any_element(),
        row_sub("Natural scrolling", "Content follows your fingers", conf_toggle("natural_scroll", true, s, window, cx)).into_any_element(),
    ]));
    col = col.child(section("Gestures")).child(rows(vec![
        row("Mission Control", value("Swipe up with three fingers")).into_any_element(),
        row("Switch between desktops and apps", value("Swipe left or right with three fingers")).into_any_element(),
    ]));
    col.into_any_element()
}
