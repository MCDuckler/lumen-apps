//! Tahoe System Settings building blocks: the page header, inset groups of rows with a hairline
//! between them, right-aligned values and controls, coloured icon squares.

use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Div, FontWeight, SharedString, Stateful};
use lumen_ui::{controls::symbol, theme::pal};

pub const CONTENT_W: f32 = 560.;

/// A coloured rounded square with a white symbol (the sidebar's and headers' icons).
pub fn icon_square(sym: &str, color: u32, size: f32) -> AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.26))
        .bg(rgb(color))
        .flex()
        .items_center()
        .justify_center()
        .child(symbol(sym, size * 0.66, 0xffffff))
        .into_any_element()
}

/// The page's big header: icon, title, one line under it.
pub fn page_header(sym: &str, color: u32, title: &str, sub: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .pt(px(8.))
        .pb(px(18.))
        .child(icon_square(sym, color, 56.))
        .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(title.to_string()))
        .when(!sub.is_empty(), |d| d.child(div().max_w(px(440.)).text_center().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(sub.to_string())))
}

/// A small heading over a group.
pub fn section(title: impl Into<SharedString>) -> Div {
    div().pt(px(14.)).pb(px(6.)).px(px(4.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title.into())
}

/// Rows in a rounded inset card; children are rows ([`row`]), hairlines between them.
pub fn group() -> Div {
    let bg = if pal().dark { 0xffffff0a } else { 0x0000000a };
    div().flex().flex_col().rounded(px(10.)).bg(rgba(bg)).border_1().border_color(rgba(pal().hairline)).overflow_hidden()
}

/// Rows of a group with separators between them.
pub fn rows(children: Vec<AnyElement>) -> Div {
    let n = children.len();
    let mut g = group();
    for (i, c) in children.into_iter().enumerate() {
        g = g.child(c);
        if i + 1 < n {
            g = g.child(div().h(px(1.)).mx(px(12.)).bg(rgba(pal().hairline)));
        }
    }
    g
}

/// A row: label on the left, `control` on the right.
pub fn row(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(40.))
        .px(px(12.))
        .py(px(6.))
        .text_size(px(13.))
        .child(div().flex_1().min_w(px(150.)).child(label.into()))
        .child(div().flex_none().flex().items_center().gap(px(8.)).child(control))
}

/// A row with a second dim line under the label.
pub fn row_sub(label: impl Into<SharedString>, sub: impl Into<SharedString>, control: impl IntoElement) -> Div {
    let sub: SharedString = sub.into();
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(44.))
        .px(px(12.))
        .py(px(6.))
        .text_size(px(13.))
        .child(
            div()
                .flex_1()
                .min_w(px(150.))
                .flex()
                .flex_col()
                .child(label.into())
                .when(!sub.is_empty(), |d| d.child(div().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(sub))),
        )
        .child(div().flex_none().flex().items_center().gap(px(8.)).child(control))
}

/// A row with a leading icon element.
pub fn row_icon(icon: AnyElement, label: impl Into<SharedString>, sub: impl Into<SharedString>, control: impl IntoElement) -> Div {
    let sub: SharedString = sub.into();
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(44.))
        .px(px(12.))
        .py(px(6.))
        .text_size(px(13.))
        .child(div().flex_none().size(px(24.)).flex().items_center().justify_center().child(icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().child(label.into()))
                .when(!sub.is_empty(), |d| d.child(div().truncate().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(sub))),
        )
        .child(div().flex_none().flex().items_center().gap(px(8.)).child(control))
}

/// Dim text on the right of a row.
pub fn value(text: impl Into<SharedString>) -> Div {
    div().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(text.into())
}

/// A clickable row (navigation, an action): hover highlight, pointer.
pub fn clickable(id: impl Into<gpui::ElementId>, inner: Div) -> Stateful<Div> {
    div().id(id).cursor_pointer().hover(|s| s.bg(rgba(pal().hover))).child(inner)
}

/// The accent check mark of the chosen row.
pub fn check(on: bool) -> AnyElement {
    if on {
        symbol("object-select", 14., pal().accent)
    } else {
        div().size(px(14.)).into_any_element()
    }
}

/// Small red text: a command that failed.
pub fn error(text: impl Into<SharedString>) -> Div {
    div().text_size(px(11.)).text_color(rgb(pal().danger)).child(text.into())
}

/// A spinner stand-in: "…" dim (GPUI has no indeterminate progress element).
pub fn busy() -> Div {
    value("…")
}

/// A note under a group.
pub fn note(text: impl Into<SharedString>) -> Div {
    div().px(px(4.)).pt(px(6.)).text_size(px(11.)).text_color(rgb(pal().text_dim)).child(text.into())
}

/// A bar filled to `frac` (storage).
pub fn meter(frac: f32, color: u32) -> Div {
    let track = if pal().dark { 0xffffff1a } else { 0x0000001a };
    div().w_full().h(px(8.)).rounded_full().bg(rgba(track)).child(div().h_full().rounded_full().w(gpui::relative(frac.clamp(0.0, 1.0))).bg(rgb(color)))
}
