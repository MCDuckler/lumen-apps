//! The film simulation for the Photoshopper3000 server: renders a recipe with a `film` block
//! exactly as Lumen Photos' editor does, so server previews, thumbnails and exports match it.
//!
//! Usage: `p3k-film WIDTH HEIGHT`. stdin: the recipe as one line of JSON, then WIDTH×HEIGHT×3
//! little-endian f32 of linear ProPhoto RGB (the server's linear decode), row by row.
//! stdout: u32 LE width, u32 LE height, then width×height×3 LE f32 of sRGB-encoded RGB in
//! [0, 1] — the film print with the rest of the recipe (tone, colour, geometry) applied, as
//! `pipeline.render_array` returns it (no output sharpening, overlays or resize).
//! Exit 2: bad input; 3: the recipe has no film or names an unknown stock.

use p3k_render::film::{auto_exposure_ev, render_recipe, FilmPipeline, LinearImage};
use p3k_render::Recipe;
use std::io::{BufRead, BufReader, Read, Write};

fn fail(code: i32, msg: &str) -> ! {
    eprintln!("p3k-film: {msg}");
    std::process::exit(code)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (w, h) = match (args.get(1).and_then(|s| s.parse::<usize>().ok()), args.get(2).and_then(|s| s.parse::<usize>().ok())) {
        (Some(w), Some(h)) if w > 0 && h > 0 && w * h <= 200_000_000 => (w, h),
        _ => fail(2, "usage: p3k-film WIDTH HEIGHT  (recipe JSON line + f32 pixels on stdin)"),
    };
    let mut input = BufReader::with_capacity(1 << 20, std::io::stdin().lock());
    let mut line = String::new();
    if input.read_line(&mut line).is_err() {
        fail(2, "no recipe line");
    }
    let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_else(|e| fail(2, &format!("recipe: {e}")));
    let recipe = Recipe::from_json(&v);
    if recipe.film.is_none() {
        fail(3, "the recipe has no film");
    }
    let mut bytes = vec![0u8; w * h * 12];
    if input.read_exact(&mut bytes).is_err() {
        fail(2, "short pixel data");
    }
    let mut px = Vec::with_capacity(w * h);
    for c in bytes.chunks_exact(12) {
        let f = |i: usize| f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]).max(0.0);
        px.push([f(0), f(4), f(8)]);
    }
    drop(bytes);
    let lin = LinearImage { w, h, px };
    let auto_ev = auto_exposure_ev(&lin.px, w, h);
    let mut pipe = FilmPipeline::default();
    let Some(out) = render_recipe(&lin, 0, &recipe, auto_ev, &mut pipe) else { fail(3, "unknown film stock or paper") };
    drop(lin);
    drop(pipe);
    let mut buf = Vec::with_capacity(8 + out.px.len() * 12);
    buf.extend_from_slice(&(out.w as u32).to_le_bytes());
    buf.extend_from_slice(&(out.h as u32).to_le_bytes());
    for p in &out.px {
        for v in p {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut so = std::io::stdout().lock();
    if so.write_all(&buf).and_then(|_| so.flush()).is_err() {
        fail(2, "stdout closed");
    }
}
