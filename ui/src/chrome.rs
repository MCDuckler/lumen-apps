//! The window frame every app shares:
//!
//! ```text
//! window_root ─┬─ sidebar_pane (traffic lights, sidebar_section / sidebar_item …)
//!              └─ main_column ─┬─ toolbar
//!                              ├─ (content)
//!                              └─ status_bar
//! ```

use crate::{controls::symbol, theme::*};
use gpui::{div, prelude::*, px, rgb, rgba, Div, FontWeight, Hsla, MouseButton, SharedString, Stateful, Window};

/// The window's root: solid background, the inset around the sidebar pane, the app font.
/// Add key context, focus and actions on it, then the sidebar pane and the main column.
pub fn window_root(window: &mut Window) -> Div {
    let free = own_frame(window);
    div()
        .size_full()
        .when_some(free, |d, t| {
            let r = |tiled: bool| if tiled { px(0.) } else { px(CORNER) };
            d.rounded_tl(r(t.top || t.left))
                .rounded_tr(r(t.top || t.right))
                .rounded_bl(r(t.bottom || t.left))
                .rounded_br(r(t.bottom || t.right))
                .child(resize_edges(t))
        })
        .flex()
        .bg(rgb(pal().window_bg))
        .text_color(Hsla::from(rgb(pal().text)))
        .font_family(FONT)
        .p(px(INSET))
        .gap(px(INSET))
}

const CORNER: f32 = 12.;
/// How far into the window its edges can be grabbed, and its corners.
const EDGE: f32 = 5.;
const EDGE_CORNER: f32 = 14.;

fn on_lumen_desktop() -> bool {
    static LUMEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LUMEN.get_or_init(|| std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("lumen")))
}

/// On desktops that leave the frame to the app (GNOME, KDE on Wayland): which sides are free.
/// None where Lumen or a title bar does it. Makes the window's corners see-through once.
fn own_frame(window: &mut Window) -> Option<gpui::Tiling> {
    if !cfg!(target_os = "linux") || on_lumen_desktop() {
        return None;
    }
    let gpui::Decorations::Client { tiling } = window.window_decorations() else { return None };
    thread_local!(static CLEARED: std::cell::RefCell<Vec<gpui::WindowId>> = const { std::cell::RefCell::new(Vec::new()) });
    let id = window.window_handle().window_id();
    if CLEARED.with(|c| !c.borrow().contains(&id)) {
        CLEARED.with(|c| c.borrow_mut().push(id));
        window.set_background_appearance(gpui::WindowBackgroundAppearance::Transparent);
    }
    let all = gpui::Tiling { top: true, bottom: true, left: true, right: true };
    Some(if window.is_maximized() || window.is_fullscreen() { all } else { tiling })
}

/// The window's edges, to resize it by.
fn resize_edges(free: gpui::Tiling) -> impl IntoElement {
    use gpui::{point, size, Bounds, CursorStyle, HitboxBehavior, ResizeEdge as E};
    let parts = move |w: gpui::Pixels, h: gpui::Pixels| {
        let (e, c) = (px(EDGE), px(EDGE_CORNER));
        let at = |x, y, w, h| Bounds { origin: point(x, y), size: size(w, h) };
        // Corners first: they lie over the edges.
        [
            (at(px(0.), px(0.), c, e), E::TopLeft, free.top || free.left),
            (at(px(0.), px(0.), e, c), E::TopLeft, free.top || free.left),
            (at(w - c, px(0.), c, e), E::TopRight, free.top || free.right),
            (at(w - e, px(0.), e, c), E::TopRight, free.top || free.right),
            (at(px(0.), h - e, c, e), E::BottomLeft, free.bottom || free.left),
            (at(px(0.), h - c, e, c), E::BottomLeft, free.bottom || free.left),
            (at(w - c, h - e, c, e), E::BottomRight, free.bottom || free.right),
            (at(w - e, h - c, e, c), E::BottomRight, free.bottom || free.right),
            (at(c, px(0.), w - c * 2., e), E::Top, free.top),
            (at(c, h - e, w - c * 2., e), E::Bottom, free.bottom),
            (at(px(0.), c, e, h - c * 2.), E::Left, free.left),
            (at(w - e, c, e, h - c * 2.), E::Right, free.right),
        ]
        .into_iter()
        .filter(|p| !p.2)
        .map(|p| (p.0, p.1))
    };
    gpui::canvas(
        move |_, window, _| {
            let v = window.viewport_size();
            parts(v.width, v.height).map(|(b, e)| (window.insert_hitbox(b, HitboxBehavior::Normal), e)).collect::<Vec<_>>()
        },
        move |_, boxes, window, _| {
            for (b, e) in &boxes {
                let cursor = match e {
                    E::Top | E::Bottom => CursorStyle::ResizeUpDown,
                    E::Left | E::Right => CursorStyle::ResizeLeftRight,
                    E::TopLeft | E::BottomRight => CursorStyle::ResizeUpLeftDownRight,
                    E::TopRight | E::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
                };
                window.set_cursor_style(cursor, b);
            }
            window.on_mouse_event(move |ev: &gpui::MouseDownEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Capture || ev.button != MouseButton::Left {
                    return;
                }
                if let Some((_, e)) = boxes.iter().find(|(b, _)| b.bounds.contains(&ev.position)) {
                    cx.stop_propagation();
                    window.start_window_resize(*e);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// The column right of the sidebar: reaches the window's top and bottom edges.
pub fn main_column() -> Div {
    div().flex_1().min_w_0().h_full().flex().flex_col().mt(px(-INSET)).mb(px(-INSET))
}

/// Close, minimise, zoom: macOS's traffic lights (Linux, macOS). On Windows the window's
/// controls are Windows' own caption buttons at the toolbar's end ([`caption_buttons`]), so
/// this is empty there, as it is where the desktop puts its own title bar on the window (X11).
pub fn traffic_lights(window: &Window) -> Div {
    let titled = cfg!(target_os = "linux") && matches!(window.window_decorations(), gpui::Decorations::Server);
    if cfg!(target_os = "windows") || titled {
        return div();
    }
    let active = window.is_window_active();
    let light = |id: &'static str, color: u32| {
        div()
            .id(id)
            .size(px(12.))
            .rounded_full()
            .bg(if active { rgb(color) } else { rgba(pal().light_off) })
            .border_1()
            .border_color(rgba(0x0000001f))
    };
    div()
        .flex()
        .gap(px(8.))
        .child(light("close", 0xff5f57).on_click(|_, window, _| window.remove_window()))
        .child(light("min", 0xfebc2e).on_click(|_, window, _| window.minimize_window()))
        .child(light("zoom", 0x28c840).on_click(|_, window, _| window.zoom_window()))
}

/// Windows' caption buttons (minimise, maximise/restore, close) for the end of the toolbar,
/// drawn as Windows 11 draws its own: full toolbar height, 46 px wide, flush with the window's
/// top-right corner (Windows rounds that corner off, red close hover included), Segoe Fluent
/// Icons (MDL2 on Windows 10), the system's subtle hover and press fills, red close, glyphs
/// dimmed while the window is inactive. They are the window's control areas: Windows treats
/// them as its own buttons (snap layouts over maximise, hit testing, accessibility) and GPUI
/// does what they do on release, so they have no click handlers. Empty elsewhere (traffic
/// lights instead).
pub fn caption_buttons(window: &Window) -> Div {
    if !cfg!(target_os = "windows") {
        return div();
    }
    let p = pal();
    let active = window.is_window_active();
    // Windows 11's caption colours (WinUI TitleBar: subtle fills, text fills).
    let (hover, press, ink, ink_pressed, ink_inactive) = if p.dark {
        (0xffffff0f_u32, 0xffffff0a_u32, 0xffffffff_u32, 0xffffffc5_u32, 0xffffff5d_u32)
    } else {
        (0x00000009, 0x00000006, 0x000000e4, 0x0000009e, 0x0000005c)
    };
    let ink = if active { ink } else { ink_inactive };
    let glyph = |id: &'static str, ch: &'static str, area: gpui::WindowControlArea, close: bool| {
        div()
            .id(id)
            .w(px(46.))
            .h(px(TOOLBAR_H))
            .flex()
            .items_center()
            .justify_center()
            .font_family(caption_font())
            .text_size(px(10.))
            .text_color(rgba(ink))
            .occlude()
            .window_control_area(area)
            .when(close, |d| {
                d.hover(|s| s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff)))
                    .active(|s| s.bg(rgba(0xc42b1ce6)).text_color(rgba(0xffffffb3)))
            })
            .when(!close, |d| d.hover(|s| s.bg(rgba(hover))).active(|s| s.bg(rgba(press)).text_color(rgba(ink_pressed))))
            .child(ch)
    };
    let max = if window.is_maximized() { "\u{E923}" } else { "\u{E922}" };
    div()
        .flex()
        .flex_none()
        .self_start()
        // Out to the window's edge: past the toolbar's padding and the window inset.
        .mr(px(-(10. + INSET)))
        .child(glyph("caption-min", "\u{E921}", gpui::WindowControlArea::Min, false))
        .child(glyph("caption-max", max, gpui::WindowControlArea::Max, false))
        .child(glyph("caption-close", "\u{E8BB}", gpui::WindowControlArea::Close, true))
}

/// Windows 11's caption glyph font, or Windows 10's.
fn caption_font() -> &'static str {
    static FONT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        if std::path::Path::new(&windir).join("Fonts").join("SegoeIcons.ttf").exists() {
            "Segoe Fluent Icons"
        } else {
            "Segoe MDL2 Assets"
        }
    })
}

/// The floating sidebar pane with the traffic lights on top (a window drag area).
/// Add sections and items as children.
pub fn sidebar_pane(window: &Window) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(SIDEBAR_W))
        .h_full()
        .bg(rgb(pal().sidebar_bg))
        .rounded(px(PANE_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(rgba(pal().hairline))
        .child(
            div()
                .id("sidebar-top")
                .flex_none()
                .h(px(TOOLBAR_H))
                .flex()
                .items_center()
                .px(px(18.))
                .child(traffic_lights(window))
                .drag_area(),
        )
}

/// A dim heading over a group of sidebar items.
pub fn sidebar_section(label: impl Into<SharedString>, first: bool) -> Div {
    div()
        .pt(px(if first { 4. } else { 14. }))
        .pb(px(4.))
        .px(px(18.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text_dim))
        .child(label.into())
}

/// A sidebar row: accent-tinted symbol and label; `current` highlights it.
pub fn sidebar_item(id: impl Into<gpui::ElementId>, symbol_name: &str, label: impl Into<SharedString>, current: bool) -> Stateful<Div> {
    sidebar_item_with(id, symbol(symbol_name, 16., pal().accent), label, current)
}

/// A sidebar row with its own 16 px icon (a playlist's cover, an app's icon).
pub fn sidebar_item_with(id: impl Into<gpui::ElementId>, icon: gpui::AnyElement, label: impl Into<SharedString>, current: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(28.))
        .mx(px(10.))
        .px(px(8.))
        .rounded(px(8.))
        .text_size(px(13.))
        .text_color(rgb(pal().text))
        .when(current, |d| d.bg(rgba(pal().selected)))
        .when(!current, |d| d.hover(|s| s.bg(rgba(pal().hover))))
        .child(div().flex_none().size(px(16.)).flex().items_center().justify_center().child(icon))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
}

/// The scrolling body of the sidebar pane under the traffic lights: put sections and items
/// in it when there can be more than fit (playlists).
pub fn sidebar_scroll(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div().id(id).flex_1().min_h_0().flex().flex_col().pb(px(8.)).overflow_y_scroll()
}

/// The toolbar row: a window drag area (double-click zooms). Add capsules, title, spacers.
pub fn toolbar() -> Stateful<Div> {
    div()
        .id("toolbar")
        .flex_none()
        .h(px(TOOLBAR_H))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .drag_area()
}

/// The toolbar's bold title.
pub fn title(text: impl Into<SharedString>) -> Div {
    div().text_size(px(15.)).font_weight(FontWeight::BOLD).text_color(rgb(pal().text)).child(text.into())
}

/// The bar along the bottom (path bar, counts) with a hairline over it.
pub fn status_bar() -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .h(px(STATUS_H))
        .px(px(10.))
        .gap(px(12.))
        .border_t_1()
        .border_color(rgba(pal().hairline))
        .text_size(px(11.))
        .text_color(rgb(pal().text_dim))
}

thread_local! {
    /// Where a press in a drag area went down, until it moves far enough to drag the window.
    static PENDING_MOVE: std::cell::Cell<Option<gpui::Point<gpui::Pixels>>> = const { std::cell::Cell::new(None) };
}

/// A window drag area (toolbar, sidebar top): double-click zooms; pressing and moving 4 px
/// moves the window. Starting the move on the press itself (as before) handed the pointer to
/// the compositor's move at once, so a button inside the area never got its release and took
/// a second click.
pub trait DragArea: InteractiveElement + Sized {
    fn drag_area(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |e: &gpui::MouseDownEvent, window: &mut Window, _| {
            if e.click_count == 2 {
                PENDING_MOVE.set(None);
                window.zoom_window(); // GPUI's titlebar_double_click is a no-op on Linux
            } else {
                PENDING_MOVE.set(Some(e.position));
            }
        })
        .on_mouse_move(|e: &gpui::MouseMoveEvent, window: &mut Window, _| {
            let Some(at) = PENDING_MOVE.get() else { return };
            if e.pressed_button != Some(MouseButton::Left) {
                PENDING_MOVE.set(None);
            } else if (f32::from(e.position.x - at.x)).hypot(f32::from(e.position.y - at.y)) > 4.0 {
                PENDING_MOVE.set(None);
                window.start_window_move();
            }
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| PENDING_MOVE.set(None))
    }
}

impl<E: InteractiveElement> DragArea for E {}

/// Tahoe's scroll edge: the strip over scrolling content holding the toolbar (and a list's
/// column header), fading the content out under it so controls stay legible; what scrolls by
/// still shows faintly, and the toolbar's glass capsules refract it. Put it as an
/// overlay over content whose top padding is `TOOLBAR_H` (+ what else it holds).
pub fn scroll_edge() -> Div {
    let bg = |a: u32| gpui::rgba((pal().window_bg << 8) | a);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .bg(bg(0xf4))
}

/// The soft end of a `scroll_edge`, its last child.
pub fn scroll_edge_fade() -> Div {
    let bg = |a: u32| gpui::rgba((pal().window_bg << 8) | a);
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(-18.))
        .h(px(18.))
        .bg(gpui::linear_gradient(180., gpui::linear_color_stop(bg(0xee), 0.), gpui::linear_color_stop(bg(0x00), 1.)))
}
