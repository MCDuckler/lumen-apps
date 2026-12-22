//! Lock Screen, Users & Login, Privacy & Security, AirDrop & Sharing.

use super::*;
use crate::widgets::*;
use gpui::{div, img, prelude::*, px, AnyElement, Context, Window};
use lumen_ui::{controls::symbol, theme::pal};

pub fn lock(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::Lock, "When the screen locks."));
    col = col.child(rows(vec![
        row_sub("Lock when idle for", "Also locks before the computer sleeps", conf_seg("lock_after", &[("1 min", "60"), ("5 min", "300"), ("15 min", "900"), ("1 hour", "3600"), ("Never", "0")], "300", s, window, cx)).into_any_element(),
        row_sub("Lock now", "Super+L", button("lock-now", "Lock Screen", cx, |_, _, _| {
            if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
                if !crate::dry() {
                    let _ = std::fs::write(std::path::PathBuf::from(d).join("lumen-request"), "lock");
                }
            }
        }))
        .into_any_element(),
    ]));
    col = col.child(section("On the Lock Screen")).child(rows(vec![row_sub("Now Playing", "Music controls while locked", conf_toggle("lock_now_playing", true, s, window, cx)).into_any_element()]));
    col.into_any_element()
}

pub fn users(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let me = s.cache.me.get_or_insert_with(crate::sys::me).clone();
    let fp = *s.cache.fingerprint.get_or_insert_with(crate::sys::fingerprint_reader);
    let mut col = div().flex().flex_col().child(header(Page::Users, "Your account and how you log in."));
    let pic: AnyElement = match &me.icon {
        Some(p) => img(p.clone()).size(px(44.)).rounded_full().into_any_element(),
        None => div().size(px(44.)).rounded_full().bg(gpui::rgb(0x8e8e93)).flex().items_center().justify_center().child(symbol("avatar-default", 26., 0xffffff)).into_any_element(),
    };
    col = col.child(rows(vec![
        row_icon(pic, if me.real.is_empty() { me.name.clone() } else { me.real.clone() }, format!("{} · {}", me.name, if me.admin { "Administrator" } else { "Standard" }), none()).min_h(px(64.)).into_any_element(),
        row_sub("Password", "Opens a terminal running passwd (it asks for the current one)", button("passwd", "Change Password…", cx, |_, _, _| lumen_status::cmd::spawn("sh", &["-c", "x-terminal-emulator -e passwd 2>/dev/null || alacritty -e passwd || foot passwd || kgx -- passwd"]))).into_any_element(),
        row_sub(
            "Log in automatically",
            "Starts your session at boot without asking for the password (asks for an administrator password)",
            div().flex().items_center().gap(px(6.)).child(state_or(s, "autologin", none())).child(toggle("autologin", me.auto_login, window, cx, |t, on, cx| {
                t.cache.me = None;
                t.run("autologin", move || crate::sys::set_auto_login(on), cx);
            })),
        )
        .into_any_element(),
    ]));
    if fp {
        col = col.child(rows(vec![row_sub("Fingerprint", "A reader is built in; enrol a finger with fprintd-enroll", none()).into_any_element()]));
    }
    col = col.child(note("Picture, name and other accounts: GDM / AccountsService (sudo or another admin)."));
    col.into_any_element()
}

/// The portal's permission store: apps allowed or denied the camera / microphone.
fn device_permissions(kind: &str) -> Vec<(String, bool)> {
    let Ok(conn) = zbus::blocking::Connection::session() else { return Vec::new() };
    let Ok(r) = conn.call_method(Some("org.freedesktop.impl.portal.PermissionStore"), "/org/freedesktop/impl/portal/PermissionStore", Some("org.freedesktop.impl.portal.PermissionStore"), "Lookup", &("devices", kind)) else { return Vec::new() };
    let Ok((perms, _)) = r.body().deserialize::<(std::collections::HashMap<String, Vec<String>>, zbus::zvariant::OwnedValue)>() else { return Vec::new() };
    let mut v: Vec<(String, bool)> = perms.into_iter().filter(|(app, _)| !app.is_empty()).map(|(app, p)| (app, p.first().is_some_and(|x| x == "yes"))).collect();
    v.sort();
    v
}

fn set_device_permission(kind: &str, app: &str, allow: bool) {
    if crate::dry() {
        eprintln!("[dry] permission {kind} {app} {allow}");
        return;
    }
    if let Ok(conn) = zbus::blocking::Connection::session() {
        let _ = conn.call_method(Some("org.freedesktop.impl.portal.PermissionStore"), "/org/freedesktop/impl/portal/PermissionStore", Some("org.freedesktop.impl.portal.PermissionStore"), "SetPermission", &("devices", true, kind, app, vec![if allow { "yes" } else { "no" }]));
    }
}

pub fn privacy(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let mut col = div().flex().flex_col().child(header(Page::Privacy, "What is using your camera, microphone and screen, and who may."));
    let mic = st.audio.as_ref().map(|a| a.recording.clone()).unwrap_or_default();
    col = col.child(section("In Use Now")).child(rows(vec![
        row_icon(symbol("audio-input-microphone", 18., if mic.is_empty() { pal().text_dim } else { 0xff9f0a }), "Microphone", if mic.is_empty() { "Not in use".to_string() } else { mic.join(", ") }, none()).into_any_element(),
        row_icon(symbol("camera-web", 18., if st.privacy.camera.is_empty() { pal().text_dim } else { 0x30d158 }), "Camera", if st.privacy.camera.is_empty() { "Not in use".to_string() } else { st.privacy.camera.join(", ") }, none()).into_any_element(),
        row_icon(symbol("video-display", 18., if st.privacy.screen { 0xbf5af2 } else { pal().text_dim }), "Screen sharing & recording", if st.privacy.screen { "Your screen is being shared" } else { "Not in use" }, none()).into_any_element(),
    ]));
    col = col.child(note("The menu bar shows an orange (microphone), green (camera) or purple (screen) dot while one is in use."));
    for (kind, title) in [("camera", "Camera"), ("microphone", "Microphone")] {
        let list = device_permissions(kind);
        let mut v = Vec::new();
        for (app, allowed) in list {
            let a = app.clone();
            v.push(row(app.clone(), toggle(format!("perm-{kind}-{app}"), allowed, window, cx, move |_, on, _| set_device_permission(kind, &a, on))).into_any_element());
        }
        if v.is_empty() {
            v.push(row_sub("No apps have asked", "Sandboxed (Flatpak) apps ask through the portal; they show up here", none()).into_any_element());
        }
        col = col.child(section(format!("{title} Access"))).child(rows(v));
    }
    col = col.child(section("Security")).child(rows(vec![
        row_sub("Administrator prompts", "Lumen's own polkit sheet asks for your password", value("Lumen")).into_any_element(),
        row_sub("Lock Screen", "When the screen locks", button("go-lock2", "Lock Screen…", cx, |t, _, cx| t.go(Page::Lock, cx))).into_any_element(),
    ]));
    col.into_any_element()
}

pub fn airdrop(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let vis = s.conf.str("airdrop", "on");
    let sel = if vis == "off" { 0 } else if vis.starts_with("until:") { 1 } else { 2 };
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_string();
    let name = s.conf.str("airdrop_name", if host.is_empty() { "Lumen" } else { &host });
    let f = s.field("airdrop-name", &name, false, cx);
    let ssh = *s.cache.sshd.get_or_insert_with(crate::sys::sshd_active);
    let mut col = div().flex().flex_col().child(header(Page::AirDrop, "Send and receive files nearby (LocalSend), and remote login."));
    col = col.child(rows(vec![
        row_sub("Allow me to be discovered by", "Everyone for 10 minutes, then no one", seg("airdrop-vis", &["No One", "10 Minutes", "Everyone"], sel, window, cx, |t, i, _| {
            let v = match i {
                0 => "off".to_string(),
                1 => format!("until:{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) + 600),
                _ => "on".to_string(),
            };
            t.conf.set("airdrop", &v);
        }))
        .into_any_element(),
        row_sub("Name", "What others see (Enter to save)", field_box(f, 200.)).into_any_element(),
        row_sub("Android, Windows, Linux", "With the LocalSend app on the same network", value("Works")).into_any_element(),
    ]));
    col = col.child(section("Sharing")).child(rows(vec![row_sub(
        "Remote Login (SSH)",
        "Others on the network can log in to this computer with your password or key (asks for an administrator password)",
        div().flex().items_center().gap(px(6.)).child(state_or(s, "sshd", none())).child(toggle("sshd", ssh, window, cx, |t, on, cx| {
            t.cache.sshd = None;
            t.run("sshd", move || crate::sys::set_sshd(on), cx);
        })),
    ).into_any_element()]));
    col.into_any_element()
}
