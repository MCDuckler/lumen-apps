//! Finder-style lists: rows with stripes and a rounded selection, sortable column headers.

use crate::theme::*;
use gpui::{div, prelude::*, px, rgb, rgba, Div, ElementId, FontWeight, SharedString, Stateful};

/// One row, full width. `stripe` for every other row; `active` = window active.
pub fn row(id: impl Into<ElementId>, selected: bool, active: bool, stripe: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .h(px(ROW_H))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(rgb(pal().text))
        .when(selected, |d| d.bg(rgb(if active { pal().accent } else { pal().sel_inactive })))
        .when(!selected && stripe, |d| d.bg(rgba(pal().stripe)))
}

/// A secondary cell of a row (dim unless the row is selected), truncated.
pub fn cell(width: f32, selected: bool) -> Div {
    div().w(px(width)).px(px(6.)).text_color(rgb(if selected { pal().text } else { pal().text_dim })).truncate()
}

/// The header strip over the rows.
pub fn header() -> Div {
    div().flex_none().flex().h(px(26.)).mx(px(10.)).border_b_1().border_color(rgba(pal().hairline))
}

/// A header cell; `sorted` = Some(ascending) on the column the list is sorted by.
pub fn header_cell(id: &'static str, label: impl Into<SharedString>, sorted: Option<bool>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .h_full()
        .px(px(6.))
        .text_size(px(11.))
        .font_weight(if sorted.is_some() { FontWeight::BOLD } else { FontWeight::MEDIUM })
        .text_color(rgb(pal().text_dim))
        .hover(|s| s.text_color(rgb(pal().text)))
        .child(label.into())
        .when_some(sorted, |d, asc| d.child(if asc { "⌃" } else { "⌄" }))
}
