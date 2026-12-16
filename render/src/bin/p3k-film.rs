//! The film simulation for the Photoshopper3000 server: renders a recipe with a `film` block
//! exactly as Lumen Photos' editor does, so server previews, thumbnails and exports match it.
//!
//! Usage: `p3k-film WIDTH HEIGHT`. stdin: the recipe as one line of JSON, then WIDTH×HEIGHT×3
//! little-endian f32 of linear ProPhoto RGB (the server's linear decode), row by row.
//! stdout: u32 LE width, u32 LE height, then width×height×3 LE f32 of sRGB-encoded RGB in
//! [0, 1] — the film print with the rest of the recipe (tone, colour, geometry) applied, as
//! `pipeline.render_array` returns it (no output sharpening, overlays or resize).
//! Exit 2: bad input; 3: the recipe has no film or names an unknown stock.
//!
//! A crop of a larger frame (the denoise loupe): `p3k-film W H AUTO_EV FRAME_LONG` renders with
//! the exposure metered on the whole frame and grain, halation and blur sized for a frame whose
//! long side is FRAME_LONG px. `p3k-film --meter W H` reads only the pixels and prints the
//! frame's auto exposure (EV) as text.
//!
//! `p3k-film --catalog` prints the stocks and papers as JSON.
//!
//! `p3k-film --print W H` stops after the film stage: the print as sRGB-encoded RGB at the
//! input's size, before the rest of the recipe (tone, colour, geometry). A client that runs
//! those sliders itself (the iOS editor's Metal preview) edits on top of it live.

use p3k_render::film::{auto_exposure_ev, print_stage, render_recipe, FilmPipeline, LinearImage};
use p3k_render::Recipe;
use std::io::{BufRead, BufReader, Read, Write};

fn fail(code: i32, msg: &str) -> ! {
    eprintln!("p3k-film: {msg}");
    std::process::exit(code)
}

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--catalog") {
        println!("{}", p3k_render::film::catalog_json());
        return;
    }
    let meter = args.get(1).is_some_and(|a| a == "--meter");
    if meter {
        args.remove(1);
    }
    let print_only = args.get(1).is_some_and(|a| a == "--print");
    if print_only {
        args.remove(1);
    }
    let auto_override = args.get(3).and_then(|s| s.parse::<f64>().ok());
    let frame_long = args.get(4).and_then(|s| s.parse::<f32>().ok()).filter(|v| *v > 0.0);
    let (w, h) = match (args.get(1).and_then(|s| s.parse::<usize>().ok()), args.get(2).and_then(|s| s.parse::<usize>().ok())) {
        (Some(w), Some(h)) if w > 0 && h > 0 && w * h <= 200_000_000 => (w, h),
        _ => fail(2, "usage: p3k-film WIDTH HEIGHT  (recipe JSON line + f32 pixels on stdin)"),
    };
    let mut input = BufReader::with_capacity(1 << 20, std::io::stdin().lock());
    let mut recipe = Recipe::default();
    if !meter {
        let mut line = String::new();
        if input.read_line(&mut line).is_err() {
            fail(2, "no recipe line");
        }
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_else(|e| fail(2, &format!("recipe: {e}")));
        recipe = Recipe::from_json(&v);
        if recipe.film.is_none() {
            fail(3, "the recipe has no film");
        }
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
    if meter {
        println!("{}", auto_exposure_ev(&lin.px, w, h));
        return;
    }
    let auto_ev = auto_override.unwrap_or_else(|| auto_exposure_ev(&lin.px, w, h));
    // a crop: the film's µm scale of the whole frame
    if let (Some(fl), Some(f)) = (frame_long, recipe.film.as_mut()) {
        f.format_mm *= w.max(h) as f32 / fl;
    }
    let mut pipe = FilmPipeline::default();
    let rendered = if print_only {
        print_stage(&lin, 0, &recipe, auto_ev, &mut pipe)
    } else {
        render_recipe(&lin, 0, &recipe, auto_ev, &mut pipe)
    };
    let Some(out) = rendered else { fail(3, "unknown film stock or paper") };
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
