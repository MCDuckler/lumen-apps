//! Burst stacks (C3): 3+ photos from one camera, each within a second of the next, show as one
//! tile (the best of them, with a count). The count opens the stack in place; "Keep Only This
//! in Burst" rejects the others (undoable). Only in date order: other orders split bursts.

use crate::library::Item;
use crate::organize::Op;
use crate::Photos;
use gpui::{div, prelude::*, px, rgb, rgba, AnyElement, Context};
use lumen_ui::controls::tip;
use std::collections::{HashMap, HashSet};

/// Frames further apart than this end a burst.
const GAP_S: i64 = 1;
const MIN_FRAMES: usize = 3;

fn secs(it: &Item) -> Option<i64> {
    let d = it.capture_dt.as_deref()?;
    chrono::NaiveDateTime::parse_from_str(d.get(..19)?, "%Y:%m:%d %H:%M:%S").ok().map(|t| t.and_utc().timestamp())
}

/// Runs of positions in `view` that are bursts (consecutive, same camera, ≤ GAP_S apart).
pub fn bursts(items: &[Item], view: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let key = |p: usize| {
        let it = &items[view[p]];
        (!it.is_video()).then(|| Some((it.camera.clone()?, secs(it)?))).flatten()
    };
    let mut prev = view.first().and_then(|_| key(0));
    for p in 1..=view.len() {
        let cur = if p < view.len() { key(p) } else { None };
        let joined = match (&prev, &cur) {
            (Some((c0, t0)), Some((c1, t1))) => c0 == c1 && (t0 - t1).abs() <= GAP_S,
            _ => false,
        };
        if !joined {
            if p - start >= MIN_FRAMES && prev.is_some() {
                out.push(start..p);
            }
            start = p;
        }
        prev = cur;
    }
    out
}

#[derive(Default)]
pub struct Stacks {
    /// cover id → every frame's id (view order).
    pub of_cover: HashMap<String, Vec<String>>,
    /// frame id → cover id.
    pub cover_of: HashMap<String, String>,
    /// Stacks shown open (by cover id).
    pub open: HashSet<String>,
}

impl Photos {
    /// Finds the bursts in the view and folds the closed ones to their cover. `keys` (section
    /// keys, if any) is folded alike.
    pub fn fold_stacks(&mut self) {
        let open = std::mem::take(&mut self.stacks.open);
        self.stacks = Stacks::default();
        if !self.stack_bursts || !self.sort.by_date() {
            return;
        }
        let runs = bursts(&self.lib.items, &self.view);
        let mut keep = vec![true; self.view.len()];
        for r in runs {
            let frames: Vec<usize> = self.view[r.clone()].to_vec();
            // the cover: a favourite, else the best rated, else the first
            let best = r.clone().max_by_key(|&p| {
                let it = &self.lib.items[self.view[p]];
                (it.favorite, it.rating, std::cmp::Reverse(p))
            });
            let Some(best) = best else { continue };
            let cover = self.lib.items[self.view[best]].id.clone();
            let ids: Vec<String> = frames.iter().map(|&i| self.lib.items[i].id.clone()).collect();
            for id in &ids {
                self.stacks.cover_of.insert(id.clone(), cover.clone());
            }
            if !open.contains(&cover) {
                for p in r {
                    keep[p] = p == best;
                }
            }
            self.stacks.of_cover.insert(cover, ids);
        }
        self.stacks.open = open.into_iter().filter(|c| self.stacks.of_cover.contains_key(c)).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let mut k = keep.iter();
        self.view.retain(|_| *k.next().unwrap());
        if let Some(g) = self.group_keys.as_mut() {
            let mut k = keep.iter();
            g.retain(|_| *k.next().unwrap());
        }
    }

    /// How many photos positions `range` of the view stand for (a closed stack = its frames).
    pub fn frames_in(&self, range: std::ops::Range<usize>) -> usize {
        range
            .map(|p| {
                let Some(&i) = self.view.get(p) else { return 0 };
                let id = &self.lib.items[i].id;
                match self.stacks.of_cover.get(id) {
                    Some(f) if !self.stacks.open.contains(id) => f.len(),
                    _ => 1,
                }
            })
            .sum()
    }

    pub fn toggle_stack(&mut self, cover: &str, cx: &mut Context<Self>) {
        if !self.stacks.open.remove(cover) {
            self.stacks.open.insert(cover.to_string());
        }
        self.view_dirty = true;
        cx.notify();
    }

    /// The burst `id` is in (its frames) and whether it is shown closed.
    pub fn stack_info(&self, id: &str) -> Option<(&Vec<String>, bool, bool)> {
        let cover = self.stacks.cover_of.get(id)?;
        let frames = self.stacks.of_cover.get(cover)?;
        Some((frames, cover == id, self.stacks.open.contains(cover)))
    }

    /// Rejects the other frames of the photo's burst (undoable).
    pub fn keep_only(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.edit_targets().into_iter().next() else { return };
        let Some((frames, _, _)) = self.stack_info(&id) else {
            self.toast("This photo isn't part of a burst", false, cx);
            return;
        };
        let others: Vec<(String, i32)> = frames.iter().filter(|f| **f != id).map(|f| (f.clone(), -1)).collect();
        let n = others.len();
        if let Some(c) = self.stacks.cover_of.get(&id).cloned() {
            self.stacks.open.remove(&c);
        }
        let inv = self.apply_op(Op::Rating(others), cx);
        self.record(inv);
        self.toast(format!("Kept 1, rejected {n} from the burst"), true, cx);
    }

    /// The count badge on a stack's tile (opens / closes it).
    pub fn stack_badge(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (frames, is_cover, open) = self.stack_info(id)?;
        if !is_cover {
            // a frame of an open stack: a thin bar marks the run
            return Some(div().absolute().left_0().right_0().bottom_0().h(px(3.)).bg(rgba((lumen_ui::theme::pal().accent << 8) | 0xb0)).into_any_element());
        }
        let n = frames.len();
        let cover = id.to_string();
        Some(
            div()
                .id(gpui::SharedString::from(format!("stack-{id}")))
                .absolute()
                .top(px(5.))
                .left(px(6.))
                .h(px(20.))
                .px(px(7.))
                .rounded_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .bg(if open { rgba((lumen_ui::theme::pal().accent << 8) | 0xe0) } else { rgba(0x000000a0) })
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .child(if open { "▾" } else { "▣" })
                .child(n.to_string())
                .tooltip(tip(if open { "Close the burst" } else { "Burst: show every frame" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_stack(&cover, cx)
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(id: &str, cam: &str, dt: &str) -> Item {
        serde_json::from_value(serde_json::json!({"id": id, "camera": cam, "capture_dt": dt})).unwrap()
    }

    #[test]
    fn finds_runs() {
        let items = vec![
            it("a", "A7", "2026:12:05 20:00:05"),
            it("b", "A7", "2026:12:05 20:00:04"),
            it("c", "A7", "2026:12:05 20:00:04"),
            it("d", "A7", "2026:12:05 20:00:03"),
            it("e", "A7", "2026:12:05 19:59:00"),
            it("f", "A7", "2026:12:05 19:58:59"),
            it("g", "X", "2026:12:05 19:58:58"),
        ];
        let view: Vec<usize> = (0..items.len()).collect();
        assert_eq!(bursts(&items, &view), vec![0..4]);
        // two frames are not a burst; another camera breaks a run
        assert!(bursts(&items, &[4, 5, 6]).is_empty());
    }
}
