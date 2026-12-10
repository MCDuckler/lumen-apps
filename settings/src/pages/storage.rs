//! Storage: how full the disks are, and a WinDirStat-style analyzer: a treemap of every file
//! (area = size, colour = kind), the folder tree beside it in step, file types, the largest
//! files, and build folders that can go. Items go to the Trash (never deleted outright).

use super::*;
use crate::scan::{self, Cat, Kind, Node, Progress, Scan, Tile};
use crate::widgets::*;
use gpui::{canvas, div, prelude::*, px, rgb, rgba, AnyElement, Bounds, Context, MouseButton, Pixels, Window};
use lumen_ui::{controls::symbol, theme::pal};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{atomic::Ordering::Relaxed, Arc};
use std::time::Instant;

const MAP_H: f32 = 380.;
const MAX_TILES: usize = 9000;
const MAX_ROWS: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Folders,
    Types,
    Largest,
    Cleanup,
}

#[derive(Default)]
pub struct Analyzer {
    pub root: Option<PathBuf>,
    pub scan: Option<Scan>,
    pub prog: Option<Arc<Progress>>,
    pub started: Option<Instant>,
    /// The folder the treemap and tree show (relative to the root).
    pub view: PathBuf,
    pub sel: Option<PathBuf>,
    pub hover: Option<PathBuf>,
    pub open: HashSet<PathBuf>,
    /// An item waiting for a second click on "Move to Trash".
    pub confirm: Option<PathBuf>,
    pub tab: Tab,
    tiles: Rc<RefCell<Vec<Tile>>>,
    key: Option<(PathBuf, u32, u32, u64)>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub error: Option<String>,
}

impl Analyzer {
    pub fn running(&self) -> bool {
        self.prog.is_some()
    }
    fn abs(&self, rel: &Path) -> PathBuf {
        self.root.clone().unwrap_or_default().join(rel)
    }
    /// Selects `rel`, opening the tree down to it and zooming out if it is outside the view.
    fn select(&mut self, rel: PathBuf) {
        if !rel.starts_with(&self.view) {
            self.view = PathBuf::new();
        }
        let mut p = rel.parent();
        while let Some(d) = p {
            if d.as_os_str().is_empty() {
                break;
            }
            self.open.insert(d.to_path_buf());
            p = d.parent();
        }
        self.confirm = None;
        self.sel = Some(rel);
    }
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| "/".into())
}

impl Settings {
    /// Starts a scan of `root` (stops one that runs).
    pub fn analyze(&mut self, root: PathBuf, cx: &mut Context<Settings>) {
        if let Some(p) = &self.disk.prog {
            p.cancel.store(true, Relaxed);
        }
        let prog = Arc::new(Progress::default());
        self.disk = Analyzer { root: Some(root.clone()), prog: Some(prog.clone()), started: Some(Instant::now()), tab: self.disk.tab, ..Default::default() };
        let (tx, rx) = futures::channel::oneshot::channel();
        let p2 = prog.clone();
        std::thread::Builder::new()
            .name("disk-scan".into())
            .spawn(move || {
                let s = scan::scan(&root, &p2);
                let _ = tx.send(s);
            })
            .ok();
        // Progress while it runs, then the result.
        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            loop {
                let timer = cx.background_executor().timer(std::time::Duration::from_millis(120));
                futures::pin_mut!(timer);
                match futures::future::select(rx, timer).await {
                    futures::future::Either::Left((r, _)) => {
                        let _ = this.update(cx, |t, cx| {
                            if t.disk.prog.as_ref().is_some_and(|p| Arc::ptr_eq(p, &prog)) {
                                t.disk.prog = None;
                                match r {
                                    Ok(s) => {
                                        let mut s = s;
                                        // A folder with one child opens straight away.
                                        let mut n = &s.tree;
                                        let mut rel = PathBuf::new();
                                        while n.children.first().is_some_and(|c| c.kind == Kind::Dir && c.size as f64 > n.size as f64 * 0.5) && rel.components().count() < 2 {
                                            let c = &n.children[0];
                                            rel.push(&*c.name);
                                            t.disk.open.insert(rel.clone());
                                            n = c;
                                        }
                                        s.version += 1;
                                        t.disk.scan = Some(s);
                                        // Tests: LUMEN_STORAGE_TAB=types|largest|cleanup, LUMEN_STORAGE_SELECT=<path from the root>.
                                        match std::env::var("LUMEN_STORAGE_TAB").as_deref() {
                                            Ok("types") => t.disk.tab = Tab::Types,
                                            Ok("largest") => t.disk.tab = Tab::Largest,
                                            Ok("cleanup") => t.disk.tab = Tab::Cleanup,
                                            _ => {}
                                        }
                                        if let Ok(p) = std::env::var("LUMEN_STORAGE_SELECT") {
                                            t.disk.select(PathBuf::from(p));
                                        }
                                    }
                                    Err(_) => t.disk.error = Some("The scan stopped".into()),
                                }
                                cx.notify();
                            }
                        });
                        break;
                    }
                    futures::future::Either::Right((_, r)) => {
                        rx = r;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub fn stop_scan(&mut self) {
        if let Some(p) = &self.disk.prog {
            p.cancel.store(true, Relaxed);
        }
    }

    /// Moves `rel` to the Trash; on success it leaves the tree.
    fn trash(&mut self, rel: PathBuf, cx: &mut Context<Settings>) {
        let path = self.disk.abs(&rel);
        self.disk.confirm = None;
        let key = format!("trash:{}", rel.display());
        self.busy.insert(key.clone(), Instant::now());
        cx.spawn(async move |this, cx| {
            let p2 = path.clone();
            let r = cx
                .background_executor()
                .spawn(async move {
                    if crate::dry() {
                        eprintln!("[dry] trash {}", p2.display());
                        return Ok(());
                    }
                    lumen_status::cmd::run("gio", &["trash", "--", &p2.display().to_string()]).map(|_| ())
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.busy.remove(&key);
                match r {
                    Ok(()) => {
                        if let Some(s) = t.disk.scan.as_mut() {
                            s.tree.remove(&rel);
                            s.version += 1;
                            s.junk.retain(|j| !j.rel.starts_with(&rel));
                            s.biggest.retain(|b| !b.0.starts_with(&rel));
                        }
                        if t.disk.sel.as_ref().is_some_and(|s| s.starts_with(&rel)) {
                            t.disk.sel = rel.parent().map(Path::to_path_buf).filter(|p| !p.as_os_str().is_empty());
                        }
                        if t.disk.view.starts_with(&rel) {
                            t.disk.view = rel.parent().map(Path::to_path_buf).unwrap_or_default();
                        }
                        t.cache.trash = None;
                        t.cache.disks = None;
                    }
                    Err(e) => {
                        t.errors.insert(key, (e, Instant::now()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn mix(c: u32, to: u32, t: f32) -> u32 {
    let ch = |s: u32| -> u32 {
        let (a, b) = (((c >> s) & 0xff) as f32, ((to >> s) & 0xff) as f32);
        ((a + (b - a) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// The treemap: one canvas, every tile a cushion-shaded quad.
fn treemap(s: &mut Settings, cx: &mut Context<Settings>) -> AnyElement {
    let a = &mut s.disk;
    let Some(scan) = a.scan.as_ref() else { return none() };
    let Some(view_node) = scan.tree.find(&a.view) else {
        a.view = PathBuf::new();
        return none();
    };
    let (w, h) = a.bounds.get().map(|b| (f32::from(b.size.width), f32::from(b.size.height))).unwrap_or((960., MAP_H));
    let key = (a.view.clone(), w as u32, h as u32, scan.version);
    if a.key.as_ref() != Some(&key) {
        *a.tiles.borrow_mut() = scan::treemap(view_node, &a.view, w, h, MAX_TILES);
        a.key = Some(key);
    }
    let tiles = a.tiles.clone();
    let cell = a.bounds.clone();
    let (sel, hover) = (a.sel.clone(), a.hover.clone());
    let used = (w as u32, h as u32);
    let dark = pal().dark;
    let me = cx.entity().downgrade();
    let paint = canvas(
        move |b, _, cx| {
            cell.set(Some(b));
            if (f32::from(b.size.width) as u32, f32::from(b.size.height) as u32) != used {
                // Laid out for another size: again, at this one, next frame.
                cx.defer(move |cx| {
                    let _ = me.update(cx, |_, cx| cx.notify());
                });
            }
        },
        move |b, _, window, _| {
            let o = b.origin;
            let tiles = tiles.borrow();
            let at = |t: &Tile, inset: f32| Bounds::new(gpui::point(o.x + px(t.x + inset), o.y + px(t.y + inset)), gpui::size(px((t.w - 2. * inset).max(0.5)), px((t.h - 2. * inset).max(0.5))));
            window.paint_quad(gpui::fill(b, rgb(if dark { 0x161618 } else { 0x2c2c2e })));
            for t in tiles.iter() {
                // A folder shows only as the gaps between its tiles, or whole if nothing is in it.
                if !t.leaf && !t.fill {
                    continue;
                }
                let base = t.cat.color();
                let inset = if t.w > 4. && t.h > 4. { 0.5 } else { 0. };
                let light = mix(base, 0xffffff, 0.35);
                let deep = mix(base, 0x000000, 0.45);
                let bg = gpui::linear_gradient(135., gpui::linear_color_stop(rgb(light), 0.), gpui::linear_color_stop(rgb(deep), 1.));
                window.paint_quad(gpui::fill(at(t, inset), bg).corner_radii(px(if t.w > 10. && t.h > 10. { 2. } else { 0. })));
            }
            for (want, ring) in [(hover.as_ref(), 0xffffffa0u32), (sel.as_ref(), 0xffffffff)] {
                if let Some(p) = want {
                    if let Some(t) = tiles.iter().find(|t| &t.rel == p) {
                        window.paint_quad(gpui::outline(at(t, 0.), rgba(0x000000c0), gpui::BorderStyle::Solid));
                        window.paint_quad(gpui::outline(at(t, 1.), rgba(ring), gpui::BorderStyle::Solid).border_widths(px(if ring == 0xffffffff { 2. } else { 1. })));
                    }
                }
            }
        },
    )
    .size_full();
    let (t1, t2) = (s.disk.tiles.clone(), s.disk.tiles.clone());
    let (b1, b2) = (s.disk.bounds.clone(), s.disk.bounds.clone());
    let hit = |tiles: &Rc<RefCell<Vec<Tile>>>, b: &Rc<Cell<Option<Bounds<Pixels>>>>, pos: gpui::Point<Pixels>| -> Option<Tile> {
        let b = b.get()?;
        let (x, y) = (f32::from(pos.x - b.origin.x), f32::from(pos.y - b.origin.y));
        tiles.borrow().iter().rev().find(|t| t.contains(x, y) && t.leaf).cloned()
    };
    div()
        .id("treemap")
        .w_full()
        .h(px(MAP_H))
        .rounded(px(8.))
        .overflow_hidden()
        .cursor_pointer()
        .child(paint)
        .on_mouse_move(cx.listener(move |t, ev: &gpui::MouseMoveEvent, _, cx| {
            let h = hit(&t1, &b1, ev.position).map(|t| t.rel);
            if h != t.disk.hover {
                t.disk.hover = h;
                cx.notify();
            }
        }))
        .on_hover(cx.listener(|t, on: &bool, _, cx| {
            if !on {
                t.disk.hover = None;
                cx.notify();
            }
        }))
        .on_mouse_down(MouseButton::Left, cx.listener(move |t, ev: &gpui::MouseDownEvent, _, cx| {
            let Some(tile) = hit(&t2, &b2, ev.position) else { return };
            if ev.click_count >= 2 {
                // Into the folder of what was double-clicked.
                let dir = if tile.kind == Kind::Dir { tile.rel.clone() } else { tile.rel.parent().map(Path::to_path_buf).unwrap_or_default() };
                t.disk.view = dir;
            }
            t.disk.select(tile.rel);
            cx.notify();
        }))
        .into_any_element()
}

fn crumbs(s: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let a = &s.disk;
    let root_name = a.root.as_ref().map(|r| if *r == home() { "Home".to_string() } else { r.display().to_string() }).unwrap_or_default();
    let mut d = div().flex().items_center().gap(px(4.)).text_size(px(12.));
    let mut acc = PathBuf::new();
    let mut parts: Vec<(String, PathBuf)> = vec![(root_name, PathBuf::new())];
    for c in a.view.components() {
        acc.push(c);
        parts.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone()));
    }
    let n = parts.len();
    for (i, (name, rel)) in parts.into_iter().enumerate() {
        if i > 0 {
            d = d.child(div().text_color(rgb(pal().text_dim)).child("›"));
        }
        let last = i + 1 == n;
        d = d.child(
            div()
                .id(gpui::SharedString::from(format!("crumb-{}", rel.display())))
                .px(px(5.))
                .py(px(2.))
                .rounded(px(5.))
                .when(!last, |d| d.cursor_pointer().hover(|s| s.bg(rgba(pal().hover))).text_color(rgb(pal().accent)))
                .when(last, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .child(name)
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.disk.view = rel.clone();
                    cx.notify();
                })),
        );
    }
    d.into_any_element()
}

/// The line under the treemap: what the pointer is over, else the selection, with actions.
fn details(s: &mut Settings, cx: &mut Context<Settings>) -> AnyElement {
    let a = &s.disk;
    let Some(scan) = a.scan.as_ref() else { return none() };
    let shown = a.hover.clone().or_else(|| a.sel.clone());
    let Some(rel) = shown else {
        return note("Click a tile to select it, double-click to open its folder. The colours are kinds of files (see File Types).").into_any_element();
    };
    let Some(node) = scan.tree.find(&rel) else { return none() };
    let view_size = scan.tree.find(&a.view).map(|n| n.size).unwrap_or(1).max(1);
    let path = a.abs(&rel);
    let what = match node.kind {
        Kind::Dir => format!("{} · {} files", crate::sys::bytes(node.size), count(node.files)),
        Kind::Rest => format!("{} together", crate::sys::bytes(node.size)),
        Kind::File => format!("{} · {}", crate::sys::bytes(node.size), node.cat.name()),
    };
    let pct = node.size as f64 / view_size as f64 * 100.0;
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .py(px(8.))
        .child(div().flex_none().size(px(12.)).rounded(px(3.)).bg(rgb(node.cat.color())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().text_size(px(13.)).child(if node.kind == Kind::Rest { format!("{}/{}", path.parent().map(|p| p.display().to_string()).unwrap_or_default(), node.name) } else { path.display().to_string() }))
                .child(div().text_size(px(11.)).text_color(rgb(pal().text_dim)).child(format!("{what} · {pct:.1} % of this view"))),
        );
    // Actions only for the selection (not while just hovering something else).
    if a.sel.as_ref() == Some(&rel) && node.kind != Kind::Rest {
        let r = rel.clone();
        let is_dir = node.kind == Kind::Dir;
        let p1 = path.clone();
        row = row.child(button("st-show", "Show in Files", cx, move |_, _, _| show_in_files(&p1)));
        if is_dir && a.view != rel {
            let r2 = r.clone();
            row = row.child(button("st-zoom", "Zoom In", cx, move |t, _, _| t.disk.view = r2.clone()));
        }
        let key = format!("trash:{}", rel.display());
        let confirming = a.confirm.as_ref() == Some(&rel);
        let r3 = r.clone();
        row = row.child(state_or(
            s,
            &key,
            if confirming {
                lumen_ui::controls::button_prominent("st-trash", None, format!("Move {} to Trash?", crate::sys::bytes(node.size)))
                    .on_click(cx.listener(move |t, _, _, cx| t.trash(r3.clone(), cx)))
                    .into_any_element()
            } else {
                button("st-trash", "Move to Trash", cx, move |t, _, _| t.disk.confirm = Some(r3.clone())).into_any_element()
            },
        ));
    }
    row.into_any_element()
}

fn show_in_files(p: &Path) {
    let me = std::env::current_exe().ok();
    let sib = me.as_ref().and_then(|e| e.parent()).map(|d| d.join("lumen-files")).filter(|p| p.exists());
    let files = sib.map(|p| p.display().to_string()).unwrap_or_else(|| "lumen-files".into());
    let ps = p.display().to_string();
    if std::process::Command::new(&files).args(["--select", &ps]).spawn().is_err() {
        crate::sys::open(&p.parent().unwrap_or(p).display().to_string());
    }
}

fn size_bar(frac: f32, color: u32) -> AnyElement {
    let track = if pal().dark { 0xffffff14 } else { 0x00000012 };
    div().w(px(90.)).h(px(6.)).rounded_full().bg(rgba(track)).child(div().h_full().rounded_full().w(gpui::relative(frac.clamp(0.0, 1.0))).bg(rgb(color))).into_any_element()
}

/// The folder tree under the view, open folders expanded, biggest first.
fn folders(s: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let a = &s.disk;
    let Some(scan) = a.scan.as_ref() else { return none() };
    let Some(top) = scan.tree.find(&a.view) else { return none() };
    let mut out: Vec<AnyElement> = Vec::new();
    fn walk(n: &Node, rel: &Path, depth: usize, a: &Analyzer, out: &mut Vec<AnyElement>, cx: &mut Context<Settings>) {
        let parent = n.size.max(1);
        let shown = n.children.iter().take(150);
        for c in shown {
            if out.len() >= MAX_ROWS {
                return;
            }
            let crel = rel.join(&*c.name);
            let open = c.kind == Kind::Dir && a.open.contains(&crel);
            let sel = a.sel.as_ref() == Some(&crel);
            let frac = c.size as f32 / parent as f32;
            let (r1, r2) = (crel.clone(), crel.clone());
            let has_kids = c.kind == Kind::Dir && !c.children.is_empty();
            let icon = match c.kind {
                Kind::Dir => symbol("folder", 14., pal().accent),
                Kind::Rest => symbol("view-more-horizontal", 14., pal().text_dim),
                Kind::File => div().size(px(10.)).rounded(px(2.)).bg(rgb(c.cat.color())).into_any_element(),
            };
            out.push(
                div()
                    .id(gpui::SharedString::from(format!("row-{}", crel.display())))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .pr(px(10.))
                    .pl(px(6. + depth as f32 * 16.))
                    .text_size(px(12.))
                    .rounded(px(5.))
                    .when(sel, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                    .when(!sel, |d| d.hover(|s| s.bg(rgba(pal().hover))))
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("tw-{}", crel.display())))
                            .w(px(14.))
                            .flex_none()
                            .text_color(rgb(if sel { 0xffffff } else { pal().text_dim }))
                            .child(if has_kids { if open { "▾" } else { "▸" } } else { "" })
                            .on_click(cx.listener(move |t, _, _, cx| {
                                cx.stop_propagation();
                                if !t.disk.open.remove(&r1) {
                                    t.disk.open.insert(r1.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_none().w(px(16.)).flex().justify_center().child(icon))
                    .child(div().flex_1().min_w_0().truncate().child(c.name.to_string()))
                    .child(size_bar(frac, if sel { 0xffffff } else { c.cat.color() }))
                    .child(div().w(px(46.)).text_right().text_color(rgb(if sel { 0xffffff } else { pal().text_dim })).child(format!("{:.1}%", frac * 100.)))
                    .child(div().w(px(76.)).text_right().child(crate::sys::bytes(c.size)))
                    .child(div().w(px(78.)).text_right().text_color(rgb(if sel { 0xffffff } else { pal().text_dim })).child(if c.kind == Kind::Dir { format!("{} files", count(c.files)) } else { String::new() }))
                    .on_click(cx.listener(move |t, ev: &gpui::ClickEvent, _, cx| {
                        let is_dir = t.disk.scan.as_ref().and_then(|s| s.tree.find(&r2)).is_some_and(|n| n.kind == Kind::Dir);
                        if ev.click_count() >= 2 && is_dir {
                            t.disk.view = r2.clone();
                        } else if is_dir && t.disk.sel.as_ref() == Some(&r2) {
                            if !t.disk.open.remove(&r2) {
                                t.disk.open.insert(r2.clone());
                            }
                        }
                        t.disk.confirm = None;
                        t.disk.sel = Some(r2.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                walk(c, &crel, depth + 1, a, out, cx);
            }
        }
        if n.children.len() > 150 && depth < 30 {
            out.push(div().pl(px(28. + depth as f32 * 16.)).h(px(22.)).text_size(px(11.)).text_color(rgb(pal().text_dim)).child(format!("… {} more", n.children.len() - 150)).into_any_element());
        }
    }
    walk(top, &a.view, 0, a, &mut out, cx);
    if out.len() >= MAX_ROWS {
        out.push(note("Close some folders to see more.").into_any_element());
    }
    group().p(px(4.)).children(out).into_any_element()
}

fn types(s: &Settings) -> AnyElement {
    let Some(scan) = s.disk.scan.as_ref() else { return none() };
    let total = scan.tree.size.max(1);
    let mut v = Vec::new();
    for (c, b) in &scan.cats {
        v.push(
            row_icon(div().size(px(14.)).rounded(px(3.)).bg(rgb(c.color())).into_any_element(), c.name(), format!("{:.1} %", *b as f64 / total as f64 * 100.), div().flex().items_center().gap(px(10.)).child(size_bar(*b as f32 / total as f32, c.color())).child(div().w(px(80.)).text_right().child(crate::sys::bytes(*b))))
                .into_any_element(),
        );
    }
    let mut e = Vec::new();
    for (ext, b, n) in scan.exts.iter().take(30) {
        let cat = Cat::of(&format!("x.{ext}"));
        e.push(
            row_icon(
                div().size(px(10.)).rounded(px(2.)).bg(rgb(cat.color())).into_any_element(),
                if ext.is_empty() { "(no extension)".to_string() } else { format!(".{ext}") },
                format!("{} files", count(*n)),
                div().flex().items_center().gap(px(10.)).child(size_bar(*b as f32 / total as f32, cat.color())).child(div().w(px(80.)).text_right().child(crate::sys::bytes(*b))),
            )
            .min_h(px(36.))
            .into_any_element(),
        );
    }
    div().flex().flex_col().child(rows(v)).child(section("Extensions")).child(rows(e)).into_any_element()
}

fn largest(s: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let Some(scan) = s.disk.scan.as_ref() else { return none() };
    let mut v = Vec::new();
    for (rel, size) in scan.biggest.iter().take(60) {
        let r = rel.clone();
        let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = rel.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let sel = s.disk.sel.as_ref() == Some(rel);
        v.push(
            clickable(
                gpui::SharedString::from(format!("big-{}", rel.display())),
                row_icon(div().size(px(10.)).rounded(px(2.)).bg(rgb(Cat::of(&name).color())).into_any_element(), name, dir, div().child(crate::sys::bytes(*size))).min_h(px(38.)),
            )
            .when(sel, |d| d.bg(rgba(pal().accent_drop)))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.disk.select(r.clone());
                cx.notify();
            }))
            .into_any_element(),
        );
    }
    if v.is_empty() {
        v.push(row("No files", none()).into_any_element());
    }
    div().flex().flex_col().child(rows(v)).child(note("Select one to see it in the treemap and act on it.")).into_any_element()
}

fn cleanup(s: &mut Settings, cx: &mut Context<Settings>) -> AnyElement {
    let Some(scan) = s.disk.scan.as_ref() else { return none() };
    let root = scan.root.clone();
    let junk = scan.junk.clone();
    let cache = if root == home() { scan.tree.find(Path::new(".cache")).map(|n| n.size) } else { None };
    let trash = *s.cache.trash.get_or_insert_with(crate::sys::trash_size);
    let mut col = div().flex().flex_col();
    let total: u64 = junk.iter().map(|j| j.size).sum();
    let mut v = Vec::new();
    for j in junk.iter().take(40) {
        let r = j.rel.clone();
        let key = format!("trash:{}", j.rel.display());
        let confirming = s.disk.confirm.as_ref() == Some(&j.rel);
        let r2 = r.clone();
        let action = state_or(
            s,
            &key,
            div()
                .flex()
                .gap(px(6.))
                .child(button(format!("jk-sel-{}", r.display()), "Show", cx, {
                    let r = r.clone();
                    move |t, _, _| t.disk.select(r.clone())
                }))
                .child(if confirming {
                    lumen_ui::controls::button_prominent(gpui::SharedString::from(format!("jk-ok-{}", r.display())), None, "Move to Trash?").on_click(cx.listener(move |t, _, _, cx| t.trash(r2.clone(), cx))).into_any_element()
                } else {
                    let r3 = r.clone();
                    button(format!("jk-{}", r.display()), "Move to Trash", cx, move |t, _, _| t.disk.confirm = Some(r3.clone())).into_any_element()
                })
                .into_any_element(),
        );
        v.push(row_sub(format!("{} · {}", j.rel.display(), crate::sys::bytes(j.size)), j.what, action).into_any_element());
    }
    if v.is_empty() {
        v.push(row_sub("No build folders found", "Cargo target, node_modules, Gradle and Flutter builds show up here", none()).into_any_element());
    }
    col = col.child(section(format!("Build Folders · {} can be made again", crate::sys::bytes(total)))).child(rows(v));
    let mut more = vec![row_sub("Trash", crate::sys::bytes(trash), state_or(s, "trash", button("empty-trash", "Empty Trash…", cx, |t, _, cx| {
        t.run("trash", || if crate::dry() { Ok(()) } else { lumen_status::cmd::run("gio", &["trash", "--empty"]).map(|_| ()) }, cx);
        t.cache.trash = None;
    }).into_any_element()))
    .into_any_element()];
    if let Some(c) = cache {
        more.push(row_sub("App caches (~/.cache)", format!("{} · apps make them again as needed", crate::sys::bytes(c)), button("cache-show", "Show", cx, |t, _, _| t.disk.select(PathBuf::from(".cache")))).into_any_element());
    }
    col = col.child(section("Also")).child(rows(more));
    col.into_any_element()
}

pub fn storage(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let disks = s.cache.disks.get_or_insert_with(crate::sys::disks).clone();
    let mut col = div().flex().flex_col().child(header(Page::Storage, "How full your disks are, and what fills them."));
    let mut dv = Vec::new();
    for d in &disks {
        let frac = d.used as f32 / d.size.max(1) as f32;
        let color = if frac > 0.9 { 0xff453a } else if frac > 0.75 { 0xff9f0a } else { 0x0a84ff };
        dv.push(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .child(row_sub(if d.mount == "/" { "System".to_string() } else { d.mount.clone() }, format!("{} · {} of {} used", d.label, crate::sys::bytes(d.used), crate::sys::bytes(d.size)), value(format!("{} free", crate::sys::bytes(d.size.saturating_sub(d.used))))).px(px(0.)).min_h(px(0.)))
                .child(meter(frac, color))
                .into_any_element(),
        );
    }
    col = col.child(rows(dv));
    // Where to look.
    let mut places: Vec<(String, PathBuf)> = vec![("Home".into(), home()), ("Whole Disk".into(), "/".into())];
    for d in &disks {
        if d.mount != "/" && !home().starts_with(&d.mount) {
            places.push((d.mount.clone(), PathBuf::from(&d.mount)));
        }
    }
    let cur = s.disk.root.clone();
    let sel = places.iter().position(|p| Some(&p.1) == cur.as_ref()).unwrap_or(usize::MAX);
    let labels: Vec<&str> = places.iter().map(|p| p.0.as_str()).collect();
    let pl = places.clone();
    let running = s.disk.running();
    let status: String = if let Some(p) = &s.disk.prog {
        format!(
            "Scanning… {} files · {} · {:.1} s",
            count(p.files.load(Relaxed)),
            crate::sys::bytes(p.bytes.load(Relaxed)),
            s.disk.started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.)
        )
    } else if let Some(sc) = &s.disk.scan {
        format!(
            "{} files · {} · {:.1} s{}{}",
            count(sc.tree.files),
            crate::sys::bytes(sc.tree.size),
            sc.took.as_secs_f32(),
            if sc.denied > 0 { format!(" · {} folders not readable", sc.denied) } else { String::new() },
            if sc.cancelled { " · stopped early" } else { "" }
        )
    } else {
        String::new()
    };
    col = col.child(section("Disk Analyzer")).child(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .pb(px(8.))
            .child(seg("st-place", &labels, sel, window, cx, move |t, i, cx| t.analyze(pl[i].1.clone(), cx)))
            .child(div().flex_1().text_size(px(11.)).text_color(rgb(pal().text_dim)).truncate().child(status))
            .child(if running {
                button("st-stop", "Stop", cx, |t, _, _| t.stop_scan()).into_any_element()
            } else {
                button("st-rescan", "Scan Again", cx, |t, _, cx| {
                    let r = t.disk.root.clone().unwrap_or_else(home);
                    t.analyze(r, cx)
                })
                .into_any_element()
            }),
    );
    if s.disk.scan.is_none() {
        let msg = if running { "Looking at every file… (the picture appears when done)" } else { "Pick a place to look at." };
        col = col.child(div().h(px(MAP_H)).rounded(px(8.)).bg(rgba(if pal().dark { 0xffffff08 } else { 0x00000008 })).flex().items_center().justify_center().text_size(px(13.)).text_color(rgb(pal().text_dim)).child(msg));
        return col.into_any_element();
    }
    col = col.child(div().flex().items_center().justify_between().pb(px(6.)).child(crumbs(s, cx)).child(if s.disk.view.as_os_str().is_empty() {
        none()
    } else {
        button("st-up", "Zoom Out", cx, |t, _, _| t.disk.view = t.disk.view.parent().map(Path::to_path_buf).unwrap_or_default()).into_any_element()
    }));
    col = col.child(treemap(s, cx)).child(details(s, cx));
    let tabs = [Tab::Folders, Tab::Types, Tab::Largest, Tab::Cleanup];
    let ti = tabs.iter().position(|t| *t == s.disk.tab).unwrap_or(0);
    col = col.child(div().flex().justify_center().py(px(8.)).child(seg("st-tab", &["Folders", "File Types", "Largest Files", "Clean Up"], ti, window, cx, move |t, i, _| t.disk.tab = tabs[i])));
    col = col.child(match s.disk.tab {
        Tab::Folders => folders(s, cx),
        Tab::Types => types(s),
        Tab::Largest => largest(s, cx),
        Tab::Cleanup => cleanup(s, cx),
    });
    col.into_any_element()
}

/// 2398181 → "2,398,181".
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
