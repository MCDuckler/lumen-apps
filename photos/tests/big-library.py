#!/usr/bin/env python3
"""A made-up library of 50,000 drawn photos with its own engine, for trying the app at that size.
usage: big-library.py ENGINE_BINARY WORK_DIR [COUNT]     then P3K_URL=http://127.0.0.1:8794 for the app
Makes WORK_DIR once; later runs only start its engine. Ctrl+C stops it. Never the real library.
WORK_DIR must not be inside a hidden folder (the engine skips those): target/big-library is fine."""
import colorsys, datetime, io, json, os, random, struct, subprocess, sys, time, urllib.request
from PIL import Image, ImageDraw

BIN, W, N, PORT = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), int((sys.argv[3:] or [50000])[0]), 8794
LIB = f"{W}/lib"


def picture(i):
    """A small landscape in its own colours, wide or tall."""
    r = random.Random(i)
    w, h = (240, 160) if i % 4 else (160, 240)
    hue = r.random()
    c = lambda dh, s, v: tuple(int(x * 255) for x in colorsys.hsv_to_rgb((hue + dh) % 1, s, v))
    im = Image.new("RGB", (w, h), c(0, .35, .9))
    d = ImageDraw.Draw(im)
    x, y, q = r.randrange(w), r.randrange(h // 2), r.randrange(10, 26)
    d.ellipse((x - q, y - q, x + q, y + q), fill=c(.5, .3, 1))
    for k in range(3):
        base = h * (5 + k * 1.5) / 10
        d.polygon([(0, h)] + [(px, base + r.randrange(-18, 18)) for px in range(0, w + 40, 40)] + [(w, h)], fill=c(.08 * k, .5, .7 - .18 * k))
    b = io.BytesIO()
    im.save(b, "JPEG", quality=70)
    return b.getvalue()


def exif(when, model):
    """An EXIF block with the camera and the time the picture was taken."""
    s = lambda t: t.encode() + b"\0"
    make, mod, dt = s("SONY"), s(model), s(when.strftime("%Y:%m:%d %H:%M:%S"))
    at = 8 + 2 + 3 * 12 + 4
    text = make + mod
    text += b"\0" * (len(text) % 2)
    sub = at + len(text)
    head = b"II*\0" + struct.pack("<IH", 8, 3)
    head += struct.pack("<HHII", 0x10F, 2, len(make), at) + struct.pack("<HHII", 0x110, 2, len(mod), at + len(make)) + struct.pack("<HHII", 0x8769, 4, 1, sub) + bytes(4)
    body = struct.pack("<H", 1) + struct.pack("<HHII", 0x9003, 2, len(dt), sub + 18) + bytes(4) + dt
    t = b"Exif\0\0" + head + text + body
    return b"\xff\xe1" + struct.pack(">H", len(t) + 2) + t


def make():
    r, pics = random.Random(1), [picture(i) for i in range(96)]
    names = ["Harbour", "Studio", "Mountains", "Market", "Concert", "Garden", "Old town", "Lake", "Snow", "Workshop"]
    n, day = 0, datetime.datetime(2026, 12, 20, 9)
    while n < N:
        k = min(N - n, r.choice([3, 8, 20, 40, 90, 160, 400]))
        d = f"{LIB}/{day:%Y}/{day:%Y-%m-%d} {r.choice(names)}"
        os.makedirs(d, exist_ok=True)
        t = day
        for _ in range(k):
            t += datetime.timedelta(seconds=r.randrange(4, 90))
            b = pics[r.randrange(96)]
            b = b[:2] + exif(t, "ILCE-7M3" if n % 3 else "ILCE-7M2") + b[2:]
            open(f"{d}/P{n:05}.jpg", "wb").write(b.ljust(4200, b"\0"))  # smaller ones count as icons
            n += 1
        day -= datetime.timedelta(days=r.choice([1, 2, 3, 6, 11, 25, 60]) * max(1, 26000 // N))


def call(m, p, body=None):
    q = urllib.request.Request(f"http://127.0.0.1:{PORT}/api{p}", method=m, data=None if body is None else json.dumps(body).encode())
    with urllib.request.urlopen(q, timeout=120) as f:
        return json.loads(f.read() or b"null")


if not os.path.exists(f"{W}/made"):
    os.makedirs(f"{W}/home", exist_ok=True)
    make()
    open(f"{W}/made", "w").close()
    print("pictures made", flush=True)
env = {**os.environ, "P3K_CONFIG": f"{W}/c.json", "P3K_DB": f"{W}/l.db", "P3K_CACHE_DIR": f"{W}/cache", "P3K_PORT": str(PORT), "P3K_CARDS": f"{W}/cards",
       "HOME": f"{W}/home", "XDG_DATA_HOME": f"{W}/home/data", "XDG_CONFIG_HOME": f"{W}/home/cfg", "USER": "nobody-here"}
e = subprocess.Popen(["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=3G", "nice", BIN], env=env, stdout=open(f"{W}/log", "a"), stderr=subprocess.STDOUT)
try:
    for _ in range(100):
        try:
            call("GET", "/health")
            break
        except OSError:
            time.sleep(.1)
    if call("GET", "/setup")["needs_setup"]:
        call("POST", "/setup", {"photos_root": LIB})
    total = -1
    while total < N * .99:
        time.sleep(3)
        total = call("GET", "/photos/count?kinds=all")["total"]
        print(total, "in the library", flush=True)
    # enough albums, pins and boards to fill any list (topped up when a run was cut short)
    have = call("GET", "/albums")["items"]
    if len(have) < 100:
        ids = [i["id"] for i in call("GET", "/photos?kinds=all&limit=500")["items"]]
        for a in range(len(have), 120):
            al = call("POST", "/albums", {"name": f"{random.choice(['Portraits', 'Trip', 'Best of', 'Prints', 'Family', 'Market', '25_Dec26_Party'])} {a + 2}"})
            call("POST", f"/albums/{al['id']}/members", {"photo_ids": random.sample(ids, min(len(ids), 5 + a * 3))})
            if a % 40 == 39:
                call("PATCH", f"/albums/{al['id']}", {"pinned": True})
        for b in ("Zine", "Website", "Marrakesh wall", "Print sale"):
            call("POST", "/boards", {"name": b})
    print("ready", flush=True)
    e.wait()
except KeyboardInterrupt:
    e.terminate()
