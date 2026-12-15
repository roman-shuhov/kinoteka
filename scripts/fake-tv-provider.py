#!/usr/bin/env python3
"""A stand-in for a television provider, for testing Kinoteka's live television without a subscription.

It answers the way a provider does, as far as Kinoteka uses one: a playlist behind a
link that carries the subscription's key, a guide for it (XMLTV, gzipped, written
from the clock at the moment it is asked for), a few logos, and channels that go on
for as long as they are read. Every channel is made by ffmpeg as it is watched: a
test picture and a tone.

    scripts/fake-tv-provider.py --port 18500

It prints the playlist's link, which is what goes into Kinoteka's settings. The
channels are chosen for what a server has to cope with:

    First HD     H.264 and AAC in MPEG-TS, named without an id, as most playlists do
    Far Away     the same as live HLS, the way most providers send theirs
    Old Films    MPEG-2 and MP2, which no browser plays: it has to be converted
    Short Films  its programmes last ten seconds each (--short), to record one whole
    Flaky        the provider hangs up every few seconds (--flaky-after)
    Gone Dark    in the playlist, and not there when asked for
    Кино ТВ      a name and a guide in Cyrillic
    Radio Wave   sound and no picture
    A Film       a film on demand, which is not a channel

--more adds that many plain channels, for a list long enough to scroll. /stats says,
as JSON, how often each channel was connected to and how many connections are open
now: what a test needs to see that a channel is fetched once however many watch it.
Adding ?without=108 to the playlist's link leaves that channel out.

Needs ffmpeg on PATH. Uses only the Python standard library.
"""

import argparse, gzip, html, http.server, json, os, select, shutil, socketserver, struct, subprocess, tempfile, threading, time, urllib.parse, zlib

# By a channel's number: First HD and Short Films (101, 107) get the one that moves, so that a few seconds of them are
# more than a few bytes.
PICTURES = ["smptebars", "rgbtestsrc", "pal75bars", "testsrc2", "yuvtestsrc", "testsrc2", "testsrc", "smptehdbars"]

# number, name, group, kind, how the playlist names it
CHANNELS = [
    (101, "First HD", "News", "ts", "plain"),
    (105, "Far Away", "News", "hls", "plain"),
    (102, "Old Films", "Films", "mpeg2", "id"),
    (107, "Short Films", "Films", "ts", "attributes"),
    (106, "Flaky", "Films", "flaky", "attributes"),
    (104, "Gone Dark", "Films", "gone", "attributes"),
    (108, "Кино ТВ", "Кино", "ts", "logo"),
    (103, "Radio Wave", "Radio", "radio", "radio"),
]

NEWS = ["Morning News", "World Report", "The Weather", "Business Hour", "Sport Today", "Evening News", "Night Desk", "Press Review"]
FILMS = ["The Long Harbour", "A Winter in Lisbon", "Seven Bridges", "The Quiet Orchard", "Night Train North", "Paper Lanterns"]
FAR = ["Roads of the World", "The Deep", "Mountain Diaries", "Island Kitchens", "Rivers", "The Night Sky"]
KINO = ["Утренний сеанс", "Старое кино", "Премьера недели", "Ночной сеанс", "Короткий метр", "Кино для всех"]


def png(width, height, colour, band):
    """A logo: a field of one colour with a band of another across it."""
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows += bytes(band if abs((x - width // 2) - (y - height // 2)) < height // 5 else colour)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")


def stamp(at):
    return time.strftime("%Y%m%d%H%M%S +0000", time.gmtime(at))


class Provider:
    key = "s3cr3t-k3y"
    base = ""
    more = 0
    short = 10
    flaky_after = 5.0
    lock = threading.Lock()
    # number → how often it was connected to, how many connections are open, the most there were at once
    opened, open_now, most = {}, {}, {}
    asked = {}

    @classmethod
    def channels(cls):
        extra = [(200 + n, f"Channel {n + 1}", "More", "ts", "attributes") for n in range(cls.more)]
        return CHANNELS + extra

    @classmethod
    def playlist(cls, without):
        lines = [f'#EXTM3U url-tvg="{cls.base}/guide.xml.gz"']
        for number, name, group, kind, how in cls.channels():
            if number in without:
                continue
            path = "index.m3u8" if kind == "hls" else "mpegts"
            if how == "plain":
                # The way a provider writes whose playlist has names and nothing else to match a guide by.
                lines += [f'#EXTINF:0 tvg-rec="3",{name}', f"#EXTGRP:{group}"]
            else:
                more = {"id": f' tvg-id="old.films" tvg-logo="{cls.base}/logo/{number}.png"', "logo": f' tvg-logo="{cls.base}/logo/{number}.png"',
                        "radio": ' radio="true"'}.get(how, "")
                lines.append(f'#EXTINF:-1{more} group-title="{group}",{name}')
            lines.append(f"{cls.base}/iptv/{cls.key}/{number}/{path}")
        lines += ['#EXTINF:-1 group-title="Films",A Film (1999)', f"{cls.base}/movie/{cls.key}/1.mp4"]
        return "\r\n".join(lines) + "\r\n"

    @classmethod
    def guide(cls):
        now = int(time.time())
        out = ['<?xml version="1.0" encoding="UTF-8"?>', '<tv generator-info-name="fake-tv-provider">']

        def channel(ident, names, icon=None):
            out.append(f'<channel id="{ident}">' + "".join(f"<display-name>{html.escape(n)}</display-name>" for n in names)
                       + (f'<icon src="{cls.base}/logo/{icon}.png"/>' if icon else "") + "</channel>")

        def programmes(ident, titles, minutes, category, text):
            length = minutes * 60
            start = (now - 6 * 3600) // length * length
            while start < now + 2 * 86400:
                title = titles[(start // length) % len(titles)]
                out.append(f'<programme start="{stamp(start)}" stop="{stamp(start + length)}" channel="{ident}"><title>{html.escape(title)}</title>'
                           f"<desc>{html.escape(text.format(title=title))}</desc><category>{category}</category></programme>")
                start += length

        channel("first", ["First", "Первый"])
        channel("old.films", ["Classic Cinema"])
        channel("far", ["Far Away"], icon=105)
        channel("short", ["Short Films"])
        channel("kino", ["Кино ТВ"])
        # One the playlist does not have: nothing of it is kept.
        channel("elsewhere", ["Somewhere Else"])
        programmes("first", NEWS, 30, "News", "{title}: what happened, and what it means.")
        programmes("old.films", FILMS, 90, "Film", "{title}. A film from the archive.")
        programmes("far", FAR, 60, "Documentary", "{title}, from far away.")
        programmes("kino", KINO, 60, "Кино", "«{title}». Фильм из архива.")
        programmes("elsewhere", ["Nothing"], 60, "Other", "{title}")
        # Programmes short enough to be recorded whole while a test waits.
        start = (now - 60) // cls.short * cls.short
        while start < now + 1800:
            title = "Short film " + time.strftime("%H:%M:%S", time.gmtime(start))
            out.append(f'<programme start="{stamp(start)}" stop="{stamp(start + cls.short)}" channel="short"><title>{title}</title>'
                       f"<desc>{cls.short} seconds, and over.</desc></programme>")
            start += cls.short
        out.append("</tv>")
        return gzip.compress("\n".join(out).encode())


def source(number, kind):
    """What ffmpeg makes a channel from: a test picture and a tone of the channel's own."""
    tone = ["-f", "lavfi", "-i", f"sine=frequency={220 + 55 * (number % 8)}"]
    if kind == "radio":
        return tone + ["-c:a", "aac", "-b:a", "96k"]
    picture = ["-f", "lavfi", "-i", f"{PICTURES[number % len(PICTURES)]}=size=320x180:rate=25"]
    if kind == "mpeg2":
        return picture + tone + ["-c:v", "mpeg2video", "-g", "12", "-b:v", "900k", "-c:a", "mp2", "-b:a", "128k"]
    return picture + tone + ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "64k"]


FFMPEG = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-re"]


class Hls:
    """The channel that is HLS itself: made by one ffmpeg for as long as anyone reads it."""
    lock = threading.Lock()
    maker, folder, asked_at = None, None, 0.0

    @classmethod
    def file(cls, number, name):
        with cls.lock:
            cls.asked_at = time.time()
            if cls.maker is None or cls.maker.poll() is not None:
                cls.folder = tempfile.mkdtemp(prefix="fake-tv-provider-")
                cls.maker = subprocess.Popen(FFMPEG + source(number, "hls") + [
                    "-f", "hls", "-hls_time", "1", "-hls_list_size", "6", "-hls_flags", "delete_segments+independent_segments",
                    os.path.join(cls.folder, "index.m3u8")])
                with Provider.lock:
                    Provider.opened[number] = Provider.opened.get(number, 0) + 1
            path = os.path.join(cls.folder, os.path.basename(name))
        # The first pieces take a moment to be made.
        for _ in range(80):
            if os.path.exists(path):
                break
            time.sleep(0.1)
        try:
            with open(path, "rb") as f:
                return f.read()
        except OSError:
            return None

    @classmethod
    def watch(cls):
        while True:
            time.sleep(1)
            with cls.lock:
                if cls.maker is not None and time.time() - cls.asked_at > 8:
                    cls.maker.kill()
                    cls.maker.wait()
                    shutil.rmtree(cls.folder, ignore_errors=True)
                    cls.maker = None

    @classmethod
    def reading(cls):
        return cls.maker is not None and time.time() - cls.asked_at < 4


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def answer(self, code, kind, data):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        parts = [p for p in url.path.split("/") if p]
        query = urllib.parse.parse_qs(url.query)
        with Provider.lock:
            what = "/".join(p for p in parts if p != Provider.key)
            Provider.asked[what] = Provider.asked.get(what, 0) + 1
        if parts == ["stats"]:
            with Provider.lock:
                numbers = sorted(set(Provider.opened) | set(Provider.open_now))
                channels = {str(n): {"opened": Provider.opened.get(n, 0), "open": Provider.open_now.get(n, 0), "most": Provider.most.get(n, 0)} for n in numbers}
                for n, _, _, kind, _ in CHANNELS:
                    if kind == "hls" and str(n) in channels:
                        channels[str(n)]["open"] = 1 if Hls.reading() else 0
                return self.answer(200, "application/json", json.dumps({"channels": channels, "asked": Provider.asked}).encode())
        if parts == ["page"]:
            return self.answer(200, "text/html", b"<!doctype html><html><head><title>Sign in</title></head><body><p>Sign in to see your playlist.</p></body></html>")
        if parts == ["guide.xml.gz"]:
            return self.answer(200, "application/gzip", Provider.guide())
        if len(parts) == 2 and parts[0] == "logo" and parts[1].endswith(".png") and parts[1][:-4].isdigit():
            n = int(parts[1][:-4])
            colour = ((n * 53) % 200 + 30, (n * 97) % 200 + 30, (n * 31) % 200 + 30)
            return self.answer(200, "image/png", png(480, 270, colour, (245, 245, 245)))
        if len(parts) == 2 and parts[1] == "playlist.m3u8":
            if parts[0] != Provider.key:
                return self.answer(403, "text/plain", b"This link has no subscription behind it.\n")
            without = {int(n) for n in query.get("without", []) if n.isdigit()}
            return self.answer(200, "audio/x-mpegurl", Provider.playlist(without).encode())
        if len(parts) == 4 and parts[0] == "iptv" and parts[2].isdigit():
            if parts[1] != Provider.key:
                return self.answer(403, "text/plain", b"This link has no subscription behind it.\n")
            number = int(parts[2])
            kind = {n: kind for n, _, _, kind, _ in Provider.channels()}.get(number)
            if kind == "hls":
                data = Hls.file(number, parts[3])
                if data is None:
                    return self.answer(404, "text/plain", b"Not here.\n")
                return self.answer(200, "application/vnd.apple.mpegurl" if parts[3].endswith(".m3u8") else "video/mp2t", data)
            if kind in ("ts", "mpeg2", "radio", "flaky") and parts[3] == "mpegts":
                return self.stream(number, kind)
        self.answer(404, "text/plain", b"Not here.\n")

    def stream(self, number, kind):
        self.send_response(200)
        self.send_header("Content-Type", "video/mp2t")
        self.end_headers()
        with Provider.lock:
            Provider.opened[number] = Provider.opened.get(number, 0) + 1
            Provider.open_now[number] = Provider.open_now.get(number, 0) + 1
            Provider.most[number] = max(Provider.most.get(number, 0), Provider.open_now[number])
        maker = subprocess.Popen(FFMPEG + source(number, kind) + ["-f", "mpegts", "pipe:1"], stdout=subprocess.PIPE)
        until = time.time() + Provider.flaky_after if kind == "flaky" else None
        try:
            while until is None or time.time() < until:
                # Whoever reads says nothing more: when there is something to read from them, they have hung up, and
                # that is known here at once, not at the next thing sent to them.
                ready, _, _ = select.select([maker.stdout, self.connection], [], [], 1.0)
                if self.connection in ready:
                    break
                if maker.stdout in ready:
                    chunk = os.read(maker.stdout.fileno(), 65536)
                    if not chunk:
                        break
                    self.wfile.write(chunk)
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            maker.kill()
            maker.wait()
            with Provider.lock:
                Provider.open_now[number] -= 1

    def log_message(self, *a):
        pass


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=18500)
    ap.add_argument("--bind", default="127.0.0.1")
    ap.add_argument("--address", help="the address the playlist names its channels at, when it is not the one bound to")
    ap.add_argument("--key", default=Provider.key, help="the subscription's key, as the playlist's link and the channels carry it")
    ap.add_argument("--more", type=int, default=0, help="this many plain channels on top")
    ap.add_argument("--short", type=int, default=10, help="how many seconds a programme of Short Films lasts")
    ap.add_argument("--flaky-after", type=float, default=5.0, help="after how many seconds the provider hangs up on Flaky")
    args = ap.parse_args()
    Provider.key, Provider.more, Provider.short, Provider.flaky_after = args.key, args.more, max(2, args.short), args.flaky_after
    Provider.base = f"http://{args.address or args.bind}:{args.port}"
    threading.Thread(target=Hls.watch, daemon=True).start()
    server = Server((args.bind, args.port), Handler)
    print(f"The playlist: {Provider.base}/{Provider.key}/playlist.m3u8", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        with Hls.lock:
            if Hls.maker is not None:
                Hls.maker.kill()
                shutil.rmtree(Hls.folder, ignore_errors=True)


if __name__ == "__main__":
    main()
