//! Finding and describing photos: the toolbar search field (Ctrl+F), and captions and
//! keywords (written in the info pane, or for a whole selection from the Keywords sheet).

use crate::organize::{Op, Sheet};
use crate::search::{self, Token};
use crate::{api, Photos};
use gpui::{div, prelude::*, px, rgb, rgba, Context, Entity, Focusable, Subscription, Window};
use lumen_ui::{controls::symbol, input::{InputEvent, TextInput}, theme::*};

#[derive(Default)]
pub struct Find {
    /// The search field while it is open.
    pub field: Option<(Entity<TextInput>, Subscription)>,
    pub tokens: Vec<Token>,
    /// The photo the info pane's fields belong to, and the fields.
    pub caption: Option<(String, Entity<TextInput>, Subscription)>,
    pub keyword: Option<(String, Entity<TextInput>, Subscription)>,
    /// Every keyword in the library with its count (for suggestions).
    pub known: Vec<(String, usize)>,
}

impl Find {
    pub fn searching(&self) -> bool {
        !self.tokens.is_empty()
    }
}

impl Photos {
    // ------------------------------------------------------------------ search

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() {
            self.close_viewer(cx);
        }
        if self.find.field.is_none() {
            self.search_starts();
            let hint = if self.in_albums() { "Search albums" } else { "Search: places, 2026, ★4, a7 iii, keyword…" };
            let input = cx.new(|cx| TextInput::new("", hint, cx).search());
            let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Changed => {
                    let q = input.read(cx).text().to_string();
                    this.find.tokens = search::parse(&q, chrono::Local::now().date_naive());
                    this.view_dirty = true;
                    this.albums.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                    this.scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                    cx.notify();
                }
                // Enter: on to the results (the keyboard moves through the grid).
                InputEvent::Submit => {
                    this.org.focus_next = Some(this.focus.clone());
                    if this.in_albums() {
                        return this.open_album_at_cursor(cx);
                    }
                    if this.cursor.is_none() && !this.view.is_empty() {
                        this.cursor = Some(0);
                    }
                    cx.notify();
                }
                InputEvent::Cancel => this.close_search(cx),
            });
            self.find.field = Some((input, sub));
        }
        if let Some((input, _)) = &self.find.field {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
        if self.level != crate::Level::All {
            self.set_level(crate::Level::All, cx);
        }
        cx.notify();
    }

    /// Opens the search with `text` in it.
    pub fn search_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx);
        if let Some((f, _)) = &self.find.field {
            f.clone().update(cx, |f, cx| f.set_text(text.to_string(), cx));
        }
    }

    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        if self.find.field.take().is_some() || !self.find.tokens.is_empty() {
            self.find.tokens.clear();
            self.search_ends();
            self.view_dirty = true;
            self.org.focus_next = Some(self.focus.clone());
            cx.notify();
        }
    }

    /// The search narrows whatever the sidebar shows.
    pub fn apply_search(&mut self) {
        if !self.find.searching() {
            return;
        }
        let tokens = &self.find.tokens;
        let keep: Vec<bool> = self.view.iter().map(|&i| search::matches(&self.lib.items[i], tokens)).collect();
        let mut k = keep.iter();
        self.view.retain(|_| *k.next().unwrap());
        if let Some(g) = self.group_keys.as_mut() {
            let mut k = keep.iter();
            g.retain(|_| *k.next().unwrap());
        }
    }

    pub fn search_subtitle(&self) -> Option<String> {
        self.find.searching().then(|| {
            let n = self.view.len();
            format!("{} {} · {}", crate::view::group(n), if n == 1 { "result" } else { "results" }, search::describe(&self.find.tokens))
        })
    }

    /// While someone types into one of our fields, single-key shortcuts must not fire.
    pub fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        let f = |e: &Entity<TextInput>| e.read(cx).focus_handle(cx).is_focused(window);
        self.find.field.as_ref().is_some_and(|(e, _)| f(e))
            || self.find.caption.as_ref().is_some_and(|(_, e, _)| f(e))
            || self.find.keyword.as_ref().is_some_and(|(_, e, _)| f(e))
            || self.board_editing_focused(window, cx)
            || self.board_find_focused(window, cx)
    }

    /// Escape in a field: the search closes; the caption goes back to what it was; the keyword
    /// field empties. The keyboard returns to the grid.
    pub fn leave_field(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.board_editing_focused(window, cx) {
            return self.board_cancel_edit(cx);
        }
        if self.board_find_focused(window, cx) {
            return self.board_close_find(cx);
        }
        let focused = |e: &Entity<TextInput>, cx: &Context<Self>| e.read(cx).focus_handle(cx).is_focused(window);
        if self.find.field.as_ref().is_some_and(|(e, _)| focused(e, cx)) {
            return self.close_search(cx);
        }
        if let Some((id, e, _)) = self.find.caption.as_ref().filter(|(_, e, _)| focused(e, cx)) {
            let old = self.lib.get(id).and_then(|i| i.caption.clone()).unwrap_or_default();
            e.clone().update(cx, |i, cx| i.set_text(old, cx));
        }
        if let Some((_, e, _)) = self.find.keyword.as_ref().filter(|(_, e, _)| focused(e, cx)) {
            e.clone().update(cx, |i, cx| i.set_text("", cx));
        }
        self.org.focus_next = Some(self.focus.clone());
        cx.notify();
    }

    /// Enter in a field: from the search on to the results; the caption is saved; the
    /// keyword is added (and the field stays for the next one).
    pub fn submit_field(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.board_editing_focused(window, cx) {
            return self.board_finish_edit(cx);
        }
        if self.board_find_focused(window, cx) {
            return; // the field's own Submit steps through the hits
        }
        let focused = |e: &Entity<TextInput>, cx: &Context<Self>| e.read(cx).focus_handle(cx).is_focused(window);
        if self.find.field.as_ref().is_some_and(|(e, _)| focused(e, cx)) {
            self.org.focus_next = Some(self.focus.clone());
            if self.in_albums() {
                return self.open_album_at_cursor(cx);
            }
            if self.cursor.is_none() && !self.view.is_empty() {
                self.cursor = Some(0);
            }
            return cx.notify();
        }
        if let Some((id, e, _)) = self.find.caption.as_ref().filter(|(_, e, _)| focused(e, cx)) {
            let (id, text) = (id.clone(), e.read(cx).text().to_string());
            self.set_caption(id, text, cx);
            self.org.focus_next = Some(self.focus.clone());
            return cx.notify();
        }
        if let Some((id, e, _)) = self.find.keyword.as_ref().filter(|(_, e, _)| focused(e, cx)) {
            let (id, e) = (id.clone(), e.clone());
            let text = e.read(cx).text().to_string();
            self.set_keyword(vec![id], &text, true, cx);
            e.update(cx, |i, cx| i.set_text("", cx));
        }
    }

    pub fn search_field(&self) -> Option<gpui::AnyElement> {
        let (input, _) = self.find.field.as_ref()?;
        Some(
            div()
                .w(px(260.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(symbol("edit-find", 13., pal().text_dim))
                .child(div().flex_1().child(input.clone()))
                .into_any_element(),
        )
    }

    // ------------------------------------------------------------------ keywords + captions

    pub fn load_keywords(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Ok(k) = cx.background_executor().spawn(async { api::keywords() }).await {
                let _ = this.update(cx, |t, cx| {
                    t.find.known = k;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Gives (or takes) a keyword to these photos, undoably.
    pub fn set_keyword(&mut self, ids: Vec<String>, keyword: &str, add: bool, cx: &mut Context<Self>) {
        let keyword = keyword.split_whitespace().collect::<Vec<_>>().join(" ");
        if keyword.is_empty() {
            return;
        }
        let k = keyword.to_lowercase();
        let has = |id: &String| self.lib.get(id).is_some_and(|i| i.keywords.iter().any(|x| x.to_lowercase() == k));
        let ids: Vec<String> = ids.into_iter().filter(|id| has(id) != add).collect();
        if ids.is_empty() {
            return;
        }
        // Keep the library's spelling of a keyword it already knows.
        let keyword = self.find.known.iter().find(|(x, _)| x.to_lowercase() == k).map(|(x, _)| x.clone()).unwrap_or(keyword);
        let n = ids.len();
        let inv = self.apply_op(Op::Keyword { ids, keyword: keyword.clone(), add }, cx);
        self.record(inv);
        if n > 1 {
            let what = if add { format!("Added “{keyword}” to {n} photos") } else { format!("Removed “{keyword}” from {n} photos") };
            self.toast(what, true, cx);
        }
        self.load_keywords(cx);
    }

    pub fn set_caption(&mut self, id: String, caption: String, cx: &mut Context<Self>) {
        let caption = Some(caption.trim().to_string()).filter(|c| !c.is_empty());
        if self.lib.get(&id).is_none_or(|i| i.caption == caption) {
            return;
        }
        let inv = self.apply_op(Op::Caption(vec![(id, caption)]), cx);
        self.record(inv);
    }

    /// The info pane's fields follow the photo in the viewer. A caption typed but not yet
    /// saved is saved when the photo changes.
    pub fn sync_meta_fields(&mut self, cx: &mut Context<Self>) {
        let want = self.viewer.as_ref().filter(|v| v.info).map(|v| v.id.clone());
        if self.find.caption.as_ref().map(|c| &c.0) == want.as_ref() {
            return;
        }
        if let Some((old, input, _)) = self.find.caption.take() {
            let text = input.read(cx).text().to_string();
            self.set_caption(old, text, cx);
        }
        self.find.keyword = None;
        let Some(id) = want else { return };
        let caption = self.lib.get(&id).and_then(|i| i.caption.clone()).unwrap_or_default();
        let cap = cx.new(|cx| TextInput::new(caption, "Add a caption", cx));
        let cid = id.clone();
        let csub = cx.subscribe(&cap, move |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                this.set_caption(cid.clone(), text, cx);
                this.org.focus_next = Some(this.focus.clone());
                cx.notify();
            }
            InputEvent::Cancel => {
                let old = this.lib.get(&cid).and_then(|i| i.caption.clone()).unwrap_or_default();
                input.update(cx, |i, cx| i.set_text(old, cx));
                this.org.focus_next = Some(this.focus.clone());
                cx.notify();
            }
            InputEvent::Changed => {}
        });
        let kw = cx.new(|cx| TextInput::new("", "Add a keyword", cx));
        let kid = id.clone();
        let ksub = cx.subscribe(&kw, move |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                this.set_keyword(vec![kid.clone()], &text, true, cx);
                input.update(cx, |i, cx| i.set_text("", cx));
            }
            InputEvent::Cancel => {
                input.update(cx, |i, cx| i.set_text("", cx));
                this.org.focus_next = Some(this.focus.clone());
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
        });
        self.find.caption = Some((id.clone(), cap, csub));
        self.find.keyword = Some((id, kw, ksub));
    }

    /// Keyword chips (× takes one away), the add field and suggestions.
    pub fn meta_section(&self, it: &crate::library::Item, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (_, cap, _) = self.find.caption.as_ref().filter(|c| c.0 == it.id)?;
        let (_, kw, _) = self.find.keyword.as_ref()?;
        let typed = kw.read(cx).text().to_lowercase();
        let suggestions: Vec<String> = if typed.trim().is_empty() {
            Vec::new()
        } else {
            self.find
                .known
                .iter()
                .filter(|(k, _)| k.to_lowercase().starts_with(typed.trim()) && !it.keywords.iter().any(|x| x.to_lowercase() == k.to_lowercase()))
                .take(6)
                .map(|(k, _)| k.clone())
                .collect()
        };
        let dim = pal().text_dim;
        let id = it.id.clone();
        let chips = it.keywords.iter().enumerate().map(|(n, k)| {
            let (id, k2) = (id.clone(), k.clone());
            chip(("kw", n), k.clone(), true).on_click(cx.listener(move |this, _, _, cx| this.set_keyword(vec![id.clone()], &k2, false, cx)))
        });
        let sugg = suggestions.into_iter().enumerate().map(|(n, k)| {
            let (id, kw) = (id.clone(), kw.clone());
            chip(("kws", n), k.clone(), false).on_click(cx.listener(move |this, _, _, cx| {
                this.set_keyword(vec![id.clone()], &k, true, cx);
                kw.update(cx, |i, cx| i.set_text("", cx));
            }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(11.)).text_color(rgb(dim)).child("Caption"))
                .child(cap.clone())
                .child(div().text_size(px(11.)).text_color(rgb(dim)).child("Keywords"))
                .child(div().flex().flex_wrap().gap(px(4.)).children(chips))
                .child(kw.clone())
                .child(div().flex().flex_wrap().gap(px(4.)).children(sugg))
                .into_any_element(),
        )
    }

    /// Ctrl+Shift+K: keywords for the whole selection.
    pub fn open_keywords(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let input = cx.new(|cx| TextInput::new("", "Keyword", cx));
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                // nothing typed: done
                if text.trim().is_empty() {
                    return this.sheet_confirm(cx);
                }
                if let Some(Sheet::Keywords { ids, .. }) = &this.org.sheet {
                    let ids = ids.clone();
                    this.set_keyword(ids, &text, true, cx);
                }
                input.update(cx, |i, cx| i.set_text("", cx));
            }
            InputEvent::Cancel => this.close_sheet(cx),
            InputEvent::Changed => cx.notify(),
        });
        self.org.focus_next = Some(input.read(cx).focus_handle(cx));
        self.org.sheet = Some(Sheet::Keywords { ids, input, _sub: sub });
        cx.notify();
    }

    /// The Keywords sheet: what the selection has (with counts; × takes it from all), the
    /// field, and the library's keywords to click.
    pub fn keywords_body(&self, ids: &[String], input: &Entity<TextInput>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut have: Vec<(String, usize)> = Vec::new();
        for id in ids {
            for k in self.lib.get(id).map(|i| i.keywords.clone()).unwrap_or_default() {
                match have.iter_mut().find(|(x, _)| x.to_lowercase() == k.to_lowercase()) {
                    Some((_, n)) => *n += 1,
                    None => have.push((k, 1)),
                }
            }
        }
        let typed = input.read(cx).text().to_lowercase();
        let others: Vec<String> = self
            .find
            .known
            .iter()
            .filter(|(k, _)| !have.iter().any(|(h, n)| h.to_lowercase() == k.to_lowercase() && *n == ids.len()))
            .filter(|(k, _)| typed.trim().is_empty() || k.to_lowercase().contains(typed.trim()))
            .take(24)
            .map(|(k, _)| k.clone())
            .collect();
        let dim = pal().text_dim;
        let all = ids.len();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!have.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children(have.into_iter().enumerate().map(|(n, (k, c))| {
                    let label = if c < all { format!("{k} ({c})") } else { k.clone() };
                    let ids = ids.to_vec();
                    chip(("skw", n), label, true).on_click(cx.listener(move |this, _, _, cx| this.set_keyword(ids.clone(), &k, false, cx)))
                })))
            })
            .child(input.clone())
            .when(!others.is_empty(), |d| {
                d.child(div().text_size(px(11.)).text_color(rgb(dim)).child("In the library"))
                    .child(div().flex().flex_wrap().gap(px(4.)).children(others.into_iter().enumerate().map(|(n, k)| {
                        let ids = ids.to_vec();
                        chip(("okw", n), k.clone(), false).on_click(cx.listener(move |this, _, _, cx| this.set_keyword(ids.clone(), &k, true, cx)))
                    })))
            })
            .into_any_element()
    }
}

/// A keyword capsule; `removable` ones end in ×.
fn chip(id: impl Into<gpui::ElementId>, label: String, removable: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .text_size(px(12.))
        .cursor_pointer()
        .bg(rgba(if removable { pal().accent_drop } else { pal().hover }))
        .hover(|s| s.bg(rgba(pal().hover)))
        .child(label)
        .when(removable, |d| d.child(div().text_color(rgb(pal().text_dim)).child("×")))
}
