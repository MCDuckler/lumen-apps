//! Adjust Date & Time (C8): move the capture dates of a selection by one offset (a camera
//! clock that was set wrong), set from "what the earliest photo's date should be". The
//! server keeps the camera's own date, so it can go back.

use crate::api;
use crate::organize::{Op, Sheet};
use crate::Photos;
use chrono::NaiveDateTime;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, Entity};
use lumen_ui::input::{InputEvent, TextInput};
use lumen_ui::theme::pal;

const EXIF: &str = "%Y:%m:%d %H:%M:%S";
const SHOWN: &str = "%Y-%m-%d %H:%M:%S";

pub fn parse_exif(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s.get(..19)?, EXIF).ok()
}

/// An EXIF date moved by `secs`.
pub fn shifted(exif: &str, secs: i64) -> Option<String> {
    Some((parse_exif(exif)? + chrono::Duration::seconds(secs)).format(EXIF).to_string())
}

/// What the user typed: "2026-08-15 10:00[:00]" or just the day (midnight).
pub fn parse_typed(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim().replace('T', " ").replace('/', "-").replace('.', "-");
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y:%m:%d %H:%M:%S"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&s, f) {
            return Some(t);
        }
    }
    chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok().map(|d| d.and_hms_opt(0, 0, 0).unwrap())
}

/// "+1 year 2 days 3 h 4 min" style, for the preview and the toast.
pub fn describe(secs: i64) -> String {
    if secs == 0 {
        return "no change".into();
    }
    let sign = if secs < 0 { "−" } else { "+" };
    let mut s = secs.unsigned_abs();
    let mut parts = Vec::new();
    for (unit, one, many) in [(365 * 86400, "year", "years"), (86400, "day", "days"), (3600, "h", "h"), (60, "min", "min"), (1, "s", "s")] {
        let n = s / unit;
        if n > 0 {
            parts.push(format!("{n} {}", if n == 1 { one } else { many }));
            s -= n * unit;
        }
    }
    format!("{sign}{}", parts.join(" "))
}

fn pretty(t: NaiveDateTime) -> String {
    t.format("%-d %b %Y, %H:%M").to_string()
}

impl Photos {
    /// Opens the sheet for the selection (or the viewer's photo).
    pub fn start_adjust_dates(&mut self, cx: &mut Context<Self>) {
        let ids = self.edit_targets();
        let mut dated: Vec<(String, NaiveDateTime)> = ids.iter().filter_map(|id| Some((id.clone(), parse_exif(self.lib.get(id)?.capture_dt.as_deref()?)?))).collect();
        if dated.is_empty() {
            self.toast(if ids.is_empty() { "Select photos first" } else { "These photos have no capture date" }, false, cx);
            return;
        }
        dated.sort_by_key(|(_, t)| *t);
        let (first, last) = (dated[0].1, dated[dated.len() - 1].1);
        let adjusted: Vec<String> = dated.iter().filter(|(id, _)| self.lib.get(id).is_some_and(|i| i.capture_dt_camera.is_some())).map(|(id, _)| id.clone()).collect();
        let input = cx.new(|cx| TextInput::new(first.format(SHOWN).to_string(), "YYYY-MM-DD HH:MM:SS", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => cx.notify(),
        });
        self.org.focus_next = Some(gpui::Focusable::focus_handle(input.read(cx), cx));
        let ids = dated.into_iter().map(|(id, _)| id).collect();
        self.org.sheet = Some(Sheet::AdjustDates { ids, first, last, adjusted, input, _sub: sub });
        cx.notify();
    }

    pub fn finish_adjust_dates(&mut self, ids: Vec<String>, first: NaiveDateTime, text: &str, cx: &mut Context<Self>) {
        let Some(want) = parse_typed(text) else {
            self.toast("Couldn't read that date (e.g. 2026-08-15 10:00)", false, cx);
            return;
        };
        let secs = (want - first).num_seconds();
        if secs == 0 {
            return;
        }
        let n = ids.len();
        let inv = self.apply_op(Op::ShiftDates(ids, secs), cx);
        self.record(inv);
        self.toast(format!("{n} {} moved {}", if n == 1 { "photo" } else { "photos" }, describe(secs)), true, cx);
    }

    /// Puts the camera's dates back (from the sheet).
    pub fn revert_dates(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.close_sheet(cx);
        for id in &ids {
            self.lib.edit(id, |it| {
                if let Some(c) = it.capture_dt_camera.take() {
                    it.capture_dt = Some(c);
                }
            });
        }
        self.view_dirty = true;
        self.cache_dirty = true;
        let n = ids.len();
        self.server(move || api::shift_dates(&ids, None), cx);
        self.toast(format!("Camera {} back on {n} {}", if n == 1 { "date" } else { "dates" }, if n == 1 { "photo" } else { "photos" }), false, cx);
    }

    /// Nudges the typed date (the sheet's quick buttons).
    fn nudge_typed(&mut self, input: &Entity<TextInput>, secs: i64, window: &mut gpui::Window, cx: &mut Context<Self>) {
        // keep typing / Enter working after a click on a chip
        let fh = gpui::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&fh, cx);
        let cur = parse_typed(&input.read(cx).text());
        if let Some(t) = cur {
            let t = t + chrono::Duration::seconds(secs);
            input.update(cx, |i, cx| i.set_text(t.format(SHOWN).to_string(), cx));
            cx.notify();
        }
    }

    pub fn adjust_dates_body(&self, ids: &[String], first: NaiveDateTime, last: NaiveDateTime, adjusted: &[String], input: &Entity<TextInput>, cx: &mut Context<Self>) -> (String, AnyElement, &'static str, bool) {
        let n = ids.len();
        let dim = pal().text_dim;
        let typed = parse_typed(&input.read(cx).text());
        let preview: AnyElement = match typed {
            Some(t) => {
                let secs = (t - first).num_seconds();
                let d = chrono::Duration::seconds(secs);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .text_size(px(12.))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(if secs == 0 { "No change".to_string() } else { format!("Moves every photo {}", describe(secs)) }))
                    .child(div().text_color(rgb(dim)).child(if n == 1 { format!("{} → {}", pretty(first), pretty(first + d)) } else { format!("Earliest {} → {}", pretty(first), pretty(first + d)) }))
                    .when(n > 1, |e| e.child(div().text_color(rgb(dim)).child(format!("Latest {} → {}", pretty(last), pretty(last + d)))))
                    .into_any_element()
            }
            None => div().text_size(px(12.)).text_color(rgb(0xff6b6b)).child("Type a date like 2026-08-15 10:00").into_any_element(),
        };
        let quick = |label: &'static str, secs: i64, i: usize| {
            let inp = input.clone();
            div()
                .id(("date-nudge", i))
                .px(px(9.))
                .h(px(24.))
                .rounded_full()
                .flex()
                .items_center()
                .text_size(px(12.))
                .cursor_pointer()
                .bg(rgba(pal().hover))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.nudge_typed(&inp, secs, window, cx)))
        };
        let revert_ids = adjusted.to_vec();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w(px(380.))
            .child(div().text_size(px(12.)).text_color(rgb(dim)).child(if n == 1 { "The photo's date and time:".to_string() } else { format!("The earliest of the {n} photos should be at:") }))
            .child(input.clone())
            .child(div().flex().flex_wrap().gap(px(5.)).children([quick("−1 year", -365 * 86400, 0), quick("+1 year", 365 * 86400, 1), quick("−1 day", -86400, 2), quick("+1 day", 86400, 3), quick("−1 h", -3600, 4), quick("+1 h", 3600, 5)]))
            .child(preview)
            .when(!adjusted.is_empty(), |d| {
                let k = adjusted.len();
                d.child(
                    div()
                        .id("date-revert")
                        .text_size(px(12.))
                        .text_color(rgb(pal().accent))
                        .cursor_pointer()
                        .child(format!("Put the camera's date back ({k} {} changed before)", if k == 1 { "photo" } else { "photos" }))
                        .on_click(cx.listener(move |this, _, _, cx| this.revert_dates(revert_ids.clone(), cx))),
                )
            })
            .into_any_element();
        ("Adjust Date & Time".into(), body, "Adjust", false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifting_and_parsing() {
        assert_eq!(shifted("2027:08:15 10:00:00", -365 * 86400).as_deref(), Some("2026:08:15 10:00:00"));
        assert_eq!(parse_typed("2026-08-15 10:00").map(|t| t.format(EXIF).to_string()).as_deref(), Some("2026:08:15 10:00:00"));
        assert!(parse_typed("2026-08-15").is_some());
        assert!(parse_typed("soon").is_none());
        assert_eq!(describe(-(365 * 86400 + 7200)), "−1 year 2 h");
        assert_eq!(describe(90), "+1 min 30 s");
    }
}
