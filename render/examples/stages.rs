use p3k_render::{render, Image, Recipe};
use std::time::Instant;
fn main() {
    let (w, h) = (2048, 1365);
    let mut img = Image::new(w, h);
    for (i, p) in img.px.iter_mut().enumerate() {
        let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
        *p = [x, y, (x + y) / 2.0];
    }
    let base = Recipe::default();
    let cases: Vec<(&str, Recipe)> = vec![
        ("identity", base.clone()),
        ("wb", Recipe { wb_temp: 6500, ..base.clone() }),
        ("exposure", Recipe { exposure: 0.5, ..base.clone() }),
        ("hsl", Recipe { hsl: (0..24).map(|i| if i % 4 == 0 { 0.3 } else { 0.0 }).collect(), ..base.clone() }),
        ("bw mixer", Recipe { bw_amount: 0.5, bw_mixer: vec![0.3; 8], ..base.clone() }),
        ("vignette", Recipe { vignette_amount: -0.4, ..base.clone() }),
        ("halation", Recipe { halation_amount: 0.5, ..base.clone() }),
        ("bloom", Recipe { bloom_amount: 0.4, ..base.clone() }),
        ("grain", Recipe { grain_amount: 0.3, grain_roughness: 0.5, ..base.clone() }),
        ("rotate", Recipe { rotation: 90, ..base.clone() }),
    ];
    for (n, r) in cases {
        let _ = render(&img, &r, None);
        let t = Instant::now();
        for _ in 0..5 { std::hint::black_box(render(&img, &r, None)); }
        println!("{n:10} {:6.1} ms", t.elapsed().as_secs_f64() * 200.0);
    }
}
