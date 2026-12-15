//! cargo run --release --example bench [-- W H]: times the pipeline on a synthetic image.
use p3k_render::{render, Image, Recipe};
use std::time::Instant;

fn main() {
    let a: Vec<usize> = std::env::args().skip(1).filter_map(|s| s.parse().ok()).collect();
    let (w, h) = (a.first().copied().unwrap_or(6000), a.get(1).copied().unwrap_or(4000));
    let mut img = Image::new(w, h);
    for (i, p) in img.px.iter_mut().enumerate() {
        let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
        *p = [x, y, (x + y) / 2.0];
    }
    let light = Recipe { exposure: 0.4, contrast: 0.2, saturation: 0.2, vibrance: 0.2, highlights: -0.3, shadows: 0.3, ..Recipe::default() };
    let heavy = Recipe {
        wb_temp: 6500,
        hsl: (0..24).map(|i| if i % 4 == 0 { 0.3 } else { 0.0 }).collect(),
        dehaze: 0.3,
        bw_amount: 0.5,
        bw_mixer: vec![0.3; 8],
        split_shadow_sat: 0.3,
        vignette_amount: -0.4,
        halation_amount: 0.5,
        bloom_amount: 0.4,
        grain_amount: 0.3,
        grain_roughness: 0.5,
        rotation: 90,
        ..light.clone()
    };
    for (name, r) in [("light", &light), ("heavy", &heavy)] {
        let _ = render(&img, r, None);
        let t = Instant::now();
        let n = 3;
        for _ in 0..n {
            std::hint::black_box(render(&img, r, None));
        }
        println!("{w}x{h} {name}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }
}
