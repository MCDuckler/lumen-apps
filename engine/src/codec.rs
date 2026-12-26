//! Reading finished pictures and writing the engine's own (JPEG, WebP, 16-bit PNG).

use crate::media;
use image::{DynamicImage, ImageDecoder};
use p3k_render::resize;
use std::path::Path;
use std::process::{Command, Stdio};

/// Upright 8-bit RGB.
#[derive(Clone)]
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Rgb {
    pub fn from_dynamic(i: DynamicImage) -> Rgb {
        // Transparent pictures lie on white, as a viewer shows them.
        let px = if i.color().has_alpha() {
            let a = i.to_rgba8();
            let px = a.pixels().flat_map(|p| {
                let t = p[3] as u32;
                [0, 1, 2].map(|c| ((p[c] as u32 * t + 255 * (255 - t) + 127) / 255) as u8)
            });
            px.collect()
        } else {
            i.to_rgb8().into_raw()
        };
        Rgb { w: i.width() as usize, h: i.height() as usize, px }
    }

    /// No larger than `le` on the long edge (Pillow's thumbnail, Lanczos).
    pub fn fit(self, le: usize) -> Rgb {
        let (w, h) = resize::thumbnail_size(self.w, self.h, le);
        self.sized(w, h)
    }

    pub fn sized(self, w: usize, h: usize) -> Rgb {
        if (w, h) == (self.w, self.h) {
            return self;
        }
        let px = resize::resample_rgb8(&self.px, self.w, self.h, w, h);
        Rgb { w, h, px }
    }

    pub fn float(&self) -> p3k_render::Image {
        p3k_render::Image::from_rgb8(self.w, self.h, &self.px)
    }

    pub fn from_float(i: &p3k_render::Image) -> Rgb {
        Rgb { w: i.w, h: i.h, px: i.to_rgb8() }
    }
}

pub fn decode_bytes(b: &[u8]) -> Result<Rgb, String> {
    image::load_from_memory(b).map(Rgb::from_dynamic).map_err(|e| e.to_string())
}

/// A finished picture, upright. HEIC/AVIF go through ffmpeg.
pub fn open(p: &Path) -> Result<Rgb, String> {
    if media::needs_ffmpeg(p) {
        return ffmpeg_frame(p, 0.0, None);
    }
    let r = image::ImageReader::open(p).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let mut d = r.into_decoder().map_err(|e| e.to_string())?;
    let o = d.orientation().map_err(|e| e.to_string())?;
    let mut i = DynamicImage::from_decoder(d).map_err(|e| e.to_string())?;
    i.apply_orientation(o);
    Ok(Rgb::from_dynamic(i))
}

fn ffmpeg_frame(p: &Path, at: f64, max: Option<usize>) -> Result<Rgb, String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-ss", &format!("{at:.3}"), "-i"]).arg(p).args(["-frames:v", "1"]);
    if let Some(m) = max {
        c.args(["-vf", &format!("scale='min({m},iw)':'min({m},ih)':force_original_aspect_ratio=decrease")]);
    }
    let o = c.args(["-f", "image2pipe", "-vcodec", "png", "-"]).stdin(Stdio::null()).output().map_err(|e| format!("ffmpeg is needed for this file: {e}"))?;
    if !o.status.success() || o.stdout.is_empty() {
        return Err(format!("ffmpeg: {}", String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect::<String>()));
    }
    decode_bytes(&o.stdout)
}

/// A frame about 10 % in (at most a second), so it isn't the black first one.
pub fn video_poster(p: &Path, max: usize, duration: Option<f64>) -> Result<Rgb, String> {
    let at = duration.map_or(0.0, |d| (d * 0.1).min(1.0));
    ffmpeg_frame(p, at, Some(max)).or_else(|e| if at > 0.0 { ffmpeg_frame(p, 0.0, Some(max)) } else { Err(e) })
}

/// JPEG for the engine and its clients: full-resolution colour (4:4:4). `small`: optimized
/// tables + progressive.
pub fn jpeg(i: &Rgb, quality: u8, small: bool) -> Result<Vec<u8>, String> {
    encode(i, quality, small, jpeg_encoder::SamplingFactor::R_4_4_4)
}

/// JPEG to hand out (exports, galleries): 4:2:0, half the size at the same look.
pub fn jpeg_export(i: &Rgb, quality: u8) -> Result<Vec<u8>, String> {
    encode(i, quality, true, jpeg_encoder::SamplingFactor::R_4_2_0)
}

fn encode(i: &Rgb, quality: u8, small: bool, chroma: jpeg_encoder::SamplingFactor) -> Result<Vec<u8>, String> {
    let (w, h) = (u16::try_from(i.w), u16::try_from(i.h));
    let (Ok(w), Ok(h)) = (w, h) else { return Err("too large for a JPEG".into()) };
    let mut out = Vec::with_capacity(i.w * i.h / 3);
    let mut e = jpeg_encoder::Encoder::new(&mut out, quality);
    e.set_sampling_factor(chroma);
    e.set_progressive(small);
    e.set_optimized_huffman_tables(small);
    e.encode(&i.px, w, h, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn webp(i: &Rgb, quality: f32) -> Result<Vec<u8>, String> {
    let e = webp::Encoder::from_rgb(&i.px, i.w as u32, i.h as u32);
    e.encode_simple(false, quality).map(|m| m.to_vec()).map_err(|e| format!("webp: {e:?}"))
}

/// 16-bit RGB PNG. `linear` marks the values as light (gAMA 1.0), otherwise as sRGB.
pub fn png16(w: usize, h: usize, px: &[u16], linear: bool, fast: bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Sixteen);
    if linear {
        e.set_source_gamma(png::ScaledFloat::new(1.0));
    } else {
        e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    e.set_compression(if fast { png::Compression::Fast } else { png::Compression::Balanced });
    let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_be_bytes()).collect();
    let mut wr = e.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&bytes).map_err(|e| e.to_string())?;
    wr.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// Written beside, then renamed: readers never see half a file.
pub fn write_atomic(p: &Path, data: &[u8]) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = p.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{n}.part", std::process::id()));
    let tmp = p.with_file_name(name);
    std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, p)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
