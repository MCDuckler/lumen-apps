//! Sony raw (.arw) previews: the JPEG the camera embeds (1616 px wide), turned upright. The
//! sensor data is never read, so it costs about as much as a small photo.
//!
//! An ARW is a TIFF: a chain of directories, the first with the preview's offset and length and
//! the shot's orientation, the next with a 160 px thumbnail (the fallback).

use image::{metadata::Orientation, DynamicImage, ImageFormat};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const ORIENTATION: u16 = 0x0112;
const JPEG_OFFSET: u16 = 0x0201;
const JPEG_LENGTH: u16 = 0x0202;
/// More than any embedded JPEG; a broken length must not allocate gigabytes.
const MAX_JPEG: u32 = 64 << 20;

pub fn is_raw(ext: &str) -> bool {
    ext == "arw"
}

/// The embedded preview, upright. Blocking: call off the UI thread.
pub fn preview(path: &Path) -> Option<DynamicImage> {
    read_preview(&mut std::fs::File::open(path).ok()?)
}

fn read_preview(f: &mut (impl Read + Seek)) -> Option<DynamicImage> {
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    let le = match &head[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |b: &[u8], i: usize| {
        let a = [b[i], b[i + 1]];
        if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) }
    };
    let u32_at = |b: &[u8], i: usize| {
        let a = [b[i], b[i + 1], b[i + 2], b[i + 3]];
        if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) }
    };
    let mut orientation = None;
    let mut next = u32_at(&head, 4);
    // Few directories in practice; the limit also ends a chain that loops.
    for _ in 0..8 {
        if next == 0 {
            break;
        }
        f.seek(SeekFrom::Start(next as u64)).ok()?;
        let mut count = [0u8; 2];
        f.read_exact(&mut count).ok()?;
        let n = u16_at(&count, 0) as usize;
        let mut dir = vec![0u8; n * 12 + 4];
        f.read_exact(&mut dir).ok()?;
        let (mut offset, mut length) = (None, None);
        for e in dir[..n * 12].chunks_exact(12) {
            match u16_at(e, 0) {
                // The first directory's; the thumbnail's repeats it.
                ORIENTATION => orientation = orientation.or(Orientation::from_exif(u16_at(e, 8) as u8)),
                JPEG_OFFSET => offset = Some(u32_at(e, 8)),
                JPEG_LENGTH => length = Some(u32_at(e, 8)),
                _ => {}
            }
        }
        next = u32_at(&dir, n * 12);
        if let (Some(offset), Some(length)) = (offset, length.filter(|l| *l <= MAX_JPEG)) {
            if let Some(mut img) = jpeg_at(f, offset, length) {
                img.apply_orientation(orientation.unwrap_or(Orientation::NoTransforms));
                return Some(img);
            }
        }
    }
    None
}

fn jpeg_at(f: &mut (impl Read + Seek), offset: u32, length: u32) -> Option<DynamicImage> {
    f.seek(SeekFrom::Start(offset as u64)).ok()?;
    let mut jpeg = vec![0u8; length as usize];
    f.read_exact(&mut jpeg).ok()?;
    image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A little-endian TIFF with one directory: orientation and a 40×20 JPEG.
    fn arw(orientation: u16, length: Option<u32>) -> Vec<u8> {
        let mut jpeg = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(40, 20).write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        let jpeg = jpeg.into_inner();
        let mut b = b"II*\0\x08\0\0\0\x03\0".to_vec();
        let start = 8 + 2 + 3 * 12 + 4;
        for (tag, ty, v) in [(ORIENTATION, 3u16, orientation as u32), (JPEG_OFFSET, 4, start), (JPEG_LENGTH, 4, length.unwrap_or(jpeg.len() as u32))] {
            b.extend(tag.to_le_bytes());
            b.extend(ty.to_le_bytes());
            b.extend(1u32.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        b.extend([0; 4]);
        b.extend(jpeg);
        b
    }

    #[test]
    fn upright_preview() {
        let size = |o| read_preview(&mut Cursor::new(arw(o, None))).map(|i| (i.width(), i.height()));
        assert_eq!(size(1), Some((40, 20)));
        assert_eq!(size(6), Some((20, 40)));
        assert_eq!(size(8), Some((20, 40)));
    }

    #[test]
    fn broken_files() {
        assert!(read_preview(&mut Cursor::new(b"not a tiff file".to_vec())).is_none());
        assert!(read_preview(&mut Cursor::new(arw(1, Some(u32::MAX)))).is_none());
        assert!(read_preview(&mut Cursor::new(arw(1, Some(1 << 20)))).is_none());
        let whole = arw(1, None);
        for cut in 0..60 {
            assert!(read_preview(&mut Cursor::new(whole[..cut].to_vec())).is_none());
        }
        // A directory that points back at itself.
        let mut looped = arw(1, Some(4));
        looped[46..50].copy_from_slice(&8u32.to_le_bytes());
        assert!(read_preview(&mut Cursor::new(looped)).is_none());
    }

    /// Real files: ARW=/path/to/x.ARW cargo test -p lumen-files real_arw -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_arw() {
        for p in std::env::var("ARW").unwrap().split(':') {
            let t = std::time::Instant::now();
            let i = preview(Path::new(p)).expect(p);
            println!("{p}: {}×{} in {:?}", i.width(), i.height(), t.elapsed());
        }
    }
}
