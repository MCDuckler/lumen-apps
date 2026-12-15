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
