//! The Rust renderer against the Python server's pipeline (fixtures made by
//! tools/make_parity_fixtures.py from a synthetic source image). Grain is excluded (different
//! noise generator by design); everything else must match to within 8-bit rounding, with a
//! little slack for the blur stages and float32 order of operations.

use p3k_render::{lut::Lut, render, Image, Recipe};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn load(name: &str) -> Image {
    Image::from_dynamic(&image::open(dir().join(name)).unwrap())
}

#[test]
fn matches_python_pipeline() {
    let src = load("source.png");
    let lut = Lut::from_png(&std::fs::read(dir().join("hald.png")).unwrap()).unwrap();
    let cases: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(dir().join("cases.json")).unwrap()).unwrap();
    let mut bad = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let recipe: Recipe = serde_json::from_value(case["recipe"].clone()).unwrap();
        let got = render(&src, &recipe, recipe.lut.as_ref().map(|_| &lut));
        let want = load(&format!("{name}.png"));
        assert_eq!((got.w, got.h), (want.w, want.h), "{name}: size");
        let g = got.to_rgb8();
        let w = want.to_rgb8();
        let diffs: Vec<i32> = g.iter().zip(&w).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
        let max = *diffs.iter().max().unwrap();
        let mean = diffs.iter().sum::<i32>() as f64 / diffs.len() as f64;
        let over = diffs.iter().filter(|d| **d > 1).count() as f64 / diffs.len() as f64;
        println!("{name:28} max {max:3}  mean {mean:.4}  >1: {:.3}%", over * 100.0);
        let blur = name == "halation" || name == "bloom";
        let (max_ok, over_ok) = if blur { (2, 0.001) } else { (1, 0.0) };
        if max > max_ok || over > over_ok {
            bad.push(format!("{name}: max {max}, {:.3}% > 1", over * 100.0));
        }
    }
    assert!(bad.is_empty(), "differs from the Python pipeline:\n{}", bad.join("\n"));
}

#[test]
fn recipes_round_trip() {
    let cases: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(dir().join("cases.json")).unwrap()).unwrap();
    for case in &cases {
        let r: Recipe = serde_json::from_value(case["recipe"].clone()).unwrap();
        let back = serde_json::to_value(&r).unwrap();
        for (k, v) in case["recipe"].as_object().unwrap() {
            let b = &back[k];
            assert!(close(v, b), "{}: {k}: {v} → {b}", case["name"]);
        }
    }
}

fn close(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    match (a, b) {
        (Number(x), Number(y)) => (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-5,
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| close(p, q)),
        (Object(x), Object(y)) => x.iter().all(|(k, v)| y.get(k).is_some_and(|w| close(v, w))),
        _ => a == b,
    }
}

#[test]
fn sharpening_matches_python() {
    let src = load("source.png");
    let base = render(&src, &Recipe::default(), None);
    for (amt, file) in [(0.0, "sharpen_0.png"), (0.6, "sharpen_6.png")] {
        let mut px = base.to_rgb8();
        p3k_render::sharpen::output(&mut px, base.w, base.h, amt);
        let want = load(file).to_rgb8();
        let diffs: Vec<i32> = px.iter().zip(&want).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
        let max = *diffs.iter().max().unwrap();
        let over = diffs.iter().filter(|d| **d > 1).count() as f64 / diffs.len() as f64;
        println!("sharpen {amt}: max {max}, >1: {:.3}%", over * 100.0);
        assert!(max <= 2 && over < 0.001, "sharpen {amt}: max {max}, {:.3}% > 1", over * 100.0);
    }
}

fn rgb8(name: &str) -> (Vec<u8>, usize, usize) {
    let i = image::open(dir().join(name)).unwrap().to_rgb8();
    (i.width() as usize, i.height() as usize, i.into_raw()).into_parts()
}

trait Parts {
    fn into_parts(self) -> (Vec<u8>, usize, usize);
}
impl Parts for (usize, usize, Vec<u8>) {
    fn into_parts(self) -> (Vec<u8>, usize, usize) {
        (self.2, self.0, self.1)
    }
}

fn stats(name: &str, got: &[u8], want: &[u8]) -> (i32, f64) {
    let d: Vec<i32> = got.iter().zip(want).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
    let max = *d.iter().max().unwrap();
    let mean = d.iter().sum::<i32>() as f64 / d.len() as f64;
    println!("{name:28} max {max:3}  mean {mean:.4}");
    (max, mean)
}

#[test]
fn overlays_match_the_server() {
    use p3k_render::overlay::*;
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(dir().join("overlays.json")).unwrap()).unwrap();
    for (pid, p) in meta["leak_params"].as_object().unwrap() {
        let got = leak_params(pid, "warm-edge.png");
        assert_eq!(got.turns as u64, p["turns"].as_u64().unwrap(), "{pid}");
        assert_eq!(got.flip_x, p["flip_x"].as_bool().unwrap());
        assert_eq!(got.flip_y, p["flip_y"].as_bool().unwrap());
        assert_eq!(got.hue as i64, p["hue"].as_i64().unwrap());
        assert!((got.scale - p["scale"].as_f64().unwrap()).abs() < 1e-12);
        assert!((got.pan_x - p["pan_x"].as_f64().unwrap()).abs() < 1e-12);
        assert!((got.jitter - p["jitter"].as_f64().unwrap()).abs() < 1e-12);
    }
    let (base, w, h) = rgb8("sharpen_0.png");
    let identity = load("identity.png").to_rgb8();
    let _ = identity;
    let base8 = load("identity.png").to_rgb8();
    let _ = base;
    let leak = Rgba8::from_png(&std::fs::read(dir().join("leak.png")).unwrap()).unwrap();
    let mut got = base8.clone();
    light_leak(&mut got, w, h, &leak, 0.8, &leak_params("7da0707508b151b4", "warm-edge.png"));
    let (want, _, _) = rgb8("ov_leak.png");
    let (max, mean) = stats("light leak", &got, &want);
    assert!(max <= 3 && mean < 0.3, "light leak differs");

    let border = Rgba8::from_png(&std::fs::read(dir().join("border.png")).unwrap()).unwrap();
    let mut got = base8.clone();
    film_border(&mut got, w, h, &border);
    let (want, _, _) = rgb8("ov_border.png");
    let (max, mean) = stats("film border", &got, &want);
    assert!(max <= 2 && mean < 0.1, "film border differs");

    if let Ok(font) = std::fs::read(STAMP_FONT) {
        let mut got = base8.clone();
        date_stamp(&mut got, w, h, meta["stamp"].as_str().unwrap(), &font);
        let (want, _, _) = rgb8("ov_stamp.png");
        let (_, mean) = stats("date stamp (unhinted)", &got, &want);
        assert!(mean < 1.0, "date stamp far off");
    }
}
