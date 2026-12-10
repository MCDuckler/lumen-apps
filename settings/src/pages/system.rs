//! Default Apps, Date & Time, Language & Region, Storage, About.

use super::*;
use crate::widgets::*;
use gpui::{div, prelude::*, px, AnyElement, Context, Window};

/// (label, MIME types it covers; the first decides what is shown).
const KINDS: &[(&str, &[&str])] = &[
    ("Web browser", &["x-scheme-handler/http", "x-scheme-handler/https", "text/html"]),
    ("Mail", &["x-scheme-handler/mailto"]),
    ("Files", &["inode/directory"]),
    ("Music", &["audio/mpeg", "audio/flac", "audio/x-wav", "audio/ogg", "audio/mp4"]),
    ("Video", &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime"]),
    ("Images", &["image/png", "image/jpeg", "image/webp", "image/gif"]),
    ("PDF", &["application/pdf"]),
    ("Text", &["text/plain"]),
];

pub fn apps(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let _ = window;
    let apps = s.cache.apps.get_or_insert_with(crate::sys::apps).clone();
    let mut col = div().flex().flex_col().child(header(Page::Apps, "Which app opens links, mail, folders and files."));
    for (label, mimes) in KINDS {
        let first = mimes[0];
        let cur = s.cache.defaults.entry(first.to_string()).or_insert_with(|| crate::sys::default_for(first)).clone();
        let cands: Vec<&crate::sys::DesktopApp> = apps.iter().filter(|a| a.mimes.iter().any(|m| m == first) || false).collect();
        let cur_name = apps.iter().find(|a| a.id == cur).map(|a| a.name.clone()).unwrap_or_else(|| if cur.is_empty() { "None".into() } else { cur.trim_end_matches(".desktop").to_string() });
        let mut v = vec![row(label.to_string(), value(cur_name)).into_any_element()];
        for a in cands.iter().filter(|a| a.id != cur).take(6) {
            let id = a.id.clone();
            v.push(
                clickable(gpui::SharedString::from(format!("def-{first}-{}", a.id)), row_sub(format!("Use {}", a.name), "", value("Make Default")).pl(px(28.)))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        crate::sys::set_default(&id, mimes);
                        t.cache.defaults.insert(first.to_string(), id.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        col = col.child(rows(v).mb(px(10.)));
    }
    col.child(note("The first change backs up ~/.config/mimeapps.list to mimeapps.list.lumen-bak.")).into_any_element()
}

pub fn datetime(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let t = s.cache.time.get_or_insert_with(crate::sys::time);
    let (zone, ntp, can_ntp) = (t.zone.clone(), t.ntp, t.can_ntp);
    let now = chrono::Local::now();
    let mut col = div().flex().flex_col().child(header(Page::DateTime, "Time zone and how the clock is set."));
    col = col.child(rows(vec![
        row("Date and time", value(now.format("%A, %-d %B %Y · %H:%M").to_string())).into_any_element(),
        row_sub("Set time automatically", "From internet time servers (NTP)", if can_ntp {
            state_or(s, "ntp", toggle("ntp", ntp, window, cx, |t, v, cx| {
                t.run("ntp", move || crate::sys::set_ntp(v), cx);
                t.cache.time = None;
            }).into_any_element())
        } else {
            value("Unavailable").into_any_element()
        })
        .into_any_element(),
        row("Time zone", state_or(s, "zone", value(zone.clone()).into_any_element())).into_any_element(),
        row("24-hour time (menu bar)", conf_toggle("clock_24h", true, s, window, cx)).into_any_element(),
    ]));
    let f = s.field("zone-filter", "Change time zone: type a city (Berlin, New York…)", false, cx);
    let mut v = vec![div().p(px(10.)).child(f).into_any_element()];
    let q = s.field_text("zone-filter", cx).to_lowercase().replace(' ', "_");
    if q.len() >= 2 {
        let zones = s.cache.zones.get_or_insert_with(crate::sys::timezones).clone();
        for z in zones.iter().filter(|z| z.to_lowercase().contains(&q)).take(8) {
            let z2 = z.clone();
            v.push(
                clickable(gpui::SharedString::from(format!("tz-{z}")), row(z.replace('_', " "), check(*z == zone)))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        let z = z2.clone();
                        t.run("zone", move || crate::sys::set_timezone(&z), cx);
                        t.cache.time = None;
                        t.set_field("zone-filter", "", cx);
                    }))
                    .into_any_element(),
            );
        }
    }
    col = col.child(section("Time Zone")).child(rows(v));
    col.into_any_element()
}

fn locale_name(l: &str) -> String {
    let base = l.split('.').next().unwrap_or(l);
    let (lang, region) = base.split_once('_').unwrap_or((base, ""));
    let lname = match lang {
        "en" => "English",
        "de" => "Deutsch",
        "fr" => "Français",
        "es" => "Español",
        "it" => "Italiano",
        "nl" => "Nederlands",
        "pt" => "Português",
        "ja" => "日本語",
        "zh" => "中文",
        "C" => "Computer (C)",
        x => x,
    };
    if region.is_empty() { lname.to_string() } else { format!("{lname} ({region})") }
}

pub fn region(s: &mut Settings, _window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let (lang, fmt) = s.cache.locale.get_or_insert_with(crate::sys::locale).clone();
    let mut col = div().flex().flex_col().child(header(Page::Region, "The language of apps and how dates, numbers and money look."));
    col = col.child(rows(vec![
        row("Language", state_or(s, "locale", value(locale_name(&lang)).into_any_element())).into_any_element(),
        row("Formats", value(locale_name(&fmt))).into_any_element(),
        row("Example", value(chrono::Local::now().format("%x  %X").to_string())).into_any_element(),
    ]));
    let locales = s.cache.locales.get_or_insert_with(crate::sys::locales).clone();
    let mut v = Vec::new();
    for l in locales.iter().filter(|l| l.contains("UTF-8") || l.contains("utf8")).take(30) {
        let (l1, l2) = (l.clone(), l.clone());
        let f2 = fmt.clone();
        let lang2 = lang.clone();
        v.push(
            row_sub(
                locale_name(l),
                l.clone(),
                div()
                    .flex()
                    .gap(px(6.))
                    .child(button(format!("lang-{l}"), if *l == lang { "Language ✓" } else { "Language" }, cx, move |t, _, cx| {
                        let (a, b) = (l1.clone(), f2.clone());
                        t.run("locale", move || crate::sys::set_locale(&a, &b), cx);
                        t.cache.locale = None;
                    }))
                    .child(button(format!("fmt-{l}"), if *l == fmt { "Formats ✓" } else { "Formats" }, cx, move |t, _, cx| {
                        let (a, b) = (lang2.clone(), l2.clone());
                        t.run("locale", move || crate::sys::set_locale(&a, &b), cx);
                        t.cache.locale = None;
                    })),
            )
            .into_any_element(),
        );
    }
    if v.is_empty() {
        v.push(row("No locales generated", value("Edit /etc/locale.gen")).into_any_element());
    }
    col = col.child(section("Installed Languages")).child(rows(v)).child(note("Applies to apps started after the next login. Asks for an administrator password."));
    col.into_any_element()
}

pub fn about(s: &mut Settings, _window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let a = s.cache.about.get_or_insert_with(crate::sys::about).clone();
    let shown = if a.pretty.is_empty() { a.hostname.clone() } else { a.pretty.clone() };
    let f = s.field("device-name", &shown, false, cx);
    let mut col = div().flex().flex_col().child(super::header(Page::About, &a.model));
    let mut v = vec![
        row_sub("Name", "Enter to save (asks for an administrator password)", div().flex().items_center().gap(px(6.)).child(field_box(f, 200.)).child(state_or(s, "hostname", none()))).into_any_element(),
        row("Processor", value(a.cpu.clone())).into_any_element(),
    ];
    for g in &a.gpus {
        v.push(row("Graphics", div().max_w(px(320.)).truncate().child(value(g.clone()))).into_any_element());
    }
    v.push(row("Memory", value(a.memory.clone())).into_any_element());
    col = col.child(rows(v));
    col = col.child(section("Software")).child(rows(vec![
        row("Operating system", value(a.os.clone())).into_any_element(),
        row("Kernel", value(a.kernel.clone())).into_any_element(),
        row("Lumen", value(a.lumen.clone())).into_any_element(),
    ]));
    col.into_any_element()
}
