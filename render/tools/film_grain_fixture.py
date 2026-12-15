"""Grain statistics from reference spektrafilm for tests/film_parity.rs: flat film densities
through `apply_grain` (sub-layer particle model, fast stats) at a few pixel sizes; per case
the mean and standard deviation of the grainy density, per channel.

    ~/.cache/p3k-film-ref/venv/bin/python -I film_grain_fixture.py OUT.json
"""

import json
import sys

import numpy as np

from spektrafilm.model.develop import apply_grain
from spektrafilm.runtime.params_builder import digest_params, init_params

FILMS = ["kodak_portra_400", "kodak_vision3_500t", "fujifilm_c200"]
DENSITIES = [0.05, 0.3, 0.8, 1.5]
PIXEL_UM = [36000 / 2048, 36000 / 6000]
N = 384

out = []
for film in FILMS:
    p = digest_params(init_params(film_profile=film))
    curves = np.asarray(p.film.data.density_curves)
    norm = curves - np.nanmin(curves, axis=0)
    for px in PIXEL_UM:
        for d in DENSITIES:
            dens = np.full((N, N, 3), d, dtype=np.float64)
            g = apply_grain(dens.copy(), px, p.film_render.grain, norm, p.film.data.density_curves_layers,
                            "negative", use_fast_stats=True)
            core = g[8:-8, 8:-8]
            out.append({"film": film, "pixel_um": px, "density": d,
                        "mean": core.mean(axis=(0, 1)).tolist(), "sd": core.std(axis=(0, 1)).tolist()})
            print(film, round(px, 2), d, np.round(core.std(axis=(0, 1)), 5), flush=True)
json.dump(out, open(sys.argv[1], "w"), indent=1)
