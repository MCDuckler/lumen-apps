//! Starting a Lumen app: the application with icon-theme assets, and window options with
//! client-side decorations.

use gpui::{px, size, App, Application, Bounds, WindowBounds, WindowDecorations, WindowOptions};

/// The GPUI application, able to load icon-theme files by absolute path.
pub fn application() -> Application {
    gpui_platform::application().with_assets(crate::icons::FsAssets)
}

/// Call first in `Application::run`: the bundled fonts, and the palette following the
/// system's light or dark (then call [`watch_appearance`] on each window).
pub fn init(cx: &mut App) {
    crate::fonts::load(cx);
    crate::theme::follow_system(cx.window_appearance());
    // LUMEN_UI_MODE=light|dark|rekordbox pins the palette (tests, screenshots)
    match std::env::var("LUMEN_UI_MODE").as_deref() {
        Ok("light") => crate::theme::set_mode(crate::theme::Mode::Light),
        Ok("dark") => crate::theme::set_mode(crate::theme::Mode::Dark),
        Ok("rekordbox") => crate::theme::set_mode(crate::theme::Mode::Rekordbox),
        _ => {}
    }
    watch_accent(cx);
}

/// The system accent colour (GNOME's `accent-color`, set by Lumen Settings › Appearance),
/// followed live: `gsettings monitor` on a thread, windows redrawn when it changes.
/// LUMEN_UI_ACCENT=<name> pins it (tests).
fn watch_accent(cx: &mut App) {
    use crate::theme::{set_accent, Accent};
    if let Ok(name) = std::env::var("LUMEN_UI_ACCENT") {
        set_accent(Accent::from_name(&name));
        return;
    }
    let read = || std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "accent-color"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    set_accent(read().and_then(|n| Accent::from_name(&n)));
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
    std::thread::Builder::new()
        .name("accent".into())
        .spawn(move || {
            use std::io::BufRead;
            let Ok(mut child) = std::process::Command::new("gsettings")
                .args(["monitor", "org.gnome.desktop.interface", "accent-color"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
            else {
                return;
            };
            let Some(out) = child.stdout.take() else { return };
            // "accent-color: 'purple'"
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                let v = line.split_once(':').map(|x| x.1.trim().to_string()).unwrap_or_default();
                if tx.unbounded_send(v).is_err() {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        })
        .ok();
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while let Some(name) = rx.next().await {
            let _ = cx.update(|cx| {
                set_accent(Accent::from_name(&name));
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// Keeps the palette on the system's light/dark while `window` lives, redrawing it.
pub fn watch_appearance(window: &mut gpui::Window) {
    window
        .observe_window_appearance(|window, cx| {
            crate::theme::follow_system(window.appearance());
            cx.refresh_windows();
        })
        .detach();
}

/// A centred window of `w`×`h` with Lumen's frame (the app draws its traffic lights).
pub fn window_options(app_id: &str, w: f32, h: f32, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(app_id.into()),
        ..paced(Default::default())
    }
}

/// Lumen's frame pacing: a window animates at the display's rate, focused or not, also on
/// power-saver. GPUI's defaults cap inactive and power-saver windows at 30 fps, and its pacer
/// can't hold any cap below the display rate evenly (a deferred frame waits a whole extra
/// interval: a 60 fps cap gave ~40 on a 240 Hz panel), so glass controls and scrolling
/// stuttered. Only overheating still slows a window down.
pub fn paced(o: WindowOptions) -> WindowOptions {
    WindowOptions {
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: Some(std::time::Duration::from_micros(16_667)),
        ..o
    }
}
