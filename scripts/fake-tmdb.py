#!/usr/bin/env python3
"""A stand-in for TMDB, for trying the release calendar in a browser without a key or the internet.

    python3 scripts/fake-tmdb.py [--port 8398]
    KINOTEKA_TMDB_KEY=stand-in KINOTEKA_TMDB_API=http://127.0.0.1:8398/3 KINOTEKA_TMDB_IMG=http://127.0.0.1:8398/t/p \\
        kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321

It knows three films and two shows of every month there ever was or will be, with a page about each, and nobody
else: no people, no studios, no sets, and its search finds nothing. A film and a show of one month carry the same
numbers, as TMDB's own do now and then. Every month's first film is called Брат and its first show Тестовый сериал,
which scripts/fake-portal.py has, so the calendar finds them Online where that stands in for a provider (the film in
the months of 2023 to 2025 only: the provider's is of 2024, and a film is told by its year too). Its pictures are
plain colours, and every title has a trailer listed but each month's last show. It sorts its titles into TMDB's own
genres, under TMDB's numbers (the films' and the shows' lists differ as TMDB's do), and narrows a stretch to those
`with_genres` names. `/asked` lists what it was asked.

The end-to-end test (scripts/smoke-test.py) has a stand-in of its own, with the titles its checks go by; this one is
for the walkthroughs (scripts/web-walkthrough.py, scripts/tv-walkthrough.py) and for looking at the pages.
Uses only the Python standard library.
"""
import argparse
import http.server
import json
import struct
import urllib.parse
import zlib

FILMS = [("Брат", "Brat", 5, 7.9, 12000), ("The Long Way Round", None, 15, 6.4, 800), ("Night Ferry", None, 25, 0, 0)]
SHOWS = [("Тестовый сериал", "A Test Series", 9, 8.1, 3000), ("Harbour Lights", None, 19, 6.9, 150)]
# Each title's genres, by TMDB's numbers, in the order of the tables above: a drama about crime, a comic adventure
# and a horror mystery; a drama of action and adventure, and a comedy that is a reality show.
GENRES_OF = {"movie": [[18, 80], [12, 35], [27, 9648]], "tv": [[18, 10759], [35, 10764]]}
# TMDB's genres, as it numbers and names them (in English, and in Russian as it writes them: in small letters, mostly).
GENRES = {
    "movie": {28: ("Action", "боевик"), 12: ("Adventure", "приключения"), 16: ("Animation", "мультфильм"), 35: ("Comedy", "комедия"),
              80: ("Crime", "криминал"), 99: ("Documentary", "документальный"), 18: ("Drama", "драма"), 10751: ("Family", "семейный"),
              14: ("Fantasy", "фэнтези"), 36: ("History", "история"), 27: ("Horror", "ужасы"), 10402: ("Music", "музыка"),
              9648: ("Mystery", "детектив"), 10749: ("Romance", "мелодрама"), 878: ("Science Fiction", "фантастика"),
              10770: ("TV Movie", "телевизионный фильм"), 53: ("Thriller", "триллер"), 10752: ("War", "военный"), 37: ("Western", "вестерн")},
    "tv": {10759: ("Action & Adventure", "Боевик и Приключения"), 16: ("Animation", "мультфильм"), 35: ("Comedy", "комедия"),
           80: ("Crime", "криминал"), 99: ("Documentary", "документальный"), 18: ("Drama", "драма"), 10751: ("Family", "семейный"),
           10762: ("Kids", "Детский"), 9648: ("Mystery", "детектив"), 10763: ("News", "Новости"), 10764: ("Reality", "Реалити-шоу"),
           10765: ("Sci-Fi & Fantasy", "НФ и Фэнтези"), 10766: ("Soap", "Мыльная опера"), 10767: ("Talk", "Ток-шоу"),
           10768: ("War & Politics", "Война и Политика"), 37: ("Western", "вестерн")},
}
asked = []


def month_of(day):
    """`2027-03-…` as (2027, 3), or None."""
    try:
        y, m = int(day[:4]), int(day[5:7])
        return (y, m) if 1 <= m <= 12 else None
    except ValueError:
        return None


def months(lo, hi):
    """Every month from the one `lo` is in to the one `hi` is in, a hundred at most."""
    a, b = month_of(lo), month_of(hi)
    out = []
    while a and b and a <= b and len(out) < 100:
        out.append(a)
        a = (a[0] + (a[1] == 12), a[1] % 12 + 1)
    return out


def number(y, m, n):
    """A title's number: its month and its place in it. The film and the show of one place share it."""
    return (y * 100 + m) * 10 + n


def title_of(ident):
    y, m, n = ident // 1000, ident // 10 % 100, ident % 10
    return y, m, n


def listed(kind, y, m, n):
    name, original, day, rating, votes = (FILMS if kind == "movie" else SHOWS)[n]
    date = f"{y:04d}-{m:02d}-{day:02d}"
    title, first = ("title", "release_date") if kind == "movie" else ("name", "first_air_date")
    return {"id": number(y, m, n), title: name, "original_" + title: original or name, first: date, "vote_average": rating, "vote_count": votes,
            "overview": f"What TMDB would say of {original or name}, of {date}.", "poster_path": f"/{kind}-{number(y, m, n)}.png",
            "backdrop_path": f"/{kind}-{number(y, m, n)}-wide.png", "popularity": votes / 10, "genre_ids": GENRES_OF[kind][n]}


def stretch(kind, lo, hi, genres=""):
    """The titles of a stretch, the best known first, and how many TMDB would say it knows. With `genres` (TMDB's
    numbers, `|` between them), those of any of these genres alone."""
    table = FILMS if kind == "movie" else SHOWS
    found = [listed(kind, y, m, n) for y, m in months(lo, hi) for n in range(len(table))]
    first = "release_date" if kind == "movie" else "first_air_date"
    found = [t for t in found if lo <= t[first] <= hi]
    if genres:
        wanted = {int(g) for g in genres.split("|") if g.isdigit()}
        found = [t for t in found if wanted & set(t["genre_ids"])]
    found.sort(key=lambda t: -t["vote_count"])
    return {"page": 1, "total_pages": 1, "total_results": len(found) * 40, "results": found[:40]}


def page_of(kind, ident):
    y, m, n = title_of(ident)
    table = FILMS if kind == "movie" else SHOWS
    if not (1 <= m <= 12 and 0 <= n < len(table)):
        return None
    d = listed(kind, y, m, n)
    d.update({"tagline": "A line of its own.", "genres": [{"id": g, "name": GENRES[kind][g][0]} for g in d.pop("genre_ids")],
              "credits": {"cast": [{"id": 1, "name": "Ada Lindqvist", "character": "Herself", "profile_path": "/face-1.png"},
                                   {"id": 2, "name": "Marek Oleander", "character": "The Other", "profile_path": None}],
                          "crew": [{"id": 3, "name": "Ana Lumen", "job": "Director"}]},
              "videos": {"results": [{"site": "YouTube", "key": "standInAAAA", "type": "Trailer", "name": "Trailer", "official": True,
                                      "size": 1080, "iso_639_1": "en"}]},
              "translations": {"translations": []}, "external_ids": {}, "images": {"backdrops": [], "logos": []}})
    if kind == "movie":
        d.update({"runtime": 104, "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [{"certification": "PG-13"}]}]},
                  "belongs_to_collection": None, "production_companies": []})
    else:
        d.update({"episode_run_time": [47], "number_of_seasons": 2, "number_of_episodes": 16, "created_by": [{"id": 4, "name": "Vera Holm"}],
                  "networks": [{"id": 9, "name": "Northern"}], "content_ratings": {"results": [{"iso_3166_1": "US", "rating": "TV-14"}]}})
        if n == len(SHOWS) - 1:
            # A show TMDB lists no trailer of.
            d["videos"] = {"results": []}
    return d


def answer(path, query):
    one = lambda name, default="": query.get(name, [default])[0]
    parts = path.split("/")[2:]
    if len(parts) == 3 and parts[0] == "genre" and parts[1] in GENRES and parts[2] == "list":
        russian = one("language", "en-US").startswith("ru")
        return {"genres": [{"id": g, "name": names[russian]} for g, names in GENRES[parts[1]].items()]}
    if parts[:2] == ["discover", "movie"]:
        lo = one("release_date.gte") if one("region") else one("primary_release_date.gte")
        hi = one("release_date.lte") if one("region") else one("primary_release_date.lte")
        return stretch("movie", lo, hi, one("with_genres")) if lo and hi else {"page": 1, "total_pages": 1, "total_results": 0, "results": []}
    if parts[:2] == ["discover", "tv"]:
        lo, hi = one("first_air_date.gte"), one("first_air_date.lte")
        found = stretch("tv", lo, hi, one("with_genres")) if lo and hi else {"page": 1, "total_pages": 1, "total_results": 0, "results": []}
        if one("with_origin_country"):
            # Of one country's making, it knows half as many.
            found["total_results"] //= 2
        return found
    if len(parts) == 2 and parts[0] in ("movie", "tv") and parts[1].isdigit():
        return page_of(parts[0], int(parts[1]))
    if len(parts) == 3 and parts[0] in ("movie", "tv") and parts[1].isdigit() and parts[2] == "videos":
        return {"id": int(parts[1]), "results": []}
    if parts[0] == "search":
        return {"page": 1, "total_pages": 1, "total_results": 0, "results": []}
    if parts[0] == "person" and len(parts) == 3:
        return {"id": int(parts[1]) if parts[1].isdigit() else 0, "cast": [], "crew": []}
    return None


def picture(name, wide):
    """A PNG of one colour, told by the picture's name: a poster two to three, a backdrop sixteen to nine."""
    seed = zlib.crc32(name.encode())
    colour = bytes((40 + seed % 120, 40 + (seed >> 8) % 120, 40 + (seed >> 16) % 120))
    w, h = (160, 90) if wide else (100, 150)
    rows = b"".join(b"\x00" + colour * w for _ in range(h))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


class StandIn(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, code, body, kind="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        if url.path == "/asked":
            return self.send(200, json.dumps(asked).encode())
        if url.path.startswith("/t/p/"):
            return self.send(200, picture(url.path.rsplit("/", 1)[-1], "wide" in url.path), "image/png")
        if url.path.startswith("/3/"):
            asked.append(self.path)
            known = answer(url.path, urllib.parse.parse_qs(url.query))
            if known is not None:
                return self.send(200, json.dumps(known).encode())
        self.send(404, json.dumps({"success": False, "status_code": 34, "status_message": "The resource you requested could not be found."}).encode())


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--port", type=int, default=8398)
    args = ap.parse_args()
    http.server.ThreadingHTTPServer.allow_reuse_address = True
    http.server.ThreadingHTTPServer(("127.0.0.1", args.port), StandIn).serve_forever()
