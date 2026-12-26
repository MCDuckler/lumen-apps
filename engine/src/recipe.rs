//! Edit recipes as the database stores them: every field present, checked against its range,
//! and hashed exactly as the Python server hashed them (canonical JSON, SHA-256). The hash names
//! cached renders and published gallery files, so a different one would upload whole galleries
//! again.

use crate::http::{bad, Res};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const PIPELINE_VERSION: u32 = 3;
pub const FILM_VERSION: u32 = 1;
pub const THUMB_VERSION: u32 = 3;

enum F {
    /// default, min, max
    Num(f64, f64, f64),
    Int(i64, i64, i64),
    Bool(bool),
    Str(&'static str, usize),
    OptStr(usize),
    Nums(&'static [f64]),
}
use F::*;

const ZERO8: [f64; 8] = [0.0; 8];
const ZERO24: [f64; 24] = [0.0; 24];

const FIELDS: &[(&str, F)] = &[
    ("exposure", Num(0.0, -5.0, 5.0)),
    ("brightness", Num(0.0, -1.0, 1.0)),
    ("contrast", Num(0.0, -1.0, 1.0)),
    ("wb_temp", Int(5500, 2000, 12000)),
    ("wb_tint", Num(0.0, -1.0, 1.0)),
    ("highlights", Num(0.0, -1.0, 1.0)),
    ("shadows", Num(0.0, -1.0, 1.0)),
    ("whites", Num(0.0, -1.0, 1.0)),
    ("blacks", Num(0.0, -1.0, 1.0)),
    ("saturation", Num(0.0, -1.0, 1.0)),
    ("vibrance", Num(0.0, -1.0, 1.0)),
    ("sharpening", Num(0.0, 0.0, 1.0)),
    ("grain_amount", Num(0.0, 0.0, 1.0)),
    ("grain_size", Num(1.0, 0.5, 4.0)),
    ("grain_roughness", Num(0.0, 0.0, 1.0)),
    ("dehaze", Num(0.0, -1.0, 1.0)),
    ("bw_amount", Num(0.0, 0.0, 1.0)),
    ("bw_mixer", Nums(&ZERO8)),
    ("vignette_amount", Num(0.0, -1.0, 1.0)),
    ("vignette_feather", Num(0.5, 0.0, 1.0)),
    ("vignette_midpoint", Num(0.5, 0.0, 1.0)),
    ("vignette_roundness", Num(0.5, 0.0, 1.0)),
    ("matte", Num(0.0, 0.0, 1.0)),
    ("split_shadow_hex", Str("#1f3a7a", 9)),
    ("split_shadow_sat", Num(0.0, 0.0, 1.0)),
    ("split_highlight_hex", Str("#f0c878", 9)),
    ("split_highlight_sat", Num(0.0, 0.0, 1.0)),
    ("split_balance", Num(0.0, -1.0, 1.0)),
    ("halation_amount", Num(0.0, 0.0, 1.0)),
    ("halation_radius", Num(0.5, 0.0, 1.0)),
    ("bloom_amount", Num(0.0, 0.0, 1.0)),
    ("bloom_threshold", Num(0.7, 0.0, 1.0)),
    ("bloom_radius", Num(0.5, 0.0, 1.0)),
    ("light_leak", OptStr(128)),
    ("light_leak_amount", Num(0.5, 0.0, 1.0)),
    ("film_border", OptStr(128)),
    ("date_stamp", Bool(false)),
    ("date_stamp_text", OptStr(24)),
    ("rotation", Int(0, 0, 270)),
    ("straighten", Num(0.0, -45.0, 45.0)),
    ("tone_curve", Nums(&[0.0, 0.25, 0.5, 0.75, 1.0])),
    ("hsl", Nums(&ZERO24)),
];

const CROP: &[(&str, F)] = &[("x", Num(0.0, 0.0, 1.0)), ("y", Num(0.0, 0.0, 1.0)), ("w", Num(1.0, 1e-9, 1.0)), ("h", Num(1.0, 1e-9, 1.0))];
const LUT: &[(&str, F)] = &[("name", Str("", 128)), ("amount", Num(1.0, 0.0, 1.0))];
const EXPORT: &[(&str, F)] = &[("format", Str("jpeg", 8)), ("quality", Int(95, 50, 100))];
const FILM: &[(&str, F)] = &[
    ("stock", Str("", 64)),
    ("paper", OptStr(64)),
    ("auto_exposure", Bool(true)),
    ("negative_ev", Num(0.0, -3.0, 3.0)),
    ("print_ev", Num(0.0, -2.0, 2.0)),
    ("y_filter", Num(0.0, -60.0, 60.0)),
    ("m_filter", Num(0.0, -60.0, 60.0)),
    ("contrast", Num(1.0, 0.5, 1.6)),
    ("couplers", Num(1.0, 0.0, 2.0)),
    ("halation", Num(1.0, 0.0, 4.0)),
    ("grain", Num(1.0, 0.0, 2.0)),
    ("grain_size", Num(1.0, 0.5, 3.0)),
    ("format_mm", Num(36.0, 18.0, 130.0)),
    ("diffusion", Str("", 16)),
    ("diffusion_amount", Num(0.5, 0.0, 1.0)),
    ("diffusion_size", Num(1.0, 0.25, 4.0)),
];

fn fill(name: &str, spec: &[(&str, F)], v: &Value) -> Res<Map<String, Value>> {
    let Some(o) = v.as_object() else { return bad(422, format!("{name}: expected an object")) };
    let mut out = Map::new();
    for (k, f) in spec {
        let v = o.get(*k);
        let fail = |what: &str| bad::<Value>(422, format!("{name}.{k}: {what}"));
        let val = match (f, v) {
            (Num(d, ..), None) => json!(d),
            (Num(_, lo, hi), Some(v)) => match v.as_f64() {
                Some(x) if x >= *lo && x <= *hi => json!(x),
                Some(_) => fail(&format!("must be between {lo} and {hi}"))?,
                None => fail("must be a number")?,
            },
            (Int(d, ..), None) => json!(d),
            (Int(_, lo, hi), Some(v)) => match v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)) {
                Some(x) if x >= *lo && x <= *hi => json!(x),
                Some(_) => fail(&format!("must be between {lo} and {hi}"))?,
                None => fail("must be a whole number")?,
            },
            (Bool(d), None) => json!(d),
            (Bool(_), Some(v)) => match v.as_bool() {
                Some(b) => json!(b),
                None => fail("must be true or false")?,
            },
            (Str(d, _), None) => json!(d),
            (Str(_, max), Some(v)) => match v.as_str() {
                Some(s) if s.chars().count() <= *max => json!(s),
                _ => fail("must be a short text")?,
            },
            (OptStr(_), None | Some(Value::Null)) => Value::Null,
            (OptStr(max), Some(v)) => match v.as_str() {
                Some(s) if s.chars().count() <= *max => json!(s),
                _ => fail("must be a short text")?,
            },
            (Nums(d), None) => json!(d),
            (Nums(_), Some(v)) => match v.as_array().map(|a| a.iter().map(Value::as_f64).collect::<Option<Vec<f64>>>()) {
                Some(Some(a)) => json!(a),
                _ => fail("must be a list of numbers")?,
            },
        };
        out.insert(k.to_string(), val);
    }
    Ok(out)
}

fn slug(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Every known field with its default filled in; unknown ones dropped; 422 when out of range.
pub fn normalize(v: &Value) -> Res<Value> {
    let mut o = fill("recipe", FIELDS, v)?;
    if ![0, 90, 180, 270].contains(&o["rotation"].as_i64().unwrap_or(0)) {
        return bad(422, "rotation must be one of 0, 90, 180, 270");
    }
    let empty = json!({});
    let part = |k: &str| v.get(k).filter(|x| !x.is_null());
    let crop = fill("crop", CROP, part("crop").unwrap_or(&empty))?;
    let c = |k: &str| crop[k].as_f64().unwrap_or(0.0);
    if c("x") + c("w") > 1.0001 || c("y") + c("h") > 1.0001 {
        return bad(422, "crop exceeds image bounds");
    }
    o.insert("crop".into(), Value::Object(crop));
    let lut = part("lut").map(|l| fill("lut", LUT, l)).transpose()?;
    if lut.as_ref().is_some_and(|l| l["name"] == "") {
        return bad(422, "lut.name is required");
    }
    o.insert("lut".into(), lut.map_or(Value::Null, Value::Object));
    let film = part("film").map(|f| fill("film", FILM, f)).transpose()?;
    if let Some(f) = &film {
        if !f["stock"].as_str().is_some_and(slug) || f["paper"].as_str().is_some_and(|p| !slug(p)) {
            return bad(422, "film.stock and film.paper must be stock names");
        }
        if !["", "promist", "black_promist", "glimmer"].contains(&f["diffusion"].as_str().unwrap_or("")) {
            return bad(422, "film.diffusion is not a known filter");
        }
    }
    o.insert("film".into(), film.map_or(Value::Null, Value::Object));
    let ex = part("export").unwrap_or(&empty);
    let mut export = fill("export", EXPORT, ex)?;
    export.insert("long_edge".into(), match ex.get("long_edge").filter(|x| !x.is_null()).map(|x| x.as_i64()) {
        None => Value::Null,
        Some(Some(n)) if (256..=16384).contains(&n) => json!(n),
        _ => return bad(422, "export.long_edge must be between 256 and 16384"),
    });
    o.insert("export".into(), Value::Object(export));
    Ok(Value::Object(o))
}

pub fn default() -> Value {
    normalize(&json!({})).unwrap_or_default()
}

pub fn has_film(r: &Value) -> bool {
    !r["film"].is_null()
}

/// The renderer's form.
pub fn typed(r: &Value) -> p3k_render::Recipe {
    p3k_render::Recipe::from_json(r)
}

pub fn field_names() -> impl Iterator<Item = &'static str> {
    FIELDS.iter().map(|(k, _)| *k).chain(["crop", "lut", "film", "export"])
}

// ------------------------------------------------------------------ hashing

/// A float as Python's `repr` writes it (shortest round trip, exponent below 1e-4 and from 1e16).
fn py_float(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let e = format!("{f:e}");
    let (m, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..16).contains(&exp) {
        let s = format!("{f}");
        return if s.contains('.') { s } else { s + ".0" };
    }
    format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

fn py_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// `json.dumps(v, sort_keys=True, separators=(",", ":"))`
pub fn py_json(v: &Value) -> String {
    fn go(v: &Value, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) if n.is_f64() => out.push_str(&py_float(n.as_f64().unwrap_or(0.0))),
            Value::Number(n) => out.push_str(&n.to_string()),
            Value::String(s) => py_str(s, out),
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    go(x, out);
                }
                out.push(']');
            }
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                out.push('{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    py_str(k, out);
                    out.push(':');
                    go(&o[k], out);
                }
                out.push('}');
            }
        }
    }
    let mut s = String::new();
    go(v, &mut s);
    s
}

pub fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

/// Identity of a normalized recipe's render.
pub fn hash(r: &Value) -> String {
    let mut o = r.as_object().cloned().unwrap_or_default();
    // Added later, no-ops at their default: left out so older hashes stay valid.
    for k in ["brightness", "straighten"] {
        if o.get(k).and_then(Value::as_f64) == Some(0.0) {
            o.remove(k);
        }
    }
    let film = !r["film"].is_null();
    let mut s = format!("v{PIPELINE_VERSION}:{}", py_json(&Value::Object(o)));
    if film {
        s += &format!(":film{FILM_VERSION}");
    }
    sha_hex(s.as_bytes())
}

/// Identity of the film stage alone (film block + what acts before it + size).
pub fn print_hash(r: &Value, long_edge: usize) -> String {
    let d = json!({"exposure": r["exposure"], "wb_temp": r["wb_temp"], "wb_tint": r["wb_tint"], "film": r["film"]});
    sha_hex(format!("{}:film{FILM_VERSION}:{long_edge}", py_json(&d)).as_bytes())[..24].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_like_python() {
        for (f, s) in [(0.1, "0.1"), (1.0, "1.0"), (-0.05, "-0.05"), (1e-5, "1e-05"), (0.0001, "0.0001"), (1.5e-7, "1.5e-07"), (36.0, "36.0")] {
            assert_eq!(py_float(f), s);
        }
    }

    /// Hashes computed by the Python server for the same recipes (tests/fixtures/hashes.json).
    #[test]
    fn hashes_match_the_python_server() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/hashes.json")).unwrap();
        // P3K_HASHES: more of them, from a library that can't be in the repository.
        let more: Value = std::env::var("P3K_HASHES").map_or(json!([]), |p| serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap());
        for c in more.as_array().unwrap().iter().chain(v.as_array().unwrap()) {
            assert_eq!(hash(&normalize(&c["recipe"]).unwrap()), c["hash"].as_str().unwrap(), "{}", c["recipe"]);
        }
    }

    #[test]
    fn refuses_nonsense() {
        assert!(normalize(&json!({"exposure": 9})).is_err());
        assert!(normalize(&json!({"rotation": 45})).is_err());
        assert!(normalize(&json!({"crop": {"x": 0.5, "w": 0.8}})).is_err());
        assert_eq!(normalize(&json!({"exposure": 1, "nope": 3})).unwrap()["nope"], Value::Null);
    }
}
