//! Drag and drop inside the window: the selection onto folders, sidebar places or the open
//! folder's empty space (move; Ctrl held = copy; onto Trash = move to the Trash). Files dropped
//! from other apps are copied.

use crate::{icons, model, ops, plural, Files};
use gpui::{div, img, prelude::*, px, rgb, rgba, App, Context, ExternalPaths, Pixels, Point, Render, WeakEntity, Window};
use lumen_ui::theme::*;
use std::{cell::RefCell, path::{Path, PathBuf}};

/// What is being dragged. Built at render time per item; the paths are taken when the drag
/// starts (the selection then, or just the item if it was not selected).
pub struct Dragged {
    pub source: WeakEntity<Files>,
    pub index: usize,
    pub paths: RefCell<Vec<PathBuf>>,
}

impl Dragged {
    pub fn new(source: WeakEntity<Files>, index: usize) -> Dragged {
        Dragged { source, index, paths: RefCell::new(Vec::new()) }
    }

    /// The drag preview (called once, as the drag starts).
    pub fn start(&self, _: Point<Pixels>, _: &mut Window, cx: &mut App) -> gpui::Entity<DragPreview> {
        let (paths, icon) = self
            .source
            .upgrade()
            .map(|f| {
                let f = f.read(cx);
                let paths = f.drag_paths(self.index);
                let icon = f.entries.get(self.index).and_then(|e| icons::for_entry(e, 32));
                (paths, icon)
            })
            .unwrap_or_default();
        let label = match paths.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            many => format!("{} items", many.len()),
        };
        *self.paths.borrow_mut() = paths;
        cx.new(|_| DragPreview { icon, label })
    }
}

pub struct DragPreview {
    icon: Option<PathBuf>,
    label: String,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(8.))
            .bg(rgba(0x2c2c2ee6))
            .border_1()
            .border_color(rgba(HAIRLINE))
            .shadow_md()
            .font_family(FONT)
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .when_some(self.icon.clone(), |d, i| d.child(img(i).size(px(20.))))
            .child(self.label.clone())
    }
}

impl Files {
    /// What dragging entry `i` carries: the selection if `i` is in it, else just `i`.
    pub fn drag_paths(&self, i: usize) -> Vec<PathBuf> {
        if self.sel.contains(i) {
            self.selected_paths()
        } else {
            self.entries.get(i).map(|e| vec![e.path.clone()]).unwrap_or_default()
        }
    }

    /// Items dropped onto folder `target` (from this window or another).
    pub fn drop_paths(&mut self, target: PathBuf, paths: Vec<PathBuf>, copy: bool, cx: &mut Context<Self>) {
        // Onto itself, into its own subtree, or a move to where it already is: nothing to do.
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !target.starts_with(p) && (copy || p.parent() != Some(target.as_path())))
            .collect();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        if target == model::trash_dir() {
            self.run_op(format!("Moving {n} item{} to the Trash…", plural(n)), move || ops::trash(&paths).map(|_| Vec::new()), cx);
            return;
        }
        let verb = if copy { "Copying" } else { "Moving" };
        let into = crate::view::folder_name(&target);
        self.run_op(format!("{verb} {n} item{} to “{into}”…", plural(n)), move || ops::transfer(&paths, &target, !copy), cx);
    }

    pub fn on_drop_internal(&mut self, target: PathBuf, d: &Dragged, window: &Window, cx: &mut Context<Self>) {
        let copy = window.modifiers().control;
        let paths = d.paths.borrow().clone();
        self.drop_paths(target, paths, copy, cx);
    }

    pub fn on_drop_external(&mut self, target: PathBuf, d: &ExternalPaths, cx: &mut Context<Self>) {
        self.drop_paths(target, d.paths().to_vec(), true, cx);
    }
}

/// Whether `target` can take a drop (folders only; not the folder being dragged).
pub fn is_target(target: &Path, d: &dyn std::any::Any) -> bool {
    match d.downcast_ref::<Dragged>() {
        Some(d) => !d.paths.borrow().iter().any(|p| target.starts_with(p)),
        None => true,
    }
}
