//! Appearance, Control Center & Menu Bar, Wallpaper, Desktop & Dock, Displays.

use super::*;
use crate::{conf::DisplayConf, widgets::*};
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, ObjectFit, Window};
use lumen_ui::theme::pal;

pub fn appearance(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let scheme = crate::conf::gsettings_get("org.gnome.desktop.interface", "color-scheme");
    let mode = if scheme.contains("dark") { 1 } else if scheme.contains("light") { 0 } else { 2 };
    let mut col = div().flex().flex_col().child(header(Page::Appearance, "Light or dark, the accent colour and how much Liquid Glass."));
    col = col.child(rows(vec![
        row("Appearance", seg("scheme", &["Light", "Dark", "Auto"], mode, window, cx, |_, i, _| {
            let v = ["'prefer-light'", "'prefer-dark'", "'default'"][i];
            crate::conf::gsettings_set("org.gnome.desktop.interface", "color-scheme", v);
        }))
        .into_any_element(),
        row("Accent colour", accent_row(window, cx)).into_any_element(),
    ]));
    col = col.child(section("Liquid Glass")).child(rows(vec![
        row_sub("Frost", "How much glass blurs what is behind it", conf_seg("frost", &[("Subtle", "2"), ("Standard", "3"), ("Heavy", "4"), ("Max", "5")], "3", s, window, cx)).into_any_element(),
    ]));
    col = col.child(section("Accessibility")).child(rows(vec![row_sub("Reduce motion", "Fades instead of springs, morphs and zooms", conf_toggle("reduce_motion", false, s, window, cx)).into_any_element()]));
    col.into_any_element()
}

const ACCENTS: [(&str, u32); 9] = [("blue", 0x0a84ff), ("purple", 0xbf5af2), ("pink", 0xff375f), ("red", 0xff453a), ("orange", 0xff9f0a), ("yellow", 0xffd60a), ("green", 0x30d158), ("teal", 0x40c8e0), ("slate", 0x8e8e93)];

fn accent_row(_window: &Window, cx: &mut Context<Settings>) -> AnyElement {
    let cur = crate::conf::gsettings_get("org.gnome.desktop.interface", "accent-color").trim_matches('\'').to_string();
    let mut d = div().flex().gap(px(8.));
    for (name, col) in ACCENTS {
        let on = cur == name || (cur.is_empty() && name == "blue");
        d = d.child(
            div()
                .id(gpui::SharedString::from(format!("accent-{name}")))
                .size(px(20.))
                .rounded_full()
                .bg(rgb(col))
                .cursor_pointer()
                .when(on, |d| d.border_2().border_color(rgb(pal().text)))
                .on_click(cx.listener(move |_, _, _, cx| {
                    crate::conf::gsettings_set("org.gnome.desktop.interface", "accent-color", &format!("'{name}'"));
                    cx.notify();
                })),
        );
    }
    d.into_any_element()
}

pub fn menubar(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::MenuBar, "What the menu bar shows. Everything stays in Control Center."));
    col = col.child(section("Menu Bar Items")).child(rows(vec![
        row("Wi-Fi", conf_toggle("bar_wifi", true, s, window, cx)).into_any_element(),
        row("Bluetooth", conf_toggle("bar_bluetooth", true, s, window, cx)).into_any_element(),
        row("Sound", conf_toggle("bar_sound", true, s, window, cx)).into_any_element(),
        row("Battery", conf_toggle("bar_battery", true, s, window, cx)).into_any_element(),
        row("Battery percentage", conf_toggle("bar_battery_percent", true, s, window, cx)).into_any_element(),
        row("Keyboard layout (with more than one)", conf_toggle("bar_keyboard", true, s, window, cx)).into_any_element(),
        row("Spotlight search", conf_toggle("bar_search", true, s, window, cx)).into_any_element(),
    ]));
    col = col.child(section("Clock")).child(rows(vec![
        row("Show the date", conf_toggle("clock_date", true, s, window, cx)).into_any_element(),
        row("Show the day of the week", conf_toggle("clock_weekday", true, s, window, cx)).into_any_element(),
        row("24-hour time", conf_toggle("clock_24h", true, s, window, cx)).into_any_element(),
        row("Show seconds", conf_toggle("clock_seconds", false, s, window, cx)).into_any_element(),
    ]));
    col = col.child(section("Look")).child(rows(vec![row_sub("Menu bar background", "Clear is macOS Tahoe's default", conf_seg("menu_bar", &[("Clear", "clear"), ("Tinted", "tinted"), ("Glass", "glass")], "clear", s, window, cx)).into_any_element()]));
    col.into_any_element()
}

/// A wallpaper's small picture: the freedesktop thumbnail if one exists (Lumen Files makes
/// them), else the file.
fn thumb_of(p: &std::path::Path) -> std::path::PathBuf {
    use md5::Digest;
    let uri = format!("file://{}", p.display());
    let hash: String = md5::Md5::digest(uri.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    for size in ["large", "x-large", "normal"] {
        let t = dirs::cache_dir().unwrap_or_default().join("thumbnails").join(size).join(format!("{hash}.png"));
        if t.is_file() {
            return t;
        }
    }
    p.to_path_buf()
}

pub fn wallpaper(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let walls = s.cache.wallpapers.get_or_insert_with(crate::sys::wallpapers).clone();
    let cur = s.conf.str("wallpaper", "gnome");
    let mut col = div().flex().flex_col().child(header(Page::Wallpaper, "Shown on every display; the live sun moves with the day and the music."));
    let sun = || div().size_full().bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgb(0xfe8768), 0.), gpui::linear_color_stop(rgb(0x52003a), 1.)));
    let mut grid = div().flex().flex_wrap().gap(px(12.));
    for (id, path) in walls {
        let on = id == cur;
        let pic: AnyElement = match &path {
            Some(p) => img(thumb_of(p)).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => sun().into_any_element(),
        };
        let label = match id.as_str() {
            "sun" => "Live Sun".to_string(),
            "gnome" => "Same as GNOME".to_string(),
            _ => {
                let p = std::path::Path::new(&id);
                let stem = p.file_stem().map(|s| s.to_string_lossy().replace(['-', '_'], " ")).unwrap_or_default();
                // Themes ship "vnc/d.png" + "vnc/l.png": name them by folder.
                match (stem.len() <= 2, p.parent().and_then(|d| d.file_name())) {
                    (true, Some(dir)) => format!("{} {}", dir.to_string_lossy(), match stem.as_str() { "d" => "dark", "l" => "light", x => x }),
                    _ => stem,
                }
            }
        };
        let id2 = id.clone();
        grid = grid.child(
            div()
                .id(gpui::SharedString::from(format!("wall-{id}")))
                .w(px(168.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .cursor_pointer()
                .on_click(cx.listener(move |t, _, _, _| t.conf.set("wallpaper", &id2)))
                .child(div().w(px(168.)).h(px(105.)).rounded(px(8.)).overflow_hidden().border_2().border_color(if on { rgb(pal().accent) } else { rgba(0x00000000).into() }).child(pic))
                .child(div().text_size(px(11.)).text_color(rgb(if on { pal().text } else { pal().text_dim })).truncate().child(label)),
        );
    }
    col = col.child(grid);
    if cur == "sun" {
        let strength: f32 = s.conf.num("wall_strength", 0.5);
        col = col.child(section("Live Sun")).child(rows(vec![
            row("Live", conf_toggle("wall_live", true, s, window, cx)).into_any_element(),
            row_sub("Follows the sun", "Else follows light and dark mode", toggle("wall-daytime", s.conf.str("wall_daytime", "sun") == "sun", window, cx, |t, v, _| t.conf.set("wall_daytime", if v { "sun" } else { "scheme" }))).into_any_element(),
            row("Moves with the music", conf_toggle("wall_music", true, s, window, cx)).into_any_element(),
            row("Drifts without music", conf_toggle("wall_motion", true, s, window, cx)).into_any_element(),
            row("How much", slide("wall-strength", strength, 200., window, cx, |t, v, _| t.conf.set("wall_strength", &format!("{v:.2}")))).into_any_element(),
            row("On battery", conf_seg("wall_battery", &[("As on power", "full"), ("Calm", "calm"), ("Still", "still")], "calm", s, window, cx)).into_any_element(),
        ]));
        let size: f32 = s.conf.num("wall_size", 1.0);
        let speed: f32 = s.conf.num("wall_speed", 1.0);
        col = col.child(section("Look")).child(rows(vec![
            row("Style", conf_seg("wall_style", &[("Classic", "classic"), ("Rings", "rings"), ("Eclipse", "eclipse"), ("Bloom", "bloom"), ("Rays", "rays")], "classic", s, window, cx)).into_any_element(),
            row_sub("Colours", palette_name(&s.conf.str("wall_colours", "gnome")), palette_row(s, cx)).into_any_element(),
            row_sub("Grain", "The dither's dots", conf_seg("wall_grain", &[("Fine", "fine"), ("Classic", "classic"), ("Chunky", "chunky"), ("Smooth", "smooth")], "classic", s, window, cx)).into_any_element(),
            row("Sun", conf_seg("wall_sun", &[("Low", "low"), ("Centre", "centre"), ("High", "high")], "low", s, window, cx)).into_any_element(),
            row("Size", slide("wall-size", ((size - 0.4) / 2.1).clamp(0.0, 1.0), 200., window, cx, |t, v, _| t.conf.set("wall_size", &format!("{:.2}", 0.4 + v * 2.1)))).into_any_element(),
            row_sub("Drift speed", "Without music", slide("wall-speed", (speed / 2.0).clamp(0.0, 1.0), 200., window, cx, |t, v, _| t.conf.set("wall_speed", &format!("{:.2}", v * 2.0)))).into_any_element(),
        ]));
        col = col.child(section("Music")).child(rows(vec![
            row_sub("Beat", "Classic is the first live sun: soft, a wave a bar", conf_seg("wall_beat", &[("Classic", "classic"), ("Lively", "lively"), ("Punchy", "punchy")], "lively", s, window, cx)).into_any_element(),
        ]));
        col = col.child(note("Lively and Punchy follow WetOwl's beats at any tempo; other players only make the sun breathe."));
    }
    col.child(note("Pictures come from ~/Pictures/Wallpapers and /usr/share/backgrounds.")).into_any_element()
}

/// The sun's colours: (value, name, swatch gradient dark..light; None = the accent).
const PALETTES: [(&str, &str, Option<[u32; 2]>); 8] = [
    ("gnome", "GNOME's colours", Some([0xfe8768, 0x52003a])),
    ("accent", "The accent colour", None),
    ("record", "The cover of what plays", Some([0x3a7bd5, 0xd04b98])),
    ("ember", "Ember", Some([0xffd98a, 0x6a0f22])),
    ("ocean", "Ocean", Some([0xdcfbff, 0x0c3d72])),
    ("dusk", "Dusk", Some([0xffd6e4, 0x45166e])),
    ("aurora", "Aurora", Some([0xeeffdc, 0x0b4f3e])),
    ("mono", "Mono", Some([0xfafafa, 0x3a3a3a])),
];

fn palette_name(v: &str) -> &'static str {
    PALETTES.iter().find(|p| p.0 == v).map(|p| p.1).unwrap_or(PALETTES[0].1)
}

fn palette_row(s: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let cur = s.conf.str("wall_colours", "gnome");
    let mut d = div().flex().gap(px(8.));
    for (value, _, stops) in PALETTES {
        let [a, b] = stops.unwrap_or([pal().accent, pal().accent]);
        d = d.child(
            div()
                .id(gpui::SharedString::from(format!("wall-colours-{value}")))
                .size(px(20.))
                .rounded_full()
                .bg(gpui::linear_gradient(180., gpui::linear_color_stop(rgb(a), 0.), gpui::linear_color_stop(rgb(b), 1.)))
                .cursor_pointer()
                .when(cur == value, |d| d.border_2().border_color(rgb(pal().text)))
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.conf.set("wall_colours", value);
                    cx.notify();
                })),
        );
    }
    d.into_any_element()
}

pub fn dock(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let mut col = div().flex().flex_col().child(header(Page::Dock, "The dock, the screen's corners and windows."));
    col = col.child(section("Dock")).child(rows(vec![
        row_sub("Magnification", "Icons swell under the pointer", conf_toggle("dock_magnify", true, s, window, cx)).into_any_element(),
    ]));
    col = col.child(section("Apps in the Dock")).child(rows(dock_rows(s, cx))).child(note("Add an app: right-click its icon in the dock while it runs › Keep in Dock."));
    col = col.child(section("Screen")).child(rows(vec![row_sub("Rounded screen corners", "Black corners like a Mac's display", conf_seg("screen_corners", &[("Off", "0"), ("Small", "8"), ("Medium", "12"), ("Large", "18")], "12", s, window, cx)).into_any_element()]));
    col = col.child(section("Windows")).child(note("Drag a window to a screen edge to fill half of it, to the top to fill it. Super (or three fingers up) opens Mission Control; hold Super and press Tab to switch apps."));
    col.into_any_element()
}

/// The kept apps with their names, to reorder or remove (written to ~/.config/lumen/dock.conf).
fn dock_rows(s: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let all = s.cache.apps.get_or_insert_with(crate::sys::apps).clone();
    let list = crate::sys::dock_apps();
    let n = list.len();
    let mut v = Vec::new();
    for (i, id) in list.iter().enumerate() {
        let name = all.iter().find(|a| a.id.trim_end_matches(".desktop").eq_ignore_ascii_case(id)).map(|a| a.name.clone()).unwrap_or_else(|| id.clone());
        let edit = move |f: fn(&mut Vec<String>, usize)| {
            move |_: &mut Settings, _: &mut Window, _: &mut Context<Settings>| {
                let mut l = crate::sys::dock_apps();
                if i < l.len() {
                    f(&mut l, i);
                    crate::sys::set_dock_apps(&l);
                }
            }
        };
        let trail = div()
            .flex()
            .gap(px(6.))
            .when(i > 0, |d| d.child(button(format!("dock-up-{i}"), "↑", cx, edit(|l, i| l.swap(i, i - 1)))))
            .when(i + 1 < n, |d| d.child(button(format!("dock-down-{i}"), "↓", cx, edit(|l, i| l.swap(i, i + 1)))))
            .child(button(format!("dock-rm-{i}"), "Remove", cx, edit(|l, i| {
                l.remove(i);
            })));
        v.push(row_sub(name, id.clone(), trail).into_any_element());
    }
    if v.is_empty() {
        v.push(row("No apps kept", none()).into_any_element());
    }
    v
}

// ---------- displays ----------

const SCALES: [f64; 5] = [2.0, 1.75, 1.5, 1.25, 1.0];

impl Settings {
    /// Changes one display's conf, remembering the old one for 15 s (mode/scale changes can
    /// leave a display unusable: they revert unless kept).
    fn change_display(&mut self, name: &str, f: impl FnOnce(&mut DisplayConf), guarded: bool) {
        let old = self.conf.display(name);
        let mut d = old.clone();
        f(&mut d);
        if d == old {
            return;
        }
        if guarded && self.revert.is_none() {
            self.revert = Some((name.to_string(), old, std::time::Instant::now()));
        }
        self.conf.set_display(name, &d);
    }

    pub fn revert_display(&mut self, cx: &mut Context<Settings>) {
        if let Some((name, old, _)) = self.revert.take() {
            self.conf.set_display(&name, &old);
            cx.notify();
        }
    }
}

pub fn displays(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let screens = s.cache.screens.clone();
    let mut col = div().flex().flex_col().child(header(Page::Displays, "Arrangement, resolution, text size, brightness and Night Shift."));
    if let Some((_, _, at)) = &s.revert {
        let left = 15u64.saturating_sub(at.elapsed().as_secs());
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(12.))
                .mb(px(12.))
                .rounded(px(10.))
                .bg(rgba(pal().accent_drop))
                .child(div().flex_1().text_size(px(13.)).child(format!("Keep these display settings? Going back in {left} s.")))
                .child(button("revert", "Revert", cx, |t, _, cx| t.revert_display(cx)))
                .child(prominent("keep", "Keep", cx, |t, _, _| t.revert = None)),
        );
    }
    if screens.is_empty() {
        return col.child(note("Lumen hasn't published its displays (is Lumen running?).")).into_any_element();
    }
    // The arrangement map: each display to scale; click picks it.
    let (minx, miny) = (screens.iter().map(|d| d.at.0).min().unwrap_or(0), screens.iter().map(|d| d.at.1).min().unwrap_or(0));
    let (maxx, maxy) = (screens.iter().map(|d| d.at.0 + d.size.0).max().unwrap_or(1), screens.iter().map(|d| d.at.1 + d.size.1).max().unwrap_or(1));
    let k = (480.0 / (maxx - minx).max(1) as f32).min(150.0 / (maxy - miny).max(1) as f32);
    let mut map = div().relative().w(px(((maxx - minx) as f32 * k).max(10.))).h(px(((maxy - miny) as f32 * k).max(10.)));
    for (i, d) in screens.iter().enumerate() {
        let on = i == s.pick;
        map = map.child(
            div()
                .id(gpui::SharedString::from(format!("map-{}", d.name)))
                .absolute()
                .left(px((d.at.0 - minx) as f32 * k))
                .top(px((d.at.1 - miny) as f32 * k))
                .w(px(d.size.0 as f32 * k - 4.))
                .h(px(d.size.1 as f32 * k - 4.))
                .rounded(px(6.))
                .bg(rgb(if d.off { 0x3a3a3c } else { 0x2c5fa8 }))
                .border_2()
                .border_color(if on { rgb(pal().accent) } else { rgba(0xffffff30).into() })
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .child(d.label.clone())
                .on_click(cx.listener(move |t, _, _, _| t.pick = i)),
        );
    }
    col = col.child(div().flex().justify_center().p(px(16.)).mb(px(8.)).rounded(px(10.)).bg(rgba(if pal().dark { 0xffffff08 } else { 0x00000008 })).child(map));
    let Some(d) = screens.get(s.pick.min(screens.len() - 1)).cloned() else { return col.into_any_element() };
    let name = d.name.clone();
    let others_on = screens.iter().any(|o| o.name != d.name && !o.off);
    let mut first: Vec<AnyElement> = Vec::new();
    if others_on || d.off {
        let n = name.clone();
        first.push(row("Use this display", toggle(format!("use-{name}"), !d.off, window, cx, move |t, on, _| t.change_display(&n, |c| c.off = !on, false))).into_any_element());
    }
    if !d.off {
        // Larger Text … More Space.
        let sel = SCALES.iter().position(|x| (x - d.scale).abs() < 0.01).unwrap_or(usize::MAX);
        let n = name.clone();
        first.push(
            row_sub("Scale (larger text … more space)", format!("Looks like {}×{}", (d.mode.0 as f64 / d.scale).round(), (d.mode.1 as f64 / d.scale).round()), seg(format!("scale-{name}"), &["200 %", "175 %", "150 %", "125 %", "100 %"], sel, window, cx, move |t, i, _| t.change_display(&n, |c| c.scale = Some(SCALES[i]), true)))
                .into_any_element(),
        );
        let mut sizes: Vec<(i32, i32)> = Vec::new();
        for m in &d.modes {
            if !sizes.contains(&(m.0, m.1)) {
                sizes.push((m.0, m.1));
            }
        }
        sizes.truncate(4);
        if sizes.len() > 1 {
            let labels: Vec<String> = sizes.iter().map(|(w, h)| format!("{w}×{h}")).collect();
            let lr: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
            let sel = sizes.iter().position(|s| (s.0, s.1) == (d.mode.0, d.mode.1)).unwrap_or(usize::MAX);
            let (n, modes) = (name.clone(), d.modes.clone());
            first.push(
                row("Resolution", seg(format!("res-{name}"), &lr, sel, window, cx, move |t, i, _| {
                    let (w, h) = sizes[i];
                    let hz = modes.iter().filter(|m| (m.0, m.1) == (w, h)).map(|m| m.2).max().unwrap_or(60);
                    t.change_display(&n, |c| c.mode = Some((w, h, hz)), true);
                }))
                .into_any_element(),
            );
        }
        let mut rates: Vec<i32> = d.modes.iter().filter(|m| (m.0, m.1) == (d.mode.0, d.mode.1)).map(|m| m.2).collect();
        rates.sort_by(|a, b| b.cmp(a));
        rates.dedup();
        rates.truncate(5);
        if rates.len() > 1 {
            let labels: Vec<String> = rates.iter().map(|r| format!("{r} Hz")).collect();
            let lr: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
            let sel = rates.iter().position(|r| *r == d.mode.2).unwrap_or(usize::MAX);
            let (n, mode) = (name.clone(), d.mode);
            first.push(row("Refresh rate", seg(format!("hz-{name}"), &lr, sel, window, cx, move |t, i, _| t.change_display(&n, |c| c.mode = Some((mode.0, mode.1, rates[i])), true))).into_any_element());
        } else {
            first.push(row("Refresh rate", value(format!("{} Hz", d.mode.2))).into_any_element());
        }
        if screens.len() > 1 && !d.main {
            let side = s.conf.display(&name).side.unwrap_or_default();
            let sides = ["left", "right", "above", "below"];
            let sel = sides.iter().position(|x| *x == side).unwrap_or(usize::MAX);
            let n = name.clone();
            first.push(row_sub("Position", "Next to the main display", seg(format!("side-{name}"), &["Left", "Right", "Above", "Below"], sel, window, cx, move |t, i, _| t.change_display(&n, |c| {
                c.side = Some(sides[i].to_string());
                c.at = None;
            }, true))).into_any_element());
        }
        if d.builtin {
            if let Some((dev, cur, max)) = s.cache.backlight.clone() {
                first.push(row("Brightness", slide("brightness", cur as f32 / max.max(1) as f32, 220., window, cx, move |t, v, _| {
                    let val = ((v * max as f32).round() as u32).max(max / 20);
                    crate::sys::set_backlight(&dev, val);
                    if let Some(b) = t.cache.backlight.as_mut() {
                        b.1 = val;
                    }
                })).into_any_element());
            }
        }
    }
    col = col.child(section(format!("{}{}", d.label, if d.main { " (main)" } else { "" }))).child(rows(first));
    let night = s.conf.str("night_shift", "off");
    let temp: f32 = s.conf.num("night_temp", 4000.0);
    col = col.child(section("Night Shift")).child(rows(vec![
        row("Turn on now", toggle("night", night == "on", window, cx, |t, v, _| t.conf.set("night_shift", if v { "on" } else { "off" }))).into_any_element(),
        row_sub("Every night", "From 21:00 to 07:00", toggle("night-auto", night == "auto", window, cx, |t, v, _| t.conf.set("night_shift", if v { "auto" } else { "off" }))).into_any_element(),
        row("Colour temperature", div().flex().items_center().gap(px(8.)).child(value("Less warm")).child(slide("warmth", ((6500.0 - temp) / 3800.0).clamp(0.0, 1.0), 180., window, cx, |t, v, _| t.conf.set("night_temp", &format!("{}", (6500.0 - v * 3800.0).round() as u32)))).child(value("More warm"))).into_any_element(),
    ]));
    col.into_any_element()
}
