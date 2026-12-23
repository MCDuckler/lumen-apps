//! Wi-Fi, Network (Ethernet, VPN, airplane mode) and Bluetooth.

use super::*;
use crate::widgets::*;
use gpui::{Focusable, div, prelude::*, px, rgb, AnyElement, Context, Window};
use lumen_status::{cmd, present, Link};
use lumen_ui::{controls::symbol, theme::pal};

fn bars_symbol(strength: u8) -> &'static str {
    match present::bars(strength, None) {
        3 => "network-wireless-signal-excellent",
        2 => "network-wireless-signal-good",
        1 => "network-wireless-signal-ok",
        _ => "network-wireless-signal-weak",
    }
}

pub fn wifi(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let w = st.net.as_ref().and_then(|n| n.wifi.clone());
    let mut col = div().flex().flex_col().child(header(Page::Wifi, "Join networks and manage the ones you know."));
    let Some(w) = w else {
        return col.child(rows(vec![row("Wi-Fi", value(if st.net.is_none() { "NetworkManager isn't running" } else { "No Wi-Fi hardware" })).into_any_element()])).into_any_element();
    };
    let on = w.enabled && !st.radios.airplane;
    let mut top = vec![row_sub("Wi-Fi", if !w.hw_enabled { "Turned off by a hardware switch" } else if st.radios.airplane { "Airplane Mode is on" } else { "" }, toggle("wifi-power", on, window, cx, |_, v, _| {
        if v {
            cmd::spawn("rfkill", &["unblock", "wifi"]);
        }
        cmd::wifi_power(v);
    }))
    .into_any_element()];
    // The joined network.
    if w.link == Link::Connected {
        let band = present::band(w.frequency);
        let sub = format!("Connected · {}{}", present::quality(w.strength), if band.is_empty() { String::new() } else { format!(" · {band}") });
        let iface = w.iface.clone();
        top.push(
            row_icon(symbol(bars_symbol(w.strength), 18., pal().accent), w.ssid.clone(), sub, state_or(s, "wifi-disconnect", button("wifi-disconnect", "Disconnect", cx, move |t, _, cx| {
                let i = iface.clone();
                t.run("wifi-disconnect", move || cmd::wifi_disconnect(&i), cx);
            }).into_any_element()))
                .into_any_element(),
        );
        if !w.ip.is_empty() {
            top.push(row("IP Address", value(w.ip.clone())).into_any_element());
        }
        match st.net.as_ref().map(|n| n.connectivity) {
            Some(lumen_status::Connectivity::Portal) => top.push(row_sub("This network needs you to sign in", "A captive portal (hotel, train, café)", button("portal", "Sign In…", cx, |_, _, _| crate::sys::open("http://neverssl.com"))).into_any_element()),
            Some(lumen_status::Connectivity::Limited | lumen_status::Connectivity::None) => top.push(row_sub("No Internet Connection", "Connected to the network, but it doesn't reach the internet", none()).into_any_element()),
            _ => {}
        }
    } else if matches!(w.link, Link::Connecting | Link::NeedAuth) {
        top.push(row_icon(symbol("network-wireless-acquiring", 18., pal().text_dim), if w.ssid.is_empty() { "Connecting…".to_string() } else { format!("Joining {}…", w.ssid) }, "", busy()).into_any_element());
    } else if w.link == Link::Failed {
        top.push(row("Couldn't connect", error(lumen_status::net::reason_text(w.reason).unwrap_or("Couldn't connect"))).into_any_element());
    }
    col = col.child(rows(top));
    if !on {
        return col.into_any_element();
    }
    // Known networks in range and other networks.
    let (known, other): (Vec<_>, Vec<_>) = w.aps.iter().filter(|a| !a.active).partition(|a| a.known);
    let mut net_rows = |list: Vec<&lumen_status::Ap>, s: &mut Settings, cx: &mut Context<Settings>| -> Vec<AnyElement> {
        let mut v = Vec::new();
        for a in list.into_iter().take(25) {
            let ssid = a.ssid.clone();
            let key = format!("join:{ssid}");
            let trail = state_or(
                s,
                &key,
                div().flex().items_center().gap(px(6.)).when(a.secure, |d| d.child(symbol("changes-prevent", 12., pal().text_dim))).child(symbol(bars_symbol(a.strength), 16., pal().text)).into_any_element(),
            );
            let (secure, known, enterprise) = (a.secure, a.known, a.enterprise);
            let id = gpui::SharedString::from(format!("ap-{ssid}"));
            v.push(
                clickable(id, row_sub(ssid.clone(), if known { "Known network" } else { "" }, trail))
                    .on_click(cx.listener(move |t, _, window, cx| {
                        if known || !secure {
                            let s2 = ssid.clone();
                            t.run(format!("join:{ssid}"), move || cmd::con_up(&s2).or_else(|_| cmd::wifi_join(&s2, None)), cx);
                        } else {
                            t.join = Some(ssid.clone());
                            t.join_eap = enterprise;
                            let f = t.field(if enterprise { "eap-user" } else { "wifi-password" }, if enterprise { "Username" } else { "Password" }, !enterprise, cx);
                            f.update(cx, |i, cx| i.set_text("", cx));
                            let fh = f.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if s.join.as_deref() == Some(a.ssid.as_str()) && s.join_eap {
                v.push(eap_sheet(s, window, cx));
            } else if s.join.as_deref() == Some(a.ssid.as_str()) {
                let f = s.field("wifi-password", "Password", true, cx);
                v.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .child(div().flex_1().child(f))
                        .child(button("join-cancel", "Cancel", cx, |t, _, _| t.join = None))
                        .child(prominent("join-ok", "Join", cx, |t, _, cx| t.join_with_password(cx)))
                        .into_any_element(),
                );
            }
        }
        v
    };
    let k = net_rows(known, s, cx);
    if !k.is_empty() {
        col = col.child(section("Known Networks")).child(rows(k));
    }
    let o = net_rows(other, s, cx);
    col = col.child(section("Other Networks"));
    col = col.child(if o.is_empty() && w.aps.is_empty() && !w.scanned { rows(vec![row("Looking for networks…", busy()).into_any_element()]) } else if w.aps.is_empty() { rows(vec![row_sub("No networks found", "Still looking; networks in range show up here.", busy()).into_any_element()]) } else if o.is_empty() { rows(vec![row("No other networks", none()).into_any_element()]) } else { rows(o) });
    // Hidden network.
    let ssid_f = s.field("hidden-ssid", "Network name", false, cx);
    let pw_f = s.field("hidden-password", "Password (optional)", true, cx);
    col = col.child(section("Join a Hidden Network")).child(rows(vec![
        row("Network name", field_box(ssid_f, 220.)).into_any_element(),
        row("Password", field_box(pw_f, 220.)).into_any_element(),
        row("", state_or(s, "hidden", button("hidden-join", "Join", cx, |t, _, cx| {
            let ssid = t.field_text("hidden-ssid", cx);
            let pw = t.field_text("hidden-password", cx);
            if !ssid.is_empty() {
                t.run("hidden", move || cmd::wifi_join_hidden(&ssid, (!pw.is_empty()).then_some(pw.as_str())), cx);
            }
        }).into_any_element()))
        .into_any_element(),
    ]));
    // Saved networks: auto-join, forget.
    if !w.saved.is_empty() {
        let mut v = Vec::new();
        for sv in w.saved.iter().take(40) {
            let (uuid, uuid2) = (sv.uuid.clone(), sv.uuid.clone());
            let key = format!("saved:{}", sv.uuid);
            v.push(
                row_sub(
                    sv.id.clone(),
                    if sv.autoconnect { "Joins automatically" } else { "Asks before joining" },
                    state_or(s, &key, div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(toggle(format!("auto-{}", sv.uuid), sv.autoconnect, window, cx, move |t, on, cx| {
                            let u = uuid.clone();
                            t.run(format!("saved:{u}"), move || cmd::con_set(&u, "connection.autoconnect", if on { "yes" } else { "no" }), cx);
                        }))
                        .child(button(format!("forget-{}", sv.uuid), "Forget", cx, move |t, _, cx| {
                            let u = uuid2.clone();
                            t.run(format!("saved:{u}"), move || cmd::con_forget(&u), cx);
                        }))
                        .into_any_element()),
                )
                .into_any_element(),
            );
        }
        col = col.child(section("Saved Networks")).child(rows(v)).child(note("Networks that join automatically do so when they are in range."));
    }
    col.into_any_element()
}

/// Username, password, method and certificate for a WPA-Enterprise network (eduroam…).
fn eap_sheet(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let user = s.field("eap-user", "Username (e.g. name@uni.de)", false, cx);
    let pw = s.field("eap-password", "Password", true, cx);
    let ca = s.field("eap-ca", "Optional: /path/to/ca.pem", false, cx);
    let sel = usize::from(s.eap_ttls);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .py(px(8.))
        .child(row("Username", field_box(user, 220.)).px(px(0.)))
        .child(row("Password", field_box(pw, 220.)).px(px(0.)))
        .child(row_sub("Method", "Your university's IT page names it; PEAP is the most common", seg("eap-method", &["PEAP", "TTLS"], sel, window, cx, |t, i, _| t.eap_ttls = i == 1)).px(px(0.)))
        .child(row_sub("CA certificate", "Without it, a fake network with the same name could catch your password", field_box(ca, 220.)).px(px(0.)))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(button("join-cancel", "Cancel", cx, |t, _, _| t.join = None))
                .child(prominent("join-ok", "Join", cx, |t, _, cx| t.join_enterprise(cx))),
        )
        .into_any_element()
}

impl Settings {
    /// Joins the WPA-Enterprise network whose sheet is open.
    pub fn join_enterprise(&mut self, cx: &mut Context<Settings>) {
        let user = self.field_text("eap-user", cx).trim().to_string();
        let pw = self.field_text("eap-password", cx);
        if user.is_empty() || pw.is_empty() {
            return;
        }
        let Some(ssid) = self.join.take() else { return };
        let ca = self.field_text("eap-ca", cx).trim().to_string();
        let method = if self.eap_ttls { "ttls" } else { "peap" };
        self.set_field("eap-password", "", cx);
        let s2 = ssid.clone();
        self.run(format!("join:{ssid}"), move || cmd::wifi_join_enterprise(&s2, method, &user, &pw, (!ca.is_empty()).then_some(ca.as_str())), cx);
    }

    pub fn join_with_password(&mut self, cx: &mut Context<Settings>) {
        let Some(ssid) = self.join.take() else { return };
        let pw = self.field_text("wifi-password", cx);
        self.set_field("wifi-password", "", cx);
        let s2 = ssid.clone();
        self.run(format!("join:{ssid}"), move || cmd::wifi_join(&s2, Some(&pw)), cx);
    }

    /// Enter in a field; per field.
    pub fn field_event(&mut self, name: &'static str, ev: &lumen_ui::input::InputEvent, text: String, cx: &mut Context<Settings>) {
        use lumen_ui::input::InputEvent;
        match (name, ev) {
            ("wifi-password", InputEvent::Submit) => self.join_with_password(cx),
            ("wifi-password" | "eap-user" | "eap-password" | "eap-ca", InputEvent::Cancel) => self.join = None,
            ("eap-user" | "eap-password" | "eap-ca", InputEvent::Submit) => self.join_enterprise(cx),
            ("bt-code", InputEvent::Submit) => self.bt_send_code(cx),
            ("device-name", InputEvent::Submit) => {
                let n = text.trim().to_string();
                if !n.is_empty() {
                    self.run("hostname", move || crate::sys::set_hostname(&n), cx);
                    self.cache.about = None;
                }
            }
            ("airdrop-name", InputEvent::Submit) => self.conf.set("airdrop_name", text.trim()),
            ("bt-name", InputEvent::Submit) => {
                let n = text.trim().to_string();
                if !n.is_empty() {
                    self.run("bt-name", move || cmd::bt_alias(&n), cx);
                }
            }
            ("pods-name", InputEvent::Submit) => {
                let n = text.trim().to_string();
                if let (false, Some(p)) = (n.is_empty(), self.st.pods.first()) {
                    let mac = p.mac.clone();
                    self.run("pods-name", move || cmd::pods_rename(&mac, &n), cx);
                }
            }
            ("vpn-file", InputEvent::Submit) => {
                let p = text.trim().to_string();
                self.run("vpn-import", move || cmd::vpn_import(&p), cx);
            }
            (_, InputEvent::Changed) => {}
            _ => {}
        }
        cx.notify();
    }
}

pub fn network(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let mut col = div().flex().flex_col().child(header(Page::Network, "Wired connections, VPNs and airplane mode."));
    col = col.child(rows(vec![row_sub("Airplane Mode", "Turns off Wi-Fi and Bluetooth", toggle("airplane", st.radios.airplane, window, cx, |_, on, _| cmd::airplane(on))).into_any_element()]));
    let Some(net) = st.net.clone() else {
        return col.child(note("NetworkManager isn't running.")).into_any_element();
    };
    let status = match net.connectivity {
        lumen_status::Connectivity::Full => "Connected to the internet",
        lumen_status::Connectivity::Portal => "Sign-in needed (captive portal)",
        lumen_status::Connectivity::Limited => "Connected, no internet",
        lumen_status::Connectivity::None => "Not connected",
        lumen_status::Connectivity::Unknown => "Checking…",
    };
    col = col.child(section("Status")).child(rows(vec![row("Internet", value(status)).into_any_element(), row("Primary connection", value(match net.primary.as_str() {
        "802-11-wireless" => "Wi-Fi",
        "802-3-ethernet" => "Ethernet",
        "vpn" | "wireguard" => "VPN",
        "" => "None",
        x => x,
    })).into_any_element()]));
    let mut eth = Vec::new();
    for w in &net.wired {
        let sub = match w.link {
            Link::Connected => format!("Connected{}", if w.ip.is_empty() { String::new() } else { format!(" · {}", w.ip) }),
            Link::Connecting => "Connecting…".into(),
            Link::Off => "Cable unplugged".into(),
            _ => "Not connected".into(),
        };
        eth.push(row_icon(symbol("network-wired", 18., if w.link == Link::Connected { pal().accent } else { pal().text_dim }), format!("Ethernet ({})", w.iface), sub, value(w.name.clone())).into_any_element());
    }
    if !eth.is_empty() {
        col = col.child(section("Ethernet")).child(rows(eth));
    }
    // VPNs: the full list is read while the Wi-Fi list is wanted; ask for it here too.
    let mut vpn = Vec::new();
    for (name, uuid, on) in &net.vpn_all {
        let key = if uuid.is_empty() { name.clone() } else { uuid.clone() };
        let (k1, k2) = (key.clone(), key.clone());
        let busy_key = format!("vpn:{key}");
        vpn.push(
            row_sub(name.clone(), if *on { "Connected" } else { "" }, state_or(s, &busy_key, div().flex().gap(px(8.)).items_center()
                .child(toggle(format!("vpn-{key}"), *on, window, cx, move |t, v, cx| {
                    let k = k1.clone();
                    if v {
                        t.run(format!("vpn:{k}"), move || cmd::con_up(&k), cx);
                    } else {
                        t.run(format!("vpn:{k}"), move || cmd::con_down(&k), cx);
                    }
                }))
                .when(!uuid.is_empty(), |d| d.child(button(format!("vpn-del-{key}"), "Remove", cx, move |t, _, cx| {
                    let k = k2.clone();
                    t.run(format!("vpn:{k}"), move || cmd::con_forget(&k), cx);
                })))
                .into_any_element()))
            .into_any_element(),
        );
    }
    if vpn.is_empty() {
        vpn.push(row("No VPN configured", none()).into_any_element());
    }
    let f = s.field("vpn-file", "/path/to/wg0.conf or client.ovpn", false, cx);
    vpn.push(row_sub("Import a configuration", "WireGuard .conf or OpenVPN .ovpn file", div().flex().gap(px(8.)).items_center().child(field_box(f, 200.)).child(state_or(s, "vpn-import", button("vpn-import", "Import", cx, |t, _, cx| {
        let p = t.field_text("vpn-file", cx);
        if !p.trim().is_empty() {
            let p = p.trim().to_string();
            t.run("vpn-import", move || cmd::vpn_import(&p), cx);
        }
    }).into_any_element()))).into_any_element());
    col = col.child(section("VPN")).child(rows(vpn));
    col.into_any_element()
}

fn bt_symbol(icon: &str) -> &'static str {
    match icon {
        i if i.contains("headset") || i.contains("headphone") => "audio-headphones",
        i if i.contains("audio") => "audio-speakers",
        i if i.contains("mouse") => "input-mouse",
        i if i.contains("keyboard") => "input-keyboard",
        i if i.contains("gaming") => "input-gaming",
        i if i.contains("phone") => "phone",
        i if i.contains("computer") => "computer",
        _ => "bluetooth-active",
    }
}

/// Connected AirPods: batteries, noise control and what they do by themselves.
fn pods_rows(s: &mut Settings, p: &lumen_status::Pods, rename: bool, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    use lumen_status::Noise;
    let mut v = Vec::new();
    let cells = lumen_status::present::pods_text(p);
    if !cells.is_empty() {
        v.push(row("Battery", value(cells)).into_any_element());
    }
    if !p.modes.is_empty() {
        let labels: Vec<&str> = p.modes.iter().map(|m| match m {
            Noise::Off => "Off",
            Noise::Transparency => "Transparency",
            Noise::Adaptive => "Adaptive",
            Noise::Cancel => "Cancellation",
        }).collect();
        let sel = p.modes.iter().position(|m| Some(*m) == p.noise).unwrap_or(usize::MAX);
        let (mac, modes) = (p.mac.clone(), p.modes.clone());
        v.push(row("Noise Control", seg(format!("pods-noise-{}", p.mac), &labels, sel, window, cx, move |_, i, _| {
            let (mac, mode) = (mac.clone(), modes[i]);
            cmd::bg(move || cmd::pods_noise(&mac, mode));
        })).into_any_element());
    }
    if let Some(on) = p.conversation {
        let mac = p.mac.clone();
        v.push(row_sub("Conversation Awareness", "Turns the sound down and lets voices in while you talk", toggle(format!("pods-conv-{}", p.mac), on, window, cx, move |_, v, _| {
            let mac = mac.clone();
            cmd::bg(move || cmd::pods_conversation(&mac, v));
        })).into_any_element());
    }
    v.push(row_sub("Automatic Ear Detection", "Pauses when you take one out, goes on when it is back", conf_toggle("pods_ear_pause", true, s, window, cx)).into_any_element());
    if p.switching {
        v.push(row_sub("Switch Automatically", "Playing here takes the sound from your iPhone, and the other way round", conf_toggle("pods_switch", true, s, window, cx)).into_any_element());
    }
    if rename {
        let f = s.field("pods-name", &p.name, false, cx);
        v.push(row_sub("Name", "On all your devices (Enter to save)", div().flex().items_center().gap(px(6.)).child(field_box(f, 200.)).child(state_or(s, "pods-name", none()))).into_any_element());
    }
    v
}

pub fn bluetooth(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let mut col = div().flex().flex_col().child(header(Page::Bluetooth, "Connect headphones, mice, keyboards and controllers."));
    let Some(bt) = st.bt.clone() else {
        return col.child(rows(vec![row("Bluetooth", value("No Bluetooth adapter (or bluetoothd isn't running)")).into_any_element()])).into_any_element();
    };
    let on = bt.powered && !st.radios.airplane;
    let name_f = s.field("bt-name", &bt.alias, false, cx);
    col = col.child(rows(vec![
        row_sub("Bluetooth", if st.radios.bt_hard { "Turned off by a hardware switch" } else { "" }, toggle("bt-power", on, window, cx, |_, v, _| {
            if v {
                cmd::spawn("rfkill", &["unblock", "bluetooth"]);
            }
            cmd::bt_power(v);
        }))
        .into_any_element(),
        row_sub("Name", "How other devices see this computer (Enter to save)", div().flex().items_center().gap(px(6.)).child(field_box(name_f, 200.)).child(state_or(s, "bt-name", none()))).into_any_element(),
    ]));
    if !on {
        return col.into_any_element();
    }
    for (i, p) in st.pods.iter().enumerate() {
        col = col.child(section(p.name.clone())).child(rows(pods_rows(s, p, i == 0, window, cx)));
    }
    let mine: Vec<_> = bt.devices.iter().filter(|d| d.paired).cloned().collect();
    let mut v = Vec::new();
    for d in &mine {
        let (mac, mac2, mac3) = (d.mac.clone(), d.mac.clone(), d.mac.clone());
        let key = format!("bt:{}", d.mac);
        let told = st.pods.iter().any(|p| p.mac == d.mac);
        let sub = match (d.connected, d.battery.filter(|_| !told)) {
            (true, Some(b)) => format!("Connected · Battery {b}%"),
            (true, None) => "Connected".into(),
            _ => "Not Connected".into(),
        };
        let connected = d.connected;
        v.push(
            row_icon(
                symbol(bt_symbol(&d.icon), 18., if connected { pal().accent } else { pal().text_dim }),
                d.name.clone(),
                sub,
                state_or(
                    s,
                    &key,
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button(format!("bt-c-{}", d.mac), if connected { "Disconnect" } else { "Connect" }, cx, move |t, _, cx| {
                            let m = mac.clone();
                            if connected {
                                t.run(format!("bt:{m}"), move || cmd::bt_disconnect(&m), cx);
                            } else {
                                t.run(format!("bt:{m}"), move || cmd::bt_connect(&m), cx);
                            }
                        }))
                        .child(button(format!("bt-f-{}", mac3), "Forget", cx, move |t, _, cx| {
                            let m = mac2.clone();
                            t.run(format!("bt:{m}"), move || cmd::bt_forget(&m), cx);
                        }))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
        );
    }
    if v.is_empty() {
        v.push(row("No devices yet", none()).into_any_element());
    }
    col = col.child(section("My Devices")).child(rows(v));
    let nearby: Vec<_> = bt.devices.iter().filter(|d| !d.paired).cloned().collect();
    let mut n = Vec::new();
    for d in &nearby {
        let (mac, path) = (d.mac.clone(), d.path.clone());
        let key = format!("bt:{}", d.mac);
        n.push(
            row_icon(symbol(bt_symbol(&d.icon), 18., pal().text_dim), d.name.clone(), d.rssi.map(|r| if r > -60 { "Nearby" } else { "In range" }).unwrap_or(""), state_or(s, &key, button(format!("bt-p-{}", d.mac), "Connect", cx, move |t, _, cx| {
                let (m, p) = (mac.clone(), path.clone());
                // Through the in-app agent (PIN / passkey / confirm sheets); bluetoothctl
                // when it couldn't register (dry runs, no BlueZ agent manager).
                match t.bt_agent.clone() {
                    Some(a) => t.run(format!("bt:{m}"), move || a.pair(&p), cx),
                    None => t.run(format!("bt:{m}"), move || cmd::bt_pair(&m), cx),
                }
            }).into_any_element()))
            .into_any_element(),
        );
    }
    if let Some(sheet) = bt_sheet(s, cx) {
        col = col.child(section("Pairing")).child(rows(vec![sheet]));
    }
    let looking = div().flex().items_center().gap(px(6.)).child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(if bt.discovering { "Searching…" } else { "" }));
    col = col.child(div().flex().items_center().justify_between().child(section("Nearby Devices")).child(looking));
    col = col.child(if n.is_empty() { rows(vec![row_sub("No devices found yet", "Put the device in pairing mode; it shows up here.", none()).into_any_element()]) } else { rows(n) });
    col.into_any_element()
}

/// The question a device being paired asks (PIN, passkey, matching numbers, may it connect).
fn bt_sheet(s: &mut Settings, cx: &mut Context<Settings>) -> Option<AnyElement> {
    use lumen_status::bt_agent::{Answer, Ask};
    let req = s.bt_ask.clone()?;
    let answer = |a: Answer| move |t: &mut Settings, _: &mut Window, _: &mut Context<Settings>| {
        if let Some(ag) = &t.bt_agent {
            ag.answer(a.clone());
        }
    };
    let (title, sub, trail): (String, String, AnyElement) = match &req.ask {
        Ask::Pin | Ask::Passkey => {
            let f = s.field("bt-code", if req.ask == Ask::Pin { "PIN (often 0000)" } else { "6-digit passkey" }, false, cx);
            let trail = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(field_box(f, 140.))
                .child(button("bt-ask-no", "Cancel", cx, answer(Answer::No)))
                .child(prominent("bt-ask-ok", "Pair", cx, |t, _, cx| t.bt_send_code(cx)))
                .into_any_element();
            (format!("Pair with {}", req.device), if req.ask == Ask::Pin { "Enter the PIN from the device or its manual".into() } else { "Enter the passkey the device shows".into() }, trail)
        }
        Ask::Confirm(n) => (
            format!("Does {} show {:06}?", req.device, n),
            "Pair only if both numbers match".into(),
            div().flex().gap(px(8.)).child(button("bt-ask-no", "No", cx, answer(Answer::No))).child(prominent("bt-ask-ok", "Pair", cx, answer(Answer::Yes))).into_any_element(),
        ),
        Ask::Show(code) => (
            format!("Type {code} on {}", req.device),
            "Then press Enter on it".into(),
            button("bt-ask-no", "Cancel", cx, answer(Answer::No)).into_any_element(),
        ),
        Ask::Authorize => (
            format!("{} wants to connect", req.device),
            "Allow only a device you are pairing right now".into(),
            div().flex().gap(px(8.)).child(button("bt-ask-no", "Decline", cx, answer(Answer::No))).child(prominent("bt-ask-ok", "Allow", cx, answer(Answer::Yes))).into_any_element(),
        ),
    };
    Some(row_sub(title, sub, trail).into_any_element())
}

impl Settings {
    pub fn bt_send_code(&mut self, _cx: &mut Context<Settings>) {
        let code = self.field_text("bt-code", _cx).trim().to_string();
        if code.is_empty() {
            return;
        }
        if let Some(a) = &self.bt_agent {
            a.answer(lumen_status::bt_agent::Answer::Text(code));
        }
    }
}
