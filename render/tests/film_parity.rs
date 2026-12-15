//! The Rust film core against reference spektrafilm (fixtures from tools/film_fixtures.py:
//! spatial and stochastic effects off, exact spectral maths, fixed exposure).

use p3k_render::film::{simulate, FilmSettings};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/film")
}

fn read_f32(name: &str) -> Vec<[f32; 3]> {
    let b = std::fs::read(dir().join(name)).unwrap();
    b.chunks_exact(12)
        .map(|c| {
            let f = |i: usize| f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
            [f(0), f(4), f(8)]
        })
        .collect()
}

fn dims(j: &serde_json::Value) -> (usize, usize) {
    (j["w"].as_u64().unwrap() as usize, j["h"].as_u64().unwrap() as usize)
}

fn settings(j: &serde_json::Value) -> FilmSettings {
    let mut s = FilmSettings::new(j["film"].as_str().unwrap(), j["paper"].as_str().unwrap());
    let f = |k: &str, d: f64| j.get(k).and_then(|v| v.as_f64()).unwrap_or(d);
    s.exposure_ev = f("exposure_ev", 0.0);
    s.couplers = f("couplers", 1.0);
    s.gamma = f("gamma", 1.0);
    s.print_exposure = f("print_exposure", 1.0);
    s.y_filter_shift = f("y_filter_shift", 0.0);
    s.m_filter_shift = f("m_filter_shift", 0.0);
    s.spatial = j.get("spatial").and_then(|v| v.as_bool()).unwrap_or(false);
    s.glare_percent = 0.0; // stochastic in spektrafilm, off in the fixtures
    s.grain = 0.0;
    s
}

/// (max, mean, 99th percentile) of |a − b| over all channels, in 8-bit steps, both clipped to
/// [0, 1] as displayed (the unsharp mask undershoots below 0 at the chart's hard edges, which
/// spektrafilm encodes to negative values and the Rust transfer clamps).
fn stats(a: &[[f32; 3]], b: &[[f32; 3]]) -> (f32, f32, f32) {
    let mut d: Vec<f32> = a.iter().zip(b).flat_map(|(x, y)| (0..3).map(move |c| (x[c].clamp(0.0, 1.0) - y[c].clamp(0.0, 1.0)).abs() * 255.0)).collect();
    let mean = d.iter().sum::<f32>() / d.len() as f32;
    d.sort_by(|x, y| x.partial_cmp(y).unwrap());
    (d[d.len() - 1], mean, d[d.len() * 99 / 100])
}

fn cases() -> Vec<(String, serde_json::Value)> {
    let mut v: Vec<_> = std::fs::read_dir(dir())
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().into_string().ok()?;
            let case = n.strip_suffix(".json")?.to_string();
            let j: serde_json::Value = serde_json::from_slice(&std::fs::read(dir().join(&n)).ok()?).ok()?;
            j.get("input")?;
            Some((case, j))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[test]
fn exact_matches_spektrafilm() {
    let mut bad = Vec::new();
    for (case, j) in cases() {
        let input = read_f32(j["input"].as_str().unwrap());
        let want = read_f32(&format!("{case}.out.f32"));
        let (w, h) = dims(&j);
        let got = simulate(&input, w, h, &settings(&j), None).expect("stock");
        let (max, mean, p99) = stats(&got, &want);
        println!("{case:44} max {max:6.3}  mean {mean:.4}  p99 {p99:.3}");
        // spatial: f32 filters against numba's f64 (and its fastmath IIR)
        let (max_ok, mean_ok) = if case.contains("spatial") { (2.0, 0.1) } else { (1.0, 0.1) };
        if max > max_ok || mean > mean_ok {
            bad.push(format!("{case}: max {max:.3}, mean {mean:.4}"));
        }
    }
    assert!(bad.is_empty(), "differs from spektrafilm (8-bit steps):\n{}", bad.join("\n"));
}

#[test]
fn table_close_to_exact() {
    for (case, j) in cases().into_iter().filter(|(c, _)| c.starts_with("photo__")) {
        let input = read_f32(j["input"].as_str().unwrap());
        let s = settings(&j);
        let (w, h) = dims(&j);
        let exact = simulate(&input, w, h, &s, None).unwrap();
        for n in [33, 49, 65] {
            let t = std::time::Instant::now();
            let got = simulate(&input, w, h, &s, Some(n)).unwrap();
            let (max, mean, p99) = stats(&got, &exact);
            println!("{case:44} n={n} max {max:6.3}  mean {mean:.4}  p99 {p99:.3}  {:?}", t.elapsed());
        }
    }
}

/// Grain statistics on flat densities against reference spektrafilm (`apply_grain`, fast
/// stats; tools/film_grain_fixture.py): standard deviation within 5 %, mean as the reference's
/// or nearer the input density (the reference drifts up to +0.015 at small pixels from its
/// rounded normal approximations; the Rust sampler draws one exact Poisson per sub-layer).
#[test]
fn grain_statistics_match_spektrafilm() {
    let cases: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(dir().join("grain_stats.json")).unwrap()).unwrap();
    let n = 384;
    let mut bad = Vec::new();
    for c in &cases {
        let f = p3k_render::film::film(c["film"].as_str().unwrap()).unwrap();
        let (px, d) = (c["pixel_um"].as_f64().unwrap(), c["density"].as_f64().unwrap() as f32);
        let g = p3k_render::film::grain::Grain::for_film(&f, px, 1.0);
        let mut dens = vec![[d; 3]; n * n];
        g.apply(&mut dens, n, n, 1.0, 7);
        let core: Vec<[f32; 3]> = (8..n - 8).flat_map(|y| dens[y * n + 8..y * n + n - 8].to_vec()).collect();
        for ch in 0..3 {
            let m = core.iter().map(|v| v[ch] as f64).sum::<f64>() / core.len() as f64;
            let sd = (core.iter().map(|v| (v[ch] as f64 - m).powi(2)).sum::<f64>() / core.len() as f64).sqrt();
            let (wm, wsd) = (c["mean"][ch].as_f64().unwrap(), c["sd"][ch].as_f64().unwrap());
            let r = sd / wsd;
            println!("{:20} {px:5.2} µm d {d:.2} ch {ch}: mean {m:.4}/{wm:.4} sd {sd:.5}/{wsd:.5} ({r:.3})", c["film"].as_str().unwrap());
            let mean_ok = (m - wm).abs() <= 0.003 || (m - d as f64).abs() < (wm - d as f64).abs();
            if !mean_ok || !(0.95..1.05).contains(&r) {
                bad.push(format!("{} {px:.1} µm d {d} ch {ch}: mean {m:.4} vs {wm:.4}, sd ×{r:.3}", c["film"]));
            }
        }
    }
    assert!(bad.is_empty(), "grain differs from spektrafilm:\n{}", bad.join("\n"));
}
