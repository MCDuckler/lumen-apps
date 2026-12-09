//! Files on the clipboard, the way other apps expect them. GPUI's Wayland clipboard offers
//! text only; copying files needs `text/uri-list` and `x-special/gnome-copied-files` (file
//! managers, browsers, chat apps), shell-quoted paths as text (terminals) and, for one image,
//! the image itself (`image/png` and its own type: pasting into chats, browsers, and terminal
//! programs that read images with wl-paste).
//!
//! It runs its own wl_data_device on a second connection sharing GPUI's wl_display, its queue
//! dispatched on a thread of its own: paste requests are answered even while GPUI's thread is
//! blocked reading this very selection (a field in the same app pasting).

use gpui::Window;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::{
    io::Write,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use wayland_backend::client::Backend;
use wayland_client::{
    event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::WlDataOffer,
        wl_data_source::{self, WlDataSource},
        wl_registry,
        wl_seat::WlSeat,
    },
    Connection, Dispatch, Proxy, QueueHandle,
};

/// One offered type and how to produce it.
#[derive(Clone)]
enum Payload {
    Bytes(Arc<Vec<u8>>),
    /// The file's own bytes (an image in its own format).
    File(PathBuf),
    /// The image converted to PNG on request.
    Png(PathBuf),
}

type Content = Arc<Vec<(String, Payload)>>;

struct Bridge {
    conn: Connection,
    qh: QueueHandle<State>,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    current: Mutex<Option<WlDataSource>>,
}

static BRIDGE: OnceLock<Option<Bridge>> = OnceLock::new();
/// Whether the selection is still ours (cleared when another app copies something).
static OWNED: AtomicBool = AtomicBool::new(false);

/// Puts `paths` on the clipboard as files (`cut`: a move, for file managers that honour it).
/// False when there is no Wayland clipboard to use.
pub fn copy_files(window: &Window, paths: &[PathBuf], cut: bool) -> bool {
    let Some(b) = BRIDGE.get_or_init(|| connect(window)).as_ref() else { return false };
    let content = Arc::new(build(paths, cut));
    let source = b.manager.create_data_source(&b.qh, content.clone());
    for (mime, _) in content.iter() {
        source.offer(mime.clone());
    }
    // Lumen asks for keyboard focus, not a serial; 0 is what we have here.
    b.device.set_selection(Some(&source), 0);
    if let Some(old) = b.current.lock().unwrap().replace(source) {
        old.destroy();
    }
    OWNED.store(true, Ordering::SeqCst);
    let _ = b.conn.flush();
    true
}

/// Whether the clipboard still holds what [`copy_files`] put there last.
pub fn owns() -> bool {
    OWNED.load(Ordering::SeqCst)
}

fn build(paths: &[PathBuf], cut: bool) -> Vec<(String, Payload)> {
    let bytes = |s: String| Payload::Bytes(Arc::new(s.into_bytes()));
    let uris: Vec<String> = paths.iter().map(|p| file_uri(p)).collect();
    let mut v = vec![
        ("x-special/gnome-copied-files".to_string(), bytes(format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n")))),
        ("text/uri-list".to_string(), bytes(uris.iter().map(|u| format!("{u}\r\n")).collect())),
    ];
    if cut {
        v.push(("application/x-kde-cutselection".into(), bytes("1".into())));
    }
    if let [one] = paths {
        if let Some(mime) = image_mime(one) {
            if mime != "image/png" && mime != "image/svg+xml" {
                v.push(("image/png".into(), Payload::Png(one.clone())));
            }
            v.push((mime.into(), Payload::File(one.clone())));
        }
    }
    let text = paths.iter().map(|p| shell_quote(&p.to_string_lossy())).collect::<Vec<_>>().join(" ");
    for t in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"] {
        v.push((t.into(), bytes(text.clone())));
    }
    v
}

fn image_mime(p: &Path) -> Option<&'static str> {
    let ext = p.extension()?.to_string_lossy().to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

/// A path as a shell word: bare when safe, else in single quotes.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "/._-+,:@%=".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// file:// URI, percent-encoded as GLib does.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

fn connect(window: &Window) -> Option<Bridge> {
    let RawDisplayHandle::Wayland(d) = HasDisplayHandle::display_handle(window).ok()?.as_raw() else {
        return None;
    };
    // Safety: GPUI owns the wl_display for the life of the app, which this static lives in.
    let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
    let qh = queue.handle();
    let manager: WlDataDeviceManager = globals.bind(&qh, 1..=3, ()).ok()?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ()).ok()?;
    let device = manager.get_data_device(&seat, &qh, ());
    let _ = conn.flush();
    std::thread::Builder::new()
        .name("lumen-clipboard".into())
        .spawn(move || {
            let mut state = State;
            while queue.blocking_dispatch(&mut state).is_ok() {}
        })
        .ok()?;
    Some(Bridge { conn, qh, manager, device, current: Mutex::new(None) })
}

fn send(payload: &Payload, fd: OwnedFd) {
    let data: Option<Arc<Vec<u8>>> = match payload {
        Payload::Bytes(b) => Some(b.clone()),
        Payload::File(p) => std::fs::read(p).ok().map(Arc::new),
        Payload::Png(p) => image::open(p).ok().and_then(|img| {
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).ok()?;
            Some(Arc::new(out.into_inner()))
        }),
    };
    if let Some(data) = data {
        // Errors (the reader gave up) are the reader's business.
        let _ = std::fs::File::from(fd).write_all(&data);
    }
}

struct State;

impl Dispatch<WlDataSource, Content> for State {
    fn event(_: &mut Self, source: &WlDataSource, event: wl_data_source::Event, content: &Content, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if let Some((_, p)) = content.iter().find(|(m, _)| *m == mime_type) {
                    let p = p.clone();
                    // Big images convert off the dispatch thread.
                    std::thread::spawn(move || send(&p, fd));
                }
            }
            wl_data_source::Event::Cancelled => {
                OWNED.store(false, Ordering::SeqCst);
                source.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(_: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // Offers made to this device (selections, drags over our windows) are GPUI's to use
        // through its own device: drop ours.
        match event {
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            wl_data_device::Event::Enter { id: Some(offer), .. } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(_: &mut Self, _: &WlDataOffer, _: <WlDataOffer as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(_: &mut Self, _: &WlDataDeviceManager, _: <WlDataDeviceManager as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/home/a/b.png"), "/home/a/b.png");
        assert_eq!(shell_quote("/home/a/My Photo.png"), "'/home/a/My Photo.png'");
        assert_eq!(shell_quote("/x/it's"), r"'/x/it'\''s'");
    }

    #[test]
    fn offers_for_one_jpeg() {
        let v = build(&[PathBuf::from("/p/a b.jpg")], false);
        let mimes: Vec<&str> = v.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(&mimes[..4], ["x-special/gnome-copied-files", "text/uri-list", "image/png", "image/jpeg"]);
        let Payload::Bytes(b) = &v[0].1 else { panic!() };
        assert_eq!(std::str::from_utf8(b).unwrap(), "copy\nfile:///p/a%20b.jpg");
    }
}
