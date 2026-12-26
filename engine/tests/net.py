#!/usr/bin/env python3
"""Galleries against a pretend S3 (which checks every signature), phone access and the
iPhone's calls. usage: net.py ENGINE_BINARY WORK_DIR RAW_FILE...   (WORK_DIR must be new)"""
import hashlib, hmac, http.server, json, os, re, shutil, socket, subprocess, sys, threading, time, urllib.error, urllib.parse, urllib.request

BIN, W, RAWS = sys.argv[1], os.path.abspath(sys.argv[2]), sys.argv[3:]
LIB, PORT, S3 = f"{W}/lib", 8794, 8795
os.makedirs(LIB); os.makedirs(f"{W}/home")
for r in RAWS[:3]: shutil.copy(r, LIB)
KEY, SECRET = "AKTEST", "s3cr3t/with+chars"
store, down = {}, [False]

class Fake(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def answer(self, code, body=b""):
        self.send_response(code); self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def go(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)); path, _, q = self.path.partition("?")
        if down[0]: return self.answer(503, b"<Error><Code>Down</Code><Message>away</Message></Error>")
        a = re.fullmatch(r"AWS4-HMAC-SHA256 Credential=([^/]+)/(\d+)/auto/s3/aws4_request, SignedHeaders=([^,]+), Signature=(\w+)", self.headers["authorization"]); k, day, names, sig = a.groups()
        lines = "".join(f"{n}:{self.headers[n].strip()}\n" for n in names.split(";"))
        rq = "\n".join([self.command, path, q, lines, names, hashlib.sha256(body).hexdigest()])
        h = lambda key, m: hmac.new(key, m.encode(), hashlib.sha256).digest()
        key = h(h(h(h(b"AWS4" + SECRET.encode(), day), "auto"), "s3"), "aws4_request")
        want = h(key, "\n".join(["AWS4-HMAC-SHA256", self.headers["x-amz-date"], f"{day}/auto/s3/aws4_request", hashlib.sha256(rq.encode()).hexdigest()])).hex()
        if k != KEY or want != sig: return self.answer(403, b"<Error><Code>SignatureDoesNotMatch</Code></Error>")
        name = urllib.parse.unquote(path)[len("/pics/"):]; Q = dict(urllib.parse.parse_qsl(q))
        if self.command == "GET":
            ks = sorted(n for n in store if n.startswith(Q.get("prefix", ""))); i = int(Q.get("continuation-token", 0)); pg = ks[i:i + 4]; more = i + 4 < len(ks)
            return self.answer(200, ("<L>" + f"<IsTruncated>{str(more).lower()}</IsTruncated>" + (f"<NextContinuationToken>{i + 4}</NextContinuationToken>" if more else "") + "".join(f"<Contents><Key>{n}</Key></Contents>" for n in pg) + "</L>").encode())
        if self.command == "PUT":
            src = self.headers.get("x-amz-copy-source"); store[name] = store[urllib.parse.unquote(src)[len("/pics/"):]] if src else (body, self.headers["cache-control"])
            return self.answer(200)
        store.pop(name, None); self.answer(204)
    do_GET = do_PUT = do_DELETE = go
srv = http.server.ThreadingHTTPServer(("127.0.0.1", S3), Fake); threading.Thread(target=srv.serve_forever, daemon=True).start()

env = {**os.environ, "P3K_CONFIG": f"{W}/c.json", "P3K_DB": f"{W}/l.db", "P3K_CACHE_DIR": f"{W}/cache", "P3K_PORT": str(PORT), "P3K_PLAIN_HTTP": "1", "HOME": f"{W}/home", "XDG_DATA_HOME": f"{W}/home/data", "USER": "nobody-here"}
log = open(f"{W}/log", "a")
json.dump({"photos_root": LIB, "trusted_hosts": ["me.example"]}, open(f"{W}/c.json", "w"))
p = subprocess.Popen(["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=4G", BIN], env=env, stderr=log)
def call(m, path, body=None, want=200, headers={}, host="127.0.0.1", full=False):
    r = urllib.request.Request(f"http://{host}:{PORT}/api{path}", method=m, data=None if body is None else json.dumps(body).encode(), headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=60) as f: s, b, hd = f.status, f.read(), f.headers
    except urllib.error.HTTPError as e: s, b, hd = e.code, e.read(), e.headers
    assert s == want, (m, path, s, b[:300])
    if full: return b, hd
    return json.loads(b) if b[:1] in b"{[" else b
def until(what, f, t=40):
    end = time.time() + t
    while time.time() < end:
        try:
            v = f()
            if v: return v
        except OSError: pass
        time.sleep(.15)
    raise AssertionError(what)
def ok(s): print("ok  ", s, flush=True)
def done(j): return until("sync", lambda: (v := call("GET", f"/publish/jobs/{j['id']}"))["state"] != "running" and v)
def manifest(slug): return json.loads(store[f"g/{slug}/manifest.json"][0])

try:
    until("start", lambda: call("GET", "/health")["ok"]); until("scan", lambda: call("GET", "/photos/count")["total"] == 3)
    ids = [i["id"] for i in call("GET", "/photos?sort=capture_asc")["items"]]
    st = {"endpoint": f"http://127.0.0.1:{S3}", "access_key_id": KEY, "secret_access_key": "wrong", "bucket": "pics", "base_url": "http://g.example/"}
    assert not call("GET", "/publish/status")["configured"]; call("PUT", "/publish/settings", st, want=422); assert not call("GET", "/publish/status")["configured"]
    s = call("PUT", "/publish/settings", {**st, "secret_access_key": SECRET}); assert s["configured"] and SECRET not in json.dumps(s) and oct(os.stat(f"{W}/c.json").st_mode)[-3:] == "600"; ok("storage is tried before it is saved, the secret stays inside")
    a = call("POST", "/albums", {"name": "Süd & Meer"}, want=201)["id"]; call("POST", f"/albums/{a}/members", {"photo_ids": ids[:2]})
    g = call("POST", "/publish/targets", {"album_id": a, "auto_sync": False}); slug = g["slug"]; assert re.fullmatch(r"s-d-meer-[0-9a-f]{8}", slug), slug
    call("PUT", f"/photos/{ids[0]}/edit", {"exposure": 0.3}); call("POST", f"/photos/batch", {"photo_ids": [ids[1]], "rating": -1})
    j = done(call("POST", f"/publish/targets/{g['id']}/sync")); assert j["state"] == "done" and j["uploaded"] == 1, j
    call("POST", f"/photos/batch", {"photo_ids": [ids[1]], "rating": 3}); j = done(call("POST", f"/publish/targets/{g['id']}/sync")); assert (j["uploaded"], j["unchanged"]) == (1, 1)
    m = manifest(slug); assert m["count"] == 2 and m["title"] == "Süd & Meer" and len(store) == 7 and all(f"g/{slug}/{d}/{x['k']}.{e}" in store for x in m["photos"] for d, e in (("t", "webp"), ("w", "jpg"), ("f", "jpg")))
    assert all(b"Exif" not in v[0][:4000] for v in store.values()); ok("sync: rejected photos stay out, no metadata goes along")
    old = m["photos"][0]["k"]; call("PUT", f"/photos/{ids[0]}/edit", {"exposure": -0.3}); assert call("GET", f"/publish/targets/{g['id']}/plan")["upload"] == 1 and call("GET", "/activity/galleries")[0]["changed"] == 1
    done(call("POST", f"/publish/targets/{g['id']}/sync")); assert manifest(slug)["photos"][0]["k"] != old and not any(old in k for k in store) and len(store) == 7; ok("an edit replaces its files")
    call("PUT", f"/albums/{a}/order", {"photo_ids": [ids[1], ids[0]]}); assert call("GET", f"/publish/targets/{g['id']}/plan")["reorder"]; done(call("POST", f"/publish/targets/{g['id']}/sync")); assert manifest(slug)["photos"][0]["k"].startswith(ids[1]); ok("order made by hand")
    os.rename(LIB, LIB + "-away"); call("POST", "/scan", {}); pl = call("GET", f"/publish/targets/{g['id']}/plan"); assert not pl["dirty"], pl; os.rename(LIB + "-away", LIB); call("POST", "/scan", {}); ok("an unplugged drive takes nothing offline")
    call("DELETE", f"/albums/{a}/members", {"photo_ids": [ids[0]]}); store[f"g/{slug}/w/stray.jpg"] = (b"", ""); store["g/other-12345678/w/x.jpg"] = (b"", "")
    j = done(call("POST", f"/publish/targets/{g['id']}/sync")); assert j["removed"] == 1 and call("POST", f"/publish/targets/{g['id']}/reconcile")["orphans_deleted"] == 1 and len(store) == 5; ok("taken down; strays cleaned")
    j = done(call("POST", f"/publish/targets/{g['id']}/refresh_link", {"title": "Neu"})); assert j["state"] == "done", j; n = call("GET", f"/publish/targets/{g['id']}"); assert n["slug"].startswith("neu-") and manifest(n["slug"])["title"] == "Neu" and not any(k.startswith(f"g/{slug}/") for k in store) and len(store) == 5; ok("new link, old one dead")
    assert call("GET", f"/publish/targets/{g['id']}/qr.png")[:4] == b"\x89PNG"; call("PATCH", f"/publish/targets/{g['id']}", {"title": "Auto", "auto_sync": True}); until("auto sync", lambda: manifest(n["slug"])["title"] == "Auto"); ok("syncs by itself")
    fulls = lambda: [k for k in store if "/f/" in k]; assert fulls(); call("PATCH", f"/publish/targets/{g['id']}", {"full_res": False}); until("full files gone", lambda: not fulls() and not any(p["full"] for p in manifest(n["slug"])["photos"]))
    call("PATCH", f"/publish/targets/{g['id']}", {"full_res": True}); until("full files back", lambda: fulls() and all(p["full"] for p in manifest(n["slug"])["photos"])); ok("downloads off takes the full files offline, on brings them back")
    down[0] = True; call("DELETE", f"/albums/{a}", want=502); assert call("GET", f"/albums/{a}")["name"]; down[0] = False
    assert call("DELETE", f"/albums/{a}")["unpublished"] == [n["slug"]] and list(store) == ["g/other-12345678/w/x.jpg"]; ok("an album isn't deleted while its gallery can't be taken offline")

    # phone
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.connect(("192.0.2.1", 9)); ip = u.getsockname()[0]
    def closed():
        try: urllib.request.urlopen(f"http://{ip}:{PORT}/api/health", timeout=3); return False
        except urllib.error.HTTPError: return False
        except OSError: return True
    assert closed() and not call("GET", "/phone")["enabled"]; call("GET", "/phone/qr.png", want=409)
    f = call("PUT", "/phone", {"enabled": True}); tok = f["pair"].split("token=")[1]; until("open", lambda: not closed()); assert call("GET", "/phone/qr.png")[:4] == b"\x89PNG"
    H = {"Authorization": f"Bearer {tok}"}; call("GET", "/photos", host=ip, want=401); call("GET", "/photos", host=ip, want=401, headers={"Authorization": "Bearer " + "x" * 48}); assert call("GET", "/photos", host=ip, headers=H)["items"]
    for u in ("/phone", "/publish/settings", "/setup", "/library/roots"): call("GET", u, host=ip, want=403, headers=H)
    X = {"X-Forwarded-For": "1.2.3.4"}; call("GET", "/photos", want=401, headers=X); call("GET", "/photos", headers={**X, "Host": "me.example"}); call("GET", "/photos", want=403, headers={"Host": "me.example"}); call("GET", "/phone", want=403, headers={**X, "Host": "me.example"})
    call("PUT", "/phone", {"new_token": True}); call("GET", "/photos", host=ip, want=401, headers=H); call("PUT", "/phone", {"enabled": False}); until("closed", closed); call("GET", "/health"); ok("phones: only when allowed, only with the token, never the settings")

    # iPhone
    call("PUT", f"/photos/{ids[0]}/edit", {"exposure": 0.2}); now = time.time()
    r = call("POST", "/ops", {"ops": [{"op": "rating", "ts": now, "photo_id": ids[0], "rating": 4, "client_op_id": "a"}, {"op": "rating", "ts": now - 999, "photo_id": ids[0], "rating": 1}, {"op": "edit", "ts": now - 999, "photo_id": ids[0], "recipe": {"exposure": 1}},
        {"op": "edit", "ts": now, "photo_id": ids[1], "recipe": {"exposure": 1}, "preset_id": 999}, {"op": "flag", "ts": now, "photo_ids": ids, "favorite": True}, {"op": "album_add", "ts": now, "album_id": 777, "photo_ids": ids}, {"op": "nope", "ts": now, "photo_id": "x"}, {"op": "edit_delete", "ts": now + 9e9, "photo_id": ids[1]}]})["results"]
    assert [x["applied"] for x in r] == [True, False, False, True, True, False, False, True] and r[0]["client_op_id"] == "a" and r[5]["error"] and r[6]["error"], r; ok("offline changes: the newest wins, bad ones don't stop the rest")
    assert call("POST", "/sync/set", {"photo_ids": ids + ["nope"]})["added"] == 3; s = call("GET", "/sync/set"); assert s["count"] == 3 and all(i["available"] and i["w"] for i in s["items"])
    i = next(i for i in s["items"] if i["id"] == ids[0]); b, h = call("GET", f"/photos/{ids[0]}/export?variant=web&hash={i['recipe_hash']}", full=True); assert b[:2] == b"\xff\xd8" and f'photoshopper:id="{ids[0]}"'.encode() in b[:3000] and h["X-Variant"] == "web" and max(int(h["X-Width"]), int(h["X-Height"])) == 2048
    call("GET", f"/photos/{ids[0]}/export?hash=old", want=409); until("prepared", lambda: all(i["rendered"] for i in call("GET", "/sync/set")["items"])); assert call("DELETE", "/sync/set", {"photo_ids": ids[:1]})["removed"] == 1; ok("the phone's set")
    print("all good")
finally:
    p.terminate(); p.wait()
