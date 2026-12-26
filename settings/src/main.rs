//! Lumen Settings: Lumen's own System Settings, a standalone app (its own window in the dock,
//! Alt+Tab and Mission Control) laid out as macOS Tahoe's: a sidebar with search and coloured
//! sections, one page at a time. Everything Lumen needs lives here, so GNOME Settings is never
//! opened on Lumen.
//!
//! - Lumen's own options go to ~/.config/lumen/settings.conf (conf.rs), which the compositor
//!   and shell watch; GNOME keys that GTK/Qt apps and portals read are kept in step.
//! - Network, Bluetooth, sound, power and privacy come from lumen-status (D-Bus signals, shared
//!   with the menu bar and Control Center), and change through the services' own tools.
//! - Privileged changes (time zone, device name, locale) go through systemd's D-Bus services,
//!   which ask Lumen's polkit agent.
//!
//! `lumen-settings [PAGE]` opens a page (wifi, bluetooth, sound, displays, battery, …); a
//! second launch hands its page to the running window. Tests: `LUMEN_STATUS_FAKE=<scenario>`,
//! `LUMEN_SETTINGS_DRY=1` (changes nothing), `XDG_CONFIG_HOME` for a scratch settings.conf,
//! `LUMEN_SETTINGS_BT_ASK=pin|passkey|confirm|show|authorize` (a pairing sheet without a
//! device), `LUMEN_SETTINGS_JOIN=<ssid>` (that network's join sheet open).

mod conf;
mod pages;
mod scan;
mod sys;
mod widgets;

use gpui::{actions, div, prelude::*, px, rgb, App, Context, Entity, FocusHandle, Focusable, KeyBinding, ScrollHandle, Subscription, Window};
use lumen_ui::{chrome, controls, input::{InputEvent, TextInput}, theme::pal};
use std::collections::HashMap;
use std::time::Instant;

actions!(settings, [Back, Forward, Find, Close, Quit, NextPage, PrevPage]);

pub fn dry() -> bool {
    std::env::var_os("LUMEN_SETTINGS_DRY").is_some() || lumen_status::cmd::dry()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Wifi,
    Network,
    Bluetooth,
    Notifications,
    Sound,
    Focus,
    Appearance,
    MenuBar,
    Wallpaper,
    Dock,
    Displays,
    Battery,
    Lock,
    Users,
    Privacy,
    AirDrop,
    Keyboard,
    Trackpad,
    Apps,
    DateTime,
    Region,
    Storage,
    About,
}

/// Sidebar groups, in order.
const GROUPS: &[&[Page]] = &[
    &[Page::Wifi, Page::Network, Page::Bluetooth],
    &[Page::Notifications, Page::Sound, Page::Focus],
    &[Page::Appearance, Page::MenuBar, Page::Wallpaper, Page::Dock, Page::Displays],
    &[Page::Battery],
    &[Page::Lock, Page::Users, Page::Privacy, Page::AirDrop],
    &[Page::Keyboard, Page::Trackpad],
    &[Page::Apps, Page::DateTime, Page::Region, Page::Storage, Page::About],
];

impl Page {
    pub fn all() -> Vec<Page> {
        GROUPS.iter().flat_map(|g| g.iter().copied()).collect()
    }
    pub fn id(self) -> &'static str {
        match self {
            Page::Wifi => "wifi",
            Page::Network => "network",
            Page::Bluetooth => "bluetooth",
            Page::Notifications => "notifications",
            Page::Sound => "sound",
            Page::Focus => "focus",
            Page::Appearance => "appearance",
            Page::MenuBar => "menubar",
            Page::Wallpaper => "wallpaper",
            Page::Dock => "dock",
            Page::Displays => "displays",
            Page::Battery => "battery",
            Page::Lock => "lock",
            Page::Users => "users",
            Page::Privacy => "privacy",
            Page::AirDrop => "airdrop",
            Page::Keyboard => "keyboard",
            Page::Trackpad => "trackpad",
            Page::Apps => "apps",
            Page::DateTime => "datetime",
            Page::Region => "region",
            Page::Storage => "storage",
            Page::About => "about",
        }
    }
    pub fn from_id(s: &str) -> Option<Page> {
        let s = s.trim().trim_start_matches("lumen-settings://").trim_end_matches('/').split('/').next().unwrap_or("");
        // Older names (Control Center, GNOME panel names).
        let s = match s {
            "bt" => "bluetooth",
            "display" => "displays",
            "power" | "energy" => "battery",
            "mouse" => "trackpad",
            "lock-screen" => "lock",
            "default-apps" => "apps",
            "region-language" | "language" => "region",
            "info" | "system" => "about",
            "background" => "wallpaper",
            "multitasking" => "dock",
            "wired" | "vpn" => "network",
            "online-accounts" | "sharing" => "airdrop",
            x => x,
        };
        Page::all().into_iter().find(|p| p.id() == s)
    }
    pub fn title(self) -> &'static str {
        match self {
            Page::Wifi => "Wi-Fi",
            Page::Network => "Network",
            Page::Bluetooth => "Bluetooth",
            Page::Notifications => "Notifications",
            Page::Sound => "Sound",
            Page::Focus => "Focus",
            Page::Appearance => "Appearance",
            Page::MenuBar => "Control Center & Menu Bar",
            Page::Wallpaper => "Wallpaper",
            Page::Dock => "Desktop & Dock",
            Page::Displays => "Displays",
            Page::Battery => "Battery",
            Page::Lock => "Lock Screen",
            Page::Users => "Users & Login",
            Page::Privacy => "Privacy & Security",
            Page::AirDrop => "AirDrop & Sharing",
            Page::Keyboard => "Keyboard",
            Page::Trackpad => "Trackpad & Mouse",
            Page::Apps => "Default Apps",
            Page::DateTime => "Date & Time",
            Page::Region => "Language & Region",
            Page::Storage => "Storage",
            Page::About => "About",
        }
    }
    /// The symbolic icon on its coloured square.
    pub fn symbol(self) -> &'static str {
        match self {
            Page::Wifi => "network-wireless",
            Page::Network => "network-wired",
            Page::Bluetooth => "bluetooth-active",
            Page::Notifications => "preferences-system-notifications",
            Page::Sound => "audio-volume-high",
            Page::Focus => "weather-clear-night",
            Page::Appearance => "preferences-desktop-appearance",
            Page::MenuBar => "view-app-grid",
            Page::Wallpaper => "preferences-desktop-wallpaper",
            Page::Dock => "user-desktop",
            Page::Displays => "video-display",
            Page::Battery => "battery-full",
            Page::Lock => "system-lock-screen",
            Page::Users => "system-users",
            Page::Privacy => "preferences-system-privacy",
            Page::AirDrop => "network-wireless",
            Page::Keyboard => "input-keyboard",
            Page::Trackpad => "input-touchpad",
            Page::Apps => "applications-system",
            Page::DateTime => "preferences-system-time",
            Page::Region => "preferences-desktop-locale",
            Page::Storage => "drive-harddisk",
            Page::About => "help-about",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Page::Wifi | Page::Network | Page::Bluetooth | Page::AirDrop | Page::Displays => 0x0a84ff,
            Page::Notifications => 0xff3b30,
            Page::Sound => 0xff2d55,
            Page::Focus => 0x5e5ce6,
            Page::Appearance | Page::Dock | Page::Lock | Page::MenuBar => 0x3a3a3c,
            Page::Wallpaper => 0x32ade6,
            Page::Battery => 0x34c759,
            Page::Users => 0x8e8e93,
            Page::Privacy => 0x0a84ff,
            Page::Keyboard | Page::Trackpad | Page::Apps | Page::Storage | Page::About => 0x8e8e93,
            Page::DateTime => 0x8e8e93,
            Page::Region => 0x0a84ff,
        }
    }
    /// Words a search finds the page by (its rows).
    pub fn keywords(self) -> &'static str {
        match self {
            Page::Wifi => "wireless wlan network join password hidden known forget internet ssid hotspot",
            Page::Network => "ethernet wired lan vpn wireguard openvpn import proxy ip dns airplane",
            Page::Bluetooth => "pair devices headphones airpods mouse keyboard controller connect noise cancellation transparency",
            Page::Notifications => "banners previews alerts apps badges sounds",
            Page::Sound => "volume output input microphone speakers headphones alert balance mute apps",
            Page::Focus => "do not disturb dnd schedule quiet",
            Page::Appearance => "dark light mode accent glass frost transparency motion reduce theme",
            Page::MenuBar => "control center menu bar clock battery percentage icons wifi bluetooth seconds date",
            Page::Wallpaper => "background picture live sun desktop",
            Page::Dock => "magnification hot corners screen corners mission control tiling windows",
            Page::Displays => "resolution refresh rate scale arrangement brightness night shift mirror main",
            Page::Battery => "power energy low power mode profile charge limit health sleep",
            Page::Lock => "idle lock screen saver password require",
            Page::Users => "account password picture name login fingerprint",
            Page::Privacy => "camera microphone location screen recording permissions",
            Page::AirDrop => "localsend share receive discoverable name remote login ssh",
            Page::Keyboard => "repeat delay layouts input sources shortcuts caps lock backlight",
            Page::Trackpad => "tap click natural scrolling speed pointer mouse",
            Page::Apps => "default browser mail files terminal music video images pdf",
            Page::DateTime => "time zone clock ntp automatic 24-hour",
            Page::Region => "language locale formats region",
            Page::Storage => "disk space trash free",
            Page::About => "name hostname computer cpu memory graphics version kernel",
        }
    }
    fn matches(self, q: &str) -> bool {
        let q = q.to_lowercase();
        q.split_whitespace().all(|w| self.title().to_lowercase().contains(w) || self.keywords().contains(w))
    }
}

/// Lists read once when a page first needs them (they cost a process or a disk walk).
#[derive(Default)]
pub struct Cache {
    pub wallpapers: Option<Vec<(String, Option<std::path::PathBuf>)>>,
    pub apps: Option<Vec<sys::DesktopApp>>,
    pub defaults: HashMap<String, String>,
    pub zones: Option<Vec<String>>,
    pub time: Option<sys::Time>,
    pub locales: Option<Vec<String>>,
    pub locale: Option<(String, String)>,
    pub layouts: Option<Vec<(String, String)>>,
    pub sources: Option<Vec<String>>,
    pub about: Option<sys::About>,
    pub disks: Option<Vec<sys::Disk>>,
    pub trash: Option<u64>,
    pub me: Option<sys::User>,
    pub fingerprint: Option<bool>,
    pub notifying: Option<Vec<String>>,
    pub sshd: Option<bool>,
    pub screens: Vec<sys::Screen>,
    pub backlight: Option<(String, u32, u32)>,
}

pub struct Settings {
    pub page: Page,
    back: Vec<Page>,
    fwd: Vec<Page>,
    focus: FocusHandle,
    search: Entity<TextInput>,
    query: String,
    pub status: lumen_status::Monitor,
    pub st: lumen_status::Status,
    pub conf: conf::Conf,
    pub cache: Cache,
    /// Text fields by name (password, filters, names), made on first use.
    pub fields: HashMap<&'static str, Entity<TextInput>>,
    _subs: Vec<Subscription>,
    /// Commands running (by key) and the ones that failed (message, when).
    pub busy: HashMap<String, Instant>,
    pub errors: HashMap<String, (String, Instant)>,
    /// Wi-Fi: the network whose password sheet is open.
    pub join: Option<String>,
    /// Wi-Fi: that sheet is the WPA-Enterprise one (username, method, certificate).
    pub join_eap: bool,
    /// Wi-Fi: WPA-Enterprise method TTLS (else PEAP).
    pub eap_ttls: bool,
    /// Displays: the display picked.
    pub pick: usize,
    /// Displays: a mode change waiting to be kept (display, old conf, when).
    pub revert: Option<(String, conf::DisplayConf, Instant)>,
    /// Bluetooth: the pairing agent, registered while that page is shown.
    pub bt_agent: Option<std::sync::Arc<lumen_status::bt_agent::Agent>>,
    /// Bluetooth: what a device being paired is asking (from the agent).
    pub bt_ask: Option<lumen_status::bt_agent::Request>,
    pub scroll: ScrollHandle,
    pub bars: Option<u8>,
    /// Storage: the disk analyzer.
    pub disk: pages::storage::Analyzer,
}

impl Settings {
    fn new(page: Page, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("", "Search", cx).bare().search());
        let sub = cx.subscribe(&search, |this: &mut Settings, input, ev: &InputEvent, cx| match ev {
            InputEvent::Changed => {
                this.query = input.read(cx).text().to_string();
                cx.notify();
            }
            InputEvent::Submit => {
                // Enter: the first page found.
                if let Some(p) = Page::all().into_iter().find(|p| p.matches(&this.query)) {
                    this.go(p, cx);
                }
            }
            InputEvent::Cancel => {
                input.update(cx, |i, cx| i.set_text("", cx));
            }
        });
        let status = lumen_status::Monitor::start(None);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let tx = std::sync::Mutex::new(tx);
        status.set_waker(std::sync::Arc::new(move || {
            let _ = tx.lock().unwrap().unbounded_send(());
        }));
        // Status changes redraw at once.
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while rx.next().await.is_some() {
                while rx.try_recv().is_ok() {}
                if this.update(cx, |t, cx| {
                    t.st = t.status.get();
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        // settings.conf changed elsewhere (Control Center, by hand); displays re-read.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            let alive = this.update(cx, |t, cx| {
                let mut changed = false;
                if t.conf.stale() {
                    t.conf = conf::Conf::load();
                    changed = true;
                }
                if t.page == Page::Displays {
                    let s = sys::screens();
                    if s != t.cache.screens {
                        t.cache.screens = s;
                        changed = true;
                    }
                }
                if let Some((_, _, at)) = &t.revert {
                    changed |= at.elapsed().as_secs() <= 16;
                    if at.elapsed().as_secs() >= 15 {
                        t.revert_display(cx);
                    }
                }
                let ask = t.bt_agent.as_ref().and_then(|a| a.current());
                if ask != t.bt_ask {
                    if ask.as_ref().is_some_and(|a| matches!(a.ask, lumen_status::bt_agent::Ask::Pin | lumen_status::bt_agent::Ask::Passkey)) {
                        t.set_field("bt-code", "", cx);
                    }
                    t.bt_ask = ask;
                    changed = true;
                }
                let before = t.errors.len();
                t.errors.retain(|_, (_, at)| at.elapsed().as_secs() < 12);
                changed |= before != t.errors.len();
                if changed {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        let mut s = Settings {
            page,
            back: Vec::new(),
            fwd: Vec::new(),
            focus: cx.focus_handle(),
            search,
            query: String::new(),
            st: status.get(),
            status,
            conf: conf::Conf::load(),
            cache: Cache::default(),
            fields: HashMap::new(),
            _subs: vec![sub],
            busy: HashMap::new(),
            errors: HashMap::new(),
            join: None,
            join_eap: false,
            eap_ttls: false,
            pick: 0,
            revert: None,
            bt_agent: None,
            bt_ask: None,
            scroll: ScrollHandle::new(),
            bars: None,
            disk: Default::default(),
        };
        s.entered(cx);
        s
    }

    /// Opens `page` (history kept for Back/Forward).
    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == self.page {
            return;
        }
        self.back.push(self.page);
        self.fwd.clear();
        self.page = page;
        self.entered(cx);
    }

    /// A page was just shown: what it watches.
    fn entered(&mut self, cx: &mut Context<Self>) {
        self.join = std::env::var("LUMEN_SETTINGS_JOIN").ok();
        self.join_eap = self.join.as_deref() == Some("eduroam");
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.status.want(lumen_status::Wants { aps: matches!(self.page, Page::Wifi | Page::Network), discover: self.page == Page::Bluetooth });
        if self.page == Page::Bluetooth {
            if self.bt_agent.is_none() && !lumen_status::cmd::dry() {
                self.bt_agent = lumen_status::bt_agent::Agent::start(|| {}).map(std::sync::Arc::new);
            }
            if let Ok(a) = std::env::var("LUMEN_SETTINGS_BT_ASK") {
                use lumen_status::bt_agent::{Ask, Request};
                let ask = match a.as_str() {
                    "pin" => Ask::Pin,
                    "passkey" => Ask::Passkey,
                    "confirm" => Ask::Confirm(482913),
                    "show" => Ask::Show("204871".into()),
                    _ => Ask::Authorize,
                };
                self.bt_ask = Some(Request { id: 1, device: "JBL PartyBox 300".into(), ask });
            }
        } else {
            self.bt_agent = None;
            self.bt_ask = None;
        }
        if self.page == Page::Storage && self.disk.scan.is_none() && !self.disk.running() {
            let home = dirs::home_dir().unwrap_or_else(|| "/".into());
            self.analyze(home, cx);
        }
        if self.page == Page::Displays {
            self.cache.screens = sys::screens();
            self.cache.backlight = sys::backlight();
        }
        cx.notify();
    }

    fn on_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.back.pop() {
            self.fwd.push(self.page);
            self.page = p;
            self.entered(cx);
        }
    }
    fn on_forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.fwd.pop() {
            self.back.push(self.page);
            self.page = p;
            self.entered(cx);
        }
    }
    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let f = self.search.read(cx).focus_handle(cx);
        window.focus(&f, cx);
    }
    fn on_step(&mut self, by: i32, cx: &mut Context<Self>) {
        let all = Page::all();
        let i = all.iter().position(|p| *p == self.page).unwrap_or(0) as i32;
        let n = all.len() as i32;
        self.go(all[((i + by).rem_euclid(n)) as usize], cx);
    }

    /// A named text field, made once.
    pub fn field(&mut self, name: &'static str, placeholder: &str, secret: bool, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(f) = self.fields.get(name) {
            return f.clone();
        }
        let ph = placeholder.to_string();
        let f = cx.new(|cx| {
            let t = TextInput::new("", ph, cx).tab();
            if secret { t.secret() } else { t }
        });
        let sub = cx.subscribe(&f, move |this: &mut Settings, input, ev: &InputEvent, cx| {
            let text = input.read(cx).text().to_string();
            this.field_event(name, ev, text, cx);
        });
        self._subs.push(sub);
        self.fields.insert(name, f.clone());
        f
    }

    pub fn field_text(&self, name: &'static str, cx: &App) -> String {
        self.fields.get(name).map(|f| f.read(cx).text().to_string()).unwrap_or_default()
    }

    pub fn set_field(&self, name: &'static str, text: &str, cx: &mut Context<Self>) {
        if let Some(f) = self.fields.get(name) {
            let t = text.to_string();
            f.update(cx, |i, cx| i.set_text(t, cx));
        }
    }

    /// Runs `f` off the UI thread; while it runs `key` is busy, its error shows for a while.
    pub fn run(&mut self, key: impl Into<String>, f: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        let key: String = key.into();
        self.busy.insert(key.clone(), Instant::now());
        self.errors.remove(&key);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { f() }).await;
            let _ = this.update(cx, |t, cx| {
                t.busy.remove(&key);
                if let Err(e) = r {
                    t.errors.insert(key, (e, Instant::now()));
                }
                t.status.poke();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.query.trim().to_string();
        let mut list = chrome::sidebar_scroll("sidebar-list");
        let mut first = true;
        for group in GROUPS {
            let pages: Vec<Page> = group.iter().copied().filter(|p| q.is_empty() || p.matches(&q)).collect();
            if pages.is_empty() {
                continue;
            }
            if !first {
                list = list.child(div().h(px(10.)));
            }
            first = false;
            for p in pages {
                let current = p == self.page;
                list = list.child(
                    chrome::sidebar_item_with(gpui::ElementId::Name(p.id().into()), widgets::icon_square(p.symbol(), p.color(), 20.), p.title(), current)
                        .h(px(30.))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(p, cx))),
                );
            }
        }
        if !q.is_empty() && first {
            list = list.child(div().px(px(18.)).pt(px(10.)).text_size(px(12.)).text_color(rgb(pal().text_dim)).child("No Results"));
        }
        chrome::sidebar_pane(window)
            .w(px(232.))
            .child(
                div().px(px(10.)).pb(px(8.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(28.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .bg(gpui::rgba(if pal().dark { 0xffffff12 } else { 0x0000000d }))
                        .child(controls::symbol("edit-find", 13., pal().text_dim))
                        .child(div().flex_1().child(self.search.clone())),
                ),
            )
            .child(list)
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page;
        let body = pages::render(self, window, cx);
        let can_back = !self.back.is_empty();
        let can_fwd = !self.fwd.is_empty();
        chrome::window_root(window)
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_forward))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(|this, _: &NextPage, _, cx| this.on_step(1, cx)))
            .on_action(cx.listener(|this, _: &PrevPage, _, cx| this.on_step(-1, cx)))
            .on_action(|_: &Close, window, _| window.remove_window())
            .on_any_mouse_down(|ev, _, cx| {
                if ev.button == gpui::MouseButton::Left && lumen_ui::menu::is_open() {
                    lumen_ui::menu::close(cx);
                }
            })
            .child(self.sidebar(window, cx))
            .child(
                chrome::main_column()
                    .child(
                        chrome::toolbar()
                            .child(
                                controls::capsule("nav")
                                    .child(controls::capsule_button("nav-back", "go-previous", can_back, false).on_click(cx.listener(|this, _, w, cx| this.on_back(&Back, w, cx))))
                                    .child(controls::capsule_button("nav-fwd", "go-next", can_fwd, false).on_click(cx.listener(|this, _, w, cx| this.on_forward(&Forward, w, cx)))),
                            )
                            .child(chrome::title(page.title())),
                    )
                    .child(
                        div()
                            .id("page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(div().flex().justify_center().px(px(24.)).pb(px(28.)).child(div().w_full().max_w(px(if page == Page::Storage { 1100. } else { widgets::CONTENT_W })).flex().flex_col().child(body))),
                    ),
            )
            .child(lumen_ui::glass::layer())
    }
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn bind_keys(cx: &mut App) {
    let c = Some("Settings");
    cx.bind_keys([
        KeyBinding::new("alt-left", Back, c),
        KeyBinding::new("alt-right", Forward, c),
        KeyBinding::new("ctrl-[", Back, c),
        KeyBinding::new("ctrl-]", Forward, c),
        KeyBinding::new("ctrl-f", Find, c),
        KeyBinding::new("ctrl-w", Close, c),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-pagedown", NextPage, c),
        KeyBinding::new("ctrl-pageup", PrevPage, c),
        KeyBinding::new("ctrl-tab", NextPage, c),
        KeyBinding::new("ctrl-shift-tab", PrevPage, c),
    ]);
}

// ---------- one instance ----------

fn socket_path() -> std::path::PathBuf {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default().replace('/', "_");
    std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join(format!("lumen-settings-{display}.sock"))
}

/// Hands `page` to a running Lumen Settings; true if one took it.
fn hand_off(page: &str) -> bool {
    use std::io::Write;
    match std::os::unix::net::UnixStream::connect(socket_path()) {
        Ok(mut s) => s.write_all(format!("{page}\n").as_bytes()).is_ok(),
        Err(_) => false,
    }
}

/// Pages asked for by later launches.
fn listen() -> futures::channel::mpsc::UnboundedReceiver<String> {
    use std::io::BufRead;
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let p = socket_path();
    let _ = std::fs::remove_file(&p);
    if let Ok(l) = std::os::unix::net::UnixListener::bind(&p) {
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut line = String::new();
                let _ = std::io::BufReader::new(s).read_line(&mut line);
                if tx.unbounded_send(line.trim().to_string()).is_err() {
                    break;
                }
            }
        });
    }
    rx
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    // `lumen-settings --scan PATH`: the disk analyzer's walk alone, timed (for testing).
    if arg == "--scan" {
        let root = std::path::PathBuf::from(std::env::args().nth(2).unwrap_or_else(|| ".".into()));
        let s = scan::scan(&root, &scan::Progress::default());
        println!("{} files, {}, {:.2} s, {} unreadable, {} build folders", s.tree.files, sys::bytes(s.tree.size), s.took.as_secs_f64(), s.denied, s.junk.len());
        for (p, b) in s.biggest.iter().take(5) {
            println!("  {} {}", sys::bytes(*b), p.display());
        }
        if let Ok(xy) = std::env::var("LUMEN_SCAN_PROBE") {
            let (x, y) = xy.split_once(',').map(|(a, b)| (a.parse().unwrap_or(0.), b.parse().unwrap_or(0.))).unwrap_or((0., 0.));
            let tiles = scan::treemap(&s.tree, std::path::Path::new(""), 860., 380., 9000);
            for t in tiles.iter().filter(|t| t.contains(x, y)) {
                println!("  tile {:?} {:?} leaf={} fill={} {:.1}x{:.1} at {:.1},{:.1}", t.rel, t.kind, t.leaf, t.fill, t.w, t.h, t.x, t.y);
            }
        }
        for j in s.junk.iter().take(5) {
            println!("  junk {} {} ({})", sys::bytes(j.size), j.rel.display(), j.what);
        }
        return;
    }
    let page_arg = if arg.is_empty() { std::env::var("LUMEN_SETTINGS_PAGE").unwrap_or_default() } else { arg };
    if hand_off(&page_arg) {
        return;
    }
    let mut asks = listen();
    let page = Page::from_id(&page_arg).unwrap_or(Page::Wifi);
    lumen_ui::app::application().run(move |cx: &mut App| {
        bind_keys(cx);
        lumen_ui::app::init(cx);
        lumen_ui::input::bind_keys(cx);
        lumen_ui::menu::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        let (w, h) = std::env::var("LUMEN_SETTINGS_SIZE").ok().and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))).unwrap_or((920., 660.));
        let mut options = lumen_ui::app::window_options("dev.lumen.Settings", w, h, cx);
        options.window_min_size = Some(gpui::size(px(720.), px(480.)));
        let handle = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                lumen_ui::app::watch_appearance(window);
                let s = Settings::new(page, cx);
                window.focus(&s.focus, cx);
                s
            })
        });
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            let Ok(handle) = handle.await else { return };
            while let Some(ask) = asks.next().await {
                let _ = handle.update(cx, |s, window, cx| {
                    if let Some(p) = Page::from_id(&ask) {
                        s.go(p, cx);
                    }
                    window.activate_window();
                });
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                let _ = std::fs::remove_file(socket_path());
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
