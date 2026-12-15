#!/usr/bin/env python3
"""Runs a built Kinoteka image the way a user would, and checks what only a
real container can show: that the server makes its own data folder and gives
up root, finds the media that was mounted, plays it with the image's own
ffmpeg, and comes back after a restart.

    scripts/test-image.py IMAGE        e.g. kinoteka:test, or ghcr.io/roman-shuhov/kinoteka:latest

Needs Docker and Python 3, nothing else: even the sample films are made with
the ffmpeg inside the image. Removes its containers and files when done.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

WEB = {"containers": ["mp4", "webm"], "video": ["h264", "vp8", "vp9"], "audio": ["aac", "mp3", "opus", "vorbis"]}
failures = []
checks = 0
port = 0


def check(name, condition, detail=""):
    global checks
    checks += 1
    if condition:
        print(f"  ok    {name}")
    else:
        failures.append(name)
        print(f"  FAIL  {name}  {detail}")


def docker(*args, check_rc=True, stdin=None, timeout=300):
    done = subprocess.run(["docker", *args], capture_output=True, text=True, input=stdin, timeout=timeout)
    if check_rc and done.returncode != 0:
        raise RuntimeError(f"docker {' '.join(args[:3])}… failed: {done.stderr.strip()[-600:]}")
    return done


def call(method, path, body=None, raw=False, timeout=60):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(f"http://127.0.0.1:{port}/api/v1{path}", data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            payload = r.read()
            return (r.status, r.headers, payload) if raw else (json.loads(payload) if payload else {})
    except urllib.error.HTTPError as e:
        payload = e.read()
        return (e.code, e.headers, payload) if raw else {"http_error": e.code, "body": payload.decode(errors="replace")}


def get(path):
    return call("GET", path)


def wait_for_server(name, seconds=60):
    for _ in range(seconds * 5):
        try:
            if get("/ping").get("product") == "kinoteka":
                return True
        except Exception:
            pass
        time.sleep(0.2)
    print(docker("logs", "--tail", "40", name, check_rc=False).stdout[-3000:])
    return False


def identity(name):
    """Who process 1 of the container runs as."""
    status = docker("exec", name, "cat", "/proc/1/status").stdout
    return {line.split()[0].rstrip(":"): line.split()[1:] for line in status.splitlines() if line.startswith(("Uid:", "Gid:", "NoNewPrivs:"))}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def main():
    global port
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image")
    ap.add_argument("--keep", action="store_true", help="leave the containers and files in place afterwards")
    args = ap.parse_args()
    image = args.image
    work = tempfile.mkdtemp(prefix="kinoteka-image-")
    media = os.path.join(work, "media")
    names = [f"kinoteka-test-{os.getpid()}-{n}" for n in ("main", "user", "volume")]
    main_name, user_name, volume_name = names
    try:
        print("Sample media, made with the image's own ffmpeg")
        for folder in ("kino/Night Train (2021)", "tele/Harbour/Season 1", "trip"):
            os.makedirs(os.path.join(media, folder))

        def ffmpeg(*a):
            docker("run", "--rm", "--entrypoint", "ffmpeg", "-v", f"{media}:/out", image, "-v", "error", "-y", *a)

        # HEVC with AC-3 sound: nothing a browser plays as it is, so playing it needs a real transcode.
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=8", "-f", "lavfi", "-i", "sine=frequency=440:duration=8",
               "-c:v", "libx265", "-pix_fmt", "yuv420p", "-c:a", "ac3", "-shortest", "/out/kino/Night Train (2021)/Night Train (2021).mkv")
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=4", "-f", "lavfi", "-i", "sine=frequency=330:duration=4",
               "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", "/out/tele/Harbour/Season 1/Harbour.S01E01.mkv")
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=1280x720", "-frames:v", "1", "/out/trip/IMG_0001.jpg")
        ffmpeg("-f", "lavfi", "-i", "smptebars=size=1280x720", "-frames:v", "1", "/out/trip/IMG_0002.jpg")
        made = sorted(os.path.relpath(os.path.join(d, f), media) for d, _, fs in os.walk(media) for f in fs)
        check("ffmpeg in the image encodes H.264, HEVC, AAC, AC-3 and JPEG", len(made) == 4, str(made))

        print("First start: a data folder that does not exist yet")
        port = free_port()
        data = os.path.join(work, "data")
        docker("run", "-d", "--name", main_name, "--network", "host", "-e", f"KINOTEKA_BIND=127.0.0.1:{port}",
               "-v", f"{data}:/data", "-v", f"{media}:/media:ro", image)
        if not wait_for_server(main_name):
            check("the container starts and answers", False, "no answer; its last lines are above")
            return
        ping = get("/ping")
        check("the container starts and answers", ping.get("product") == "kinoteka", str(ping))
        print(f"        Kinoteka {ping.get('version')}")
        who = identity(main_name)
        check("the server gave up root: it runs as user 1000 and can never get privileges back",
              who.get("Uid") == ["1000"] * 4 and who.get("Gid") == ["1000"] * 4 and who.get("NoNewPrivs") == ["1"], str(who))
        owner = os.stat(data)
        check("the data folder Docker created as root now belongs to that user", (owner.st_uid, owner.st_gid) == (1000, 1000), f"{owner.st_uid}:{owner.st_gid}")
        logs = docker("logs", main_name).stdout + docker("logs", main_name).stderr
        check("the log says what it did with the folder", "started as root: gave /data to user 1000" in logs, logs[-400:])
        check("the log tells a new owner how to set it up", "first start: open" in logs and "kinoteka setup" in logs)

        print("Setup")
        state = get("/setup")
        found = [(s["path"], s["kind"]) for s in state.get("suggestions", [])]
        check("the server knows it is in a container and who it runs as", state.get("container") is True and state.get("runs_as") == "kinoteka" and state.get("needed") is True,
              str({k: state.get(k) for k in ("container", "runs_as", "needed")}))
        check("everything mounted under /media is offered, with a guess at what it holds",
              found == [("/media/kino", "movies"), ("/media/tele", "shows"), ("/media/trip", "photos")], str(found))
        wizard = docker("exec", "-i", main_name, "kinoteka", "setup", stdin="y\ny\ny\n\n\n\n\n\n", check_rc=False)
        check("the terminal wizard runs inside the container", wizard.returncode == 0 and "Done." in wizard.stdout, (wizard.stdout + wizard.stderr)[-600:])
        libs = []
        for _ in range(300):
            libs = get("/libraries").get("libraries", [])
            if libs and all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        counts = {l["kind"]: l["item_count"] for l in libs}
        check("the mounted folders were read", counts == {"movies": 1, "shows": 1, "photos": 2}, str(counts))
        check("setup is not asked for again", get("/auth/me").get("setup_needed") is False)

        print("Playing")
        movie = get("/items?kind=movie&limit=10")["items"][0]
        mfile = get(f"/items/{movie['id']}")["files"][0]
        check("ffprobe in the image read the film", movie["title"] == "Night Train" and movie.get("year") == 2021 and 7 <= (mfile.get("duration") or 0) <= 9,
              f"{movie.get('title')} {movie.get('year')} {mfile.get('duration')}")
        st, hd, body = call("GET", f"/files/{mfile['id']}/stream", raw=True)
        check("the file itself is served", st == 200 and len(body) > 10_000, f"{st} {len(body)}")
        play = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB})
        check("HEVC with AC-3 is sent to a browser as HLS", play.get("method") == "hls" and play.get("session"), str(play)[:200])
        if play.get("session"):
            st, hd, playlist = call("GET", f"/hls/{play['session']}/index.m3u8", raw=True)
            st2, hd2, segment = call("GET", f"/hls/{play['session']}/seg-0.ts", raw=True, timeout=120)
            check("ffmpeg in the image transcodes it", st == 200 and b"seg-0.ts" in playlist and st2 == 200 and segment[:1] == b"G" and len(segment) > 20_000,
                  f"{st} {st2} {len(segment)}")
            call("DELETE", f"/hls/{play['session']}")
        # H.264 with AAC in Matroska: a browser plays the picture and the sound, only not the file around them.
        check("ffmpeg in the image cuts a copied picture the way the server plans it", get("/system/info").get("tools", {}).get("remux") is True)
        episode = get("/items?kind=episode&limit=10")["items"][0]
        efile = get(f"/items/{episode['id']}")["files"][0]
        play = call("POST", f"/files/{efile['id']}/playback", {"caps": WEB})
        check("H.264 with AAC keeps its picture and its sound: they are repackaged, not converted",
              play.get("method") == "hls" and play.get("transcode", {}).get("copy") is True and play["transcode"].get("audio_copy") is True, str(play)[:200])
        if play.get("session"):
            st, hd, segment = call("GET", f"/hls/{play['session']}/seg-0.ts", raw=True, timeout=120)
            check("ffmpeg in the image repackages it", st == 200 and segment[:1] == b"G" and len(segment) > 20_000, f"{st} {len(segment)}")
            call("DELETE", f"/hls/{play['session']}")
        photo = get("/items?kind=photo&limit=10")["items"][0]
        st, hd, body = call("GET", f"/items/{photo['id']}/thumb?w=320", raw=True)
        check("photos get thumbnails", st == 200 and (hd.get("Content-Type") or "").startswith("image/") and len(body) > 500, f"{st} {hd.get('Content-Type')} {len(body)}")

        print("What else is in the image")
        tools = docker("exec", main_name, "sh", "-c", "yt-dlp --version && deno --version | head -1 && python3 --version", check_rc=False)
        check("yt-dlp, Deno and Python are there and start", tools.returncode == 0 and len(tools.stdout.split("\n")) >= 3, (tools.stdout + tools.stderr)[-300:])
        listing = docker("exec", main_name, "kinoteka", "user", "list", check_rc=False)
        strays = docker("exec", main_name, "find", "/data", "!", "-user", "1000", check_rc=False).stdout.split()
        check("commands run as root in the container leave no file of root's behind", listing.returncode == 0 and not strays, (listing.stderr[-200:] or "") + str(strays[:5]))

        print("Restart")
        docker("restart", main_name)
        back = wait_for_server(main_name)
        logs = docker("logs", "--tail", "30", main_name)
        check("after a restart the library is still there, and so is the user",
              back and len(get("/libraries").get("libraries", [])) == 3 and identity(main_name).get("Uid") == ["1000"] * 4
              and "now running as user 1000, who owns /data" in logs.stdout + logs.stderr, (logs.stdout + logs.stderr)[-400:])
        if failures:
            # What the server itself said, while the container still exists.
            said = docker("logs", "--tail", "60", main_name, check_rc=False)
            print("--- the server's last lines ---\n" + (said.stdout + said.stderr)[-6000:] + "--- end ---")
        docker("rm", "-f", main_name)

        print("Started with --user")
        data2 = os.path.join(work, "data2")
        os.makedirs(data2)
        docker("run", "--rm", "--entrypoint", "chown", "-v", f"{data2}:/d", image, "1234:1234", "/d")
        port = free_port()
        docker("run", "-d", "--name", user_name, "--user", "1234:1234", "--network", "host", "-e", f"KINOTEKA_BIND=127.0.0.1:{port}", "-v", f"{data2}:/data", image)
        up = wait_for_server(user_name)
        check("the server simply runs as the user it was given", up and identity(user_name).get("Uid") == ["1234"] * 4, str(identity(user_name)) if up else "did not start")
        docker("rm", "-f", user_name)

        print("With a volume instead of a folder")
        port = free_port()
        docker("run", "-d", "--name", volume_name, "--network", "host", "-e", f"KINOTEKA_BIND=127.0.0.1:{port}", image)
        up = wait_for_server(volume_name)
        check("a fresh volume works too, as user 1000", up and identity(volume_name).get("Uid") == ["1000"] * 4 and identity(volume_name).get("Gid") == ["1000"] * 4,
              str(identity(volume_name)) if up else "did not start")
    finally:
        if not args.keep:
            for name in names:
                docker("rm", "-f", "-v", name, check_rc=False)
            # The files belong to users of the container; the container's root removes them.
            docker("run", "--rm", "--entrypoint", "sh", "-v", f"{work}:/w", image, "-c", "rm -rf /w/data /w/data2 /w/media", check_rc=False)
            shutil.rmtree(work, ignore_errors=True)
        else:
            print(f"Kept: containers {', '.join(names)} and the files in {work}")
    print()
    if failures:
        print("Failed: " + "; ".join(failures))
    print(f"{checks - len(failures)} of {checks} checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
