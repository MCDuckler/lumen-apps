#!/usr/bin/env python3
"""A throwaway library for checking Lumen Photos changes: a few hundred photos made of
hardlinks to a handful of ARWs, spread over 12 "rolls" on different dates, with ratings,
favourites and a few edits. Never point it at a real library.

    fixture_library.py SRC_DIR OUT_DIR        # make the folders (hardlinks, ~no disk)
    # start a server: PHOTOEDIT_PHOTOS_ROOT=OUT/photos PHOTOEDIT_DB_PATH=OUT/data.db
    #                 PHOTOEDIT_CACHE_DIR=OUT/cache uvicorn app.main:app --port 8798
    fixture_library.py --seed URL OUT_DIR     # dates, ratings, favourites, edits

OUT_DIR must not be inside a hidden folder (the scanner skips those)."""

import json
import os
import sqlite3
import sys
import urllib.request
from pathlib import Path


def make(src: Path, out: Path) -> None:
    raws = sorted(p for p in src.iterdir() if p.suffix.lower() == ".arw")
    if not raws:
        sys.exit(f"no ARWs in {src}")
    (out / "photos" / "src").mkdir(parents=True, exist_ok=True)
    (out / "cache").mkdir(exist_ok=True)
    base = []
    for r in raws:
        dst = out / "photos" / "src" / r.name
        if not dst.exists():
            dst.write_bytes(r.read_bytes())
        base.append(dst)
    n = 0
    for roll in range(1, 13):
        d = out / "photos" / f"roll{roll:02d}"
        d.mkdir(exist_ok=True)
        for i in range(1, 26):
            for b in base:
                if (i + roll) % 3 == 0:
                    continue
                link = d / f"{b.stem}_{i:02d}.ARW"
                if not link.exists():
                    os.link(b, link)
                n += 1
    print(f"{n + len(base)} photos under {out / 'photos'}")


def call(url: str, method: str, path: str, body: dict | None = None) -> dict:
    req = urllib.request.Request(url + path, method=method, data=json.dumps(body).encode() if body is not None else None,
                                 headers={"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read() or b"{}")


def seed(url: str, out: Path) -> None:
    call(url, "POST", "/api/scan")
    db = sqlite3.connect(f"file:{out / 'data.db'}?mode=ro", uri=True)
    rows = db.execute("SELECT id, path FROM photos ORDER BY path").fetchall()
    rolls: dict[str, list[str]] = {}
    for pid, path in rows:
        rolls.setdefault(Path(path).parent.name, []).append(pid)
    for name, ids in sorted(rolls.items()):
        if not name.startswith("roll"):
            continue
        k = int(name[4:])
        call(url, "POST", "/api/photos/dates", {"photo_ids": ids, "shift_seconds": -k * 9 * 86400 + k * 3600})
    for i, (pid, _) in enumerate(rows):
        if i % 3 == 0:
            call(url, "PATCH", f"/api/photos/{pid}", {"rating": 1 + i % 5})
        if i % 11 == 0:
            call(url, "PUT", f"/api/photos/{pid}/edit", {"exposure": 0.3, "film": {"stock": "kodak_portra_160"}})
    favs = [pid for i, (pid, _) in enumerate(rows) if i % 7 == 0]
    call(url, "POST", "/api/photos/flags", {"photo_ids": favs, "favorite": True})
    print(f"seeded {len(rows)} photos in {len(rolls)} folders")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--seed":
        seed(sys.argv[2].rstrip("/"), Path(sys.argv[3]))
    elif len(sys.argv) == 3:
        make(Path(sys.argv[1]), Path(sys.argv[2]))
    else:
        sys.exit(__doc__)
