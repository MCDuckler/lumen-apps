"""Black-and-white stocks and paper for the film simulation, derived from the baked colour data.

spektrafilm has no black-and-white profiles. A silver negative is one panchromatic emulsion
with a spectrally flat (neutral) density, so it fits the three-layer model as three identical
layers: the same sensitivity, the same characteristic curve, neutral channel densities that sum
to a flat spectrum, a clear base, no DIR couplers and monochrome grain. The paper likewise:
identical layers with a blue-green (multigrade) sensitivity and a neutral-to-warm silver image.

Run with the spektrafilm reference environment (it computes the spectral-upsampling LUT):

    ~/.cache/p3k-film-ref/venv/bin/python -I render/tools/bw_bake.py render/data/film

Shapes follow the makers' datasheets approximately (Ilford HP5 Plus and Kodak Tri-X 400
spectral sensitivity, characteristic curves in stock developers; Ilford Multigrade FB).
"""

import json
import sys
from pathlib import Path

import numpy as np
from spektrafilm.profiles.io import load_profile
from spektrafilm.runtime.params_builder import digest_params, init_params
from spektrafilm.utils.spectral_upsampling import compute_hanatos2025_tc_lut, rgb_to_raw_hanatos2025

WL = np.arange(380, 781, 5, dtype=float)  # spektrafilm's spectral shape (81 samples)
BASE = "kodak_portra_400"
BASE_PAPER = "kodak_portra_endura"


def arr(a, nd=6):
    return np.round(np.asarray(a, dtype=float), nd).tolist()


def smoothstep(e0, e1, x):
    t = np.clip((x - e0) / (e1 - e0), 0, 1)
    return t * t * (3 - 2 * t)


def panchromatic(red_cut: float, red_lift: float, dip: float) -> np.ndarray:
    """Relative spectral sensitivity: rises from the UV, broad plateau with the green dip of
    panchromatic emulsions near 500 nm, falls off past `red_cut`."""
    s = smoothstep(360, 410, WL) * (1 - smoothstep(red_cut - 20, red_cut + 25, WL))
    s *= 1 - dip * np.exp(-(((WL - 505) / 28) ** 2))
    s *= 1 + red_lift * np.exp(-(((WL - 620) / 35) ** 2))
    return s


def bw_film(base: dict, out: Path, stock: str, name: str, sens: np.ndarray, gain: float, grain_area: float, base_d: float) -> dict:
    p = load_profile(BASE)
    params = digest_params(init_params(film_profile=BASE, print_profile=BASE_PAPER))
    s = params.settings
    adaptation = p.hanatos2025_adaptation()
    adaptation.apply_window = s.apply_hanatos2025_adaptation_window
    adaptation.apply_surface = s.apply_hanatos2025_adaptation_surface
    adaptation.spectral_gaussian_blur = s.spectral_gaussian_blur
    sens3 = np.repeat(sens[:, None], 3, axis=1)
    lut = compute_hanatos2025_tc_lut(sens3, adaptation, params.io.input_gamut_compress)
    white = rgb_to_raw_hanatos2025(np.ones((1, 1, 3)), sens3, color_space="sRGB", apply_cctf_decoding=False,
                                   reference_illuminant=p.info.reference_illuminant, tc_lut=lut)[0, 0]
    # same exposure placement as the colour stock: white lands where its green layer's does
    k = base["raw_white"][1] / float(np.mean(white))
    lut = lut * k
    white = white * k
    lut.astype("<f4").tofile(out / f"{stock}.tc.f32")

    curves = np.asarray(base["density_curves"], dtype=float)
    mean = np.nanmean(curves, axis=1)
    lo = np.nanmin(mean)
    mono = lo + (mean - lo) * gain
    layers = np.asarray(base["density_curves_layers"], dtype=float)
    lmean = np.nanmean(layers, axis=1)
    f = dict(base)
    f.update({
        "stock": stock, "name": name, "target_print": "ilford_multigrade_fb",
        "monochrome": True,
        "tc_lut_size": int(lut.shape[0]),
        "raw_white": arr(white, 9),
        "density_curves": arr(np.repeat(mono[:, None], 3, axis=1)),
        "density_curves_layers": arr(np.repeat(lmean[:, None], 3, axis=1)),
        # silver: flat across the spectrum, the three layers together a neutral density
        "channel_density": arr(np.full((len(WL), 3), 1 / 3)),
        "base_density": arr(np.full(len(WL), base_d)),
        "spectral_mask": [1] * len(WL),
    })
    d = dict(base["dir_couplers"])
    d["active"] = False
    d["amount"] = 0.0
    f["dir_couplers"] = d
    h = dict(base["halation"])
    avg = lambda v: [float(np.mean(v))] * 3
    for key in ("scatter_core_um", "scatter_tail_um", "scatter_tail_weight", "halation_first_sigma_um"):
        h[key] = avg(h[key])
    h["halation_strength"] = [0.5 * float(np.mean(base["halation"]["halation_strength"]))] * 3
    f["halation"] = h
    g = dict(base["grain"])
    for key in ("particle_scale", "particle_scale_layers", "density_min", "uniformity"):
        g[key] = avg(g[key])
    g["particle_area_um2"] = grain_area
    g["blur_dye_clouds_um"] = 0.0  # silver grains, not dye clouds
    f["grain"] = g
    return f


def bw_paper(base: dict) -> dict:
    sens = np.asarray(base["sensitivity"], dtype=float)
    # multigrade: blue and green sensitive, no red (the safelight's side)
    mg = 0.5 * (sens[:, 1] + sens[:, 2])
    curves = np.asarray(base["density_curves"], dtype=float)
    mean = np.nanmean(curves, axis=1)
    lo, hi = np.nanmin(mean), np.nanmax(mean)
    mono = lo + (mean - lo) * (2.1 - lo) / (hi - lo)  # fibre paper Dmax ≈ 2.1
    p = dict(base)
    warm = 1 + 0.018 * (550 - WL) / 170  # a warm-tone image: a touch denser in the blue
    p.update({
        "stock": "ilford_multigrade_fb", "name": "Ilford Multigrade FB Warmtone",
        "sensitivity": arr(np.repeat(mg[:, None], 3, axis=1), 9),
        "density_curves": arr(np.repeat(mono[:, None], 3, axis=1)),
        "channel_density": arr(np.repeat((warm / 3)[:, None], 3, axis=1)),
        # cream fibre base: a little absorption in the blue
        "base_density": arr(0.03 + 0.012 * smoothstep(520, 400, WL)),
        "spectral_mask": [1] * len(WL),
    })
    return p


def main() -> None:
    out = Path(sys.argv[1])
    base = json.loads((out / f"{BASE}.film.json").read_text())
    films = [
        # HP5: flatter, a broad plateau, red cut-off near 660 nm
        bw_film(base, out, "ilford_hp5_plus", "Ilford HP5 Plus 400", panchromatic(655, 0.0, 0.18), 0.95, 0.42, 0.22),
        # Tri-X: a bit more contrast and a little more red
        bw_film(base, out, "kodak_tri_x_400", "Kodak Tri-X 400", panchromatic(665, 0.12, 0.12), 1.08, 0.38, 0.2),
    ]
    for f in films:
        (out / f"{f['stock']}.film.json").write_text(json.dumps(f))
    paper = bw_paper(json.loads((out / f"{BASE_PAPER}.paper.json").read_text()))
    (out / f"{paper['stock']}.paper.json").write_text(json.dumps(paper))
    print("baked", ", ".join(f["stock"] for f in films), "and", paper["stock"])


if __name__ == "__main__":
    main()
