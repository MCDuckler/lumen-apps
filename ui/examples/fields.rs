//! Every kind of text field in one window. `FIELDS_TEST=1` drives it with real key and mouse
//! events, checks what comes out and quits (status 1 when a check failed); `FIELDS_HOLD=N` then
//! keeps the window for N s first (screenshots). Run it in a compositor of its own: it copies.

use gpui::{div, point, prelude::*, px, rgb, App, AsyncWindowContext, ClipboardItem, Context, Entity, Focusable, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, WeakEntity, Window};
use lumen_ui::{input::TextInput, theme::{pal, FONT}};
use std::time::Duration;

const NAMES: [&str; 7] = ["Plain", "Long", "Password", "Search", "First", "Second", "Bare"];

struct Fields {
    all: Vec<Entity<TextInput>>,
}

impl Render for Fields {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Each row at a known place: the test clicks by coordinates.
        div().relative().size_full().bg(rgb(pal().window_bg)).text_color(rgb(pal().text)).font_family(FONT).children(self.all.iter().enumerate().map(|(i, f)| {
            div()
                .absolute()
                .top(px(40. + 40. * i as f32))
                .left(px(20.))
                .flex()
                .items_center()
                .child(div().w(px(80.)).text_size(px(12.)).text_color(rgb(pal().text_dim)).child(NAMES[i]))
                .child(div().w(px(200.)).child(f.clone()))
        }))
    }
}

struct Test {
    view: WeakEntity<Fields>,
    failed: u32,
}

impl Test {
    async fn rest(&self, cx: &mut AsyncWindowContext) {
        cx.background_executor().timer(Duration::from_millis(60)).await;
    }

    async fn keys(&self, keys: &'static str, cx: &mut AsyncWindowContext) {
        for k in keys.split(' ') {
            let mut k = Keystroke::parse(k).unwrap();
            if k.key.chars().count() == 1 && !k.modifiers.modified() {
                k.key_char = Some(k.key.clone());
            }
            let _ = cx.update(|w, cx| w.dispatch_keystroke(k, cx));
        }
        self.rest(cx).await;
    }

    async fn event(&self, ev: PlatformInput, cx: &mut AsyncWindowContext) {
        let _ = cx.update(|w, cx| w.dispatch_event(ev, cx));
        self.rest(cx).await;
    }

    async fn down(&self, button: MouseButton, row: usize, x: f32, count: usize, cx: &mut AsyncWindowContext) {
        let position = point(px(x), px(51. + 40. * row as f32));
        self.event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }), cx).await;
        self.event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers: Modifiers::default(), click_count: count, first_mouse: false }), cx).await;
    }

    async fn drag(&self, x: f32, y: f32, cx: &mut AsyncWindowContext) {
        self.event(PlatformInput::MouseMove(MouseMoveEvent { position: point(px(x), px(y)), pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() }), cx).await;
    }

    async fn up(&self, x: f32, y: f32, cx: &mut AsyncWindowContext) {
        self.event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: point(px(x), px(y)), modifiers: Modifiers::default(), click_count: 1 }), cx).await;
    }

    async fn click(&self, row: usize, x: f32, count: usize, cx: &mut AsyncWindowContext) {
        self.down(MouseButton::Left, row, x, count, cx).await;
        self.up(x, 51. + 40. * row as f32, cx).await;
    }

    fn set(&self, row: usize, text: &str, cx: &mut AsyncWindowContext) {
        let text = text.to_string();
        let _ = self.view.update_in(cx, |v, w, cx| {
            v.all[row].update(cx, |t, cx| t.set_text(text, cx));
            w.focus(&v.all[row].focus_handle(cx), cx);
        });
    }

    fn check(&mut self, what: &str, got: String, want: &str) {
        let ok = got == want;
        println!("{} {what}: {got:?}{}", if ok { "ok  " } else { "FAIL" }, if ok { String::new() } else { format!(", not {want:?}") });
        self.failed += !ok as u32;
    }

    fn text(&self, row: usize, cx: &mut AsyncWindowContext) -> String {
        self.view.update(cx, |v, cx| v.all[row].read(cx).text().to_string()).unwrap()
    }

    /// Copies the selection and tells what it was.
    async fn copied(&self, cx: &mut AsyncWindowContext) -> String {
        let _ = cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("-".into())));
        self.keys("ctrl-c", cx).await;
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default()).unwrap()
    }

    fn focused(&self, cx: &mut AsyncWindowContext) -> String {
        self.view.update_in(cx, |v, w, cx| v.all.iter().position(|f| f.focus_handle(cx).is_focused(w)).map_or("none", |i| NAMES[i]).to_string()).unwrap()
    }

    async fn run(&mut self, cx: &mut AsyncWindowContext) {
        cx.background_executor().timer(Duration::from_millis(700)).await;
        // Words, undo, redo
        self.set(0, "", cx);
        self.keys("o n e space t w o", cx).await;
        self.check("typing", self.text(0, cx), "one two");
        self.keys("ctrl-z", cx).await;
        self.check("undo takes a word", self.text(0, cx), "one ");
        self.keys("ctrl-shift-z ctrl-left", cx).await;
        self.keys("X", cx).await;
        self.check("ctrl-left", self.text(0, cx), "one Xtwo");
        self.keys("ctrl-backspace", cx).await;
        self.check("ctrl-backspace", self.text(0, cx), "one two");
        self.keys("ctrl-delete", cx).await;
        self.check("ctrl-delete", self.text(0, cx), "one ");
        self.set(0, "alpha beta.txt", cx);
        self.keys("home ctrl-shift-right", cx).await;
        let c = self.copied(cx).await;
        self.check("ctrl-shift-right", c, "alpha");
        self.keys("right shift-end", cx).await;
        let c = self.copied(cx).await;
        self.check("shift-end", c, " beta.txt");
        self.keys("shift-home", cx).await;
        let c = self.copied(cx).await;
        self.check("shift-home keeps the anchor", c, "alpha");
        // The mouse
        self.click(0, 110., 1, cx).await;
        self.click(0, 110., 2, cx).await;
        let c = self.copied(cx).await;
        self.check("double click", c, "alpha");
        self.click(0, 110., 3, cx).await;
        let c = self.copied(cx).await;
        self.check("triple click", c, "alpha beta.txt");
        self.down(MouseButton::Left, 0, 108., 1, cx).await;
        self.drag(125., 20., cx).await;
        self.drag(290., 5., cx).await;
        self.up(290., 5., cx).await;
        let c = self.copied(cx).await;
        self.check("a drag above the field", c, "alpha beta.txt");
        // Pasting
        let _ = cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb\tc\n".into())));
        self.set(0, "", cx);
        self.keys("shift-insert", cx).await;
        self.check("pasted on one line", self.text(0, cx), "a b c");
        // Long text: a click at the right edge must land at the end, i.e. it scrolled there
        self.set(1, "The quick brown fox jumps over the lazy dog again and again END", cx);
        self.rest(cx).await;
        self.click(1, 292., 2, cx).await;
        let c = self.copied(cx).await;
        self.check("long text scrolls to the caret", c, "END");
        self.keys("home", cx).await;
        self.down(MouseButton::Left, 1, 108., 1, cx).await;
        self.drag(330., 91., cx).await;
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        self.up(330., 91., cx).await;
        let c = self.copied(cx).await;
        self.check("held past the edge it scrolls on", c.ends_with("END").to_string(), "true");
        // Passwords
        self.set(2, "", cx);
        self.keys("p ü ß w", cx).await;
        self.keys("ctrl-a", cx).await;
        let c = self.copied(cx).await;
        self.check("a password is not copied", c, "-");
        self.keys("ctrl-x", cx).await;
        self.check("nor cut", self.text(2, cx), "püßw");
        self.keys("end left backspace", cx).await;
        self.check("editing dots", self.text(2, cx), "püw");
        self.click(2, 290., 1, cx).await;
        self.keys("ctrl-a", cx).await;
        let c = self.copied(cx).await;
        self.check("a shown password neither", c, "-");
        // The clear button
        self.set(3, "find me", cx);
        self.rest(cx).await;
        self.click(3, 290., 1, cx).await;
        self.check("clear button", self.text(3, cx), "");
        self.keys("ctrl-z", cx).await;
        self.check("clearing undone", self.text(3, cx), "find me");
        // Tab
        self.set(4, "one", cx);
        self.keys("tab", cx).await;
        self.check("tab", self.focused(cx), "Second");
        self.keys("x", cx).await;
        self.check("tab selects the text", self.text(5, cx), "x");
        self.keys("shift-tab", cx).await;
        self.check("shift-tab", self.focused(cx), "First");
        self.set(0, "stay", cx);
        self.keys("tab", cx).await;
        self.check("no tab from other fields", self.focused(cx), "Plain");
    }
}

fn main() {
    lumen_ui::app::application().run(|cx: &mut App| {
        lumen_ui::app::init(cx);
        lumen_ui::input::bind_keys(cx);
        lumen_ui::menu::bind_keys(cx);
        cx.open_window(lumen_ui::app::window_options("dev.lumen.Fields", 380., 340., cx), |window, cx| {
            let view = cx.new(|cx| Fields {
                all: vec![
                    cx.new(|cx| TextInput::new("Plain text", "Name", cx)),
                    cx.new(|cx| TextInput::new("Some text that is longer than its field, so it scrolls", "", cx)),
                    cx.new(|cx| TextInput::new("pässword", "Password", cx).secret()),
                    cx.new(|cx| TextInput::new("query", "Search", cx).search()),
                    cx.new(|cx| TextInput::new("one", "First", cx).tab()),
                    cx.new(|cx| TextInput::new("two", "Second", cx).tab()),
                    cx.new(|cx| TextInput::new("", "Search with a hint longer than the field is", cx).bare()),
                ],
            });
            // The caret at the end, blinking.
            view.read(cx).all[0].clone().update(cx, |t, cx| t.select(10..10, cx));
            window.focus(&view.read(cx).all[0].focus_handle(cx), cx);
            if std::env::var_os("FIELDS_TEST").is_some() {
                let mut t = Test { view: view.downgrade(), failed: 0 };
                window
                    .spawn(cx, async move |cx| {
                        t.run(cx).await;
                        println!("{} failed", t.failed);
                        // For a picture: a selection in the long field, or a menu (FIELDS_MENU).
                        t.set(1, "The quick brown fox jumps over the lazy dog END", cx);
                        t.rest(cx).await;
                        if std::env::var_os("FIELDS_MENU").is_some() {
                            t.click(1, 200., 2, cx).await;
                            t.down(MouseButton::Right, 1, 200., 1, cx).await;
                        }
                        let hold = std::env::var("FIELDS_HOLD").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                        cx.background_executor().timer(Duration::from_secs(hold)).await;
                        std::process::exit((t.failed > 0) as i32);
                    })
                    .detach();
            }
            view
        })
        .detach();
        cx.activate(true);
    });
}
