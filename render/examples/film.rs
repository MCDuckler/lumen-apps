//! Render a linear 16-bit ProPhoto PNG (the server's /base_linear) through a film stock.
//!     cargo run --release --example film -- IN.png OUT.jpg FILM PAPER [EV]
//! With P3K_FILM_TIMING set, also times re-renders after an exposure and a filter change.

use p3k_render::film::{auto_exposure_ev, FilmPipeline, FilmSettings};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let img = image::open(&a[1]).expect("input").to_rgb32f();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px: Vec<[f32; 3]> = img.pixels().map(|p| p.0).collect();
    let mut s = FilmSettings::new(&a[3], &a[4]);
    s.exposure_ev = a.get(5).map(|v| v.parse().unwrap()).unwrap_or(0.0);
    s.auto_ev = auto_exposure_ev(&px, w, h);
    let mut pipe = FilmPipeline::default();
    let t = Instant::now();
    let out = pipe.render(1, &px, w, h, &s, Some(49)).expect("unknown stock");
    println!("{w}x{h} auto {:+.2} EV, full {:?}", s.auto_ev, t.elapsed());
    let bytes: Vec<u8> = out.iter().flat_map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect();
    image::save_buffer(&a[2], &bytes, w as u32, h as u32, image::ColorType::Rgb8).unwrap();
    if std::env::var_os("P3K_FILM_TIMING").is_some() {
        s.exposure_ev += 0.3;
        let t = Instant::now();
        pipe.render(1, &px, w, h, &s, Some(49));
        println!("after exposure change {:?}", t.elapsed());
        s.y_filter_shift += 5.0;
        let t = Instant::now();
        pipe.render(1, &px, w, h, &s, Some(33));
        println!("after filter change (33³) {:?}", t.elapsed());
        let t = Instant::now();
        pipe.render(1, &px, w, h, &s, Some(33));
        println!("no change {:?}", t.elapsed());
    }
}
