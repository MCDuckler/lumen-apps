//! Looks in Edit mode: presets (whole recipes) and film looks (Hald CLUTs), each shown as this
//! photo with it applied, rendered here. Hovering one previews it on the photo; clicking
//! applies it. Film looks are filtered by chips (favourites, the user's collections, colour /
//! black & white, then brand) instead of one long list.

use crate::api;
use crate::editor::PANEL_W;
use crate::Photos;
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, MouseButton, MouseDownEvent, ObjectFit, RenderImage, Window};
use lumen_ui::controls::{symbol, tip};
use lumen_ui::theme::pal;
use p3k_render::{lut::Lut, Image, Recipe};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Thumbnails are rendered from the photo at this long edge.
const THUMB_LE: usize = 192;
const COLS: usize = 2;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Filter {
    Favourites,
    Set(i64),
    /// "Color", "Black-and-White" or "." (the basic ones), optionally one brand in it.
    Folder(String, Option<String>),
}

/// What hovering a tile previews.
#[derive(Clone, PartialEq, Debug)]
pub enum Hover {
    Lut(String),
    Preset(i64),
    /// a film stock (film simulation)
    Film(String),
}

/// The looks catalogue (loaded once per app run) and this photo's thumbnails.
#[derive(Default)]
pub struct Looks {
    pub names: Option<Vec<String>>,
    pub sets: Vec<api::LookSet>,
    pub presets: Option<Vec<api::Preset>>,
    pub filter: Option<Filter>,
    loading: bool,
    /// Thumbnails for (photo, look-free recipe): lut name → image; preset id → image.
    key: String,
    pub lut_thumbs: HashMap<String, Arc<RenderImage>>,
    pub preset_thumbs: HashMap<i64, Arc<RenderImage>>,
    pub film_thumbs: HashMap<String, Arc<RenderImage>>,
    /// The linear base, small, for film thumbnails, and their own stage cache.
    film_small: Option<(String, Arc<p3k_render::film::LinearImage>, f64)>,
    film_pipe: Arc<std::sync::Mutex<p3k_render::film::FilmPipeline>>,
    queued: HashSet<String>,
    /// Hald CLUTs fetched for thumbnails / hover, most recent last (a few kept).
    luts: Vec<(String, Arc<Lut>)>,
    small: Option<(String, Arc<Image>)>,
    running: bool,
    /// The preset a context menu was opened on.
    pub menu_preset: Option<i64>,
}

/// A film-pipeline input id for one photo's frame at one size (`kind`).
pub fn photo_input_id(photo: &str, kind: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    photo.hash(&mut h);
    kind.hash(&mut h);
    h.finish()
}

pub fn label(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.trim_end_matches(".png").trim_end_matches(".PNG").to_string()
}

fn folder(name: &str) -> (&str, Option<&str>) {
    let mut parts = name.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(top), Some(brand), Some(_)) => (top, Some(brand)),
        (Some(top), Some(_), None) => (top, None),
        _ => (".", None),
    }
}

fn top_title(top: &str) -> &str {
    match top {
        "Color" => "Colour",
        "Black-and-White" => "B&W",
        "." => "Basic",
        t => t,
    }
}

impl Looks {
    fn lut(&self, name: &str) -> Option<Arc<Lut>> {
        self.luts.iter().find(|(n, _)| n == name).map(|(_, l)| l.clone())
    }

    fn keep_lut(&mut self, name: String, l: Arc<Lut>) {
        self.luts.retain(|(n, _)| *n != name);
        self.luts.push((name, l));
        if self.luts.len() > 8 {
            self.luts.remove(0);
        }
    }

    /// The film looks the current filter shows.
    pub fn shown(&self) -> Vec<String> {
        let Some(names) = &self.names else { return Vec::new() };
        match &self.filter {
            Some(Filter::Favourites) => self.sets.iter().filter(|s| s.favourites).flat_map(|s| s.members.clone()).collect(),
            Some(Filter::Set(id)) => self.sets.iter().filter(|s| s.id == *id).flat_map(|s| s.members.clone()).collect(),
            Some(Filter::Folder(top, brand)) => names
                .iter()
                .filter(|n| {
                    let (t, b) = folder(n);
                    t == top && (brand.is_none() || b == brand.as_deref())
                })
                .cloned()
                .collect(),
            None => Vec::new(),
        }
    }

    pub fn favourite(&self, name: &str) -> bool {
        self.sets.iter().any(|s| s.favourites && s.members.iter().any(|m| m == name))
    }
}

impl Photos {
    /// Loads the catalogue the first time Looks opens.
    pub fn looks_open(&mut self, cx: &mut Context<Self>) {
        if self.looks.names.is_some() || self.looks.loading {
            return;
        }
        self.looks.loading = true;
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async move { (api::luts(), api::look_sets(), api::presets()) }).await;
            let _ = this.update(cx, |t, cx| {
                t.looks.loading = false;
                let (names, sets, presets) = got;
                match names {
                    Ok(n) => t.looks.names = Some(n),
                    Err(e) => {
                        t.toast(format!("Couldn't load the looks: {e}"), false, cx);
                        t.looks.names = Some(Vec::new());
                    }
                }
                t.looks.sets = sets.unwrap_or_default();
                t.looks.presets = Some(presets.unwrap_or_default());
                if t.looks.filter.is_none() {
                    let favs = t.looks.sets.iter().any(|s| s.favourites && !s.members.is_empty());
                    t.looks.filter = Some(if favs { Filter::Favourites } else { Filter::Folder("Color".into(), Some("Fuji".into())) });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The recipe looks are previewed on: the current one without its look.
    fn look_base(&self) -> Option<(String, Recipe)> {
        let e = self.editor.as_ref()?;
        let r = Recipe { lut: None, film: None, ..e.recipe.clone() };
        Some((format!("{}:{}", e.id, serde_json::to_string(&r).unwrap_or_default()), r))
    }

    /// Queues thumbnails for what Looks shows now (renders them one after another).
    fn look_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some((key, _)) = self.look_base() else { return };
        if key != self.looks.key {
            self.looks.key = key;
            for (_, i) in self.looks.lut_thumbs.drain().chain(self.looks.preset_thumbs.drain().map(|(k, v)| (k.to_string(), v))).chain(self.looks.film_thumbs.drain()) {
                cx.drop_image(i, None);
            }
            self.looks.queued.clear();
        }
        if self.looks.running {
            return;
        }
        self.run_look_thumbs(cx);
    }

    fn run_look_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some((key, base_recipe)) = self.look_base() else { return };
        // the photo, small
        let Some(e) = self.editor.as_ref() else { return };
        let Some(work) = e.work_image() else { return };
        let small = match &self.looks.small {
            Some((id, s)) if *id == e.id => s.clone(),
            _ => {
                let s = Arc::new(work.thumbnail(THUMB_LE));
                self.looks.small = Some((e.id.clone(), s.clone()));
                s
            }
        };
        // next job: film stocks first (once the linear base is here), presets, then film looks
        let film_base = e.film_base.clone();
        if let Some(fb) = film_base {
            let fsmall = match &self.looks.film_small {
                Some((id, s, ev)) if *id == e.id => Some((s.clone(), *ev)),
                _ => {
                    let s = Arc::new(fb.lin.thumbnail(THUMB_LE));
                    self.looks.film_small = Some((e.id.clone(), s.clone(), fb.auto_ev));
                    Some((s, fb.auto_ev))
                }
            };
            let next_film = p3k_render::film::STOCK_NAMES.iter().map(|(n, _)| n.to_string()).find(|n| !self.looks.film_thumbs.contains_key(n) && !self.looks.queued.contains(&format!("~{n}")));
            if let (Some(stock), Some((lin, auto_ev))) = (next_film, fsmall) {
                let tag = format!("~{stock}");
                self.looks.queued.insert(tag);
                self.looks.running = true;
                // the photo's film settings (if any) on this stock, its own paper
                let mut recipe = base_recipe.clone();
                let mut f = e.recipe.film.clone().unwrap_or_default();
                if f.stock != stock {
                    f.paper = None;
                }
                f.stock = stock.clone();
                recipe.film = Some(f);
                let pipe = self.looks.film_pipe.clone();
                // the pipeline caches stages by input id and size: same-size frames of two photos
                // must not share one
                let input = photo_input_id(&e.id, 2);
                cx.spawn(async move |this, cx| {
                    let got = cx
                        .background_executor()
                        .spawn(async move {
                            let mut p = pipe.lock().ok()?;
                            let out = p3k_render::film::render_recipe(&lin, input, &recipe, auto_ev, &mut p)?;
                            let frame = image::RgbaImage::from_raw(out.w as u32, out.h as u32, out.to_bgra8())?;
                            Some(Arc::new(RenderImage::new([image::Frame::new(frame)])))
                        })
                        .await;
                    let _ = this.update(cx, |t, cx| {
                        t.looks.running = false;
                        if t.looks.key != key {
                            return t.look_thumbs(cx);
                        }
                        if let Some(im) = got {
                            t.looks.film_thumbs.insert(stock, im);
                        }
                        t.run_look_thumbs(cx);
                        cx.notify();
                    });
                })
                .detach();
                return;
            }
        }
        let next_preset = self.looks.presets.iter().flatten().find(|p| !self.looks.preset_thumbs.contains_key(&p.id) && !self.looks.queued.contains(&format!("#{}", p.id))).cloned();
        let next_lut = self.looks.shown().into_iter().find(|n| !self.looks.lut_thumbs.contains_key(n) && !self.looks.queued.contains(n));
        let (tag, recipe, lut_name) = match (next_preset, next_lut) {
            (Some(p), _) => {
                // a preset keeps the photo's geometry
                let mut r = Recipe::from_json(&p.recipe);
                r.rotation = base_recipe.rotation;
                r.crop = base_recipe.crop;
                let ln = r.lut.as_ref().map(|l| l.name.clone());
                (format!("#{}", p.id), r, ln)
            }
            (None, Some(n)) => (n.clone(), Recipe { lut: Some(p3k_render::recipe::LutSpec { name: n.clone(), amount: 1.0 }), ..base_recipe }, Some(n)),
            (None, None) => {
                self.looks.running = false;
                return;
            }
        };
        self.looks.queued.insert(tag.clone());
        self.looks.running = true;
        let have = lut_name.as_deref().and_then(|n| self.looks.lut(n));
        cx.spawn(async move |this, cx| {
            let ln = lut_name.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let lut = match (have, ln) {
                        (Some(l), _) => Some(l),
                        (None, Some(n)) => api::lut_png(&n).ok().and_then(|b| Lut::from_png(&b).ok()).map(Arc::new),
                        (None, None) => None,
                    };
                    let out = p3k_render::render(&small, &recipe, lut.as_deref());
                    let bgra = out.to_bgra8();
                    let frame = image::RgbaImage::from_raw(out.w as u32, out.h as u32, bgra)?;
                    Some((Arc::new(RenderImage::new([image::Frame::new(frame)])), lut))
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.looks.running = false;
                if t.looks.key != key {
                    return t.look_thumbs(cx);
                }
                if let Some((im, lut)) = got {
                    if let (Some(n), Some(l)) = (lut_name, lut) {
                        t.looks.keep_lut(n, l);
                    }
                    match tag.strip_prefix('#').and_then(|s| s.parse::<i64>().ok()) {
                        Some(id) => {
                            t.looks.preset_thumbs.insert(id, im);
                        }
                        None => {
                            t.looks.lut_thumbs.insert(tag, im);
                        }
                    }
                }
                t.run_look_thumbs(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Hald CLUT for `name` if it is at hand (hover previews use it).
    pub fn cached_lut(&self, name: &str) -> Option<Arc<Lut>> {
        self.looks.lut(name)
    }

    pub fn set_hover(&mut self, h: Option<Hover>, cx: &mut Context<Self>) {
        let h = h.filter(|_| self.stock_cmp.is_none()); // the comparison covers the photo
        let Some(e) = self.editor.as_mut() else { return };
        if e.hover == h {
            return;
        }
        e.hover = h;
        self.preview_changed(cx);
    }

    /// Film mode on a stock (keeping the photo's film settings), or off.
    pub fn apply_film(&mut self, stock: Option<String>, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_mut() else { return };
        e.hover = None;
        self.edit_set(
            |r| match stock {
                Some(s) => {
                    let mut f = r.film.clone().unwrap_or_default();
                    if f.stock != s {
                        f.stock = s;
                        f.paper = None;
                    }
                    // a LUT stays in the recipe, paused (the film ignores it); Remove brings it back
                    r.film = Some(f);
                }
                None => r.film = None,
            },
            cx,
        );
    }

    /// The print paper (None: the stock's own).
    pub fn set_film_paper(&mut self, paper: Option<String>, cx: &mut Context<Self>) {
        self.edit_set(
            |r| {
                if let Some(f) = r.film.as_mut() {
                    f.paper = paper.filter(|p| Some(p) != p3k_render::film::default_paper(&f.stock).as_ref());
                }
            },
            cx,
        );
    }

    /// The film base arrived: film thumbnails can render now.
    pub fn film_base_arrived(&mut self, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|e| e.tab == crate::editor::Tab::Looks) {
            self.look_thumbs(cx);
        }
    }

    pub fn apply_look(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let amount = self.editor.as_ref().and_then(|e| e.recipe.lut.as_ref()).map(|l| l.amount).unwrap_or(1.0);
        if let (Some(n), Some(l)) = (&name, name.as_deref().and_then(|n| self.looks.lut(n))) {
            if let Some(e) = self.editor.as_mut() {
                e.add_lut(n.clone(), l);
            }
        }
        // picking a LUT look while a film is on: the LUT takes over (undo brings the film back)
        self.edit_set(
            move |r| {
                if name.is_some() {
                    r.film = None;
                }
                r.lut = name.map(|name| p3k_render::recipe::LutSpec { name, amount });
            },
            cx,
        );
        if let Some(e) = self.editor.as_mut() {
            e.hover = None;
        }
    }

    pub fn apply_preset(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(p) = self.looks.presets.iter().flatten().find(|p| p.id == id).cloned() else { return };
        let mut r = Recipe::from_json(&p.recipe);
        if let Some(e) = self.editor.as_ref() {
            r.rotation = e.recipe.rotation;
            r.crop = e.recipe.crop;
            r.export = e.recipe.export.clone();
        }
        if let (Some(spec), Some(e)) = (&r.lut, self.editor.as_mut()) {
            if let Some(l) = self.looks.lut(&spec.name) {
                e.add_lut(spec.name.clone(), l);
            }
        }
        let r2 = r.clone();
        self.edit_set(move |cur| *cur = r2, cx);
        if let Some(e) = self.editor.as_mut() {
            e.hover = None;
            e.link_preset(id, r);
        }
    }

    pub fn toggle_favourite_look(&mut self, name: String, cx: &mut Context<Self>) {
        let on = !self.looks.favourite(&name);
        match self.looks.sets.iter_mut().find(|s| s.favourites) {
            Some(s) => {
                if on {
                    s.members.push(name.clone());
                } else {
                    s.members.retain(|m| *m != name);
                }
            }
            None if on => self.looks.sets.push(api::LookSet { id: 0, name: "Favorites".into(), favourites: true, members: vec![name.clone()] }),
            None => {}
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::set_favourite_look(&name, on) }).await;
            if let Err(e) = res {
                let _ = this.update(cx, |t, cx| t.toast(format!("Couldn't change favourites: {e}"), false, cx));
            }
        })
        .detach();
    }

    fn preset_menu(&mut self, id: i64, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use lumen_ui::menu::Item as MenuItem;
        self.looks.menu_preset = Some(id);
        let items = vec![
            MenuItem::new("Apply", crate::PresetApply),
            MenuItem::new("Update from This Photo", crate::PresetUpdate),
            MenuItem::new("Apply to Linked Photos…", crate::PresetApplyLinked),
            MenuItem::Separator,
            MenuItem::new("Rename…", crate::PresetRename),
            MenuItem::new("Delete", crate::PresetDelete),
        ];
        lumen_ui::menu::open(window, at, items, cx);
    }

    pub fn on_preset_action(&mut self, which: u8, cx: &mut Context<Self>) {
        let Some(id) = self.looks.menu_preset else { return };
        match which {
            0 => self.apply_preset(id, cx),
            1 => self.update_preset_from_photo(id, cx),
            2 => self.preset_apply_linked(id, cx),
            3 => self.start_preset_name(Some(id), cx),
            _ => self.delete_preset(id, cx),
        }
    }

    pub fn update_preset_from_photo(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_ref() else { return };
        // a preset is a look: no geometry
        let r = Recipe { rotation: 0, crop: Default::default(), ..e.recipe.clone() };
        let v = r.to_json();
        if let Some(p) = self.looks.presets.iter_mut().flatten().find(|p| p.id == id) {
            p.recipe = v.clone();
        }
        self.looks.preset_thumbs.remove(&id);
        self.looks.queued.remove(&format!("#{id}"));
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::update_preset(id, None, Some(&v)) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(()) => {
                    t.toast("Preset updated", false, cx);
                    t.look_thumbs(cx);
                }
                Err(e) => t.toast(format!("Couldn't update the preset: {e}"), false, cx),
            });
        })
        .detach();
    }

    pub fn preset_apply_linked(&mut self, id: i64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let n = cx.background_executor().spawn(async move { api::preset_linked(id) }).await;
            let _ = this.update(cx, |t, cx| match n {
                Ok(0) => t.toast("No photos use this preset unchanged", false, cx),
                Ok(n) => {
                    t.org.sheet = Some(crate::organize::Sheet::PresetApplyLinked { preset: id, count: n });
                    cx.notify();
                }
                Err(e) => t.toast(format!("Couldn't count the linked photos: {e}"), false, cx),
            });
        })
        .detach();
    }

    pub fn delete_preset(&mut self, id: i64, cx: &mut Context<Self>) {
        let name = self.looks.presets.iter().flatten().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        if let Some(ps) = self.looks.presets.as_mut() {
            ps.retain(|p| p.id != id);
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::delete_preset(id) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(()) => t.toast(format!("Deleted the preset “{name}”"), false, cx),
                Err(e) => t.toast(format!("Couldn't delete the preset: {e}"), false, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// Name a new preset (`None`: from the current look) or rename one.
    pub fn start_preset_name(&mut self, preset: Option<i64>, cx: &mut Context<Self>) {
        use lumen_ui::input::{InputEvent, TextInput};
        let name = match preset {
            Some(id) => self.looks.presets.iter().flatten().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default(),
            None => String::new(),
        };
        let input = cx.new(|cx| TextInput::new(name, "Preset name", cx));
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => this.sheet_confirm(cx),
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => {}
        });
        self.org.focus_next = Some(gpui::Focusable::focus_handle(input.read(cx), cx));
        self.org.sheet = Some(crate::organize::Sheet::PresetName { preset, input, _sub: sub });
        cx.notify();
    }

    /// The preset name sheet's OK.
    pub fn finish_preset_name(&mut self, preset: Option<i64>, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            return;
        }
        match preset {
            Some(id) => {
                if let Some(p) = self.looks.presets.iter_mut().flatten().find(|p| p.id == id) {
                    p.name = name.clone();
                }
                cx.spawn(async move |this, cx| {
                    let res = cx.background_executor().spawn(async move { api::update_preset(id, Some(&name), None) }).await;
                    if let Err(e) = res {
                        let _ = this.update(cx, |t, cx| t.toast(format!("Couldn't rename the preset: {e}"), false, cx));
                    }
                })
                .detach();
            }
            None => {
                let Some(e) = self.editor.as_ref() else { return };
                let r = Recipe { rotation: 0, crop: Default::default(), ..e.recipe.clone() };
                let v = r.to_json();
                cx.spawn(async move |this, cx| {
                    let n2 = name.clone();
                    let res = cx.background_executor().spawn(async move { api::create_preset(&n2, &v) }).await;
                    let _ = this.update(cx, |t, cx| match res {
                        Ok(p) => {
                            let id = p.id;
                            t.looks.presets.get_or_insert_with(Vec::new).push(p);
                            if let Some(e) = t.editor.as_mut() {
                                let cur = e.recipe.clone();
                                e.link_preset(id, cur);
                            }
                            t.toast(format!("Saved the preset “{name}”"), false, cx);
                            t.look_thumbs(cx);
                        }
                        Err(api::ApiError::Status(409, _)) => t.toast(format!("There is already a preset called “{name}”"), false, cx),
                        Err(e) => t.toast(format!("Couldn't save the preset: {e}"), false, cx),
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub fn finish_apply_linked(&mut self, preset: i64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { api::preset_apply_linked(preset) }).await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(n) => t.toast(format!("Updated {n} {}", if n == 1 { "photo" } else { "photos" }), false, cx),
                Err(e) => t.toast(format!("Couldn't apply the preset: {e}"), false, cx),
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ drawing

    pub fn looks_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.looks_open(cx);
        self.look_thumbs(cx);
        let mut out: Vec<AnyElement> = Vec::new();
        let Some(e) = self.editor.as_ref() else { return out };
        let current = e.recipe.lut.clone();
        let paused = e.recipe.film.is_some();
        let linked = e.linked_preset();
        let hover = e.hover.clone();
        let dim = pal().text_dim;
        let tile_w = ((PANEL_W - 30.0 - 8.0 * (COLS as f32 - 1.0)) / COLS as f32).floor();
        let aspect = e.image().map(|r| r.size.1 as f32 / r.size.0.max(1) as f32).unwrap_or(0.66).clamp(0.5, 1.5);
        let tile_h = tile_w * aspect;

        out.extend(self.film_el(tile_w, tile_h, window, cx));

        // the look in use, with its amount
        let look_label = current.as_ref().map(|l| label(&l.name)).unwrap_or_else(|| "None".into());
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(11.)).text_color(rgb(dim)).child("FILM LOOK"))
                        .child(div().text_size(px(13.)).truncate().when(paused && current.is_some(), |d| d.text_color(rgb(dim))).child(look_label))
                        .when(paused && current.is_some(), |d| d.child(div().text_size(px(11.)).text_color(rgb(dim)).child("Paused while a film simulation is on"))),
                )
                .when(current.is_some(), |d| {
                    d.child(
                        div()
                            .id("lk-none")
                            .px(px(8.))
                            .h(px(22.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(11.))
                            .text_color(rgb(dim))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(pal().hover)))
                            .child("Remove")
                            .on_click(cx.listener(|this, _, _, cx| this.apply_look(None, cx))),
                    )
                })
                .into_any_element(),
        );
        if current.is_some() && !paused {
            out.push(self.look_amount_slider(cx));
        }

        // presets
        let presets = self.looks.presets.clone().unwrap_or_default();
        out.push(
            div()
                .flex()
                .items_center()
                .pt(px(6.))
                .child(div().flex_1().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Presets"))
                .child(
                    div()
                        .id("lk-save")
                        .px(px(8.))
                        .h(px(22.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(pal().hover)))
                        .child(symbol("list-add", 11., pal().text))
                        .child("Save Current")
                        .tooltip(tip("Save this photo's adjustments as a preset"))
                        .on_click(cx.listener(|this, _, _, cx| this.start_preset_name(None, cx))),
                )
                .into_any_element(),
        );
        if presets.is_empty() {
            out.push(div().text_size(px(12.)).text_color(rgb(dim)).child(if self.looks.presets.is_none() { "Loading…" } else { "No presets yet." }).into_any_element());
        }
        let mut tiles: Vec<AnyElement> = Vec::new();
        for p in &presets {
            let id = p.id;
            let thumb = self.looks.preset_thumbs.get(&id).cloned();
            let on = linked == Some(id);
            tiles.push(
                self.tile(("lk-p", id as usize), p.name.clone(), thumb, tile_w, tile_h, on, hover == Some(Hover::Preset(id)), None, window, cx)
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| this.set_hover(if *h { Some(Hover::Preset(id)) } else { None }, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_preset(id, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.preset_menu(id, ev.position, w, cx)
                    }))
                    .into_any_element(),
            );
        }
        out.push(grid(tiles));

        // film looks: chips, then the grid
        out.push(div().pt(px(6.)).text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Film Looks").into_any_element());
        out.push(self.chips(cx));
        let shown = self.looks.shown();
        if self.looks.names.is_none() {
            out.push(div().text_size(px(12.)).text_color(rgb(dim)).child("Loading…").into_any_element());
        } else if shown.is_empty() {
            out.push(div().text_size(px(12.)).text_color(rgb(dim)).child(if self.looks.filter == Some(Filter::Favourites) { "Star a look to keep it here." } else { "Nothing here." }).into_any_element());
        }
        let mut tiles: Vec<AnyElement> = Vec::new();
        for (i, n) in shown.iter().enumerate() {
            let name = n.clone();
            let thumb = self.looks.lut_thumbs.get(n).cloned();
            let on = current.as_ref().is_some_and(|c| c.name == *n);
            let fav = self.looks.favourite(n);
            let (h1, h2, a1, s1) = (name.clone(), name.clone(), name.clone(), name.clone());
            tiles.push(
                self.tile(("lk-l", i), label(n), thumb, tile_w, tile_h, on, hover == Some(Hover::Lut(name.clone())), Some((fav, s1)), window, cx)
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                        let want = if *h { Some(Hover::Lut(h1.clone())) } else { None };
                        if *h || this.editor.as_ref().is_some_and(|e| e.hover == Some(Hover::Lut(h2.clone()))) {
                            this.set_hover(want, cx)
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_look(Some(a1.clone()), cx)))
                    .into_any_element(),
            );
        }
        out.push(grid(tiles));
        out
    }

    /// Film simulation: the stocks as tiles, and while one is on its paper and sliders.
    fn film_el(&mut self, tile_w: f32, tile_h: f32, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use p3k_render::film::{default_paper, label as film_label, PAPER_NAMES as PAPERS, STOCK_NAMES as STOCKS};
        let mut out: Vec<AnyElement> = Vec::new();
        let Some(e) = self.editor.as_ref() else { return out };
        let r = e.recipe.clone();
        let hover = e.hover.clone();
        let loading = e.film_base.is_none();
        let dim = pal().text_dim;
        let film = r.film.clone();
        let comparing = self.stock_cmp.is_some();
        let in_cmp: Vec<String> = self.stock_cmp.as_ref().map(|c| c.stocks.clone()).unwrap_or_default();
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Film Simulation"))
                        .child(div().text_size(px(11.)).text_color(rgb(dim)).child(match &film {
                            Some(f) => format!("{} on {}", film_label(&f.stock), film_label(&f.paper.clone().or_else(|| default_paper(&f.stock)).unwrap_or_default())),
                            None => "Exposed on a negative, printed on paper".into(),
                        })),
                )
                .child(
                    div()
                        .id("fs-cmp")
                        .px(px(8.))
                        .h(px(22.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .text_size(px(11.))
                        .cursor_pointer()
                        .when(comparing, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                        .when(!comparing, |d| d.text_color(rgb(dim)).hover(|s| s.bg(rgba(pal().hover))))
                        .child(if comparing { "Done" } else { "Compare" })
                        .tooltip(tip("Print this photo on several stocks side by side"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_stock_compare(cx))),
                )
                .when(film.is_some(), |d| {
                    d.child(
                        div()
                            .id("fs-off")
                            .px(px(8.))
                            .h(px(22.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(11.))
                            .text_color(rgb(dim))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(pal().hover)))
                            .child("Remove")
                            .on_click(cx.listener(|this, _, _, cx| this.apply_film(None, cx))),
                    )
                })
                .into_any_element(),
        );
        if let Some(f) = &film {
            // paper
            let cur = f.paper.clone().or_else(|| default_paper(&f.stock)).unwrap_or_default();
            out.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .children(PAPERS.iter().enumerate().map(|(i, (n, l))| {
                        let on = *n == cur;
                        let name = n.to_string();
                        div()
                            .id(("fs-paper", i))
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
                            .on_click(cx.listener(move |this, _, _, cx| this.set_film_paper(Some(name.clone()), cx)))
                    }))
                    .into_any_element(),
            );
            let dragging = self.edit_dragging();
            for i in 0..crate::editor::FILM_BLOOM_FIELDS.start {
                out.push(self.film_row(i, &r, dragging, cx));
            }
            // bloom: a diffusion filter in front of the lens
            out.push(div().pt(px(4.)).text_size(px(11.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(dim)).child("BLOOM").into_any_element());
            let cur_bloom = f.diffusion.clone();
            out.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .children(crate::editor::BLOOM_FILTERS.iter().enumerate().map(|(i, (v, l, what))| {
                        let on = *v == cur_bloom;
                        let val = v.to_string();
                        div()
                            .id(("fs-bloom", i))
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
                            .tooltip(tip(*what))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let v = val.clone();
                                this.edit_set(move |r| if let Some(f) = r.film.as_mut() { f.diffusion = v }, cx)
                            }))
                    }))
                    .into_any_element(),
            );
            if !cur_bloom.is_empty() {
                for i in crate::editor::FILM_BLOOM_FIELDS {
                    out.push(self.film_row(i, &r, dragging, cx));
                }
            }
        }
        if loading && (film.is_some() || hover.is_some()) {
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .text_color(rgb(dim))
                    .child(lumen_ui::controls::spinner(12., dim, window))
                    .child("Loading film data…")
                    .into_any_element(),
            );
        }
        if comparing {
            out.push(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(dim))
                    .child(format!("Ctrl-click stocks to add or remove them (up to {}). Click a print to use it.", crate::stock_compare::MAX_STOCKS))
                    .into_any_element(),
            );
        }
        let mut tiles: Vec<AnyElement> = Vec::new();
        for (i, (n, l)) in STOCKS.iter().enumerate() {
            let name = n.to_string();
            let thumb = self.looks.film_thumbs.get(*n).cloned();
            let on = if comparing { in_cmp.iter().any(|s| s == n) } else { film.as_ref().is_some_and(|f| f.stock == *n) };
            let (h1, h2, a1) = (name.clone(), name.clone(), name.clone());
            tiles.push(
                self.tile(("fs-s", i), l.to_string(), thumb, tile_w, tile_h, on, hover == Some(Hover::Film(name.clone())), None, window, cx)
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                        let want = if *h { Some(Hover::Film(h1.clone())) } else { None };
                        if *h || this.editor.as_ref().is_some_and(|e| e.hover == Some(Hover::Film(h2.clone()))) {
                            this.set_hover(want, cx)
                        }
                    }))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if this.stock_cmp.is_some() && (ev.modifiers().control || ev.modifiers().platform) {
                            this.stock_compare_toggle(&a1, cx)
                        } else if this.stock_cmp.is_some() {
                            this.stock_compare_pick(a1.clone(), cx)
                        } else {
                            this.apply_film(Some(a1.clone()), cx)
                        }
                    }))
                    .into_any_element(),
            );
        }
        out.push(grid(tiles));
        out
    }

    fn chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let names = self.looks.names.clone().unwrap_or_default();
        let filter = self.looks.filter.clone();
        let mut row1: Vec<(String, Filter)> = Vec::new();
        row1.push(("★ Favourites".into(), Filter::Favourites));
        for s in self.looks.sets.iter().filter(|s| !s.favourites) {
            row1.push((s.name.clone(), Filter::Set(s.id)));
        }
        let mut tops: Vec<&str> = names.iter().map(|n| folder(n).0).collect();
        tops.sort();
        tops.dedup();
        // colour first, then black & white, then the basic ones
        tops.sort_by_key(|t| match *t {
            "Color" => 0,
            "Black-and-White" => 1,
            "." => 3,
            _ => 2,
        });
        for t in &tops {
            row1.push((top_title(t).to_string(), Filter::Folder(t.to_string(), None)));
        }
        let cur_top = match &filter {
            Some(Filter::Folder(t, _)) => Some(t.clone()),
            _ => None,
        };
        let mut row2: Vec<(String, Filter)> = Vec::new();
        if let Some(t) = &cur_top {
            let mut brands: Vec<&str> = names.iter().filter(|n| folder(n).0 == t).filter_map(|n| folder(n).1).collect();
            brands.sort();
            brands.dedup();
            if brands.len() > 1 {
                row2.push(("All".into(), Filter::Folder(t.clone(), None)));
                for b in brands {
                    row2.push((b.replace("CreativePack-1", "Creative"), Filter::Folder(t.clone(), Some(b.to_string()))));
                }
            }
        }
        let chip = |label: String, f: Filter, on: bool, key: (&'static str, usize), cx: &mut Context<Self>| {
            div()
                .id(key)
                .px(px(9.))
                .h(px(24.))
                .rounded_full()
                .flex()
                .items_center()
                .text_size(px(11.))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(pal().accent)).text_color(rgb(0xffffff)))
                .when(!on, |d| d.bg(rgba(pal().hover)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.looks.filter = Some(f.clone());
                    this.look_thumbs(cx);
                    cx.notify();
                }))
        };
        let on1 = |f: &Filter| match (&filter, f) {
            (Some(Filter::Folder(a, _)), Filter::Folder(b, None)) => a == b,
            (Some(a), b) => a == b,
            _ => false,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().flex_wrap().gap(px(5.)).children(row1.into_iter().enumerate().map(|(i, (l, f))| {
                let on = on1(&f);
                chip(l, f, on, ("lk-c1", i), cx)
            })))
            .when(!row2.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(5.)).children(row2.into_iter().enumerate().map(|(i, (l, f))| {
                    let on = filter.as_ref() == Some(&f);
                    chip(l, f, on, ("lk-c2", i), cx)
                })))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn tile(
        &self,
        id: (&'static str, usize),
        name: String,
        thumb: Option<Arc<RenderImage>>,
        w: f32,
        h: f32,
        on: bool,
        hovered: bool,
        star: Option<(bool, String)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pending = thumb.is_none();
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap(px(3.))
            .w(px(w))
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(rgba(pal().placeholder))
                    .when(on, |d| d.border_2().border_color(rgb(pal().accent)))
                    .when(hovered && !on, |d| d.border_2().border_color(rgba(0xffffff80)))
                    .children(thumb.map(|t| img(t).size_full().object_fit(ObjectFit::Cover)))
                    .when(pending, |d| d.flex().items_center().justify_center().child(lumen_ui::controls::spinner(16., pal().text_dim, window)))
                    .when_some(star, |d, (fav, n)| {
                        d.child(
                            div()
                                .id(gpui::SharedString::from(format!("lk-star-{n}")))
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba(0x00000060))
                                .text_size(px(13.))
                                .text_color(rgb(if fav { 0xffd60a } else { 0xffffff }))
                                .when(!fav && !hovered, |d| d.opacity(0.))
                                .child(if fav { "★" } else { "☆" })
                                .tooltip(tip(if fav { "Remove from Favourites" } else { "Add to Favourites" }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_favourite_look(n.clone(), cx)
                                })),
                        )
                    }),
            )
            .child(div().text_size(px(11.)).truncate().when(on, |d| d.text_color(rgb(pal().accent))).child(name))
    }
}

fn grid(tiles: Vec<AnyElement>) -> AnyElement {
    div().w_full().flex().flex_wrap().gap(px(8.)).children(tiles).into_any_element()
}
