#!/usr/bin/env python3
"""How the server fares on a small computer: its start, a scan of a large library, what it costs while nobody
uses it, and how fast its pages answer, all on as few cores as asked for (one by default).

    python3 scripts/small-cpu.py --binary target/release/kinoteka
    python3 scripts/small-cpu.py --binary target/release/kinoteka --cpus 1 --films 2000 --shows 40 --idle 60

After the scan the library is given what a fetch from TMDB would give it (an id, a story and a rating for every
film, a cast and a director from a pool of people, studios, genres, and a series for every four films), and the
server is started again on it; --plain leaves it as a scan finds it.

Needs ffmpeg and ffprobe (the films are copies of one tiny film) and, to keep the server to the cores asked for,
taskset (util-linux). Prints a table; with --json, also writes what it measured to that file.
"""
import argparse, json, os, shutil, socket, statistics, subprocess, sys, tempfile, time, urllib.error, urllib.request

ap = argparse.ArgumentParser()
ap.add_argument("--binary", required=True)
ap.add_argument("--cpus", type=int, default=1, help="cores the server may use (taskset)")
ap.add_argument("--films", type=int, default=2000)
ap.add_argument("--shows", type=int, default=40, help="shows of 3 seasons of 10 episodes")
ap.add_argument("--posters", type=int, default=200, help="films with a poster.jpg beside them")
ap.add_argument("--idle", type=int, default=60, help="seconds to watch it while nobody uses it")
ap.add_argument("--keep", help="a folder to keep the media and data in (made once, reused)")
ap.add_argument("--json", help="write the numbers to this file")
ap.add_argument("--plain", action="store_true", help="leave the films as a scan finds them, with nothing fetched")
args = ap.parse_args()

TICK = os.sysconf("SC_CLK_TCK")
root = args.keep or tempfile.mkdtemp(prefix="small-cpu-")
media, data = os.path.join(root, "media"), os.path.join(root, "data")
shutil.rmtree(data, ignore_errors=True)


def make_media():
    stamp = os.path.join(media, f".made-{args.films}-{args.shows}-{args.posters}")
    if os.path.exists(stamp):
        return
    shutil.rmtree(media, ignore_errors=True)
    os.makedirs(media)
    film = os.path.join(root, "tiny.mkv")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=128x72:rate=24", "-f", "lavfi", "-i", "sine",
                    "-t", "2", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "32k", film], check=True)
    poster = os.path.join(root, "poster.jpg")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1000x1500", "-frames:v", "1", "-q:v", "3", poster], check=True)
    for n in range(args.films):
        year = 1950 + n % 75
        folder = os.path.join(media, "Films", f"Film {n:04d} ({year})")
        os.makedirs(folder)
        shutil.copyfile(film, os.path.join(folder, f"Film {n:04d} ({year}).mkv"))
        if n < args.posters:
            shutil.copyfile(poster, os.path.join(folder, "poster.jpg"))
    for s in range(args.shows):
        for season in (1, 2, 3):
            folder = os.path.join(media, "Shows", f"Show {s:02d}", f"Season {season}")
            os.makedirs(folder)
            for e in range(1, 11):
                shutil.copyfile(film, os.path.join(folder, f"Show {s:02d} - S{season:02d}E{e:02d}.mkv"))
    open(stamp, "w").close()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self):
        self.port = free_port()
        cmd = [args.binary, "--data", data, "--bind", f"127.0.0.1:{self.port}", "--offline"]
        if shutil.which("taskset"):
            cmd = ["taskset", "-c", ",".join(str(c) for c in range(args.cpus))] + cmd
        self.log = open(os.path.join(root, "server.log"), "w")
        self.started = time.time()
        self.proc = subprocess.Popen(cmd, stdout=self.log, stderr=subprocess.STDOUT)
        self.base = f"http://127.0.0.1:{self.port}/api/v1"

    def call(self, method, path, body=None, raw=False, timeout=120):
        req = urllib.request.Request(self.base + path, method=method, data=json.dumps(body).encode() if body is not None else None,
                                     headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=timeout) as r:
            b = r.read()
            return b if raw else json.loads(b or b"{}")

    def pid(self):
        # Under taskset the server is the process taskset became.
        return self.proc.pid

    def stat(self):
        """CPU seconds of the server and of what it waited for (ffprobe, ffmpeg), its memory, threads and wakeups."""
        pid = self.pid()
        f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        utime, stime, cutime, cstime = (int(x) / TICK for x in (f[11], f[12], f[13], f[14]))
        status = dict(line.split(":", 1) for line in open(f"/proc/{pid}/status") if ":" in line)
        switches = 0
        for task in os.listdir(f"/proc/{pid}/task"):
            try:
                for line in open(f"/proc/{pid}/task/{task}/status"):
                    if line.startswith(("voluntary_ctxt_switches", "nonvoluntary_ctxt_switches")):
                        switches += int(line.split()[1])
            except FileNotFoundError:
                pass
        return {"cpu": utime + stime, "children": cutime + cstime, "rss_mb": int(status["VmRSS"].split()[0]) / 1024,
                "threads": int(status["Threads"]), "switches": switches}

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def enrich(db):
    """Give the scanned films what a fetch from TMDB would: an id, a story, a score, a rating, a cast and a director
    from a pool of people, studios, genres, and a series for every four films (as TMDB's collections)."""
    import random, sqlite3
    rnd = random.Random(7)
    c = sqlite3.connect(db)
    films = [r[0] for r in c.execute("SELECT id FROM items WHERE kind='movie' ORDER BY id")]
    people = 800
    c.executemany("INSERT INTO people(id, name, tmdb_id, popularity) VALUES(?, ?, ?, ?)",
                  [(n + 1, f"Person {n:03d}", 500000 + n, rnd.random() * 50) for n in range(people)])
    genres = ["Drama", "Comedy", "Action", "Thriller", "Crime", "Romance", "Science Fiction", "Horror", "Family", "Animation",
              "Adventure", "Fantasy", "Mystery", "War", "History"]
    for n, film in enumerate(films):
        c.execute("UPDATE items SET tmdb_id=?, meta_lang='en', overview=?, tagline=?, rating=?, content_rating=? WHERE id=?",
                  (100000 + n, "A film about many things, told well. " * 4, "Every film has a line.", round(4 + rnd.random() * 5, 1),
                   rnd.choice(["G", "PG", "PG-13", "R"]), film))
        cast = rnd.sample(range(1, people + 1), 9)
        c.executemany("INSERT INTO credits(item_id, person_id, role, character, ord) VALUES(?, ?, ?, ?, ?)",
                      [(film, p, "actor", f"Role {k}", k) for k, p in enumerate(cast[:8])] + [(film, cast[8], "director", None, 0)])
        c.executemany("INSERT INTO companies(item_id, name, ord, tmdb_id) VALUES(?, ?, ?, ?)",
                      [(film, f"Studio {s:02d}", k, 900 + s) for k, s in enumerate(rnd.sample(range(60), 2))])
        c.executemany("INSERT INTO genres(item_id, name) VALUES(?, ?)", [(film, g) for g in rnd.sample(genres, 2)])
    for k in range(0, len(films) - 3, 4):
        cur = c.execute("INSERT INTO collections(name, auto, created_at, kind, tmdb_id) VALUES(?, 1, 0, 'series', ?)",
                        (f"Series {k // 4:03d} Collection", 700000 + k))
        c.executemany("INSERT INTO collection_items(collection_id, item_id, source, ord) VALUES(?, ?, 'tmdb', ?)",
                      [(cur.lastrowid, films[k + j], j) for j in range(4)])
    c.commit()
    c.close()
    return len(films)


def timed(server, path, n=15, raw=False):
    times, size = [], 0
    for k in range(n):
        t = time.perf_counter()
        try:
            body = server.call("GET", path, raw=True)
        except urllib.error.HTTPError as e:
            return {"error": f"{e.code} from {path}"}
        times.append((time.perf_counter() - t) * 1000)
        size = len(body)
        if k == 0 and times[0] > 5000:
            break  # one slow answer is enough to know; fifteen would take minutes
    times.sort()
    return {"median_ms": round(statistics.median(times), 1), "p90_ms": round(times[max(int(len(times) * 0.9) - 1, 0)], 1),
            "first_ms": None, "kb": round(size / 1024, 1)}


def main():
    t = time.time()
    make_media()
    print(f"media: {args.films} films ({args.posters} with posters), {args.shows * 30} episodes in {root} ({time.time() - t:.0f} s to make)")
    out = {"cpus": args.cpus, "films": args.films, "episodes": args.shows * 30}
    server = Server()
    try:
        for _ in range(600):
            try:
                server.call("GET", "/ping", timeout=2)
                break
            except Exception:
                time.sleep(0.05)
        out["start_s"] = round(time.time() - server.started, 2)
        settle = server.stat()
        out["start_rss_mb"], out["start_threads"] = round(settle["rss_mb"], 1), settle["threads"]
        server.call("PUT", "/settings", {"libraries.find_shows": False})
        before = server.stat()
        t = time.time()
        server.call("POST", "/libraries", {"name": "Films", "kind": "movies", "paths": [os.path.join(media, "Films")]})
        server.call("POST", "/libraries", {"name": "Shows", "kind": "shows", "paths": [os.path.join(media, "Shows")]})
        time.sleep(1)
        while True:
            libs = server.call("GET", "/libraries")["libraries"]
            if libs and all(lib["scanned_at"] and not (lib["scan"] or {}).get("running") for lib in libs):
                break
            time.sleep(0.5)
        after = server.stat()
        out["scan_s"] = round(time.time() - t, 1)
        out["scan_cpu_s"] = round(after["cpu"] - before["cpu"], 1)
        out["scan_tools_cpu_s"] = round(after["children"] - before["children"], 1)
        if not args.plain:
            # As if every film had been fetched: the server is stopped, given the details, and started again.
            server.stop()
            enrich(os.path.join(data, "kinoteka.db"))
            server = Server()
            for _ in range(600):
                try:
                    server.call("GET", "/ping", timeout=2)
                    break
                except Exception:
                    time.sleep(0.05)
            out["restart_s"] = round(time.time() - server.started, 2)
        # Let what a scan starts afterwards (collections, pictures) finish, then watch it with nobody using it.
        time.sleep(10)
        a = server.stat()
        time.sleep(args.idle)
        b = server.stat()
        out["idle_cpu_pct"] = round((b["cpu"] - a["cpu"]) / args.idle * 100, 3)
        out["idle_wakeups_per_s"] = round((b["switches"] - a["switches"]) / args.idle, 2)
        out["idle_rss_mb"], out["idle_threads"] = round(b["rss_mb"], 1), b["threads"]
        films = server.call("GET", "/items?kind=movie&limit=1&sort=title")["items"]
        film = films[0]["id"]
        shows = server.call("GET", "/items?kind=show&limit=1")["items"]
        pages = {
            "home": "/home",
            "films, a page of 60": "/items?kind=movie&limit=60&sort=title&group=series",
            "films, a page of 60 by year": "/items?kind=movie&limit=60&sort=year&order=desc&group=series",
            "films, 500 at once": "/items?kind=movie&limit=500&sort=title",
            "a film's page": f"/items/{film}",
            "collections": "/collections",
            "search": "/items?kind=movie&q=Film%2012&limit=60",
            "libraries": "/libraries",
        }
        if shows:
            pages["a show's page"] = f"/items/{shows[0]['id']}"
        if not args.plain:
            pages["a person's page"] = "/people/12"
            series = server.call("GET", "/collections").get("collections") or []
            if series:
                pages["a series' page"] = f"/collections/{series[0]['id']}"
            pages["genres"] = "/genres"
            pages["search by actor"] = "/items?kind=movie&q=%40actor%20Person%20012&limit=60"
            pages["actors while typing"] = "/search/suggest?field=actor&q=Pers&kind=movie"
        out["pages"] = {name: timed(server, path) for name, path in pages.items()}
        # A poster resized for a card: the first time it is made, then it is kept.
        posters = [i for i in server.call("GET", "/items?kind=movie&limit=500&sort=title")["items"] if (i.get("images") or {}).get("poster")]
        if posters:
            sized = []
            for item in posters[:10]:
                url = item["images"]["poster"].replace("/api/v1", "")
                sep = "&" if "?" in url else "?"
                t = time.perf_counter()
                server.call("GET", f"{url}{sep}w=320", raw=True)
                sized.append((time.perf_counter() - t) * 1000)
            url = posters[0]["images"]["poster"].replace("/api/v1", "")
            sep = "&" if "?" in url else "?"
            out["poster_first_ms"] = round(statistics.median(sized), 1)
            out["pages"]["a poster at 320, kept"] = timed(server, f"{url}{sep}w=320")
        out["after_rss_mb"] = round(server.stat()["rss_mb"], 1)
    finally:
        server.stop()
    print(f"\non {args.cpus} core(s):")
    for key in ("start_s", "start_rss_mb", "start_threads", "restart_s", "scan_s", "scan_cpu_s", "scan_tools_cpu_s", "idle_cpu_pct",
                "idle_wakeups_per_s", "idle_rss_mb", "idle_threads", "poster_first_ms", "after_rss_mb"):
        if key in out:
            print(f"  {key:<22} {out[key]}")
    print(f"  {'page':<30} {'median ms':>10} {'p90 ms':>8} {'KB':>8}")
    for name, m in out.get("pages", {}).items():
        if "error" in m:
            print(f"  {name:<30} {m['error']}")
        else:
            print(f"  {name:<30} {m['median_ms']:>10} {m['p90_ms']:>8} {m['kb']:>8}")
    if args.json:
        json.dump(out, open(args.json, "w"), indent=1)


main()
