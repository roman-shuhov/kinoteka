#!/usr/bin/env python3
"""The server on Windows, end to end: starts the Windows program, gives it a folder of films, and asks for them.

    python scripts/windows-check.py --binary target/debug/kinoteka.exe

Run it on Windows. For work on the Windows half without a Windows machine, `--wine <command>` starts the program
under Wine instead; folders are then named as Wine shows them, on its drive Z:.

It looks at what differs on Windows: drives, and "\\" in what the owner types; the one way a path is written in
whatever the server keeps and answers ("/" between its parts: C:/Films/Heat (1995)/Heat (1995).mkv); names that are
not ASCII; and a film played as it is. Nothing here needs ffmpeg, so nothing is converted and no picture is made:
that is the end-to-end test's part (scripts/smoke-test.py), which does not run on Windows yet.
"""
import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

failures, checks = [], 0


def check(name, condition, detail=""):
    global checks
    checks += 1
    if condition:
        print(f"  ok    {name}")
    else:
        failures.append(name)
        print(f"  FAIL  {name}  {detail}")


FILMS = {
    "Heat (1995)/Heat (1995).mkv": b"Heat, as far as this test goes. " * 40,
    "Брат (1997)/Брат (1997).mkv": "Брат, насколько это нужно проверке. ".encode() * 40,
    "Kill Bill/Kill Bill Vol. 1 (2003).mkv": b"The first volume. " * 40,
    "Kill Bill/Kill Bill Vol. 2 (2004).mkv": b"The second volume. " * 40,
}


def main():
    # A console on Windows may not have the letters of a film's name: say them as UTF-8 whatever it is set to.
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--binary", required=True, help="kinoteka.exe")
    ap.add_argument("--wine", help="a command that runs a Windows program under Wine (not on Windows)")
    args = ap.parse_args()
    if os.name != "nt" and not args.wine:
        raise SystemExit("This checks the Windows program: run it on Windows, or name Wine with --wine.")
    binary = os.path.abspath(args.binary)
    start = ([args.wine] if args.wine else []) + [binary]

    def native(path):
        """A folder of this test as Windows names it, the way its owner would type it."""
        real = os.path.realpath(path)
        return "Z:" + real.replace("/", "\\") if args.wine else real

    def text(path):
        """The same folder as the server writes it, everywhere."""
        return native(path).replace("\\", "/")

    tmp = tempfile.mkdtemp(prefix="kinoteka-windows-")
    films, data = os.path.join(tmp, "Films"), os.path.join(tmp, "data")
    for name, body in FILMS.items():
        os.makedirs(os.path.dirname(os.path.join(films, name)), exist_ok=True)
        with open(os.path.join(films, name), "wb") as f:
            f.write(body)
    os.makedirs(os.path.join(tmp, "Empty"))
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    api = base + "/api/v1"

    def call(method, path, body=None, headers=None, raw=False, root=api):
        payload = json.dumps(body).encode() if body is not None else None
        h = {"Content-Type": "application/json"} if body is not None else {}
        h.update(headers or {})
        req = urllib.request.Request(root + path, data=payload, headers=h, method=method)
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                got = r.read()
                return (r.status, r.headers, got) if raw else json.loads(got or b"null")
        except urllib.error.HTTPError as e:
            got = e.read()
            return (e.code, e.headers, got) if raw else {"http_error": e.code, "body": got.decode(errors="replace")}

    get = lambda path: call("GET", path)
    browse = lambda path: get("/fs/browse?" + urllib.parse.urlencode({"path": path}))
    server, log_path = None, os.path.join(tmp, "server.log")
    try:
        said = subprocess.run(start + ["--version"], capture_output=True, text=True, timeout=120)
        check("the program says which version it is", re.fullmatch(r"kinoteka \d+\.\d+\.\d+\S*", said.stdout.strip()) is not None, repr(said.stdout + said.stderr)[:300])

        log = open(log_path, "w")
        server = subprocess.Popen(start + ["--data", native(data), "--bind", f"127.0.0.1:{port}", "--offline"], stdout=log, stderr=subprocess.STDOUT)
        for _ in range(600):
            try:
                if get("/ping").get("product") == "kinoteka":
                    break
            except Exception:
                if server.poll() is not None:
                    break
                time.sleep(0.1)
        else:
            raise SystemExit("the server did not answer in a minute")
        if server.poll() is not None:
            raise SystemExit(f"the server stopped at once (exit code {server.returncode})")

        print("It starts")
        st, hd, page = call("GET", "/", raw=True, root=base)
        check("the web client is served", st == 200 and b"<html" in page.lower() and "text/html" in hd["Content-Type"], f"{st} {hd['Content-Type']}")
        st, hd, script = call("GET", "/js/app.js", raw=True, root=base)
        check("and its script", st == 200 and len(script) > 1000 and "javascript" in hd["Content-Type"], f"{st} {hd['Content-Type']} {len(script)}")
        info = get("/system/info")
        plain = lambda p: isinstance(p, str) and re.match(r"^([A-Za-z]:/|//)", p) is not None and "\\" not in p and "?" not in p
        check("its own folders are written the one way a path is: a drive or a share, and / between the parts",
              plain(info.get("data_dir")) and info.get("data_dir") == text(data) and info.get("plugins_dir") == text(data) + "/plugins",
              f'{info.get("data_dir")!r}, expected {text(data)!r}')
        first = get("/setup")
        check("a new server asks to be set up, and says who it runs as", first.get("needed") is True and first.get("runs_as") and isinstance(first.get("suggestions"), list), str(first)[:300])
        check("what it suggests for a library is written the same way", all(plain(s["path"]) for s in first.get("suggestions", [])), str(first.get("suggestions"))[:300])

        print("Choosing a folder")
        top = browse("/")
        drive = text(films)[:2]
        check("the top of the folder picker is the computer: its drives",
              top.get("path") == "/" and top.get("parent") is None and drive in top.get("dirs", []) and all(re.fullmatch(r"[A-Z]:", d) for d in top["dirs"]), str(top)[:300])
        picked = browse("/" + drive)  # what the page asks for when a drive is picked from that list
        check("a drive picked there opens as its top folder, with the computer above it",
              picked.get("path") == drive + "/" and picked.get("parent") == "/" and isinstance(picked.get("dirs"), list), str(picked)[:300])
        typed = browse(native(films))
        check("a folder typed the Windows way is understood, and answered the one way",
              typed.get("path") == text(films) and typed.get("parent") == text(tmp) and typed.get("dirs") == ["Heat (1995)", "Kill Bill", "Брат (1997)"], str(typed)[:400])
        check("a folder of films is taken for one", typed.get("kind") == "movies", str(typed.get("kind")))
        other = browse(drive.lower() + text(films)[2:] + "/Kill Bill/..")
        check("however a folder is spelled, it is the same folder", other.get("path") == text(films) and other.get("parent") == text(tmp), str(other)[:300])
        inside = browse(text(films) + "/Kill Bill")
        check("a folder with films in it says how many", inside.get("media_files") == 2 and inside.get("parent") == text(films), str(inside)[:300])
        missing = browse(native(os.path.join(tmp, "no such folder")))
        check("a folder that is not there is refused", missing.get("http_error") == 400, str(missing)[:200])
        relative = browse("Films")
        check("and so is one that says no drive", relative.get("http_error") == 400, str(relative)[:200])

        print("A library")
        r = call("POST", "/libraries", {"name": "Nope", "kind": "movies", "paths": [native(os.path.join(tmp, "no such folder"))]})
        check("a folder that is not there is refused with the reason", r.get("http_error") == 400 and "does not exist" in r["body"], str(r)[:200])
        made = call("POST", "/libraries", {"name": "Films", "kind": "movies", "paths": [native(films) + "\\"]})
        check("a library is made of a folder typed the Windows way", "http_error" not in made, str(made)[:300])
        libs = []
        for _ in range(300):
            libs = get("/libraries")["libraries"]
            if libs and all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        check("and keeps it the one way a path is written", [l["paths"] for l in libs if l["kind"] == "movies"] == [[text(films)]], str([(l["name"], l["paths"]) for l in libs]))
        again = call("PUT", f'/libraries/{libs[0]["id"]}', {"name": "Films", "kind": "movies", "paths": [text(films).lower().replace("/", "\\")]}) if libs else {}
        check("the same folder in other letters is still that folder",
              "http_error" not in again and [l["paths"] for l in get("/libraries")["libraries"] if l["kind"] == "movies"] == [[text(films)]], str(again)[:300])
        movies = {m["title"]: m for m in get("/items?kind=movie")["items"]}
        check("its films are found by their names, in any alphabet", set(movies) == {"Heat", "Брат", "Kill Bill Vol. 1", "Kill Bill Vol. 2"}, str(sorted(movies)))
        check("with their years", {t: m.get("year") for t, m in movies.items()} == {"Heat": 1995, "Брат": 1997, "Kill Bill Vol. 1": 2003, "Kill Bill Vol. 2": 2004},
              str({t: m.get("year") for t, m in movies.items()}))
        for title, name in (("Heat", "Heat (1995)/Heat (1995).mkv"), ("Брат", "Брат (1997)/Брат (1997).mkv")):
            if title not in movies:
                continue
            file = get(f'/items/{movies[title]["id"]}')["files"][0]
            check(f"{title}: its file is kept by the one way a path is written", file.get("path") == f"{text(films)}/{name}", str(file.get("path")))
            st, hd, body = call("GET", f'/files/{file["id"]}/stream', headers={"Range": "bytes=3-102"}, raw=True)
            check(f"{title}: plays as it is, from where the player asks", st == 206 and body == FILMS[name][3:103] and hd["Content-Type"] == "video/x-matroska",
                  f'{st} {hd["Content-Type"]} {len(body)} bytes')
        series = get("/collections").get("collections", [])
        check("films kept in one folder are a series", [(c["name"], c["count"]) for c in series] == [("Kill Bill", 2)], str(series)[:300])
        where = get("/ops").get("disks") if isinstance(get("/ops"), dict) else None
        if where is not None:
            check("the disks page names folders the same way", all(plain(d.get("path")) for d in where), str(where)[:300])

        print("Stopping")
        server.terminate()
        try:
            server.wait(timeout=20)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait(timeout=20)
        server = None
        log.close()
        told = open(log_path, encoding="utf-8", errors="replace").read()
        check("nothing went wrong that the server wrote down", " ERROR " not in told and "panicked" not in told, told[-600:])
        kept = [name for name in ("kinoteka.db", "tls") if os.path.exists(os.path.join(data, name))]
        check("its data is where it was told to keep it", kept == ["kinoteka.db", "tls"], str(os.listdir(data)))
    finally:
        if server is not None:
            server.kill()
        if failures and os.path.exists(log_path):
            print("--- what the server said")
            print(re.sub(r"\x1b\[[0-9;]*m", "", open(log_path, encoding="utf-8", errors="replace").read())[-4000:])
        shutil.rmtree(tmp, ignore_errors=True)

    print(f"\n{checks - len(failures)} of {checks} checks passed")
    if failures:
        print("Failed:\n  " + "\n  ".join(failures))
        sys.exit(1)


if __name__ == "__main__":
    main()
