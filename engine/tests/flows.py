#!/usr/bin/env python3
"""Drives a throwaway engine through what changes files: imports, cards, trash, moves, exports.
usage: flows.py ENGINE_BINARY WORK_DIR RAW_FILE...   (WORK_DIR must be new)"""
import glob, hashlib, io, json, os, shutil, struct, subprocess, sys, time, urllib.error, urllib.request, zipfile

BIN, W, RAWS = sys.argv[1], os.path.abspath(sys.argv[2]), sys.argv[3:]
os.makedirs(W)
LIB, CARDS, PORT = f"{W}/lib", f"{W}/cards", 8793
CARD = f"{CARDS}/CAM"
os.makedirs(f"{CARD}/DCIM/100MSDCF"); os.makedirs(LIB); os.makedirs(f"{W}/home")
for r in RAWS[:3]: shutil.copy(r, f"{CARD}/DCIM/100MSDCF")
env = {**os.environ, "P3K_CONFIG": f"{W}/c.json", "P3K_DB": f"{W}/l.db", "P3K_CACHE_DIR": f"{W}/cache", "P3K_PORT": str(PORT), "P3K_CARDS": CARDS,
       "HOME": f"{W}/home", "XDG_DATA_HOME": f"{W}/home/data", "XDG_CONFIG_HOME": f"{W}/home/cfg", "USER": "nobody-here"}
log = open(f"{W}/log", "a")
def start():
    p = subprocess.Popen(["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=4G", BIN], env=env, stderr=log)
    for _ in range(80):
        try: call("GET", "/health"); return p
        except OSError: time.sleep(.1)
    raise SystemExit("engine didn't start")
def call(m, p, body=None, raw=None, want=200, headers={}):
    d = raw if raw is not None else None if body is None else json.dumps(body).encode()
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/api{p}", method=m, data=d, headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=60) as f: s, b = f.status, f.read()
    except urllib.error.HTTPError as e: s, b = e.code, e.read()
    assert s == want, (m, p, s, b[:300])
    return json.loads(b) if b[:1] in b"{[" else b
def until(what, f, t=25):
    end = time.time() + t
    while time.time() < end:
        v = f()
        if v: return v
        time.sleep(.15)
    raise AssertionError(what)
def ok(s): print("ok  ", s, flush=True)
total = lambda: call("GET", "/photos/count?kinds=all")["total"]
def fp(b): return hashlib.sha256(b"p3kfp1" + struct.pack("<Q", len(b)) + (b if len(b) <= 524288 else b[:262144] + b[-262144:])).hexdigest()[:32]

p = start()
try:
    assert call("GET", "/setup")["needs_setup"]; call("POST", "/setup", {"photos_root": "/nope"}, want=422)
    call("POST", "/setup", {"photos_root": LIB}); assert not call("GET", "/setup")["needs_setup"]; ok("first run")
    for h in ({"Origin": "http://evil.example"}, {"Host": "evil.example"}, {"Sec-Fetch-Site": "cross-site"}): call("GET", "/photos", want=403, headers=h)
    ok("web pages are kept out")

    # card
    c = until("card", lambda: call("GET", "/sdcards")["items"])[0]; h = c["hash"]
    ph = call("GET", f"/sdcards/{h}/photos")["items"]; assert len(ph) == 3 and not any(i["in_library"] for i in ph)
    assert call("GET", f"/sdcards/{h}/thumb?path={ph[0]['rel_path']}")[:2] == b"\xff\xd8"; call("GET", f"/sdcards/{h}/thumb?path=../../l.db", want=404)
    s = call("POST", f"/import/card/{h}", {"selected": [i["rel_path"] for i in ph[:2]], "label": "Test: a/b", "new_album": "Cards"})
    s = until("card import", lambda: (v := call("GET", f"/import/sessions/{s['id']}"))["state"] == "done" and v)
    assert s["counts"] == {"done": 2}, s; assert os.listdir(f"{LIB}/{s['folder']}") and not os.path.exists(f"{LIB}/.incoming"); assert s["folder"].endswith("Test a b"), s["folder"]
    assert total() == 2 and call("GET", "/albums")["items"][0]["count"] == 2; ok("card import → " + s["folder"])
    al = lambda: call("GET", "/albums")["items"][0]
    a = al(); auto = a["cover_id"]; other = next(i for i in call("GET", f"/albums/{a['id']}")["members"] if i != auto); assert not a["pinned"] and not a["cover_chosen"]
    call("PATCH", f"/albums/{a['id']}", {"cover_id": other, "pinned": True}); b = al(); assert (b["cover_id"], b["pinned"], b["cover_chosen"], b["name"]) == (other, True, True, a["name"]), b
    call("PATCH", f"/albums/{a['id']}", {"cover_id": "nope"}, want=400); call("PATCH", f"/albums/{a['id']}", {}, want=422); call("PATCH", "/albums/999", {"pinned": True}, want=404)
    call("PATCH", f"/albums/{a['id']}", {"cover_id": None, "pinned": False}); assert al() == a; ok("album covers and pins")
    s = call("POST", f"/import/card/{h}", {"selected": [ph[0]["rel_path"]]}); assert s["counts"] == {"duplicate": 1} and s["state"] == "done"; ok("known photos aren't copied again")
    f0 = f"{CARD}/{ph[0]['rel_path']}"; j = call("POST", f"/import/card/{h}/clear", {})
    j = until("clear", lambda: (v := call("GET", f"/sdcards/jobs/{j['job_id']}"))["state"] == "done" and v)
    assert (j["deleted"], j["kept"], j["errored"]) == (2, 1, 0) and not os.path.exists(f0) and os.path.exists(f"{CARD}/{ph[2]['rel_path']}"); ok("clearing deletes only what is in the library")
    shutil.copy(RAWS[3], f"{CARD}/DCIM/100MSDCF/X.ARW"); call("POST", "/library/roots", {"path": CARD}); until("card as a folder", lambda: total() == 4)
    j = call("POST", f"/import/card/{h}/clear", {}); until("clear", lambda: call("GET", f"/sdcards/jobs/{j['job_id']}")["state"] == "done"); assert os.path.exists(f"{CARD}/DCIM/100MSDCF/X.ARW") and os.path.exists(f"{CARD}/{ph[2]['rel_path']}"); ok("a card that is itself a library folder is never cleared")
    call("DELETE", f"/library/roots?path={CARD}"); until("folder removed", lambda: total() == 2)

    # upload
    b = open(RAWS[2], "rb").read(); m = {"files": [{"name": "../UP.ARW", "size": len(b), "fp": fp(b), "mtime": 1700000000}, {"name": "x.txt", "size": 1, "fp": "0" * 32}, {"name": "bad.ARW", "size": 9000, "fp": fp(b"x" * 9000)}]}
    s = call("POST", "/import/sessions", m); fid = fp(b)[:16]; u = f"/import/sessions/{s['id']}/files/{fid}?offset="; assert len(s["files"]) == 2
    call("PUT", u + "0", raw=b[:5_000_000]); e = call("PUT", u + "7", raw=b"zz", want=409); assert e["received"] == 5_000_000
    p.terminate(); p.wait(); time.sleep(.3); p = start()
    s2 = call("POST", "/import/sessions", {**m, "resume": s["id"]}); assert s2["id"] == s["id"]
    off = next(f for f in s2["files"] if f["fid"] == fid)["received"]; assert off == 5_000_000
    while off < len(b): call("PUT", u + str(off), raw=b[off:off + 8_000_000]); off += 8_000_000
    call("PUT", f"/import/sessions/{s['id']}/files/{fp(b'x' * 9000)[:16]}?offset=0", raw=b"x" * 9000)
    s = call("GET", f"/import/sessions/{s['id']}"); assert s["counts"] == {"done": 1, "failed": 1} and s["state"] == "done", s
    up = f"{LIB}/{s['folder']}/UP.ARW"; assert open(up, "rb").read() == b and int(os.path.getmtime(up)) == 1700000000; ok("upload resumes after a restart, unreadable files are refused")
    v = call("POST", "/import/verify", {"items": [{"fp": fp(b), "size": len(b), "sha256": hashlib.sha256(b).hexdigest()}, {"fp": fp(b), "size": len(b), "sha256": "0" * 64}]})["items"]; assert [i["verified"] for i in v] == [True, False]

    # moving, trash
    pid = next(i for i in call("GET", "/photos?kinds=all")["items"] if i["filename"] == "UP.ARW")["id"]
    call("PUT", f"/photos/{pid}/edit", {"exposure": 0.5}); os.makedirs(f"{LIB}/elsewhere"); os.rename(up, f"{LIB}/elsewhere/UP.ARW")
    it = until("move", lambda: (i := call("GET", f"/photos/{pid}"))["path"].endswith("elsewhere/UP.ARW") and i); assert it["has_edit"]; ok("a moved file keeps its edit (seen by the watcher)")
    shutil.copy(RAWS[3], up); until("new file at the old place", lambda: total() == 4); ok("another file at the old path is another photo")
    n = total(); r = call("POST", "/photos/trash", {"photo_ids": [pid]}); assert r["trashed"] == [pid] and not os.path.exists(it["path"]) and total() == n - 1
    assert glob.glob(f"{W}/home/data/Trash/files/UP.ARW") or glob.glob("/tmp/.Trash-*/files/UP*"), "in the trash"
    r = call("POST", "/photos/restore", {"photo_ids": [pid]}); assert os.path.exists(it["path"]) and total() == n and call("GET", f"/photos/{pid}/edit")["recipe"]["exposure"] == 0.5; ok("trash and back")
    os.rename(LIB, LIB + "-away"); call("POST", "/scan", {}); assert total() == 0; os.rename(LIB + "-away", LIB); call("POST", "/scan", {}); assert total() == n; ok("a drive that goes and comes back")

    # export
    ids = [i["id"] for i in call("GET", "/photos?kinds=all")["items"]]
    j = call("POST", "/batch_render", {"photo_ids": ids[:2] + ["nope"], "only_edited": False, "long_edge": 800, "zip": False}); z = call("POST", "/batch_render", {"photo_ids": [pid], "long_edge": 700})
    j = until("export", lambda: (v := call("GET", f"/batch_render/jobs/{j['id']}"))["state"] == "done" and v); assert (j["ok"], j["skipped"]) == (2, 1)
    assert call("GET", j["files"][0]["url"][4:])[:2] == b"\xff\xd8"; call("GET", f"/batch_render/jobs/{j['id']}/files/..%2F..%2Fl.db", want=404)
    z = until("zip", lambda: (v := call("GET", f"/batch_render/jobs/{z['id']}"))["state"] == "done" and v); zf = zipfile.ZipFile(io.BytesIO(call("GET", z["download_url"][4:]))); assert zf.testzip() is None and zf.namelist() == ["UP-edit.jpg"]; ok("export")

    # board
    bd = call("POST", "/boards", {"name": "Wand/1"}, want=201)["id"]; I = lambda id, kind, x, y, w, h, z=1, parent=None, photo_id=None, **d: {"op": "put", "item": {"id": id, "kind": kind, "x": x, "y": y, "w": w, "h": h, "z": z, "parent": parent, "photo_id": photo_id, "data": d}}
    r = call("POST", f"/boards/{bd}/ops", {"ops": [I("f1", "frame", 0, 0, 640, 480, 0, title="Größe Äpfel"), I("p1", "photo", 20, 20, 300, 200, parent="f1", photo_id=ids[0]), I("p2", "photo", 340, 20, 200, 200, parent="f1", photo_id=ids[1], crop=[.2, .2, .7, .9]), I("n1", "note", 700, 0, 200, 160, text="Eine Notiz, die über mehrere Zeilen läuft"),
        I("t1", "text", 700, 200, 300, 40, text="Überschrift", size=36), I("s1", "shape", 700, 300, 120, 80, shape="ellipse", color="#ff3b30"), I("a1", "arrow", 0, 0, 0, 0, 5, pts=[[850, 300], [560, 120]]), I("w1", "pen", 20, 260, 200, 100, pts=[[0, 0], [60, 80], [120, 10], [200, 90]], width=5)]}); assert not r["errors"], r
    for f, m in (("png", b"\x89PNG"), ("jpg", b"\xff\xd8"), ("pdf", b"%PDF")):
        b2 = call("GET", f"/boards/{bd}/export?format={f}&long_edge=1600&theme={'dark' if f == 'jpg' else 'light'}"); assert b2.startswith(m); open(f"{W}/board.{f}", "wb").write(b2)
    if shutil.which("pdfinfo"): assert b"Pages:           1" in subprocess.run(["pdfinfo", f"{W}/board.pdf"], capture_output=True, check=True).stdout
    call("GET", f"/boards/{bd}/export?frame=nope", want=422); assert len(call("GET", f"/boards/{bd}/export?frame=f1&long_edge=600")) > 1000; ok("board as a picture")

    # slideshow
    if call("GET", "/slideshow")["available"]:
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=440:d=9", f"{W}/a.wav"], check=True)
        for body, secs in (({"transition": "crossfade", "transition_seconds": 0.5, "audio": f"{W}/a.wav"}, 2), ({"transition": "none", "fit": "blur"}, 3)):
            j = call("POST", "/slideshow", {"photo_ids": ids[:3], "seconds_per_photo": 1, "width": 640, "height": 360, **body})
            j = until("slideshow", lambda: (v := call("GET", f"/slideshow/jobs/{j['id']}"))["state"] != "running" and v); assert j["state"] == "done", j
            open(f"{W}/s.mp4", "wb").write(call("GET", f"/slideshow/jobs/{j['id']}/video"))
            i = json.loads(subprocess.run(["ffprobe", "-v", "error", "-show_format", "-show_streams", "-of", "json", f"{W}/s.mp4"], capture_output=True, check=True).stdout)
            assert abs(float(i["format"]["duration"]) - secs) < .15 and [s["codec_name"] for s in i["streams"]] == (["h264", "aac"] if "audio" in body else ["h264"]) and i["streams"][0]["width"] == 640, i["format"]
        call("POST", "/slideshow", {"photo_ids": ids, "width": 641}, want=422); call("POST", "/slideshow", {"photo_ids": ids, "audio": f"{W}/l.db"}, want=422)
        ok("slideshow, with and without music")

    # conversion and back
    lut = {"lut": {"name": "Color/x.png", "amount": 0.5}, "exposure": 0.7}
    call("PUT", f"/photos/{ids[0]}/edit", lut); before = call("GET", f"/photos/{ids[0]}")["edited_at"]; assert call("GET", "/film/convert/plan")["convert"] == 1
    call("POST", "/film/convert", {"stock": "nope"}, want=422); call("POST", "/film/convert", {"stock": "kodak_gold_200"}); until("convert", lambda: call("GET", "/film/convert")["state"] == "done")
    r = call("GET", f"/photos/{ids[0]}/edit")["recipe"]; assert r["film"]["stock"] == "kodak_gold_200" and r["exposure"] == 0 and r["lut"]
    call("POST", "/film/convert/revert", {}); until("revert", lambda: call("GET", "/film/convert")["state"] == "done"); assert call("GET", f"/photos/{ids[0]}")["edited_at"] == before and call("GET", f"/photos/{ids[0]}/edit")["recipe"]["film"] is None; ok("film conversion and back")
    r = urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{PORT}/api/photos/{pid}/original", headers={"Range": "bytes=10-19"})); assert r.status == 206 and r.read() == b[10:20]; ok("ranges")
    print("all good")
finally:
    p.terminate(); p.wait()
