//! Quick Look (Space): a large preview of the selected item over the window. Images show at
//! full size, Sony raws the camera's embedded preview, text files their start, other kinds with a thumbnailer an x-large thumbnail;
//! the rest a big icon with the facts.

use crate::{model::Entry, raw, thumbs};
use gpui::RenderImage;
use std::{io::Read, path::PathBuf, sync::Arc};

#[derive(Clone)]
pub enum Preview {
    /// Shown by GPUI straight from the file (or an x-large thumbnail).
    Image(PathBuf),
    /// Decoded here (a raw's embedded preview); the view frees its texture when it goes.
    Decoded(Arc<RenderImage>),
    Text(String),
    /// Nothing to draw beyond the icon.
    Info,
}

#[derive(Clone)]
pub struct QuickLook {
    /// The entry the preview is for (follows the selection while open).
    pub path: PathBuf,
    /// None while it loads.
    pub preview: Option<Preview>,
}

const TEXT_BYTES: usize = 64 * 1024;
const TEXT_LINES: usize = 400;

/// Blocking: call off the UI thread.
pub fn load(e: &Entry) -> Preview {
    if e.is_dir {
        return Preview::Info;
    }
    let ext = e.ext();
    if thumbs::in_process(&ext) || ext == "svg" {
        return Preview::Image(e.path.clone());
    }
    if raw::is_raw(&ext) {
        return raw::preview(&e.path).map_or(Preview::Info, |i| Preview::Decoded(render_image(i)));
    }
    if thumbs::wanted(&e.path, false, e.size) {
        if let Some(t) = thumbs::get_sized(&e.path, e.modified, thumbs::XLARGE) {
            return Preview::Image(t);
        }
    }
    if crate::archive::can_extract(&e.path) {
        if let Some(list) = crate::archive::listing(&e.path, TEXT_LINES) {
            return Preview::Text(list);
        }
    }
    text_head(&e.path).map_or(Preview::Info, Preview::Text)
}

fn render_image(img: image::DynamicImage) -> Arc<RenderImage> {
    let mut px = img.into_rgba8();
    // GPUI wants BGRA.
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Arc::new(RenderImage::new([image::Frame::new(px)]))
}

/// The start of a text file; None for binary content (a NUL, or not UTF-8 apart from a
/// character cut at the end).
fn text_head(path: &std::path::Path) -> Option<String> {
    let mut buf = Vec::with_capacity(TEXT_BYTES);
    std::fs::File::open(path).ok()?.take(TEXT_BYTES as u64).read_to_end(&mut buf).ok()?;
    if buf.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(&buf) {
        Ok(t) => t,
        Err(e) if buf.len() == TEXT_BYTES && buf.len() - e.valid_up_to() < 4 => std::str::from_utf8(&buf[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let mut out: String = text.lines().take(TEXT_LINES).collect::<Vec<_>>().join("\n");
    // Tabs as four spaces (the shaper draws them narrow).
    out = out.replace('\t', "    ");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_vs_binary() {
        let dir = std::env::temp_dir().join(format!("lumen-ql-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.conf"), "key=value\n\tindented\n").unwrap();
        std::fs::write(dir.join("b.bin"), [0u8, 159, 146, 150]).unwrap();
        assert_eq!(text_head(&dir.join("a.conf")).as_deref(), Some("key=value\n    indented"));
        assert!(text_head(&dir.join("b.bin")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
