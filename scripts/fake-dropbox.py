#!/usr/bin/env python3
"""A stand-in for Dropbox, for trying films kept with a storage service without an account or the internet.

    python3 scripts/fake-dropbox.py --root /tmp/dropbox-files [--port 8396] [--page 3]
    KINOTEKA_DROPBOX_API=http://127.0.0.1:8396 KINOTEKA_DROPBOX_CONTENT=http://127.0.0.1:8396 \\
        KINOTEKA_DROPBOX_SITE=http://127.0.0.1:8396 kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321

The folder given as --root is the account: what is in it is what Dropbox would list. It does what Kinoteka asks of
Dropbox and no more:

- the sign-in for a program with no page of its own to come back to: `/oauth2/authorize` shows a code, and
  `/oauth2/token` takes it with the value whose hash the first was sent (PKCE), once, and hands out a refresh token
  and a token good for four hours; a refresh token gets the next one;
- `users/get_current_account`; `files/list_folder` (of a folder, or of everything under it, a few entries a page so
  that paging is gone through) and `files/list_folder/continue`, which after the last page tells what has changed
  since; `files/download`, by a file's id or path, whole or the range asked for.

Names are matched without regard to case, as Dropbox's are, and a listing of everything under a folder begins with
the folder itself, as Dropbox's does.

For the tests: `/asked` tells what it was asked (each call, and the ranges read); `/control?do=expire` makes every
token handed out so far stale (the next call with one is answered 401), `do=revoke` takes the access back (refresh
tokens are refused until `do=restore`). Uses only the Python standard library.
"""
import argparse
import base64
import hashlib
import html
import http.server
import json
import os
import secrets
import threading
import time
import urllib.parse

ACCOUNT = {"account_id": "dbid:stand-in", "name": {"display_name": "Stand-in Account"}, "email": "owner@stand-in.example"}
state = {"codes": {}, "refresh": set(), "access": set(), "revoked": False, "cursors": {}, "asked": [], "refreshes": 0, "signins": []}
lock = threading.Lock()
args = None


def stamp(seconds):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(seconds)))


def ident(lower):
    return "id:" + hashlib.sha1(lower.encode()).hexdigest()[:22]


def entry_of(display, full):
    """What Dropbox says of a file or a folder of the account: `display` is its path there, `full` where it is here."""
    name = display.rsplit("/", 1)[-1]
    common = {"name": name, "path_lower": display.lower(), "path_display": display, "id": ident(display.lower())}
    if os.path.isdir(full):
        return {".tag": "folder", **common}
    st = os.stat(full)
    when = stamp(st.st_mtime)
    return {".tag": "file", **common, "client_modified": when, "server_modified": when, "rev": f"{int(st.st_mtime):x}{st.st_size:x}",
            "size": st.st_size, "is_downloadable": True}


def find(path):
    """Where a path of the account is here, whatever case it was asked in: (its path as the account writes it, the
    file or folder), or None."""
    display, full = "", args.root
    for part in [p for p in path.split("/") if p]:
        try:
            names = os.listdir(full)
        except OSError:
            return None
        match = [n for n in names if n.lower() == part.lower()]
        if not match:
            return None
        display, full = f"{display}/{match[0]}", os.path.join(full, match[0])
    return display, full


def under(display, full, recursive):
    out = []
    for name in sorted(os.listdir(full)):
        if name.startswith(".~"):
            continue
        child, at = f"{display}/{name}", os.path.join(full, name)
        out.append(entry_of(child, at))
        if recursive and os.path.isdir(at):
            out.extend(under(child, at, True))
    return out


def listing(path, recursive):
    found = find(path)
    if not found or not os.path.isdir(found[1]):
        return None
    display, full = found
    entries = under(display, full, recursive)
    # Dropbox lists the folder itself first when everything under it is asked for.
    if recursive and display:
        entries.insert(0, entry_of(display, full))
    return entries


def signature(entries):
    return {e["path_lower"]: (e[".tag"], e.get("rev"), e["path_display"]) for e in entries}


def page_of(cursor_id):
    """The next page of a listing, or of what changed since its last page."""
    cur = state["cursors"].get(cursor_id)
    if cur is None:
        return None
    if not cur["rest"]:
        now = listing(cur["path"], cur["recursive"])
        if now is None:
            return None
        seen, sig = cur["seen"], signature(now)
        changed = [e for e in now if seen.get(e["path_lower"], (None, None))[:2] != (e[".tag"], e.get("rev"))]
        gone = [{".tag": "deleted", "name": was[2].rsplit("/", 1)[-1], "path_lower": lower, "path_display": was[2]}
                for lower, was in seen.items() if lower not in sig]
        cur["rest"], cur["seen"] = changed + gone, sig
    size = max(1, min(cur["limit"], args.page))
    page, cur["rest"] = cur["rest"][:size], cur["rest"][size:]
    return {"entries": page, "cursor": cursor_id, "has_more": bool(cur["rest"])}


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def send_json(self, status, body, extra=None):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def token_ok(self):
        auth = self.headers.get("Authorization") or ""
        return auth.startswith("Bearer ") and auth[7:] in state["access"]

    def refuse_token(self):
        self.send_json(401, {"error_summary": "expired_access_token/", "error": {".tag": "expired_access_token"}})

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(url.query)
        if url.path == "/oauth2/authorize":
            return self.authorize(q)
        if url.path == "/2/files/download":
            self.body()
            return self.download()
        if url.path == "/asked":
            with lock:
                return self.send_json(200, {"calls": state["asked"], "refreshes": state["refreshes"], "signins": state["signins"],
                                            "tokens": len(state["access"])})
        if url.path == "/control":
            with lock:
                do = (q.get("do") or [""])[0]
                if do == "expire":
                    state["access"].clear()
                elif do == "revoke":
                    state["revoked"] = True
                    state["access"].clear()
                elif do == "restore":
                    state["revoked"] = False
                elif do == "forget":
                    state["asked"].clear()
                else:
                    return self.send_json(400, {"error": "do=expire, revoke, restore or forget"})
            return self.send_json(200, {"ok": True})
        self.send_json(404, {"error": "not a page of the stand-in"})

    def authorize(self, q):
        one = lambda k: (q.get(k) or [""])[0]
        problems = []
        if one("response_type") != "code":
            problems.append("response_type is not code")
        if one("token_access_type") != "offline":
            problems.append("token_access_type is not offline")
        if one("code_challenge_method") != "S256" or len(one("code_challenge")) < 43:
            problems.append("no S256 code_challenge")
        if not one("client_id"):
            problems.append("no client_id")
        if one("redirect_uri"):
            problems.append("a redirect_uri, where the code is to be shown")
        if problems:
            page = "<h1>The stand-in refuses</h1><p>" + html.escape("; ".join(problems)) + "</p>"
            data = page.encode()
            self.send_response(400)
        else:
            code = secrets.token_urlsafe(24)
            with lock:
                state["codes"][code] = {"client": one("client_id"), "challenge": one("code_challenge"), "scope": one("scope")}
            page = ("<!doctype html><meta charset=utf-8><title>Stand-in Dropbox</title><h1>Access code</h1>"
                    f"<p>Enter this code into <b>{html.escape(one('client_id'))}</b> to finish the process.</p>"
                    f"<p><input id=code readonly size=48 value=\"{code}\"></p>"
                    f"<p>It asked for: {html.escape(one('scope') or 'everything the app may do')}.</p>")
            data = page.encode()
            self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        url = urllib.parse.urlparse(self.path)
        raw = self.body()
        if url.path == "/oauth2/token":
            return self.token(urllib.parse.parse_qs(raw.decode()))
        if url.path == "/2/files/download":
            return self.download()
        if not url.path.startswith("/2/"):
            return self.send_json(404, {"error": "not a call of the stand-in"})
        what = url.path[3:]
        with lock:
            state["asked"].append({"call": what})
            if not self.token_ok():
                return self.refuse_token()
            try:
                body = json.loads(raw or b"null")
            except ValueError:
                return self.send_json(400, {"error_summary": "bad json"})
            if what == "users/get_current_account":
                return self.send_json(200, ACCOUNT)
            if what == "files/list_folder":
                path, recursive = body.get("path", ""), bool(body.get("recursive"))
                if path == "/":
                    return self.send_json(400, {"error_summary": "the root is written as an empty path"})
                entries = listing(path, recursive)
                if entries is None:
                    return self.send_json(409, {"error_summary": "path/not_found/..", "error": {".tag": "path", "path": {".tag": "not_found"}}})
                cursor = secrets.token_urlsafe(12)
                # What has been told is what the pages have told: the rest is told by going on.
                state["cursors"][cursor] = {"path": path, "recursive": recursive, "limit": int(body.get("limit") or 2000),
                                            "rest": entries, "seen": signature(entries)}
                return self.send_json(200, page_of(cursor))
            if what == "files/list_folder/continue":
                page = page_of((body or {}).get("cursor"))
                if page is None:
                    return self.send_json(409, {"error_summary": "reset/..", "error": {".tag": "reset"}})
                return self.send_json(200, page)
        self.send_json(400, {"error_summary": f"the stand-in does not know {what}"})

    def token(self, form):
        one = lambda k: (form.get(k) or [""])[0]
        with lock:
            grant = one("grant_type")
            if grant == "authorization_code":
                code = state["codes"].pop(one("code"), None)
                hashed = base64.urlsafe_b64encode(hashlib.sha256(one("code_verifier").encode()).digest()).decode().rstrip("=")
                ok = code is not None and code["client"] == one("client_id") and code["challenge"] == hashed
                state["signins"].append({"ok": ok, "pkce": bool(code) and code["challenge"] == hashed, "scope": (code or {}).get("scope", ""),
                                         "secret_sent": bool(one("client_secret"))})
                if not ok:
                    return self.send_json(400, {"error": "invalid_grant", "error_description": "code doesn't exist or has expired"})
                refresh, access = "refresh-" + secrets.token_urlsafe(24), "access-" + secrets.token_urlsafe(24)
                state["refresh"].add(refresh)
                state["access"].add(access)
                state["revoked"] = False
                return self.send_json(200, {"access_token": access, "token_type": "bearer", "expires_in": 14400, "refresh_token": refresh,
                                            "scope": code["scope"], "uid": "1", "account_id": ACCOUNT["account_id"]})
            if grant == "refresh_token":
                if state["revoked"] or one("refresh_token") not in state["refresh"] or not one("client_id"):
                    return self.send_json(400, {"error": "invalid_grant", "error_description": "refresh token is invalid or revoked"})
                access = "access-" + secrets.token_urlsafe(24)
                state["access"].add(access)
                state["refreshes"] += 1
                return self.send_json(200, {"access_token": access, "token_type": "bearer", "expires_in": 14400})
        self.send_json(400, {"error": "unsupported_grant_type"})

    def download(self):
        rng = self.headers.get("Range")
        try:
            arg = json.loads(self.headers.get("Dropbox-API-Arg") or "null") or {}
        except ValueError:
            return self.send_json(400, {"error_summary": "Dropbox-API-Arg is not JSON"})
        with lock:
            state["asked"].append({"call": "files/download", "path": arg.get("path"), "range": rng})
            if not self.token_ok():
                return self.refuse_token()
        path = arg.get("path") or ""
        found = None
        if path.startswith("id:"):
            for entry in listing("", True) or []:
                if entry["id"] == path and entry[".tag"] == "file":
                    found = find(entry["path_display"])
        else:
            found = find(path)
        if not found or not os.path.isfile(found[1]):
            return self.send_json(409, {"error_summary": "path/not_found/..", "error": {".tag": "path", "path": {".tag": "not_found"}}})
        display, full = found
        size = os.path.getsize(full)
        start, end, status = 0, size - 1, 200
        if rng and rng.startswith("bytes="):
            a, _, b = rng[6:].partition("-")
            try:
                if a == "":
                    start, end = max(0, size - int(b)), size - 1
                else:
                    start, end = int(a), min(int(b), size - 1) if b else size - 1
            except ValueError:
                start, end = 0, -1
            if start > end or start >= size:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            status = 206
        self.send_response(status)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Dropbox-API-Result", json.dumps(entry_of(display, full)))
        if status == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        with open(full, "rb") as f:
            f.seek(start)
            left = end - start + 1
            while left > 0:
                piece = f.read(min(256 * 1024, left))
                if not piece:
                    break
                try:
                    self.wfile.write(piece)
                except (BrokenPipeError, ConnectionResetError):
                    return
                left -= len(piece)


class Quiet(http.server.ThreadingHTTPServer):
    """A client that hangs up in the middle (a player that has read enough of a film) is nothing to write about."""

    def handle_error(self, request, client_address):
        import sys
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


def main():
    global args
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--root", required=True, help="the folder that is the account")
    ap.add_argument("--port", type=int, default=8396)
    ap.add_argument("--page", type=int, default=3, help="the most entries a page of a listing holds")
    args = ap.parse_args()
    os.makedirs(args.root, exist_ok=True)
    server = Quiet(("127.0.0.1", args.port), Handler)
    print(f"http://127.0.0.1:{server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
