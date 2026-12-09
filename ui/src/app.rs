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
