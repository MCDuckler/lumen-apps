//! Builds the C shim over LibRaw and lensfun and links both (system libraries, pkg-config).
fn main() {
    println!("cargo:rerun-if-changed=csrc/shim.c");
    let mut b = cc::Build::new();
    b.file("csrc/shim.c").warnings(true);
    for (lib, min) in [("libraw_r", "0.21"), ("lensfun", "0.3.2")] {
        let l = pkg_config::Config::new()
            .atleast_version(min)
            .probe(lib)
            .unwrap_or_else(|e| panic!("{lib} >= {min} is needed to build the engine: {e}"));
        b.includes(&l.include_paths);
    }
    b.compile("p3kshim");
}
