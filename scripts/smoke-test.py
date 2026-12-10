#!/usr/bin/env python3
"""End-to-end smoke test: builds a synthetic library, starts a real server on
a temporary data folder and checks scanning, artwork, music, playback
negotiation, HLS transcoding, subtitles, editing, plugins, request guards,
access control (home and outside connections, accounts, sign-in) and update
bundles through the public API. A second server, pointed at local stand-ins
for TMDB, the theme database and yt-dlp, checks pulling extras and music.

    python3 scripts/smoke-test.py [--binary target/debug/kinoteka] [--media DIR] [--keep]

Needs ffmpeg/ffprobe on PATH. Uses only the Python standard library.
"""
import argparse
import http.server
import json
import os
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WEB = {"containers": ["mp4", "webm"], "video": ["h264", "vp8", "vp9"], "audio": ["aac", "mp3", "opus", "vorbis"]}
failures = []
checks = 0


def check(name, condition, detail=""):
    global checks
    checks += 1
    if condition:
        print(f"  ok    {name}")
    else:
        failures.append(name)
        print(f"  FAIL  {name}  {detail}")


def cookie_of(headers):
    """The session cookie from a sign-in response, ready to send back."""
    raw = headers.get("Set-Cookie") or ""
    return raw.split(";")[0] if raw.startswith("kinoteka_session=") else None


# What the stand-in TMDB says exists for The Matrix (id 603). Links, never files.
VIDEOS = {"id": 603, "results": [
    {"site": "YouTube", "key": "clipAAAAAAA", "type": "Clip", "name": "Lobby scene", "official": True, "size": 1080, "iso_639_1": "en"},
    {"site": "YouTube", "key": "trailerAAAA", "type": "Trailer", "name": "Official Trailer", "official": True, "size": 1080, "iso_639_1": "en", "published_at": "1999-02-01T00:00:00.000Z"},
    {"site": "YouTube", "key": "goneAAAAAAA", "type": "Featurette", "name": "Removed video", "official": True, "size": 720, "iso_639_1": "en"},
    {"site": "YouTube", "key": "../../../etc", "type": "Trailer", "name": "Hostile key"},
]}


class StandIn(http.server.BaseHTTPRequestHandler):
    """Answers like TMDB (/3/…) and like the theme database (/themes/…)."""
    seen = []
    # (path with query, Authorization header) of every request, to see which key was sent and how.
    asked = []

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        StandIn.seen.append(self.path)
        StandIn.asked.append((self.path, self.headers.get("Authorization")))
        body, code = {"status_message": "not found"}, 404
        if url.path == "/3/movie/603/videos":
            body, code = VIDEOS, 200
        elif url.path == "/3/search/movie":
            body, code = {"results": []}, 200
        elif url.path == "/themes/movies/themoviedb/603.json":
            body, code = {"id": 603, "title": "The Matrix", "youtube_theme_url": "https://www.youtube.com/watch?v=themeAAAAAA"}, 200
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


# A stand-in for yt-dlp: makes a two-second clip with ffmpeg and reports progress the way the real one does.
FAKE_YTDLP = r"""#!/usr/bin/env python3
import subprocess, sys
args = sys.argv[1:]
if "--version" in args:
    print("2026.01.01"); sys.exit(0)
url, audio = args[-1], "-x" in args
assert args[-2] == "--", "the URL must come after --"
if "gone" in url:
    print("ERROR: [youtube] goneAAAAAAA: Video unavailable", file=sys.stderr); sys.exit(1)
out = args[args.index("-o") + 1].replace("%(ext)s", "m4a" if audio else "mp4")
src = ["-f", "lavfi", "-t", "2", "-i", "sine=frequency=500"]
if not audio:
    src = ["-f", "lavfi", "-t", "2", "-i", "testsrc=size=320x180:rate=24"] + src + ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
for pct in (12.5, 50.0, 100.0):
    print(f"[download] {pct:5.1f}% of 1.00MiB at 1.00MiB/s ETA 00:01", flush=True)
subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y"] + src + ["-c:a", "aac", out], check=True)
"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=os.path.join(ROOT, "target", "debug", "kinoteka"))
    ap.add_argument("--media", help="reuse a library made by make-test-library.sh")
    ap.add_argument("--keep", action="store_true", help="keep the temporary folder")
    args = ap.parse_args()
    binary = os.path.abspath(args.binary)
    tmp = tempfile.mkdtemp(prefix="kinoteka-smoke-")
    media = args.media or os.path.join(tmp, "media")
    data = os.path.join(tmp, "data")
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    api = base + "/api/v1"

    def call(method, path, body=None, headers=None, raw=False):
        data_bytes = json.dumps(body).encode() if body is not None else None
        h = {"Content-Type": "application/json"} if body is not None else {}
        h.update(headers or {})
        req = urllib.request.Request(api + path, data=data_bytes, headers=h, method=method)
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                payload = r.read()
                return (r.status, r.headers, payload) if raw else json.loads(payload or b"null")
        except urllib.error.HTTPError as e:
            payload = e.read()
            return (e.code, e.headers, payload) if raw else {"http_error": e.code, "body": payload.decode(errors="replace")}

    get = lambda path: call("GET", path)
    server = None
    try:
        if not args.media:
            print("Building the test library (about a minute)…")
            subprocess.run([os.path.join(ROOT, "scripts", "make-test-library.sh"), media], check=True, stdout=subprocess.DEVNULL)

        os.makedirs(os.path.join(data, "plugins"))
        events_file = os.path.join(tmp, "events.txt")
        with open(os.path.join(data, "plugins", "record.py"), "w") as f:
            f.write("# kinoteka: events=playback.*\nimport json, sys\ne = json.load(sys.stdin)\n"
                    f"open({events_file!r}, 'a').write(e['event'] + ' ' + e['data']['item']['title'] + '\\n')\n")

        # A plugin that calls back into the API whenever the access switches change.
        probe_file = os.path.join(tmp, "probe.txt")
        with open(os.path.join(data, "plugins", "probe.py"), "w") as f:
            f.write("# kinoteka: events=access.changed\nimport os, urllib.request, urllib.error\n"
                    "def status(headers):\n"
                    "    try:\n"
                    "        return urllib.request.urlopen(urllib.request.Request(os.environ['KINOTEKA_URL'] + '/api/v1/settings', headers=headers), timeout=10).status\n"
                    "    except urllib.error.HTTPError as e:\n"
                    "        return e.code\n"
                    f"open({probe_file!r}, 'a').write(f\"{{status({{}})}} {{status({{'Authorization': 'Bearer ' + os.environ['KINOTEKA_TOKEN']}})}}\\n\")\n")

        log = open(os.path.join(tmp, "server.log"), "w")
        server = subprocess.Popen([binary, "--data", data, "--bind", f"127.0.0.1:{port}", "--offline"], stdout=log, stderr=subprocess.STDOUT)
        for _ in range(100):
            try:
                if get("/ping").get("product") == "kinoteka":
                    break
            except Exception:
                time.sleep(0.1)
        else:
            raise SystemExit("the server did not start; see " + log.name)

        print("First run")
        fresh = get("/setup")
        check("a new server asks to be set up", get("/auth/me").get("setup_needed") is True and fresh.get("needed") is True, str(fresh)[:200])
        check("the wizard is told what it needs",
              [k["kind"] for k in fresh["kinds"]] == ["movies", "shows", "photos", "homevideos"] and isinstance(fresh["suggestions"], list)
              and fresh["tmdb"] == {"own_key": False, "builtin_key": False, "language": "en-US", "offline": True}
              and fresh["access"] == {"outside": "off", "home": "open", "accounts": 0, "min_password": 10}
              and fresh["address"] == f"http://127.0.0.1:{port}" and fresh["runs_as"], str(fresh)[:400])
        r = call("POST", "/libraries", {"name": "Nope", "kind": "movies", "paths": [os.path.join(tmp, "no-such-folder")]})
        check("a folder that is not there is refused with the reason", r.get("http_error") == 400 and "does not exist" in r["body"], str(r)[:200])

        print("Libraries and scanning")
        for name, kind in [("Movies", "movies"), ("Shows", "shows"), ("Photos", "photos"), ("Home videos", "homevideos")]:
            call("POST", "/libraries", {"name": name, "kind": kind, "paths": [os.path.join(media, kind)]})
        for _ in range(600):
            libs = get("/libraries")["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        counts = {l["kind"]: l["item_count"] for l in libs}
        check("every library was scanned", counts == {"movies": 5, "shows": 2, "photos": 9, "homevideos": 3}, str(counts))
        check("a server with a library no longer asks to be set up", get("/auth/me").get("setup_needed") is False)

        movies = {m["title"]: m for m in get("/items?kind=movie")["items"]}
        check("movie names are parsed", set(movies) == {"The Matrix", "The Matrix Reloaded", "Big Buck Bunny", "Heat", "Солярис"}, str(sorted(movies)))
        matrix = get(f"/items/{movies['The Matrix']['id']}")
        mfile = matrix["files"][0]
        check("NFO details are read", matrix["year"] == 1999 and "hacker" in (matrix["overview"] or "") and matrix["content_rating"] == "R")
        check("NFO cast, genres and ids are read", len(matrix["credits"]) == 5 and matrix["genres"] == ["Action", "Science Fiction"] and matrix["tmdb_id"] == 603)
        check("local artwork is found", {i["kind"] for i in matrix["all_images"]} == {"poster", "backdrop"})
        check("extras are found", sorted(e["extra_type"] for e in matrix["extras"]) == ["behindthescenes", "trailer"])
        check("theme music and soundtrack are found, theme first",
              [(m["extra_type"], m["label"]) for m in matrix["music"]] == [("theme", "Theme"), ("soundtrack", "Main Title"), ("soundtrack", "Trinity Infinity")]
              and all(m["duration"] for m in matrix["music"]), str(matrix["music"])[:300])
        st, hd, body = call("GET", f'/files/{matrix["music"][0]["id"]}/stream', headers={"Range": "bytes=0-99"}, raw=True)
        check("music streams as audio", st == 206 and hd["Content-Type"] == "audio/mpeg", f'{st} {hd["Content-Type"]}')
        check("audio tracks are listed", [a["language"] for a in mfile["audio"]] == ["en", "ru"])
        check("sidecar and embedded subtitles are listed", [s["id"][0] for s in mfile["subtitles"]] == ["s", "e"])
        check("chapters are read", len(mfile["chapters"]) == 2)
        reloaded = get(f"/items/{movies['The Matrix Reloaded']['id']}")
        check("several files become versions", [f["label"] for f in reloaded["files"]] == ["360p", "720p"])
        collections = get("/collections")["collections"]
        check("NFO sets become a collection", [(c["name"], c["count"]) for c in collections] == [("The Matrix Collection", 2)])
        check("loose release names are parsed", movies["Heat"]["year"] == 1995 and movies["Heat"]["images"]["poster"] is not None)

        shows = {s["title"]: s for s in get("/items?kind=show")["items"]}
        check("shows are found, including loose episodes", set(shows) == {"Breaking Bad", "The Expanse"}, str(sorted(shows)))
        bb = get(f"/items/{shows['Breaking Bad']['id']}")
        check("seasons and specials", [s["index"] for s in bb["children_items"]] == [0, 1, 2])
        check("a show's theme-music folder is found", [(m["extra_type"], m["label"]) for m in bb["music"]] == [("theme", "Main Theme")] and bb["extras"] == [], str(bb["music"])[:200])
        s1 = get(f"/items/{[s for s in bb['children_items'] if s['index'] == 1][0]['id']}")
        check("episode numbers and titles", [(e["index"], e["title"]) for e in s1["children_items"]] == [(1, "Pilot"), (2, "Cat's in the Bag"), (3, "Episode 3")])

        photos = get("/items?kind=photo,video&library=3&sort=taken&order=desc")["items"]
        check("photos and clips share a timeline", len(photos) == 9 and sum(p["kind"] == "video" for p in photos) == 1)
        clip = [p for p in photos if p["kind"] == "video"][0]
        check("rotated phone video is portrait", clip["width"] < clip["height"], f'{clip["width"]}x{clip["height"]}')

        print("Images and streaming")
        st, hd, body = call("GET", f"{matrix['images']['poster'].removeprefix('/api/v1')}?w=320", raw=True)
        check("artwork is resized", st == 200 and body[:2] == b"\xff\xd8" and len(body) < 200_000)
        st, hd, body = call("GET", f"/items/{movies['Солярис']['id']}/thumb?w=480", raw=True)
        check("a video frame stands in for missing artwork", st == 200 and body[:2] == b"\xff\xd8")
        st, hd, body = call("GET", f"/items/{photos[0]['id']}/thumb?w=320", raw=True)
        check("photo thumbnails", st == 200 and len(body) > 500)
        bunny = get(f"/items/{movies['Big Buck Bunny']['id']}")["files"][0]
        st, hd, body = call("GET", f"/files/{bunny['id']}/stream", headers={"Range": "bytes=100-299"}, raw=True)
        check("direct streams honour ranges", st == 206 and len(body) == 200 and hd["Content-Type"] == "video/mp4")

        print("Playback")
        p = call("POST", f"/files/{bunny['id']}/playback", {"caps": WEB})
        check("compatible files play directly", p.get("method") == "direct", str(p)[:200])
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB, "audio": 1, "start": 40})
        check("incompatible files are converted", p.get("method") == "hls" and p["audio_selected"] == 1, str(p)[:200])
        sid = p["session"]
        st, hd, playlist = call("GET", f"/hls/{sid}/index.m3u8", raw=True)
        segments = [l for l in playlist.decode().splitlines() if l.startswith("seg-")]
        check("the playlist covers the whole film", len(segments) == 23 and playlist.decode().rstrip().endswith("#EXT-X-ENDLIST"), str(len(segments)))
        t = time.time()
        st, hd, seg = call("GET", f"/hls/{sid}/seg-10.ts", raw=True)
        check("the encoder starts at the requested position", st == 200 and seg[:1] == b"G" and len(seg) > 10_000, f"{st} in {time.time() - t:.1f}s")
        st, hd, seg = call("GET", f"/hls/{sid}/seg-2.ts", raw=True)
        check("seeking backwards restarts the encoder", st == 200 and seg[:1] == b"G")
        st, hd, seg = call("GET", f"/hls/{sid}/seg-22.ts", raw=True)
        check("the last segment is served", st == 200 and seg[:1] == b"G")
        st, _, _ = call("GET", f"/hls/{sid}/seg-23.ts", raw=True)
        check("segments past the end do not exist", st == 404)
        call("DELETE", f"/hls/{sid}")
        check("sessions are closed", get("/sessions")["sessions"] == [])
        heat = get(f"/items/{movies['Heat']['id']}")["files"][0]
        p = call("POST", f"/files/{heat['id']}/playback", {"caps": WEB})
        st, hd, seg = call("GET", f"/hls/{p['session']}/seg-0.ts", raw=True)
        check("HDR HEVC is converted (tone-mapped when ffmpeg can)", st == 200 and seg[:1] == b"G", str(p.get("transcode")))
        call("DELETE", f"/hls/{p['session']}")

        st, hd, vtt = call("GET", f"/files/{mfile['id']}/subtitles/s0.vtt", raw=True)
        check("Windows-1251 subtitles become WebVTT", st == 200 and "Проснись" in vtt.decode() and vtt.startswith(b"WEBVTT"))
        st, hd, vtt = call("GET", f"/files/{mfile['id']}/subtitles/e3.vtt", raw=True)
        check("embedded subtitles are extracted", st == 200 and "Wake up, Neo" in vtt.decode())

        print("Editing, progress and plugins")
        sol = movies["Солярис"]["id"]
        call("PUT", f"/items/{sol}", {"title": "Solaris", "original_title": "Солярис", "genres": ["Drama"]})
        found = [i["title"] for i in get("/items?q=" + urllib.parse.quote("СОЛЯРИС"))["items"]]
        check("edits apply and search folds Cyrillic case", found == ["Solaris"], str(found))
        call("POST", f"/libraries/1/scan")
        time.sleep(2)
        check("edits survive a rescan", get(f"/items/{sol}")["title"] == "Solaris")
        call("POST", f"/items/{movies['Big Buck Bunny']['id']}/progress", {"position": 25, "duration": 60, "event": "start"})
        call("POST", f"/items/{movies['Big Buck Bunny']['id']}/progress", {"position": 30, "duration": 60, "event": "stop"})
        check("progress shows up under continue watching", [i["title"] for i in get("/home")["resume"]] == ["Big Buck Bunny"])
        for _ in range(50):
            if os.path.exists(events_file) and len(open(events_file).read().splitlines()) >= 2:
                break
            time.sleep(0.1)
        seen = open(events_file).read().splitlines() if os.path.exists(events_file) else []
        check("plugins receive events in order", seen == ["playback.started Big Buck Bunny", "playback.stopped Big Buck Bunny"], str(seen))

        print("Guards")
        st, _, _ = call("GET", "/ping", headers={"Host": "attacker.example.com"}, raw=True)
        check("foreign Host headers are refused", st == 403)
        st, _, _ = call("POST", "/scan", {}, headers={"Origin": "http://evil.example"}, raw=True)
        check("cross-site requests are refused", st == 403)
        r = call("GET", f"/items/{movies['Heat']['id']}/fetch/search")
        check("offline mode blocks fetching", r.get("http_error") == 403, str(r)[:120])
        r = call("POST", "/update/check")
        check("offline mode blocks update checks", "offline" in (r["state"]["error"] or ""))

        print("A folder that goes away (a disk unplugged, a network share offline)")

        def rescan():
            """Scans the movie library and returns it once that scan is done."""
            time.sleep(1.05 - (time.time() % 1.0))  # scans are stamped to the second: start in a fresh one
            asked = int(time.time())
            call("POST", "/libraries/1/scan")
            lib = {}
            for _ in range(300):
                lib = [l for l in get("/libraries")["libraries"] if l["id"] == 1][0]
                s = lib["scan"] or {}
                if not s.get("running") and not s.get("queued") and (s.get("finished_at") or 0) >= asked:
                    break
                time.sleep(0.1)
            return lib

        films, away = os.path.join(media, "movies"), os.path.join(media, "movies.away")
        os.rename(films, away)
        os.mkdir(films)  # what an unmounted share looks like: the folder is there, with nothing in it
        lib = rescan()
        note = (lib["scan"] or {}).get("error") or ""
        check("an empty folder is not taken for deleted films", lib["item_count"] == 5 and "is empty" in note and "kept" in note, f'{lib["item_count"]} {note}')
        os.rmdir(films)
        lib = rescan()
        check("neither is a folder that is not there", lib["item_count"] == 5 and "Folder not found" in ((lib["scan"] or {}).get("error") or ""), str(lib["scan"]))
        kept = get(f"/items/{matrix['id']}")
        check("what was known about the films is still there", kept.get("title") == "The Matrix" and len(kept["files"]) >= 1 and kept["images"].get("poster"), str(kept)[:200])
        os.rename(away, films)
        lib = rescan()
        check("when the folder is back, so is everything, with no complaint", lib["item_count"] == 5 and not (lib["scan"] or {}).get("error"), str(lib["scan"]))
        if os.geteuid() != 0:
            locked = os.path.join(films, "The Matrix (1999)")
            os.chmod(locked, 0)
            lib = rescan()
            note = (lib["scan"] or {}).get("error") or ""
            os.chmod(locked, 0o755)
            check("a folder that cannot be read is not taken for deleted films", lib["item_count"] == 5 and "could not be read" in note and "Nothing from that folder was removed" in note,
                  f'{lib["item_count"]} {note}')
            lib = rescan()
            check("…and the complaint goes when it can be read again", lib["item_count"] == 5 and not (lib["scan"] or {}).get("error"), str(lib["scan"]))
        else:
            print("  skip  the unreadable-folder check (root can read everything)")
        extra = os.path.join(films, "Extra Film (2010)")
        os.mkdir(extra)
        shutil.copy(os.path.join(films, "Big Buck Bunny (2008)", "Big Buck Bunny (2008).mp4"), os.path.join(extra, "Extra Film (2010).mp4"))
        added = rescan()["item_count"]
        shutil.rmtree(extra)
        lib = rescan()
        check("films that are really deleted still leave the library", (added, lib["item_count"]) == (6, 5) and not (lib["scan"] or {}).get("error"), f'{added} {lib["item_count"]}')

        print("Access: home, outside and sign-in")
        outside = {"Via": "1.1 some-proxy"}  # anything that came through an unlisted proxy counts as outside
        me = get("/auth/me")
        check("a home connection needs no sign-in by default", me["zone"] == "home" and me["role"] == "admin" and not me["sign_in_required"], str(me))
        st, hd, body = call("GET", "/home", headers=outside, raw=True)
        check("outside connections are refused by default", st == 403 and json.loads(body).get("refused") is True, f"{st} {body[:120]}")
        req = urllib.request.Request(base + "/", headers=outside)
        try:
            urllib.request.urlopen(req, timeout=30)
            st, page = 200, b""
        except urllib.error.HTTPError as e:
            st, page = e.code, e.read()
        check("…with a page that says why, and not even the web client", st == 403 and b"only opens at home" in page and b"app.js" not in page, f"{st}")
        with socket.create_connection(("127.0.0.1", port), timeout=10) as raw:
            raw.sendall(b"GET /api/v1/auth/me HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            answer = raw.recv(200)
        check("HTTP/1.0, which only forwarders still speak, counts as outside", b" 403 " in answer.split(b"\r\n")[0], str(answer[:40]))
        r = call("PUT", "/access", {"outside": "signin"})
        check("outside sign-in cannot be enabled without an account", r.get("http_error") == 400, str(r)[:160])
        r = call("POST", "/users", {"name": "owner", "password": "short"})
        check("short passwords are refused", r.get("http_error") == 400, str(r)[:160])
        call("POST", "/users", {"name": "owner", "password": "correct horse battery"})
        call("POST", "/users", {"name": "guest", "password": "watching films only", "role": "viewer"})
        roles = {u["name"]: u["role"] for u in get("/users")["users"]}
        check("the first account is an admin, later ones are what was asked for", roles == {"owner": "admin", "guest": "viewer"}, str(roles))
        check("outside sign-in can be enabled once accounts exist", call("PUT", "/access", {"outside": "signin"}).get("outside") == "signin")
        st, _, body = call("GET", "/home", headers=outside, raw=True)
        check("outside connections must now sign in", st == 401 and json.loads(body).get("sign_in") is True, f"{st} {body[:120]}")
        st, _, body = call("GET", f"/files/{mfile['id']}/stream", headers=outside, raw=True)
        check("…for media too", st == 401, str(st))
        ping = call("GET", "/ping", headers=outside)
        check("before sign-in the server gives nothing away", ping == {"product": "kinoteka", "api": 1, "sign_in_required": True}, str(ping))
        with urllib.request.urlopen(urllib.request.Request(base + "/", headers=outside), timeout=30) as r:
            check("the web client itself loads, so it can show the sign-in form", r.status == 200 and b"app.js" in r.read())
        st, _, _ = call("POST", "/auth/login", {"name": "guest", "password": "not the password"}, headers=outside, raw=True)
        st2, _, _ = call("POST", "/auth/login", {"name": "nobody", "password": "not the password"}, headers=outside, raw=True)
        check("wrong passwords and unknown names get the same answer", (st, st2) == (401, 401), f"{st} {st2}")
        st, hd, body = call("POST", "/auth/login", {"name": "guest", "password": "watching films only"}, headers=outside, raw=True)
        guest = {**outside, "Cookie": cookie_of(hd) or ""}
        flags = (hd.get("Set-Cookie") or "").lower()
        check("signing in sets a session cookie scripts cannot read", st == 200 and "httponly" in flags and "samesite=lax" in flags, f"{st} {flags[:120]}")
        who = call("GET", "/auth/me", headers=guest)
        check("a signed-in viewer is recognised from outside", who.get("zone") == "outside" and who.get("role") == "viewer" and who["user"]["name"] == "guest", str(who)[:200])
        seen_item = call("GET", f"/items/{matrix['id']}", headers=guest)
        check("a viewer can browse, without server paths", seen_item.get("title") == "The Matrix" and "path" not in seen_item and all("path" not in f for f in seen_item["files"]), str(seen_item)[:160])
        st, _, body = call("GET", f"/files/{mfile['id']}/stream", headers={**guest, "Range": "bytes=0-9"}, raw=True)
        check("a viewer can play", st == 206 and len(body) == 10, str(st))
        blocked = [call(m, p, b, headers=guest).get("http_error") for m, p, b in [
            ("GET", "/settings", None), ("PUT", "/settings", {"server.name": "x"}), ("GET", "/users", None), ("PUT", "/access", {"outside": "off"}),
            ("GET", "/fs/browse?path=/", None), ("PUT", f"/items/{matrix['id']}", {"title": "x"}), ("POST", "/scan", {}), ("GET", "/system/info", None),
            ("POST", "/users", {"name": "x", "password": "a long enough one"}), ("DELETE", f"/libraries/{libs[0]['id']}", None), ("GET", "/plugins", None)]]
        check("a viewer cannot manage anything", blocked == [403] * len(blocked), str(blocked))
        st, _, _ = call("PUT", "/access", {"outside": "off"}, headers={**guest, "Origin": "http://evil.example"}, raw=True)
        check("another site cannot use a signed-in browser", st == 403, str(st))
        tok = call("POST", "/auth/login", {"name": "owner", "password": "correct horse battery", "token": True}, headers=outside)
        owner = {**outside, "Authorization": "Bearer " + tok.get("token", "")}
        check("apps sign in for a token instead of a cookie", len(tok.get("token", "")) == 43 and call("GET", "/settings", headers=owner).get("http_error") is None, str(tok)[:120])
        check("an admin from outside sees paths again", "path" in call("GET", f"/items/{matrix['id']}", headers=owner))

        call("PUT", "/access", {"home": "watch"})
        who = get("/auth/me")
        check("watch mode: home connections watch without sign-in", who["role"] == "viewer" and get("/home").get("http_error") is None, str(who)[:160])
        check("watch mode: managing needs an admin sign-in", call("PUT", "/settings", {"server.name": "x"}).get("http_error") == 403)
        r = call("DELETE", f'/users/{[u for u in call("GET", "/users", headers=owner)["users"] if u["name"] == "owner"][0]["id"]}', headers=owner)
        check("the last admin cannot be removed", r.get("http_error") == 400, str(r)[:160])
        for _ in range(60):
            if os.path.exists(probe_file) and len(open(probe_file).read().split()) >= 4:
                break
            time.sleep(0.1)
        probes = open(probe_file).read().split() if os.path.exists(probe_file) else []
        check("plugins keep full access through their own token", probes[-2:] == ["403", "200"], str(probes))
        call("PUT", "/access", {"home": "signin"}, headers=owner)
        check("sign-in mode: home connections must sign in too", get("/home").get("http_error") == 401)
        r = call("POST", "/auth/password", {"current": "watching films only", "new": "a brand new passphrase"}, headers=guest)
        second = call("POST", "/auth/login", {"name": "guest", "password": "a brand new passphrase"}, headers=outside, raw=True)
        check("a viewer can change their own password", r.get("ok") is True and second[0] == 200, str(r)[:120])
        call("POST", "/auth/logout", {}, headers=guest)
        check("signing out ends the session", call("GET", "/home", headers=guest).get("http_error") == 401)
        listing = subprocess.run([binary, "--data", data, "user", "list"], capture_output=True, text=True)
        check("accounts can be managed from the command line", listing.returncode == 0 and "admin   owner" in listing.stdout and "viewer  guest" in listing.stdout, listing.stdout + listing.stderr)
        reset = subprocess.run([binary, "--data", data, "user", "passwd", "owner"], input="reset from the console\n", capture_output=True, text=True)
        time.sleep(2.5)  # a running server notices within a couple of seconds
        check("…including a password reset, which signs the account out", reset.returncode == 0 and call("GET", "/settings", headers=owner).get("http_error") == 401, reset.stdout + reset.stderr)
        tok = call("POST", "/auth/login", {"name": "owner", "password": "reset from the console", "token": True}, headers=outside)
        owner = {**outside, "Authorization": "Bearer " + tok.get("token", "")}
        results = [call("POST", "/auth/login", {"name": "owner", "password": f"guess number {n}"}, headers=outside).get("http_error") for n in range(7)]
        check("guessing passwords is cut off", results[:5] == [401] * 5 and results[5:] == [429, 429], str(results))
        check("…while existing sessions keep working", call("PUT", "/access", {"home": "open", "outside": "off"}, headers=owner).get("ok") is True)
        check("turning outside access off shuts out even signed-in sessions", call("GET", "/home", headers=owner).get("http_error") == 403 and get("/home").get("http_error") is None)

        print("Right after a start")
        server.terminate()
        server.wait(timeout=10)
        # An ffmpeg whose first answer takes two seconds, as on a cold or busy machine.
        slow = os.path.join(tmp, "slow-ffmpeg")
        with open(slow, "w") as f:
            f.write('#!/bin/sh\ncase "$1" in -version) sleep 2 ;; esac\nexec ffmpeg "$@"\n')
        os.chmod(slow, 0o755)
        server = subprocess.Popen([binary, "--data", data, "--bind", f"127.0.0.1:{port}", "--offline", "--ffmpeg", slow], stdout=log, stderr=subprocess.STDOUT)
        for _ in range(100):
            try:
                if get("/ping").get("product") == "kinoteka":
                    break
            except Exception:
                time.sleep(0.1)
        t = time.time()
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB})
        waited = time.time() - t
        check("a film asked for while ffmpeg is still being looked at waits for the answer, and plays", p.get("method") == "hls" and waited > 0.5, f"{str(p)[:160]} after {waited:.1f}s")
        if p.get("session"):
            call("DELETE", f"/hls/{p['session']}")

        print("Pulling extras and music (second server, local stand-ins)")
        server.terminate()
        server.wait(timeout=10)
        server = None
        stand_in = http.server.ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
        threading.Thread(target=stand_in.serve_forever, daemon=True).start()
        far = f"http://127.0.0.1:{stand_in.server_address[1]}"
        fake = os.path.join(tmp, "yt-dlp")
        with open(fake, "w") as f:
            f.write(FAKE_YTDLP)
        os.chmod(fake, os.stat(fake).st_mode | stat.S_IEXEC)
        data2 = os.path.join(tmp, "data2")
        # A plugin that calls the API after a scan, on a server whose own address is a trusted proxy.
        os.makedirs(os.path.join(data2, "plugins"))
        probe2 = os.path.join(tmp, "probe2.txt")
        with open(os.path.join(data2, "plugins", "probe.py"), "w") as f:
            f.write("# kinoteka: events=library.scan.finished\nimport os, urllib.request\n"
                    "r = urllib.request.Request(os.environ['KINOTEKA_URL'] + '/api/v1/settings', headers={'Authorization': 'Bearer ' + os.environ['KINOTEKA_TOKEN']})\n"
                    f"open({probe2!r}, 'a').write(str(urllib.request.urlopen(r, timeout=10).status) + '\\n')\n")
        env2 = {**os.environ, "KINOTEKA_TMDB_API": far + "/3", "KINOTEKA_TMDB_IMG": far + "/t/p", "KINOTEKA_THEMES_API": far + "/themes"}
        server = subprocess.Popen([binary, "--data", data2, "--bind", f"127.0.0.1:{port}", "--yt-dlp", fake, "--trusted-proxies", "127.0.0.1"],
                                  stdout=log, stderr=subprocess.STDOUT, env=env2)
        # Behind a trusted proxy the client is whoever X-Forwarded-For names.
        home = {"X-Forwarded-For": "192.168.50.20"}
        for _ in range(100):
            try:
                if call("GET", "/ping", headers=home).get("product") == "kinoteka":
                    break
            except Exception:
                pass
            time.sleep(0.1)
        zones = [call("GET", "/auth/me", headers=h).get("zone", "refused") for h in (
            home, {"X-Forwarded-For": "203.0.113.9"}, {"X-Forwarded-For": "192.168.50.20, 203.0.113.9"}, {"X-Forwarded-For": "203.0.113.9, 192.168.50.20"}, {})]
        check("a trusted proxy's X-Forwarded-For decides, and cannot be forged by the client",
              zones == ["home", "refused", "refused", "home", "refused"], str(zones))
        call("PUT", "/settings", {"tmdb.api_key": "sekret-key-123"}, headers=home)
        call("POST", "/libraries", {"name": "Movies", "kind": "movies", "paths": [os.path.join(media, "movies")]}, headers=home)
        for _ in range(600):
            libs = call("GET", "/libraries", headers=home)["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        for _ in range(60):
            if os.path.exists(probe2):
                break
            time.sleep(0.1)
        check("plugins still reach the API when this machine's own address is a trusted proxy",
              os.path.exists(probe2) and open(probe2).read().split()[:1] == ["200"], open(probe2).read() if os.path.exists(probe2) else "no answer")
        mid = [i for i in call("GET", "/items?kind=movie&limit=100", headers=home)["items"] if i["title"] == "The Matrix"][0]["id"]
        heat = [i for i in call("GET", "/items?kind=movie&limit=100", headers=home)["items"] if i["title"] == "Heat"][0]["id"]
        r = call("GET", f"/items/{heat}/pull", headers=home)
        check("a title that was never identified cannot be pulled for", r.get("http_error") == 400, str(r)[:160])
        listing = call("GET", f"/items/{mid}/pull", headers=home)
        keys = [v["key"] for v in listing.get("videos", [])]
        check("available extras are listed, best trailer first, hostile entries dropped",
              keys == ["youtube:trailerAAAA", "youtube:goneAAAAAAA", "youtube:clipAAAAAAA"] and listing["videos"][0]["suggested"] and listing["downloader"] == "2026.01.01", str(listing)[:300])
        check("the theme database is consulted", listing.get("theme") == {"key": "youtube:themeAAAAAA", "have": False}, str(listing.get("theme")))
        r = call("POST", f"/items/{mid}/pull", {"videos": ["youtube:notInTheList"]}, headers=home)
        check("only listed videos can be pulled", r.get("http_error") == 400, str(r)[:160])
        r = call("POST", f"/items/{mid}/pull", {"videos": ["youtube:trailerAAAA", "youtube:goneAAAAAAA"], "theme": True}, headers=home)
        check("downloads are queued", [j["state"] for j in r.get("queued", [])] == ["queued"] * 3, str(r)[:200])
        for _ in range(300):
            jobs = call("GET", f"/pulls?item={mid}", headers=home)["jobs"]
            if all(j["state"] in ("done", "failed") for j in jobs):
                break
            time.sleep(0.2)
        states = {j["key"]: j["state"] for j in jobs}
        check("downloads finish, and a failed one says why",
              states == {"youtube:trailerAAAA": "done", "youtube:goneAAAAAAA": "failed", "youtube:themeAAAAAA": "done"}
              and "unavailable" in [j for j in jobs if j["state"] == "failed"][0]["error"], str(jobs)[:400])
        d = call("GET", f"/items/{mid}", headers=home)
        pulled = [(f["role"], f["extra_type"], f["label"], f["origin"]) for f in d["extras"] + d["music"] if f["pulled"]]
        check("pulled files join the title, analysed and labelled",
              pulled == [("extra", "trailer", "Official Trailer", "youtube:trailerAAAA"), ("music", "theme", "Theme", "youtube:themeAAAAAA")]
              and all(f["duration"] for f in d["extras"] + d["music"] if f["pulled"]), str(pulled))
        new_trailer = [f for f in d["extras"] if f["pulled"]][0]
        check("…and are stored in the data folder, not in the library", new_trailer["path"].startswith(data2) and os.path.isfile(new_trailer["path"]))
        p = call("POST", f"/files/{new_trailer['id']}/playback", {"caps": WEB}, headers=home)
        check("a pulled trailer plays directly", p.get("method") == "direct", str(p)[:160])
        call("POST", "/scan", {}, headers=home)
        time.sleep(2.5)
        d = call("GET", f"/items/{mid}", headers=home)
        check("a rescan keeps pulled files", len([f for f in d["extras"] + d["music"] if f["pulled"]]) == 2 and len(d["music"]) == 4)
        again = call("POST", f"/items/{mid}/pull", {"videos": ["youtube:trailerAAAA"], "theme": True}, headers=home)
        check("what is already on the server is not downloaded twice", again.get("queued") == [], str(again)[:160])
        r = call("DELETE", f"/files/{d['files'][0]['id']}", headers=home)
        check("library files cannot be removed through the API", r.get("http_error") == 400 and os.path.isfile(d["files"][0]["path"]), str(r)[:160])
        r = call("DELETE", f"/files/{new_trailer['id']}", headers=home)
        check("a pulled file can be removed again", r.get("ok") is True and not os.path.exists(new_trailer["path"]), str(r)[:160])
        stand_in.shutdown()
        stand_in.server_close()
        r = call("GET", f"/items/{mid}/fetch/search", headers=home)
        check("a failed lookup never repeats the API key", r.get("http_error") == 503 and "sekret" not in r["body"] and "api_key" not in r["body"], str(r)[:300])

        print("Setup: the data folder, the built-in key, the console wizard (third server)")
        server.terminate()
        server.wait(timeout=10)
        server = None
        StandIn.asked.clear()
        stand_in = http.server.ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
        threading.Thread(target=stand_in.serve_forever, daemon=True).start()
        far = f"http://127.0.0.1:{stand_in.server_address[1]}"
        work = os.path.join(tmp, "work")
        os.makedirs(work)
        # No --data and no folder prepared: the server chooses one and creates it.
        env3 = {k: v for k, v in os.environ.items() if not k.startswith("KINOTEKA_") and k != "STATE_DIRECTORY"}
        env3.update({"XDG_DATA_HOME": os.path.join(tmp, "xdg"), "HOME": os.path.join(tmp, "home"), "KINOTEKA_BIND": f"127.0.0.1:{port}",
                     "KINOTEKA_TMDB_KEY": "came-with-this-copy", "KINOTEKA_TMDB_API": far + "/3", "KINOTEKA_TMDB_IMG": far + "/t/p"})
        server = subprocess.Popen([binary], stdout=log, stderr=subprocess.STDOUT, env=env3, cwd=work)
        for _ in range(100):
            try:
                if get("/ping").get("product") == "kinoteka":
                    break
            except Exception:
                time.sleep(0.1)
        data3 = os.path.join(tmp, "xdg", "kinoteka")
        check("without --data the server makes its own data folder", os.path.isfile(os.path.join(data3, "kinoteka.db")) and not os.path.exists(os.path.join(work, "data")),
              str(os.listdir(tmp)))
        info, settings = get("/system/info"), get("/settings")
        check("a key that came with this copy switches Fetch on", info["fetch_enabled"] is True and settings["tmdb.builtin_key"] is True and settings["tmdb.api_key_set"] is False,
              str({k: v for k, v in settings.items() if k.startswith("tmdb")}))
        check("…and is never sent to a browser", "came-with-this-copy" not in json.dumps([info, settings, get("/setup")]))

        # The console wizard, with its answers piped in. Suggestions depend on the machine, so decline them all.
        state = get("/setup")
        answers = ["n"] * len(state["suggestions"]) + [
            "relative/path",                      # refused: not a full path
            os.path.join(media, "movies"), "",    # a folder, and Enter for the kind guessed from its name
            "",                                   # no more folders
            "",                                   # keep the key that came with this copy
            "roma", "short", "roma", "lighthouse keeper 78",   # a password that is too short is asked for again
            "2", "1",                             # home: watch freely; outside: refuse
        ]
        wizard = subprocess.run([binary, "setup"], input="\n".join(answers) + "\n", capture_output=True, text=True, env=env3, cwd=work, timeout=120)
        check("the console wizard runs to the end", wizard.returncode == 0 and "Done. Open http://127.0.0.1" in wizard.stdout and "not a full path" in wizard.stdout,
              (wizard.stdout + wizard.stderr)[-600:])
        me = get("/auth/me")
        r = call("POST", "/auth/login", {"name": "roma", "password": "lighthouse keeper 78"}, raw=True)
        admin3 = {"Cookie": cookie_of(r[1]) or ""}
        check("the account made in the wizard signs in as admin", r[0] == 200 and call("GET", "/auth/me", headers=admin3).get("can_manage") is True, str(r[0]))
        libs = call("GET", "/libraries", headers=admin3)["libraries"]
        switches = call("GET", "/access", headers=admin3)
        check("…and it left a library and the chosen switches: watch freely at home, outside refused",
              [(l["kind"], l["paths"]) for l in libs] == [("movies", [os.path.realpath(os.path.join(media, "movies"))])]
              and me["setup_needed"] is False and me["home_mode"] == "watch" and me["can_manage"] is False
              and (switches.get("home"), switches.get("outside")) == ("watch", "off"),
              str(me)[:300] + str(libs)[:200] + str(switches)[:200])
        check("setup can be looked at again later, but is no longer asked for", call("GET", "/setup", headers=admin3).get("needed") is False
              and get("/setup").get("http_error") in (401, 403))
        for _ in range(600):
            libs = call("GET", "/libraries", headers=admin3)["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        mid3 = [i for i in call("GET", "/items?kind=movie&limit=100", headers=admin3)["items"] if i["title"] == "Heat"][0]["id"]

        def key_sent():
            StandIn.asked.clear()
            call("GET", f"/items/{mid3}/fetch/search", headers=admin3)
            path, authorization = next(((p, a) for p, a in StandIn.asked if p.startswith("/3/search/movie")), ("", None))
            return urllib.parse.parse_qs(urllib.parse.urlparse(path).query).get("api_key", [None])[0], authorization

        check("the key that came with this copy is used when there is no other", key_sent() == ("came-with-this-copy", None), str(StandIn.asked)[:200])
        call("PUT", "/settings", {"tmdb.api_key": "my-own-key"}, headers=admin3)
        check("a key saved in Settings takes its place", key_sent() == ("my-own-key", None), str(StandIn.asked)[:200])
        token = "eyJhbGciOiJIUzI1NiJ9." + "t" * 60
        call("PUT", "/settings", {"tmdb.api_key": token}, headers=admin3)
        check("a TMDB read access token works as a key too, sent as a header", key_sent() == (None, "Bearer " + token), str(StandIn.asked)[:200])
        call("PUT", "/settings", {"tmdb.api_key": ""}, headers=admin3)
        check("clearing the saved key goes back to the one that came with this copy", key_sent() == ("came-with-this-copy", None), str(StandIn.asked)[:200])
        stand_in.shutdown()
        stand_in.server_close()

        plan = subprocess.run([binary, "install", "--dry-run"], capture_output=True, text=True, env=env3, cwd=work)
        check("install --dry-run shows the service it would set up and changes nothing",
              plan.returncode == 0 and "dry run" in plan.stdout and "StateDirectory=kinoteka" in plan.stdout and "would: " in plan.stdout
              and not os.path.exists(os.path.join(work, "data")), (plan.stdout + plan.stderr)[-400:])

        if os.geteuid() == 0:
            # Started as root (the usual case in a container), the server gives the folder away and stops being root.
            server.terminate()
            server.wait(timeout=10)
            os.chmod(tmp, 0o755)  # the user the server becomes has to be able to reach the folder
            data4 = os.path.join(tmp, "as-root", "data")
            env4 = {**env3, "KINOTEKA_RUN_AS": "12345:12346"}
            server = subprocess.Popen([binary, "--data", data4], stdout=log, stderr=subprocess.STDOUT, env=env4, cwd=work)
            for _ in range(100):
                try:
                    if get("/ping").get("product") == "kinoteka":
                        break
                except Exception:
                    time.sleep(0.1)
            status = open(f"/proc/{server.pid}/status").read()
            ids = {line.split()[0]: line.split()[1:] for line in status.splitlines() if line.startswith(("Uid:", "Gid:", "NoNewPrivs:", "Groups:"))}
            owner = os.stat(os.path.join(data4, "kinoteka.db"))
            check("started as root, the server creates the folder, hands it over and gives up root",
                  ids["Uid:"] == ["12345"] * 4 and ids["Gid:"] == ["12346"] * 4 and ids["NoNewPrivs:"] == ["1"] and "0" not in ids.get("Groups:", [])
                  and (owner.st_uid, owner.st_gid) == (12345, 12346) and os.stat(data4).st_uid == 12345, str(ids))
            listing = subprocess.run([binary, "--data", data4, "user", "list"], capture_output=True, text=True, env=env4, cwd=work)
            check("commands run as root act as the folder's owner", listing.returncode == 0 and not [
                f for f in os.listdir(data4) if os.stat(os.path.join(data4, f)).st_uid != 12345], listing.stderr[-200:])
        else:
            print("  skip  the checks that need root (handing the data folder over, giving up root)")
            locked = os.path.join(tmp, "locked")
            os.makedirs(locked)
            os.chmod(locked, 0o555)
            refused = subprocess.run([binary, "--data", locked, "--bind", "127.0.0.1:1"], capture_output=True, text=True, env=env3, cwd=work, timeout=30)
            os.chmod(locked, 0o755)
            check("a data folder that cannot be written to is reported in plain words", refused.returncode != 0 and "cannot be written to" in refused.stderr, refused.stderr[-300:])

        print("Update bundles")
        keydir = os.path.join(tmp, "keys")
        os.makedirs(keydir)
        out = subprocess.run([binary, "keygen", "--out", os.path.join(keydir, "release.key")], capture_output=True, text=True, check=True).stdout
        public = out.strip().splitlines()[-1]
        bundle = os.path.join(tmp, "bundle.tar.gz")
        subprocess.run([binary, "pack", "--binary", binary, "--version", "99.0.0", "--key", os.path.join(keydir, "release.key"), "--out", bundle], check=True, stdout=subprocess.DEVNULL)
        env = {k: v for k, v in os.environ.items() if k != "KINOTEKA_UPDATE_PUBKEY"}
        good = subprocess.run([binary, "verify", bundle], env={**env, "KINOTEKA_UPDATE_PUBKEY": public}, capture_output=True, text=True)
        check("a bundle verifies with its key", good.returncode == 0 and "Signature OK" in good.stdout, good.stderr)
        other = subprocess.run([binary, "keygen", "--out", os.path.join(keydir, "other.key")], capture_output=True, text=True, check=True).stdout.strip().splitlines()[-1]
        bad = subprocess.run([binary, "verify", bundle], env={**env, "KINOTEKA_UPDATE_PUBKEY": other}, capture_output=True, text=True)
        check("a bundle is refused under another key", bad.returncode != 0 and "signature" in bad.stderr, bad.stderr)
    finally:
        if server:
            server.terminate()
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
        if failures:
            # Named again at the end, and left with the files, so that a failure is not lost in a long log.
            print("Failed: " + "; ".join(failures))
            with open(os.path.join(tmp, "failed.txt"), "w") as f:
                f.write("\n".join(failures) + "\n")
        if args.keep or failures:
            print(f"Files kept in {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)

    print(f"\n{checks - len(failures)} of {checks} checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
