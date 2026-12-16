//! The baked stock data (tools/film_bake.py → data/film), embedded. Regenerate this list
//! when stocks are added: it mirrors the data/film directory.

pub(crate) static COMMON: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/common.json"));
pub(crate) static NEUTRAL: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/neutral_filters.json"));

/// (stock id, film json, tc LUT)
pub static FILMS: &[(&str, &[u8], &[u8])] = &[
    ("fujifilm_c200", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_c200.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_c200.tc.f32"))),
    ("fujifilm_pro_400h", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_pro_400h.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_pro_400h.tc.f32"))),
    ("fujifilm_xtra_400", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_xtra_400.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_xtra_400.tc.f32"))),
    ("ilford_hp5_plus", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/ilford_hp5_plus.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/ilford_hp5_plus.tc.f32"))),
    ("kodak_ektar_100", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ektar_100.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ektar_100.tc.f32"))),
    ("kodak_gold_200", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_gold_200.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_gold_200.tc.f32"))),
    ("kodak_portra_160", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_160.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_160.tc.f32"))),
    ("kodak_portra_400", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_400.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_400.tc.f32"))),
    ("kodak_portra_800", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800.tc.f32"))),
    ("kodak_portra_800_push1", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800_push1.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800_push1.tc.f32"))),
    ("kodak_portra_800_push2", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800_push2.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_800_push2.tc.f32"))),
    ("kodak_ultramax_400", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ultramax_400.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ultramax_400.tc.f32"))),
    ("kodak_verita_200d", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_verita_200d.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_verita_200d.tc.f32"))),
    ("kodak_vision3_200t", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_200t.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_200t.tc.f32"))),
    ("kodak_vision3_250d", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_250d.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_250d.tc.f32"))),
    ("kodak_vision3_500t", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_500t.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_500t.tc.f32"))),
    ("kodak_vision3_50d", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_50d.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_vision3_50d.tc.f32"))),
    ("kodak_tri_x_400", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_tri_x_400.film.json")), include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_tri_x_400.tc.f32"))),
];

/// (stock id, paper json)
pub static PAPERS: &[(&str, &[u8])] = &[
    ("ilford_multigrade_fb", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/ilford_multigrade_fb.paper.json"))),
    ("fujifilm_crystal_archive_typeii", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/fujifilm_crystal_archive_typeii.paper.json"))),
    ("kodak_2383", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_2383.paper.json"))),
    ("kodak_2393", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_2393.paper.json"))),
    ("kodak_ektacolor_edge", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ektacolor_edge.paper.json"))),
    ("kodak_endura_premier", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_endura_premier.paper.json"))),
    ("kodak_portra_endura", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_portra_endura.paper.json"))),
    ("kodak_supra_endura", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_supra_endura.paper.json"))),
    ("kodak_ultra_endura", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/film/kodak_ultra_endura.paper.json"))),
];
