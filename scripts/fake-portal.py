#!/usr/bin/env python3
"""A stand-in for a provider's library of films and series (a "VPortal"), for testing Kinoteka without a subscription.

It answers the way such a portal does, as far as Kinoteka uses one: one address that is
only ever POSTed to, with the key in the body (and in X-Api-Key), JSON back. Its first
page lists sections and filters; a section lists films a page at a time with a "next"
item; a film's card gives the address it streams from, sometimes in several versions;
a series lists seasons, a season its episodes. It searches by name.

    scripts/fake-portal.py --port 18600

It prints the line that goes into Kinoteka's settings. Its films are made by ffmpeg at
start (a test picture and a tone, forty seconds), as the kinds a server has to cope with:

    MP4 with H.264 and AAC           played as it is: the file is relayed, ranges and all
    HLS with H.264 and AAC           the provider's own HLS, relayed (two variants)
    Matroska with MPEG-2 and MP2     which no browser plays: converted
    HLS with H.264 and AC-3          converted for its sound, from its better variant

Film 3 is reached through a redirect. Every address it gives carries a "token" in its
query, which Kinoteka must never pass on to a client; /stats says, as JSON, what was
asked of it (which ways of asking, which commands, which files and ranges).

--wants says which way of asking it understands (json, key, or form), to test that
Kinoteka finds it; --dirty writes its JSON as some portals do (a byte-order mark,
stray commas, words around it); --key sets the key it expects.

Its films come at once, unless it is asked to take its time: GET /slow?bytes=600000
serves every film at that many bytes a second from then on (the first quarter of a
megabyte of an answer still at once, so that a film's head is read as quickly as ever),
and /slow?bytes=0 at once again. That is for what shows only while a film is on its
way: how far a save has got, how fast it goes, how long is left.

Needs ffmpeg on PATH. Uses only the Python standard library.
"""

import argparse, http.server, json, os, re, socketserver, struct, subprocess, sys, tempfile, threading, time, urllib.parse, zlib

NAMED = ["Брат", "Москва слезам не верит", "Ирония судьбы", "Кавказская пленница", "Джентльмены удачи", "Служебный роман"]
FILMS = 130
KINDS = ["mp4", "hls", "mkv", "ac3"]
TOKEN = "SECRET-TOKEN"
FFMPEG = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y"]


def png(width, height, colour):
    """A poster: a field of one colour with a lighter band across it."""
    rows = bytearray()
    band = tuple(min(255, c + 90) for c in colour)
    for y in range(height):
        rows.append(0)
        rows.extend(bytes(band if height // 3 < y < height // 2 else colour) * width)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    head = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")


def make_media(root):
    """The films, made once: forty seconds each, small, so that a test does not wait."""
    src = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=40", "-f", "lavfi", "-i", "sine=frequency=440:duration=40"]
    small = ["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=40", "-f", "lavfi", "-i", "sine=frequency=660:duration=40"]
    h264 = ["-c:v", "libx264", "-preset", "ultrafast", "-g", "50", "-keyint_min", "50", "-sc_threshold", "0", "-pix_fmt", "yuv420p"]
    jobs = [
        src + h264 + ["-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", os.path.join(root, "film.mp4")],
        small + h264 + ["-c:a", "aac", "-b:a", "64k", "-movflags", "+faststart", os.path.join(root, "film-sd.mp4")],
        src + ["-c:v", "mpeg2video", "-q:v", "5", "-c:a", "mp2", os.path.join(root, "old.mkv")],
    ]
    for name, audio in (("hls", ["-c:a", "aac", "-b:a", "96k"]), ("ac3", ["-c:a", "ac3", "-b:a", "128k"])):
        for size, label in (("320x180", "180"), ("640x360", "360")):
            folder = os.path.join(root, name, label)
            os.makedirs(folder, exist_ok=True)
            pic = ["-f", "lavfi", "-i", f"testsrc2=size={size}:rate=25:duration=40", "-f", "lavfi", "-i", "sine=frequency=550:duration=40"]
            jobs.append(pic + h264 + audio + ["-f", "hls", "-hls_time", "4", "-hls_playlist_type", "vod",
                                              "-hls_segment_filename", os.path.join(folder, "seg-%d.ts"), os.path.join(folder, "index.m3u8")])
        with open(os.path.join(root, name, "master.m3u8"), "w") as f:
            codecs = "avc1.64001e,mp4a.40.2" if name == "hls" else "avc1.64001e,ac-3"
            f.write("#EXTM3U\n#EXT-X-VERSION:3\n"
                    f"#EXT-X-STREAM-INF:BANDWIDTH=500000,RESOLUTION=320x180,CODECS=\"{codecs}\"\n180/index.m3u8\n"
                    f"#EXT-X-STREAM-INF:BANDWIDTH=1200000,RESOLUTION=640x360,CODECS=\"{codecs}\"\n360/index.m3u8\n")
    procs = [subprocess.Popen(FFMPEG + job) for job in jobs]
    for p, job in zip(procs, jobs):
        if p.wait() != 0:
            sys.exit(f"ffmpeg could not make {job[-1]}")


class Pace:
    """How fast the films are served: at once, unless /slow asked for so many bytes a second."""
    bytes_a_second = 0
    # The beginning of every answer comes at once, whatever the pace.
    HEAD = 262144


class Library:
    """What the portal holds, and how it answers."""

    def __init__(self, base):
        self.base = base

    def media(self, n):
        kind = KINDS[n % len(KINDS)]
        if n == 3:
            return f"{self.base}/go/film.mp4?token={TOKEN}-{n}"
        return {
            "mp4": f"{self.base}/media/film.mp4?token={TOKEN}-{n}",
            "hls": f"{self.base}/media/hls/master.m3u8?token={TOKEN}-{n}",
            "mkv": f"{self.base}/media/old.mkv?token={TOKEN}-{n}",
            "ac3": f"{self.base}/media/ac3/master.m3u8?token={TOKEN}-{n}",
        }[kind]

    def film(self, n, listed=True):
        title = NAMED[n - 1] if n <= len(NAMED) else f"Фильм {n}"
        item = {
            "type": "stream", "title": title, "year": str(2023 + n % 2), "duration": 95 + n % 30, "agelimit": f"{(n % 3) * 6}+",
            "description": f"<p>Фильм номер {n}.<br>Снят для проверки.</p>", "request": {"fid": 1000 + n},
        }
        if n % 7 != 0:
            item["img"] = f"{self.base}/img/{n}.png?token={TOKEN}"
        if n % 5 == 0:
            item["imglr"] = f"{self.base}/img/{n}w.png"
        if n == 2:
            item["img"] = "javascript:alert(1)"
        return item

    def card(self, fid, season=None, episode=None):
        if 1000 < fid < 1000 + FILMS + 1 or fid in (1201, 1202):
            n = fid - 1000
            if fid in (1201, 1202):
                card = {"type": "stream", "title": f"Взрослый фильм {fid - 1200}", "url": self.media(0), "adult": 1}
                return card
            card = dict(self.film(n), type="stream", url=self.media(n))
            card.pop("request", None)
            if n % 6 == 1:
                card["variants"] = {"SD": f"{self.base}/media/film-sd.mp4?token={TOKEN}-{n}", "HD": self.media(n)}
                del card["url"]
            return card
        if fid == 2001:
            if season is not None and episode is not None:
                return {"type": "stream", "title": f"Серия {episode}", "url": self.media(0 if episode % 2 else 1)}
            return {"type": "multistream", "title": "Тестовый сериал", "year": "2024", "description": "Два сезона.",
                    "img": f"{self.base}/img/201.png",
                    "items": [{"type": "category", "title": f"Сезон {s}", "request": {"fid": 2001, "season": s}} for s in (1, 2)]}
        if fid == 2002:
            return {"type": "multistream", "title": "Мини-сериал", "year": "2023",
                    "items": [{"type": "stream", "title": f"Эпизод {e}", "url": self.media(4), "duration": 1} for e in (1, 2, 3)]}
        return None

    def root(self):
        return {
            "type": "category", "title": "Видеотека",
            "items": [
                {"type": "category", "title": "Фильмы", "request": {"fid": 1}, "img": f"{self.base}/img/1001.png"},
                {"type": "category", "title": "Сериалы", "request": {"fid": 2}},
                {"type": "category", "title": "Мультфильмы", "request": {"fid": 3}},
                {"type": "category", "title": "Для взрослых", "request": {"fid": 4}},
                {"type": "category", "title": "Новинки на полке", "request": {"vc": 1}},
            ],
            "controls": {
                "filters": [
                    {"title": "Жанры", "items": [{"title": "Комедия", "request": {"genre": 1, "filter": "on"}},
                                                 {"title": "Драма", "request": {"genre": 2, "filter": "on"}}]},
                    {"title": "Годы", "items": [{"title": "2023", "request": {"years": 2023, "filter": "on"}},
                                                {"title": "2024", "request": {"years": 2024, "filter": "on"}}]},
                ],
                "search": True,
            },
        }

    @staticmethod
    def page(items, offset, limit, title, quiet_next=False):
        shown = items[offset:offset + limit]
        if offset + limit < len(items):
            shown.append({"type": "next"} if quiet_next else {"type": "next", "request": {"offset": offset + limit}})
        return {"type": "category", "title": title, "items": shown, "count": len(items)}

    def answer(self, asked):
        cmd = asked.get("cmd")
        limit = max(1, min(int(asked.get("limit") or 100), 500))
        offset = max(0, int(asked.get("offset") or 0))
        fid = int(asked["fid"]) if str(asked.get("fid", "")).lstrip("-").isdigit() else None
        if cmd == "search":
            words = str(asked.get("query", "")).lower()
            found = [self.film(n) for n in range(1, FILMS + 1) if words and words in self.film(n)["title"].lower()]
            if words and words in "тестовый сериал":
                found.append({"type": "multistream", "title": "Тестовый сериал", "request": {"fid": 2001}})
            return self.page(found, offset, limit, f"Поиск: {asked.get('query')}")
        if asked.get("filter") == "on":
            if "genre" in asked:
                films = [self.film(n) for n in range(1, FILMS + 1) if n % 2 + 1 == int(asked["genre"])]
            elif "years" in asked:
                films = [self.film(n) for n in range(1, FILMS + 1) if 2023 + n % 2 == int(asked["years"])]
            else:
                films = []
            return self.page(films, offset, limit, "Подборка")
        if fid is None:
            return self.root()
        if cmd == "flick":
            card = self.card(fid, asked.get("season"), asked.get("episode"))
            return card or {"type": "error", "description": f"Фильм {fid} не найден"}
        # A list (cmd "flicks", or none).
        if fid == 1:
            return self.page([self.film(n) for n in range(1, FILMS + 1)], offset, limit, "Фильмы")
        if fid == 2:
            return self.page([{"type": "multistream", "title": "Тестовый сериал", "request": {"fid": 2001}, "img": f"{self.base}/img/201.png"},
                              {"type": "multistream", "title": "Мини-сериал", "request": {"fid": 2002}}], offset, limit, "Сериалы")
        if fid == 3:
            items = [{"type": "category", "title": "Короткие", "request": {"fid": 31}}] + [self.film(n) for n in range(10, 17)]
            return self.page(items, offset, min(limit, 5), "Мультфильмы", quiet_next=True)
        if fid == 31:
            return self.page([self.film(n) for n in (20, 21)], offset, limit, "Короткие")
        if fid == 4:
            return self.page([{"type": "stream", "title": f"Взрослый фильм {k}", "adult": 1, "request": {"fid": 1200 + k}} for k in (1, 2)],
                             offset, limit, "Для взрослых")
        if fid == 2001 and "season" in asked:
            s = int(asked["season"])
            return self.page([{"type": "stream", "title": f"Серия {e}", "request": {"fid": 2001, "season": s, "episode": e}} for e in (1, 2, 3)],
                             offset, limit, f"Сезон {s}")
        if fid in (2001, 2002):
            return self.card(fid)
        return {"type": "error", "description": "Нет такого раздела"}


class Stats:
    lock = threading.Lock()
    data = {"posts": 0, "ways": {}, "commands": {}, "wrong_key": 0, "gets_to_api": 0, "files": {}, "ranges": 0, "pictures": 0,
            "user_agents": []}

    @classmethod
    def add(cls, key, sub=None, n=1):
        with cls.lock:
            if sub is None:
                cls.data[key] += n
            else:
                cls.data[key][sub] = cls.data[key].get(sub, 0) + n


def dirty(text):
    """JSON as some portals write it."""
    text = text.replace("}", ",}").replace("]", ",]").replace("[,]", "[]").replace("{,}", "{}")
    return "﻿" + "\n" + text + "\n<!-- cache: hit -->"


def handler(library, args, media_root):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def send(self, code, kind, data, extra=()):
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(data)))
            for k, v in extra:
                self.send_header(k, v)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)

        def json(self, value, code=200):
            text = json.dumps(value, ensure_ascii=False)
            if args.dirty and isinstance(value, dict) and value.get("type") != "error":
                text = dirty(text)
            self.send(code, "application/json; charset=utf-8", text.encode())

        def do_POST(self):
            path = urllib.parse.urlsplit(self.path).path
            if path.rstrip("/") != "/api/v1":
                return self.send(404, "text/plain", b"not found")
            length = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(length).decode("utf-8", "replace")
            kind = (self.headers.get("Content-Type") or "").split(";")[0].strip()
            ua = self.headers.get("User-Agent", "")
            with Stats.lock:
                if ua not in Stats.data["user_agents"]:
                    Stats.data["user_agents"].append(ua)
            if kind == "application/x-www-form-urlencoded":
                asked = {k: v[-1] for k, v in urllib.parse.parse_qs(raw, keep_blank_values=True).items()}
                for k, v in list(asked.items()):
                    if re.fullmatch(r"-?\d+", v):
                        asked[k] = int(v)
                way = "form"
            else:
                try:
                    asked = json.loads(raw)
                except ValueError:
                    return self.json({"type": "error", "description": "Bad JSON"}, 400)
                way = "key" if "mac" not in asked and "app" not in asked else "json"
            Stats.add("posts")
            Stats.add("ways", way)
            if way != args.wants:
                # It does not understand this way of asking: as a portal that reads another, it sees no key at all.
                return self.json({"type": "error", "description": "Key required"}, 400)
            if asked.get("key") != args.key:
                Stats.add("wrong_key")
                return self.json({"type": "error", "description": "Invalid key"}, 403)
            Stats.add("commands", str(asked.get("cmd") or ("filter" if asked.get("filter") else "list" if "fid" in asked else "root")))
            self.json(library.answer({k: v for k, v in asked.items() if k not in ("key", "mac", "app")}))

        def do_HEAD(self):
            self.do_GET()

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            path = url.path
            if path.rstrip("/") == "/api/v1":
                Stats.add("gets_to_api")
                return self.send(405, "text/plain", b"Method Not Allowed", [("Allow", "POST")])
            if path == "/stats":
                with Stats.lock:
                    return self.send(200, "application/json", json.dumps(Stats.data).encode())
            if path == "/slow":
                asked = urllib.parse.parse_qs(url.query).get("bytes", ["0"])[0]
                Pace.bytes_a_second = int(asked) if asked.isdigit() else 0
                return self.send(200, "application/json", json.dumps({"bytes": Pace.bytes_a_second}).encode())
            if path.startswith("/img/"):
                Stats.add("pictures")
                m = re.fullmatch(r"/img/(\d+)(w?)\.png", path)
                if not m or int(m.group(1)) % 11 == 0:
                    return self.send(404, "text/plain", b"no picture")
                n = int(m.group(1))
                colour = ((n * 53) % 200 + 30, (n * 97) % 200 + 30, (n * 31) % 200 + 30)
                size = (320, 180) if m.group(2) else (200, 300)
                return self.send(200, "image/png", png(*size, colour), [("Cache-Control", "max-age=3600")])
            if path.startswith("/go/"):
                return self.send(302, "text/plain", b"", [("Location", f"/media/{path[4:]}?{url.query}")])
            if path.startswith("/media/"):
                if f"token={TOKEN}" not in url.query and not path.endswith(".ts") and "/180/" not in path and "/360/" not in path:
                    return self.send(403, "text/plain", b"no token")
                rel = os.path.normpath(path[len("/media/"):])
                if rel.startswith(".."):
                    return self.send(404, "text/plain", b"not found")
                full = os.path.join(media_root, rel)
                if not os.path.isfile(full):
                    return self.send(404, "text/plain", b"not found")
                Stats.add("files", rel)
                return self.file(full)
            self.send(404, "text/plain", b"not found")

        def file(self, full):
            size = os.path.getsize(full)
            kind = {".mp4": "video/mp4", ".mkv": "video/x-matroska", ".m3u8": "application/vnd.apple.mpegurl", ".ts": "video/mp2t"}.get(
                os.path.splitext(full)[1], "application/octet-stream")
            start, end, code = 0, size - 1, 200
            wanted = self.headers.get("Range")
            m = re.fullmatch(r"bytes=(\d*)-(\d*)", wanted or "")
            if m and (m.group(1) or m.group(2)):
                Stats.add("ranges")
                if m.group(1):
                    start = int(m.group(1))
                    end = min(int(m.group(2)), size - 1) if m.group(2) else size - 1
                else:
                    start = max(0, size - int(m.group(2)))
                if start >= size:
                    return self.send(416, "text/plain", b"", [("Content-Range", f"bytes */{size}")])
                code = 206
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(end - start + 1))
            if code == 206:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            if self.command == "HEAD":
                return
            with open(full, "rb") as f:
                f.seek(start)
                left = end - start + 1
                sent = 0
                try:
                    while left > 0:
                        # Taking its time: a twentieth of a second's worth at a go, then that long a rest.
                        pace = Pace.bytes_a_second if sent >= Pace.HEAD else 0
                        chunk = f.read(min(max(1024, pace // 20) if pace else 65536, left))
                        if not chunk:
                            break
                        self.wfile.write(chunk)
                        left -= len(chunk)
                        sent += len(chunk)
                        if pace:
                            self.wfile.flush()
                            time.sleep(len(chunk) / pace)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        def log_message(self, *a):
            if args.verbose:
                super().log_message(*a)

    return Handler


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=18600)
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--key", default="test-key-5f2c")
    ap.add_argument("--wants", choices=["json", "key", "form"], default="json", help="the way of asking it understands")
    ap.add_argument("--dirty", action="store_true", help="write JSON untidily, as some portals do")
    ap.add_argument("--media", help="where the films are made (a fresh folder of its own, by default)")
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()
    media_root = args.media or tempfile.mkdtemp(prefix="fake-portal-")
    if not os.path.exists(os.path.join(media_root, "ac3", "master.m3u8")):
        make_media(media_root)
    base = f"http://{args.host}:{args.port}"
    server = Server((args.host, args.port), handler(Library(base), args, media_root))
    print(f"portal::[key:{args.key}]{base}/api/v1/", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
