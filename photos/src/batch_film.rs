//! Film changes on many photos at once (tile menu and selection bar › Film): the stock, the
//! paper, print exposure, or no film. Each photo keeps its own other film settings; one undo
//! puts every recipe back.

use crate::organize::Op;
use crate::{api, Photos};
use gpui::{Action, Context, Window};
use lumen_ui::menu::Item as MenuItem;
use p3k_render::film::{label, PAPER_NAMES, STOCK_NAMES};
use p3k_render::Recipe;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, PartialEq, Deserialize, Debug)]
pub enum FilmChange {
    Stock(String),
    /// None: each stock's own paper
    Paper(Option<String>),
    /// print exposure, stops added
    PrintEv(f32),
    Remove,
}

#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct BatchFilm(pub FilmChange);

/// Applies a change to one recipe; false when it changes nothing.
pub fn apply(r: &mut Recipe, c: &FilmChange) -> bool {
    let before = r.film.clone();
    match c {
        FilmChange::Stock(s) => {
            let mut f = r.film.clone().unwrap_or_default();
            if f.stock != *s {
                f.stock = s.clone();
                // a paper picked for the old stock stays; the stock's own paper follows the stock
            }
            r.film = Some(f);
        }
        FilmChange::Paper(p) => {
            if let Some(f) = r.film.as_mut() {
                f.paper = p.clone().filter(|p| Some(p) != p3k_render::film::default_paper(&f.stock).as_ref());
            }
        }
        FilmChange::PrintEv(d) => {
            if let Some(f) = r.film.as_mut() {
                f.print_ev = ((f.print_ev + d) * 100.0).round() / 100.0;
            }
        }
        FilmChange::Remove => r.film = None,
    }
    r.film != before
}

impl Photos {
    /// The Film submenu for the selection.
    pub fn film_menu(&self, enabled: bool) -> MenuItem {
        let it = |label: String, c: FilmChange| MenuItem::new(label, BatchFilm(c)).enabled(enabled);
        let mut rows: Vec<MenuItem> = STOCK_NAMES.iter().map(|(s, l)| it(l.to_string(), FilmChange::Stock(s.to_string()))).collect();
        rows.push(MenuItem::Separator);
        let mut papers = vec![it("Each Stock's Own".into(), FilmChange::Paper(None)), MenuItem::Separator];
        papers.extend(PAPER_NAMES.iter().map(|(p, l)| it(l.to_string(), FilmChange::Paper(Some(p.to_string())))));
        rows.push(MenuItem::sub("Paper", papers));
        rows.push(it("Brighter Print (+⅓ stop)".into(), FilmChange::PrintEv(1.0 / 3.0)));
        rows.push(it("Darker Print (−⅓ stop)".into(), FilmChange::PrintEv(-1.0 / 3.0)));
        rows.push(MenuItem::Separator);
        rows.push(it("Remove Film Simulation".into(), FilmChange::Remove));
        MenuItem::sub("Film", rows)
    }

    pub fn on_batch_film(&mut self, a: &BatchFilm, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.edit_targets();
        if ids.is_empty() {
            return;
        }
        let change = a.0.clone();
        let what = match &change {
            FilmChange::Stock(s) => label(s).to_string(),
            FilmChange::Paper(Some(p)) => format!("{} paper", label(p)),
            FilmChange::Paper(None) => "each stock's own paper".into(),
            FilmChange::PrintEv(d) if *d > 0.0 => "a brighter print".into(),
            FilmChange::PrintEv(_) => "a darker print".into(),
            FilmChange::Remove => "no film".into(),
        };
        self.toast(format!("Changing {} photos…", ids.len()), false, cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut olds = Vec::new();
                    let mut news = Vec::new();
                    for id in &ids {
                        let old = api::get_edit(id)?;
                        let mut r: Recipe = old.as_ref().and_then(|(v, _)| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
                        if !apply(&mut r, &change) {
                            continue;
                        }
                        let v: Value = serde_json::to_value(&r).unwrap_or(Value::Null);
                        // the preset no longer describes it
                        api::put_edit(id, &v, None)?;
                        olds.push((id.clone(), old));
                        news.push((id.clone(), Some((v, None))));
                    }
                    Ok::<_, api::ApiError>((olds, news))
                })
                .await;
            let _ = this.update(cx, |t, cx| match res {
                Ok((olds, news)) => {
                    let n = olds.len();
                    if n == 0 {
                        t.toast("Nothing to change (those photos have no film)".to_string(), false, cx);
                        return;
                    }
                    t.record(Op::RecipeSwap { set: olds, other: news });
                    t.toast(format!("{} {} now use {what}", n, if n == 1 { "photo" } else { "photos" }), true, cx);
                }
                Err(e) => {
                    t.notice = Some(e.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_keep_each_photos_settings() {
        let mut r = Recipe::default();
        assert!(!apply(&mut r, &FilmChange::PrintEv(0.33)), "no film: nothing to brighten");
        assert!(apply(&mut r, &FilmChange::Stock("kodak_ektar_100".into())));
        r.film.as_mut().unwrap().grain = 0.4;
        assert!(apply(&mut r, &FilmChange::Stock("kodak_portra_160".into())));
        assert_eq!(r.film.as_ref().unwrap().grain, 0.4);
        assert!(apply(&mut r, &FilmChange::PrintEv(1.0 / 3.0)));
        assert!((r.film.as_ref().unwrap().print_ev - 0.33).abs() < 1e-6);
        assert!(!apply(&mut r, &FilmChange::Stock("kodak_portra_160".into())));
        assert!(apply(&mut r, &FilmChange::Remove));
        assert!(r.film.is_none());
    }
}
