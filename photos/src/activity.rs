//! The server's background work, shown while it lasts (thumbnails being rebuilt, a film
//! conversion running), and the library-wide "Convert LUT Looks to Film" with its undo.

use crate::api;
use crate::organize::Sheet;
use crate::Photos;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context, Window};
use lumen_ui::controls::{spinner, symbol, tip};
use lumen_ui::theme::pal;
use std::time::{Duration, Instant};

/// What the server is busy with (`/api/activity`).
#[derive(Default)]
pub struct Activity {
    pub thumbs_left: u64,
    pub renders_queued: u64,
    /// A conversion job: kind ("convert" / "revert"), stage, done, total; running only.
    pub job: Option<(String, String, u64, u64)>,
    /// The last job's outcome, so its end is announced once.
    last_state: String,
    /// Thumbnails left over the last minutes (the ETA comes from how fast it falls).
    samples: std::collections::VecDeque<(Instant, u64)>,
    watching: bool,
    ticking: bool,
}

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Activity {
    /// Time left at the pace of the last minutes; empty until there is a steady pace (the
    /// server pauses the rebuild while you browse).
    fn eta(&self) -> String {
        let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) else { return String::new() };
        let dt = last.0.duration_since(first.0).as_secs_f64();
        if dt < 45.0 || first.1 <= last.1 {
            return String::new();
        }
        let rate = (first.1 - last.1) as f64 / dt;
        // stalled lately: no estimate rather than a wild one
        let recent = self.samples.iter().rev().find(|s| last.0.duration_since(s.0).as_secs_f64() >= 30.0);
        if recent.is_some_and(|s| s.1 <= last.1) {
            return String::new();
        }
        eta(last.1 as f64 / rate)
    }
}

fn eta(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return String::new();
    }
    let m = (secs / 60.0).round() as u64;
    if m < 1 {
        "under a minute".into()
    } else if m < 60 {
        format!("about {m} min")
    } else {
        format!("about {} h {} min", m / 60, m % 60)
    }
}

impl Photos {
    /// Follows `/api/activity`: every 2 s while something runs, every 15 s otherwise.
    pub fn watch_activity(&mut self, cx: &mut Context<Self>) {
        if self.activity.watching {
            return;
        }
        self.activity.watching = true;
        cx.spawn(async move |this, cx| loop {
            let got = cx.background_executor().spawn(async { api::activity() }).await;
            let busy = match this.update(cx, |t, cx| t.on_activity(got.ok(), cx)) {
                Ok(b) => b,
                Err(_) => return,
            };
            cx.background_executor().timer(Duration::from_secs(if busy { 2 } else { 15 })).await;
        })
        .detach();
    }

    fn on_activity(&mut self, v: Option<serde_json::Value>, cx: &mut Context<Self>) -> bool {
        let Some(v) = v else { return false };
        let a = &mut self.activity;
        let left = v["thumbs"]["queued"].as_u64().unwrap_or(0);
        let now = Instant::now();
        // a growing queue (new work) starts the estimate over
        if left == 0 || a.samples.back().is_some_and(|s| left > s.1 + 20) {
            a.samples.clear();
        }
        a.samples.push_back((now, left));
        while a.samples.front().is_some_and(|s| now.duration_since(s.0) > Duration::from_secs(300)) {
            a.samples.pop_front();
        }
        a.thumbs_left = left;
        a.renders_queued = v["renders"]["queued"].as_u64().unwrap_or(0);
        let c = &v["convert"];
        let state = c["state"].as_str().unwrap_or("idle").to_string();
        a.job = (state == "running").then(|| {
            (
                c["kind"].as_str().unwrap_or("convert").to_string(),
                c["stage"].as_str().unwrap_or("").to_string(),
                c["done"].as_u64().unwrap_or(0),
                c["total"].as_u64().unwrap_or(0),
            )
        });
        let ended = a.last_state == "running" && state != "running";
        a.last_state = state.clone();
        if ended {
            let n = c["total"].as_u64().unwrap_or(0);
            let msg = match (state.as_str(), c["kind"].as_str()) {
                ("done", Some("revert")) => format!("Put {} photos back as they were", thousands(n)),
                ("done", _) => format!(
                    "Converted {} photos to {}. Thumbnails update in the background.",
                    thousands(n),
                    p3k_render::film::label(c["stock"].as_str().unwrap_or(""))
                ),
                _ => format!("The conversion stopped: {}", c["error"].as_str().unwrap_or("unknown error")),
            };
            self.toast(msg, false, cx);
            self.reload_presets(cx);
        }
        cx.notify();
        self.activity.job.is_some() || self.activity.thumbs_left > 0
    }

    /// The toolbar's activity indicator (None when the server is idle).
    pub fn activity_el(&self, window: &Window) -> Option<AnyElement> {
        let a = &self.activity;
        let (text, detail): (String, String) = if let Some((kind, stage, done, total)) = &a.job {
            let what = if kind == "revert" { "Undoing film conversion" } else { "Converting to film" };
            let t = if *total > 0 && stage == "photos" || kind == "revert" { format!("{what} · {} / {}", thousands(*done), thousands(*total)) } else { format!("{what}…") };
            (t, "Saving the new recipes; the grid follows as thumbnails are rebuilt".into())
        } else if a.thumbs_left > 0 {
            let e = a.eta();
            let t = format!("Updating {} {}", thousands(a.thumbs_left), if a.thumbs_left == 1 { "thumbnail" } else { "thumbnails" });
            (if e.is_empty() { t } else { format!("{t} · {e}") }, "The server rebuilds thumbnails in the background; photos on screen go first".into())
        } else {
            return None;
        };
        Some(
            div()
                .id("activity")
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(10.))
                .h(px(26.))
                .rounded_full()
                .bg(rgba(pal().hover))
                .text_size(px(11.))
                .text_color(rgb(pal().text_dim))
                .child(spinner(12., pal().text_dim, window))
                .child(div().truncate().max_w(px(320.)).child(text))
                .tooltip(tip(detail))
                .into_any_element(),
        )
    }

    /// Draws again in ~80 ms (loading badges spin without a 60 fps frame loop).
    pub fn tick_soon(&mut self, cx: &mut Context<Self>) {
        if self.activity.ticking {
            return;
        }
        self.activity.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            let _ = this.update(cx, |t, cx| {
                t.activity.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ conversion

    /// "Convert LUT Looks to Film…": the sheet, filled in once the server has counted.
    pub fn start_film_convert(&mut self, cx: &mut Context<Self>) {
        if self.activity.job.is_some() {
            self.toast("A conversion is already running", false, cx);
            return;
        }
        self.org.sheet = Some(Sheet::FilmConvert { plan: None, stock: "kodak_portra_160".into(), reset_exposure: true });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async { api::film_convert_plan() }).await;
            let _ = this.update(cx, |t, cx| match got {
                Ok(p) => {
                    if let Some(Sheet::FilmConvert { plan, .. }) = t.org.sheet.as_mut() {
                        *plan = Some(p);
                        cx.notify();
                    }
                }
                Err(e) => {
                    t.close_sheet(cx);
                    t.toast(format!("Couldn't count the looks: {e}"), false, cx);
                }
            });
        })
        .detach();
    }

    pub fn finish_film_convert(&mut self, stock: String, reset_exposure: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async move { api::film_convert(&stock, reset_exposure) }).await;
            let _ = this.update(cx, |t, cx| {
                match got {
                    Ok(()) => {
                        t.activity.last_state = "running".into();
                        t.activity.job = Some(("convert".into(), "backup".into(), 0, 0));
                    }
                    Err(e) => t.toast(format!("Couldn't start the conversion: {e}"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Undo Film Conversion…": asks first.
    pub fn start_film_revert(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async { api::film_convert_plan() }).await;
            let _ = this.update(cx, |t, cx| {
                match got.ok().and_then(|p| p["last_backup"].as_str().map(str::to_string)) {
                    Some(b) => t.org.sheet = Some(Sheet::FilmRevert { backup: b }),
                    None => t.toast("There is no film conversion to undo", false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn finish_film_revert(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async { api::film_convert_revert() }).await;
            let _ = this.update(cx, |t, cx| {
                match got {
                    Ok(()) => {
                        t.activity.last_state = "running".into();
                        t.activity.job = Some(("revert".into(), "restore".into(), 0, 0));
                    }
                    Err(e) => t.toast(format!("Couldn't undo the conversion: {e}"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The conversion sheet's body: (title, body, button, danger).
    pub fn film_convert_body(&self, plan: &Option<serde_json::Value>, stock: &str, reset: bool, window: &Window, cx: &mut Context<Self>) -> (String, AnyElement, &'static str, bool) {
        let dim = pal().text_dim;
        let Some(p) = plan else {
            let body = div().flex().items_center().gap(px(8.)).w(px(420.)).text_size(px(12.)).text_color(rgb(dim)).child(spinner(14., dim, window)).child("Counting the looks in your library…");
            return ("Convert LUT Looks to Film".into(), body.into_any_element(), "Convert", false);
        };
        let n = |k: &str| p[k].as_u64().unwrap_or(0);
        let (convert, bw, film_exp, presets, galleries) = (n("convert"), n("skipped_bw"), n("film_exposure"), n("presets"), n("auto_sync_galleries"));
        let line = |s: String| div().text_size(px(12.)).text_color(rgb(dim)).child(s);
        let chips = div().flex().flex_wrap().gap(px(5.)).children(p3k_render::film::STOCK_NAMES.iter().enumerate().map(|(i, (v, l))| {
            let on = *v == stock;
            let val = v.to_string();
            div()
                .id(("fc-stock", i))
                .px(px(9.))
                .h(px(24.))
                .rounded_full()
                .flex()
                .items_center()
                .text_size(px(11.))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                .when(!on, |d| d.bg(rgba(pal().hover)))
                .child(*l)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Sheet::FilmConvert { stock, .. }) = this.org.sheet.as_mut() {
                        *stock = val.clone();
                        cx.notify();
                    }
                }))
        }));
        let toggle = div()
            .id("fc-exposure")
            .flex()
            .items_start()
            .gap(px(8.))
            .cursor_pointer()
            .child(
                div()
                    .mt(px(1.))
                    .size(px(16.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(reset, |d| d.bg(rgb(pal().accent)).child(symbol("object-select", 12., 0xffffff)))
                    .when(!reset, |d| d.border_1().border_color(rgb(dim))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(13.)).child("Reset Exposure to 0"))
                    .child(line(format!(
                        "On {} photos. The film meters each frame itself; exposure set for the LUT looks overexposes the negative.",
                        thousands(convert + film_exp)
                    ))),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(Sheet::FilmConvert { reset_exposure, .. }) = this.org.sheet.as_mut() {
                    *reset_exposure = !*reset_exposure;
                    cx.notify();
                }
            }));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(440.))
            .child(div().text_size(px(13.)).child(format!(
                "{} {} with a colour LUT look get the film simulation{}.",
                thousands(convert),
                if convert == 1 { "photo" } else { "photos" },
                if presets > 0 { format!(", and {presets} {}", if presets == 1 { "preset" } else { "presets" }) } else { String::new() }
            )))
            .child(line("Each LUT stays in its recipe, paused: removing the film in Edit brings it back.".into()))
            .child(div().pt(px(2.)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(dim)).child("FILM STOCK"))
            .child(chips)
            .child(toggle)
            .when(film_exp > 0 && reset, |d| d.child(line(format!("Includes {} photos that already have a film.", thousands(film_exp)))))
            .when(bw > 0, |d| d.child(line(format!("{bw} black-and-white looks stay as they are (no black-and-white film yet)."))))
            .when(galleries > 0, |d| {
                d.child(line(format!(
                    "{galleries} {} stop syncing on their own, so thousands of photos don't start re-uploading at once. Sync each when you're ready (Album › Sync Gallery Now).",
                    if galleries == 1 { "gallery" } else { "galleries" }
                )))
            })
            .child(line("A backup is kept: Photo › Undo Film Conversion puts everything back as it was.".into()))
            .child(line("Thumbnails are rebuilt in the background afterwards (a few hours for the whole library); the toolbar shows the progress.".into()));
        ("Convert LUT Looks to Film".into(), body.into_any_element(), "Convert", false)
    }

    /// Presets changed on the server (a conversion): fetch them again.
    pub fn reload_presets(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Ok(p) = cx.background_executor().spawn(async { api::presets() }).await {
                let _ = this.update(cx, |t, cx| {
                    t.looks.presets = Some(p);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
