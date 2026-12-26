//! Getting photos out of the library (export, copy, wallpaper, open with the default app),
//! into it (files dropped on the window) and onto the web (Photoshopper's galleries).
//!
//! Exports go to ~/Downloads, never into ~/Pictures: that is a library root, and anything
//! saved there would come back as a new photo.

use crate::organize::{Sheet, Toast};
use crate::{api, library::Scope, Photos};
use gpui::{div, prelude::*, px, rgb, App, Context, ExternalPaths, Window};
use lumen_ui::{controls::segmented_text, input::{InputEvent, TextInput}, menu::Item as MenuItem, theme::*};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Rendered through the photo's Photoshopper edit.
    Jpeg,
    /// The file as it is on disk (plus its .xmp sidecar).
    Original,
}

pub const SIZES: [(u32, &str); 4] = [(0, "Full Size"), (4096, "4096 px"), (2048, "2048 px"), (1080, "1080 px")];
pub const QUALITIES: [(u8, &str); 2] = [(95, "High"), (85, "Medium")];

pub struct Share {
    pub format: Format,
    /// Index into SIZES / QUALITIES.
    pub size: usize,
    pub quality: usize,
    /// A print frame around exported JPEGs.
    pub frame: crate::frames::Frame,
    /// Published galleries; None until loaded or when publishing isn't set up.
    pub galleries: Option<Vec<api::Gallery>>,
    pub busy: bool,
}

impl Default for Share {
    fn default() -> Self {
        Share { format: Format::Jpeg, size: 0, quality: 0, frame: crate::frames::Frame::Off, galleries: None, busy: false }
    }
}

const RAW_EXTS: [&str; 9] = ["arw", "cr2", "cr3", "nef", "dng", "raf", "orf", "rw2", "srw"];
const MEDIA_EXTS: [&str; 14] = ["jpg", "jpeg", "png", "heic", "heif", "webp", "tif", "tiff", "gif", "avif", "mp4", "mov", "m4v", "webm"];

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Opens a folder in Files (Lumen's, else the desktop's).
pub fn reveal(dir: &Path) {
    let bin = dirs::home_dir().map(|h| h.join(".local/bin/lumen-files")).filter(|p| p.exists());
    let mut c = match bin {
        Some(b) => Command::new(b),
        None => Command::new("xdg-open"),
    };
    let _ = c.arg(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// `dir/name`, or `dir/name 2.ext` … when taken.
pub(crate) fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name.to_string(), String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem} {i}{ext}"))).find(|p| !p.exists()).unwrap()
}

fn export_dir() -> PathBuf {
    let base = dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads"))).unwrap_or_else(std::env::temp_dir);
    base.join(format!("Photos Export {}", chrono::Local::now().format("%Y-%m-%d %H.%M.%S")))
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("lumen-photos/share")
}

enum Progress {
    Step(String),
    /// rendered so far, of how many
    Count(u64, u64),
    /// saved, the photos that failed, the folder
    Done(Result<(usize, Vec<String>, PathBuf), String>),
}

impl Photos {
    /// The photos a share gesture is about: the one in the viewer, else the selection.
    pub fn share_targets(&self) -> Vec<String> {
        match &self.viewer {
            Some(v) => vec![v.id.clone()],
            None => self.selected_ids(),
        }
    }

    pub fn open_export(&mut self, cx: &mut Context<Self>) {
        let ids = self.share_targets();
        if ids.is_empty() || self.share.busy {
            return;
        }
        self.org.sheet = Some(Sheet::Export { ids });
        cx.notify();
    }

    pub fn export_body(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let row = |label: &'static str, el: gpui::AnyElement| {
            div().flex().items_center().gap(px(10.)).child(div().w(px(56.)).text_size(px(12.)).text_color(rgb(pal().text_dim)).child(label)).child(el)
        };
        let jpeg = self.share.format == Format::Jpeg;
        let fmt = {
            let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                this.share.format = if *i == 0 { Format::Jpeg } else { Format::Original };
                cx.notify();
            });
            segmented_text("x-format", &["JPEG", "Original"], 90., if jpeg { 0 } else { 1 }, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window)
        };
        let size = {
            let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                this.share.size = *i;
                cx.notify();
            });
            let labels: Vec<&str> = SIZES.iter().map(|s| s.1).collect();
            segmented_text("x-size", &labels, 68., self.share.size, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window)
        };
        let quality = {
            let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                this.share.quality = *i;
                cx.notify();
            });
            let labels: Vec<&str> = QUALITIES.iter().map(|s| s.1).collect();
            segmented_text("x-quality", &labels, 68., self.share.quality, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window)
        };
        let frame = {
            use crate::frames::Frame;
            let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                this.share.frame = [Frame::Off, Frame::Gallery, Frame::Darkroom][*i];
                cx.notify();
            });
            let at = match self.share.frame {
                Frame::Off => 0,
                Frame::Gallery => 1,
                Frame::Darkroom => 2,
            };
            segmented_text("x-frame", &["None", "Gallery", "Darkroom"], 80., at, move |i, w: &mut Window, cx: &mut App| l(&i, w, cx), window)
        };
        let note = if jpeg {
            "With each photo's Photoshopper edit. Videos are copied as they are."
        } else {
            "The files as they are, with their .xmp sidecars."
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row("Format", fmt.into_any_element()))
            .when(jpeg, |d| d.child(row("Size", size.into_any_element())).child(row("Quality", quality.into_any_element())).child(row("Frame", frame.into_any_element())))
            .child(div().text_size(px(12.)).text_color(rgb(pal().text_dim)).child(format!("{note} Saved to a new folder in Downloads.")))
            .into_any_element()
    }

    pub fn start_export(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let jpeg = self.share.format == Format::Jpeg;
        let long_edge = Some(SIZES[self.share.size].0).filter(|&s| s > 0);
        let quality = QUALITIES[self.share.quality].0;
        let frame = self.share.frame;
        let stocks: std::collections::HashMap<String, Option<String>> = ids.iter().filter_map(|id| Some((id.clone(), self.lib.get(id)?.film.clone()))).collect();
        // (id, original path, is video, file name)
        let items: Vec<(String, Option<PathBuf>, bool, String)> =
            ids.iter().filter_map(|id| self.lib.get(id)).map(|i| (i.id.clone(), i.path.clone().map(PathBuf::from), i.is_video(), i.filename.clone())).collect();
        let n = items.len();
        self.share.busy = true;
        self.activity.export = Some((0, n as u64));
        self.progress(format!("Exporting {n} {}…", if n == 1 { "photo" } else { "photos" }), cx);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Progress>();
        std::thread::spawn(move || {
            let res = export_work(&items, jpeg, long_edge, quality, frame, &stocks, &tx);
            let _ = tx.unbounded_send(Progress::Done(res));
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(p) = rx.next().await {
                let done = matches!(p, Progress::Done(_));
                let _ = this.update(cx, |t, cx| match p {
                    Progress::Step(s) => t.progress(s, cx),
                    Progress::Count(d, n) => {
                        t.activity.export = Some((d, n));
                        cx.notify();
                    }
                    Progress::Done(r) => {
                        t.share.busy = false;
                        t.activity.export = None;
                        match r {
                            Ok((ok, failed, dir)) => {
                                let mut text = format!("Exported {ok} {}", if ok == 1 { "file" } else { "files" });
                                if !failed.is_empty() {
                                    text += &format!(" ({} failed, see Background Activity)", failed.len());
                                    t.activity.failures.push(crate::activity::Failure::Export { ids: failed, at: Instant::now() });
                                }
                                t.show_toast(Toast { text, undo: false, at: Instant::now(), reveal: Some(dir), sticky: false }, cx);
                            }
                            Err(e) => t.toast(format!("Export failed: {e}"), false, cx),
                        }
                    }
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// A toast that stays while work runs.
    pub fn progress(&mut self, text: String, cx: &mut Context<Self>) {
        self.org.toast = Some(Toast { text, undo: false, at: Instant::now(), reveal: None, sticky: true });
        cx.notify();
    }

    // ------------------------------------------------------------------ share menu

    pub fn share_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.share_items();
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// Export, Copy, Wallpaper, Open: the Share menu (also a submenu of the photo menu).
    pub fn share_items(&self) -> Vec<MenuItem> {
        use crate::commands::{item, item_as};
        let ids = self.share_targets();
        let n = ids.len();
        let one = self.lib.get(ids.first().map(String::as_str).unwrap_or_default()).cloned();
        let image = one.as_ref().is_some_and(|i| !i.is_video());
        vec![
            item_as(if n > 1 { format!("Export {n} Photos…") } else { "Export…".into() }, crate::ExportPhotos).enabled(n > 0),
            item(crate::CopyPhotos).enabled(n > 0),
            MenuItem::Separator,
            item(crate::DenoisePhotos).enabled(ids.iter().any(|i| self.lib.get(i).is_some_and(|i| i.is_raw()))),
            item(crate::MakeSlideshow).enabled(n > 1),
            MenuItem::Separator,
            item(crate::SetWallpaper).enabled(n == 1 && image),
            item(crate::OpenDefault).enabled(n == 1 && one.as_ref().is_some_and(|i| i.path.is_some())),
        ]
    }

    /// Ctrl+C: one photo goes on the clipboard as a picture (its edit, 4096 px); several go
    /// as files (originals when they need no rendering).
    pub fn copy_photos(&mut self, cx: &mut Context<Self>) {
        let ids = self.share_targets();
        if ids.is_empty() {
            return;
        }
        let items: Vec<(String, Option<PathBuf>, bool)> = ids
            .iter()
            .filter_map(|id| self.lib.get(id))
            .map(|i| {
                let plain = i.is_video() || (!i.has_edit && !i.path.as_deref().is_some_and(|p| RAW_EXTS.contains(&ext(Path::new(p)).as_str())));
                (i.id.clone(), i.path.clone().map(PathBuf::from), plain)
            })
            .collect();
        let n = items.len();
        if n > 1 {
            self.progress(format!("Copying {n} photos…"), cx);
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { copy_work(&items) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(()) => t.toast(if n == 1 { "Copied".to_string() } else { format!("Copied {n} photos") }, false, cx),
                Err(e) => t.toast(format!("Couldn't copy: {e}"), false, cx),
            });
        })
        .detach();
    }

    /// The photo (its edit, screen-sized) becomes the wallpaper.
    pub fn set_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.share_targets().into_iter().next() else { return };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let dir = dirs::data_dir().ok_or("no data folder")?.join("lumen/wallpapers");
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    // Old Photos wallpapers go: only the current one is kept.
                    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                        if e.file_name().to_string_lossy().starts_with("photos-") {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                    let to = dir.join(format!("photos-{id}.jpg"));
                    api::save_preview(&id, 3840, &to).map_err(|e| e.to_string())?;
                    wallpaper(&to)
                })
                .await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(()) => t.toast("Wallpaper set", false, cx),
                Err(e) => t.toast(format!("Couldn't set the wallpaper: {e}"), false, cx),
            });
        })
        .detach();
    }

    pub fn open_default(&mut self) {
        let Some(p) = self.share_targets().first().and_then(|id| self.lib.get(id)?.path.clone()) else { return };
        let _ = Command::new("xdg-open").arg(p).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }

    // ------------------------------------------------------------------ drops

    /// Files or folders dropped on the window join the library: RAWs through the camera
    /// importer (filed by date, verified, duplicates skipped), everything else copied into
    /// Pictures/Imports/<today> (files already inside a library folder are only rescanned).
    pub fn on_files_dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.import_paths(paths.paths(), cx);
    }

    pub fn import_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut files = Vec::new();
        for p in paths {
            collect(p, &mut files, 0);
        }
        if files.is_empty() {
            self.toast("Nothing there Photos can show", false, cx);
            return;
        }
        let n = files.len();
        // One folder dropped: its name labels the batch in Recently Imported.
        let label = match paths {
            [p] if p.is_dir() => p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Dropped".into()),
            _ => "Dropped".into(),
        };
        self.progress(format!("Importing {n} {}…", if n == 1 { "file" } else { "files" }), cx);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { import_work(files, &label) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok((new, known)) => {
                    let mut text = format!("Imported {new} {}", if new == 1 { "file" } else { "files" });
                    if known > 0 {
                        text += &format!(", {known} already in the library");
                    }
                    t.toast(text, false, cx);
                    if t.scope == Scope::Imported {
                        t.load_imports(cx);
                    }
                }
                Err(e) => t.toast(format!("Import failed: {e}"), false, cx),
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ galleries

    pub fn load_galleries(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Ok(g) = cx.background_executor().spawn(async { api::galleries() }).await {
                // While a gallery is still uploading, look again shortly.
                let busy = g.iter().flatten().any(|g| g.live < g.total);
                let _ = this.update(cx, |t, cx| {
                    t.share.galleries = g;
                    cx.notify();
                });
                if busy {
                    cx.background_executor().timer(std::time::Duration::from_secs(15)).await;
                    let _ = this.update(cx, |t, cx| t.load_galleries(cx));
                }
            }
        })
        .detach();
    }

    pub fn gallery_of(&self, album: i64) -> Option<&api::Gallery> {
        self.share.galleries.iter().flatten().find(|g| g.album_id == album)
    }

    /// The album menu's gallery part.
    pub fn gallery_items(&self, album: i64) -> Vec<MenuItem> {
        if self.share.galleries.is_none() {
            return Vec::new();
        }
        match self.gallery_of(album) {
            Some(_) => vec![
                Some(MenuItem::Separator),
                on_path("lumen-share").then(|| MenuItem::new("AirDrop Gallery Link…", crate::AirDropGalleryLink)),
                Some(MenuItem::new("Copy Gallery Link", crate::CopyGalleryLink)),
                Some(MenuItem::new("Show QR Code…", crate::GalleryQr)),
                Some(MenuItem::new("Open Gallery", crate::OpenGallery)),
                Some(MenuItem::new("Sync Gallery Now", crate::SyncGallery)),
                Some(MenuItem::new("Gallery Options…", crate::GalleryOptions)),
                Some(MenuItem::new("Take Gallery Offline…", crate::Unpublish)),
            ]
            .into_iter()
            .flatten()
            .collect(),
            None => vec![MenuItem::Separator, MenuItem::new("Publish as Gallery…", crate::PublishAlbum)],
        }
    }

    /// The album an album/gallery gesture is about: the right-clicked one, else the open one.
    pub fn gesture_album(&mut self) -> Option<i64> {
        self.org.menu_album.take().or(match self.scope {
            Scope::Album(a) => Some(a),
            Scope::Albums => self.albums.cursor,
            _ => None,
        })
    }

    pub fn start_publish(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.gesture_album() else { return };
        let name = self.album(album).map(|a| a.name.clone()).unwrap_or_default();
        let input = cx.new(|cx| TextInput::new(name, "Gallery title", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {}
        });
        self.org.focus_next = Some(gpui::Focusable::focus_handle(input.read(cx), cx));
        self.org.sheet = Some(Sheet::Publish { album, input, _sub: sub });
        cx.notify();
    }

    pub fn publish(&mut self, album: i64, title: String, cx: &mut Context<Self>) {
        self.gallery_call(move || api::publish_album(album, &title), "Publishing — the link is ready in a moment", cx);
    }

    pub fn start_unpublish(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gesture_album().and_then(|a| self.gallery_of(a)).map(|g| g.id) else { return };
        self.org.sheet = Some(Sheet::Unpublish { gallery: g });
        cx.notify();
    }

    pub fn unpublish(&mut self, gallery: i64, cx: &mut Context<Self>) {
        self.gallery_call(move || api::unpublish(gallery), "Gallery taken offline", cx);
    }

    pub fn sync_gallery(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gesture_album().and_then(|a| self.gallery_of(a)).map(|g| g.id) else { return };
        self.gallery_call(move || api::sync_gallery(g), "Syncing the gallery", cx);
    }

    pub fn copy_gallery_link(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.gesture_album().and_then(|a| self.gallery_of(a)).map(|g| g.url.clone()) else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.toast("Link copied", false, cx);
    }

    /// The gallery link on Lumen's AirDrop sheet (`lumen-share --url`): an iPhone or Mac gets
    /// it as a link that opens in Safari, a LocalSend device as a message with Open / Copy.
    /// The album's cover is the picture beside the title.
    pub fn airdrop_gallery_link(&mut self, cx: &mut Context<Self>) {
        let Some(album) = self.gesture_album() else { return };
        let Some(g) = self.gallery_of(album).cloned() else { return };
        let cover = self.album(album).and_then(|a| a.cover_id.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    // The cover, small: the sheet shows it at 60 px.
                    let thumb = cover.and_then(|id| {
                        let dir = cache_dir();
                        std::fs::create_dir_all(&dir).ok()?;
                        let to = dir.join(format!("gallery-{}.jpg", g.id));
                        api::save_preview(&id, 256, &to).ok().map(|_| to)
                    });
                    let mut c = Command::new("lumen-share");
                    c.args(["--url", &g.url, "--title", &g.title]);
                    if let Some(t) = &thumb {
                        c.arg("--thumb").arg(t);
                    }
                    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|_| g.url)
                })
                .await;
            if let Err(url) = res {
                // No Lumen AirDrop here: the link still goes somewhere useful.
                let _ = this.update(cx, |t, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                    t.toast("AirDrop isn't available here — link copied instead", false, cx);
                });
            }
        })
        .detach();
    }

    /// A sheet with the gallery link as a QR code, for a phone across the table.
    pub fn show_gallery_qr(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.gesture_album().and_then(|a| self.gallery_of(a)).cloned() else { return };
        match qrcode::QrCode::with_error_correction_level(g.url.as_bytes(), qrcode::EcLevel::M) {
            Ok(code) => {
                let w = code.width();
                let dark = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
                self.org.sheet = Some(Sheet::GalleryQr { title: g.title, url: g.url, width: w, dark });
                cx.notify();
            }
            Err(e) => self.toast(format!("No QR code for this link: {e}"), false, cx),
        }
    }

    pub fn open_gallery(&mut self) {
        let Some(url) = self.gesture_album().and_then(|a| self.gallery_of(a)).map(|g| g.url.clone()) else { return };
        let _ = Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }

    fn gallery_call(&mut self, f: impl FnOnce() -> Result<(), api::ApiError> + Send + 'static, ok: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { f() }).await;
            let _ = this.update(cx, |t, cx| {
                match res {
                    Ok(()) => t.toast(ok, false, cx),
                    Err(e) => t.toast(e.to_string(), false, cx),
                }
                t.load_galleries(cx);
                t.load_albums(cx);
            });
        })
        .detach();
    }
}

/// Media files under `p` (folders two levels deep; hidden ones skipped).
fn collect(p: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
        return;
    }
    if p.is_dir() {
        if depth < 3 {
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                collect(&e.path(), out, depth + 1);
            }
        }
    } else {
        let e = ext(p);
        if RAW_EXTS.contains(&e.as_str()) || MEDIA_EXTS.contains(&e.as_str()) {
            out.push(p.to_path_buf());
        }
    }
}

fn export_work(
    items: &[(String, Option<PathBuf>, bool, String)],
    jpeg: bool,
    long_edge: Option<u32>,
    quality: u8,
    frame: crate::frames::Frame,
    stocks: &std::collections::HashMap<String, Option<String>>,
    tx: &futures::channel::mpsc::UnboundedSender<Progress>,
) -> Result<(usize, Vec<String>, PathBuf), String> {
    let dir = export_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut ok = 0;
    let mut failed: Vec<String> = Vec::new();
    let copy = |src: &Path| -> bool {
        let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let to = unique(&dir, &name);
        let done = std::fs::copy(src, &to).is_ok();
        // The sidecar travels along (photo.ARW.xmp or photo.xmp).
        for side in [PathBuf::from(format!("{}.xmp", src.display())), src.with_extension("xmp")] {
            if side.is_file() {
                let _ = std::fs::copy(&side, PathBuf::from(format!("{}.xmp", to.display())));
                break;
            }
        }
        done
    };
    let render: Vec<String> = items.iter().filter(|(_, _, v, _)| jpeg && !v).map(|(id, ..)| id.clone()).collect();
    for (id, path, video, _) in items {
        if jpeg && !video {
            continue;
        }
        match path.as_deref().filter(|p| p.is_file()) {
            Some(p) if copy(p) => ok += 1,
            _ => failed.push(id.clone()),
        }
    }
    if !render.is_empty() {
        let job = api::export_start(&render, long_edge, quality).map_err(|e| e.to_string())?;
        let v = loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let v = api::export_job(&job).map_err(|e| e.to_string())?;
            let _ = tx.unbounded_send(Progress::Count(v["done"].as_u64().unwrap_or(0), render.len() as u64));
            let _ = tx.unbounded_send(Progress::Step(format!(
                "Exporting {} of {}…",
                (v["done"].as_u64().unwrap_or(0) + 1).min(render.len() as u64),
                render.len()
            )));
            match v["state"].as_str() {
                Some("done") => break v,
                Some("error") => return Err(v["error"].as_str().unwrap_or("render failed").to_string()),
                _ => {}
            }
        };
        // which photo each file is: "IMG_1234-edit.jpg" ← IMG_1234.ARW
        let stem = |n: &str| Path::new(n).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let mut saved: std::collections::HashSet<String> = Default::default();
        for f in v["files"].as_array().into_iter().flatten() {
            let Some(name) = f["name"].as_str() else { continue };
            let out = name.strip_suffix("-edit.jpg").map(|s| format!("{s}.jpg")).unwrap_or_else(|| name.to_string());
            let to = unique(&dir, &out);
            if api::export_file(&job, name, &to).is_ok() {
                if frame != crate::frames::Frame::Off {
                    let id = items.iter().find(|(_, _, _, f)| stem(f) == stem(&out)).map(|(id, ..)| id.clone()).unwrap_or_default();
                    let _ = tx.unbounded_send(Progress::Step(format!("Framing {out}…")));
                    if let Err(e) = frame_file(&to, frame, &id, stocks.get(&id).cloned().flatten().as_deref(), quality) {
                        eprintln!("export: framing {out}: {e}");
                    }
                }
                ok += 1;
                saved.insert(stem(&out));
            }
        }
        for (id, _, video, filename) in items {
            if !video && render.contains(id) && !saved.contains(&stem(filename)) {
                failed.push(id.clone());
            }
        }
    }
    Ok((ok, failed, dir))
}

/// Puts a print frame around an exported JPEG, in place, keeping its EXIF and colour profile.
fn frame_file(p: &Path, frame: crate::frames::Frame, id: &str, stock: Option<&str>, quality: u8) -> Result<(), String> {
    use image::{ImageDecoder, ImageEncoder};
    let file = std::io::BufReader::new(std::fs::File::open(p).map_err(|e| e.to_string())?);
    let mut dec = image::codecs::jpeg::JpegDecoder::new(file).map_err(|e| e.to_string())?;
    let exif = dec.exif_metadata().ok().flatten();
    let icc = dec.icc_profile().ok().flatten();
    let img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?.to_rgb8();
    let out = crate::frames::frame_image(frame, id, stock, &img);
    let f = std::fs::File::create(p).map_err(|e| e.to_string())?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), quality.clamp(1, 100));
    if let Some(e) = exif {
        let _ = enc.set_exif_metadata(e);
    }
    if let Some(i) = icc {
        let _ = enc.set_icc_profile(i);
    }
    let (w, h) = out.dimensions();
    enc.write_image(out.as_raw(), w, h, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())
}

fn copy_work(items: &[(String, Option<PathBuf>, bool)]) -> Result<(), String> {
    let cache = cache_dir();
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    if let [(id, _, plain)] = items {
        if !plain {
            let f = cache.join(format!("{id}.jpg"));
            api::save_preview(id, 4096, &f).map_err(|e| e.to_string())?;
            return wl_copy("image/jpeg", &std::fs::read(&f).map_err(|e| e.to_string())?);
        }
    }
    let mut uris = String::new();
    for (id, path, plain) in items {
        let file = match path {
            Some(p) if *plain => PathBuf::from(p),
            _ => {
                let f = cache.join(format!("{id}.jpg"));
                api::save_preview(id, 4096, &f).map_err(|e| e.to_string())?;
                f
            }
        };
        uris += &format!("{}\r\n", url_of(&file));
    }
    wl_copy("text/uri-list", uris.as_bytes())
}

/// Puts data on the clipboard under a type GPUI's own clipboard can't offer. The helper stays
/// behind to serve it, so it outlives the app.
pub(crate) fn wl_copy(mime: &str, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let (tool, args, package) = if wayland { ("wl-copy", vec!["--type", mime], "wl-clipboard") } else { ("xclip", vec!["-selection", "clipboard", "-t", mime], "xclip") };
    let mut c = Command::new(tool).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| format!("“{package}” isn't installed"))?;
    c.stdin.take().ok_or(tool)?.write_all(data).map_err(|e| e.to_string())?;
    c.wait().map_err(|e| e.to_string())?;
    Ok(())
}

/// Is a program of this name installed?
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Sets the desktop's wallpaper: Lumen, GNOME and its relatives, or KDE Plasma.
fn wallpaper(file: &Path) -> Result<(), String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let run = |tool: &str, args: &[&str]| match Command::new(tool).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(s) if s.success() => Ok(()),
        _ => Err(format!("{tool} didn't take it")),
    };
    if desktop.contains("lumen") {
        set_setting("wallpaper", &file.to_string_lossy())
    } else if desktop.contains("kde") {
        run("plasma-apply-wallpaperimage", &[&file.to_string_lossy()])
    } else if ["gnome", "unity", "budgie", "pantheon"].iter().any(|d| desktop.contains(d)) {
        let uri = url_of(file);
        run("gsettings", &["set", "org.gnome.desktop.background", "picture-uri", &uri])?;
        run("gsettings", &["set", "org.gnome.desktop.background", "picture-uri-dark", &uri])
    } else {
        Err("this desktop isn't supported".into())
    }
}

/// `file://` address, with everything unusual escaped.
fn url_of(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for b in p.as_os_str().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => s.push(*b as char),
            _ => s += &format!("%{b:02X}"),
        }
    }
    s
}

/// Writes `key = value` into Lumen's settings file (the compositor rereads it on change).
fn set_setting(key: &str, value: &str) -> Result<(), String> {
    let p = dirs::config_dir().ok_or("no config folder")?.join("lumen/settings.conf");
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| {
            if l.split_once('=').is_some_and(|(k, _)| k.trim() == key) && !l.trim_start().starts_with('#') {
                found = true;
                format!("{key} = {value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{key} = {value}"));
    }
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("conf.tmp");
    std::fs::write(&tmp, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn import_work(files: Vec<PathBuf>, label: &str) -> Result<(usize, usize), String> {
    // P3K's importer takes Sony RAWs; other RAWs are copied like any picture.
    let (raws, rest): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| ext(p) == "arw");
    let (_, roots) = api::roots().map_err(|e| e.to_string())?;
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let (mut new, mut known) = (0, 0);
    if !raws.is_empty() {
        let (n, k) = api::import_raws(&raws, label).map_err(|e| e.to_string())?;
        new += n;
        known += k;
    }
    if !rest.is_empty() {
        let home_pics = dirs::picture_dir().or_else(|| dirs::home_dir().map(|h| h.join("Pictures")));
        let root = roots
            .iter()
            .map(PathBuf::from)
            .find(|r| Some(r) == home_pics.as_ref())
            .or_else(|| roots.first().map(PathBuf::from))
            .ok_or("no Pictures folder in the library")?;
        let dest = root.join("Imports").join(&day);
        // Where each picture now lives in the library, for the import batch.
        let mut landed = Vec::new();
        for f in rest {
            if roots.iter().any(|r| f.starts_with(r)) {
                // Already inside the library's folders: the scan picks it up.
                landed.push(f);
                new += 1;
                continue;
            }
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if dest.join(&name).exists() && std::fs::metadata(dest.join(&name)).map(|m| m.len()).ok() == std::fs::metadata(&f).map(|m| m.len()).ok() {
                known += 1;
                continue;
            }
            let to = unique(&dest, &name);
            std::fs::copy(&f, &to).map_err(|e| e.to_string())?;
            landed.push(to);
            new += 1;
        }
        api::scan().map_err(|e| e.to_string())?;
        if !landed.is_empty() {
            // Listed under Recently Imported like a camera import; the pictures are in
            // either way, so a server without this only costs the listing.
            if let Err(e) = api::record_local_import(&landed, label) {
                eprintln!("photos: recording the import batch failed: {e}");
            }
        }
    }
    Ok((new, known))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a scratch server only: P3K_URL=http://127.0.0.1:8799 DROP_DIR=… cargo test -- --ignored
    #[test]
    #[ignore]
    fn drop_import_scratch() {
        let dir = PathBuf::from(std::env::var("DROP_DIR").expect("DROP_DIR"));
        assert!(api::base().contains(":8799"), "scratch server only");
        let mut files = Vec::new();
        collect(&dir, &mut files, 0);
        let (new, known) = import_work(files.clone(), "Dropped").unwrap();
        assert_eq!((new, known), (files.len(), 0));
        // The same files again: already there.
        let (new, known) = import_work(files.clone(), "Dropped").unwrap();
        assert_eq!((new, known), (0, files.len()));
    }

    #[test]
    fn unique_names() {
        let d = std::env::temp_dir().join(format!("photos-unique-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(unique(&d, "a.jpg"), d.join("a.jpg"));
        std::fs::write(d.join("a.jpg"), b"x").unwrap();
        assert_eq!(unique(&d, "a.jpg"), d.join("a 2.jpg"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
