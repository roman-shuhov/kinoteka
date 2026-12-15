#!/usr/bin/env python3
"""Runs the real Kinoteka server on the demo library and records what the web client is told, for the demo that runs
in a browser with no server behind it.

    record.py <kinoteka binary> <build folder> <out folder>

The build folder holds the library made by make-library.py. The out folder receives `data.json` (every answer the
demo needs, and an index for its searches) and `media/` (pictures, subtitles and the films, under short names).

The server is set up the way a public demo server sets itself up: it is started once as one (`--demo`, from the
library's demo.json) and then again as an ordinary server on the same data, to be recorded as its owner sees it.
So the recording and the demo server the apps can open show the same library. With KINOTK_MEDIA set (the media
host, https://media.kinotk.com), a film the host keeps is played from there rather than from a copy in the demo.
"""
import json, os, re, shutil, signal, subprocess, sys, tempfile, time, urllib.error, urllib.parse, urllib.request
from urllib.parse import quote
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from catalog import FILMS, SHOWS, MISSING_PARTS, CUSTOM  # noqa: E402

PORT = 8391
BASE = f"http://127.0.0.1:{PORT}"
MEDIA = "/demo/media"   # where the demo's files are served from on kinotk.com

def call(method, path, body=None, token=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + "/api/v1" + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    with urllib.request.urlopen(req, timeout=60) as r:
        payload = r.read()
        if raw:
            return payload, r.headers.get("Content-Type", "")
        return json.loads(payload) if payload else None

def get(path, **kw):
    return call("GET", path, **kw)

def wait_for_scans():
    for _ in range(600):
        libs = get("/libraries")["libraries"]
        if libs and all(l.get("scan") in (None, {}) or not (l["scan"] or {}).get("running") for l in libs) and all(l["scanned_at"] for l in libs):
            return libs
        time.sleep(0.5)
    raise SystemExit("the scans did not finish")

def start(binary, data, log, *more):
    server = subprocess.Popen([str(binary), "--data", str(data), "--bind", f"127.0.0.1:{PORT}", *more], stdout=log, stderr=subprocess.STDOUT)
    for _ in range(100):
        try:
            get("/ping")
            return server
        except Exception:
            time.sleep(0.2)
    raise SystemExit("the server did not start; see server.log")

def stop(server):
    server.send_signal(signal.SIGINT)
    try:
        server.wait(10)
    except subprocess.TimeoutExpired:
        server.kill()

def main():
    binary, build, out = Path(sys.argv[1]), Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve()
    lib = Path(os.path.realpath(build / "library"))
    if out.exists():
        shutil.rmtree(out)
    (out / "media").mkdir(parents=True)
    data = Path(tempfile.mkdtemp(prefix="kinoteka-demo-"))
    log = open(build / "server.log", "w")
    # Set up as a demo server sets itself up, from demo.json: until it is, its API asks to wait.
    server = start(binary, data, log, "--demo", lib)
    try:
        for _ in range(1200):
            try:
                get("/home")
                break
            except urllib.error.HTTPError as e:
                if e.code != 503:
                    raise
                time.sleep(0.5)
        else:
            raise SystemExit("the demo did not get set up; see server.log")
    finally:
        stop(server)
    server = start(binary, data, log)
    try:
        record(lib, out, data)
    finally:
        stop(server)
        shutil.rmtree(data, ignore_errors=True)

def record(lib, out, datadir):
    plan = json.loads((lib / "demo.json").read_text(encoding="utf-8"))
    host = os.environ.get("KINOTK_MEDIA", "").strip().rstrip("/")
    libs = wait_for_scans()
    # Thumbnails and the like are made in the background; give them a moment.
    time.sleep(3)

    every = get("/items?kind=movie,show,season,episode&limit=500&sort=title")["items"]
    by_title = {}
    for it in every:
        by_title.setdefault((it["kind"], it["title"]), it)
    film_id = {f["slug"]: by_title[("movie", f["title"])]["id"] for f in FILMS}

    # The collections someone made, and what the household has watched, came with the setting up (demo.json).

    # Phones and televisions that paired with the server, and what they played.
    browser_caps = {"containers": ["mp4", "mov", "webm"], "video": ["h264"], "audio": ["aac", "mp3", "opus"], "max_height": 1080, "hdr": False, "ten_bit": False}
    devices = [("Anna's iPhone", "ios", ["metropolis", "movie-camera"]), ("Living room TV", "androidtv", ["the-general", "nosferatu", "sunrise"]),
               ("Kitchen iPad", "ipados", ["big-buck-bunny"]), ("Bedroom Roku", "roku", ["safety-last"])]
    for name, platform, plays in devices:
        token = call("POST", "/devices", {"name": name, "platform": platform})["token"]
        get("/devices/self", token=token)
        for slug in plays:
            detail = get(f"/items/{film_id[slug]}", token=token)
            answer = call("POST", f"/files/{detail['files'][0]['id']}/playback", {"caps": browser_caps, "start": 0}, token=token)
            if answer.get("session"):
                call("DELETE", f"/hls/{answer['session']}", token=token)
            time.sleep(0.3)

    # ── the answers ──
    rec = {}
    def keep(path, value=None):
        rec[path] = get(path) if value is None else value
        return rec[path]

    for p in ["/auth/me", "/setup", "/libraries", "/home", "/collections", "/fetch", "/fetch/progress", "/cast", "/system/info",
              "/settings", "/access", "/users", "/devices", "/auth/sessions", "/plugins", "/update", "/sessions", "/ping",
              "/search/suggest", "/genres"]:
        try:
            keep(p)
        except urllib.error.HTTPError as e:
            print("skip", p, e.code, file=sys.stderr)
    for l in libs:
        keep(f"/genres?library={l['id']}")
    for kind in ("movie", "show"):
        keep(f"/genres?kind={kind}")

    everything = get("/items?kind=movie,show,season,episode&limit=500&sort=title")["items"]
    details = {}
    for it in everything:
        details[it["id"]] = keep(f"/items/{it['id']}")
    people = {}
    for d in details.values():
        for c in d.get("credits") or d.get("cast") or []:
            pid = c.get("person_id") or c.get("id")
            if pid and pid not in people:
                people[pid] = keep(f"/people/{pid}")
    for c in rec["/collections"]["collections"]:
        keep(f"/collections/{c['id']}")
    # A playback answer as a browser gets it, to shape the demo's own on.
    first_file = details[film_id["metropolis"]]["files"][0]["id"]
    rec["playback-shape"] = call("POST", f"/files/{first_file}/playback", {"caps": browser_caps, "start": 0})
    if rec["playback-shape"].get("session"):
        call("DELETE", f"/hls/{rec['playback-shape']['session']}")
    suggest_fields = rec["/search/suggest"]["fields"]

    # ── the index the demo searches and sorts with ──
    index = {}
    for order, it in enumerate(everything):
        d = details[it["id"]]
        credits = d.get("credits") or []
        index[it["id"]] = {
            "order": order,
            "search": " ".join(x for x in [it.get("title"), it.get("original_title")] if x),
            "overview": d.get("overview") or "", "tagline": d.get("tagline") or "",
            "people": [{"id": c.get("person_id") or c.get("id"), "name": c["name"], "role": c.get("role")} for c in credits],
            "genres": d.get("genres") or [], "studio": d.get("studio") or "",
            "collections": [c["id"] for c in d.get("collections") or []],
            "season_number": it.get("season"), "index_number": it.get("index"),
        }
    collection_names = {c["id"]: c["name"] for c in rec["/collections"]["collections"]}

    # ── pictures, subtitles and films, as files of the demo ──
    media = out / "media"
    (media / "i").mkdir(); (media / "s").mkdir(); (media / "v").mkdir()
    fetched = {}
    # A picture's address may end in the server's `?v=…`, which changes when the picture does: the demo's own copy
    # needs none, and is fetched and named by the address without it.
    IMAGE = re.compile(r"^/api/v1/(images/\d+|items/\d+/thumb|collections/\d+/art/[\w-]+|people/\d+/image)(\?v=[\w.-]+)?$")
    def image(path, key):
        path = path.split("?", 1)[0]
        if path in fetched:
            return fetched[path]
        wide = key in ("backdrop", "thumb") or "/thumb" in path or path.endswith("/backdrop")
        payload, ctype = call("GET", path[len("/api/v1"):] + f"?w={1280 if wide else 780}", raw=True)
        ext = ".png" if "png" in ctype else ".webp" if "webp" in ctype else ".jpg"
        name = re.sub(r"[^a-z0-9]+", "-", path[len("/api/v1/"):].lower()).strip("-") + ext
        (media / "i" / name).write_bytes(payload)
        fetched[path] = f"{MEDIA}/i/{name}"
        return fetched[path]

    def rewrite(value, key=None):
        if isinstance(value, dict):
            return {k: rewrite(v, k) for k, v in value.items()}
        if isinstance(value, list):
            return [rewrite(v, key) for v in value]
        if isinstance(value, str) and IMAGE.match(value):
            return image(value, key)
        return value

    rec = {k: rewrite(v) for k, v in rec.items()}
    details = {k: rec[f"/items/{k}"] for k in details}

    # Films and subtitles: every file of every title, by its id.
    files = {}
    for d in details.values():
        for f in (d.get("files") or []) + (d.get("extras") or []):
            src = f.get("path")
            if not src or f["id"] in files:
                continue
            under = Path(os.path.realpath(src)).relative_to(lib).as_posix()
            key = plan.get("media", {}).get(under) if host else None
            if key:
                # The real film, from the media host: the demo keeps no copy of it.
                film = f"{host}/" + "/".join(quote(part, safe="") for part in key.split("/"))
            else:
                shutil.copy(src, media / "v" / f"{f['id']}.mp4")
                film = f"{MEDIA}/v/{f['id']}.mp4"
            subs = []
            for s in f.get("subtitles") or []:
                if s.get("url"):
                    payload, _ = call("GET", s["url"][len("/api/v1"):], raw=True)
                    name = f"{f['id']}-{s['id']}.vtt"
                    (media / "s" / name).write_bytes(payload)
                    subs.append({**s, "url": f"{MEDIA}/s/{name}", "supported": True})
            files[f["id"]] = {"url": film, "item": d["id"], "duration": f.get("duration"),
                              "audio": f.get("audio") or [], "subtitles": subs, "video": f.get("video")}

    # The parts of a series the library lacks, the way TMDB would list them, with their own posters.
    for c in rec["/collections"]["collections"]:
        page = rec[f"/collections/{c['id']}"]
        missing = MISSING_PARTS.get(c["name"])
        if not missing:
            continue
        parts = []
        for it in page["items"]:
            parts.append({"tmdb": None, "title": it["title"], "year": it.get("year"), "date": None, "overview": it.get("overview"),
                          "rating": it.get("rating"), "poster": (it.get("images") or {}).get("poster"), "item": it, "upcoming": False})
        for m in missing:
            art = f"fantomas-{m['n']}-poster.jpg"
            shutil.copy(Path(sys.argv[2]) / "art" / art, media / "i" / art)
            parts.append({"tmdb": None, "title": m["title"], "year": m["year"], "date": m["date"], "overview": m["overview"],
                          "rating": None, "poster": f"{MEDIA}/i/{art}", "item": None, "upcoming": False})
        parts.sort(key=lambda p: (p["year"] or 0, p["date"] or ""))
        page["parts"] = parts
        facts = page.setdefault("facts", {})
        facts["parts"] = len(parts)
        facts["missing"] = len(missing)
        facts["upcoming"] = 0

    # The answers read as a home server's would: its own address on a home network, its folders under /media.
    homes = {"Anna's iPhone": "192.168.1.31", "Living room TV": "192.168.1.40", "Kitchen iPad": "192.168.1.32", "Bedroom Roku": "192.168.1.41"}
    for dev in (rec.get("/devices") or {}).get("devices", []):
        where = homes.get(dev["name"], "192.168.1.30")
        dev["address"] = where
        for r in dev.get("recent") or []:
            r["address"] = where

    # And as a server would that runs in a container on a home network, rather than in this build's workshop.
    setup = rec.get("/setup") or {}
    setup["suggestions"] = [{"entries": 412, "kind": "photos", "path": "/media/Photos"}, {"entries": 37, "kind": "homevideos", "path": "/media/Home videos"}]
    setup.update({"runs_as": "kinoteka", "container": True})
    access = rec.get("/access") or {}
    access["gateways"] = ["192.168.1.1"]
    # What the server has been doing, asked last so that this recording's own asking is in it; with the disks of
    # such a home: a small one the server and its data are on, and the share the films are on.
    ops = keep("/ops")
    names = [l["name"] for l in rec["/libraries"]["libraries"]]
    ops["disks"] = [{"path": str(datadir), "holds": ["data"], "total": 118_000_000_000, "free": 61_400_000_000},
                    {"path": str(lib), "holds": names, "total": 3_600_000_000_000, "free": 1_420_000_000_000}]
    router = {"checked_at": int(time.time()), "choice": "ask", "error": None, "mapped": None, "public": "203.0.113.45"}
    for outside in (access.get("from_outside"), (rec.get("/devices") or {}).get("outside")):
        if outside:
            outside["port"] = 8321
            if "router" in outside:
                outside["router"] = dict(router)
    for info in (rec.get("/update"), (rec.get("/system/info") or {}).get("update")):
        if info:
            info.update({"blocker": None, "can_self_update": True, "repo": "roman-shuhov/kinoteka", "trusted_keys": 1})
            info["state"].update({"checked_at": int(time.time()), "latest": info.get("current")})

    data = {
        "answers": rec, "index": {str(k): v for k, v in index.items()}, "files": {str(k): v for k, v in files.items()},
        "summaries": [rewrite(it) for it in everything], "collection_names": collection_names, "fields": suggest_fields,
        "recorded_at": int(time.time()),
    }
    text = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    for was, now in [(f"http://127.0.0.1:{PORT}", "http://192.168.1.10:8321"), (f"127.0.0.1:{PORT}", "192.168.1.10:8321"),
                     (str(lib), "/media"), (str(datadir), "/var/lib/kinoteka"), ("127.0.0.1", "192.168.1.23")]:
        text = text.replace(json.dumps(was)[1:-1], json.dumps(now)[1:-1])
    (out / "data.json").write_text(text, encoding="utf-8")
    size = sum(p.stat().st_size for p in out.rglob("*") if p.is_file())
    print(f"recorded {len(rec)} answers, {len(files)} files, {len(fetched)} pictures; {size / 1e6:.1f} MB")

if __name__ == "__main__":
    main()
