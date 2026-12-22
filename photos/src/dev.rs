//! Driving the app from a script, for checking changes in the real window: the Lumen
//! compositor has no virtual keyboard or pointer, so the app feeds the events to its own
//! window. Only active when `P3K_DEV_SCRIPT` is set.
//!
//! Steps, separated by `;`:
//! - `wait:MS` pause
//! - `key:KEYS` a keystroke as in the keymap (`ctrl-a`, `shift-down`, `escape`)
//! - `click:X,Y` / `ctrl+click:X,Y` / `shift+click:X,Y` left click at window coords
//! - `drag:X1,Y1,X2,Y2[,STEPS]` press and move in steps, still pressed (modifiers as for
//!   click); `release:X,Y` lets go, so a `shot` can catch the drag in between
//! - `move:X,Y` pointer move (hover)
//! - `shot:NAME` full-screen screenshot to `$P3K_DEV_SHOTS/NAME.png` (grim)
//! - `action:photos::Name` dispatches an action by name
//! - `quit`
//!
//! Coordinates may name grid tiles instead: `@tN` = tile N's centre, `@cN` = its check circle
//! (positions in the current view), so a script does not depend on where the window sits.

use crate::Photos;
use gpui::{point, px, Context, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Window};
use std::time::Duration;

fn mods(s: &str) -> (Modifiers, &str) {
    let mut m = Modifiers::default();
    let mut rest = s;
    while let Some((head, tail)) = rest.split_once('+') {
        match head {
            "ctrl" => m.control = true,
            "shift" => m.shift = true,
            "alt" => m.alt = true,
            _ => break,
        }
        rest = tail;
    }
    (m, rest)
}

fn nums(s: &str) -> Vec<f32> {
    s.split(',').filter_map(|v| v.trim().parse().ok()).collect()
}

fn mouse(window: &mut Window, cx: &mut gpui::App, ev: PlatformInput) {
    window.dispatch_event(ev, cx);
    window.refresh();
}

impl Photos {
    /// Window coords of grid tile `pos`: its check circle, or its centre.
    fn dev_point(&self, pos: usize, check: bool) -> Option<(f32, f32)> {
        let r = self.layout.rect(pos)?;
        let vp = self.viewport.get();
        let (x, y) = (r.x + vp.x, r.y - self.scroll_y() + vp.y);
        Some(if check { (x + 17.0, y + 17.0) } else { (x + r.w / 2.0, y + r.h / 2.0) })
    }

    /// Space: auto-repeats are swallowed (they would toggle the viewer), and a press in the
    /// grid starts a loupe that the release ends when held long.
    pub fn watch_keys(&mut self, cx: &mut Context<Self>) {
        if self.keys_sub.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        self.keys_sub = Some(cx.intercept_keystrokes(move |ev, window, cx| {
            let k = &ev.keystroke;
            if k.key != "space" || k.modifiers.modified() {
                return;
            }
            let _ = weak.update(cx, |t, cx| {
                if t.typing(window, cx) {
                    return;
                }
                let now = std::time::Instant::now();
                // still down (a repeat), unless its release got lost long ago
                if t.space_down.is_some_and(|d| now.duration_since(d) < Duration::from_millis(1500)) {
                    t.space_down = Some(now);
                    cx.stop_propagation();
                    return;
                }
                t.space_down = Some(now);
                t.space_peek = (!t.viewer_open() && !t.editing() && !t.comparing()).then_some(now);
            });
        }));
    }

    pub fn run_dev_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(script) = std::env::var("P3K_DEV_SCRIPT") else { return };
        if self.dev_started {
            return;
        }
        self.dev_started = true;
        let steps: Vec<String> = script.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        cx.spawn_in(window, async move |_this, cx| {
            for step in steps {
                let (verb, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
                let (m, verb) = mods(verb);
                match verb {
                    "wait" => {
                        cx.background_executor().timer(Duration::from_millis(arg.parse().unwrap_or(500))).await;
                        continue;
                    }
                    "shot" => {
                        let dir = std::env::var("P3K_DEV_SHOTS").unwrap_or_else(|_| "/tmp".into());
                        let path = format!("{dir}/{arg}.png");
                        // P3K_DEV_SHOT_CMD: a capture command given the path (e.g. one that grabs only
                        // this window); plain grim takes the whole screen
                        let _ = cx
                            .background_executor()
                            .spawn(async move {
                                match std::env::var("P3K_DEV_SHOT_CMD") {
                                    Ok(c) => std::process::Command::new(c).arg(path).status(),
                                    Err(_) => std::process::Command::new("grim").arg(path).status(),
                                }
                            })
                            .await;
                        continue;
                    }
                    // "stockcmp" toggles the stock comparison, "stockcmp:STOCK" adds/removes a stock,
                    // "stockcmp:@N" clicks the Nth print
                    "stockcmp" => {
                        let a = arg.to_string();
                        let _ = _this.update(cx, |t, cx| {
                            if a.is_empty() {
                                t.toggle_stock_compare(cx)
                            } else if let Some(n) = a.strip_prefix('@') {
                                let s = t.stock_cmp.as_ref().and_then(|c| c.stocks.get(n.parse::<usize>().unwrap_or(0)).cloned());
                                if let Some(s) = s {
                                    t.stock_compare_pick(s, cx)
                                }
                            } else {
                                t.stock_compare_toggle(&a, cx)
                            }
                        });
                        continue;
                    }
                    // "scope:album:ID" / "scope:board:ID" / "scope:library" go there
                    "scope" => {
                        let a = arg.to_string();
                        let _ = _this.update(cx, |t, cx| {
                            let mut it = a.split(':');
                            let s = match (it.next(), it.next().and_then(|n| n.parse::<i64>().ok())) {
                                (Some("album"), Some(id)) => crate::library::Scope::Album(id),
                                (Some("board"), Some(id)) => crate::library::Scope::Board(id),
                                (Some("albums"), _) => crate::library::Scope::Albums,
                                _ => crate::library::Scope::Library,
                            };
                            t.set_scope(s, cx);
                        });
                        continue;
                    }
                    // "board:NAME" runs a board command (toggle, fit, placeall, sort0…3, arrange0…4,
                    // order, frames2albums, tray, minimap, selectall, delete, group, undo)
                    "board" => {
                        let a = arg.to_string();
                        let _ = _this.update(cx, |t, cx| t.dev_board(&a, cx));
                        continue;
                    }
                    // "retry" presses the notice's Retry button
                    "retry" => {
                        let _ = _this.update(cx, |t, cx| t.retry_notice(cx));
                        continue;
                    }
                    // "filter:fav" toggles the Favourites filter
                    "filter" => {
                        let a = arg.to_string();
                        let _ = _this.update(cx, |t, cx| {
                            if a == "fav" {
                                t.filter.favorites = !t.filter.favorites;
                                t.view_dirty = true;
                                cx.notify();
                            }
                        });
                        continue;
                    }
                    // "keydown:space,REPEATS" presses (and auto-repeats) a key, "keyup:space" releases it
                    "keydown" | "keyup" => {
                        let (k, n) = arg.split_once(',').unwrap_or((arg, "0"));
                        let repeats = n.trim().parse::<u32>().unwrap_or(0);
                        let k: &'static str = Box::leak(k.to_string().into_boxed_str());
                        let Ok(ks) = Keystroke::parse(k) else { continue };
                        if verb == "keyup" {
                            let _ = cx.update(move |window, cx| {
                                window.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: ks }), cx);
                            });
                            continue;
                        }
                        for i in 0..=repeats {
                            if i > 0 {
                                cx.background_executor().timer(Duration::from_millis(60)).await;
                            }
                            let k1 = ks.clone();
                            let _ = cx.update(move |window, cx| {
                                window.dispatch_event(PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke: k1, is_held: i > 0, prefer_character_input: false }), cx);
                            });
                        }
                        continue;
                    }
                    _ => {}
                }
                // resolve @tN / @cN into window coordinates
                let arg = if arg.contains('@') {
                    let parts: Vec<String> = arg.split(',').map(str::to_string).collect();
                    let mut out = Vec::new();
                    for p in parts {
                        let p = p.trim().to_string();
                        if let Some(rest) = p.strip_prefix('@') {
                            let (which, n) = rest.split_at(1);
                            let pos: usize = n.parse().unwrap_or(0);
                            let pt = _this.update(cx, |t, _| t.dev_point(pos, which == "c")).ok().flatten();
                            match pt {
                                Some((x, y)) => {
                                    out.push(format!("{x}"));
                                    out.push(format!("{y}"));
                                }
                                None => eprintln!("dev script: no tile {pos}"),
                            }
                        } else {
                            out.push(p);
                        }
                    }
                    out.join(",")
                } else {
                    arg.to_string()
                };
                let verb = verb.to_string();
                let r = cx.update(move |window, cx| match verb.as_str() {
                    "key" => {
                        let k: &'static str = Box::leak(arg.into_boxed_str());
                        if let Ok(k) = Keystroke::parse(k) {
                            window.dispatch_keystroke(k, cx);
                        }
                    }
                    // the Film menu's actions: "film:kodak_ektar_100", "film:-" removes
                    "film" => {
                        use crate::batch_film::{BatchFilm, FilmChange};
                        let c = if arg == "-" { FilmChange::Remove } else { FilmChange::Stock(arg.clone()) };
                        window.dispatch_action(Box::new(BatchFilm(c)), cx);
                    }
                    "move" => {
                        let n = nums(&arg);
                        if n.len() >= 2 {
                            mouse(window, cx, PlatformInput::MouseMove(MouseMoveEvent { position: point(px(n[0]), px(n[1])), pressed_button: None, modifiers: m }));
                        }
                    }
                    "click" => {
                        let n = nums(&arg);
                        if n.len() >= 2 {
                            let p = point(px(n[0]), px(n[1]));
                            mouse(window, cx, PlatformInput::MouseMove(MouseMoveEvent { position: p, pressed_button: None, modifiers: m }));
                            mouse(window, cx, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: p, modifiers: m, click_count: 1, first_mouse: false }));
                            mouse(window, cx, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: p, modifiers: m, click_count: 1 }));
                        }
                    }
                    "drag" => {
                        let n = nums(&arg);
                        if n.len() >= 4 {
                            let steps = n.get(4).map(|s| *s as usize).unwrap_or(12).max(1);
                            let a = point(px(n[0]), px(n[1]));
                            mouse(window, cx, PlatformInput::MouseMove(MouseMoveEvent { position: a, pressed_button: None, modifiers: m }));
                            mouse(window, cx, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: a, modifiers: m, click_count: 1, first_mouse: false }));
                            for i in 1..=steps {
                                let t = i as f32 / steps as f32;
                                let p = point(px(n[0] + (n[2] - n[0]) * t), px(n[1] + (n[3] - n[1]) * t));
                                mouse(window, cx, PlatformInput::MouseMove(MouseMoveEvent { position: p, pressed_button: Some(MouseButton::Left), modifiers: m }));
                            }
                        }
                    }
                    "release" => {
                        let n = nums(&arg);
                        if n.len() >= 2 {
                            let p = point(px(n[0]), px(n[1]));
                            mouse(window, cx, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: p, modifiers: m, click_count: 1 }));
                        }
                    }
                    "action" => match cx.build_action(&arg, None) {
                        Ok(a) => window.dispatch_action(a, cx),
                        Err(e) => eprintln!("dev script: no action {arg}: {e}"),
                    },
                    "quit" => cx.quit(),
                    other => eprintln!("dev script: unknown step {other:?}"),
                });
                if r.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
        })
        .detach();
    }
}
