"""Film-sim spike (plan plans/film-sim.md, phase F0).

Renders ARWs through the Python reference spektrafilm (negative -> print -> scan) and, for
comparison, through Photoshopper's current look: the 8-bit sRGB base with the matching
RawTherapee HaldCLUT. Writes one JPEG per (photo, stock) plus a side-by-side sheet per photo.

Run with the spektrafilm venv (Python 3.13):
    ~/.cache/p3k-film-ref/venv/bin/python -I film_ref.py OUT_DIR PHOTO.ARW [PHOTO.ARW ...]

Nothing here touches the photo library: ARWs are only read.
"""

import sys
import time
from pathlib import Path

import numpy as np
import rawpy
from PIL import Image, ImageDraw
from skimage.transform import resize

from spektrafilm import init_params, simulate
from spektrafilm.utils.autoexposure import measure_autoexposure_ev

LONG_EDGE = 2048
LUTS = Path.home() / "IdeaProjects/photo-edit/server/luts/Color"

# (film, paper, comparable RawTherapee LUT or None)
STOCKS = [
    ("kodak_portra_400", "kodak_portra_endura", "Kodak/Kodak Portra 400 2.png"),
    ("kodak_gold_200", "kodak_portra_endura", None),
    ("kodak_ektar_100", "kodak_portra_endura", "Kodak/Kodak Ektar 100.png"),
    ("fujifilm_c200", "fujifilm_crystal_archive_typeii", "Fuji/Fuji Superia 200.png"),
    ("kodak_vision3_250d", "kodak_2383", None),
]


def fit(img: np.ndarray) -> np.ndarray:
    h, w = img.shape[:2]
    s = LONG_EDGE / max(h, w)
    if s >= 1:
        return img
    return resize(img, (round(h * s), round(w * s)), order=1, anti_aliasing=True, preserve_range=True)


def decode_linear(path: Path) -> np.ndarray:
    """What a `base_linear` endpoint would serve: scene-linear ProPhoto, 16-bit, no auto-bright."""
    with rawpy.imread(str(path)) as raw:
        rgb = raw.postprocess(
            use_camera_wb=True,
            half_size=True,
            output_bps=16,
            no_auto_bright=True,
            gamma=(1, 1),
            output_color=rawpy.ColorSpace.ProPhoto,
            highlight_mode=rawpy.HighlightMode.Blend,
        )
    return fit(rgb.astype(np.float64) / 65535.0)


def decode_base(path: Path) -> np.ndarray:
    """Photoshopper's current `/base`: same rawpy call as raw._demosaic_half (8-bit, BT.709 gamma, sRGB)."""
    with rawpy.imread(str(path)) as raw:
        rgb = raw.postprocess(
            use_camera_wb=True,
            half_size=True,
            output_bps=8,
            no_auto_bright=True,
            gamma=(2.222, 4.5),
            output_color=rawpy.ColorSpace.sRGB,
        )
    return fit(rgb.astype(np.float64) / 255.0)


def apply_hald(img: np.ndarray, lut_png: Path) -> np.ndarray:
    """Trilinear HaldCLUT, the same math as the server's lut.py."""
    lut = np.asarray(Image.open(lut_png).convert("RGB"), dtype=np.float64) / 255.0
    n = round((lut.shape[0] * lut.shape[1]) ** (1 / 3))
    cube = lut.reshape(n, n, n, 3)  # [b][g][r]
    x = np.clip(img, 0, 1) * (n - 1)
    i0 = np.floor(x).astype(int).clip(0, n - 2)
    f = x - i0
    out = np.zeros_like(img)
    for db in (0, 1):
        for dg in (0, 1):
            for dr in (0, 1):
                w = ((f[..., 0] if dr else 1 - f[..., 0])
                     * (f[..., 1] if dg else 1 - f[..., 1])
                     * (f[..., 2] if db else 1 - f[..., 2]))
                out += w[..., None] * cube[i0[..., 2] + db, i0[..., 1] + dg, i0[..., 0] + dr]
    return out


def expose_base(base: np.ndarray, ev: float) -> np.ndarray:
    """Brighten the gamma base by `ev` in linear light, as the editor's exposure slider would."""
    a = 0.099
    lin = np.where(base < 4.5 * 0.018, base / 4.5, ((base + a) / (1 + a)) ** (1 / 0.45))
    lin = np.clip(lin * 2 ** ev, 0, 1)
    return np.where(lin < 0.018, lin * 4.5, (1 + a) * lin ** 0.45 - a)


def to8(img: np.ndarray) -> Image.Image:
    return Image.fromarray((np.clip(img, 0, 1) * 255 + 0.5).astype(np.uint8))


def label(im: Image.Image, text: str) -> Image.Image:
    d = ImageDraw.Draw(im)
    d.rectangle((0, 0, 8 + 7 * len(text), 18), fill="black")
    d.text((4, 3), text, fill="white")
    return im


def main() -> None:
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    log = open(out / "timings.tsv", "a")
    for arw in map(Path, sys.argv[2:]):
        stem = arw.stem
        lin = decode_linear(arw)
        ev = float(measure_autoexposure_ev(lin, "ProPhoto RGB", False, method="center_weighted"))
        base = expose_base(decode_base(arw), ev)
        to8(base).save(out / f"{stem}__base.jpg", quality=92)
        tiles = [label(to8(base), f"P3K base, exposure {ev:+.2f} EV (no look)")]
        for film, paper, lut in STOCKS:
            params = init_params(film_profile=film, print_profile=paper)
            params.io.input_color_space = "ProPhoto RGB"
            params.io.input_cctf_decoding = False
            params.camera.film_format_mm = 36.0
            # bake the spectral print/scan steps into LUTs (per-pixel 81-band arrays OOM at 6 GB)
            params.settings.use_enlarger_lut = True
            params.settings.use_scanner_lut = True
            params.settings.use_fast_stats = True
            t = time.perf_counter()
            res = simulate(lin, params)
            dt = time.perf_counter() - t
            log.write(f"{stem}\t{film}\t{lin.shape[1]}x{lin.shape[0]}\t{dt:.1f}\n")
            log.flush()
            print(f"{stem} {film}: {dt:.1f} s", flush=True)
            im = to8(res)
            im.save(out / f"{stem}__{film}.jpg", quality=92)
            tiles.append(label(im.copy(), f"spektrafilm {film} -> {paper}"))
            if lut:
                lim = to8(apply_hald(base, LUTS / lut))
                lim.save(out / f"{stem}__lut_{Path(lut).stem.replace(' ', '_')}.jpg", quality=92)
                tiles.append(label(lim, f"current LUT: {Path(lut).stem}"))
        # sheet: 3 columns of half-size tiles
        tw, th = tiles[0].width // 2, tiles[0].height // 2
        cols = 3
        rows = (len(tiles) + cols - 1) // cols
        sheet = Image.new("RGB", (cols * tw, rows * th), "black")
        for i, tile in enumerate(tiles):
            small = tile.resize((tw, th), Image.Resampling.LANCZOS)
            sheet.paste(small, ((i % cols) * tw, (i // cols) * th))
        sheet.save(out / f"{stem}__sheet.jpg", quality=88)


if __name__ == "__main__":
    main()
