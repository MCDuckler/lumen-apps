#!/usr/bin/env python3
"""A whole library, imported from the Python server, read through both servers (each on a COPY of
the database). Only reads. usage: compare_library.py OLD_URL NEW_URL DB_COPY [PHOTOS_TO_RENDER]"""
import collections, io, json, random, sqlite3, sys, time, urllib.error, urllib.request
import numpy as np
from PIL import Image, ImageFilter
OLD, NEW, DB = sys.argv[1:4]; N = int(sys.argv[4]) if len(sys.argv) > 4 else 16
VOLATILE = {"indexed_at", "seq", "head", "at", "thumb_ready", "preview_ready", "last_sync_at", "job"}
bad = 0

def req(base, path):
    try:
        with urllib.request.urlopen(base + "/api" + path, timeout=120) as f: return f.status, f.read()
    except urllib.error.HTTPError as e: return e.code, e.read()

def diff(a, b, at=""):
    if isinstance(a, dict) and isinstance(b, dict):
        for k in a.keys() | b.keys():
            if k in VOLATILE: continue
            if k not in a or k not in b: yield f"{at}.{k}", "only in " + ("old" if k in a else "new")
            else: yield from diff(a[k], b[k], f"{at}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b): yield at, f"{len(a)} vs {len(b)} items"
        for x, y in zip(a, b): yield from diff(x, y, at + "[]")
    elif isinstance(a, (int, float)) and isinstance(b, (int, float)):
        if abs(a - b) > 1e-6 * max(1, abs(a)): yield at, f"{a} vs {b}"
    elif a != b: yield at, f"{a!r:.60} vs {b!r:.60}"

def report(name, d, n, extra=""):
    global bad
    kinds = collections.defaultdict(list)
    for k, v in d: kinds[k].append(v)
    bad += bool(kinds)
    print("DIFF" if kinds else "ok  ", name, f"({n})", extra, flush=True)
    for k, v in list(kinds.items())[:10]: print(f"       {k}: {len(v)}x, e.g. {v[0]}")

def pages(base, q):
    out, cur, t = [], "", time.time()
    while True:
        s, b = req(base, f"/photos?{q}&limit=500{cur}"); assert s == 200, (s, b[:200]); p = json.loads(b); out += p["items"]
        if not p.get("next_cursor"): return out, time.time() - t
        cur = "&cursor=" + p["next_cursor"]

for q in ("kinds=all&hidden=include&pairs=true&include_rejected=true&deleted=exclude", "kinds=all&hidden=include&pairs=true&include_rejected=true&deleted=only"):
    (a, ta), (b, tb) = pages(OLD, q), pages(NEW, q)
    report("photos " + q[-7:], diff(a, b), len(b), f"{ta:.1f} s → {tb:.1f} s")
def same(path):
    (s1, a), (s2, b) = req(OLD, path), req(NEW, path)
    report(path, [("status", f"{s1} vs {s2}")] if s1 != s2 else diff(json.loads(a), json.loads(b)), len(b))
for p in ("/albums", "/collections", "/presets", "/boards", "/keywords", "/luts", "/publish/targets", "/library/duplicates", "/photos/count"): same(p)
c = sqlite3.connect(f"file:{DB}?mode=ro", uri=True); col = lambda q: [r[0] for r in c.execute(q)]
def many(name, paths):
    d = []
    for p in paths:
        (s1, a), (s2, b) = req(OLD, p), req(NEW, p)
        d += [("status", f"{s1} vs {s2} {p}")] if s1 != s2 else list(diff(json.loads(a), json.loads(b)))
    report(name, d, len(paths))
many("every album", [f"/albums/{i}" for i in col("select id from photo_albums")])
many("every board", [f"/boards/{i}" for i in col("select id from boards")])
random.seed(3)
live = "from saved_edits e join photos p on p.id=e.photo_id where p.deleted_at is null and p.missing_since is null and p.kind"
ids = col(f"select e.photo_id {live} != 'video' order by 1"); many("edits", [f"/photos/{i}/edit" for i in random.sample(ids, min(500, len(ids)))])
film = col(f"select e.photo_id {live} = 'raw' and e.recipe_json like '%\"stock\"%' order by 1"); raw = col(f"select e.photo_id {live} = 'raw' order by 1"); img = col(f"select e.photo_id {live} = 'image' order by 1")
pick = [("film", i) for i in random.sample(film, min(N // 2, len(film)))] + [("raw", i) for i in random.sample(raw, min(N // 4, len(raw)))] + [("image", i) for i in random.sample(img, min(N // 4, len(img)))]
tot = [0.0, 0.0]
for kind, i in pick:
    r = []
    for k, u in enumerate((OLD, NEW)):
        t = time.time(); s, b = req(u, f"/photos/{i}/edited_preview?long_edge=2048"); tot[k] += time.time() - t; r.append((s, b))
    if r[0][0] != 200 or r[1][0] != 200:
        bad += r[0][0] != r[1][0]; print("     ", kind, i, r[0][0], r[1][0], r[1][1][:120] if r[1][0] != 200 else ""); continue
    # A little blur: film grain differs in its finest detail (0.25 is usual, 1 would be visible).
    x, y = (np.asarray(Image.open(io.BytesIO(b)).convert("RGB").filter(ImageFilter.GaussianBlur(2)), np.float32) for _, b in r)
    if x.shape != y.shape: bad += 1; print("DIFF", kind, i, x.shape, y.shape); continue
    m = np.abs(x - y).mean(); bad += m > 1.0; print("DIFF" if m > 1.0 else "ok  ", kind, i, f"mean {m:.2f}  means {x.mean():.1f} {y.mean():.1f}", flush=True)
print(f"renders: {tot[0]:.1f} s → {tot[1]:.1f} s"); print("differences:", bad)
