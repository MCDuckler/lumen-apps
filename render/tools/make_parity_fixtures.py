"""Reference renders for p3k-render's parity test, made by the Python server's pipeline.

Run with the server's venv from photo-edit/server:
    .venv/bin/python -I <this file> <photo-edit/server> <out dir>
Writes source.png (synthetic, no real photos), hald.png (a canned warm Hald LUT),
cases.json ([{name, recipe}]) and <name>.png = pipeline.to_pil(render_array(source, recipe)).
"""
import json
import sys
from pathlib import Path

server, out = Path(sys.argv[1]), Path(sys.argv[2])
sys.path.insert(0, str(server))
import numpy as np  # noqa: E402
from PIL import Image  # noqa: E402
from app import lut as lut_mod, pipeline  # noqa: E402
from app.models import EditRecipe  # noqa: E402

out.mkdir(parents=True, exist_ok=True)
W, H = 240, 160
rng = np.random.default_rng(7)
yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
img = np.zeros((H, W, 3), np.float32)
# left: luminance ramp; middle: hue wheel at varying saturation; right: skin/foliage/sky
img[..., :] = (xx / W)[..., None]
hue = (xx / W * 360.0)
sat = yy / H
mid = (xx > W * 0.33) & (xx < W * 0.66)
hsl = np.stack([hue, sat, np.full_like(hue, 0.5)], -1)
img[mid] = pipeline._hsl_to_rgb(hsl)[mid]
right = xx >= W * 0.66
patches = np.array([[0.85, 0.62, 0.50], [0.30, 0.45, 0.20], [0.45, 0.65, 0.90], [0.95, 0.95, 0.92], [0.05, 0.05, 0.08]], np.float32)
band = np.clip((yy / H * len(patches)).astype(int), 0, len(patches) - 1)
img[right] = patches[band[right]]
img += rng.normal(0, 0.01, img.shape).astype(np.float32)
img = np.clip(img, 0, 1)
src8 = (img * 255 + 0.5).astype(np.uint8)
Image.fromarray(src8).save(out / "source.png")
src = src8.astype(np.float32) / 255.0

lut_dir = out / "_luts"
lut_mod.write_canned_luts(lut_dir, level=8)
lut_png = sorted(lut_dir.glob("*.png"))
warm = next(p for p in lut_png if "warm" in p.name)
(out / "hald.png").write_bytes(warm.read_bytes())
for p in lut_png:
    p.unlink()
lut_dir.rmdir()
lut = lut_mod.load_haldclut(out / "hald.png")

cases = {
    "identity": {},
    "wb_warm": {"wb_temp": 7200, "wb_tint": 0.2},
    "exposure_up": {"exposure": 0.8},
    "exposure_down_brightness": {"exposure": -0.6, "brightness": 0.4},
    "tone": {"highlights": -0.6, "shadows": 0.5, "whites": 0.3, "blacks": -0.3, "contrast": 0.25},
    "curve": {"tone_curve": [0.05, 0.2, 0.5, 0.82, 0.95]},
    "colour": {"saturation": 0.4, "vibrance": 0.5},
    "hsl": {"hsl": [0.3, 0.5, -0.2, 0, 0, 0, -0.4, -0.6, 0.3, 0, 0, 0, 0.2, 0.4, 0, 0, 0, 0, 0, -0.5, 0.2, 0, 0, 0]},
    "dehaze": {"dehaze": 0.6},
    "lut": {"lut": {"name": "warm.png", "amount": 0.7}},
    "bw_plain": {"bw_amount": 1.0},
    "bw_mixer": {"bw_amount": 0.8, "bw_mixer": [0.5, 0.3, 0, -0.4, 0, 0.6, 0, -0.2]},
    "split_matte": {"split_shadow_sat": 0.4, "split_highlight_sat": 0.5, "split_balance": 0.3, "matte": 0.12},
    "vignette": {"vignette_amount": -0.6, "vignette_feather": 0.7, "vignette_midpoint": 0.4, "vignette_roundness": 0.2},
    "halation": {"exposure": 0.5, "halation_amount": 0.7, "halation_radius": 0.6},
    "bloom": {"bloom_amount": 0.6, "bloom_threshold": 0.6, "bloom_radius": 0.5},
    "rotate_crop": {"rotation": 90, "crop": {"x": 0.1, "y": 0.2, "w": 0.7, "h": 0.6}},
    "straighten": {"straighten": 7.5},
    "straighten_crop": {"rotation": 270, "straighten": -12.0, "crop": {"x": 0.05, "y": 0.1, "w": 0.8, "h": 0.7}},
    "everything": {
        "exposure": 0.3, "contrast": 0.2, "wb_temp": 6200, "highlights": -0.3, "shadows": 0.3,
        "saturation": 0.1, "vibrance": 0.2, "dehaze": 0.2, "matte": 0.05,
        "split_shadow_sat": 0.2, "split_highlight_sat": 0.2, "vignette_amount": -0.3,
        "tone_curve": [0.02, 0.24, 0.5, 0.78, 0.98], "rotation": 180,
    },
}
manifest = []
for name, fields in cases.items():
    recipe = EditRecipe(**fields)
    arr = pipeline.render_array(src, recipe, lut if recipe.lut else None)
    pipeline.to_pil(arr).save(out / f"{name}.png")
    manifest.append({"name": name, "recipe": json.loads(recipe.model_dump_json())})
# output sharpening on the identity render (capture only, then with the slider)
base8 = pipeline.to_pil(pipeline.render_array(src, EditRecipe(), None))
for amt in (0.0, 0.6):
    pipeline.sharpen_pil(base8, amt).save(out / f"sharpen_{int(amt * 10)}.png")
(out / "cases.json").write_text(json.dumps(manifest, indent=1))

# overlays (on the identity render, with the server's own assets)
import shutil
from app import overlays

srv = Path(sys.argv[1])
shutil.copy(srv / "leaks" / "warm-edge.png", out / "leak.png")
shutil.copy(srv / "borders" / "polaroid.png", out / "border.png")
leak_png = Image.open(out / "leak.png")
params = {pid: overlays.leak_params(pid, "warm-edge.png") for pid in ("", "7da0707508b151b4", "abc")}
overlays.apply_light_leak(base8, leak_png, 0.8, params["7da0707508b151b4"]).save(out / "ov_leak.png")
overlays.apply_film_border(base8, Image.open(out / "border.png")).save(out / "ov_border.png")
overlays.apply_date_stamp(base8, overlays._format_stamp(None, "2026:12:15 10:00:00")).save(out / "ov_stamp.png")
(out / "overlays.json").write_text(json.dumps({"leak_params": params, "stamp": overlays._format_stamp(None, "2026:12:15 10:00:00")}, indent=1))
print(f"{len(manifest)} cases -> {out}")
