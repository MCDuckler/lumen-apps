//! Starting a Lumen app: the application with icon-theme assets, and window options with
//! client-side decorations.

use gpui::{px, size, App, Application, Bounds, WindowBounds, WindowDecorations, WindowOptions};

/// The GPUI application, able to load icon-theme files by absolute path.
pub fn application() -> Application {
    gpui_platform::application().with_assets(crate::icons::FsAssets)
}

/// A centred window of `w`×`h` with Lumen's frame (the app draws its traffic lights).
pub fn window_options(app_id: &str, w: f32, h: f32, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(app_id.into()),
        ..Default::default()
    }
}
