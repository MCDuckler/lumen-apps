//! The sheets that talk to the engine about more than single photos: Settings (folders,
//! phones, galleries), Import from Card, Denoise and Slideshow.

use crate::api::{self, ask as send, get};
use crate::card::{card_name, Card};
use crate::library::Scope;
use crate::organize::{Sheet, Toast};
use crate::Photos;
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, App, AppContext, Context, Entity, Image, ImageFormat, ObjectFit, PathPromptOptions, SharedString, Window};
use lumen_ui::controls::{button, button_prominent, segmented_text, spinner, switch, symbol};
use lumen_ui::input::{InputEvent, TextInput};
use lumen_ui::theme::pal;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Tool {
    Settings(Settings),
    Card(Card),
    Denoise(Denoise),
    Slideshow(Slideshow),
    Gallery(api::Gallery),
}

pub struct Settings {
    tab: usize,
    roots: Value,
    phone: Value,
    /// What a pairing QR code shows: `width`² modules.
    qr: Option<(usize, Vec<bool>)>,
    galleries: Value,
    /// Storage address, access key, secret, bucket, gallery address.
    fields: Vec<Entity<TextInput>>,
    said: Option<(bool, String)>,
    busy: bool,
}

pub struct Denoise {
    ids: Vec<String>,
    /// About the first photo: ISO, megapixels, times.
    info: Option<Value>,
    model: usize,
    replace: bool,
    before: Option<Arc<Image>>,
    after: Option<Arc<Image>>,
    /// Showing the untouched picture.
    show_before: bool,
    busy: bool,
    error: Option<String>,
}

pub struct Slideshow {
    ids: Vec<String>,
    seconds: usize,
    transition: usize,
    shape: usize,
    fit: usize,
    music: Option<PathBuf>,
    error: Option<String>,
}

const MODELS: [(&str, &str); 3] = [("light", "Fast"), ("standard", "Standard"), ("heavy", "Best")];
const SECONDS: [(f64, &str); 4] = [(2.0, "2 s"), (3.0, "3 s"), (5.0, "5 s"), (8.0, "8 s")];
const TRANSITIONS: [(&str, &str); 3] = [("none", "Cut"), ("crossfade", "Crossfade"), ("fade", "Through Black")];
const SHAPES: [(u32, u32, &str); 3] = [(1920, 1080, "Wide"), (1080, 1920, "Tall"), (1080, 1080, "Square")];
const FITS: [(&str, &str); 3] = [("contain", "Whole Photo"), ("blur", "Blurred Edges"), ("cover", "Fill")];
const FIELDS: [(&str, &str, &str); 5] = [
    ("endpoint", "Storage address", "https://….r2.cloudflarestorage.com"),
    ("access_key_id", "Access key", ""),
    ("secret_access_key", "Secret", ""),
    ("bucket", "Bucket", "photoshopper-gallery"),
    ("base_url", "Gallery address", "https://gallery.….workers.dev"),
];

/// Sheets opened so far: answers for one that is closed again are dropped.
static OPENED: AtomicU64 = AtomicU64::new(0);

fn dim(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(text.into())
}
fn row(label: &'static str, el: impl IntoElement) -> gpui::Div {
    div().flex().items_center().gap(px(10.)).child(dim(label).w(px(108.)).flex_none()).child(el)
}
fn wrong(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(12.)).text_color(rgb(pal().danger)).child(text.into())
}
fn home_short(p: &str) -> String {
    match dirs::home_dir().and_then(|h| std::path::Path::new(p).strip_prefix(h).ok().map(|r| r.display().to_string())) {
        Some(r) if r.is_empty() => "Home".into(),
        Some(r) => r,
        None => p.into(),
    }
}
pub fn photos_n(n: usize) -> String {
    format!("{n} {}", if n == 1 { "photo" } else { "photos" })
}
fn jpeg_uri(v: &Value) -> Option<Arc<Image>> {
    let b = unbase64(v.as_str()?.split_once(',')?.1);
    Some(Arc::new(Image::from_bytes(ImageFormat::Jpeg, b)))
}
fn unbase64(s: &str) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// Days to take off the dates of these files (paths on the card).
pub type Shift = (i64, HashSet<String>);

impl Tool {
    pub fn title(&self) -> String {
        match self {
            Tool::Settings(_) => "Settings".into(),
            Tool::Card(c) => format!("Import from {}", c.label),
            Tool::Denoise(d) if d.ids.len() > 1 => format!("Denoise {} Photos", d.ids.len()),
            Tool::Denoise(_) => "Denoise".into(),
            Tool::Slideshow(s) => format!("Slideshow of {}", photos_n(s.ids.len())),
            Tool::Gallery(g) => format!("Gallery “{}”", g.title),
        }
    }
    /// The main button; empty: none yet.
    pub fn ok(&self) -> String {
        match self {
            Tool::Settings(_) => "Done".into(),
            Tool::Card(_) => "Import".into(),
            Tool::Denoise(_) => "Denoise".into(),
            Tool::Slideshow(_) => "Make Video".into(),
            Tool::Gallery(_) => "Save".into(),
        }
    }
    pub fn width(&self) -> f32 {
        match self {
            Tool::Settings(_) => 540.,
            Tool::Card(_) => 680.,
            Tool::Denoise(_) => 560.,
            Tool::Slideshow(_) | Tool::Gallery(_) => 460.,
        }
    }
}

impl Photos {
    fn tool(&mut self) -> Option<&mut Tool> {
        match &mut self.org.sheet {
            Some(Sheet::Tool(t)) => Some(t),
            _ => None,
        }
    }

    pub fn open_tool(&mut self, t: Tool, cx: &mut Context<Self>) {
        OPENED.fetch_add(1, Ordering::Relaxed);
        self.org.sheet = Some(Sheet::Tool(t));
        cx.notify();
    }

    /// Asks the engine off the UI thread; `then` runs only while the sheet it was asked for is open.
    pub fn ask<T: Send + 'static>(&mut self, work: impl FnOnce() -> T + Send + 'static, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static) {
        let mine = OPENED.load(Ordering::Relaxed);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |t, cx| {
                if OPENED.load(Ordering::Relaxed) == mine && t.tool().is_some() {
                    then(t, r, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn tool_body(&self, tool: &Tool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match tool {
            Tool::Settings(s) => self.settings_body(s, window, cx),
            // a page of its own: see card.rs
            Tool::Card(_) => div().into_any_element(),
            Tool::Denoise(d) => self.denoise_body(d, window, cx),
            Tool::Slideshow(s) => self.slideshow_body(s, window, cx),
            Tool::Gallery(g) => self.gallery_body(g, window, cx),
        }
    }

    pub fn tool_confirm(&mut self, tool: Tool, cx: &mut Context<Self>) {
        match tool {
            Tool::Settings(_) => {}
            Tool::Card(c) => self.import_card(c, cx),
            Tool::Denoise(d) => self.start_denoise(d, cx),
            Tool::Slideshow(s) => self.start_slideshow(s, cx),
            Tool::Gallery(g) => self.save_gallery(g, cx),
        }
    }

    /// One choice of a few.
    fn choice(&self, id: &'static str, labels: &[&str], w: f32, at: usize, window: &Window, cx: &mut Context<Self>, set: impl Fn(&mut Tool, usize) + 'static) -> AnyElement {
        let l = cx.listener(move |t: &mut Photos, i: &usize, _, cx| {
            if let Some(tool) = t.tool() {
                set(tool, *i);
            }
            cx.notify();
        });
        segmented_text(id, labels, w, at, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window).into_any_element()
    }

    /// Follows a job of the engine in the toast; its last state.
    fn follow(&mut self, path: String, words: impl Fn(&Value) -> String + 'static, done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut lost = 0;
            loop {
                let p = path.clone();
                let r = cx.background_executor().spawn(async move { get(&p) }).await;
                let v = match r {
                    Ok(v) => {
                        lost = 0;
                        v
                    }
                    Err(_) if lost < 20 => {
                        lost += 1;
                        cx.background_executor().timer(Duration::from_millis(700)).await;
                        continue;
                    }
                    Err(e) => json!({"state": "error", "error": e.to_string()}),
                };
                if !matches!(v["state"].as_str(), Some("running" | "pending" | "open")) {
                    let _ = this.update(cx, |t, cx| done(t, v, cx));
                    return;
                }
                let text = words(&v);
                if this.update(cx, |t, cx| t.progress(text, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
        })
        .detach();
    }

    // ------------------------------------------------------------------ settings

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        let fields = FIELDS
            .iter()
            .map(|f| {
                let i = cx.new(|cx| {
                    let i = TextInput::new("", f.2, cx);
                    if f.0 == "secret_access_key" { i.secret() } else { i }
                });
                cx.subscribe(&i, |t, _, ev: &InputEvent, cx| match ev {
                    InputEvent::Submit => t.sheet_confirm(cx),
                    InputEvent::Cancel => t.close_sheet(cx),
                    InputEvent::Changed => {}
                })
                .detach();
                i
            })
            .collect();
        self.open_tool(Tool::Settings(Settings { tab: 0, roots: Value::Null, phone: Value::Null, qr: None, galleries: Value::Null, fields, said: None, busy: false }), cx);
        self.reload_settings(cx);
    }

    fn settings_sheet(&mut self) -> Option<&mut Settings> {
        match self.tool() {
            Some(Tool::Settings(s)) => Some(s),
            _ => None,
        }
    }

    fn reload_settings(&mut self, cx: &mut Context<Self>) {
        self.ask(
            || [get("/api/library/roots"), get("/api/phone"), get("/api/publish/settings")].map(|r| r.unwrap_or(Value::Null)),
            cx,
            |t, [roots, phone, galleries], cx| {
                let Some(s) = t.settings_sheet() else { return };
                s.roots = roots;
                s.set_phone(phone);
                if s.galleries.is_null() {
                    let v: Vec<_> = s.fields.iter().cloned().zip(FIELDS).collect();
                    for (i, f) in v {
                        if let Some(x) = galleries[f.0].as_str() {
                            i.update(cx, |i, cx| i.set_text(x.to_string(), cx));
                        }
                    }
                }
                if let Some(s) = t.settings_sheet() {
                    s.galleries = galleries;
                }
            },
        );
    }

    /// Runs one change, shows what the engine says to it, then reads everything again.
    fn setting(&mut self, work: impl FnOnce() -> Result<Value, api::ApiError> + Send + 'static, ok: &'static str, cx: &mut Context<Self>) {
        let Some(s) = self.settings_sheet().filter(|s| !s.busy) else { return };
        (s.busy, s.said) = (true, None);
        cx.notify();
        self.ask(work, cx, move |t, r, cx| {
            if let Some(s) = t.settings_sheet() {
                s.busy = false;
                s.said = match r {
                    Ok(_) if ok.is_empty() => None,
                    Ok(_) => Some((true, ok.into())),
                    Err(api::ApiError::Status(_, m)) => Some((false, m)),
                    Err(e) => Some((false, e.to_string())),
                };
            }
            t.reload_settings(cx);
        });
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let ask = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Add".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = ask.await {
                let Some(p) = p.into_iter().next() else { return };
                let _ = this.update(cx, |t, cx| t.setting(move || send("POST", "/api/library/roots", &json!({"path": p})), "Added. Its photos appear as they are read.", cx));
            }
        })
        .detach();
    }

    fn settings_body(&self, s: &Settings, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.choice("set-tabs", &["Folders", "Phone", "Galleries"], 110., s.tab, window, cx, |t, i| {
            if let Tool::Settings(s) = t {
                (s.tab, s.said) = (i, None);
            }
        });
        let page = match s.tab {
            0 => self.folders_page(s, cx),
            1 => self.phone_page(s, window, cx),
            _ => self.galleries_page(s, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex().justify_center().child(tabs))
            .child(div().min_h(px(250.)).child(page))
            .when(s.busy, |d| d.child(spinner(14., pal().text_dim, window)))
            .children(s.said.as_ref().map(|(ok, t)| if *ok { dim(t.clone()) } else { wrong(t.clone()) }))
            .into_any_element()
    }

    fn folders_page(&self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let main = s.roots["camera_root"].as_str().unwrap_or("").to_string();
        let added: Vec<String> = s.roots["added"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let line = |p: &str| div().flex().items_center().gap(px(8.)).h(px(30.)).child(symbol("folder", 16., pal().text_dim)).child(div().flex_1().truncate().text_size(px(13.)).child(home_short(p)));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(line(&main).child(dim("Library, imports go here")))
            .children(added.into_iter().enumerate().map(|(i, p)| {
                let l = line(&p);
                l.child(button(format!("set-root-{i}"), None, "Remove").on_click(cx.listener(move |t, _, _, cx| {
                    let q = format!("/api/library/roots?path={}", api::urlencode(&p));
                    t.setting(move || send("DELETE", &q, &Value::Null), "Removed from the library. The files stay where they are.", cx)
                })))
            }))
            .child(div().mt(px(6.)).flex().child(button("set-add", Some("list-add"), "Add Folder…").on_click(cx.listener(|t, _, _, cx| t.add_folder(cx)))))
            .into_any_element()
    }

    fn phone_page(&self, s: &Settings, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let on = s.phone["enabled"] == true;
        let l = cx.listener(|t: &mut Photos, on: &bool, _, cx| {
            let on = *on;
            t.setting(move || send("PUT", "/api/phone", &json!({"enabled": on})), "", cx)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div().flex().items_center().justify_between().child(div().text_size(px(13.)).child("Phones on this network may connect")).child(switch("set-phone", on, window, move |v, w: &mut Window, cx: &mut App| l(&v, w, cx))),
            )
            .child(dim(if on { "Scan this with the Photoshopper3000 app on your phone. Whoever has the code can see and change your library." } else { "Off: only this computer can reach the library." }))
            .children(s.qr.as_ref().filter(|_| on).map(|(w, dark)| crate::organize::qr_body(s.phone["url"].as_str().unwrap_or(""), *w, dark.clone())))
            .when(on && s.qr.is_none() && !s.phone.is_null(), |d| d.child(wrong("Not connected to a network.")))
            .when(on, |d| {
                d.child(div().flex().child(button("set-token", None, "Disconnect All Phones").on_click(cx.listener(|t, _, _, cx| t.setting(|| send("PUT", "/api/phone", &json!({"new_token": true})), "The old code no longer works. Pair your phone again.", cx)))))
            })
            .into_any_element()
    }

    fn galleries_page(&self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let ready = s.galleries["configured"] == true;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(dim(if ready { "Albums can be published as web galleries." } else { "To publish albums as web galleries you need storage and the gallery site. The guide in the “gallery” folder of the source code shows how; Cloudflare's free plan is enough." }))
            .children(s.fields.iter().zip(FIELDS).map(|(i, f)| row(f.1, div().flex_1().child(i.clone())).when(f.0 == "secret_access_key" && s.galleries["has_secret"] == true, |d| d.child(dim("Saved; type to replace")))))
            .child(div().flex().justify_end().child(button_prominent("set-gal", None, "Test and Save").on_click(cx.listener(|t, _, _, cx| {
                let Some(s) = t.settings_sheet() else { return };
                let mut v = json!({});
                for (i, f) in s.fields.iter().zip(FIELDS) {
                    let text = i.read(cx).text().trim().to_string();
                    if f.0 != "secret_access_key" || !text.is_empty() {
                        v[f.0] = json!(text);
                    }
                }
                t.setting(move || send("PUT", "/api/publish/settings", &v), "Saved. The storage answers.", cx)
            }))))
            .into_any_element()
    }

    // ------------------------------------------------------------------ cards

    /// Which cards are in, for the sidebar.
    pub fn load_cards(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async { get("/api/sdcards") }).await;
            let _ = this.update(cx, |t, cx| {
                let Ok(v) = r else { return };
                t.sd_cards = v["items"].as_array().into_iter().flatten().filter_map(|c| Some((c["hash"].as_str()?.to_string(), card_name(c["label"].as_str()?), c["new_count"].as_u64()))).collect();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_clear(&mut self, path: String, rels: Vec<String>, cx: &mut Context<Self>) {
        self.progress("Comparing with your library…".into(), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { send("POST", &path, &json!({"selected": rels})) }).await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(v) => t.follow(
                    format!("/api/sdcards/jobs/{}", v["job_id"].as_str().unwrap_or("")),
                    |v| format!("Clearing the card… {} of {}", v["done"], v["total"]),
                    |t, v, cx| {
                        let n = |k: &str| v[k].as_u64().unwrap_or(0) as usize;
                        let kept = n("kept") + n("errored");
                        t.toast(
                            match v["error"].as_str() {
                                Some(e) => format!("Clearing the card stopped: {e}"),
                                None if kept > 0 => format!("Deleted {} from the card, kept {kept} that couldn't be checked", photos_n(n("deleted"))),
                                None => format!("Deleted {} from the card", photos_n(n("deleted"))),
                            },
                            false,
                            cx,
                        );
                        t.load_cards(cx);
                    },
                    cx,
                ),
                Err(e) => t.toast(format!("Couldn't clear the card: {e}"), false, cx),
            });
        })
        .detach();
    }

    pub fn run_import(&mut self, path: String, body: Value, n: usize, shift: Shift, cx: &mut Context<Self>) {
        self.progress(format!("Importing {}…", photos_n(n)), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { send("POST", &path, &body) }).await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(v) => t.follow_import(v["id"].as_str().unwrap_or("").to_string(), shift, cx),
                Err(e) => t.toast(format!("The import didn't start: {e}"), false, cx),
            });
        })
        .detach();
    }

    fn dates_off(&mut self, ids: Vec<String>, days: i64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { ids.chunks(500).try_for_each(|i| send("POST", "/api/photos/dates", &json!({"photo_ids": i, "shift_seconds": -days * 86_400})).map(drop)) }).await;
            if let Err(e) = r {
                let _ = this.update(cx, |t, cx| t.toast(format!("The photos are in, but their dates couldn't be put right: {e}"), false, cx));
            }
        })
        .detach();
    }

    fn follow_import(&mut self, id: String, mut shift: Shift, cx: &mut Context<Self>) {
        let sid = id.clone();
        let from = self.scope;
        self.follow(
            format!("/api/import/sessions/{id}"),
            |v| {
                let (got, all) = (v["received_bytes"].as_f64().unwrap_or(0.), v["total_bytes"].as_f64().unwrap_or(0.));
                let n = |k: &str| v["counts"][k].as_u64().unwrap_or(0);
                format!("Importing… {} of {} ({:.1} of {:.1} GB)", n("done"), n("done") + n("pending"), got / 1e9, all / 1e9)
            },
            move |t, v, cx| {
                let n = |k: &str| v["counts"][k].as_u64().unwrap_or(0) as usize;
                let failed: Vec<String> = v["files"].as_array().into_iter().flatten().filter(|f| f["status"] == "failed").filter_map(|f| f["fid"].as_str().map(String::from)).collect();
                t.load_cards(cx);
                t.org.imports = None;
                t.load_imports(cx);
                // The camera's clock was ahead: each photo is put right once.
                let mut wrong = Vec::new();
                for f in v["files"].as_array().into_iter().flatten().filter(|f| f["status"] == "done") {
                    if let (Some(id), Some(src)) = (f["photo_id"].as_str(), f["src"].as_str()) {
                        if shift.1.remove(src) {
                            wrong.push(id.to_string());
                        }
                    }
                }
                if !wrong.is_empty() {
                    t.dates_off(wrong, shift.0, cx);
                }
                // Still where the import was started: on to what came in.
                if t.scope == from && t.viewer.is_none() && t.org.sheet.is_none() && !t.board_open() && n("done") > 0 {
                    t.set_scope(Scope::Imported, cx);
                }
                if failed.is_empty() {
                    let dup = n("duplicate");
                    t.toast(format!("Imported {}{}", photos_n(n("done")), if dup > 0 { format!(", {dup} were there already") } else { String::new() }), false, cx);
                    return;
                }
                let text = format!("Imported {}, {} failed", photos_n(n("done")), failed.len());
                t.notice = Some(text.clone());
                let retry: crate::Retry = std::rc::Rc::new(move |t: &mut Photos, cx: &mut Context<Photos>| {
                    let (sid, failed, shift) = (sid.clone(), failed.clone(), shift.clone());
                    t.notice = None;
                    t.progress(format!("Trying {} again…", photos_n(failed.len())), cx);
                    cx.spawn(async move |this, cx| {
                        let s = sid.clone();
                        let r = cx.background_executor().spawn(async move { failed.iter().try_for_each(|f| send("POST", &format!("/api/import/sessions/{s}/files/{f}/retry"), &json!({})).map(drop)) }).await;
                        let _ = this.update(cx, |t, cx| match r {
                            Ok(()) => t.follow_import(sid, shift, cx),
                            Err(e) => t.toast(e.to_string(), false, cx),
                        });
                    })
                    .detach();
                });
                t.notice_retry = Some((text, retry));
                t.org.toast = None;
                cx.notify();
            },
            cx,
        );
    }

    // ------------------------------------------------------------------ denoise

    fn denoise_sheet(&mut self) -> Option<&mut Denoise> {
        match self.tool() {
            Some(Tool::Denoise(d)) => Some(d),
            _ => None,
        }
    }

    pub fn open_denoise(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.share_targets().into_iter().filter(|i| self.lib.get(i).is_some_and(|i| i.is_raw())).collect();
        let Some(first) = ids.first().cloned() else {
            return self.toast("Only RAW photos can be denoised", false, cx);
        };
        self.open_tool(Tool::Denoise(Denoise { ids, info: None, model: 1, replace: true, before: None, after: None, show_before: false, busy: false, error: None }), cx);
        self.ask(move || get(&format!("/api/photos/{first}/denoise")), cx, |t, r, cx| {
            let Some(d) = t.denoise_sheet() else { return };
            match r {
                Ok(v) => {
                    d.info = Some(v);
                    t.denoise_preview(cx);
                }
                Err(e) => d.error = Some(e.to_string()),
            }
        });
    }

    fn denoise_preview(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.denoise_sheet() else { return };
        let (id, model) = (d.ids[0].clone(), d.model);
        (d.busy, d.error) = (true, None);
        cx.notify();
        self.ask(move || send("POST", &format!("/api/photos/{id}/denoise/preview"), &json!({"model": MODELS[model].0})), cx, move |t, r, cx| {
            let Some(d) = t.denoise_sheet() else { return };
            d.busy = false;
            if d.model != model {
                return t.denoise_preview(cx); // changed meanwhile
            }
            match r {
                Ok(v) => (d.before, d.after) = (jpeg_uri(&v["before"]), jpeg_uri(&v["after"])),
                Err(e) => d.error = Some(e.to_string()),
            }
        });
    }

    fn denoise_body(&self, d: &Denoise, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let labels = MODELS.map(|m| m.1);
        let seg = {
            let l = cx.listener(|t: &mut Photos, i: &usize, _, cx| {
                let Some(d) = t.denoise_sheet().filter(|d| d.model != *i) else { return };
                d.model = *i;
                if !d.busy {
                    t.denoise_preview(cx);
                }
            });
            segmented_text("dn-model", &labels, 90., d.model, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window)
        };
        let side = self.choice("dn-side", &["Before", "After"], 70., if d.show_before { 0 } else { 1 }, window, cx, |t, i| {
            if let Tool::Denoise(d) = t {
                d.show_before = i == 0;
            }
        });
        let info = d.info.as_ref().map(|v| {
            let secs = v["estimates"][MODELS[d.model].0].as_f64().unwrap_or(0.) * d.ids.len() as f64;
            let time = if secs < 90. { format!("{secs:.0} s") } else { format!("{:.0} min", secs / 60.) };
            let hint = match v["recommendation"].as_str() {
                Some("low") => ". Little noise to remove here",
                _ => "",
            };
            format!("ISO {}, takes about {time}{hint}", v["iso"])
        });
        let l = cx.listener(|t: &mut Photos, on: &bool, _, cx| {
            if let Some(d) = t.denoise_sheet() {
                d.replace = *on;
            }
            cx.notify();
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .relative()
                    .h(px(340.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(rgba(pal().placeholder))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(if d.show_before { d.before.clone() } else { d.after.clone() }.map(|i| img(i).size_full().object_fit(ObjectFit::Cover)))
                    .when(d.busy, |x| x.child(div().absolute().child(spinner(24., 0xffffff, window)))),
            )
            .child(div().flex().justify_between().child(seg).child(side))
            .children(info.map(dim))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(13.)).child("Use the copy in albums instead of the original"))
                    .child(switch("dn-replace", d.replace, window, move |v, w: &mut Window, cx: &mut App| l(&v, w, cx))),
            )
            .child(dim("Makes a new RAW beside the original, with the same edits. The first time, the denoiser is downloaded (up to 22 MB)."))
            .children(d.error.clone().map(wrong))
            .into_any_element()
    }

    fn start_denoise(&mut self, d: Denoise, cx: &mut Context<Self>) {
        let n = d.ids.len();
        let body = json!({"photo_ids": d.ids, "model": MODELS[d.model].0, "replace_in_albums": d.replace});
        self.progress(format!("Denoising {}…", photos_n(n)), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { send("POST", "/api/denoise", &body) }).await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(v) => t.follow(
                    format!("/api/denoise/jobs/{}", v["id"].as_str().unwrap_or("")),
                    |v| {
                        let (done, all) = (v["done"].as_u64().unwrap_or(0), v["total"].as_u64().unwrap_or(1));
                        let pct = (v["progress"].as_f64().unwrap_or(0.) * 100.).round();
                        if all > 1 { format!("Denoising {} of {all}… {pct} %", (done + 1).min(all)) } else { format!("Denoising… {pct} %") }
                    },
                    |t, v, cx| {
                        let made = v["copies"].as_object().map_or(0, |m| m.len());
                        let failed = v["errored"].as_u64().unwrap_or(0);
                        t.toast(
                            match (v["error"].as_str(), made) {
                                (Some(e), 0) => format!("Denoising failed: {e}"),
                                _ if failed > 0 => format!("Denoised {}, {failed} failed", photos_n(made)),
                                _ => format!("Denoised {}", photos_n(made)),
                            },
                            false,
                            cx,
                        );
                        t.load_albums(cx);
                    },
                    cx,
                ),
                Err(e) => t.toast(format!("Couldn't start: {e}"), false, cx),
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ slideshow

    // ------------------------------------------------------------ a gallery's options

    pub fn open_gallery_options(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gesture_album().and_then(|a| self.gallery_of(a)).cloned() else { return };
        self.open_tool(Tool::Gallery(g), cx);
    }

    fn gallery_body(&self, g: &api::Gallery, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let auto = cx.listener(|t: &mut Photos, on: &bool, _, cx| {
            if let Some(Tool::Gallery(g)) = t.tool() {
                g.auto = *on;
            }
            cx.notify();
        });
        let full = cx.listener(|t: &mut Photos, on: &bool, _, cx| {
            if let Some(Tool::Gallery(g)) = t.tool() {
                g.full = *on;
            }
            cx.notify();
        });
        let line = |label: &'static str, sw: AnyElement| div().flex().items_center().justify_between().child(div().text_size(px(13.)).child(label)).child(sw);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(line("Put changes online automatically", switch("gal-auto", g.auto, window, move |v, w: &mut Window, cx: &mut App| auto(&v, w, cx)).into_any_element()))
            .child(dim("Off: only when you choose Sync Gallery Now."))
            .child(line("Visitors can download full-size pictures", switch("gal-full", g.full, window, move |v, w: &mut Window, cx: &mut App| full(&v, w, cx)).into_any_element()).mt(px(6.)))
            .child(dim(if g.full { "The finished pictures, never your originals." } else { "The full-size files leave the web with the next sync." }))
            .into_any_element()
    }

    fn save_gallery(&mut self, g: api::Gallery, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { send("PATCH", &format!("/api/publish/targets/{}", g.id), &json!({"full_res": g.full, "auto_sync": g.auto})) }).await;
            let _ = this.update(cx, |t, cx| {
                match r {
                    Ok(_) => t.toast("Gallery options saved", false, cx),
                    Err(e) => t.toast(format!("Couldn't save: {e}"), false, cx),
                }
                t.load_galleries(cx);
            });
        })
        .detach();
    }

    pub fn open_slideshow(&mut self, cx: &mut Context<Self>) {
        // Nothing selected: everything shown, in its order.
        let mut ids = self.share_targets();
        if ids.len() < 2 && self.viewer.is_none() {
            ids = self.view.iter().map(|&i| self.lib.items[i].id.clone()).collect();
        } else {
            let sel: HashSet<String> = ids.into_iter().collect();
            ids = self.view.iter().map(|&i| &self.lib.items[i].id).filter(|i| sel.contains(*i)).cloned().collect();
        }
        ids.retain(|i| self.lib.get(i).is_some_and(|i| !i.is_video()));
        if ids.is_empty() {
            return self.toast("Select the photos for the slideshow first", false, cx);
        }
        if ids.len() > 1000 {
            return self.toast("That is more than 1000 photos. Select the ones for the slideshow first", false, cx);
        }
        self.open_tool(Tool::Slideshow(Slideshow { ids, seconds: 1, transition: 1, shape: 0, fit: 0, music: None, error: None }), cx);
        self.ask(|| get("/api/slideshow"), cx, |t, r, _| {
            if let (Ok(v), Some(Tool::Slideshow(s))) = (r, t.tool()) {
                if v["available"] != true {
                    s.error = Some("Slideshows need ffmpeg. Install it with your system's software manager.".into());
                }
            }
        });
    }

    fn pick_music(&mut self, cx: &mut Context<Self>) {
        let ask = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = ask.await {
                let _ = this.update(cx, |t, cx| {
                    if let Some(Tool::Slideshow(s)) = t.tool() {
                        s.music = p.into_iter().next();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn slideshow_body(&self, s: &Slideshow, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        macro_rules! pick {
            ($id:expr, $of:expr, $w:expr, $field:ident) => {
                self.choice($id, &$of, $w, s.$field, window, cx, |t, i| {
                    if let Tool::Slideshow(s) = t {
                        s.$field = i;
                    }
                })
            };
        }
        let secs = SECONDS[s.seconds].0 * s.ids.len() as f64;
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row("Each photo", pick!("sl-sec", SECONDS.map(|x| x.1), 60., seconds)))
            .child(row("Between them", pick!("sl-tr", TRANSITIONS.map(|x| x.1), 104., transition)))
            .child(row("Picture", pick!("sl-shape", SHAPES.map(|x| x.2), 80., shape)))
            .child(row("Photos", pick!("sl-fit", FITS.map(|x| x.1), 104., fit)))
            .child(row(
                "Music",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(s.music.as_ref().map(|m| div().max_w(px(170.)).truncate().text_size(px(13.)).child(m.file_name().unwrap_or_default().to_string_lossy().to_string())))
                    .child(button("sl-music", None, if s.music.is_some() { "Change…" } else { "Choose…" }).on_click(cx.listener(|t, _, _, cx| t.pick_music(cx))))
                    .when(s.music.is_some(), |d| {
                        d.child(button("sl-nomusic", None, "None").on_click(cx.listener(|t, _, _, cx| {
                            if let Some(Tool::Slideshow(s)) = t.tool() {
                                s.music = None;
                                cx.notify();
                            }
                        })))
                    }),
            ))
            .child(dim(format!("About {}:{:02} long. Saved to Videos.", secs as u64 / 60, secs as u64 % 60)))
            .children(s.error.clone().map(wrong))
            .into_any_element()
    }

    fn start_slideshow(&mut self, s: Slideshow, cx: &mut Context<Self>) {
        let (w, h, _) = SHAPES[s.shape];
        let body = json!({"photo_ids": s.ids, "order": "given", "seconds_per_photo": SECONDS[s.seconds].0, "transition": TRANSITIONS[s.transition].0, "width": w, "height": h, "fit": FITS[s.fit].0, "audio": s.music});
        self.progress("Making the slideshow…".into(), cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { send("POST", "/api/slideshow", &body) }).await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(v) => {
                    let job = format!("/api/slideshow/jobs/{}", v["id"].as_str().unwrap_or(""));
                    let video = format!("{job}/video");
                    t.follow(
                        job,
                        |v| match v["phase"].as_str() {
                            Some("frames") => format!("Slideshow: photo {} of {}", v["done"], v["total"]),
                            _ => format!("Slideshow: writing the video… {} %", v["encode_pct"]),
                        },
                        move |t, v, cx| match v["error"].as_str() {
                            Some(e) => t.toast(format!("The slideshow failed: {e}"), false, cx),
                            None => t.save_slideshow(video, cx),
                        },
                        cx,
                    );
                }
                Err(e) => t.toast(format!("Couldn't start: {e}"), false, cx),
            });
        })
        .detach();
    }

    fn save_slideshow(&mut self, video: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let dir = dirs::video_dir().or_else(dirs::home_dir).ok_or("no folder to save to")?;
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let name = format!("Slideshow {}", chrono::Local::now().format("%Y-%m-%d %H.%M"));
                    let to = (1..).map(|n| dir.join(if n == 1 { format!("{name}.mp4") } else { format!("{name} ({n}).mp4") })).find(|p| !p.exists()).unwrap();
                    api::download(&video, &to).map_err(|e| e.to_string())?;
                    Ok::<_, String>(dir)
                })
                .await;
            let _ = this.update(cx, |t, cx| match r {
                Ok(dir) => t.show_toast(Toast { text: "Slideshow saved".into(), undo: false, at: Instant::now(), reveal: Some(dir), sticky: false }, cx),
                Err(e) => t.toast(format!("Couldn't save the slideshow: {e}"), false, cx),
            });
        })
        .detach();
    }
}

impl Settings {
    fn set_phone(&mut self, v: Value) {
        self.qr = v["pair"].as_str().and_then(|p| qrcode::QrCode::new(p).ok()).map(|c| (c.width(), c.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect()));
        self.phone = v;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        assert_eq!(super::unbase64("aGk="), b"hi");
        assert_eq!(super::unbase64("/+8A"), [0xff, 0xef, 0]);
    }
}
