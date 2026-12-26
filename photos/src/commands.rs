//! Every command of the app in one table: title, menu group and key bindings. Key bindings,
//! menu rows (with their shortcut text), the app menu and the keyboard shortcuts sheet are all
//! made from it, so a shortcut shown anywhere is the one that works.

use crate::*;
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};
use lumen_ui::menu::Item as MenuItem;
use std::rc::Rc;

pub struct Cmd {
    pub make: fn() -> Box<dyn Action>,
    pub title: &'static str,
    /// Menu / shortcuts-sheet group; "" = not listed (navigation keys).
    pub group: &'static str,
    /// gpui keystrokes, the first is the one shown.
    pub keys: &'static [&'static str],
}

macro_rules! cmd {
    ($a:ident, $title:expr, $group:expr, [$($k:expr),*]) => {
        Cmd { make: || Box::new($a), title: $title, group: $group, keys: &[$($k),*] }
    };
}

pub const GROUPS: &[&str] = &["File", "Edit", "Photo", "View", "Album", "Go"];

pub static COMMANDS: &[Cmd] = &[
    // File
    cmd!(NewAlbum, "New Album with Selection…", "File", ["ctrl-n"]),
    cmd!(NewBoard, "New Board", "File", ["ctrl-alt-n"]),
    cmd!(ExportPhotos, "Export…", "File", ["ctrl-shift-e"]),
    cmd!(ImportCard, "Import from Card…", "File", ["ctrl-alt-i"]),
    cmd!(MakeSlideshow, "Slideshow…", "File", []),
    cmd!(OpenSettings, "Settings…", "File", ["ctrl-,"]),
    cmd!(ShowInFiles, "Show in Files", "File", []),
    cmd!(OpenDefault, "Open in Default App", "File", []),
    cmd!(SetWallpaper, "Set as Wallpaper", "File", []),
    cmd!(Close, "Close Window", "File", ["ctrl-w"]),
    cmd!(Quit, "Quit Photoshopper3000", "File", ["ctrl-q"]),
    // Edit
    cmd!(Undo, "Undo", "Edit", ["ctrl-z"]),
    cmd!(Redo, "Redo", "Edit", ["ctrl-shift-z", "ctrl-y"]),
    cmd!(CopyPhotos, "Copy", "Edit", ["ctrl-c"]),
    cmd!(SelectAll, "Select All", "Edit", ["ctrl-a"]),
    cmd!(InvertSelection, "Invert Selection", "Edit", ["ctrl-shift-i"]),
    cmd!(SelectEdited, "Select Edited", "Edit", []),
    cmd!(SelectUnrated, "Select Unrated", "Edit", []),
    cmd!(SelectFavourites, "Select Favourites", "Edit", []),
    cmd!(SelectRejected, "Select Rejected", "Edit", []),
    cmd!(SelectToStart, "", "", ["shift-home"]),
    cmd!(SelectToEnd, "", "", ["shift-end"]),
    cmd!(GoStart, "", "", ["home"]),
    cmd!(GoEnd, "", "", ["end"]),
    cmd!(PageUp, "", "", ["pageup"]),
    cmd!(PageDown, "", "", ["pagedown"]),
    cmd!(SelectPageUp, "", "", ["shift-pageup"]),
    cmd!(SelectPageDown, "", "", ["shift-pagedown"]),
    cmd!(Deselect, "Deselect / Back", "Edit", ["escape"]),
    cmd!(Search, "Find", "Edit", ["ctrl-f"]),
    cmd!(Keywords, "Keywords…", "Edit", ["ctrl-shift-k"]),
    cmd!(Trash, "Delete", "Edit", ["delete", "ctrl-backspace"]),
    cmd!(TrashForce, "Delete from Library (in an Album)", "Edit", ["shift-delete"]),
    cmd!(Restore, "Recover", "Edit", ["ctrl-r"]),
    // Photo
    cmd!(Open, "Open", "Photo", ["enter", "space"]),
    cmd!(ToggleInfo, "Get Info", "Photo", ["i", "ctrl-i"]),
    cmd!(EditPhoto, "Edit", "Photo", ["e"]),
    cmd!(DenoisePhotos, "Denoise…", "Photo", ["ctrl-shift-n"]),
    cmd!(AdjustDates, "Adjust Date & Time…", "Photo", ["ctrl-shift-d"]),
    cmd!(CropMode, "Crop & Straighten", "Photo", ["c"]),
    cmd!(LooksMode, "Looks & Film", "Photo", ["l"]),
    cmd!(ConvertLutsToFilm, "Convert LUT Looks to Film…", "Photo", []),
    cmd!(UndoFilmConversion, "Undo Film Conversion…", "Photo", []),
    cmd!(CompareEdit, "Show Original While Editing", "Photo", ["m", "\\"]),
    cmd!(SplitEdit, "Before/After Split", "Photo", ["shift-m"]),
    cmd!(Favorite, "Favourite", "Photo", ["."]),
    cmd!(Rate1, "Rate ★", "Photo", ["1"]),
    cmd!(Rate2, "Rate ★★", "Photo", ["2"]),
    cmd!(Rate3, "Rate ★★★", "Photo", ["3"]),
    cmd!(Rate4, "Rate ★★★★", "Photo", ["4"]),
    cmd!(Rate5, "Rate ★★★★★", "Photo", ["5"]),
    cmd!(Rate0, "Clear Rating", "Photo", ["0"]),
    cmd!(Reject, "Reject", "Photo", ["x"]),
    cmd!(Hide, "Hide", "Photo", ["ctrl-l"]),
    cmd!(KeepOnlyInBurst, "Keep Only This in Burst", "Photo", ["ctrl-shift-x"]),
    cmd!(RotateLeft, "Rotate Left", "Photo", ["["]),
    cmd!(RotateRight, "Rotate Right", "Photo", ["]"]),
    cmd!(CopyAdjustments, "Copy Adjustments", "Photo", ["ctrl-shift-c"]),
    cmd!(PasteAdjustments, "Paste Adjustments", "Photo", ["ctrl-shift-v"]),
    // View
    cmd!(LevelYears, "Years", "View", ["ctrl-1"]),
    cmd!(LevelMonths, "Months", "View", ["ctrl-2"]),
    cmd!(LevelAll, "All Photos", "View", ["ctrl-3"]),
    cmd!(ToggleArrange, "Square / Justified Grid", "View", ["ctrl-j"]),
    cmd!(ToggleBoard, "Album as Board", "View", ["ctrl-4"]),
    cmd!(ToggleRatings, "Show Ratings on Tiles", "View", []),
    cmd!(ToggleStacks, "Stack Bursts", "View", []),
    cmd!(ShowActivity, "Background Activity", "View", []),
    cmd!(CycleFrame, "Print Frame: None / Gallery / Darkroom", "View", ["b"]),
    cmd!(ZoomIn, "Zoom In", "View", ["ctrl-=", "ctrl-+"]),
    cmd!(ZoomOut, "Zoom Out", "View", ["ctrl--"]),
    cmd!(ToggleZoom, "Actual Size / Fit (Viewer)", "View", ["z"]),
    cmd!(ToggleStrip, "Filmstrip (Viewer)", "View", ["f"]),
    cmd!(Cull, "Cull", "View", ["ctrl-k"]),
    cmd!(ComparePhotos, "Compare Selected Photos", "View", ["shift-c"]),
    cmd!(ShowSimilar, "Show Similar Photos", "View", ["shift-s"]),
    cmd!(ToggleUnrated, "Only Unrated (Cull)", "View", ["u"]),
    cmd!(ToggleSidebar, "Sidebar", "View", ["ctrl-alt-s"]),
    cmd!(ShowShortcuts, "Keyboard Shortcuts", "View", ["f1", "ctrl-/", "?", "shift-?"]),
    // Album
    cmd!(AddToAlbum, "Add to Album…", "Album", ["ctrl-shift-a"]),
    cmd!(RemoveFromAlbum, "Remove from Album", "Album", []),
    cmd!(RenameAlbum, "Rename Album…", "Album", []),
    cmd!(DeleteAlbum, "Delete Album…", "Album", []),
    cmd!(PublishAlbum, "Publish as Gallery…", "Album", []),
    cmd!(CopyGalleryLink, "Copy Gallery Link", "Album", []),
    cmd!(AirDropGalleryLink, "AirDrop Gallery Link…", "Album", []),
    cmd!(OpenGallery, "Open Gallery", "Album", []),
    cmd!(SyncGallery, "Sync Gallery Now", "Album", []),
    cmd!(GalleryOptions, "Gallery Options…", "Album", []),
    cmd!(GalleryQr, "Show QR Code…", "Album", []),
    cmd!(Unpublish, "Take Gallery Offline…", "Album", []),
    // Go
    cmd!(GoTo, "Go To…", "Go", ["ctrl-p"]),
    cmd!(ShowAlbums, "All Albums", "Go", ["ctrl-5"]),
    cmd!(GoBack, "Back", "Go", ["alt-left"]),
    cmd!(GoForward, "Forward", "Go", ["alt-right"]),
    // The Albums page (in its View menu)
    cmd!(AlbumsByName, "Sort by Name", "", []),
    cmd!(AlbumsByRecent, "Sort by Newest Photo", "", []),
    cmd!(AlbumsBySize, "Sort by Number of Photos", "", []),
    // Navigation (not listed)
    cmd!(Up, "", "", ["up"]),
    cmd!(Down, "", "", ["down"]),
    cmd!(Left, "", "", ["left"]),
    cmd!(Right, "", "", ["right"]),
    cmd!(SelectUp, "", "", ["shift-up"]),
    cmd!(SelectDown, "", "", ["shift-down"]),
    cmd!(SelectLeft, "", "", ["shift-left"]),
    cmd!(SelectRight, "", "", ["shift-right"]),
];

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(Rc::new(KeyBindingContextPredicate::parse("Photos").unwrap()));
    let mut out = Vec::new();
    for c in COMMANDS {
        for k in c.keys {
            // Quit works everywhere, even with a sheet open.
            let context = if c.title == "Quit Photoshopper3000" { None } else { ctx.clone() };
            if let Ok(b) = KeyBinding::load(k, (c.make)(), context, false, None, cx) {
                out.push(b);
            }
        }
    }
    out.push(KeyBinding::new("enter", SheetConfirm, Some("PhotosSheet")));
    out.push(KeyBinding::new("escape", SheetCancel, Some("PhotosSheet")));
    // also while a field has the keyboard, and again to close it
    out.push(KeyBinding::new("ctrl-p", GoTo, Some("PhotosSheet")));
    cx.bind_keys(out);
}

/// The table row of an action.
pub fn find(a: &dyn Action) -> Option<&'static Cmd> {
    COMMANDS.iter().find(|c| (c.make)().name() == a.name())
}

/// "ctrl-shift-e" → "Ctrl+Shift+E", "delete" → "Delete", "." → ".".
pub fn key_label(k: &str) -> String {
    // "ctrl--" = ctrl + "-": split on '-' but keep a trailing "-" key.
    let (mods, key) = match k.strip_suffix("--") {
        Some(m) => (m, "-"),
        None => match k.rsplit_once('-') {
            Some((m, key)) if !key.is_empty() => (m, key),
            _ => ("", k),
        },
    };
    let mut parts: Vec<String> = mods
        .split('-')
        .filter(|m| !m.is_empty())
        .map(|m| match m {
            "ctrl" => "Ctrl",
            "shift" => "Shift",
            "alt" => "Alt",
            "super" | "cmd" => "Super",
            m => m,
        }.to_string())
        .collect();
    let key = match key {
        "escape" => "Esc".to_string(),
        "enter" => "Enter".to_string(),
        "space" => "Space".to_string(),
        "delete" => "Delete".to_string(),
        "backspace" => "Backspace".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    };
    parts.push(key);
    parts.join("+")
}

/// The shortcut shown for an action (its first key), if it has one.
pub fn shortcut(a: &dyn Action) -> Option<String> {
    find(a).and_then(|c| c.keys.first()).map(|k| key_label(k))
}

/// A menu row for `a` with its table title and shortcut.
pub fn item(a: impl Action) -> MenuItem {
    let title = find(&a).map(|c| c.title).unwrap_or("?");
    item_as(title, a)
}

/// A menu row for `a` with its own label (e.g. "Unfavourite") and the table's shortcut.
pub fn item_as(label: impl Into<gpui::SharedString>, a: impl Action) -> MenuItem {
    let key = shortcut(&a);
    let it = MenuItem::new(label, a);
    match key {
        Some(k) => it.key(&k),
        None => it,
    }
}

/// Tooltip text "Title (Key)".
pub fn tip_text(a: &dyn Action) -> String {
    let Some(c) = find(a) else { return String::new() };
    match c.keys.first() {
        Some(k) => format!("{} ({})", c.title, key_label(k)),
        None => c.title.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(key_label("ctrl-shift-e"), "Ctrl+Shift+E");
        assert_eq!(key_label("ctrl--"), "Ctrl+-");
        assert_eq!(key_label("delete"), "Delete");
        assert_eq!(key_label("."), ".");
        assert_eq!(key_label("alt-left"), "Alt+←");
        assert_eq!(key_label("["), "[");
        assert_eq!(key_label("?"), "?");
    }

    #[test]
    fn table_is_sane() {
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS {
            let name = (c.make)().name();
            assert!(seen.insert(name), "{name} listed twice");
            assert!(c.group.is_empty() || GROUPS.contains(&c.group), "{name}: unknown group {}", c.group);
            assert!(c.group.is_empty() || !c.title.is_empty(), "{name}: listed without a title");
        }
        let mut keys = std::collections::HashSet::new();
        for c in COMMANDS {
            for k in c.keys {
                assert!(keys.insert(*k), "key {k} bound twice");
            }
        }
    }
}
