//! What a file is (RAW, image, screenshot, video) and what its metadata says. Never decodes
//! pixels, never touches the database.

use crate::raw;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};
use exif::{In, Tag, Value as Ev};
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub const KINDS: [&str; 4] = ["raw", "image", "screenshot", "video"];

/// Extension → MIME type; everything the library shows.
const TYPES: &[(&str, &str)] = &[
    ("arw", "image/x-sony-arw"),
    ("sr2", "image/x-sony-sr2"),
    ("dng", "image/x-adobe-dng"),
    ("cr2", "image/x-canon-cr2"),
    ("cr3", "image/x-canon-cr3"),
    ("nef", "image/x-nikon-nef"),
    ("nrw", "image/x-nikon-nrw"),
    ("raf", "image/x-fuji-raf"),
    ("orf", "image/x-olympus-orf"),
    ("rw2", "image/x-panasonic-rw2"),
    ("pef", "image/x-pentax-pef"),
    ("srw", "image/x-samsung-srw"),
    ("rwl", "image/x-leica-rwl"),
    ("3fr", "image/x-hasselblad-3fr"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("avif", "image/avif"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("gif", "image/gif"),
    ("bmp", "image/bmp"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("m4v", "video/mp4"),
    ("mkv", "video/x-matroska"),
    ("webm", "video/webm"),
    ("avi", "video/x-msvideo"),
    ("mts", "video/mp2t"),
];

/// Smaller images are icons and UI bits, not pictures.
pub const MIN_IMAGE_BYTES: u64 = 4096;

pub fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub fn mime(p: &Path) -> &'static str {
    let e = ext(p);
    TYPES.iter().find(|(x, _)| *x == e).map_or("application/octet-stream", |t| t.1)
}

pub fn is_raw(p: &Path) -> bool {
    mime(p).starts_with("image/x-")
}


fn re(cell: &'static OnceLock<Regex>, s: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(s).expect("valid pattern"))
}

/// The kind of a file the library shows, None for the rest.
pub fn kind(p: &Path) -> Option<&'static str> {
    static SHOT: OnceLock<Regex> = OnceLock::new();
    let m = mime(p);
    if is_raw(p) {
        return Some("raw");
    }
    if m.starts_with("video/") {
        return Some("video");
    }
    if !m.starts_with("image/") {
        return None;
    }
    if matches!(m, "image/png" | "image/jpeg" | "image/webp") {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let in_shots = p.ancestors().skip(1).take(3).filter_map(|a| a.file_name()).any(|d| {
            let d = d.to_string_lossy().to_lowercase();
            d == "screenshots" || d == "bildschirmfotos"
        });
        if in_shots || re(&SHOT, r"(?i)^(screenshot|bildschirmfoto|screen shot|capture d.écran)").is_match(&name) {
            return Some("screenshot");
        }
    }
    Some("image")
}

/// Dotfiles (AppleDouble forks too) and anything inside a hidden folder.
pub fn is_junk(p: &Path) -> bool {
    p.components().any(|c| matches!(c, std::path::Component::Normal(n) if n.to_string_lossy().starts_with('.')))
}

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub camera: Option<String>,
    /// "YYYY:MM:DD HH:MM:SS", local time (EXIF style)
    pub capture_dt: Option<String>,
    pub orientation: i64,
    pub lens: Option<String>,
    pub focal_mm: Option<f64>,
    pub fnumber: Option<f64>,
    /// "1/250"
    pub exposure: Option<String>,
    pub iso: Option<i64>,
    pub gps: Option<(f64, f64)>,
    /// stored size, before orientation
    pub size: Option<(u32, u32)>,
    pub duration: Option<f64>,
    pub make: String,
    pub model: String,
}

fn camera_name(make: &str, model: &str) -> Option<String> {
    // "Apple iPhone 15", not "Apple Apple iPhone 15"
    let make = if model.to_lowercase().starts_with(&make.to_lowercase()) { "" } else { make };
    let s = [make, model].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

fn valid_dt(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19 && NaiveDateTime::parse_from_str(&s[..19], "%Y:%m:%d %H:%M:%S").is_ok()
}

fn fraction(num: u64, den: u64) -> Option<String> {
    if den == 0 {
        return None;
    }
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let g = a.max(1);
    Some(if den / g == 1 { (num / g).to_string() } else { format!("{}/{}", num / g, den / g) })
}

pub fn read_exif(p: &Path) -> Meta {
    std::fs::File::open(p).map(|f| exif_from(std::io::BufReader::new(f))).unwrap_or_else(|_| Meta { orientation: 1, ..Meta::default() })
}

/// Date and camera only, for listing a card. `read` takes in files whole (the EXIF reader a RAW,
/// measuring the picture a JPEG); what is asked for here is in the first part, and only a RAW
/// without it there is read on.
pub fn read_quick(p: &Path, kind: &str, mtime: f64) -> Meta {
    use std::io::Read;
    let raw = kind == "raw";
    if raw || mime(p) == "image/jpeg" {
        let mut head = Vec::new();
        if std::fs::File::open(p).and_then(|f| f.take(256 << 10).read_to_end(&mut head)).is_ok() {
            let m = exif_from(std::io::Cursor::new(head));
            if m.camera.is_some() && m.capture_dt.is_some() {
                return m;
            }
            // A JPEG has it before the picture or not at all (an export): no use in reading
            // on.
            if !raw {
                return with_date(m, p, mtime);
            }
        }
    }
    read(p, kind, mtime)
}

fn exif_from<R: std::io::BufRead + std::io::Seek>(mut from: R) -> Meta {
    let mut m = Meta { orientation: 1, ..Meta::default() };
    let mut r = exif::Reader::new();
    r.continue_on_error(true);
    let parsed = r.read_from_container(&mut from).or_else(|e| e.distill_partial_result(|_| {})).ok();
    if let Some(x) = &parsed {
        let text = |t: Tag| -> Option<String> {
            match &x.get_field(t, In::PRIMARY)?.value {
                Ev::Ascii(v) => v.first().map(|b| String::from_utf8_lossy(b).trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string()).filter(|s| !s.is_empty()),
                _ => None,
            }
        };
        let ratio = |t: Tag| -> Option<f64> {
            match &x.get_field(t, In::PRIMARY)?.value {
                Ev::Rational(v) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
                _ => None,
            }
        };
        m.make = text(Tag::Make).unwrap_or_default();
        m.model = text(Tag::Model).unwrap_or_default();
        m.camera = camera_name(&m.make, &m.model);
        m.capture_dt = text(Tag::DateTimeOriginal).or_else(|| text(Tag::DateTime)).filter(|s| valid_dt(s));
        m.orientation = x.get_field(Tag::Orientation, In::PRIMARY).and_then(|f| f.value.get_uint(0)).filter(|o| (1..=8).contains(o)).unwrap_or(1) as i64;
        // "----" and "0.0 mm f/0.0": adapters without contacts
        m.lens = text(Tag::LensModel).filter(|l| !l.starts_with('0'));
        m.focal_mm = ratio(Tag::FocalLength);
        m.fnumber = ratio(Tag::FNumber);
        m.exposure = x.get_field(Tag::ExposureTime, In::PRIMARY).and_then(|f| match &f.value {
            Ev::Rational(v) => v.first().and_then(|r| fraction(r.num as u64, r.denom as u64)),
            _ => None,
        });
        m.iso = x.get_field(Tag::PhotographicSensitivity, In::PRIMARY).and_then(|f| f.value.get_uint(0)).map(|v| v as i64);
        let deg = |t: Tag, r: Tag| -> Option<f64> {
            let v = match &x.get_field(t, In::PRIMARY)?.value {
                Ev::Rational(v) if v.len() >= 3 => v.iter().take(3).map(|r| if r.denom == 0 { 0.0 } else { r.to_f64() }).collect::<Vec<_>>(),
                _ => return None,
            };
            let d = v[0] + v[1] / 60.0 + v[2] / 3600.0;
            let d = if text(r).is_some_and(|s| matches!(s.to_uppercase().as_str(), "S" | "W")) { -d } else { d };
            (d != 0.0).then_some((d * 1e7).round() / 1e7)
        };
        m.gps = deg(Tag::GPSLatitude, Tag::GPSLatitudeRef).zip(deg(Tag::GPSLongitude, Tag::GPSLongitudeRef));
    }
    m
}

fn raw_meta(p: &Path) -> Meta {
    let mut m = read_exif(p);
    let Some(i) = raw::info(p) else { return m };
    m.size = (i.width > 0 && i.height > 0).then_some((i.width, i.height));
    // Containers the EXIF reader doesn't know (CR3, RAF): LibRaw's reading of the header.
    if m.camera.is_none() {
        m.make = i.make.clone();
        m.model = i.model.clone();
        m.camera = camera_name(&i.make, &i.model);
        m.orientation = i.orientation;
        let pos = |v: f32| (v > 0.0 && v.is_finite()).then_some((v as f64 * 1000.0).round() / 1000.0);
        m.focal_mm = pos(i.focal);
        m.fnumber = pos(i.aperture);
        m.iso = (i.iso > 0.0).then_some(i.iso as i64);
        m.exposure = (i.shutter > 0.0).then(|| if i.shutter < 0.5 { format!("1/{}", (1.0 / i.shutter).round()) } else { format!("{}", (i.shutter * 10.0).round() / 10.0) });
        if i.timestamp > 0 {
            m.capture_dt = Local.timestamp_opt(i.timestamp, 0).single().map(|t| t.format("%Y:%m:%d %H:%M:%S").to_string());
        }
    }
    if m.lens.is_none() {
        m.lens = Some(i.lens).filter(|l| !l.is_empty() && !l.starts_with('0') && !l.starts_with('-'));
    }
    m
}

/// Dates in file names: screenshots, phones, messengers.
pub fn date_from_name(name: &str) -> Option<String> {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    let rx = R.get_or_init(|| {
        [
            r"(20\d\d)-(\d\d)-(\d\d)(?:[ _T]|\s+at\s+|\s+um\s+)(\d\d)[.:\-](\d\d)[.:\-](\d\d)",
            r"(?:^|\D)(20\d\d)(\d\d)(\d\d)[_\-](\d\d)(\d\d)(\d\d)",
            r"(20\d\d)-(\d\d)-(\d\d)-(\d\d)(\d\d)(\d\d)",
            r"(?i)(?:^|\D)(20\d\d)(\d\d)(\d\d)-WA\d+",
        ]
        .iter()
        .map(|s| Regex::new(s).expect("valid pattern"))
        .collect()
    });
    rx.iter().find_map(|r| {
        let c = r.captures(name)?;
        let n = |i: usize| c.get(i).map_or(0, |m| m.as_str().parse::<u32>().unwrap_or(0));
        let t = NaiveDate::from_ymd_opt(n(1) as i32, n(2), n(3))?.and_hms_opt(n(4), n(5), n(6))?;
        Some(t.format("%Y:%m:%d %H:%M:%S").to_string())
    })
}

fn date_from_mtime(t: f64) -> Option<String> {
    Local.timestamp_opt(t as i64, 0).single().map(|t| t.format("%Y:%m:%d %H:%M:%S").to_string())
}

/// Index-time metadata of any kind. Dates fall back EXIF → name → file time; a RAW without a
/// date stays without one.
pub fn read(p: &Path, kind: &str, mtime: f64) -> Meta {
    let m = match kind {
        "raw" => return raw_meta(p),
        "video" => probe_video(p),
        _ => {
            let mut m = read_exif(p);
            m.size = image::image_dimensions(p).ok().or_else(|| if needs_ffmpeg(p) { probe_video(p).size } else { None });
            m
        }
    };
    with_date(m, p, mtime)
}

fn with_date(mut m: Meta, p: &Path, mtime: f64) -> Meta {
    if m.capture_dt.is_none() {
        m.capture_dt = date_from_name(&p.file_name().unwrap_or_default().to_string_lossy()).or_else(|| date_from_mtime(mtime));
    }
    m
}

/// Formats decoded through ffmpeg rather than in-process.
pub fn needs_ffmpeg(p: &Path) -> bool {
    matches!(ext(p).as_str(), "heic" | "heif" | "avif")
}

fn iso_to_local(s: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(s.trim()).or_else(|_| chrono::DateTime::parse_from_str(s.trim(), "%Y-%m-%dT%H:%M:%S%z")).ok()?.with_timezone(&Local);
    // cameras without a clock write 1904 or 1970
    (t.year() >= 1990).then(|| t.format("%Y:%m:%d %H:%M:%S").to_string())
}

/// Size (upright), length, date, camera of a video, from ffprobe.
pub fn probe_video(p: &Path) -> Meta {
    let mut m = Meta { orientation: 1, ..Meta::default() };
    let out = Command::new("ffprobe").args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(p).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let Some(v) = out.ok().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok()) else { return m };
    m.duration = v["format"]["duration"].as_str().and_then(|s| s.parse().ok());
    let mut tags = std::collections::HashMap::new();
    let mut take = |t: &Value| {
        for (k, v) in t.as_object().into_iter().flatten() {
            if let Some(s) = v.as_str() {
                tags.insert(k.to_lowercase(), s.to_string());
            }
        }
    };
    if let Some(s) = v["streams"].as_array().into_iter().flatten().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1) {
        let side = s["side_data_list"].as_array().into_iter().flatten().find_map(|d| d["rotation"].as_f64());
        let rot = side.or_else(|| s["tags"]["rotate"].as_str().and_then(|r| r.parse().ok())).unwrap_or(0.0) as i64;
        if let (Some(w), Some(h)) = (s["width"].as_u64(), s["height"].as_u64()) {
            m.size = Some(if rot.abs() % 180 == 90 { (h as u32, w as u32) } else { (w as u32, h as u32) });
        }
        take(&s["tags"]);
    }
    take(&v["format"]["tags"]);
    let tag = |a: &str, b: &str| tags.get(a).or_else(|| tags.get(b)).cloned().unwrap_or_default();
    m.capture_dt = iso_to_local(&tag("com.apple.quicktime.creationdate", "creation_time"));
    m.camera = camera_name(&tag("com.apple.quicktime.make", "make"), &tag("com.apple.quicktime.model", "model"));
    static LOC: OnceLock<Regex> = OnceLock::new();
    m.gps = re(&LOC, r"^([+-]\d+(?:\.\d+)?)([+-]\d+(?:\.\d+)?)").captures(&tag("com.apple.quicktime.location.iso6709", "location")).and_then(|c| {
        let r = |i: usize| c[i].parse::<f64>().ok().map(|v| (v * 1e7).round() / 1e7);
        r(1).zip(r(2))
    });
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_kinds() {
        assert_eq!(date_from_name("IMG_20240101_123456.jpg").as_deref(), Some("2024:01:01 12:34:56"));
        assert_eq!(date_from_name("Screenshot From 2026-12-06 14-03-22.png").as_deref(), Some("2026:12:06 14:03:22"));
        assert_eq!(date_from_name("IMG-20240102-WA0001.jpg").as_deref(), Some("2024:01:02 00:00:00"));
        assert_eq!(date_from_name("DSC00585.ARW"), None);
        assert_eq!(kind(Path::new("/a/DSC1.ARW")), Some("raw"));
        assert_eq!(kind(Path::new("/a/Screenshots/x.png")), Some("screenshot"));
        assert_eq!(kind(Path::new("/a/x.CR3")), Some("raw"));
        assert_eq!(kind(Path::new("/a/x.txt")), None);
        assert!(is_junk(Path::new("/a/._DSC1.ARW")) && is_junk(Path::new("/a/.cache/x.jpg")) && !is_junk(Path::new("/a/b.jpg")));
        assert_eq!(fraction(10, 1600).as_deref(), Some("1/160"));
        assert_eq!(fraction(30, 1).as_deref(), Some("30"));
    }

    /// P3K_RAWS=folder: the quick reading agrees with the full one.
    #[test]
    #[ignore]
    fn quick_is_right() {
        let mut n = 0;
        for e in std::fs::read_dir(std::env::var("P3K_RAWS").unwrap()).unwrap().flatten() {
            let Some(k) = kind(&e.path()) else { continue };
            let (a, b) = (read_quick(&e.path(), k, 0.0), read(&e.path(), k, 0.0));
            assert_eq!((a.camera, a.capture_dt), (b.camera, b.capture_dt), "{:?}", e.path());
            n += 1;
        }
        println!("{n} agree");
    }
}
