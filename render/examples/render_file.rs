//! cargo run --release --example render_file -- BASE.jpg RECIPE.json LONG_EDGE OUT.png [LUT.png]
//! Renders like the server's preview_edit: base scaled to LONG_EDGE, pipeline, output sharpening.
use p3k_render::{lut::Lut, render, sharpen, Image, Recipe};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let base = Image::from_dynamic(&image::open(&a[0]).unwrap());
    let recipe: Recipe = serde_json::from_slice(&std::fs::read(&a[1]).unwrap()).unwrap();
    let le: usize = a[2].parse().unwrap();
    let lut = a.get(4).map(|p| Lut::from_png(&std::fs::read(p).unwrap()).unwrap());
    let t = std::time::Instant::now();
    let work = base.thumbnail(le);
    let out = render(&work, &recipe, lut.as_ref());
    let mut px = out.to_rgb8();
    sharpen::output(&mut px, out.w, out.h, recipe.sharpening);
    eprintln!("{}x{} in {:.1} ms", out.w, out.h, t.elapsed().as_secs_f64() * 1000.0);
    image::save_buffer(&a[3], &px, out.w as u32, out.h as u32, image::ExtendedColorType::Rgb8).unwrap();
}
