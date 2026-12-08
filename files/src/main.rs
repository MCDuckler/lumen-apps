//! Lumen Files: a Finder-style file browser on GPUI.
//!
//! Glass the way Tahoe uses it, sparingly: the window and the file grid are solid, the sidebar
//! floats as a lighter pane, the toolbar sits in the window colour. The app draws its own
//! traffic lights (client-side decorations); Lumen rounds the corners and draws the shadow.

mod icons;
mod model;

use gpui::{
    div, img, prelude::*, px, rgb, rgba, size, App, Bounds, ClickEvent, Context,
    FontWeight, Hsla, MouseButton, SharedString, Window, WindowBounds, WindowDecorations,
    WindowOptions,
};
use model::{Entry, Place};
use std::path::PathBuf;

const WINDOW_BG: u32 = 0x1e1e1e;
const SIDEBAR_BG: u32 = 0x2a2a2c;
const TEXT: u32 = 0xf5f5f7;
const TEXT_DIM: u32 = 0x98989d;
const ACCENT: u32 = 0x0a84ff;
const HAIRLINE: u32 = 0xffffff12;
/// Lumen's window corner is 26; the sidebar sits 8 in, so its corners are 18 (concentric).
const INSET: f32 = 8.;
const SIDEBAR_RADIUS: f32 = 18.;
const SIDEBAR_W: f32 = 200.;
const TILE_W: f32 = 104.;

struct Files {
    places: Vec<Place>,
    dir: PathBuf,
    entries: Vec<Entry>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    selected: Option<usize>,
    show_hidden: bool,
}

impl Files {
    fn new(dir: PathBuf) -> Self {
        let mut f = Files {
            places: model::places(),
            dir: PathBuf::new(),
            entries: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            selected: None,
            show_hidden: false,
        };
        f.load(dir);
        f
    }

    fn load(&mut self, dir: PathBuf) {
        self.entries = model::list(&dir, self.show_hidden);
        self.dir = dir;
        self.selected = None;
    }

    fn go(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if dir == self.dir {
            return;
        }
        self.back.push(self.dir.clone());
        self.forward.clear();
        self.load(dir);
        cx.notify();
    }

    fn go_back(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.back.pop() {
            self.forward.push(self.dir.clone());
            self.load(d);
            cx.notify();
        }
    }

    fn go_forward(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.forward.pop() {
            self.back.push(self.dir.clone());
            self.load(d);
            cx.notify();
        }
    }

    fn toggle_hidden(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        let d = self.dir.clone();
        self.load(d);
        cx.notify();
    }

    fn activate(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(ix) else { return };
        if e.is_dir {
            let p = e.path.clone();
            self.go(p, cx);
        } else {
            let _ = std::process::Command::new("xdg-open").arg(&e.path).spawn().map(|mut c| {
                std::thread::spawn(move || {
                    let _ = c.wait();
                })
            });
        }
    }

    fn traffic_lights(&self, window: &Window) -> impl IntoElement {
        let active = window.is_window_active();
        let light = |id: &'static str, color: u32| {
            div()
                .id(id)
                .size(px(12.))
                .rounded_full()
                .bg(if active { rgb(color) } else { rgba(0xffffff26) })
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

    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(px(1.)).px(px(10.));
        let mut last_section = "";
        for (i, place) in self.places.iter().enumerate() {
            if place.section != last_section {
                last_section = place.section;
                list = list.child(
                    div()
                        .pt(px(if i == 0 { 4. } else { 14. }))
                        .pb(px(4.))
                        .px(px(8.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_DIM))
                        .child(place.section),
                );
            }
            let current = place.path == self.dir;
            let path = place.path.clone();
            list = list.child(
                div()
                    .id(("place", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .text_color(rgb(TEXT))
                    .when(current, |d| d.bg(rgba(0xffffff1a)))
                    .when(!current, |d| d.hover(|s| s.bg(rgba(0xffffff0d))))
                    .child(icons::themed(place.icon, 16).map_or_else(
                        || div().size(px(16.)).into_any_element(),
                        |p| img(p).size(px(16.)).into_any_element(),
                    ))
                    .child(place.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.go(path.clone(), cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .w(px(SIDEBAR_W))
            .h_full()
            .bg(rgb(SIDEBAR_BG))
            .rounded(px(SIDEBAR_RADIUS))
            .border_1()
            .border_color(rgba(HAIRLINE))
            .child(
                div()
                    .id("sidebar-top")
                    .h(px(52.))
                    .flex()
                    .items_center()
                    .px(px(18.))
                    .child(self.traffic_lights(window))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(list)
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title: SharedString = self
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into())
            .into();
        let nav = |id: &'static str, glyph: &'static str, enabled: bool| {
            div()
                .id(id)
                .w(px(28.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .text_size(px(17.))
                .text_color(if enabled { rgb(TEXT) } else { rgba(0xf5f5f740) })
                .when(enabled, |d| d.hover(|s| s.bg(rgba(0xffffff12))))
                .child(glyph)
        };
        let count = format!("{} items", self.entries.len());
        div()
            .id("toolbar")
            .h(px(52.))
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .on_mouse_down(MouseButton::Left, |e, window, _| {
                if e.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
            .child(nav("back", "‹", !self.back.is_empty()).on_click(cx.listener(Self::go_back)))
            .child(nav("fwd", "›", !self.forward.is_empty()).on_click(cx.listener(Self::go_forward)))
            .child(
                div()
                    .pl(px(6.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .child(title),
            )
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(rgb(TEXT_DIM)).child(count))
            .child(
                div()
                    .id("hidden")
                    .ml(px(10.))
                    .px(px(10.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .text_size(px(12.))
                    .text_color(rgb(TEXT))
                    .bg(if self.show_hidden { rgba(0x0a84ffcc) } else { rgba(0xffffff12) })
                    .hover(|s| s.bg(rgba(0xffffff1f)))
                    .child("Hidden")
                    .on_click(cx.listener(Self::toggle_hidden)),
            )
    }

    fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = div().flex().flex_wrap().gap(px(6.)).p(px(14.));
        for (i, e) in self.entries.iter().enumerate() {
            let selected = self.selected == Some(i);
            let icon = icons::for_entry(e, 64);
            grid = grid.child(
                div()
                    .id(("entry", i))
                    .w(px(TILE_W))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .py(px(6.))
                    .child(
                        div()
                            .size(px(72.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .when(selected, |d| d.bg(rgba(0xffffff1a)))
                            .child(icon.map_or_else(
                                || div().size(px(56.)).rounded(px(8.)).bg(rgba(0xffffff14)).into_any_element(),
                                |p| img(p).size(px(60.)).into_any_element(),
                            )),
                    )
                    .child(
                        div()
                            .max_w(px(TILE_W - 8.))
                            .px(px(5.))
                            .rounded(px(5.))
                            .text_size(px(12.))
                            .text_center()
                            .line_clamp(2)
                            .text_color(rgb(TEXT))
                            .when(selected, |d| d.bg(rgb(ACCENT)))
                            .child(e.name.clone()),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            this.activate(i, cx);
                        } else {
                            this.selected = Some(i);
                            cx.notify();
                        }
                    })),
            );
        }
        div().id("grid").flex_1().overflow_y_scroll().child(grid)
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .bg(rgb(WINDOW_BG))
            .text_color(Hsla::from(rgb(TEXT)))
            .font_family("Inter")
            .p(px(INSET))
            .gap(px(INSET))
            .child(self.sidebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .mt(px(-INSET))
                    .child(self.toolbar(cx))
                    .child(self.grid(cx)),
            )
    }
}

fn main() {
    let start = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(980.), px(620.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("dev.lumen.Files".into()),
                ..Default::default()
            },
            move |_, cx| cx.new(|_| Files::new(start.clone())),
        )
        .detach();
        cx.activate(true);
    });
}
