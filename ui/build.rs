//! The bundled symbols (assets/symbols/*-symbolic.svg, Lucide, ISC) as a table for icons.rs.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=assets/symbols");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/symbols");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".svg"))
        .collect();
    names.sort();
    let mut out = String::from("pub static BUNDLED: &[(&str, &[u8])] = &[\n");
    for n in &names {
        let stem = n.trim_end_matches(".svg");
        out += &format!("    ({stem:?}, include_bytes!({:?})),\n", dir.join(n).to_string_lossy());
    }
    out += "];\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("symbols.rs"), out).unwrap();
}
