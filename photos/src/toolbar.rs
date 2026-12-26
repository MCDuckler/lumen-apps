//! The toolbar, with fixed slots so nothing moves when the view changes:
//!
//! ```text
//! [sidebar] title / subtitle ……… [search] [Years·Months·All] [View ▾] [Import] [Share] [⋯]
//! ```
//! The level control is shown in the Library only. Layout, library scope, ratings on tiles
//! and zoom moved into the View menu (they are view settings, not navigation), and every
//! command is in the ⋯ app menu (Lumen has no app menus in its menu bar yet).

use crate::{
    albums::AlbumSort,
    commands::{self, COMMANDS, GROUPS},
    layout::Arrange,
    library::{Scope, Source},
    sidebar::group,
    Level, Photos, Status,
};
use gpui::{div, prelude::*, px, rgb, Context, MouseButton, Window};
use lumen_ui::{
    chrome,
    controls::{capsule, capsule_button, tip},
    menu::Item as MenuItem,
    theme::*,
};

impl Photos {
    pub fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let level = match self.level {
            Level::Years => 0,
            Level::Months => 1,
            Level::All => 2,
        };
        let mut tb = chrome::toolbar();
        if !self.sidebar_shown() {
            tb = tb.child(div().pl(px(8.)).pr(px(4.)).child(chrome::traffic_lights(window)));
        }
        tb = tb
            .child(
                capsule("sidebar-toggle").child(
                    capsule_button("sidebar-btn", "sidebar-show", true, false)
                        .tooltip(tip(commands::tip_text(&crate::ToggleSidebar)))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                ),
            )
            .child({
                let (back, forward) = self.can_go();
                capsule("history")
                    .child(
                        capsule_button("back-btn", "go-previous", back, false)
                            .tooltip(tip(commands::tip_text(&crate::GoBack)))
                            .on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(crate::GoBack), cx))),
                    )
                    .child(
                        capsule_button("forward-btn", "go-next", forward, false)
                            .tooltip(tip(commands::tip_text(&crate::GoForward)))
                            .on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(crate::GoForward), cx))),
                    )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_shrink(1.)
                    .child(chrome::title(self.place_name()).truncate())
                    .child(div().text_size(px(11.)).text_color(rgb(pal().text_dim)).truncate().child(self.subtitle())),
            )
            .children(self.activity_el(window, cx))
            .child(div().flex_1());
        tb = match self.search_field() {
            Some(f) => tb.child(f),
            None => tb.child(
                capsule("search").child(
                    capsule_button("search-btn", "edit-find", true, false)
                        .tooltip(tip(commands::tip_text(&crate::Search)))
                        .on_click(cx.listener(|this, _, w, cx| this.open_search(w, cx))),
                ),
            ),
        };
        if self.in_albums() {
            let on = AlbumSort::ALL.iter().position(|s| *s == self.albums.sort).unwrap_or(0);
            tb = tb.child(lumen_ui::controls::segmented_text(
                "albums-sort",
                &["Newest", "Name", "Size"],
                66.,
                on,
                {
                    let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| this.set_album_sort(AlbumSort::ALL[*i], cx));
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ));
            let live = self.albums.only_live;
            tb = tb
                .child(capsule("albums-live").child(capsule_button("albums-live-btn", "globe", true, live).tooltip(tip(if live { "Show All Albums" } else { "Only Published" })).on_click(cx.listener(|this, _, _, cx| this.toggle_live_albums(cx)))))
                .child(capsule("albums-new").child(capsule_button("albums-new-btn", "list-add", true, false).tooltip(tip("New Album")).on_click(cx.listener(|this, _, _, cx| this.start_new_album(cx)))));
        }
        if let Scope::Album(_) = self.scope {
            let on = self.board_active() as usize;
            tb = tb.child(lumen_ui::controls::segmented_text(
                "album-mode",
                &["Grid", "Board"],
                58.,
                on,
                {
                    let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| {
                        if (*i == 1) != this.board_active() {
                            this.toggle_album_board(cx);
                        }
                    });
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ));
        }
        if self.scope == Scope::Library {
            tb = tb.child(lumen_ui::controls::segmented_text(
                "level",
                &["Years", "Months", "All Photos"],
                78.,
                level,
                {
                    let l = cx.listener(|this: &mut Photos, i: &usize, _, cx| this.set_level([Level::Years, Level::Months, Level::All][*i], cx));
                    move |i, w: &mut Window, cx: &mut gpui::App| l(&i, w, cx)
                },
                window,
            ));
        }
        tb.child(
            capsule("view-menu").child(
                capsule_button("view-btn", "view-grid", true, false)
                    .tooltip(tip("View Options"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.view_menu(ev.position, w, cx)
                    })),
            ),
        )
        .child(
            capsule("import").child(
                capsule_button("import-btn", "folder-download", true, false)
                    .tooltip(tip("Import"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.import_menu(ev.position, w, cx)
                    })),
            ),
        )
        // nothing to share on the Albums page
        .when(!self.in_albums(), |d| d.child(
            capsule("share").child(
                capsule_button("share-btn", "document-send", !self.sel.is_empty() || self.viewer.is_some(), false)
                    .tooltip(tip("Share"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.share_menu(ev.position, w, cx)
                    })),
            ),
        ))
        .child(
            capsule("app-menu").child(
                capsule_button("app-btn", "view-more-horizontal", true, false)
                    .tooltip(tip("All Commands"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.app_menu(ev.position, w, cx)
                    })),
            ),
        )
    }

    /// Layout, library scope, ratings, zoom, sidebar.
    pub fn view_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        if self.board_active() {
            items.extend(self.board_menu_items());
            items.extend([MenuItem::Separator, commands::item(crate::ToggleRatings).checked(self.show_ratings), commands::item(crate::ToggleSidebar).checked(self.sidebar_shown()), commands::item(crate::ShowShortcuts)]);
            return lumen_ui::menu::open(window, at, items, cx);
        }
        if self.in_albums() {
            items.extend([
                commands::item(crate::AlbumsByRecent).checked(self.albums.sort == AlbumSort::Recent),
                commands::item(crate::AlbumsByName).checked(self.albums.sort == AlbumSort::Name),
                commands::item(crate::AlbumsBySize).checked(self.albums.sort == AlbumSort::Size),
                MenuItem::Separator,
                commands::item(crate::ZoomIn),
                commands::item(crate::ZoomOut),
                MenuItem::Separator,
                commands::item(crate::ToggleSidebar).checked(self.sidebar_shown()),
                commands::item(crate::ShowShortcuts),
            ]);
            return lumen_ui::menu::open(window, at, items, cx);
        }
        if matches!(self.scope, Scope::Album(_)) {
            items.extend([commands::item(crate::ToggleBoard), MenuItem::Separator]);
        }
        if self.scope == Scope::Library {
            items.extend([
                commands::item(crate::LevelYears).checked(self.level == Level::Years),
                commands::item(crate::LevelMonths).checked(self.level == Level::Months),
                commands::item(crate::LevelAll).checked(self.level == Level::All),
                MenuItem::Separator,
            ]);
        }
        let all = self.level == Level::All;
        items.extend([
            commands::item_as("Square Grid", crate::ArrangeSquare).checked(self.arrange == Arrange::Square).enabled(all),
            commands::item_as("Justified Grid", crate::ArrangeJustified).checked(self.arrange == Arrange::Justified).enabled(all),
            MenuItem::Separator,
            commands::item_as("Both Libraries", crate::SourceAll).checked(self.source == Source::All),
            commands::item_as("Camera Library", crate::SourceCamera).checked(self.source == Source::Camera),
            commands::item_as("Pictures Folders", crate::SourcePictures).checked(self.source == Source::Pictures),
            MenuItem::Separator,
        ]);
        items.extend(self.browse_menu_items());
        items.extend([
            MenuItem::Separator,
            commands::item(crate::ToggleRatings).checked(self.show_ratings),
            commands::item(crate::ToggleStacks).checked(self.stack_bursts),
            commands::item(crate::ZoomIn).enabled(all),
            commands::item(crate::ZoomOut).enabled(all),
            MenuItem::Separator,
            commands::item(crate::ToggleSidebar).checked(self.sidebar_shown()),
            commands::item(crate::ShowShortcuts),
        ]);
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// Every listed command, by group (the menu bar's menus, until Lumen has app menus).
    pub fn app_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let items = GROUPS
            .iter()
            .map(|g| {
                let rows = COMMANDS
                    .iter()
                    .filter(|c| c.group == *g)
                    .map(|c| MenuItem::Action {
                        label: c.title.into(),
                        shortcut: c.keys.first().map(|k| commands::key_label(k).into()),
                        action: (c.make)(),
                        enabled: true,
                        checked: false,
                    })
                    .collect();
                MenuItem::sub(*g, rows)
            })
            .collect();
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// What is shown and selected: "2,915 photos · Camera library", "3 of 80 selected".
    pub fn subtitle(&self) -> String {
        if self.in_albums() && self.albums.loaded {
            return self.albums_subtitle();
        }
        if let Some(s) = self.search_subtitle() {
            return s;
        }
        match &self.status {
            Status::Welcome(..) => return "First start".into(),
            Status::Starting => return "Starting the library…".into(),
            Status::Loading(n) => return format!("Loading the library… {}", group(*n)),
            Status::Offline(_) if self.lib.items.is_empty() => return "Offline".into(),
            _ => {}
        }
        if let (Some((done, of)), true) = (self.scanning, self.viewer.is_none()) {
            return format!("Reading folders… {} of {}", group(done as usize), group(of as usize));
        }
        if self.board_active() && self.viewer.is_none() {
            let on = self.view.len();
            let mut s = format!("{} on the board", group(on));
            if !self.sel.is_empty() {
                s = format!("{} of {s} selected", group(self.sel.len()));
            }
            let left = self.board_unplaced().len();
            if left > 0 {
                s.push_str(&format!(" · {} not placed", group(left)));
            }
            if let Scope::Album(a) = self.scope {
                if self.album(a).and_then(|x| x.order_mode.as_deref()) == Some("manual") {
                    s.push_str(" · album in board order");
                }
            }
            return s;
        }
        if let Some(v) = &self.viewer {
            let dims = self.lib.get(&v.id).and_then(|i| Some(format!(" · {} × {}", i.w?, i.h?))).unwrap_or_default();
            return format!("{} of {}{dims}", group(v.pos + 1), group(self.view.len()));
        }
        let n = self.frames_in(0..self.view.len());
        let videos = self.view.iter().filter(|&&i| self.lib.items[i].is_video()).count();
        let what = if videos > 0 && videos < n {
            format!("{} photos, {} videos", group(n - videos), group(videos))
        } else if videos == n && n > 0 {
            format!("{} {}", group(n), if n == 1 { "video" } else { "videos" })
        } else {
            format!("{} {}", group(n), if n == 1 { "photo" } else { "photos" })
        };
        let mut parts = vec![if self.sel.is_empty() {
            what
        } else {
            // the selection outlives filters: what it holds out of view is not acted on
            let shown = self.view.iter().filter(|&&i| self.sel.contains(&self.lib.items[i].id)).count();
            let hidden = self.sel.len() - shown;
            let mut s = format!("{} of {what} selected", group(shown));
            if hidden > 0 {
                s.push_str(&format!(" ({} not shown)", group(hidden)));
            }
            s
        }];
        if let Scope::Album(a) = self.scope {
            if let Some(g) = self.gallery_of(a) {
                parts.push(if g.live < g.total {
                    format!("publishing {} of {}", group(g.live as usize), group(g.total as usize))
                } else {
                    "published".to_string()
                });
            }
        }
        if self.sort != crate::browse::Sort::Newest {
            parts.push(format!("by {}", self.sort.label().to_lowercase()));
        }
        if self.scope != Scope::Deleted {
            match self.source {
                Source::All => {}
                Source::Camera => parts.push("Camera library".into()),
                Source::Pictures => parts.push("Pictures folders".into()),
            }
        }
        if std::env::var_os("LUMEN_PHOTOS_TRACE").is_some() {
            let (imgs, mb) = self.thumbs.stats();
            parts.push(format!("{imgs} thumbs, {mb} MB"));
        }
        parts.join(" · ")
    }
}
