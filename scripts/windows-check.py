#!/usr/bin/env python3
"""The server on Windows, end to end: starts the Windows program, gives it a folder of films, and asks for them.

    python scripts/windows-check.py --binary target/debug/kinoteka.exe [--ffmpeg]

Run it on Windows. For work on the Windows half without a Windows machine, `--wine <command>` starts the program
under Wine instead; folders are then named as Wine shows them, on its drive Z:.

It looks at what differs on Windows: drives, and "\\" in what the owner types; the one way a path is written in
whatever the server keeps and answers ("/" between its parts: C:/Films/Heat (1995)/Heat (1995).mkv); names that are
not ASCII; and a film played as it is.

With ffmpeg and ffprobe at hand (`--ffmpeg` says they have to be) the films are real ones, made here, and the server
is asked for what it needs ffmpeg for: a film's length, picture and sound, subtitles beside it and inside it, a
picture cut from a trailer, a film passed on with only its sound converted, a film converted whole, and a
conversion stopped with nothing left behind. Not under Wine: the server there would need a Windows ffmpeg.

With `--install` it is also installed for the user who runs this, as `kinoteka install` does it: the program in a
folder of the user's, started with no window as Windows starts it at sign-in, stopped, started, installed again
over itself and uninstalled. That changes what Windows starts for this user at sign-in, and so is refused where
Kinoteka is installed already: it is for a machine made for tests (or Wine).

The whole end-to-end test (scripts/smoke-test.py) does not run on Windows yet.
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
# What a browser plays by itself.
WEB = {"containers": ["mp4", "webm"], "video": ["h264", "vp8", "vp9"], "audio": ["aac", "mp3", "opus", "vorbis"]}


def check(name, condition, detail=""):
    global checks
    checks += 1
    if condition:
        print(f"  ok    {name}", flush=True)
    else:
        failures.append(name)
        print(f"  FAIL  {name}  {detail}", flush=True)


def part(title, run):
    """One group of checks. What stops it for a reason of its own is one failed check, and the rest go on."""
    print(title, flush=True)
    try:
        run()
    except Exception as e:  # noqa: BLE001 - whatever it is, it is this part's failure
        check(f"{title}: could be looked at to its end", False, f"{type(e).__name__}: {e}")


def films_without_ffmpeg(films):
    """Files with the names of films and nothing of a film in them: enough for a library, not for a player."""
    made = {
        "Heat (1995)/Heat (1995).mkv": b"Heat, as far as this test goes. " * 40,
        "Брат (1997)/Брат (1997).mkv": "Брат, насколько это нужно проверке. ".encode() * 40,
        "Kill Bill/Kill Bill Vol. 1 (2003).mkv": b"The first volume. " * 40,
        "Kill Bill/Kill Bill Vol. 2 (2004).mkv": b"The second volume. " * 40,
    }
    for name, body in made.items():
        os.makedirs(os.path.dirname(os.path.join(films, name)), exist_ok=True)
        with open(os.path.join(films, name), "wb") as f:
            f.write(body)


def films_with_ffmpeg(films, scratch):
    """Small real films: a test card and a tone, a few seconds each."""

    def ffmpeg(*args):
        subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", *args], check=True, timeout=600)

    card = lambda seconds, rate=24: ["-f", "lavfi", "-t", str(seconds), "-i", f"testsrc2=size=640x360:rate={rate}"]
    tone = lambda seconds, hz=440: ["-f", "lavfi", "-t", str(seconds), "-i", f"sine=frequency={hz}:sample_rate=48000"]
    h264 = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
    out = lambda name: (os.makedirs(os.path.dirname(os.path.join(films, name)), exist_ok=True), os.path.join(films, name))[1]

    for name in ("Heat (1995)/Heat (1995).mkv", "Kill Bill/Kill Bill Vol. 1 (2003).mkv", "Kill Bill/Kill Bill Vol. 2 (2004).mkv"):
        ffmpeg(*card(2), *tone(2), *h264, "-c:a", "aac", out(name))
    # A film with a name in Cyrillic, long enough to be converted from its middle.
    ffmpeg(*card(16), *tone(16, 550), *h264, "-g", "48", "-c:a", "aac", out("Брат (1997)/Брат (1997).mkv"))
    # A film a browser cannot play as it is, though its picture is fine: sound in AC-3, in Matroska. English
    # subtitles inside it, Russian ones beside it in Windows-1251, as most older files have them, and a trailer.
    inside = os.path.join(scratch, "inside.srt")
    with open(inside, "w", encoding="utf-8", newline="\n") as f:
        f.write("1\n00:00:01,000 --> 00:00:04,000\nThis is only a test.\n")
    ffmpeg(*card(20), *tone(20, 660), "-i", inside, "-map", "0:v", "-map", "1:a", "-map", "2:s", *h264, "-bf", "2", "-g", "48",
           "-c:a", "ac3", "-b:a", "192k", "-c:s", "srt", "-metadata:s:a:0", "language=eng", "-metadata:s:s:0", "language=eng",
           out("Test Card (2001)/Test Card (2001).mkv"))
    with open(out("Test Card (2001)/Test Card (2001).ru.srt"), "wb") as f:
        f.write("1\n00:00:01,000 --> 00:00:04,000\nЭто только проверка.\n".encode("cp1251"))
    ffmpeg(*card(3, 25), *tone(3, 880), *h264, "-c:a", "aac", out("Test Card (2001)/Trailers/Teaser.mp4"))


def main():
    # A console on Windows may not have the letters of a film's name: say them as UTF-8 whatever it is set to.
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--binary", required=True, help="kinoteka.exe")
    ap.add_argument("--wine", help="a command that runs a Windows program under Wine (not on Windows)")
    ap.add_argument("--ffmpeg", action="store_true", help="ffmpeg and ffprobe have to be there: without them the run fails")
    ap.add_argument("--install", action="store_true",
                    help="also install it for this user, start, stop and uninstall it: changes what Windows starts at sign-in, so not where Kinoteka is installed")
    args = ap.parse_args()
    if os.name != "nt" and not args.wine:
        raise SystemExit("This checks the Windows program: run it on Windows, or name Wine with --wine.")
    binary = os.path.abspath(args.binary)
    start = ([args.wine] if args.wine else []) + [binary]
    converts = not args.wine and bool(shutil.which("ffmpeg") and shutil.which("ffprobe"))
    if args.ffmpeg and not converts:
        raise SystemExit("--ffmpeg was asked for, and ffmpeg and ffprobe are not both at hand (or this runs under Wine).")

    def native(path):
        """A folder of this test as Windows names it, the way its owner would type it."""
        real = os.path.realpath(path)
        return "Z:" + real.replace("/", "\\") if args.wine else real

    def text(path):
        """The same folder as the server writes it, everywhere."""
        return native(path).replace("\\", "/")

    tmp = tempfile.mkdtemp(prefix="kinoteka-windows-")
    films, data = os.path.join(tmp, "Films"), os.path.join(tmp, "data")
    os.makedirs(films)
    if converts:
        print("Making the films (ffmpeg at " + shutil.which("ffmpeg") + ")", flush=True)
        films_with_ffmpeg(films, tmp)
    else:
        print("No ffmpeg here: the films are names only, and nothing is converted", flush=True)
        films_without_ffmpeg(films)
    on_disk = lambda name: open(os.path.join(films, name), "rb").read()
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
            with urllib.request.urlopen(req, timeout=120) as r:
                got = r.read()
                return (r.status, r.headers, got) if raw else json.loads(got or b"null")
        except urllib.error.HTTPError as e:
            got = e.read()
            return (e.code, e.headers, got) if raw else {"http_error": e.code, "body": got.decode(errors="replace")}

    get = lambda path: call("GET", path)
    browse = lambda path: get("/fs/browse?" + urllib.parse.urlencode({"path": path}))
    plain = lambda p: isinstance(p, str) and re.match(r"^([A-Za-z]:/|//)", p) is not None and "\\" not in p and "?" not in p
    server, log_path = None, os.path.join(tmp, "server.log")
    movies = {}

    def starts():
        st, hd, page = call("GET", "/", raw=True, root=base)
        check("the web client is served", st == 200 and b"<html" in page.lower() and "text/html" in hd["Content-Type"], f"{st} {hd['Content-Type']}")
        st, hd, script = call("GET", "/js/app.js", raw=True, root=base)
        check("and its script", st == 200 and len(script) > 1000 and "javascript" in hd["Content-Type"], f"{st} {hd['Content-Type']} {len(script)}")
        info = get("/system/info")
        check("its own folders are written the one way a path is: a drive or a share, and / between the parts",
              plain(info.get("data_dir")) and info.get("data_dir") == text(data) and info.get("plugins_dir") == text(data) + "/plugins",
              f'{info.get("data_dir")!r}, expected {text(data)!r}')
        first = get("/setup")
        check("a new server asks to be set up, and says who it runs as", first.get("needed") is True and first.get("runs_as") and isinstance(first.get("suggestions"), list), str(first)[:300])
        check("what it suggests for a library is written the same way", all(plain(s["path"]) for s in first.get("suggestions", [])), str(first.get("suggestions"))[:300])

    def choosing():
        top = browse("/")
        drive = text(films)[:2]
        check("the top of the folder picker is the computer: its drives",
              top.get("path") == "/" and top.get("parent") is None and drive in top.get("dirs", []) and all(re.fullmatch(r"[A-Z]:", d) for d in top["dirs"]), str(top)[:300])
        picked = browse("/" + drive)  # what the page asks for when a drive is picked from that list
        check("a drive picked there opens as its top folder, with the computer above it",
              picked.get("path") == drive + "/" and picked.get("parent") == "/" and isinstance(picked.get("dirs"), list), str(picked)[:300])
        typed = browse(native(films))
        folders = ["Heat (1995)", "Kill Bill"] + (["Test Card (2001)"] if converts else []) + ["Брат (1997)"]
        check("a folder typed the Windows way is understood, and answered the one way",
              typed.get("path") == text(films) and typed.get("parent") == text(tmp) and typed.get("dirs") == folders, str(typed)[:400])
        check("a folder of films is taken for one", typed.get("kind") == "movies", str(typed.get("kind")))
        other = browse(drive.lower() + text(films)[2:] + "/Kill Bill/..")
        check("however a folder is spelled, it is the same folder", other.get("path") == text(films) and other.get("parent") == text(tmp), str(other)[:300])
        inside = browse(text(films) + "/Kill Bill")
        check("a folder with films in it says how many", inside.get("media_files") == 2 and inside.get("parent") == text(films), str(inside)[:300])
        missing = browse(native(os.path.join(tmp, "no such folder")))
        check("a folder that is not there is refused", missing.get("http_error") == 400, str(missing)[:200])
        relative = browse("Films")
        check("and so is one that says no drive", relative.get("http_error") == 400, str(relative)[:200])

    def library():
        r = call("POST", "/libraries", {"name": "Nope", "kind": "movies", "paths": [native(os.path.join(tmp, "no such folder"))]})
        check("a folder that is not there is refused with the reason", r.get("http_error") == 400 and "does not exist" in r["body"], str(r)[:200])
        made = call("POST", "/libraries", {"name": "Films", "kind": "movies", "paths": [native(films) + "\\"]})
        check("a library is made of a folder typed the Windows way", "http_error" not in made, str(made)[:300])
        libs = []
        for _ in range(900):
            libs = get("/libraries")["libraries"]
            if libs and all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        check("and keeps it the one way a path is written", [l["paths"] for l in libs if l["kind"] == "movies"] == [[text(films)]], str([(l["name"], l["paths"]) for l in libs]))
        again = call("PUT", f'/libraries/{libs[0]["id"]}', {"name": "Films", "kind": "movies", "paths": [text(films).lower().replace("/", "\\")]}) if libs else {}
        check("the same folder in other letters is still that folder",
              "http_error" not in again and [l["paths"] for l in get("/libraries")["libraries"] if l["kind"] == "movies"] == [[text(films)]], str(again)[:300])
        movies.update({m["title"]: m for m in get("/items?kind=movie")["items"]})
        years = {"Heat": 1995, "Брат": 1997, "Kill Bill Vol. 1": 2003, "Kill Bill Vol. 2": 2004}
        if converts:
            years["Test Card"] = 2001
        check("its films are found by their names, in any alphabet", set(movies) == set(years), str(sorted(movies)))
        check("with their years", {t: m.get("year") for t, m in movies.items()} == years, str({t: m.get("year") for t, m in movies.items()}))
        for title, name in (("Heat", "Heat (1995)/Heat (1995).mkv"), ("Брат", "Брат (1997)/Брат (1997).mkv")):
            if title not in movies:
                continue
            file = get(f'/items/{movies[title]["id"]}')["files"][0]
            check(f"{title}: its file is kept by the one way a path is written", file.get("path") == f"{text(films)}/{name}", str(file.get("path")))
            st, hd, body = call("GET", f'/files/{file["id"]}/stream', headers={"Range": "bytes=3-102"}, raw=True)
            check(f"{title}: plays as it is, from where the player asks", st == 206 and body == on_disk(name)[3:103] and hd["Content-Type"] == "video/x-matroska",
                  f'{st} {hd["Content-Type"]} {len(body)} bytes')
        series = get("/collections").get("collections", [])
        check("films kept in one folder are a series", [(c["name"], c["count"]) for c in series] == [("Kill Bill", 2)], str(series)[:300])
        where = get("/ops").get("disks") if isinstance(get("/ops"), dict) else None
        if where is not None:
            check("the disks page names folders the same way", all(plain(d.get("path")) for d in where), str(where)[:300])

    def installing():
        """`kinoteka install` and what goes with it, in folders of this test's own."""
        app, kept = os.path.join(tmp, "Programs", "Kinoteka"), os.path.join(tmp, "its data")  # a space, as in "Program Files"
        installed, starter, settings = (os.path.join(app, name) for name in ("kinoteka.exe", "kinotekaw.exe", "kinoteka.env"))
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            its = s.getsockname()[1]
        said = os.path.join(tmp, "said.txt")

        def run(program, *words, piped=False):
            """A program to its end: how it ended, and what it printed. Into a file: under Wine a pipe is held open
            by Wine's own programs for as long as the server runs. `piped` reads through a pipe all the same."""
            line = ([args.wine] if args.wine else []) + [program, *words]
            if piped:
                p = subprocess.Popen(line, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                try:
                    printed = p.communicate(timeout=180)[0]
                    return p.returncode, printed.decode("utf-8", "replace")
                except subprocess.TimeoutExpired:
                    p.kill()
                    return None, "its output did not end: something that is still running holds it open"
            with open(said, "wb") as out:
                p = subprocess.run(line, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, timeout=300)
            return p.returncode, open(said, encoding="utf-8", errors="replace").read()

        def answers():
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{its}/api/v1/ping", timeout=5) as r:
                    return json.loads(r.read()).get("product") == "kinoteka"
            except (OSError, ValueError):
                return False

        def until(holds, seconds=30):
            for _ in range(seconds * 5):
                if holds():
                    return True
                time.sleep(0.2)
            return False

        def at_sign_in():
            """What Windows starts for this user at sign-in under Kinoteka's name; nothing is ''."""
            rc, out = run("reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Kinoteka")
            found = re.search(r"Kinoteka\s+REG_SZ\s+(.*)", out)
            return found.group(1).strip() if rc == 0 and found else ""

        def differing(a, b):
            """How many bytes of two files differ; -1 where their lengths do."""
            if os.path.getsize(a) != os.path.getsize(b):
                return -1
            n = 0
            with open(a, "rb") as fa, open(b, "rb") as fb:
                while True:
                    x, y = fa.read(1 << 20), fb.read(1 << 20)
                    if not x:
                        return n
                    if x != y:
                        n += sum(1 for i, j in zip(x, y) if i != j)

        before = at_sign_in()
        if before:
            check("Kinoteka is not installed for this user, so that installing it here takes nobody's server away", False,
                  f"Windows starts {before} at sign-in: this part is for a machine made for tests")
            return
        try:
            rc, out = run(binary, "--data", native(kept), "--bind", f"127.0.0.1:{its}", "install", "--prefix", native(app), "--dry-run")
            check("install --dry-run says what it would do and does none of it",
                  rc == 0 and "dry run" in out and out.count("would: ") >= 5 and "kinotekaw.exe" in out and f"KINOTEKA_BIND=127.0.0.1:{its}" in out
                  and not os.path.exists(app) and not os.path.exists(kept) and at_sign_in() == "", out[-600:])

            # On Windows itself what it prints is read through a pipe, which ends only when nothing holds it any more:
            # the server it started must have taken nothing of the installer's along.
            rc, out = run(binary, "--data", native(kept), "--bind", f"127.0.0.1:{its}", "install", "--prefix", native(app), piped=not args.wine)
            check("install puts the program in a folder of the user's and starts it; what it says can be read to its end",
                  rc == 0 and f"Kinoteka is running: http://127.0.0.1:{its}" in out and "error" not in out.lower(), out[-900:])
            check("the program, its settings, and beside them the copy that Windows starts",
                  sorted(os.listdir(app)) == ["kinoteka.env", "kinoteka.exe", "kinotekaw.exe"], str(os.listdir(app) if os.path.isdir(app) else None))
            check("that copy is the same program but for the one byte that says it wants no console",
                  differing(installed, binary) == 0 and differing(starter, installed) == 1, f"{differing(installed, binary)} and {differing(starter, installed)} bytes differ")
            check("Windows is told to start that copy whenever the user signs in", at_sign_in() == f'"{native(starter)}"', at_sign_in())
            check("the server answers, started with no window by that copy", answers())
            info = json.loads(urllib.request.urlopen(f"http://127.0.0.1:{its}/api/v1/system/info", timeout=10).read()) if answers() else {}
            check("it keeps its data where the settings say, in a folder with a space in its name", info.get("data_dir") == text(kept), str(info.get("data_dir")))
            log_file = os.path.join(kept, "kinoteka.log")
            told = open(log_file, encoding="utf-8", errors="replace").read() if os.path.exists(log_file) else ""
            check("what it says is in a file in its data folder, since it has no window to say it in, and in plain letters",
                  f"is listening on http://127.0.0.1:{its}" in told and "\x1b" not in told, told[-400:] or "no kinoteka.log")
            if os.name == "nt":
                window = subprocess.run(["powershell", "-NoProfile", "-Command", "(Get-Process kinoteka -ErrorAction SilentlyContinue | ForEach-Object { $_.MainWindowHandle }) -join ' '"],
                                        capture_output=True, text=True, timeout=120).stdout.strip()
                print(f"        (the windows of the programs named kinoteka, 0 meaning none: {window or 'not told'})", flush=True)

            rc, out = run(installed, "start")
            check("started again while it runs, it says so and starts no second one", rc == 0 and "running already" in out, out[-300:])
            rc, out = run(installed, "stop")
            gone = until(lambda: not answers(), 10)
            told = open(log_file, encoding="utf-8", errors="replace").read() if os.path.exists(log_file) else ""
            check("stop: the server is asked, and stops by itself as it does at Ctrl-C",
                  rc == 0 and "has stopped" in out and gone and any(line.endswith("stopping") for line in told.splitlines()[-3:]), out[-300:] + told[-300:])
            rc, out = run(installed, "stop")
            check("stopped once more, there is nothing to stop", rc == 0 and "was not running" in out, out[-300:])
            rc, out = run(installed, "start")
            check("start: it runs again, where it ran before", rc == 0 and f"http://127.0.0.1:{its}" in out and answers(), out[-600:])
            rc, out = run(installed, "user", "list")
            check("a command of the installed program finds the installed server's data by itself", rc == 0 and "No accounts yet" in out, out[-300:])

            rc, out = run(binary, "install", "--prefix", native(app))
            check("installed again over a server that runs: that one is stopped, the settings stay, and it runs again where they say",
                  rc == 0 and "stopped the server that was running" in out and "kept your settings" in out
                  and f"Kinoteka is running: http://127.0.0.1:{its}" in out and answers(), out[-900:])

            # Uninstalled by the installed program itself, as its user would: Windows removes no program that runs.
            rc, out = run(installed, "uninstall")
            moved = re.search(r"was moved to (.+?\.exe), where", out)
            check("uninstall, by the installed program: the server stops, Windows starts it no more, and the program is out of its folder",
                  rc == 0 and until(lambda: not answers(), 10) and at_sign_in() == "" and os.listdir(app) == ["kinoteka.env"] and moved is not None,
                  out[-900:] + str(os.listdir(app) if os.path.isdir(app) else None))
            check("the library's data and the settings are kept", os.path.exists(os.path.join(kept, "kinoteka.db")) and os.path.exists(settings),
                  str(os.listdir(kept) if os.path.isdir(kept) else None))
            if moved:
                run("cmd", "/c", "del", "/f", "/q", moved.group(1))
            rc, out = run(binary, "uninstall", "--prefix", native(app))
            check("uninstalled once more, nothing is left to take away, and it says so", rc == 0 and "is not installed in" in out and at_sign_in() == "", out[-300:])
            told = open(log_file, encoding="utf-8", errors="replace").read() if os.path.exists(log_file) else ""
            check("nothing went wrong that the installed server wrote down", " ERROR " not in told and "panicked" not in told, told[-600:])
        finally:
            # Whatever happened above: no server of this test's stays, and Windows starts none.
            if at_sign_in() or answers():
                run(binary, "uninstall", "--prefix", native(app))

    def nothing_converting():
        """Whether no conversion is going on: no folder of one, and (on Windows itself) no ffmpeg."""
        folder = os.path.join(data, "cache", "transcode")
        left = os.listdir(folder) if os.path.isdir(folder) else []
        running = ""
        if os.name == "nt":
            running = subprocess.run(["tasklist", "/FI", "IMAGENAME eq ffmpeg.exe", "/FO", "CSV", "/NH"], capture_output=True, text=True, timeout=60).stdout
        return (not left and "ffmpeg.exe" not in running.lower()), f"folders {left}, tasks {running.strip()[:200]!r}"

    def gone(sid):
        """A stopped conversion: its list is not there any more, and soon nothing of it is left."""
        answer = call("GET", f"/hls/{sid}/index.m3u8", raw=True)[0]
        for _ in range(50):
            clean, what = nothing_converting()
            if clean:
                break
            time.sleep(0.2)
        return answer == 404 and clean, f"the list answers {answer}; {what}"

    def with_ffmpeg():
        tools = get("/system/info").get("tools") or {}
        check("the server found ffmpeg and ffprobe, and an encoder for H.264",
              bool(tools.get("ffmpeg")) and tools.get("ffprobe") is True and tools.get("libx264") is True, str(tools)[:400])
        check("this ffmpeg cut the server's small film as planned, so a picture can be passed on untouched", tools.get("remux") is True, str(tools)[:400])
        card = get(f'/items/{movies["Test Card"]["id"]}')
        file = card["files"][0]
        video = file.get("video") or {}
        check("a film is analysed: its length, picture and sound",
              abs((file.get("duration") or 0) - 20) < 0.6 and file.get("container") and video.get("codec") == "h264"
              and (video.get("width"), video.get("height")) == (640, 360) and [a.get("language") for a in file.get("audio", [])] == ["en"],
              str({k: file.get(k) for k in ("duration", "container", "video", "audio")})[:400])
        subs = file.get("subtitles", [])
        check("subtitles beside the film and inside it are listed", [s["id"][0] for s in subs] == ["s", "e"], str(subs)[:300])
        for s in subs:
            st, hd, vtt = call("GET", s["url"].removeprefix("/api/v1"), raw=True)
            words = "Это только проверка." if s["id"].startswith("s") else "This is only a test."
            check(("Windows-1251 subtitles beside the film" if s["id"].startswith("s") else "subtitles inside the film") + " become WebVTT",
                  st == 200 and vtt.startswith(b"WEBVTT") and words in vtt.decode(errors="replace"), f"{st} {vtt[:160]!r}")
        extras = card.get("extras", [])
        check("the trailer in the film's folder is its extra", [e.get("extra_type") for e in extras] == ["trailer"], str(extras)[:300])
        if extras:
            st, hd, still = call("GET", f'/files/{extras[0]["id"]}/frame?w=320', raw=True)
            check("a picture is cut from the trailer", st == 200 and still[:2] == b"\xff\xd8" and len(still) > 500, f"{st} {len(still)} bytes {hd.get('Content-Type')}")

        # A film whose picture a browser plays and whose sound it does not: the picture is passed on, the sound converted.
        p = call("POST", f'/files/{file["id"]}/playback', {"caps": WEB})
        tc = p.get("transcode") or {}
        check("a film with sound a browser cannot play goes out with its picture untouched",
              p.get("method") == "hls" and tc.get("copy") is True and tc.get("audio_copy") is False, str(p)[:400])
        sid = p.get("session")
        st, hd, listing = call("GET", f"/hls/{sid}/index.m3u8", raw=True)
        pieces = [line for line in listing.decode(errors="replace").splitlines() if line.startswith("seg-")]
        check("its list names the film's pieces, to the end", st == 200 and len(pieces) >= 3 and listing.decode(errors="replace").rstrip().endswith("#EXT-X-ENDLIST"), f"{st} {listing[:200]!r}")
        st, hd, seg = call("GET", f"/hls/{sid}/seg-0.ts", raw=True)
        check("its first piece comes, a transport stream", st == 200 and seg[:1] == b"G" and len(seg) > 5000, f"{st} {len(seg)} bytes")
        if pieces:
            st, hd, seg = call("GET", f"/hls/{sid}/seg-{len(pieces) - 1}.ts", raw=True)
            check("and its last", st == 200 and seg[:1] == b"G" and len(seg) > 1000, f"{st} {len(seg)} bytes")
        call("DELETE", f"/hls/{sid}")
        ok, what = gone(sid)
        check("closed, it leaves nothing behind", ok, what)

        # A film converted whole, from its middle, and one whose name is not ASCII.
        brat = get(f'/items/{movies["Брат"]["id"]}')["files"][0]
        p = call("POST", f'/files/{brat["id"]}/playback', {"caps": WEB, "force_transcode": True, "start": 9})
        tc = p.get("transcode") or {}
        check("a film is converted when asked", p.get("method") == "hls" and tc.get("copy") is not True and (tc.get("width"), tc.get("height")) == (640, 360), str(p)[:400])
        sid = p.get("session")
        st, hd, listing = call("GET", f"/hls/{sid}/index.m3u8", raw=True)
        pieces = [line for line in listing.decode(errors="replace").splitlines() if line.startswith("seg-")]
        check("its list names the pieces of the whole film", st == 200 and len(pieces) >= 2, f"{st} {listing[:200]!r}")
        if pieces:
            st, hd, seg = call("GET", f"/hls/{sid}/seg-{len(pieces) - 1}.ts", raw=True)
            check("the piece at its end comes", st == 200 and seg[:1] == b"G" and len(seg) > 1000, f"{st} {len(seg)} bytes")
            # Back to the start: the conversion that began in the middle is stopped and another begun.
            st, hd, seg = call("GET", f"/hls/{sid}/seg-0.ts", raw=True)
            check("and the first one, for which the conversion starts over", st == 200 and seg[:1] == b"G" and len(seg) > 1000, f"{st} {len(seg)} bytes")
        call("DELETE", f"/hls/{sid}")
        ok, what = gone(sid)
        check("closed, it too leaves nothing behind", ok, what)
        # A conversion left alone in mid-run, then closed: ffmpeg is still at work when it is told to go.
        p = call("POST", f'/files/{file["id"]}/playback', {"caps": WEB, "force_transcode": True})
        sid = p.get("session")
        st, hd, seg = call("GET", f"/hls/{sid}/seg-0.ts", raw=True)
        call("DELETE", f"/hls/{sid}")
        ok, what = gone(sid)
        check("a conversion closed in mid-run is stopped", st == 200 and ok, f"{st}; {what}")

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

        part("It starts", starts)
        part("Choosing a folder", choosing)
        part("A library", library)
        if converts:
            part("With ffmpeg", with_ffmpeg)

        print("Stopping", flush=True)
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
        if converts and os.name == "nt":
            time.sleep(1)
            ok, what = nothing_converting()
            check("and no ffmpeg outlives the server", ok, what)
        if args.install:
            part("Installed for the user", installing)
    finally:
        if server is not None:
            server.kill()
        if failures and os.path.exists(log_path):
            print("--- what the server said")
            print(re.sub(r"\x1b\[[0-9;]*m", "", open(log_path, encoding="utf-8", errors="replace").read())[-8000:])
        shutil.rmtree(tmp, ignore_errors=True)

    print(f"\n{checks - len(failures)} of {checks} checks passed")
    if failures:
        print("Failed:\n  " + "\n  ".join(failures))
        sys.exit(1)


if __name__ == "__main__":
    main()
