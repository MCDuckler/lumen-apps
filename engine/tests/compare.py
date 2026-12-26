#!/usr/bin/env python3
"""Same requests to two servers on the same (scratch!) photos; prints what differs.
usage: compare.py OLD_URL NEW_URL     needs numpy + Pillow"""
import base64, io, json, sys, time, urllib.error, urllib.request
import numpy as np
from PIL import Image

OLD, NEW = sys.argv[1:3]
bad = 0

def req(base, method, path, body=None):
    r = urllib.request.Request(base + "/api" + path, method=method, data=None if body is None else json.dumps(body).encode(),
                               headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(r, timeout=120) as f:
            return f.status, f.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()

VOLATILE = {"created_at", "updated_at", "edited_at", "ts", "indexed_at", "seq", "head", "at", "thumb_ready", "preview_ready", "last_sync_at"}

def diff(a, b, at=""):
    if isinstance(a, dict) and isinstance(b, dict):
        for k in a.keys() | b.keys():
            if k in VOLATILE: continue
            if k not in a or k not in b: yield f"{at}.{k}: only in {'old' if k in a else 'new'}"
            else: yield from diff(a[k], b[k], f"{at}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b): yield f"{at}: {len(a)} vs {len(b)} items"
        for i, (x, y) in enumerate(zip(a, b)): yield from diff(x, y, f"{at}[{i}]")
    elif isinstance(a, float) or isinstance(b, float):
        if a is None or b is None or abs(a - b) > 1e-6 * max(1, abs(a)): yield f"{at}: {a} vs {b}"
    elif a != b: yield f"{at}: {a!r} vs {b!r}"

def same(method, path, body=None, status_only=False):
    global bad
    (s1, a), (s2, b) = req(OLD, method, path, body), req(NEW, method, path, body)
    d = [f"status {s1} vs {s2}"] if s1 != s2 else []
    if not d and s1 < 400 and not status_only: d = list(diff(json.loads(a), json.loads(b)))
    if d: bad += 1
    print("DIFF" if d else "ok  ", method, path[:100], *("\n       " + x[:220] for x in d[:8]))
    return json.loads(b) if s2 < 400 else None

def pic(method, path, body=None, tol=1.0):
    global bad
    (s1, a), (s2, b) = req(OLD, method, path, body), req(NEW, method, path, body)
    if s1 != 200 or s2 != 200:
        bad += s1 != s2
        print("DIFF" if s1 != s2 else "ok  ", path, s1, s2, b[:200] if s2 != 200 else ""); return
    def load(x):
        if x[:4] == b"\x89PNG" and x[24] == 16:      # Pillow reads 16-bit RGB as 8
            import cv2
            return cv2.imdecode(np.frombuffer(x, np.uint8), cv2.IMREAD_UNCHANGED).astype(np.float32) / 257
        return np.asarray(Image.open(io.BytesIO(x)).convert("RGB"), np.float32)
    x, y = load(a), load(b)
    if x.shape != y.shape:
        bad += 1; print("DIFF", path, x.shape, y.shape); return
    d = np.abs(x - y); m, p = d.mean(), np.percentile(d, 99.9)
    worse = m > tol
    bad += worse
    print("DIFF" if worse else "ok  ", f"{path[:90]:90} mean {m:.3f} p99.9 {p:.1f} max {d.max():.0f}  bias {(y - x).mean():+.3f}  {len(a)}/{len(b)} B")

lst = same("GET", "/photos?kinds=all&hidden=include&pairs=true&include_rejected=true&limit=500")
ids = [i["id"] for i in lst["items"]]
raws = [i["id"] for i in lst["items"] if i["kind"] == "raw"]; img = next(i["id"] for i in lst["items"] if i["kind"] == "image")
r0 = raws[0]
for p in ["/photos", "/photos?kinds=all&limit=2", "/photos?kinds=raw,image&sort=filename&limit=3", "/photos?sort=capture_asc", "/photos?kinds=video", "/photos?sort=x", "/photos?kinds=zz",
          "/photos?date_from=2026-08-29&date_to=2026-08-29", "/photos?camera=sony&min_rating=1", "/photos?folder=Shoot", "/photos/count", "/photos/ids?kinds=all",
          "/photos/sections?kinds=all", "/photos/sections?by=month&reps=0", "/photos/items?ids=" + ",".join(ids), "/photos/nope", f"/photos/{r0}", "/library/summary", "/library/roots",
          "/library/duplicates", "/folders", "/keywords", "/luts", "/overlays/leaks", "/overlays/borders", "/collections", "/presets", "/albums", "/boards", "/film/catalog", "/edits"]:
    same("GET", p)
same("POST", "/photos/batch", {"photo_ids": raws[:2], "rating": 4}); same("POST", "/photos/batch", {"photo_ids": raws[:2], "rating": 9})
same("PATCH", f"/photos/{raws[2]}", {"rating": -1})
same("POST", "/photos/flags", {"photo_ids": raws[:2], "favorite": True}); same("POST", "/photos/flags", {"photo_ids": [raws[3]], "hidden": True})
same("POST", "/photos/flags", {"photo_ids": [raws[3]]})
same("POST", "/photos/meta", {"photo_ids": raws, "caption": "Grüße", "add_keywords": ["Sea", "sea", " blue  sky "]}); same("POST", "/photos/meta", {"photo_ids": raws[:1], "remove_keywords": ["SEA"]})
same("POST", "/photos/dates", {"photo_ids": raws[:2], "shift_seconds": 3600}); same("POST", "/photos/dates", {"photo_ids": raws[:1], "revert": True}); same("POST", "/photos/dates", {"photo_ids": raws[:1]})
same("GET", "/keywords"); same("GET", "/photos?kinds=all&hidden=include&include_rejected=true"); same("GET", "/library/summary")
for q in ["favorite=1", "hidden=only", "min_rating=3", "only_rejected=true", "unrated=true&include_rejected=true"]: same("GET", "/photos?kinds=all&" + q)
al = same("POST", "/albums", {"name": "Trip"})["id"]
same("POST", "/albums", {"name": "Trip"}); same("POST", f"/albums/{al}/members", {"photo_ids": raws + [img]})
same("GET", f"/albums/{al}"); same("PUT", f"/albums/{al}/order", {"photo_ids": [img, raws[2]]}); same("DELETE", f"/albums/{al}/members", {"photo_ids": [raws[3]]})
same("POST", f"/albums/{al}/members", {"photo_ids": [raws[3]]}); same("GET", f"/albums/{al}"); same("PUT", f"/albums/{al}/order_mode", {"mode": "date"}); same("PUT", f"/albums/{al}/order_mode", {"mode": "x"})
same("GET", "/albums"); same("GET", f"/photos/{img}/albums"); same("PATCH", f"/albums/{al}", {"name": "Trip 2"}); same("GET", f"/photos?kinds=all&album_id={al}")
bd = same("GET", f"/albums/{al}/board")["id"]; free = same("POST", "/boards", {"name": "Mood"})["id"]
same("POST", "/boards", {"name": " "}); same("POST", "/boards", {"album_id": al})
t = time.time()
same("POST", f"/boards/{bd}/ops", {"ops": [
    {"op": "put", "ts": t, "item": {"id": "a", "kind": "photo", "photo_id": raws[0], "x": 1, "y": 2.5, "w": 300, "h": 200}},
    {"op": "put", "ts": t, "item": {"id": "b", "kind": "photo", "photo_id": "nope"}}, {"op": "put", "ts": t, "item": {"id": "c", "kind": "note", "data": {"text": "hi"}}},
    {"op": "patch", "ts": t - 5, "id": "a", "fields": {"x": 9}}, {"op": "patch", "ts": t + 1, "id": "a", "fields": {"x": 9, "parent": "c"}}, {"op": "del", "ts": t + 1, "id": "c"},
    {"op": "patch", "ts": t + 2, "id": "c", "fields": {"x": 1}}, {"op": "del", "ts": t, "id": "zz"}, {"op": "bad", "ts": t, "id": "a2"}]})
same("GET", f"/boards/{bd}"); same("GET", f"/boards/{bd}?since={t}"); same("PATCH", f"/boards/{free}", {"bg": "grid", "camera": {"x": 1, "y": 2, "zoom": 0.5}}); same("PATCH", f"/boards/{bd}", {"name": "x"})
same("GET", "/boards"); same("POST", "/photos/boards", {"photo_ids": raws}); same("DELETE", f"/boards/{free}"); same("DELETE", f"/boards/{free}")

EDIT = {"exposure": 0.4, "contrast": 0.15, "shadows": 0.3, "wb_temp": 6200, "crop": {"x": 0.1, "y": 0.05, "w": 0.8, "h": 0.85}, "sharpening": 0.4}
pr = same("POST", "/presets", {"name": "Warm", "recipe": EDIT, "shape": "star", "color": "#fa0"})["id"]
same("PATCH", f"/presets/{pr}", {"color": None}); same("GET", "/presets")
same("PUT", f"/photos/{raws[0]}/edit", EDIT); same("PUT", f"/photos/{raws[0]}/edit", {"exposure": 99}, True); same("GET", f"/photos/{raws[0]}/edit"); same("GET", f"/photos/{raws[1]}/edit")
same("POST", "/edits/batch", {"photo_ids": raws[1:3] + ["nope"], "mode": "preset", "preset_id": pr}); same("GET", f"/presets/{pr}/photos")
same("POST", "/edits/batch", {"photo_ids": raws[1:2], "mode": "merge", "fields": ["bw_amount"], "recipe": {"bw_amount": 1}}); same("GET", f"/photos/{raws[1]}/edit")
same("POST", f"/presets/{pr}/apply-linked"); same("POST", "/favorites", {"lut_name": "x.png"}); same("GET", "/collections"); same("DELETE", "/favorites?lut_name=x.png")
same("GET", f"/photos/items?ids={','.join(raws)}")

lut = same("GET", "/luts")["items"][5]["name"]
rec = {"plain": {}, "edit": EDIT, "lut": {"lut": {"name": lut, "amount": 0.7}, "grain_amount": 0.3, "vignette_amount": -0.4, "rotation": 90},
       "film": {"film": {"stock": "kodak_portra_400"}, "contrast": 0.1, "straighten": 2.0},
       "over": {"light_leak": None, "date_stamp": True, "bloom_amount": 0.4, "halation_amount": 0.5, "hsl": [0.1] * 24, "film_border": None}}
for i in (r0, img):
    for p in ["base", "preview", "base16", "base_linear", "thumb?size=512"]: pic("GET", f"/photos/{i}/{p}")
    for p in ["auto", "auto_tone", "histogram"]: same("GET", f"/photos/{i}/{p}")
    for n, r in rec.items(): print(f"  [{n}]", end=" "); pic("POST", f"/photos/{i}/preview_edit?long_edge=1400", r)
pic("GET", f"/photos/{raws[0]}/edited_thumb?size=512"); pic("GET", f"/photos/{raws[0]}/edited_preview?long_edge=1600")
pic("GET", f"/photos/{r0}/film_tile?stock=fujifilm_velvia_100"); pic("POST", f"/photos/{r0}/film_print?long_edge=1024", rec["film"])
pic("GET", f"/photos/{r0}/lut_preview?lut={urllib.request.quote(lut)}")
for n in ("edit", "film"):
    for le in (None, 2000): print(f"  [render {n} {le}]", end=" "); pic("POST", f"/photos/{r0}/render", {**rec[n], "export": {"long_edge": le, "quality": 92}})
print(f"\n{bad} differences")
