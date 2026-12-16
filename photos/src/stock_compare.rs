//! Compare film stocks: the photo being edited, printed on 2–4 stocks side by side on the
//! editor's canvas. Ctrl-click a stock tile to add or remove it; click a panel to use that stock.

use crate::layout::Rect;
use crate::looks::photo_input_id;
use crate::Photos;
use gpui::{div, img, prelude::*, px, rgb, rgba, AnyElement, Context, ObjectFit, RenderImage, Window};
use lumen_ui::theme::pal;
use p3k_render::film::{label, render_recipe, FilmPipeline, LinearImage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Long side of the comparison renders (each is at most half the canvas).
const CMP_LE: usize = 1100;
pub const MAX_STOCKS: usize = 4;
/// What a comparison starts with besides the photo's own stock.
const STARTERS: [&str; 4] = ["kodak_portra_400", "kodak_gold_200", "fujifilm_c200", "kodak_ektar_100"];

pub struct StockCompare {
    pub stocks: Vec<String>,
    /// photo + the recipe without its stock: renders are for this
    key: String,
    imgs: HashMap<String, Arc<RenderImage>>,
    running: bool,
    small: Option<(String, Arc<LinearImage>)>,
    pipe: Arc<Mutex<FilmPipeline>>,
    /// The panels as last laid out, in viewer coordinates (clicks are hit-tested on these).
    pub panels: RefCell<Vec<(Rect, String)>>,
}

impl Photos {
    pub fn stock_comparing(&self) -> bool {
        self.stock_cmp.is_some() && self.editing()
    }

    /// Starts (or ends) comparing: the photo's stock first, then the usual suspects.
    pub fn toggle_stock_compare(&mut self, cx: &mut Context<Self>) {
        if self.stock_cmp.is_some() {
            return self.close_stock_compare(cx);
        }
        let Some(e) = self.editor.as_mut() else { return };
        e.hover = None;
        e.split = None;
        e.compare = false;
        let mut stocks: Vec<String> = e.recipe.film.as_ref().map(|f| f.stock.clone()).into_iter().collect();
        for s in STARTERS {
            if stocks.len() < MAX_STOCKS && !stocks.iter().any(|x| x == s) {
                stocks.push(s.to_string());
            }
        }
        self.stock_cmp = Some(StockCompare {
            stocks,
            key: String::new(),
            imgs: HashMap::new(),
            running: false,
            small: None,
            pipe: Arc::new(Mutex::new(FilmPipeline::default())),
            panels: RefCell::new(Vec::new()),
        });
        self.load_film_base(cx);
        cx.notify();
    }

    pub fn close_stock_compare(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.stock_cmp.take() {
            for (_, i) in c.imgs {
                cx.drop_image(i, None);
            }
        }
        cx.notify();
    }

    /// Ctrl-click on a stock tile: in or out of the comparison.
    pub fn stock_compare_toggle(&mut self, stock: &str, cx: &mut Context<Self>) {
        let Some(c) = self.stock_cmp.as_mut() else { return };
        if let Some(i) = c.stocks.iter().position(|s| s == stock) {
            if c.stocks.len() > 1 {
                c.stocks.remove(i);
            }
        } else if c.stocks.len() < MAX_STOCKS {
            c.stocks.push(stock.to_string());
        } else {
            self.toast(format!("Up to {MAX_STOCKS} stocks side by side"), false, cx);
        }
        cx.notify();
    }

    /// A panel clicked: use its stock and stop comparing.
    pub fn stock_compare_pick(&mut self, stock: String, cx: &mut Context<Self>) {
        self.close_stock_compare(cx);
        self.apply_film(Some(stock), cx);
    }

    /// The stock under `at` (viewer coordinates), if comparing.
    pub fn stock_compare_hit(&self, at: (f32, f32)) -> Option<String> {
        let c = self.stock_cmp.as_ref()?;
        let panels = c.panels.borrow();
        panels.iter().find(|(r, _)| at.0 >= r.x && at.0 <= r.x + r.w && at.1 >= r.y && at.1 <= r.y + r.h).map(|(_, s)| s.clone())
    }

    /// Renders the next missing stock (one at a time, in the background).
    fn run_stock_compare(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor.as_ref() else { return };
        let Some(fb) = e.film_base.clone() else { return };
        let mut base = e.effective();
        base.lut = None;
        let mut film = base.film.clone().unwrap_or_default();
        let own_stock = film.stock.clone();
        film.stock.clear();
        film.paper = film.paper.filter(|_| false);
        let key = format!("{}:{}", e.id, serde_json::to_string(&p3k_render::Recipe { film: Some(film.clone()), ..base.clone() }).unwrap_or_default());
        // the photo's own paper choice stays with its own stock; other stocks print on theirs
        let own_paper = e.recipe.film.as_ref().and_then(|f| f.paper.clone());
        let id = e.id.clone();
        let Some(c) = self.stock_cmp.as_mut() else { return };
        if c.key != key {
            c.key = key.clone();
            for (_, i) in c.imgs.drain() {
                cx.drop_image(i, None);
            }
        }
        if c.running {
            return;
        }
        let Some(stock) = c.stocks.iter().find(|s| !c.imgs.contains_key(*s)).cloned() else { return };
        let lin = match &c.small {
            Some((sid, l)) if *sid == id => l.clone(),
            _ => {
                let l = Arc::new(fb.lin.thumbnail(CMP_LE));
                c.small = Some((id.clone(), l.clone()));
                l
            }
        };
        c.running = true;
        let mut recipe = base;
        let mut f = film;
        f.paper = if stock == own_stock { own_paper } else { None };
        f.stock = stock.clone();
        recipe.film = Some(f);
        let pipe = c.pipe.clone();
        let input = photo_input_id(&id, 3);
        let auto_ev = fb.auto_ev;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut p = pipe.lock().ok()?;
                    let out = render_recipe(&lin, input, &recipe, auto_ev, &mut p)?;
                    let frame = image::RgbaImage::from_raw(out.w as u32, out.h as u32, out.to_bgra8())?;
                    Some((Arc::new(RenderImage::new([image::Frame::new(frame)])), out.w as f32 / out.h.max(1) as f32))
                })
                .await;
            let _ = this.update(cx, |t, cx| {
                let Some(c) = t.stock_cmp.as_mut() else { return };
                c.running = false;
                if c.key == key {
                    if let Some((im, _)) = got {
                        c.imgs.insert(stock, im);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The comparison over the editor's canvas (`area`, viewer coordinates).
    pub fn stock_compare_layers(&mut self, layers: &mut Vec<AnyElement>, area: Rect, aspect: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.run_stock_compare(cx);
        let Some(c) = self.stock_cmp.as_ref() else { return };
        let current = self.editor.as_ref().and_then(|e| e.recipe.film.as_ref().map(|f| f.stock.clone()));
        let n = c.stocks.len().max(1);
        let gap = 10.0;
        let label_h = 26.0;
        // the grid that shows the photos largest
        let (cols, rows) = (1..=n)
            .map(|cols| (cols, n.div_ceil(cols)))
            .max_by(|a, b| {
                let size = |(cols, rows): (usize, usize)| {
                    let cw = (area.w - gap * (cols as f32 + 1.0)) / cols as f32;
                    let ch = (area.h - gap * (rows as f32 + 1.0)) / rows as f32 - label_h;
                    let w = cw.min(ch * aspect).max(0.0);
                    w * w / aspect
                };
                size(*a).total_cmp(&size(*b))
            })
            .unwrap_or((1, 1));
        let cw = (area.w - gap * (cols as f32 + 1.0)) / cols as f32;
        let ch = (area.h - gap * (rows as f32 + 1.0)) / rows as f32;
        layers.push(div().absolute().left(px(area.x)).top(px(area.y)).w(px(area.w)).h(px(area.h)).bg(rgb(crate::viewer::VIEWER_BG)).into_any_element());
        let mut panels = Vec::new();
        let dim = 0xd0d0d0;
        for (i, s) in c.stocks.iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            // the last row, if short, is centred
            let in_row = if row == rows - 1 { n - row * cols } else { cols };
            let x0 = area.x + gap + (cols - in_row) as f32 * (cw + gap) / 2.0 + col as f32 * (cw + gap);
            let y0 = area.y + gap + row as f32 * (ch + gap);
            let cell = Rect { x: x0, y: y0, w: cw, h: ch - label_h };
            let r = crate::viewer::contain(aspect, cell);
            panels.push((r, s.clone()));
            let on = current.as_deref() == Some(s.as_str());
            let photo: AnyElement = match c.imgs.get(s) {
                Some(im) => img(im.clone()).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div().size_full().flex().items_center().justify_center().bg(rgba(0xffffff0a)).child(lumen_ui::controls::spinner(16., dim, window)).into_any_element(),
            };
            layers.push(
                div()
                    .id(("stock-cmp", i))
                    .absolute()
                    .left(px(r.x))
                    .top(px(r.y))
                    .w(px(r.w))
                    .h(px(r.h))
                    .cursor_pointer()
                    .child(photo)
                    .child(div().absolute().inset_0().border_2().border_color(rgba(0x00000000)).hover(|d| d.border_color(rgb(pal().accent))))
                    .into_any_element(),
            );
            layers.push(
                div()
                    .absolute()
                    .left(px(r.x))
                    .top(px(r.y + r.h + 6.0))
                    .w(px(r.w))
                    .flex()
                    .justify_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(rgb(0xffffff))
                    .child(label(s).to_string())
                    .when(on, |d| d.child(div().text_color(rgb(dim)).child("· in use")))
                    .into_any_element(),
            );
        }
        *c.panels.borrow_mut() = panels;
    }
}
