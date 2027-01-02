#!/usr/bin/env python3
"""A stand-in for a Chromecast, for testing Kinoteka's casting without a television.

It speaks the Cast V2 protocol over TLS the way a Chromecast does, as far as
Kinoteka uses it: it opens the Default Media Receiver when asked, fetches what
it is handed (the playlist, a segment at the start position, the subtitles,
the poster) and reports that it plays, with a clock that runs. A live stream
(streamType LIVE: one playlist that grows, with no list of pictures before it)
is joined at its newest piece and never ends. It writes what it hears and
fetches to a log, one JSON object a line.

    scripts/fake-chromecast.py --port 18009 --name "Living room" --log /tmp/tv.jsonl [--announce]

--announce also announces it on the network by mDNS, as a real one is found
(needs the Python package zeroconf). Signals play the person at the
television: SIGUSR1 presses stop on its remote, SIGUSR2 opens another app.
"""

import argparse, json, os, re, signal, socket, ssl, struct, subprocess, sys, tempfile, threading, time, urllib.parse, urllib.request

APP = "CC1AD845"
NS_CONN, NS_BEAT = "urn:x-cast:com.google.cast.tp.connection", "urn:x-cast:com.google.cast.tp.heartbeat"
NS_RECV, NS_MEDIA = "urn:x-cast:com.google.cast.receiver", "urn:x-cast:com.google.cast.media"


def varint(n):
    out = bytearray()
    while n >= 0x80:
        out.append((n & 0x7F) | 0x80)
        n >>= 7
    out.append(n)
    return bytes(out)


def encode(source, dest, ns, payload):
    body = b"\x08\x00"
    for field, text in ((2, source), (3, dest), (4, ns)):
        b = text.encode()
        body += bytes([(field << 3) | 2]) + varint(len(b)) + b
    body += b"\x28\x00"
    b = json.dumps(payload).encode()
    body += bytes([(6 << 3) | 2]) + varint(len(b)) + b
    return struct.pack(">I", len(body)) + body


def decode(b):
    out, at = {}, 0

    def rv():
        nonlocal at
        v = shift = 0
        while True:
            c = b[at]
            at += 1
            v |= (c & 0x7F) << shift
            shift += 7
            if not c & 0x80:
                return v

    while at < len(b):
        tag = rv()
        if tag & 7 == 0:
            rv()
        elif tag & 7 == 2:
            n = rv()
            out[tag >> 3] = b[at:at + n].decode("utf-8", "replace")
            at += n
        else:
            raise ValueError("unexpected wire type")
    return out.get(2, ""), out.get(3, ""), out.get(4, ""), out.get(6, "")


class Tv:
    def __init__(self, args):
        self.args, self.lock = args, threading.RLock()
        self.app, self.media, self.next_media = None, None, 1
        self.conns, self.log_lock = [], threading.Lock()

    def log(self, **event):
        event["t"] = round(time.time(), 3)
        with self.log_lock, open(self.args.log, "a") as f:
            f.write(json.dumps(event) + "\n")

    # ── what it says ──
    def receiver_status(self, request_id=0):
        apps = [] if not self.app else [dict(self.app)]
        return {"type": "RECEIVER_STATUS", "requestId": request_id, "status": {"applications": apps, "volume": {"level": 1.0, "muted": False}}}

    def now(self):
        m = self.media
        if m["state"] == "PLAYING":
            return min(m["duration"] or 1e9, m["time"] + (time.monotonic() - m["at"]) * self.args.speed)
        return m["time"]

    def media_status(self, request_id=0, idle=None):
        with self.lock:
            m = self.media
            if not m:
                return {"type": "MEDIA_STATUS", "requestId": request_id, "status": []}
            s = {"mediaSessionId": m["id"], "playbackRate": 1, "playerState": idle and "IDLE" or m["state"], "currentTime": round(self.now(), 3),
                 "supportedMediaCommands": 15, "media": {"contentId": m["url"], "streamType": "LIVE" if m.get("live") else "BUFFERED", "duration": m["duration"]}}
            if idle:
                s["idleReason"] = idle
            return {"type": "MEDIA_STATUS", "requestId": request_id, "status": [s]}

    def broadcast(self, ns, payload, source="receiver-0"):
        for c in list(self.conns):
            c.send(source, "*", ns, payload)

    def set_state(self, state, time_=None):
        m = self.media
        m["time"] = self.now() if time_ is None else time_
        m["at"] = time.monotonic()
        m["state"] = state

    # ── what it does ──
    def fetch(self, url, kind, headers=None):
        headers = dict(headers or {})
        if self.args.forwarded:
            # As through a proxy in front of the server, which says where the television is.
            headers["X-Forwarded-For"] = self.args.forwarded
        req = urllib.request.Request(url, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                body = r.read()
                self.log(event="fetched", kind=kind, url=url, status=r.status, bytes=len(body), cors=r.headers.get("Access-Control-Allow-Origin"),
                         corp=r.headers.get("Cross-Origin-Resource-Policy"), type=r.headers.get("Content-Type"))
                return body
        except urllib.error.HTTPError as e:
            self.log(event="fetched", kind=kind, url=url, status=e.code, bytes=0)
        except Exception as e:  # noqa: BLE001 - anything that stops a fetch stops the film
            self.log(event="fetched", kind=kind, url=url, status=0, error=str(e))
        return None

    def load(self, conn, msg):
        media, start = msg.get("media", {}), float(msg.get("currentTime") or 0)
        url, ok = media.get("contentId", ""), True
        # A live stream has no length: it goes on for as long as it is watched.
        live = media.get("streamType") == "LIVE"
        length = None if live else float(media.get("duration") or self.args.duration)
        if self.args.unreachable:
            # A television that cannot reach the server: its player waits on the loading screen for good.
            self.log(event="cannot-fetch", url=url)
            with self.lock:
                self.media = {"id": self.next_media, "url": url, "state": "BUFFERING", "time": start, "at": time.monotonic(), "live": live,
                              "duration": length, "title": (media.get("metadata") or {}).get("title")}
                self.next_media += 1
                status = self.media_status(msg.get("requestId", 0))
            self.broadcast(NS_MEDIA, status, self.app["transportId"])
            return
        if media.get("contentType") == "application/x-mpegURL":
            first = self.fetch(url, "index" if live else "master")
            ok = first is not None
            variant, index = url, first
            if ok and b"#EXTINF" not in first:
                # A list of pictures first: the one it plays is the first named.
                variant = urllib.parse.urljoin(url, [l for l in first.decode().splitlines() if l and not l.startswith("#")][0])
                index = self.fetch(variant, "index")
                ok = index is not None
            if ok:
                lines, at, seg = index.decode().splitlines(), 0.0, None
                for i, line in enumerate(lines):
                    if line.startswith("#EXTINF:"):
                        d = float(line[8:].split(",")[0])
                        if live:
                            # Joined at its newest piece.
                            seg = lines[i + 1]
                        elif at + d > start + 0.01:
                            seg = lines[i + 1]
                            break
                        at += d
                ok = seg is not None and bool(self.fetch(urllib.parse.urljoin(variant, seg), "segment"))
        else:
            ok = self.fetch(url, "file", {"Range": "bytes=0-65535"}) is not None
        for track in media.get("tracks") or []:
            ok = ok and self.fetch(track["trackContentId"], "subtitles") is not None
        for image in (media.get("metadata") or {}).get("images") or []:
            self.fetch(image["url"], "poster")
        with self.lock:
            if not ok:
                conn.send(self.app["transportId"], conn.peer, NS_MEDIA, {"type": "LOAD_FAILED", "requestId": msg.get("requestId", 0), "detailedErrorCode": 321})
                return
            self.media = {"id": self.next_media, "url": url, "state": "BUFFERING", "time": start, "at": time.monotonic(), "live": live,
                          "duration": length, "title": (media.get("metadata") or {}).get("title")}
            self.next_media += 1
            status = self.media_status(msg.get("requestId", 0))
        self.broadcast(NS_MEDIA, status, self.app["transportId"])
        time.sleep(0.3)
        with self.lock:
            if self.media and self.media["url"] == url:
                self.set_state("PLAYING" if msg.get("autoplay", True) else "PAUSED", start)
                status = self.media_status()
        self.broadcast(NS_MEDIA, status, self.app["transportId"])

    def stop_app(self, reason):
        with self.lock:
            app, self.app = self.app, None
            if self.media:
                status = self.media_status(idle=reason)
                self.media = None
                self.broadcast(NS_MEDIA, status, app["transportId"] if app else "receiver-0")
        if app:
            self.broadcast(NS_CONN, {"type": "CLOSE"}, app["transportId"])
        self.broadcast(NS_RECV, self.receiver_status())

    def handle(self, conn, source, dest, ns, payload):
        msg = json.loads(payload) if payload else {}
        kind, rid = msg.get("type"), msg.get("requestId", 0)
        if kind not in ("PING", "PONG", "GET_STATUS"):
            self.log(event="heard", ns=ns.rsplit(".", 1)[-1], type=kind, to=dest, message=msg)
        if ns == NS_BEAT and kind == "PING":
            conn.send(dest, source, NS_BEAT, {"type": "PONG"})
        elif ns == NS_RECV and kind == "GET_STATUS":
            conn.send("receiver-0", source, NS_RECV, self.receiver_status(rid))
        elif ns == NS_RECV and kind == "LAUNCH":
            time.sleep(0.2)
            with self.lock:
                if not self.app or self.app["appId"] != msg.get("appId"):
                    self.app = {"appId": msg.get("appId"), "displayName": "Default Media Receiver", "sessionId": f"session-{self.next_media}",
                                "transportId": f"web-{self.next_media}", "statusText": "Ready To Cast", "namespaces": [{"name": NS_MEDIA}]}
            self.broadcast(NS_RECV, self.receiver_status(rid))
        elif ns == NS_RECV and kind == "STOP":
            self.stop_app("CANCELLED")
        elif ns == NS_MEDIA and kind == "LOAD":
            threading.Thread(target=self.load, args=(conn, msg), daemon=True).start()
        elif ns == NS_MEDIA and self.app and dest == self.app["transportId"]:
            with self.lock:
                if kind == "GET_STATUS":
                    conn.send(dest, source, NS_MEDIA, self.media_status(rid))
                    return
                if not self.media or msg.get("mediaSessionId") != self.media["id"]:
                    conn.send(dest, source, NS_MEDIA, {"type": "INVALID_REQUEST", "requestId": rid, "reason": "INVALID_MEDIA_SESSION_ID"})
                    return
                if kind == "PAUSE":
                    self.set_state("PAUSED")
                elif kind == "PLAY":
                    self.set_state("PLAYING")
                elif kind == "SEEK":
                    self.set_state(self.media["state"], float(msg.get("currentTime", 0)))
                elif kind == "STOP":
                    status = self.media_status(rid, idle="CANCELLED")
                    self.media = None
                    conn.send(dest, source, NS_MEDIA, status)
                    return
                status = self.media_status(rid)
            self.broadcast(NS_MEDIA, status, dest)

    def tick(self):
        """Ends a film that has run out, as a television does."""
        while True:
            time.sleep(0.2)
            with self.lock:
                m = self.media
                if not (m and m["state"] == "PLAYING" and m["duration"] and self.now() >= m["duration"]):
                    continue
                status = self.media_status(idle="FINISHED")
                self.media = None
                transport = self.app["transportId"] if self.app else "receiver-0"
            self.log(event="finished")
            self.broadcast(NS_MEDIA, status, transport)


class Conn:
    def __init__(self, tv, sock, peer):
        self.tv, self.sock, self.peer, self.wlock = tv, sock, "sender-0", threading.Lock()

    def send(self, source, dest, ns, payload):
        try:
            with self.wlock:
                self.sock.sendall(encode(source, dest, ns, payload))
        except OSError:
            pass

    def run(self):
        self.tv.conns.append(self)
        try:
            while True:
                head = self.read(4)
                if not head:
                    break
                body = self.read(struct.unpack(">I", head)[0])
                if body is None:
                    break
                source, dest, ns, payload = decode(body)
                self.peer = source or self.peer
                self.tv.handle(self, source, dest, ns, payload)
        except (OSError, ValueError, ssl.SSLError):
            pass
        finally:
            self.tv.conns.remove(self)
            self.tv.log(event="hung up")

    def read(self, n):
        out = b""
        while len(out) < n:
            chunk = self.sock.recv(n - len(out))
            if not chunk:
                return None
            out += chunk
        return out


def announce(args):
    try:
        from zeroconf import ServiceInfo, Zeroconf
    except ImportError:
        print("zeroconf is not installed: not announced", file=sys.stderr)
        return None
    ip = args.announce_ip or socket.gethostbyname(socket.gethostname())
    props = {"id": args.id, "fn": args.name, "md": args.model, "ca": str(args.ca), "st": "0", "rs": ""}
    info = ServiceInfo("_googlecast._tcp.local.", f"{args.model}-{args.id}._googlecast._tcp.local.", addresses=[socket.inet_aton(ip)],
                       port=args.port, properties=props, server=f"{args.id}.local.")
    zc = Zeroconf()
    zc.register_service(info)
    return zc, info


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=8009)
    ap.add_argument("--bind", default="0.0.0.0")
    ap.add_argument("--name", default="Living room TV")
    ap.add_argument("--model", default="Chromecast")
    ap.add_argument("--id", default="0123456789abcdef0123456789abcdef")
    ap.add_argument("--ca", type=int, default=4101, help="capability bits; 1 is a screen")
    ap.add_argument("--log", default="fake-chromecast.jsonl")
    ap.add_argument("--speed", type=float, default=1.0, help="how much faster than real time a film plays")
    ap.add_argument("--duration", type=float, default=600.0, help="length of a film the loader names none for")
    ap.add_argument("--unreachable", action="store_true", help="never fetch what it is handed, as behind a firewall")
    ap.add_argument("--forwarded", default="", help="fetch as through a proxy in front of the server: the address it says the television has")
    ap.add_argument("--announce", action="store_true")
    ap.add_argument("--announce-ip")
    args = ap.parse_args()

    certs = tempfile.mkdtemp(prefix="fake-chromecast-")
    key, cert = os.path.join(certs, "key.pem"), os.path.join(certs, "cert.pem")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=fake-chromecast", "-days", "2", "-keyout", key, "-out", cert],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    tv = Tv(args)
    signal.signal(signal.SIGUSR1, lambda *_: threading.Thread(target=tv.stop_app, args=("CANCELLED",), daemon=True).start())

    def other_app(*_):
        def go():
            with tv.lock:
                tv.app = {"appId": "233637DE", "displayName": "YouTube", "sessionId": "other", "transportId": "web-other"}
                tv.media = None
            tv.broadcast(NS_RECV, tv.receiver_status())
        threading.Thread(target=go, daemon=True).start()

    signal.signal(signal.SIGUSR2, other_app)
    threading.Thread(target=tv.tick, daemon=True).start()
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind((args.bind, args.port))
    srv.listen(8)
    zc = announce(args) if args.announce else None
    print(f"listening on {args.bind}:{args.port}", flush=True)
    try:
        while True:
            sock, _ = srv.accept()
            try:
                tls = ctx.wrap_socket(sock, server_side=True)
            except (ssl.SSLError, OSError):
                sock.close()
                continue
            tv.log(event="connected")
            threading.Thread(target=Conn(tv, tls, None).run, daemon=True).start()
    except KeyboardInterrupt:
        pass
    finally:
        if zc:
            zc[0].unregister_service(zc[1])
            zc[0].close()


if __name__ == "__main__":
    main()
