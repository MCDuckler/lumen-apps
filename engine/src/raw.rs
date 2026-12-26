//! RAW decoding (LibRaw) and lens distortion correction (lensfun), through csrc/shim.c.

use rayon::prelude::*;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct RawInfoC {
    width: c_int,
    height: c_int,
    flip: c_int,
    timestamp: i64,
    iso: f32,
    shutter: f32,
    aperture: f32,
    focal: f32,
    make: [c_char; 64],
    model: [c_char; 64],
    lens: [c_char; 128],
}

extern "C" {
    fn p3k_raw_decode(
        path: *const c_char, half: c_int, bps: c_int, gamma_power: f64, gamma_slope: f64, color: c_int,
        out: *mut *mut c_void, w: *mut c_int, h: *mut c_int, colors: *mut c_int, data: *mut *const c_void, size: *mut usize,
    ) -> c_int;
    fn p3k_raw_free(p: *mut c_void);
    fn p3k_raw_error(err: c_int) -> *const c_char;
    fn p3k_raw_info(path: *const c_char, out: *mut RawInfoC) -> c_int;
    fn p3k_raw_thumb(path: *const c_char, out: *mut *mut c_void, w: *mut c_int, h: *mut c_int, data: *mut *const c_void, size: *mut usize) -> c_int;
    fn p3k_raw_bayer(path: *const c_char, out: *mut Bayer, px: *mut u16, n: usize) -> c_int;
    fn p3k_lens_db() -> *mut c_void;
    fn p3k_lens_db_file(db: *mut c_void, xml: *const c_char) -> c_int;
    fn p3k_lens_modifier(
        db: *mut c_void, make: *const c_char, model: *const c_char, lens: *const c_char, focal: f32, aperture: f32, w: c_int, h: c_int,
    ) -> *mut c_void;
    fn p3k_lens_row(m: *mut c_void, y: c_int, w: c_int, xy: *mut f32) -> c_int;
    fn p3k_lens_free(m: *mut c_void);
}

/// What the header says, for files whose EXIF the EXIF reader can't find (CR3, RAF …).
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    /// EXIF orientation (1, 3, 6, 8)
    pub orientation: i64,
    pub timestamp: i64,
    pub iso: f32,
    pub shutter: f32,
    pub aperture: f32,
    pub focal: f32,
    pub make: String,
    pub model: String,
    pub lens: String,
}

/// Which space and transfer a decode comes back in.
#[derive(Clone, Copy, PartialEq)]
pub enum Space {
    /// sRGB primaries, the 2.222 / 4.5 (BT.709) curve everything in the pipeline starts from
    Display,
    /// scene-linear ProPhoto, for the film simulation
    Linear,
}

pub enum Pixels {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

pub struct Decoded {
    pub w: usize,
    pub h: usize,
    pub px: Pixels,
}

fn cpath(p: &Path) -> Result<CString, String> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| "path contains a NUL".into())
}

fn cstr(b: &[c_char]) -> String {
    let v: Vec<u8> = b.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&v).trim().to_string()
}

fn err_text(code: c_int) -> String {
    // SAFETY: LibRaw returns a static string for every code.
    unsafe { CStr::from_ptr(p3k_raw_error(code)) }.to_string_lossy().to_string()
}

/// Upright RGB at half or full sensor size (LibRaw turns it by the camera's orientation).
pub fn decode(path: &Path, half: bool, bits: u8, space: Space) -> Result<Decoded, String> {
    let c = cpath(path)?;
    let (power, slope, color) = match space {
        Space::Display => (2.222, 4.5, 1),
        Space::Linear => (1.0, 1.0, 4),
    };
    let (mut out, mut data) = (std::ptr::null_mut(), std::ptr::null());
    let (mut w, mut h, mut colors, mut size) = (0, 0, 0, 0usize);
    // SAFETY: all out-pointers are valid; the image is freed below on every path.
    let e = unsafe {
        p3k_raw_decode(c.as_ptr(), half as c_int, bits as c_int, power, slope, color, &mut out, &mut w, &mut h, &mut colors, &mut data, &mut size)
    };
    if e != 0 || out.is_null() {
        return Err(err_text(e));
    }
    let (wu, hu, n) = (w as usize, h as usize, colors as usize);
    let bytes = wu * hu * n * (bits as usize / 8);
    let res = if (n != 3 && n != 1) || size < bytes {
        Err(format!("unexpected image layout ({n} channels)"))
    } else if bits == 8 {
        // SAFETY: `data` holds `size` >= `bytes` bytes.
        let s = unsafe { std::slice::from_raw_parts(data as *const u8, bytes) };
        Ok(Pixels::U8(if n == 3 { s.to_vec() } else { s.iter().flat_map(|v| [*v; 3]).collect() }))
    } else {
        // Copied byte-wise: the struct doesn't promise 2-byte alignment.
        let s = unsafe { std::slice::from_raw_parts(data as *const u8, bytes) };
        let it = s.chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]]));
        Ok(Pixels::U16(if n == 3 { it.collect() } else { it.flat_map(|v| [v; 3]).collect() }))
    };
    unsafe { p3k_raw_free(out) };
    res.map(|px| Decoded { w: wu, h: hu, px })
}

/// The camera's own preview, turned upright. Much faster than a decode.
pub fn embedded(path: &Path) -> Result<crate::codec::Rgb, String> {
    let c = cpath(path)?;
    let (mut out, mut data) = (std::ptr::null_mut(), std::ptr::null());
    let (mut w, mut h, mut size) = (0, 0, 0usize);
    // SAFETY: all out-pointers are valid; the image is freed below on every path.
    let e = unsafe { p3k_raw_thumb(c.as_ptr(), &mut out, &mut w, &mut h, &mut data, &mut size) };
    let r = if e != 0 || out.is_null() {
        Err(err_text(e))
    } else {
        // SAFETY: `data` holds `size` bytes until the image is freed.
        let s = unsafe { std::slice::from_raw_parts(data as *const u8, size) };
        if w == 0 {
            image::load_from_memory(s).map_err(|e| e.to_string())
        } else {
            image::RgbImage::from_raw(w as u32, h as u32, s.to_vec()).map(image::DynamicImage::ImageRgb8).ok_or_else(|| "unexpected preview".to_string())
        }
    };
    if !out.is_null() {
        unsafe { p3k_raw_free(out) };
    }
    let mut i = r?;
    if let Some(o) = info(path).and_then(|i| image::metadata::Orientation::from_exif(i.orientation as u8)) {
        i.apply_orientation(o);
    }
    Ok(crate::codec::Rgb::from_dynamic(i))
}

pub fn info(path: &Path) -> Option<Info> {
    let c = cpath(path).ok()?;
    let mut o = std::mem::MaybeUninit::<RawInfoC>::zeroed();
    // SAFETY: zeroed is a valid RawInfoC; the call fills it on success.
    let o = unsafe {
        if p3k_raw_info(c.as_ptr(), o.as_mut_ptr()) != 0 {
            return None;
        }
        o.assume_init()
    };
    Some(Info {
        width: o.width.max(0) as u32,
        height: o.height.max(0) as u32,
        orientation: match o.flip {
            3 => 3,
            5 => 8,
            6 => 6,
            _ => 1,
        },
        timestamp: o.timestamp,
        iso: o.iso,
        shutter: o.shutter,
        aperture: o.aperture,
        focal: o.focal,
        make: cstr(&o.make),
        model: cstr(&o.model),
        lens: cstr(&o.lens),
    })
}

/// How a Bayer sensor's values read. Laid out as in csrc/shim.c.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Bayer {
    pub w: c_int,
    pub h: c_int,
    pub flip: c_int,
    /// Colour of each 2x2 site, row by row: 0 R, 1 G, 2 B, 3 the second G.
    pub cfa: [c_int; 4],
    /// Per site.
    pub black: [f32; 4],
    pub white: f32,
    /// XYZ → camera, row by row.
    pub cam_xyz: [f32; 9],
    pub cam_mul: [f32; 4],
}

/// The sensor's values as they are in the file.
pub fn bayer(path: &Path) -> Result<(Bayer, Vec<u16>), String> {
    let c = cpath(path)?;
    let text = |e: c_int| if e == -200001 { "only photos from Bayer sensors can be denoised".to_string() } else { err_text(e) };
    let mut b = std::mem::MaybeUninit::<Bayer>::zeroed();
    // SAFETY: zeroed is a valid Bayer; the second call gets a buffer of the size the first gave.
    unsafe {
        let e = p3k_raw_bayer(c.as_ptr(), b.as_mut_ptr(), std::ptr::null_mut(), 0);
        if e != 0 {
            return Err(text(e));
        }
        let mut px = vec![0u16; b.assume_init_ref().w as usize * b.assume_init_ref().h as usize];
        let e = p3k_raw_bayer(c.as_ptr(), b.as_mut_ptr(), px.as_mut_ptr(), px.len());
        if e != 0 { Err(text(e)) } else { Ok((b.assume_init(), px)) }
    }
}

// ------------------------------------------------------------------ lens

pub struct LensInfo {
    pub make: String,
    pub model: String,
    pub lens: String,
    pub focal: f32,
    pub aperture: f32,
}

struct Db(*mut c_void);
// SAFETY: only used behind the mutex.
unsafe impl Send for Db {}

/// The lens database: LENSFUN_DB, then next to the program (AppImage), then the system's.
fn lens_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::env::var_os("LENSFUN_DB").map(PathBuf::from).into_iter().collect();
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(|p| p.join("share/lensfun/version_1"))) {
        v.push(p);
    }
    v.push("/usr/share/lensfun/version_1".into());
    v.push("/usr/local/share/lensfun/version_1".into());
    v
}

fn lens_db() -> &'static Mutex<Option<Db>> {
    static D: OnceLock<Mutex<Option<Db>>> = OnceLock::new();
    D.get_or_init(|| {
        for d in lens_dirs() {
            let xml: Vec<PathBuf> = std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "xml")).collect();
            if xml.is_empty() {
                continue;
            }
            // SAFETY: a fresh database, used by this thread only until it is in the mutex.
            let db = unsafe { p3k_lens_db() };
            if db.is_null() {
                break;
            }
            for f in xml {
                if let Ok(c) = cpath(&f) {
                    unsafe { p3k_lens_db_file(db, c.as_ptr()) };
                }
            }
            return Mutex::new(Some(Db(db)));
        }
        eprintln!("engine: no lens database found, lens correction is off");
        Mutex::new(None)
    })
}

struct Modifier(*mut c_void);
// SAFETY: applying a modifier only reads it.
unsafe impl Sync for Modifier {}
unsafe impl Send for Modifier {}
impl Drop for Modifier {
    fn drop(&mut self) {
        unsafe { p3k_lens_free(self.0) }
    }
}
impl Modifier {
    fn row(&self, y: usize, w: usize, xy: &mut [f32]) -> bool {
        debug_assert!(xy.len() >= w * 2);
        unsafe { p3k_lens_row(self.0, y as c_int, w as c_int, xy.as_mut_ptr()) != 0 }
    }
}

fn modifier(l: &LensInfo, w: usize, h: usize) -> Option<Modifier> {
    let (make, model, lens) = (CString::new(l.make.as_str()).ok()?, CString::new(l.model.as_str()).ok()?, CString::new(l.lens.as_str()).ok()?);
    let g = lens_db().lock().unwrap();
    let db = g.as_ref()?;
    let m = unsafe { p3k_lens_modifier(db.0, make.as_ptr(), model.as_ptr(), lens.as_ptr(), l.focal, l.aperture, w as c_int, h as c_int) };
    (!m.is_null()).then_some(Modifier(m))
}

pub trait Sample: Copy + Default + Send + Sync {
    fn get(self) -> f32;
    fn put(v: f32) -> Self;
}
impl Sample for u8 {
    fn get(self) -> f32 {
        self as f32
    }
    fn put(v: f32) -> u8 {
        v as u8
    }
}
impl Sample for f32 {
    fn get(self) -> f32 {
        self
    }
    fn put(v: f32) -> f32 {
        v
    }
}

/// Undistorts interleaved RGB; hands the pixels back untouched when the lens is unknown.
/// Bilinear; what falls outside the frame is black.
pub fn correct<T: Sample>(px: Vec<T>, w: usize, h: usize, lens: Option<&LensInfo>) -> Vec<T> {
    let Some(m) = lens.and_then(|l| modifier(l, w, h)) else { return px };
    let mut probe = vec![0f32; w * 2];
    if !m.row(0, w, &mut probe) {
        return px;
    }
    let mut out = vec![T::default(); px.len()];
    out.par_chunks_mut(w * 3).enumerate().for_each_init(
        || vec![0f32; w * 2],
        |xy, (y, row)| {
            m.row(y, w, xy);
            for (x, o) in row.chunks_exact_mut(3).enumerate() {
                let (sx, sy) = (xy[x * 2], xy[x * 2 + 1]);
                let (x0, y0) = (sx.floor(), sy.floor());
                if !(x0 >= 0.0 && y0 >= 0.0 && x0 + 1.0 < w as f32 && y0 + 1.0 < h as f32) {
                    continue;
                }
                let (tx, ty) = (sx - x0, sy - y0);
                let i = (y0 as usize * w + x0 as usize) * 3;
                let j = i + w * 3;
                for c in 0..3 {
                    let a = px[i + c].get() * (1.0 - tx) + px[i + 3 + c].get() * tx;
                    let b = px[j + c].get() * (1.0 - tx) + px[j + 3 + c].get() * tx;
                    o[c] = T::put(a * (1.0 - ty) + b * ty);
                }
            }
        },
    );
    out
}
