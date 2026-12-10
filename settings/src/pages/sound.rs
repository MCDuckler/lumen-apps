//! Notifications, Sound and Focus.

use super::*;
use crate::widgets::*;
use gpui::{div, prelude::*, px, AnyElement, Context, Window};
use lumen_status::{cmd, AudioKind};
use lumen_ui::{controls::symbol, theme::pal};

fn muted_apps(s: &Settings) -> Vec<String> {
    s.conf.str("notify_muted", "").split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

pub fn notifications(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::Notifications, "Banners, previews and which apps may show them."));
    col = col.child(rows(vec![
        row_sub("Show previews", "The message text in banners; off shows only the app and title", conf_toggle("notify_previews", true, s, window, cx)).into_any_element(),
        row_sub("Banner time", "How long a banner stays", conf_seg("notify_timeout", &[("Short", "3000"), ("Normal", "5000"), ("Long", "9000")], "5000", s, window, cx)).into_any_element(),
        row_sub("Do Not Disturb", "Silences banners (urgent ones still show); see Focus for a schedule", conf_toggle("focus", false, s, window, cx)).into_any_element(),
    ]));
    let apps = s.cache.notifying.get_or_insert_with(crate::sys::notifying_apps).clone();
    let muted = muted_apps(s);
    let mut all: Vec<String> = apps.clone();
    for m in &muted {
        if !all.contains(m) {
            all.push(m.clone());
        }
    }
    let mut v = Vec::new();
    for app in all {
        let on = !muted.contains(&app);
        let a = app.clone();
        v.push(
            row_sub(app.clone(), if on { "Banners" } else { "Off: kept in Notification Center only" }, toggle(format!("napp-{app}"), on, window, cx, move |t, v, _| {
                let mut list = muted_apps(t);
                list.retain(|x| x != &a);
                if !v {
                    list.push(a.clone());
                }
                t.conf.set("notify_muted", &list.join(","));
            }))
            .into_any_element(),
        );
    }
    col = col.child(section("Application Notifications"));
    col = col.child(if v.is_empty() { rows(vec![row_sub("No apps yet", "Apps appear here once they send a notification.", none()).into_any_element()]) } else { rows(v) });
    col.into_any_element()
}

fn kind_symbol(k: AudioKind) -> &'static str {
    match k {
        AudioKind::Headphones | AudioKind::Bluetooth => "audio-headphones",
        AudioKind::Headset => "audio-headset",
        AudioKind::Hdmi => "video-display",
        AudioKind::Microphone => "audio-input-microphone",
        AudioKind::Speaker => "audio-speakers",
    }
}

pub fn sound(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let mut col = div().flex().flex_col().child(header(Page::Sound, "Output, input and how loud each app plays."));
    let Some(a) = st.audio.clone() else {
        return col.child(note("PipeWire isn't running.")).into_any_element();
    };
    if let Some(sink) = a.sink() {
        let (id, id2, muted) = (sink.id, sink.id, sink.muted);
        col = col.child(rows(vec![
            row("Output volume", div().flex().items_center().gap(px(8.)).child(symbol("audio-volume-low", 14., pal().text_dim)).child(slide("out-vol", if sink.muted { 0.0 } else { sink.volume }, 220., window, cx, move |_, v, _| {
                cmd::set_mute(Some(id), false);
                cmd::set_volume(Some(id), v);
            })).child(symbol("audio-volume-high", 14., pal().text_dim))).into_any_element(),
            row("Mute", toggle("out-mute", muted, window, cx, move |_, v, _| cmd::set_mute(Some(id2), v))).into_any_element(),
        ]));
    }
    let mut outs = Vec::new();
    for d in &a.sinks {
        let id = d.id;
        outs.push(
            clickable(format!("sink-{id}"), row_icon(symbol(kind_symbol(d.kind), 18., if d.default { pal().accent } else { pal().text_dim }), d.label.clone(), if d.default { "In use" } else { "" }, check(d.default)))
                .on_click(cx.listener(move |_, _, _, _| cmd::set_default(id)))
                .into_any_element(),
        );
    }
    col = col.child(section("Output")).child(if outs.is_empty() { rows(vec![row("No outputs", none()).into_any_element()]) } else { rows(outs) });
    let mut ins = Vec::new();
    if let Some(src) = a.source() {
        let id = src.id;
        ins.push(row("Input volume", slide("in-vol", if src.muted { 0.0 } else { src.volume }, 220., window, cx, move |_, v, _| cmd::set_source_volume(Some(id), v))).into_any_element());
    }
    for d in &a.sources {
        let id = d.id;
        ins.push(
            clickable(format!("src-{id}"), row_icon(symbol(kind_symbol(d.kind), 18., if d.default { pal().accent } else { pal().text_dim }), d.label.clone(), if d.default { "In use" } else { "" }, check(d.default)))
                .on_click(cx.listener(move |_, _, _, _| cmd::set_default(id)))
                .into_any_element(),
        );
    }
    col = col.child(section("Input")).child(if ins.is_empty() { rows(vec![row("No inputs", none()).into_any_element()]) } else { rows(ins) });
    if !a.recording.is_empty() {
        col = col.child(note(format!("Recording now: {}", a.recording.join(", "))));
    }
    let mut apps = Vec::new();
    for p in &a.playing {
        let id = p.id;
        apps.push(row(p.app.clone(), slide(format!("app-vol-{id}"), if p.muted { 0.0 } else { p.volume.min(1.0) }, 200., window, cx, move |_, v, _| cmd::set_volume(Some(id), v))).into_any_element());
    }
    if !apps.is_empty() {
        col = col.child(section("Apps Playing")).child(rows(apps));
    }
    col = col.child(section("Feedback")).child(rows(vec![row_sub("Scroll on the menu bar speaker", "Changes the volume in 3 % steps", value("On")).into_any_element()]));
    col.into_any_element()
}

pub fn focus(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::Focus, "Do Not Disturb: banners stay quiet, notifications wait in Notification Center."));
    let sched = s.conf.flag("focus_auto", false);
    col = col.child(rows(vec![
        row("Do Not Disturb", conf_toggle("focus", false, s, window, cx)).into_any_element(),
        row_sub("Turn on every day", "Quiet between the times below", conf_toggle("focus_auto", false, s, window, cx)).into_any_element(),
    ]));
    if sched {
        col = col.child(rows(vec![
            row("From", conf_seg("focus_from", &[("20:00", "20:00"), ("21:00", "21:00"), ("22:00", "22:00"), ("23:00", "23:00")], "22:00", s, window, cx)).into_any_element(),
            row("Until", conf_seg("focus_to", &[("06:00", "06:00"), ("07:00", "07:00"), ("08:00", "08:00"), ("09:00", "09:00")], "07:00", s, window, cx)).into_any_element(),
        ]));
    }
    col = col.child(rows(vec![row_sub("Allow urgent notifications", "Critical alerts (low battery, calls) still show", value("Always")).into_any_element()]).mt(px(12.)));
    col.into_any_element()
}
