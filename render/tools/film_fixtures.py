"""Parity fixtures for p3k-render's film colour core (plans/film-sim.md, F2).

Runs the reference spektrafilm with stochastic effects off (no grain, glare) and, unless a case
says "spatial", spatial effects off too (halation, DIR diffusion, unsharp mask), exact spectral maths (no enlarger/scanner LUTs),
fixed exposure, on a synthetic chart and a small real photo. Writes, per case:
    <case>.json      settings
    <case>.in.f32    linear ProPhoto input, H x W x 3 little-endian f32
    <case>.out.f32   reference output: sRGB-encoded, H x W x 3

    ~/.cache/p3k-film-ref/venv/bin/python -I film_fixtures.py OUT_DIR [LINEAR_BASE.png]
"""

import json
import struct
import sys
import zlib
from pathlib import Path

import numpy as np

from spektrafilm import init_params, simulate

CASES = [
    # name, film, paper, ev, settings overrides
    ("portra400_endura", "kodak_portra_400", "kodak_portra_endura", 0.0, {}),
    ("portra400_endura_ev+1_filters", "kodak_portra_400", "kodak_portra_endura", 1.0,
     {"y_filter_shift": 8.0, "m_filter_shift": -5.0, "print_exposure": 1.3}),
    ("portra400_endura_nocouplers", "kodak_portra_400", "kodak_portra_endura", 0.0, {"couplers": 0.0}),
    ("gold200_endura_ev-1", "kodak_gold_200", "kodak_portra_endura", -1.0, {}),
    ("c200_crystal", "fujifilm_c200", "fujifilm_crystal_archive_typeii", 0.0, {}),
    ("vision3_250d_2383", "kodak_vision3_250d", "kodak_2383", 0.5, {}),
    ("ektar100_endura_gamma", "kodak_ektar_100", "kodak_portra_endura", 0.0, {"gamma": 1.2}),
    # spatial effects on (halation, scatter, coupler diffusion, scanner unsharp mask)
    ("spatial_portra400_endura", "kodak_portra_400", "kodak_portra_endura", 0.0, {"spatial": True}),
    ("spatial_c200_crystal_ev+1", "fujifilm_c200", "fujifilm_crystal_archive_typeii", 1.0, {"spatial": True}),
    ("spatial_vision3_500t_2383", "kodak_vision3_500t", "kodak_2383", 0.0, {"spatial": True}),
]


def chart() -> np.ndarray:
    """Linear ProPhoto test chart, 64 x 48: grey ramp over 14 stops, hue sweeps at three
    saturations and two exposures, and a few extreme colours."""
    h, w = 48, 64
    img = np.zeros((h, w, 3))
    ev = np.linspace(-9, 5, w)
    img[0:8] = (0.184 * 2.0 ** ev)[None, :, None]
    hue = np.linspace(0, 1, w, endpoint=False)
    k = np.abs(((hue[:, None] * 6 + np.array([0, 4, 2])) % 6) - 3) - 1  # hsv-ish primaries
    k = np.clip(k, 0, 1)
    for i, (sat, lum) in enumerate([(0.3, 0.18), (0.7, 0.18), (1.0, 0.18), (0.7, 0.03), (0.7, 1.5)]):
        c = lum * ((1 - sat) + sat * k) / np.maximum(((1 - sat) + sat * k) @ [0.288, 0.712, 0.0001], 1e-6)[:, None]
        img[8 + i * 8: 16 + i * 8] = c[None]
    return img.astype(np.float32)


def read_png16(path: Path) -> np.ndarray:
    b = path.read_bytes()
    w, h = struct.unpack(">II", b[16:24])
    pos, idat = 8, b""
    while pos < len(b):
        n = struct.unpack(">I", b[pos:pos + 4])[0]
        if b[pos + 4:pos + 8] == b"IDAT":
            idat += b[pos + 8:pos + 8 + n]
        pos += 12 + n
    rows = np.frombuffer(zlib.decompress(idat), np.uint8).reshape(h, 1 + w * 6)[:, 1:]
    return rows.copy().view(">u2").reshape(h, w, 3).astype(np.float32) / 65535.0


def run(img: np.ndarray, film, paper, ev, opts) -> np.ndarray:
    p = init_params(film_profile=film, print_profile=paper)
    p.io.input_color_space = "ProPhoto RGB"
    p.io.input_cctf_decoding = False
    p.camera.auto_exposure = False
    p.camera.exposure_compensation_ev = ev
    p.debug.deactivate_spatial_effects = not opts.get("spatial", False)
    p.debug.deactivate_stochastic_effects = True
    p.camera.film_format_mm = 36.0
    p.settings.use_enlarger_lut = False
    p.settings.use_scanner_lut = False
    p.enlarger.y_filter_shift = opts.get("y_filter_shift", 0.0)
    p.enlarger.m_filter_shift = opts.get("m_filter_shift", 0.0)
    p.enlarger.print_exposure = opts.get("print_exposure", 1.0)
    p.film_render.dir_couplers.amount = opts.get("couplers", 1.0)
    p.film_render.density_curve_gamma = opts.get("gamma", 1.0)
    return np.asarray(simulate(img.astype(np.float64), p), dtype=np.float32)


def main() -> None:
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    inputs = {"chart": chart()}
    if len(sys.argv) > 2:
        lin = read_png16(Path(sys.argv[2]))
        step = max(1, max(lin.shape[:2]) // 256)
        inputs["photo"] = np.ascontiguousarray(lin[::step, ::step])
    for iname, img in inputs.items():
        img.astype("<f4").tofile(out / f"{iname}.in.f32")
        for name, film, paper, ev, opts in CASES:
            res = run(img, film, paper, ev, opts)
            case = f"{iname}__{name}"
            res.astype("<f4").tofile(out / f"{case}.out.f32")
            (out / f"{case}.json").write_text(json.dumps({
                "input": f"{iname}.in.f32", "w": img.shape[1], "h": img.shape[0],
                "film": film, "paper": paper, "exposure_ev": ev, **opts,
            }, indent=1))
            print(case, res.shape, float(res.min()), float(res.max()), flush=True)


if __name__ == "__main__":
    main()
