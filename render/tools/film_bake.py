"""Bake spektrafilm's stock data for p3k-render's film module (plan plans/film-sim.md, F2).

Everything that depends only on the stock (spectral upsampling LUT, curves, spectra, colour
matrices, neutral print filters, the output gamut table) is computed here with the reference
Python code and written to render/data/film/. Everything that depends on user settings
(exposure, couplers, enlarger filtration, print exposure) is done at runtime in Rust.

    ~/.cache/p3k-film-ref/venv/bin/python -I film_bake.py OUT_DIR

Data licence: CC BY-SA 4.0 (spektrafilm profiles, Andrea Volpato); the licence file is copied
next to the data.
"""

import json
import shutil
import sys
from pathlib import Path

import colour
import numpy as np

import spektrafilm
from spektrafilm.config import SPECTRAL_SHAPE, STANDARD_OBSERVER_CMFS
from spektrafilm.model.color_filters import custom_dichroic_filters
from spektrafilm.model.illuminants import standard_illuminant
from spektrafilm.profiles.io import load_profile
from spektrafilm.runtime.params_builder import digest_params, init_params
from spektrafilm.utils import gamut_compression as gc
from spektrafilm.utils.io import read_neutral_print_filters
from spektrafilm.utils.morph_curves import apply_print_curves_morph
from spektrafilm.utils.spectral_upsampling import _illuminant_to_xy, compute_hanatos2025_tc_lut, rgb_to_raw_hanatos2025

DATA = Path(spektrafilm.__file__).parent / "data"
ENLARGER_ILLUMINANT = "TH-KG3"
INPUT_SPACE = "ProPhoto RGB"
OUTPUT_SPACE = "sRGB"


def arr(a, nd=6):
    return np.round(np.asarray(a, dtype=float), nd).tolist()


def stocks(kind: str):
    out = []
    for f in sorted((DATA / "profiles").glob("*.json")):
        p = load_profile(f.stem)
        if kind == "film" and p.info.stage == "filming" and p.info.type == "negative":
            out.append(p)
        if kind == "paper" and p.info.stage == "printing":
            out.append(p)
    return out


def spectral(p) -> dict:
    """channel/base density with spektrafilm's NaN rule: density_to_light sets light to 0 where the
    spectral density is NaN, so those wavelengths drop out of every integral (mask 0)."""
    cd = np.asarray(p.data.channel_density, dtype=float)
    base = np.asarray(p.data.base_density, dtype=float)
    mask = np.isfinite(cd).all(axis=1) & np.isfinite(base)
    return {"channel_density": arr(np.nan_to_num(cd)), "base_density": arr(np.nan_to_num(base)),
            "spectral_mask": mask.astype(int).tolist()}


def rgb_to_xyz_matrix(space: str, illuminant_xy, cat: str) -> np.ndarray:
    """colour.RGB_to_XYZ is linear for cctf off: read its matrix off the identity."""
    m = colour.RGB_to_XYZ(np.eye(3), colourspace=space, illuminant=illuminant_xy,
                          apply_cctf_decoding=False, chromatic_adaptation_transform=cat)
    return np.asarray(m).T  # xyz = M @ rgb


def xyz_to_rgb_matrix(space: str, illuminant_xy) -> np.ndarray:
    m = colour.XYZ_to_RGB(np.eye(3), colourspace=space, illuminant=illuminant_xy, apply_cctf_encoding=False)
    return np.asarray(m).T  # rgb = M @ xyz


def bake_film(p, out: Path) -> dict:
    params = digest_params(init_params(film_profile=p.info.stock, print_profile=p.info.target_print))
    s = params.settings
    adaptation = p.hanatos2025_adaptation()
    adaptation.apply_window = s.apply_hanatos2025_adaptation_window
    adaptation.apply_surface = s.apply_hanatos2025_adaptation_surface
    adaptation.spectral_gaussian_blur = s.spectral_gaussian_blur
    sensitivity = np.nan_to_num(10 ** np.asarray(p.data.log_sensitivity))
    tc_lut = compute_hanatos2025_tc_lut(sensitivity, adaptation, params.io.input_gamut_compress)
    n = tc_lut.shape[0]
    tc_lut.astype("<f4").tofile(out / f"{p.info.stock}.tc.f32")
    ref_xy = _illuminant_to_xy(p.info.reference_illuminant)
    # film raw of linear sRGB white (1, 1, 1): the print is balanced on 0.184 x this
    raw_white = rgb_to_raw_hanatos2025(np.ones((1, 1, 3)), sensitivity, color_space="sRGB",
                                       apply_cctf_decoding=False,
                                       reference_illuminant=p.info.reference_illuminant, tc_lut=tc_lut)[0, 0]
    d, h, g = params.film_render.dir_couplers, params.film_render.halation, params.film_render.grain
    return {
        "stock": p.info.stock, "name": p.info.name, "type": p.info.type, "use": p.info.use,
        "target_print": p.info.target_print,
        "reference_illuminant": p.info.reference_illuminant, "reference_xy": arr(ref_xy, 8),
        "viewing_illuminant": p.info.viewing_illuminant,
        # xyz (adapted to the stock's reference white) = M @ linear ProPhoto
        "xyz_from_input": arr(rgb_to_xyz_matrix(INPUT_SPACE, ref_xy, "CAT16"), 9),
        "tc_lut_size": n,
        "raw_white": arr(raw_white, 9),
        "log_exposure": arr(p.data.log_exposure),
        "density_curves": arr(p.data.density_curves),
        "density_curves_layers": arr(p.data.density_curves_layers),
        **spectral(p),
        "dir_couplers": {
            "active": d.active, "amount": d.amount, "inhibition_samelayer": d.inhibition_samelayer,
            "inhibition_interlayer": d.inhibition_interlayer,
            "gamma_samelayer_rgb": list(d.gamma_samelayer_rgb),
            "gamma_interlayer_r_to_gb": list(d.gamma_interlayer_r_to_gb),
            "gamma_interlayer_g_to_rb": list(d.gamma_interlayer_g_to_rb),
            "gamma_interlayer_b_to_rg": list(d.gamma_interlayer_b_to_rg),
            "diffusion_size_um": d.diffusion_size_um, "diffusion_tail_um": d.diffusion_tail_um,
            "diffusion_tail_weight": d.diffusion_tail_weight,
        },
        "halation": {
            "scatter_core_um": list(h.scatter_core_um), "scatter_tail_um": list(h.scatter_tail_um),
            "scatter_tail_weight": list(h.scatter_tail_weight),
            "halation_strength": list(h.halation_strength),
            "halation_first_sigma_um": list(h.halation_first_sigma_um),
            "halation_n_bounces": h.halation_n_bounces, "halation_bounce_decay": h.halation_bounce_decay,
        },
        "grain": {
            "particle_area_um2": g.particle_area_um2, "particle_scale": list(g.particle_scale),
            "particle_scale_layers": list(g.particle_scale_layers), "density_min": list(g.density_min),
            "uniformity": list(g.uniformity), "blur": g.blur, "blur_dye_clouds_um": g.blur_dye_clouds_um,
            "micro_structure": list(g.micro_structure),
        },
    }


def bake_paper(p) -> dict:
    curves = apply_print_curves_morph(p.data.log_exposure, p.data.density_curves_model,
                                      init_params().print_render.density_curves_morph,
                                      profile_type=p.info.type)
    view_xy = colour.XYZ_to_xy(np.sum(standard_illuminant(p.info.viewing_illuminant)[:, None]
                                      * STANDARD_OBSERVER_CMFS[:], axis=0))
    return {
        "stock": p.info.stock, "name": p.info.name, "type": p.info.type,
        "viewing_illuminant": p.info.viewing_illuminant,
        "log_exposure": arr(p.data.log_exposure),
        "density_curves": arr(curves),
        "sensitivity": arr(np.nan_to_num(10 ** np.asarray(p.data.log_sensitivity)), 9),
        **spectral(p),
        # linear output RGB = M @ xyz (CAT02 from the viewing white, as colour.XYZ_to_RGB does)
        "output_from_xyz": arr(xyz_to_rgb_matrix(OUTPUT_SPACE, view_xy), 9),
    }


def bake_common() -> dict:
    illum = {k: arr(standard_illuminant(k), 8) for k in ["TH-KG3", "D50", "D55", "D65", "T", "K75P"]}
    L_grid, h_grid, table = gc._get_output_c_max_table("cam16ucs", OUTPUT_SPACE)
    xyz_w = gc._output_cs_whitepoint_xyz(OUTPUT_SPACE)
    spec = init_params().io.output_gamut_compress
    # CAM16-UCS reference vectors for the Rust port
    rng = np.random.default_rng(3)
    xyz = np.concatenate([rng.uniform(0.0, 1.2, (40, 3)), [[1e-4, 1e-4, 1e-4], list(xyz_w)]])
    jab = colour.XYZ_to_CAM16UCS(xyz, XYZ_w=xyz_w, L_A=gc._CAM16UCS_L_A, Y_b=gc._CAM16UCS_Y_B)
    # whole output compression on a few RGB values, for the Rust port
    rgb_in = np.concatenate([rng.uniform(-0.1, 1.4, (40, 3)), [[0.18, 0.18, 0.18], [1.3, 0.2, 0.05]]])
    rgb_out = gc.compress_rgb(rgb_in, spec, output_color_space=OUTPUT_SPACE)
    return {
        "wavelengths": arr(SPECTRAL_SHAPE.wavelengths),
        "cmfs": arr(STANDARD_OBSERVER_CMFS[:], 8),
        "illuminants": illum,
        "enlarger_illuminant": ENLARGER_ILLUMINANT,
        "dichroic_filters_cmy": arr(custom_dichroic_filters.filters, 8),
        "output_space": OUTPUT_SPACE,
        "output_white_xyz": arr(xyz_w, 9),
        # the output compression's own RGB<->XYZ (output whitepoint, no adaptation)
        "output_to_xyz": arr(rgb_to_xyz_matrix(OUTPUT_SPACE, colour.RGB_COLOURSPACES[OUTPUT_SPACE].whitepoint, "CAT02"), 12),
        "xyz_to_output": arr(xyz_to_rgb_matrix(OUTPUT_SPACE, colour.RGB_COLOURSPACES[OUTPUT_SPACE].whitepoint), 12),
        "cam16": {"L_A": gc._CAM16UCS_L_A, "Y_b": gc._CAM16UCS_Y_B, "surround": "average"},
        "gamut": {
            "knee": list(spec.knee), "lightness_compression": list(spec.lightness_compression),
            "white_jp": gc._cam16ucs_white_Jp(OUTPUT_SPACE),
            "c_max_l": [float(L_grid[0]), float(L_grid[-1]), len(L_grid)],
            "c_max_h": [float(h_grid[0]), float(h_grid[1] - h_grid[0]), len(h_grid)],
            "c_max": arr(table, 5),
        },
        "tests": {
            "cam16ucs_xyz": arr(xyz, 9), "cam16ucs_jab": arr(jab, 9),
            "compress_in": arr(rgb_in, 9), "compress_out": arr(rgb_out, 9),
        },
    }


def main() -> None:
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    films = [bake_film(p, out) for p in stocks("film")]
    papers = [bake_paper(p) for p in stocks("paper")]
    db = read_neutral_print_filters()
    neutral = {
        paper["stock"]: {f["stock"]: db.get(paper["stock"], {}).get(ENLARGER_ILLUMINANT, {}).get(f["stock"])
                         for f in films}
        for paper in papers
    }
    for f in films:
        (out / f"{f['stock']}.film.json").write_text(json.dumps(f))
    for p in papers:
        (out / f"{p['stock']}.paper.json").write_text(json.dumps(p))
    (out / "common.json").write_text(json.dumps(bake_common()))
    (out / "neutral_filters.json").write_text(json.dumps(neutral, indent=1))
    shutil.copy(DATA / "license" / "SPEKTRAFILM_LICENSE.txt", out / "SPEKTRAFILM_LICENSE.txt")
    (out / "CHANGELOG.txt").write_text(
        "Derived from spektrafilm profiles (commit 3bb2c2d) by render/tools/film_bake.py:\n"
        "- negative films and print papers only; values rounded to 6 decimals\n"
        "- per-film tc LUT (hanatos2025 spectral upsampling x film sensitivity, window adaptation,\n"
        "  input gamut compression) precomputed as <stock>.tc.f32 (little-endian f32, N x N x 3)\n"
        "- paper density curves evaluated from the fitted model (morph inactive)\n"
        "- colour matrices, illuminant spectra, dichroic filters and the CAM16-UCS output chroma\n"
        "  table precomputed with colour-science\n"
    )
    print(f"{len(films)} films, {len(papers)} papers -> {out}")
    print("films:", ", ".join(f["stock"] for f in films))
    print("papers:", ", ".join(p["stock"] for p in papers))


if __name__ == "__main__":
    main()
