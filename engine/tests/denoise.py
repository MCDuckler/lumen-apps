#!/usr/bin/env python3
"""Denoising through a throwaway engine. usage: denoise.py ENGINE_BINARY WORK_DIR RAW...
P3K_MODELS_DIR: where the models are, to save the download."""
import base64, json, os, shutil, subprocess, sys, time, urllib.error, urllib.request
BIN, W, RAWS = sys.argv[1], os.path.abspath(sys.argv[2]), sys.argv[3:]
LIB, PORT = f"{W}/lib", 8796
os.makedirs(LIB); os.makedirs(f"{W}/home"); [shutil.copy(r, LIB) for r in RAWS[:2]]
json.dump({"photos_root": LIB}, open(f"{W}/c.json", "w"))
env = {**os.environ, "P3K_CONFIG": f"{W}/c.json", "P3K_DB": f"{W}/l.db", "P3K_CACHE_DIR": f"{W}/cache", "P3K_PORT": str(PORT), "HOME": f"{W}/home", "XDG_DATA_HOME": f"{W}/home/data", "USER": "nobody-here"}
p = subprocess.Popen(["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=6G", BIN], env=env, stderr=open(f"{W}/log", "a"))
def call(m, path, body=None, want=200):
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/api{path}", method=m, data=None if body is None else json.dumps(body).encode())
    try:
        with urllib.request.urlopen(r, timeout=120) as f: s, b = f.status, f.read()
    except urllib.error.HTTPError as e: s, b = e.code, e.read()
    assert s == want, (m, path, s, b[:300]); return json.loads(b) if b[:1] in b"{[" else b
def until(what, f, t=150):
    end = time.time() + t
    while time.time() < end:
        try:
            if v := f(): return v
        except OSError: pass
        time.sleep(.2)
    raise AssertionError(what)
def ok(s): print("ok  ", s, flush=True)
def members(): return call("GET", f"/albums/{al}")["members"]
def job(j): return until("job", lambda: (v := call("GET", f"/denoise/jobs/{j['id']}"))["state"] != "running" and v)
try:
    until("scan", lambda: call("GET", "/photos/count")["total"] == 2); ids = [i["id"] for i in call("GET", "/photos")["items"]]; a, b = ids
    i = call("GET", f"/photos/{a}/denoise"); assert i["iso"] > 0 and i["clone"] is None; print("     ", i["iso"], "ISO", i["megapixels"], "MP", i["estimates"])
    call("PUT", f"/photos/{a}/edit", {"exposure": 0.4, "film": {"stock": "kodak_gold_200"}}); v = call("POST", f"/photos/{a}/denoise/preview", {"model": "light", "cx": .4, "cy": .6})
    for k in ("before", "after"): open(f"{W}/{k}.jpg", "wb").write(base64.b64decode(v[k].split(",")[1]))
    call("PUT", f"/photos/{a}/edit", {"exposure": 0.4}); assert call("POST", f"/photos/{a}/denoise/preview", {"model": "light"})["before"]; ok(f"preview, {v['seconds']} s")
    al = call("POST", "/albums", {"name": "A"}, want=201)["id"]; call("POST", f"/albums/{al}/members", {"photo_ids": ids}); call("PUT", f"/albums/{al}/order", {"photo_ids": [b, a]}); call("POST", "/photos/batch", {"photo_ids": [a], "rating": 4})
    j = job(call("POST", "/denoise", {"photo_ids": [a], "model": "light"})); assert j["state"] == "done", j; c = j["copies"][a]; it = call("GET", f"/photos/{c}")
    assert it["derived_from"] == a and it["rating"] == 4 and it["has_edit"] and it["filename"].endswith("-NR.dng") and members() == [b, c], it
    o = call("GET", f"/photos/{a}"); assert all(o[k] == it[k] for k in ("camera", "capture_dt", "lens", "focal_mm", "fnumber", "exposure", "iso", "w", "h", "orientation")), (o, it); assert call("GET", f"/photos/{c}/preview")[:2] == b"\xff\xd8"; ok("the copy has the original's data, edit and place")
    time.sleep(1.5); call("POST", "/scan", {}); assert call("GET", "/photos/count")["total"] == 3
    j = call("POST", "/denoise", {"photo_ids": [c, b], "model": "light"}); until("running", lambda: call("GET", f"/denoise/jobs/{j['id']}")["progress"] > 0.05); t = time.time(); call("POST", f"/denoise/jobs/{j['id']}/cancel", {}); assert job(j)["state"] == "cancelled" and time.time() - t < 3 and call("GET", "/photos/count")["total"] == 3; ok("cancel")
    call("DELETE", f"/photos/{a}/denoise", want=404); call("DELETE", f"/photos/{c}/denoise"); assert members() == [b, a] and not os.path.exists(it["path"]) and call("GET", "/photos/count")["total"] == 2; ok("the original comes back")
    shutil.copy(f"{W}/home/data/Trash/files/" + it["filename"], f"{W}/copy.dng"); print("all good")
finally: p.terminate(); p.wait()
