//! Small controls: toolbar capsules and their buttons, tinted symbols, icons, placeholders.

use crate::{glass, icons, theme::*};
use gpui::{div, img, prelude::*, px, rgb, rgba, svg, AnyElement, Div, Stateful};
use std::path::PathBuf;

/// A themed symbolic icon (`name` without "-symbolic") tinted with `color`.
pub fn symbol(name: &str, size: f32, color: u32) -> AnyElement {
    match icons::themed(&format!("{name}-symbolic"), size as u16) {
        Some(p) => svg().path(p).size(px(size)).text_color(rgb(color)).into_any_element(),
        None => div().size(px(size)).into_any_element(),
    }
}

/// A full-colour icon file; a soft square when there is none.
pub fn icon(path: Option<PathBuf>, size: f32) -> AnyElement {
    match path {
        Some(p) => img(p).size(px(size)).into_any_element(),
        None => div().size(px(size)).rounded(px(size / 6.)).bg(rgba(0xffffff14)).into_any_element(),
    }
}

/// A Tahoe toolbar capsule holding capsule buttons: real Lumen control glass (drawn over the
/// app, refracting what lies under it); without Lumen, a soft fill and hairline.
pub fn capsule() -> Div {
    const H: f32 = 32.;
    div()
        .relative()
        .flex()
        .items_center()
        .h(px(H))
        .px(px(5.))
        .gap(px(0.))
        .rounded_full()
        .when(!glass::available(), |d| d.bg(rgba(CAPSULE)).border_1().border_color(rgba(HAIRLINE)))
        .child(glass::region(H / 2.))
}

/// A button inside a capsule showing a symbol; `on` marks the chosen one of a segmented group.
pub fn capsule_button(id: &'static str, symbol_name: &str, enabled: bool, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(34.))
        .h(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(on, |d| d.bg(rgba(PRESSED)))
        .when(enabled && !on, |d| d.hover(|s| s.bg(rgba(HOVER))))
        .child(symbol(symbol_name, 16., if enabled { TEXT } else { TEXT_DISABLED }))
}

/// Centred dim text filling its parent (empty folder, errors).
pub fn placeholder(text: impl Into<gpui::SharedString>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .text_color(rgb(TEXT_DIM))
        .child(text.into())
        .into_any_element()
}
