#!/usr/bin/env python3
"""End-to-end smoke test: builds a synthetic library, starts a real server on
a temporary data folder and checks scanning, artwork, music, playback
negotiation, HLS transcoding, subtitles, editing, plugins, request guards,
access control (home and outside connections, accounts, sign-in) and update
bundles through the public API. A second server, pointed at local stand-ins
for TMDB, the theme database and yt-dlp, checks pulling extras and music,
names in Cyrillic, and fetching details in the language a title is named in;
and, against a stand-in television provider (scripts/fake-tv-provider.py),
live television: a playlist and its guide, watching, and recording; and against
a stand-in provider's library of films (scripts/fake-portal.py), browsing it and
playing from it through the server; and against a stand-in Dropbox
(scripts/fake-dropbox.py), films kept with a storage service: connecting the
account, scanning a folder of it into the libraries, and playing from it.

    python3 scripts/smoke-test.py [--binary target/debug/kinoteka] [--media DIR] [--keep]

Needs ffmpeg/ffprobe on PATH. Uses only the Python standard library.
"""
import argparse
import hashlib
import http.server
import json
import os
import re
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
import zlib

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


# What the stand-in TMDB knows, in Russian and in English. Like the real one it
# finds a title by its name in any language, answers in the language asked
# for, and leaves empty what nobody has written in that language.
CATALOG = {
    ("movie", 1022789): {
        "names": ["головоломка 2", "inside out 2"], "date": "2024-06-11", "original": "Inside Out 2", "imdb": "tt22022452",
        "ru": {"title": "Головоломка 2", "overview": "Райли исполняется тринадцать, и в её голове появляются новые эмоции.",
               "tagline": "Освободи место для новых эмоций", "genres": ["мультфильм", "комедия"], "collection": "Головоломка (Коллекция)"},
        "en": {"title": "Inside Out 2", "overview": "Riley turns thirteen, and new emotions move in.",
               "tagline": "Make room for new emotions.", "genres": ["Animation", "Comedy"], "collection": "Inside Out Collection"},
    },
    ("movie", 278): {
        "names": ["побег из шоушенка", "the shawshank redemption"], "date": "1994-09-23", "original": "The Shawshank Redemption", "imdb": "tt0111161",
        # Nobody wrote the Russian description: it comes back empty, not in English.
        "ru": {"title": "Побег из Шоушенка", "overview": "", "tagline": "", "genres": ["драма", "криминал"]},
        "en": {"title": "The Shawshank Redemption", "overview": "A banker is sent to Shawshank prison.", "tagline": "Fear can hold you prisoner.", "genres": ["Drama", "Crime"]},
    },
    ("movie", 39420): {
        "names": ["ёлки"], "date": "2010-12-16", "original": "Ёлки", "imdb": "tt1782568",
        "ru": {"title": "Ёлки", "overview": "Новогодняя история.", "tagline": "", "genres": ["комедия"]},
        "en": {"title": "Six Degrees of Celebration", "overview": "A New Year's story.", "tagline": "", "genres": ["Comedy"]},
    },
    # A series, spelled the way TMDB does and not the way the files are named: colons, and "Часть II" for "Часть 2".
    ("movie", 70160): {
        "names": ["голодные игры", "the hunger games"], "date": "2012-03-12", "original": "The Hunger Games", "imdb": "tt1392170",
        "ru": {"title": "Голодные игры", "overview": "Китнисс вызывается добровольцем.", "tagline": "", "genres": ["фантастика"], "collection": "Голодные игры (Коллекция)"},
        "en": {"title": "The Hunger Games", "overview": "Katniss volunteers.", "tagline": "", "genres": ["Science Fiction"], "collection": "The Hunger Games Collection"},
    },
    ("movie", 101299): {
        "names": ["голодные игры: и вспыхнет пламя", "the hunger games: catching fire"], "date": "2013-11-15", "original": "The Hunger Games: Catching Fire", "imdb": "tt1951264",
        "ru": {"title": "Голодные игры: И вспыхнет пламя", "overview": "Вторые игры.", "tagline": "", "genres": ["фантастика"], "collection": "Голодные игры (Коллекция)"},
        "en": {"title": "The Hunger Games: Catching Fire", "overview": "The second games.", "tagline": "", "genres": ["Science Fiction"], "collection": "The Hunger Games Collection"},
    },
    ("movie", 131631): {
        "names": ["голодные игры: сойка-пересмешница. часть i", "the hunger games: mockingjay - part 1"], "date": "2014-11-19", "original": "The Hunger Games: Mockingjay - Part 1", "imdb": "tt1951265",
        "ru": {"title": "Голодные игры: Сойка-пересмешница. Часть I", "overview": "Восстание.", "tagline": "", "genres": ["фантастика"], "collection": "Голодные игры (Коллекция)"},
        "en": {"title": "The Hunger Games: Mockingjay - Part 1", "overview": "The uprising.", "tagline": "", "genres": ["Science Fiction"], "collection": "The Hunger Games Collection"},
    },
    ("movie", 131634): {
        "names": ["голодные игры: сойка-пересмешница. часть ii", "the hunger games: mockingjay - part 2"], "date": "2015-11-18", "original": "The Hunger Games: Mockingjay - Part 2", "imdb": "tt1951266",
        "ru": {"title": "Голодные игры: Сойка-пересмешница. Часть II", "overview": "Финал.", "tagline": "", "genres": ["фантастика"], "collection": "Голодные игры (Коллекция)"},
        "en": {"title": "The Hunger Games: Mockingjay - Part 2", "overview": "The end.", "tagline": "", "genres": ["Science Fiction"], "collection": "The Hunger Games Collection"},
    },
    ("movie", 128): {
        "names": ["принцесса мононоке", "princess mononoke"], "date": "1997-07-12", "original": "もののけ姫", "imdb": "tt0119698",
        "ru": {"title": "Принцесса Мононоке", "overview": "Проклятие принца Аситаки.", "tagline": "", "genres": ["мультфильм"]},
        "en": {"title": "Princess Mononoke", "overview": "Ashitaka's curse.", "tagline": "", "genres": ["Animation"]},
    },
    ("movie", 150540): {
        "names": ["головоломка", "inside out"], "date": "2015-06-17", "original": "Inside Out", "imdb": "tt2096673",
        "ru": {"title": "Головоломка", "overview": "Эмоции Райли.", "tagline": "", "genres": ["мультфильм"], "collection": "Головоломка (Коллекция)"},
        "en": {"title": "Inside Out", "overview": "Riley's emotions.", "tagline": "", "genres": ["Animation"], "collection": "Inside Out Collection"},
    },
    # Named on disk in Latin letters, the way Russian is often spelled out.
    ("movie", 328111): {
        "names": ["тайная жизнь домашних животных", "the secret life of pets"], "date": "2016-06-18", "original": "The Secret Life of Pets", "imdb": "tt2709768",
        "ru": {"title": "Тайная жизнь домашних животных", "overview": "Макс и Дюк.", "tagline": "", "genres": ["мультфильм"]},
        "en": {"title": "The Secret Life of Pets", "overview": "Max and Duke.", "tagline": "", "genres": ["Animation"]},
    },
    ("movie", 949): {
        "names": ["heat", "схватка"], "date": "1995-12-15", "original": "Heat", "imdb": "tt0113277",
        "ru": {"title": "Схватка", "overview": "Полицейский и вор.", "tagline": "", "genres": ["криминал"]},
        "en": {"title": "Heat", "overview": "A detective and a thief.", "tagline": "", "genres": ["Crime"]},
    },
    # Two films of one name: without a year on the file nobody can say which is meant.
    ("movie", 346364): {
        "names": ["оно", "it"], "date": "2017-09-06", "original": "It", "imdb": "tt1396484",
        "ru": {"title": "Оно", "overview": "Клоун.", "tagline": "", "genres": ["ужасы"]}, "en": {"title": "It", "overview": "A clown.", "tagline": "", "genres": ["Horror"]},
    },
    ("movie", 8467): {
        "names": ["оно", "it"], "date": "1990-11-18", "original": "It", "imdb": "tt0099864",
        "ru": {"title": "Оно", "overview": "Тот же клоун.", "tagline": "", "genres": ["ужасы"]}, "en": {"title": "It", "overview": "The same clown.", "tagline": "", "genres": ["Horror"]},
    },
    ("tv", 1396): {
        "names": ["во все тяжкие", "breaking bad"], "date": "2008-01-20", "original": "Breaking Bad", "imdb": "tt0903747",
        "ru": {"title": "Во все тяжкие", "overview": "Учитель химии узнаёт, что болен.", "tagline": "", "genres": ["драма"]},
        "en": {"title": "Breaking Bad", "overview": "A chemistry teacher learns he is ill.", "tagline": "", "genres": ["Drama"]},
        "seasons": {1: {
            # Only the first episode has been named and described in Russian; the rest carry the name TMDB makes up.
            "ru": {"name": "Сезон 1", "overview": "", "episodes": [(1, "Пилот", "Уолтер узнаёт диагноз."), (2, "Эпизод 2", ""), (3, "Эпизод 3", "")]},
            "en": {"name": "Season 1", "overview": "The first season.",
                   "episodes": [(1, "Pilot", "Walter learns."), (2, "Cat's in the Bag...", "They clean up."), (3, "...And the Bag's in the River", "A decision.")]},
        }},
    },
}
# What TMDB lists for some other films (id, kind, name), and the films the theme database has a song for.
# A key with "gone" in it is a video that was taken down: the stand-in downloader fails on it.
MORE_VIDEOS = {
    70160: [("hg1TrailerA", "Trailer", "Official Trailer"), ("hg1FeaturAA", "Featurette", "The world of Panem"), ("goneBBBBBBB", "Clip", "A clip that is gone")],
    101299: [("hg2TrailerA", "Trailer", "Official Trailer")],
    131634: [("hg4TrailerA", "Trailer", "Final Trailer"), ("hg4ClipAAAA", "Clip", "The square")],
    949: [("heatTrailer", "Trailer", "Trailer")],
    346364: [("itTrailerAA", "Trailer", "Trailer")],
}
THEMES = {603: "themeAAAAAA", 70160: "hg1ThemeAAA"}
# A film TMDB knows that no library has, still to come: what the release calendar's pin asks for.
PINNED = {"id": 1300001, "en": "The Pinned One", "ru": "Закреплённый", "date": "2099-06-01", "rating": 7.9}
MORE_VIDEOS[PINNED["id"]] = [("pinTrailerA", "Trailer", "Teaser Trailer"), ("pinFeatureA", "Featurette", "Making of")]
THEMES[PINNED["id"]] = "pinThemeAAA"
# The set of The Hunger Games has a theme of its own; TMDB lists two more films of it that the library lacks:
# one that came out, and one still to come.
HUNGER_SET = zlib.crc32(b"The Hunger Games Collection")
SET_THEMES = {HUNGER_SET: "hgSetThemeA"}
SET_MORE = {HUNGER_SET: [
    {"id": 695721, "title": {"ru": "Голодные игры: Баллада о змеях и певчих птицах", "en": "The Hunger Games: The Ballad of Songbirds & Snakes"},
     "date": "2023-11-15"},
    {"id": 1290000, "title": {"ru": "Голодные игры: Рассвет жатвы", "en": "The Hunger Games: Sunrise on the Reaping"}, "date": "2099-11-20"},
]}
# The people and the studio every film of the stand-in credits, with films of theirs the library lacks
# (id, title, date, rating, votes, character): one out, one still to come. Heat is the best known of theirs.
PEOPLE = {
    1: {"name": "Amy Poehler", "department": "Acting", "birthday": "1971-09-16", "place": "Newton, Massachusetts, USA", "popularity": 30.5,
        "bio": {"en": "Amy Poehler is an actress and comedian.", "ru": "Эми Полер — актриса и комедиантка."},
        "also": ["Amy Meredith Poehler", "Эми Полер"],
        "missing": [(1001, "Baby Mama", "2008-04-25", 6.0, 900, "Kate"), (1002, "Wine Country", "2099-05-10", 0, 0, "Abby")]},
    # Nobody wrote his life in Russian: the English one is shown.
    2: {"name": "Kelsey Mann", "department": "Directing", "birthday": "1980-01-01", "place": "Michigan, USA", "popularity": 4.2,
        "bio": {"en": "Kelsey Mann is an animator and director.", "ru": ""}, "also": [],
        "missing": [(1003, "Elio Shorts", "2020-01-01", 7.1, 300, None), (1004, "The Next One", "2099-06-01", 0, 0, None)]},
}
# Someone with no film in the library, for a collection made by hand: only films it lacks.
PEOPLE[3] = {"name": "Ada Lindqvist", "department": "Acting", "birthday": "1964-09-02", "place": "Uppsala, Sweden", "popularity": 60.0,
             "bio": {"en": "Ada Lindqvist is an actress.", "ru": "Ада Линдквист — актриса."}, "also": ["Ада Линдквист"], "own": False,
             "missing": [(1006, "Northern Lights", "1999-03-31", 8.2, 26000, "Ingrid"), (1007, "Long Winter", "1994-06-09", 7.2, 6000, "Mona")]}
# Someone the library has under the same name: TMDB's answer for them is not offered twice.
PEOPLE[4] = {"name": "Keanu Reeves", "department": "Acting", "birthday": "1964-09-02", "place": "Beirut, Lebanon", "popularity": 50.0,
             "bio": {"en": "", "ru": ""}, "also": [], "own": False, "missing": []}
STUDIO = {"id": 7, "name": "Studio", "missing": [(1005, "Studio Classic", "1950-03-01", 8.0, 2500, None)]}
VOTES = {949: 9000}
MORE_VIDEOS.update({1001: [("baby1Traile", "Trailer", "Trailer")], 1003: [("elioTeaserA", "Teaser", "Teaser")],
                    1005: [("classicTrlr", "Trailer", "Trailer")]})
# For the calendar of shows: a show TMDB knows that no library has, still to come (its number is a film's too, the
# pinned one's: TMDB counts its films and its shows apart), and the shows of the people above: one she plays in, one
# he created.
COMING_SHOW = {"id": PINNED["id"], "en": "The Coming Show", "ru": "Грядущий сериал", "date": "2099-07-04", "rating": 8.1}
# What a pin of the show pulls: its trailer and a featurette, and its theme music (kept apart from the film's, of the same number).
SHOW_VIDEOS = [("showTrailrA", "Trailer", "Series Trailer"), ("showFeatrtA", "Featurette", "Behind the show")]
SHOW_THEMES = {PINNED["id"]: "showThemeAA"}
PEOPLE_SHOWS = {1: [(2001, "Parks and Recreation", "2009-04-09", 8.0, 5000, "Leslie Knope")],
                2: [(2002, "A Created Show", "2021-03-03", 7.0, 800, None)]}
# TMDB's genres by its own numbers, the films' and the shows': it numbers most alike, joins some for shows (action with
# adventure, science fiction with fantasy, war with politics) and has some for one kind alone. Named in English and in
# Russian as TMDB writes them: in small letters, mostly.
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
# The genres of the titles above that are in no catalog: the films the people's and the studio's lists lack and the
# pinned one, and the shows.
MORE_GENRES = {1001: [35], 1002: [35, 18], 1003: [16], 1004: [16, 12], 1005: [18], 1006: [18], 1007: [18, 10749], PINNED["id"]: [18, 53]}
SHOW_GENRES = {2001: [35], 2002: [18, 10759], COMING_SHOW["id"]: [18, 10765]}


def genre_ids(kind, t):
    """TMDB's numbers of a catalog title's genres, as its lists give them beside the title."""
    return [i for i, names in GENRES[kind].items() if names[0] in t["en"]["genres"]]


# Trailers of the film above: an official one in English, and one dubbed in Russian that a fan uploaded.
VIDEOS_RU = [
    {"site": "YouTube", "key": "enTrailerAA", "type": "Trailer", "name": "Official Trailer", "official": True, "size": 2160, "iso_639_1": "en"},
    {"site": "YouTube", "key": "ruTrailerAA", "type": "Trailer", "name": "Дублированный трейлер", "official": False, "size": 1080, "iso_639_1": "ru"},
]


def tmdb_answer(path, query):
    """The stand-in's answer to a TMDB request for something in CATALOG, or None."""
    one = lambda name, default="": query.get(name, [default])[0]
    lang = "ru" if one("language", "en-US").startswith("ru") else "en"
    parts = path.split("/")[2:]

    def brief(kind, ident, t, lang):
        title, date = ("title", "release_date") if kind == "movie" else ("name", "first_air_date")
        return {"id": ident, title: t[lang]["title"], "original_" + title: t["original"], date: t["date"], "overview": t[lang]["overview"],
                "vote_average": 7.6, "poster_path": f"/poster-{lang}.jpg", "genre_ids": genre_ids(kind, t)}

    def of_genres(ids):
        """Whether a title of these genres is one `with_genres` asks for: of any of those it names with `|` between."""
        asked = one("with_genres")
        return not asked or any(g.isdigit() and int(g) in ids for g in asked.split("|"))

    if parts[0] == "genre" and len(parts) == 3 and parts[1] in GENRES and parts[2] == "list":
        return {"genres": [{"id": i, "name": names[lang == "ru"]} for i, names in GENRES[parts[1]].items()]}

    if parts[0] == "collection" and len(parts) == 2 and parts[1].isdigit():
        ident = int(parts[1])
        films = [(i, t) for (kind, i), t in CATALOG.items() if kind == "movie" and "collection" in t["en"] and zlib.crc32(t["en"]["collection"].encode()) == ident]
        if not films:
            return None
        return {"id": ident, "name": films[0][1][lang]["collection"], "overview": "Панем и его игры." if lang == "ru" else "Panem and its games.",
                "poster_path": f"/set-poster-{lang}.jpg", "backdrop_path": "/set-backdrop.jpg",
                "parts": [brief("movie", i, t, lang) for i, t in films]
                + [{"id": m["id"], "title": m["title"][lang], "original_title": m["title"]["en"], "release_date": m["date"], "overview": "",
                    "vote_average": 0, "poster_path": "/part.jpg"} for m in SET_MORE.get(ident, [])]}
    def film_of(ident, title, date, rating, votes, role, lang):
        return {"id": ident, "title": title, "original_title": title, "release_date": date, "overview": "", "vote_average": rating,
                "vote_count": votes, "poster_path": f"/part-{ident}.jpg", "backdrop_path": f"/still-{ident}.jpg", "character": role, "job": "Director",
                "genre_ids": MORE_GENRES.get(ident, [18])}

    def films_of(missing, lang, role=None):
        own = [dict(brief("movie", i, t, lang), vote_count=VOTES.get(i, 1000), backdrop_path=f"/still-{i}.jpg", character=role, job="Director")
               for (kind, i), t in CATALOG.items() if kind == "movie"]
        return own + [film_of(*m, lang=lang) for m in missing]

    if parts[0] == "person" and len(parts) == 3 and parts[2] == "movie_credits" and parts[1].isdigit() and int(parts[1]) in PEOPLE:
        # Someone's films alone, for the release calendar narrowed down to them.
        p = PEOPLE[int(parts[1])]
        acting = p["department"] == "Acting"
        credits = films_of(p["missing"], lang, "Joy (voice)" if acting else None) if p.get("own", True) \
            else [film_of(*m, lang=lang) for m in p["missing"]]
        return {"id": int(parts[1]), "cast": credits if acting else [], "crew": [] if acting else credits}
    if parts[0] == "person" and len(parts) == 2 and parts[1].isdigit() and int(parts[1]) in PEOPLE:
        p = PEOPLE[int(parts[1])]
        acting = p["department"] == "Acting"
        credits = films_of(p["missing"], lang, "Joy (voice)" if acting else None) if p.get("own", True) \
            else [film_of(*m, lang=lang) for m in p["missing"]]
        return {"id": int(parts[1]), "name": p["name"], "biography": p["bio"][lang], "birthday": p["birthday"], "deathday": None,
                "place_of_birth": p["place"], "known_for_department": p["department"], "also_known_as": p["also"], "homepage": None,
                "popularity": p["popularity"], "profile_path": f"/person-{parts[1]}.jpg",
                "movie_credits": {"cast": credits if acting else [], "crew": [] if acting else credits},
                "images": {"profiles": [{"file_path": f"/person-{parts[1]}-a.jpg", "vote_average": 5.2},
                                        {"file_path": f"/person-{parts[1]}-b.jpg", "vote_average": 5.6}]}}
    if parts[:2] == ["discover", "tv"] and one("first_air_date.gte"):
        # The calendar of shows: the catalog's shows that first aired in the stretch and the one still to come, and
        # TMDB knowing thirty times as many; of one country's making, ten times as many; of a genre, three times as
        # many as it lists, and none where it lists none.
        lo, hi, made = one("first_air_date.gte"), one("first_air_date.lte"), one("with_origin_country")
        shows = [dict(brief("tv", i, t, lang), vote_count=2000) for (kind, i), t in CATALOG.items()
                 if kind == "tv" and lo <= t["date"] <= hi and of_genres(genre_ids("tv", t))]
        if lo <= COMING_SHOW["date"] <= hi and of_genres(SHOW_GENRES[COMING_SHOW["id"]]):
            shows.append({"id": COMING_SHOW["id"], "name": COMING_SHOW[lang], "original_name": COMING_SHOW["en"], "first_air_date": COMING_SHOW["date"],
                          "overview": "", "vote_average": COMING_SHOW["rating"], "vote_count": 40, "poster_path": "/coming-show.jpg",
                          "genre_ids": SHOW_GENRES[COMING_SHOW["id"]]})
        if one("with_genres"):
            return {"page": 1, "total_pages": 1, "total_results": len(shows) * 3, "results": shows}
        return {"page": 1, "total_pages": 1, "total_results": len(shows) * (10 if made else 30) + (1 if made else 5), "results": shows}
    if parts[0] == "person" and len(parts) == 3 and parts[2] == "tv_credits" and parts[1].isdigit() and int(parts[1]) in PEOPLE:
        # Someone's shows alone: those she plays in, those he created.
        acting = PEOPLE[int(parts[1])]["department"] == "Acting"
        shows = [{"id": i, "name": name, "original_name": name, "first_air_date": date, "overview": "", "vote_average": rating, "vote_count": votes,
                  "poster_path": f"/show-{i}.jpg", "character": role, "job": "Creator", "genre_ids": SHOW_GENRES.get(i, [18])}
                 for i, name, date, rating, votes, role in PEOPLE_SHOWS.get(int(parts[1]), [])]
        return {"id": int(parts[1]), "cast": shows if acting else [], "crew": [] if acting else shows + [dict(shows[0], id=2003, job="Editor")] if shows else []}
    if parts[0] == "tv" and len(parts) == 3 and parts[2] == "videos" and parts[1] == str(COMING_SHOW["id"]):
        return {"id": COMING_SHOW["id"], "results": [{"site": "YouTube", "key": key, "type": kind_, "name": name, "official": True, "size": 1080,
                                                      "iso_639_1": "en"} for key, kind_, name in SHOW_VIDEOS]}
    if parts[0] == "tv" and len(parts) == 2 and parts[1] == str(COMING_SHOW["id"]):
        # A look at the show: everything at once, as a look at a film asks. It is rated for fourteen and up.
        return {"id": COMING_SHOW["id"], "name": COMING_SHOW[lang], "original_name": COMING_SHOW["en"], "first_air_date": COMING_SHOW["date"],
                "overview": "Он ещё не начался." if lang == "ru" else "It has not begun yet.", "tagline": None, "episode_run_time": [48],
                "number_of_seasons": 1, "number_of_episodes": 8, "vote_average": COMING_SHOW["rating"], "vote_count": 40,
                "poster_path": "/coming-show.jpg", "backdrop_path": "/coming-show-wide.jpg",
                "genres": [{"id": 18, "name": "драма" if lang == "ru" else "Drama"}], "created_by": [{"id": 41, "name": "Vera Holm"}],
                "networks": [{"id": 9, "name": "Northern"}],
                "credits": {"cast": [{"id": 42, "name": "Ilse Brandt", "character": "The Lead", "profile_path": "/face-42.jpg"}],
                            "crew": [{"id": 43, "name": "An Episode's Director", "job": "Director"}]},
                "content_ratings": {"results": [{"iso_3166_1": "US", "rating": "TV-14"}]},
                "videos": {"results": [{"site": "YouTube", "key": "showTrailrA", "type": "Trailer", "name": "Series Trailer", "official": True,
                                        "size": 1080, "iso_639_1": "en"}]}}
    if parts[:2] == ["search", "person"]:
        text = one("query").lower()
        return {"results": [{"id": i, "name": p["name"], "known_for_department": p["department"], "popularity": p["popularity"],
                             "profile_path": f"/person-{i}.jpg", "known_for": [{"title": m[1]} for m in p["missing"][:2]]}
                            for i, p in PEOPLE.items() if text and text in p["name"].lower()]}
    if parts[:2] == ["search", "company"]:
        text = one("query").lower()
        known = [{"id": STUDIO["id"], "name": STUDIO["name"], "logo_path": "/studio-logo.png", "origin_country": "US"},
                 {"id": 8, "name": "Other Studio", "logo_path": None, "origin_country": "FR"}]
        return {"results": [c for c in known if text and text in c["name"].lower()]}
    if parts[0] == "company" and len(parts) >= 2 and parts[1] == str(STUDIO["id"]):
        if len(parts) == 3 and parts[2] == "images":
            return {"id": STUDIO["id"], "logos": [{"file_path": "/studio-logo.png"}, {"file_path": "/studio-old.png"}, {"file_path": "/studio.svg"}]}
        return {"id": STUDIO["id"], "name": STUDIO["name"], "description": "A studio founded in 1980 that makes films of every kind.",
                "headquarters": "Burbank, California", "origin_country": "US", "homepage": "https://studio.example", "logo_path": "/studio-logo.png",
                "parent_company": None}
    if parts[:2] == ["discover", "movie"] and one("release_date.gte") and one("region"):
        # The calendar by the days films came out in one country's cinemas: TMDB knowing fifty times as many. A film
        # that first came out before the day `primary_release_date.gte` names is no film that came out then.
        lo, hi, first = one("release_date.gte"), one("release_date.lte"), one("primary_release_date.gte", "0000")
        films = [dict(brief("movie", i, t, lang), release_date=t["date"], vote_count=VOTES.get(i, 1000))
                 for (kind, i), t in CATALOG.items() if kind == "movie" and lo <= t["date"] <= hi and t["date"] >= first and of_genres(genre_ids("movie", t))]
        if one("with_genres"):
            # Of a genre: ten times as many as it lists, and none where it lists none.
            return {"page": 1, "total_pages": 1, "total_results": len(films) * 10, "results": films}
        return {"page": 1, "total_pages": 1, "total_results": len(films) * 50 + 3, "results": films}
    if parts[:2] == ["discover", "movie"] and one("primary_release_date.gte"):
        # The release calendar: the catalog's films of the stretch, and TMDB knowing a hundred times as many.
        lo, hi = one("primary_release_date.gte"), one("primary_release_date.lte")
        films = [dict(brief("movie", i, t, lang), release_date=t["date"], vote_count=VOTES.get(i, 1000))
                 for (kind, i), t in CATALOG.items() if kind == "movie" and lo <= t["date"] <= hi and of_genres(genre_ids("movie", t))]
        if lo <= PINNED["date"] <= hi and of_genres(MORE_GENRES[PINNED["id"]]):
            films.append({"id": PINNED["id"], "title": PINNED[lang], "original_title": PINNED["en"], "release_date": PINNED["date"], "overview": "",
                          "vote_average": PINNED["rating"], "vote_count": 120, "poster_path": "/pinned-poster.jpg",
                          "genre_ids": MORE_GENRES[PINNED["id"]]})
        if one("with_genres"):
            # Of a genre: twenty times as many as it lists, and none where it lists none.
            return {"page": 1, "total_pages": 1, "total_results": len(films) * 20, "results": films}
        return {"page": 1, "total_pages": 1, "total_results": len(films) * 100 + 7, "results": films}
    if parts[:2] == ["discover", "movie"] and one("with_companies") == str(STUDIO["id"]):
        return {"page": 1, "total_pages": 1, "results": films_of(STUDIO["missing"], lang)}
    if parts[0] == "movie" and len(parts) == 3 and parts[2] == "videos" and parts[1].isdigit() and ("movie", int(parts[1])) not in CATALOG:
        ident = int(parts[1])
        if ident not in MORE_VIDEOS:
            return None
        return {"id": ident, "results": [{"site": "YouTube", "key": key, "type": kind_, "name": name, "official": True, "size": 1080, "iso_639_1": "en"}
                                         for key, kind_, name in MORE_VIDEOS[ident]]}
    if parts[0] == "search" and len(parts) == 2:
        # Like TMDB, it does not mind punctuation and finds every title that begins with the words asked for,
        # but it does not know that "2" and "II" are one number, or what a "02." in front of a name is.
        plain = lambda text: " ".join("".join(c if c.isalnum() else " " for c in text.lower()).split())
        text, year = plain(one("query")), one("year") or one("first_air_date_year")
        fits = lambda name: plain(name) == text or plain(name).startswith(text + " ")
        return {"results": [brief(kind, ident, t, lang) for (kind, ident), t in CATALOG.items()
                            if kind == parts[1] and text and any(fits(n) for n in t["names"]) and (not year or year == t["date"][:4])]}
    if parts[0] == "movie" and len(parts) == 2 and parts[1] == str(PINNED["id"]):
        d = {"id": PINNED["id"], "title": PINNED[lang], "original_title": PINNED["en"], "release_date": PINNED["date"],
             "overview": "Он ещё не вышел." if lang == "ru" else "It is not out yet.", "tagline": None,
             "vote_average": PINNED["rating"], "vote_count": 120, "poster_path": "/pinned-poster.jpg", "backdrop_path": "/pinned-backdrop.jpg",
             "genres": [{"id": 18, "name": "драма" if lang == "ru" else "Drama"}], "imdb_id": None, "external_ids": {},
             "production_companies": [], "credits": {"cast": [], "crew": []}, "images": {"backdrops": [], "logos": []},
             "release_dates": {"results": []}, "belongs_to_collection": None}
        if "videos" in one("append_to_response"):
            # A look at the film before it is pinned asks for everything at once: its trailers, its length, who made it.
            # (Only then: the pin's own people would otherwise turn up in the lists of people other checks count.)
            # There it is rated, too, for thirteen and up: the title pinned from it stays unrated, as the checks of pins expect.
            d.update({"runtime": 101, "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [{"certification": "PG-13"}]}]},
                      "credits": {"cast": [{"id": 31, "name": "Marek Oleander", "character": "The One", "profile_path": "/face-31.jpg"}],
                                  "crew": [{"id": 33, "name": "Somebody Else", "job": "Editor"}, {"id": 32, "name": "Ana Lumen", "job": "Director"}]},
                      "videos": {"results": [{"site": "YouTube", "key": key, "type": kind_, "name": name, "official": True, "size": 1080, "iso_639_1": "en"}
                                             for key, kind_, name in MORE_VIDEOS[PINNED["id"]]]}})
        return d
    if len(parts) < 2 or not parts[1].isdigit() or (parts[0], int(parts[1])) not in CATALOG:
        return None
    kind, ident = parts[0], int(parts[1])
    t = CATALOG[(kind, ident)]
    if len(parts) == 2:
        d = brief(kind, ident, t, lang)
        d.update({
            "tagline": t[lang]["tagline"], "genres": [{"id": n, "name": g} for n, g in enumerate(t[lang]["genres"])], "backdrop_path": "/backdrop.jpg",
            "imdb_id": t["imdb"], "external_ids": {"imdb_id": t["imdb"]}, "production_companies": [{"id": STUDIO["id"], "name": "Studio"}], "networks": [{"name": "Network"}],
            # Like TMDB, it names a person in the language asked for where somebody wrote the name in it: her, not him.
            "credits": {"cast": [{"id": 1, "name": "Эми Полер" if lang == "ru" else "Amy Poehler", "popularity": 30.5,
                                  "character": "Радость (озвучка)" if lang == "ru" else "Joy (voice)", "profile_path": None}],
                        "crew": [{"id": 2, "name": "Kelsey Mann", "job": "Director"}]},
            "images": {"backdrops": [], "logos": [{"iso_639_1": "en", "file_path": "/logo-en.png"}, {"iso_639_1": "ru", "file_path": "/logo-ru.png"}]},
            "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [{"certification": "PG"}]}]},
            # A set has one id in every language, and a name in each.
            "belongs_to_collection": {"id": zlib.crc32(t["en"]["collection"].encode()), "name": t[lang]["collection"]} if "collection" in t[lang] else None,
        })
        if "translations" in one("append_to_response"):
            name = "title" if kind == "movie" else "name"
            d["translations"] = {"translations": [
                {"iso_639_1": code, "iso_3166_1": region, "data": {name: t[code]["title"], "overview": t[code]["overview"], "tagline": t[code]["tagline"]}}
                for code, region in (("ru", "RU"), ("en", "US"))]}
        return d
    if parts[2] == "videos":
        wanted = one("include_video_language", "en").split(",")
        more = [{"site": "YouTube", "key": key, "type": kind_, "name": name, "official": True, "size": 1080, "iso_639_1": "en"}
                for key, kind_, name in MORE_VIDEOS.get(ident, [])]
        return {"id": ident, "results": [v for v in (VIDEOS_RU if ident == 1022789 else more) if v["iso_639_1"] in wanted]}
    if parts[2] == "season" and len(parts) == 4 and int(parts[3]) in t.get("seasons", {}):
        season = t["seasons"][int(parts[3])][lang]
        return {"season_number": int(parts[3]), "name": season["name"], "overview": season["overview"], "air_date": t["date"], "poster_path": None,
                "episodes": [{"episode_number": n, "name": name, "overview": text, "air_date": t["date"], "vote_average": 8.0} for n, name, text in season["episodes"]]}
    return None


class StandIn(http.server.BaseHTTPRequestHandler):
    """Answers like TMDB (/3/… and its pictures under /t/p/) and like the theme database (/themes/…)."""
    seen = []
    # (path with query, Authorization header) of every request, to see which key was sent and how.
    asked = []
    # What every picture is: one small JPEG, made when the test starts.
    picture = b""

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        StandIn.seen.append(self.path)
        StandIn.asked.append((self.path, self.headers.get("Authorization")))
        if url.path == "/ip":
            # A "what is my address" service, the way Cloudflare's trace answers.
            data = b"fl=1f1\nh=1.1.1.1\nip=203.0.113.7\nts=1\n"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if url.path.startswith("/t/p/") and StandIn.picture:
            self.send_response(200)
            self.send_header("Content-Type", "image/jpeg")
            self.send_header("Content-Length", str(len(StandIn.picture)))
            self.end_headers()
            self.wfile.write(StandIn.picture)
            return
        body, code = {"status_message": "not found"}, 404
        known = tmdb_answer(url.path, urllib.parse.parse_qs(url.query)) if url.path.startswith("/3/") else None
        if url.path == "/3/movie/603/videos":
            body, code = VIDEOS, 200
        elif known is not None:
            body, code = known, 200
        elif url.path.startswith("/themes/movie_collections/themoviedb/") and url.path[37:-5].isdigit() and int(url.path[37:-5]) in SET_THEMES:
            ident = int(url.path[37:-5])
            body, code = {"id": ident, "youtube_theme_url": "https://www.youtube.com/watch?v=" + SET_THEMES[ident]}, 200
        elif url.path.startswith("/themes/movies/themoviedb/") and url.path[26:-5].isdigit() and int(url.path[26:-5]) in THEMES:
            ident = int(url.path[26:-5])
            body, code = {"id": ident, "youtube_theme_url": "https://www.youtube.com/watch?v=" + THEMES[ident]}, 200
        elif url.path.startswith("/themes/tv_shows/themoviedb/") and url.path[28:-5].isdigit() and int(url.path[28:-5]) in SHOW_THEMES:
            ident = int(url.path[28:-5])
            body, code = {"id": ident, "youtube_theme_url": "https://www.youtube.com/watch?v=" + SHOW_THEMES[ident]}, 200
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
if "--flat-playlist" in args:
    # A search: what YouTube would list for it, the same every time it is asked. Each kind has a video that fits, one too
    # short, one about something else and, for a theme, a trailer watched more often than the theme.
    import hashlib, json
    assert args[-2] == "--", "the search must come after --"
    count, _, query = args[-1][len("ytsearch"):].partition(":")
    low, who = query.lower(), query.rsplit(" ", 1)[0]
    if low.endswith("main theme"):
        what = query[:-len(" main theme")]
        found = [(what + " - Main Theme", 180, 500), (what + " Official Trailer", 150, 90000), ("Another film - Main Theme", 200, 70000)]
    elif low.endswith("interview"):
        found = [(who + " interview: on making films", 900, 2000), (who + " interview, part two", 1200, 1000),
                 (who + " interview in 30 seconds", 30, 50000), ("Somebody else entirely, interview", 900, 40000)]
    elif low.endswith("интервью"):
        found = [(who + " интервью: о кино", 900, 2000), (who + " интервью, часть вторая", 1200, 1000), ("Совсем другой человек, интервью", 900, 40000)]
    elif "documentary" in low or "документальный" in low or "история" in low or low.startswith("history of"):
        name = query.replace(" документальный фильм", "").replace(" история студии", "").replace(" documentary", "").replace("history of ", "")
        found = [(name + ": a documentary", 3000, 800), (name + " documentary trailer", 120, 9000)]
    else:
        found = []
    for n, (title, length, views) in enumerate(found[:int(count)]):
        ident = "s" + hashlib.sha1(f"{query}|{n}".encode()).hexdigest()[:10]
        print(json.dumps({"id": ident, "title": title, "duration": length, "view_count": views, "channel": "Somebody"}))
    sys.exit(0)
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
        # Televisions search for the library on an SSDP port of the test's own, not UPnP's 1900.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.bind(("127.0.0.1", 0))
            ssdp_port = s.getsockname()[1]
        # A television that has not fetched what it was handed is given up on after 3 s here, not 20.
        server = subprocess.Popen([binary, "--data", data, "--bind", f"127.0.0.1:{port}", "--offline"], stdout=log, stderr=subprocess.STDOUT,
                                  env={**os.environ, "KINOTEKA_CAST_FETCH_WAIT": "3", "KINOTEKA_CAST_AWAY_SILENCE": "3",
                                       "KINOTEKA_SSDP_PORT": str(ssdp_port)})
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
              and {k: fresh["tmdb"][k] for k in ("own_key", "builtin_key", "language", "auto", "offline")}
              == {"own_key": False, "builtin_key": False, "language": "auto", "auto": False, "offline": True}
              and {"tag": "ru-RU", "name": "Russian"} in fresh["tmdb"]["languages"]
              and fresh["access"] == {"outside": "off", "home": "open", "accounts": 0, "min_password": 10}
              and fresh["address"] == f"http://127.0.0.1:{port}" and fresh["runs_as"], str(fresh)[:400])
        r = call("POST", "/libraries", {"name": "Nope", "kind": "movies", "paths": [os.path.join(tmp, "no-such-folder")]})
        check("a folder that is not there is refused with the reason", r.get("http_error") == 400 and "does not exist" in r["body"], str(r)[:200])
        check("TV shows the server comes upon are added by themselves, unless someone turns that off", get("/settings").get("libraries.find_shows") is True)

        print("Libraries and scanning")
        # The films first, and nothing else: the shows that lie in the folder beside them become a library by
        # themselves once the films are scanned. Then the rest by hand, the shows among them, as the setup wizard
        # adds them a moment later: the library the server has just made is the one meant.
        call("POST", "/libraries", {"name": "Movies", "kind": "movies", "paths": [os.path.join(media, "movies")]})
        for _ in range(300):
            libs = get("/libraries")["libraries"]
            if len(libs) == 2 and all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        found = [l for l in libs if l["kind"] == "shows"]
        check("shows in a folder beside the films become a library by themselves",
              [(l["name"], l["paths"], l["item_count"]) for l in found] == [("TV shows", [os.path.realpath(os.path.join(media, "shows"))], 2)]
              and len(libs) == 2, str([(l["name"], l["kind"], l["paths"]) for l in libs]))
        by_hand = {}
        for name, kind in [("Shows", "shows"), ("Photos", "photos"), ("Home videos", "homevideos")]:
            by_hand[name] = call("POST", "/libraries", {"name": name, "kind": kind, "paths": [os.path.join(media, kind)]})
        libs = get("/libraries")["libraries"]
        check("added by hand a moment later, they are that library under the name given, not a second one",
              by_hand["Shows"].get("id") == (found[0]["id"] if found else None)
              and [(l["name"], l["kind"]) for l in libs] == [("Movies", "movies"), ("Shows", "shows"), ("Photos", "photos"), ("Home videos", "homevideos")],
              str(by_hand) + str([(l["id"], l["name"]) for l in libs]))
        for _ in range(600):
            libs = get("/libraries")["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        counts = {l["kind"]: l["item_count"] for l in libs}
        check("every library was scanned", counts == {"movies": 5, "shows": 2, "photos": 9, "homevideos": 3}, str(counts))
        check("a server with a library no longer asks to be set up", get("/auth/me").get("setup_needed") is False)
        at_home = {"Host": "192.168.2.10:8321"}
        reach = call("GET", "/connect", headers=at_home)
        st, hd, svg = call("GET", "/connect/qr.svg", headers=at_home, raw=True)
        named = call("GET", "/connect", headers={"Host": "nuc.home.arpa:8321"})
        check("other devices are told where the server is, with the code for a television app, and as a QR code",
              reach == {"address": "http://192.168.2.10:8321/", "code": "xu"} and st == 200 and hd.get("Content-Type") == "image/svg+xml"
              and b"<svg" in svg[:300] and named.get("address") == "http://nuc.home.arpa:8321/", str([reach, st, named]))
        said = call("PUT", "/settings", {"ui.language": "ru"})
        refused = call("PUT", "/settings", {"ui.language": "ar"})
        told = get("/auth/me").get("ui_language")
        taken = call("PUT", "/settings", {"ui.language": "zh-Hant"}).get("ok") is True and get("/auth/me").get("ui_language") == "zh-Hant"
        call("PUT", "/settings", {"ui.language": "ru"})
        call("PUT", "/settings", {"ui.language": "auto"})
        check("the menus' language is a setting of its own, told to every visitor; only languages there are menus in",
              said.get("ok") is True and refused.get("http_error") == 400 and told == "ru" and taken and get("/auth/me").get("ui_language") == "auto"
              and get("/settings").get("ui.language") == "auto", str([said, refused, told]))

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
        # Nothing is cut out of a film to stand for it: one without artwork has no picture, and says so, so that a page
        # writes its name on an empty card. Cutting one took a second or two a title, and a page of them held up every
        # page asked for after it. An episode without a thumbnail, and an extra, are shown by a moment of themselves,
        # cut once and kept.
        solaris, episode = movies["Солярис"], s1["children_items"][0]
        st, hd, body = call("GET", f"/items/{solaris['id']}/thumb?w=480", raw=True)
        check("a film without artwork has no picture, and says so", st == 404 and solaris["images"] == {"poster": None, "backdrop": None, "thumb": None, "logo": None},
              f"{st} {solaris['images']}")
        st, hd, body = call("GET", f"/items/{episode['id']}/thumb?w=480", raw=True)
        check("an episode without a thumbnail is shown by one of its moments, not by its show's pictures; only its poster is its show's",
              st == 200 and body[:2] == b"\xff\xd8" and episode["images"]["thumb"].split("?v=")[0] == f"/api/v1/items/{episode['id']}/thumb"
              and episode["images"]["poster"] == bb["images"]["poster"], f"{st} {episode['images']}")
        st, hd, body = call("GET", f"{matrix['images']['thumb'] or '/none'}?w=480".removeprefix("/api/v1"), raw=True)
        check("a film's wide picture is its background", matrix["images"]["thumb"].split("?v=")[0] == f"/api/v1/items/{matrix['id']}/thumb"
              and st == 200 and body[:2] == b"\xff\xd8", f"{st} {matrix['images']}")
        st, hd, body = call("GET", f"/items/{shows['Breaking Bad']['id']}/thumb?w=480", raw=True)
        bare = call("GET", f"/items/{shows['The Expanse']['id']}/thumb?w=480", raw=True)
        check("a show is shown by its own artwork, and one without any by nothing", st == 200 and shows["Breaking Bad"]["images"]["thumb"]
              and bare[0] == 404 and shows["The Expanse"]["images"]["thumb"] is None, f"{st} {bare[0]} {shows['The Expanse']['images']}")
        st, hd, body = call("GET", f"/files/{matrix['extras'][0]['id']}/frame?w=480", raw=True)
        check("an extra is shown by a still of itself, and a film's own file by none",
              st == 200 and body[:2] == b"\xff\xd8" and all(e["thumb"] == f"/api/v1/files/{e['id']}/frame" for e in matrix["extras"])
              and all(f.get("thumb") is None for f in matrix["files"]), f"{st} {matrix['extras'][0].get('thumb')}")
        st, hd, body = call("GET", f"/items/{clip['id']}/thumb?w=320", raw=True)
        check("a home video, which has nothing but itself to show, is shown by a frame of itself",
              st == 200 and body[:2] == b"\xff\xd8" and clip["images"]["thumb"] and clip["images"]["backdrop"], f"{st} {clip['images']}")
        st, hd, body = call("GET", f"/items/{photos[0]['id']}/thumb?w=320", raw=True)
        check("photo thumbnails", st == 200 and len(body) > 500)
        bunny = get(f"/items/{movies['Big Buck Bunny']['id']}")["files"][0]
        st, hd, body = call("GET", f"/files/{bunny['id']}/stream", headers={"Range": "bytes=100-299"}, raw=True)
        check("direct streams honour ranges", st == 206 and len(body) == 200 and hd["Content-Type"] == "video/mp4")

        print("Playback")
        p = call("POST", f"/files/{bunny['id']}/playback", {"caps": WEB})
        check("compatible files play directly", p.get("method") == "direct", str(p)[:200])
        # What goes out of a film is counted under the id its playback was given, for whoever wants to see it.
        tagged = p.get("url", "")[len("/api/v1"):]
        st, _, part = call("GET", tagged, headers={"Range": "bytes=0-999"}, raw=True)
        call("GET", f"/files/{bunny['id']}/stream", headers={"Range": "bytes=0-99"}, raw=True)
        counted = get(f"/plays/{p.get('play')}")
        check("a file played as it is is counted as it goes out, under the id in its address",
              p.get("url") == f"/api/v1/files/{bunny['id']}/stream?play={p.get('play')}" and st == 206 and len(part) == 1000
              and counted.get("method") == "direct" and counted.get("file") == bunny["id"]
              and counted.get("flow", {}).get("bytes") == 1000 and counted["flow"].get("requests") == 1 and counted["flow"].get("kbps", 0) > 0
              and "wait_ms" in counted["flow"] and "ahead" not in counted["flow"]
              and p.get("source", {}).get("height") == 720 and p["source"].get("kbps", 0) > 0, str([p.get("url"), st, counted])[:400])
        check("and the whole film comes to the file's own size, which is no estimate",
              counted.get("flow", {}).get("total") == bunny["size"] == p.get("source", {}).get("bytes") and counted["flow"].get("estimate") is False
              and p.get("quality_kbps") == [4303, 2059, 1141], str([counted, bunny["size"], p.get("quality_kbps")])[:300])
        # The Matrix is H.264 in Matroska with AC-3 sound: a browser plays the picture, but not the file or the sound.
        mpath = os.path.join(media, "movies", "The Matrix (1999)", "The Matrix (1999).mkv")
        ffprobe = lambda *a: subprocess.run(["ffprobe", "-v", "error", *a], capture_output=True, text=True).stdout
        keys = [float(l.split(",")[0]) for l in ffprobe("-select_streams", "v:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", mpath).splitlines() if ",K" in l]
        cuts = keys[:1]
        for k in keys[1:]:
            if k - cuts[-1] >= 3:
                cuts.append(k)
        frames_of = lambda src: [l.rsplit(",", 1)[-1].strip() for l in subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-i", src, "-map", "0:v:0", "-f", "framemd5", "-"], capture_output=True, text=True).stdout.splitlines() if not l.startswith("#")]
        def pictures(segment):
            f = os.path.join(tmp, "segment.ts")
            with open(f, "wb") as out:
                out.write(segment)
            return ffprobe("-select_streams", "v:0", "-show_entries", "packet=pts_time,flags,size,data_hash", "-show_data_hash", "md5", "-of", "csv=p=0", f)
        check("this ffmpeg cuts a copied picture the way the server plans it", get("/system/info")["tools"].get("remux") is True)
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB, "audio": 1, "start": 40})
        tc = p.get("transcode", {})
        check("a picture the device plays is passed on untouched when only the container and the sound are in the way",
              p.get("method") == "hls" and p["audio_selected"] == 1 and tc.get("copy") is True and tc.get("audio_copy") is False
              and (tc["width"], tc["height"]) == (640, 360) and not tc["hardware"], str(p)[:300])
        sid = p["session"]
        st, hd, playlist = call("GET", f"/hls/{sid}/index.m3u8", raw=True)
        lengths = [float(l[8:].rstrip(",")) for l in playlist.decode().splitlines() if l.startswith("#EXTINF:")]
        check("its segments start at the film's own keyframes, B-frames, forced keyframes and all",
              len(cuts) >= 8 and len(set(round(b - a) for a, b in zip(cuts, cuts[1:]))) >= 3 and len(lengths) == len(cuts)
              and all(abs(got - (b - a)) < 0.0015 for got, a, b in zip(lengths, cuts, cuts[1:])) and abs(sum(lengths) - 90) < 0.5
              and playlist.decode().rstrip().endswith("#EXT-X-ENDLIST"), f"{lengths} for keyframes {keys}")
        at_40 = max(i for i, c in enumerate(cuts) if c <= 40)
        t = time.time()
        st, hd, seg = call("GET", f"/hls/{sid}/seg-{at_40}.ts", raw=True)
        check("the copy starts at the requested position", st == 200 and seg[:1] == b"G" and len(seg) > 10_000 and time.time() - t < 5, f"{st} in {time.time() - t:.1f}s")
        # How far ahead of the player the stream is made is told by where its segments start, which in a copy are no
        # equal lengths: once more than was asked for is ready, the lead is one of the film's own stretches of segments.
        ahead_from = lambda n: [sum(lengths[n + 1:r]) for r in range(n + 1, len(lengths) + 1)]
        for _ in range(20):
            so_far = get(f"/plays/{sid}").get("flow", {})
            if so_far.get("ahead", 0) > 0:
                break
            time.sleep(0.25)
        check("how far ahead of the player a copy is made is counted in the film's own segments, not in segments of one length",
              so_far.get("requests") == 1 and so_far.get("bytes") == len(seg) and so_far.get("ahead", 0) > 0
              and any(abs(so_far["ahead"] - a) < 0.06 for a in ahead_from(at_40)),
              str([so_far, [round(a, 1) for a in ahead_from(at_40)], round(max(lengths), 3)])[:400])
        there = pictures(seg)
        st, hd, seg = call("GET", f"/hls/{sid}/seg-0.ts", raw=True)
        st2, hd, last = call("GET", f"/hls/{sid}/seg-{len(cuts) - 1}.ts", raw=True)
        st3, _, _ = call("GET", f"/hls/{sid}/seg-{len(cuts)}.ts", raw=True)
        check("seeking back to the top and on to the end works, and there is nothing past the end",
              (st, st2, st3) == (200, 200, 404) and seg[:1] == b"G" and last[:1] == b"G", str((st, st2, st3)))
        st, hd, seg = call("GET", f"/hls/{sid}/seg-{at_40}.ts", raw=True)
        check("a segment is the same whichever run made it: started there, or come to from the top",
              st == 200 and there.count("K") >= 1 and pictures(seg) == there, f"{len(there.splitlines())} and {len(pictures(seg).splitlines())} packets")
        check("a copy is listed as one", [s.get("copy") for s in get("/sessions")["sessions"]] == [True], str(get("/sessions")))
        counted = get(f"/plays/{sid}").get("flow", {})
        copy_word = p.get("variant")
        check("a picture passed on is counted as it goes out, as a conversion is; it has a word of its own, and the whole of it comes to about what the file does",
              p.get("play") == sid and len(copy_word or "") == 16 and tc.get("segments") == len(cuts) and counted.get("requests", 0) >= 4
              and counted.get("bytes", 0) > 0 and counted.get("ahead", -1) >= 0 and counted.get("estimate") is True
              and mfile["size"] * 0.5 < counted.get("total", 0) <= mfile["size"] * 1.2, str([copy_word, tc, counted, mfile["size"]])[:400])
        want, got = frames_of(mpath), frames_of(f"{api}/hls/{sid}/master.m3u8")
        check("every frame of the film comes through the stream as it is in the file", len(want) > 2000 and got == want, f"{len(got)} frames of {len(want)}")
        call("DELETE", f"/hls/{sid}")
        making = [e for e in matrix["extras"] if e["extra_type"] == "behindthescenes"][0]
        p = call("POST", f"/files/{making['id']}/playback", {"caps": WEB})
        check("sound every device plays is passed on as well", p.get("method") == "hls" and p["transcode"].get("copy") is True and p["transcode"].get("audio_copy") is True, str(p)[:300])
        st, hd, seg = call("GET", f"/hls/{p['session']}/seg-0.ts", raw=True)
        with open(os.path.join(tmp, "segment.ts"), "wb") as out:
            out.write(seg)
        check("and arrives as the AAC it was", ffprobe("-show_entries", "stream=codec_name", "-of", "csv=p=0", os.path.join(tmp, "segment.ts")).split()[:2] == ["h264", "aac"])
        call("DELETE", f"/hls/{p['session']}")
        call("PUT", "/settings", {"transcode.copy": "off"})
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB})
        check("passing pictures on can be switched off", p.get("method") == "hls" and p["transcode"].get("copy") is False and get("/settings").get("transcode.copy") == "off", str(p)[:200])
        call("DELETE", f"/hls/{p['session']}")
        call("PUT", "/settings", {"transcode.copy": "auto"})
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB, "quality": "240"})
        check("a lower quality asks for a new picture", p["transcode"].get("copy") is False and p["transcode"]["height"] == 240, str(p.get("transcode")))
        call("DELETE", f"/hls/{p['session']}")
        p = call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB, "audio": 1, "start": 40, "force_transcode": True})
        check("incompatible files are converted", p.get("method") == "hls" and p["audio_selected"] == 1 and p["transcode"].get("copy") is False, str(p)[:200])
        check("a conversion's word is not that of the film's own picture: their pieces are cut at other places",
              len(p.get("variant", "")) == 16 and p["variant"] != copy_word, str([p.get("variant"), copy_word]))
        sid = p["session"]
        st, hd, playlist = call("GET", f"/hls/{sid}/index.m3u8", raw=True)
        segments = [l for l in playlist.decode().splitlines() if l.startswith("seg-")]
        check("the playlist covers the whole film", len(segments) == 23 and playlist.decode().rstrip().endswith("#EXT-X-ENDLIST"), str(len(segments)))
        t = time.time()
        st, hd, seg = call("GET", f"/hls/{sid}/seg-10.ts", raw=True)
        check("the encoder starts at the requested position", st == 200 and seg[:1] == b"G" and len(seg) > 10_000, f"{st} in {time.time() - t:.1f}s")
        went_out = len(seg)
        st, hd, seg = call("GET", f"/hls/{sid}/seg-2.ts", raw=True)
        check("seeking backwards restarts the encoder", st == 200 and seg[:1] == b"G")
        went_out += len(seg)
        st, hd, seg = call("GET", f"/hls/{sid}/seg-22.ts", raw=True)
        check("the last segment is served", st == 200 and seg[:1] == b"G")
        went_out += len(seg)
        st, _, _ = call("GET", f"/hls/{sid}/seg-23.ts", raw=True)
        check("segments past the end do not exist", st == 404)
        counted = get(f"/plays/{sid}")
        check("a conversion is counted by its segments, with how far ahead of the player it is",
              p.get("play") == sid and counted.get("method") == "hls" and counted.get("flow", {}).get("requests") == 3
              and counted["flow"].get("bytes") == went_out and counted["flow"].get("ahead", -1) >= 0, str([counted, went_out])[:300])
        # Ninety seconds at 360p: 1141 kilobits a second at most, and less for a picture this easy to encode.
        most = 1141 * 125 * 90
        check("with a reckoning of what the whole conversion comes to: its rate for the film's length at most, less as the segments made weigh less",
              counted["flow"].get("estimate") is True and went_out < counted["flow"].get("total", 0) < most, str([counted["flow"], most]))
        call("DELETE", f"/hls/{sid}")
        check("sessions are closed", get("/sessions")["sessions"] == [])
        check("and counted no longer", get(f"/plays/{sid}").get("http_error") == 404)
        heat = get(f"/items/{movies['Heat']['id']}")["files"][0]
        p = call("POST", f"/files/{heat['id']}/playback", {"caps": WEB})
        st, hd, seg = call("GET", f"/hls/{p['session']}/seg-0.ts", raw=True)
        check("HDR HEVC is converted (tone-mapped when ffmpeg can)", st == 200 and seg[:1] == b"G", str(p.get("transcode")))
        call("DELETE", f"/hls/{p['session']}")

        st, hd, vtt = call("GET", f"/files/{mfile['id']}/subtitles/s0.vtt", raw=True)
        check("Windows-1251 subtitles become WebVTT", st == 200 and "Проснись" in vtt.decode() and vtt.startswith(b"WEBVTT"))
        st, hd, vtt = call("GET", f"/files/{mfile['id']}/subtitles/e3.vtt", raw=True)
        check("embedded subtitles are extracted", st == 200 and "Wake up, Neo" in vtt.decode())

        def cues(text):
            # (start ms, end ms, words) of each cue; ffmpeg leaves the hours out of a time under an hour.
            import re as rx  # main imports re itself further down, which hides the module's own here
            def ms(t):
                *hm, sec = t.split(":")
                return round(((int(hm[-2]) if len(hm) == 2 else 0) * 3600 + int(hm[-1]) * 60 + float(sec)) * 1000)
            found = rx.findall(r"([\d:.]+) --> ([\d:.]+)[^\n]*\n(.+?)(?:\n\n|\Z)", text.replace("\r", ""), rx.S)
            return [(ms(a), ms(b), " ".join(w.split())) for a, b, w in found]
        theirs = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-i", mpath, "-map", "0:3", "-f", "webvtt", "-"], capture_output=True, text=True).stdout
        mine, theirs = cues(vtt.decode()), cues(theirs)
        check("read line by line where the film's index says, not out of the whole film, they say what ffmpeg says at the same times",
              len(mine) == len(theirs) > 0 and all(a[2] == b[2] and abs(a[0] - b[0]) <= 50 and abs(a[1] - b[1]) <= 50 for a, b in zip(mine, theirs)),
              str([mine[:2], theirs[:2]]))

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

        # A film nobody means to finish is taken out of the row: its place stays, and watching it again brings it back.
        bunny_id = movies["Big Buck Bunny"]["id"]
        in_row = lambda: [i["title"] for i in get("/home")["resume"]]
        taken = call("POST", f"/items/{bunny_id}/aside")
        bunny_state = get(f"/items/{bunny_id}")["state"]
        check("a film taken out of continue watching is out of the row, its place kept",
              taken == {"ok": True, "aside": True} and in_row() == [] and bunny_state.get("aside") is True and bunny_state["position"] == 30 and bunny_state["played"] is False,
              str(taken) + str(bunny_state))
        put_back = call("DELETE", f"/items/{bunny_id}/aside")
        check("put back, it is in the row as it was, and says nothing of having been out",
              put_back == {"ok": True, "aside": False} and in_row() == ["Big Buck Bunny"] and "aside" not in get(f"/items/{bunny_id}")["state"], str(put_back))
        last_seen = get(f"/items/{bunny_id}")["state"]["updated_at"]
        time.sleep(1.1)  # taken out after it was last watched: a second apart
        call("POST", f"/items/{bunny_id}/aside")
        call("POST", f"/items/{bunny_id}/progress", {"position": 28, "duration": 60, "at": last_seen})
        late_row, late_place = in_row(), get(f"/items/{bunny_id}")["state"]
        call("POST", f"/items/{bunny_id}/progress", {"position": 35, "duration": 60})
        bunny_state = get(f"/items/{bunny_id}")["state"]
        check("a late word of watching before it was taken out moves its place and leaves it out; watched again, it is back by itself",
              late_row == [] and late_place["position"] == 28 and late_place.get("aside") is True
              and in_row() == ["Big Buck Bunny"] and "aside" not in bunny_state and bunny_state["position"] == 35, str(late_row) + str(late_place) + str(bunny_state))
        never_begun = call("POST", f"/items/{sol}/aside")
        check("a film never begun has no place in the row to lose, and a film that is not there is not found",
              never_begun == {"ok": True, "aside": False} and call("POST", "/items/999999/aside", raw=True)[0] == 404
              and call("DELETE", "/items/999999/aside", raw=True)[0] == 404, str(never_begun))
        call("POST", f"/items/{bunny_id}/progress", {"position": 30, "duration": 60})

        print("Guards")
        st, _, _ = call("GET", "/ping", headers={"Host": "attacker.example.com"}, raw=True)
        check("foreign Host headers are refused", st == 403)
        st, _, _ = call("POST", "/scan", {}, headers={"Origin": "http://evil.example"}, raw=True)
        check("cross-site requests are refused", st == 403)
        # The screens an app carries inside itself: files on the television, which only watch.
        file_page, asks = {"Origin": "file://"}, {"Access-Control-Request-Method": "POST"}
        st, hd, _ = call("OPTIONS", "/devices", headers={**file_page, **asks}, raw=True)
        check("an app's own page may use the API", st == 204 and hd.get("Access-Control-Allow-Origin") == "*"
              and "authorization" in (hd.get("Access-Control-Allow-Headers") or ""), f"{st} {hd}")
        st, hd, body = call("GET", "/auth/me", headers=file_page, raw=True)
        me = json.loads(body)
        check("and only watches, paired or not", me["role"] == "viewer" and hd.get("Access-Control-Allow-Origin") == "*", str(me)[:200])
        check("it changes nothing", call("POST", "/scan", {}, headers=file_page, raw=True)[0] == 403)
        st, _, body = call("POST", "/devices", {"name": "A set", "platform": "tizen"}, headers=file_page, raw=True)
        paired = json.loads(body)
        check("it pairs", st == 200 and bool(paired.get("token")), f"{st} {body[:120]}")
        for what, headers in (("another site", {"Origin": "http://evil.example"}), ("a frame of any site", {"Origin": "null"})):
            st, hd, _ = call("OPTIONS", "/devices", headers={**headers, **asks, "Access-Control-Request-Headers": "x-kinoteka-app"}, raw=True)
            refused = call("POST", "/devices", {"name": "x", "platform": "tizen"}, headers=headers, raw=True)[0]
            readable = call("GET", "/auth/me", headers=headers, raw=True)[1].get("Access-Control-Allow-Origin")
            check(f"{what} neither pairs, nor is told it may ask, nor reads an answer",
                  st >= 400 and hd.get("Access-Control-Allow-Origin") is None and refused == 403 and readable is None, f"{st} {refused} {readable}")
        st, _, body = call("POST", "/devices", {"name": "An older set", "platform": "tizen"}, headers={"Origin": "null", "X-Kinoteka-App": "tizen"}, raw=True)
        check("an older set, whose app's page has no origin, pairs by the app's header", st == 200, f"{st} {body[:120]}")
        for d in call("GET", "/devices")["devices"]:
            if d["platform"] == "tizen":
                call("DELETE", f"/devices/{d['id']}")
        picture = next(m["images"][k] for m in movies.values() for k in ("poster", "backdrop") if m["images"].get(k)).replace("/api/v1", "")
        joined = picture + ("&" if "?" in picture else "?")
        rule = lambda path: call("GET", path, raw=True)[1].get("Cross-Origin-Resource-Policy")
        check("a picture is shown on another page only with the server's pass in its address",
              (rule(picture), rule(joined + "pass=" + me["pass"]), rule(joined + "pass="), rule(joined + "pass=wrong")) ==
              ("same-origin", "cross-origin", "same-origin", "same-origin"))
        r = call("GET", f"/items/{movies['Heat']['id']}/fetch/search")
        check("offline mode blocks fetching", r.get("http_error") == 403, str(r)[:120])
        r = call("POST", "/update/check")
        check("offline mode blocks update checks", "offline" in (r["state"]["error"] or ""))
        tv_off = get("/live")
        r = call("POST", "/live/sources", {"url": "http://tv.example/key/playlist.m3u8"})
        check("offline mode has no live television: nothing is fetched for it",
              tv_off.get("enabled") is False and tv_off.get("watchable") is False and tv_off.get("channels") == 0
              and r.get("http_error") == 403 and "offline" in r.get("body", ""), str(tv_off)[:160] + str(r)[:160])

        print("What the server has been doing")
        ops = get("/ops")
        kinds = {k["kind"]: k for k in ops["kinds"]}
        check("every answer is counted by what was asked for, with its bytes and how long it was waited for",
              ops["hour"]["requests"] == ops["total"]["requests"] > 100 and ops["hour"]["sent"] == ops["total"]["sent"] > 500_000
              and kinds["data"]["requests"] > 50 and kinds["pictures"]["requests"] >= 3 and kinds["pictures"]["sent"] > 1000
              and kinds["media"]["requests"] >= 5 and kinds["media"]["sent"] > 100_000
              and sum(k["requests"] for k in ops["kinds"]) == ops["hour"]["requests"]
              and ops["hour"]["usual_ms"] is not None and ops["hour"]["long_ms"] >= ops["hour"]["usual_ms"]
              and ops["minutes"][-1]["ago"] == 0 and sum(m["requests"] for m in ops["minutes"]) == ops["hour"]["requests"]
              and sum(m["sent"] for m in ops["minutes"]) == ops["hour"]["sent"], str(ops["hour"]) + str({k: (v["requests"], v["sent"]) for k, v in kinds.items()}))
        call("GET", "/ping", headers={"Host": "attacker.example.com"}, raw=True)
        call("GET", "/no-such-thing")
        later = get("/ops")
        check("what was turned away is counted, and looking at the count is not",
              later["total"]["requests"] == ops["total"]["requests"] + 2 and get("/ops")["total"]["requests"] == later["total"]["requests"],
              f'{ops["total"]["requests"]} then {later["total"]["requests"]}')
        check("what failed is counted apart: a refusal is the asker's doing, not the server's", later["total"]["failed"] == 0, str(later["total"]))
        held = [h for d in ops["disks"] for h in d["holds"]]
        check("the disks the data and the libraries are on are told once each, with the room on them",
              sorted(held) == ["Home videos", "Movies", "Photos", "Shows", "data"] and len(ops["disks"]) <= 2
              and all(d["total"] >= d["free"] > 0 for d in ops["disks"])
              and [k["what"] for k in ops["kept"]] == ["database", "artwork", "cache", "conversions"] and ops["kept"][0]["bytes"] > 10_000
              and ops["kept"][2]["bytes"] > 0, str(ops["disks"]) + str(ops["kept"]))
        check("…and what the machine is busy with right now",
              ops["now"]["cores"] >= 1 and ops["now"]["scanning"] == 0 and isinstance(ops["now"]["playing"], int) and isinstance(ops["now"]["converting"], int)
              and ops["uptime"] >= 1 and ops["version"] and ops["started_at"] > 1_700_000_000, str(ops["now"]))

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

        print("Paired devices")
        # An app pairs at home and gets a token of its own; from outside it comes in over the server's own TLS, whose
        # certificate it learnt at home. Outside connections look outside here because of the proxy header.
        import hashlib, ssl
        unverified = ssl.create_default_context()
        unverified.check_hostname, unverified.verify_mode = False, ssl.CERT_NONE

        def over_tls(method, path, body=None, headers=None):
            data_bytes = json.dumps(body).encode() if body is not None else None
            h = {"Content-Type": "application/json"} if body is not None else {}
            h.update(headers or {})
            req = urllib.request.Request(f"https://127.0.0.1:{port}/api/v1" + path, data=data_bytes, headers=h, method=method)
            try:
                with urllib.request.urlopen(req, timeout=60, context=unverified) as r:
                    return json.loads(r.read() or b"null")
            except urllib.error.HTTPError as e:
                payload = e.read()
                return {"http_error": e.code, "body": payload.decode(errors="replace")}

        paired = call("POST", "/devices", {"name": "Smoke iPhone", "platform": "ios"})
        token = paired.get("token", "")
        with socket.create_connection(("127.0.0.1", port)) as raw_socket:
            with unverified.wrap_socket(raw_socket) as tls_socket:
                presented = hashlib.sha256(tls_socket.getpeercert(binary_form=True)).hexdigest()
        check("an app pairs at home: a token, and the certificate it will trust outside",
              token.startswith("kd_") and paired.get("device", {}).get("outside") is True
              and paired.get("outside", {}).get("certificate") == presented and paired["outside"].get("port") == port
              and paired.get("server", {}).get("name"), str(paired)[:300])
        phone = {"Authorization": "Bearer " + token}
        who = call("GET", "/auth/me", headers=phone)
        check("at home the server knows the app as that device, which only watches",
              who.get("device", {}).get("name") == "Smoke iPhone" and who.get("role") == "viewer", str(who)[:200])
        check("an app manages nothing", [call(m, q, headers=phone).get("http_error") for m, q in [("GET", "/settings"), ("GET", "/devices")]] == [403, 403])
        tmdb_key = call("GET", "/calendar/key", headers=phone)
        check("an app may ask for the server's TMDB key, for its own calendar; an offline server has none to give, and a browser is told no",
              tmdb_key == {"key": None, "source": None} and call("GET", "/calendar/key").get("http_error") == 403, str(tmdb_key))
        check("an app is not given the photos",
              all(l["kind"] != "photos" for l in call("GET", "/libraries", headers=phone).get("libraries", []))
              and call("GET", "/items?kind=photo,video&library=3", headers=phone).get("total") == 0
              and call("GET", f"/items/{photos[0]['id']}", headers=phone).get("http_error") == 403
              and call("GET", f"/items/{clip['id']}/thumb", headers=phone).get("http_error") == 403
              and call("GET", "/items/" + str(photos[0]["id"]) + "/photo", headers=phone).get("http_error") == 403)
        away = {**outside, **phone}
        plain = call("GET", "/home", headers=away)
        check("from outside, a device over plain HTTP is turned away", plain.get("http_error") == 403 and "https" in plain.get("body", ""), str(plain)[:200])
        tls_home = over_tls("GET", "/home", headers=away)
        check("from outside, a device over the server's TLS watches", "rows" in tls_home, str(tls_home)[:200])
        check("pairing happens at home only", over_tls("POST", "/devices", {"name": "x"}, headers=owner).get("http_error") == 403)
        second = call("POST", "/devices", {"name": "", "platform": "roku"})
        roku = {**outside, "Authorization": "Bearer " + second.get("token", "")}
        refused = over_tls("GET", "/home", headers=roku)
        check("the next device waits for the owner to allow it out", second.get("device", {}).get("outside") is False
              and second["device"].get("name") == "Roku" and refused.get("http_error") == 403 and '"device":true' in refused.get("body", ""), str(refused)[:200])
        call("PUT", f"/devices/{second['device']['id']}", {"outside": True, "name": "Living room"}, headers=owner)
        check("once allowed, it watches from outside", "rows" in over_tls("GET", "/home", headers=roku))
        lg = call("POST", "/devices", {"name": "", "platform": "webos"}).get("device", {})
        samsung = call("POST", "/devices", {"name": "", "platform": "tizen"}).get("device", {})
        other_tv = call("POST", "/devices", {"name": "", "platform": "tv"}).get("device", {})
        check("a television that pairs is named for what it is and stays at home",
              (lg.get("name"), lg.get("outside"), samsung.get("name"), samsung.get("outside"), other_tv.get("name"), other_tv.get("outside"))
              == ("LG TV", False, "Samsung TV", False, "Television", False), f"{lg} {samsung} {other_tv}")
        for tv in (lg, samsung, other_tv):
            call("DELETE", f"/devices/{tv.get('id')}", headers=owner)
        started = over_tls("POST", f"/files/{mfile['id']}/playback", {"caps": {"containers": ["mp4", "mkv"], "video": ["h264", "hevc"], "audio": ["aac"]}}, headers=roku)
        listed = call("GET", "/devices", headers=owner).get("devices", [])
        living = [d for d in listed if d["name"] == "Living room"]
        check("the owner sees each device, where it was and what it watched",
              len(listed) == 2 and living and living[0]["recent"][0]["title"] == "The Matrix" and living[0]["recent"][0]["outside"] is True
              and living[0].get("outside_seen") and started.get("method"), str(listed)[:300])
        # The Matrix is larger than a conversion of a picture its size may be. Passing its picture on is free at home;
        # away from home it would send more than converting it does, so there it is converted, as it always was.
        only_mp4 = {"caps": {"containers": ["mp4"], "video": ["h264"], "audio": ["aac"]}}
        far = over_tls("POST", f"/files/{mfile['id']}/playback", only_mp4, headers=away)
        near = call("POST", f"/files/{mfile['id']}/playback", only_mp4, headers=phone)
        check("away from home a film larger than a conversion is converted, so no more is sent than before; at home its picture is passed on",
              far.get("transcode", {}).get("copy") is False and any("away from home" in r for r in far.get("reasons", []))
              and near.get("transcode", {}).get("copy") is True and not any("away from home" in r for r in near.get("reasons", [])),
              f"{str(far)[:300]} | {str(near)[:300]}")
        for asked in (far, near):
            if asked.get("session"):
                call("DELETE", f"/hls/{asked['session']}")
        call("PUT", "/access", {"outside": "devices"})
        st, _, body = call("POST", "/auth/login", {"name": "guest", "password": "watching films only"}, headers=outside, raw=True)
        check("devices-only: signing in from outside is refused, paired devices still come in",
              st == 403 and "rows" in over_tls("GET", "/home", headers=roku), f"{st} {body[:120]}")
        call("PUT", "/access", {"outside": "signin"})
        call("DELETE", f"/devices/{second['device']['id']}", headers=owner)
        check("an unpaired device is cut off at once", over_tls("GET", "/home", headers=roku).get("http_error") == 401)

        print("Guest passes")
        # A phone the owner lets share hands out a pass; somebody else's phone redeems it from outside, watches until it
        # ends, and is cut off when it is taken back.
        import base64 as b64
        refused_make = call("POST", "/devices/passes", {"lasts": "hour"}, headers=phone).get("http_error")
        mine_self = call("GET", "/devices/self", headers=phone).get("device", {})
        let_share = call("PUT", "/devices/self", {"share": True}, headers=phone)
        made = call("POST", "/devices/passes", {"lasts": "hour", "label": "Anna"}, headers=phone)
        link = made.get("link", "")
        told = json.loads(b64.urlsafe_b64decode(link.split("#", 1)[-1] + "=" * (-len(link.split("#", 1)[-1]) % 4)) or b"{}") if "#" in link else {}
        check("a phone hands out guest passes once it may: at home with the home network open it lets itself",
              refused_make == 403 and mine_self.get("share") is False and mine_self.get("may_let_share") is True and let_share.get("ok") is True
              and made.get("key", "").startswith("kp_") and link.startswith("https://kinotk.com/join#") and made.get("pass", {}).get("state") == "waiting"
              and told.get("key") == made.get("key") and told.get("server", {}).get("id") and told.get("outside", {}).get("certificate") == presented
              and told.get("until") == made["pass"].get("ends_at") and told.get("home", "").startswith("http://127.0.0.1"), str(made)[:300] + str(told)[:300])
        call("PUT", "/access", {"outside": "devices"})
        guest_join = {"key": made.get("key", ""), "name": "Anna's phone", "platform": "android"}
        plain_redeem = call("POST", "/devices/redeem", guest_join, headers=outside).get("http_error")
        wrong = over_tls("POST", "/devices/redeem", {**guest_join, "key": "kp_" + "x" * 43}, headers=outside)
        joined = over_tls("POST", "/devices/redeem", guest_join, headers=outside)
        guest_phone = {**outside, "Authorization": "Bearer " + joined.get("token", "")}
        again = over_tls("POST", "/devices/redeem", {**guest_join, "name": "Someone else"}, headers=outside)
        check("somebody else's phone redeems the pass from outside over the server's TLS, once; a wrong key or plain HTTP gets nobody in",
              plain_redeem == 403 and wrong.get("http_error") == 403 and joined.get("token", "").startswith("kd_")
              and joined.get("device", {}).get("guest") is True and joined["device"].get("ends_at") == made["pass"].get("ends_at")
              and again.get("http_error") == 403 and "used already" in again.get("body", ""), str(joined)[:300] + str(again)[:200])
        guest_pin = over_tls("POST", "/calendar/wanted", {"tmdb": 603, "title": "The Matrix"}, headers=guest_phone)
        guest_save = over_tls("POST", "/portal/save", {"id": 1}, headers=guest_phone)
        check("the guest watches from outside, as a paired phone does, and hands out nothing, pins nothing, saves nothing",
              "rows" in over_tls("GET", "/home", headers=guest_phone)
              and over_tls("POST", "/devices/passes", {"lasts": "hour"}, headers=guest_phone).get("http_error") == 403
              and guest_pin.get("http_error") == 403 and "guest" in guest_pin.get("body", "")
              and guest_save.get("http_error") == 403 and "guest" in guest_save.get("body", ""), str(guest_pin)[:200] + str(guest_save)[:200])
        owner_sees = call("GET", "/devices/passes").get("passes", [])
        phone_sees = call("GET", "/devices/passes", headers=phone).get("passes", [])
        guests = [d for d in call("GET", "/devices").get("devices", []) if d.get("guest")]
        check("an admin sees every pass and its guest; a phone sees the passes it handed out",
              [p.get("state") for p in owner_sees] == ["in_use"] and owner_sees[0].get("device", {}).get("name") == "Anna's phone"
              and owner_sees[0].get("made_by") == "Smoke iPhone" and len(phone_sees) == 1
              and [(g.get("name"), g.get("outside"), g.get("ends_at") is not None) for g in guests] == [("Anna's phone", True, True)], str(owner_sees)[:300])
        back = call("DELETE", f"/devices/passes/{made.get('pass', {}).get('id')}", headers=phone)
        cut_off = over_tls("GET", "/home", headers=guest_phone).get("http_error")
        check("taking the pass back cuts its guest off at once", back.get("unpaired") is True and cut_off == 403, str(back) + str(cut_off))
        forever = call("POST", "/devices/passes", {"lasts": "always"})
        kept_on = over_tls("POST", "/devices/redeem", {"key": forever.get("key", ""), "platform": "ios"}, headers=outside)
        check("a pass may last until it is taken back", forever.get("pass", {}).get("ends_at") is None and kept_on.get("device", {}).get("ends_at") is None
              and kept_on["device"].get("name") == "iPhone", str(kept_on)[:200])
        call("DELETE", f"/devices/passes/{forever.get('pass', {}).get('id')}")
        call("PUT", "/devices/self", {"share": False}, headers=phone)
        call("PUT", "/access", {"outside": "signin"})

        print("Settings PIN")
        # At home with the home network open, a settings PIN keeps everyone but the browsers that entered it to watching.
        call("PUT", "/devices/self", {"share": True}, headers=phone)  # a phone that let itself share before there was a PIN
        pin_cookie = lambda hd: (hd.get("Set-Cookie") or "").split(";", 1)[0]
        st, hd, body = call("PUT", "/settings-pin", {"pin": "2468"}, raw=True)
        set_answer = json.loads(body or b"null") or {}
        entered = {"Cookie": pin_cookie(hd)}
        me_locked = get("/auth/me")
        me_entered = call("GET", "/auth/me", headers=entered)
        check("a settings PIN set at home keeps whoever has not entered it to watching; the browser that set it goes on managing",
              st == 200 and set_answer.get("set") is True and set_answer.get("stopped_sharing") == 1 and entered["Cookie"].startswith("kinoteka_settings=")
              and me_locked.get("role") == "viewer" and me_locked.get("can_manage") is False and me_locked.get("settings_pin") == {"set": True, "here": "locked"}
              and me_entered.get("role") == "admin" and me_entered.get("settings_pin") == {"set": True, "here": "entered"},
              str(set_answer) + str(me_locked.get("settings_pin")) + str(me_entered.get("settings_pin")))
        check("…so a guest on the Wi-Fi changes no setting and hands out no pass, and still watches",
              call("GET", "/settings").get("http_error") == 403 and call("POST", "/devices/passes", {"lasts": "hour"}).get("http_error") == 403
              and "rows" in get("/home") and call("GET", "/settings", headers=entered).get("http_error") is None)
        phone_self = call("GET", "/devices/self", headers=phone).get("device", {})
        no_pin = call("PUT", "/devices/self", {"share": True}, headers=phone).get("http_error")
        wrong_pin = call("PUT", "/devices/self", {"share": True, "pin": "1357"}, headers=phone).get("http_error")
        with_pin = call("PUT", "/devices/self", {"share": True, "pin": "2468"}, headers=phone)
        check("a phone that shared before the PIN stopped, and gives the PIN to share again",
              phone_self.get("share") is False and phone_self.get("may_let_share") is True and phone_self.get("share_needs_pin") is True
              and no_pin == 403 and wrong_pin == 403 and with_pin.get("ok") is True
              and call("POST", "/devices/passes", {"lasts": "hour"}, headers=phone).get("key", "").startswith("kp_"), str(phone_self) + str(with_pin))
        st, hd, _ = call("POST", "/settings-pin/enter", {"pin": "2468"}, raw=True)
        other = {"Cookie": pin_cookie(hd)}
        wrong_enter = call("POST", "/settings-pin/enter", {"pin": "0000"}).get("http_error")
        check("another browser enters the PIN and manages; a wrong PIN opens nothing",
              st == 200 and call("GET", "/settings", headers=other).get("http_error") is None and wrong_enter == 403)
        call("POST", "/settings-pin/leave", {}, headers=other)
        check("a browser locks its settings again", call("GET", "/settings", headers=other).get("http_error") == 403)
        st, hd, _ = call("PUT", "/settings-pin", {"pin": "1122", "current": "2468"}, headers=entered, raw=True)
        renewed = {"Cookie": pin_cookie(hd)}
        check("changing the PIN takes the current one, and locks every other browser",
              call("PUT", "/settings-pin", {"pin": "3344"}, headers=renewed).get("http_error") == 400 and st == 200
              and call("GET", "/settings", headers=renewed).get("http_error") is None and call("GET", "/settings", headers=entered).get("http_error") == 403)
        off = call("DELETE", "/settings-pin", {}, headers=owner)
        check("an admin signed in with a password takes it off without it, and home manages again",
              off.get("set") is False and get("/auth/me").get("settings_pin") == {"set": False, "here": None} and call("GET", "/settings").get("http_error") is None, str(off))
        for d in call("GET", "/devices/passes").get("passes", []):
            call("DELETE", f"/devices/passes/{d.get('id')}")
        call("PUT", "/devices/self", {"share": False}, headers=phone)

        call("PUT", "/access", {"home": "watch"})
        who = get("/auth/me")
        check("watch mode: home connections watch without sign-in", who["role"] == "viewer" and get("/home").get("http_error") is None, str(who)[:160])
        check("watch mode: managing needs an admin sign-in", call("PUT", "/settings", {"server.name": "x"}).get("http_error") == 403)
        r = call("DELETE", f'/users/{[u for u in call("GET", "/users", headers=owner)["users"] if u["name"] == "owner"][0]["id"]}', headers=owner)
        check("the last admin cannot be removed", r.get("http_error") == 400, str(r)[:160])
        # Every change of access runs the probe; the one that counts is the run after home went to watch mode.
        for _ in range(100):
            if os.path.exists(probe_file) and open(probe_file).read().split()[-2:] == ["403", "200"]:
                break
            time.sleep(0.1)
        probes = open(probe_file).read().split() if os.path.exists(probe_file) else []
        check("plugins keep full access through their own token", probes[-2:] == ["403", "200"], str(probes))
        call("PUT", "/access", {"home": "signin"}, headers=owner)
        check("sign-in mode: home connections must sign in too", get("/home").get("http_error") == 401)
        print("Televisions that find the library by DLNA")
        import html, re
        samsung = "SEC_HHP_[TV] Samsung Q60 Series (55)/1.0 UPnP/1.0"

        def dl(method, path, body=None, headers=None, limit=None):
            h = {"User-Agent": samsung, **(headers or {})}
            req = urllib.request.Request(base + path, data=body.encode() if body is not None else None, headers=h, method=method)
            try:
                with urllib.request.urlopen(req, timeout=60) as r:
                    return r.status, r.headers, r.read(limit) if limit else r.read()
            except urllib.error.HTTPError as e:
                return e.code, e.headers, e.read()

        def soap(service, action, args=""):
            envelope = ('<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
                        's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body>'
                        f'<u:{action} xmlns:u="urn:schemas-upnp-org:service:{service}:1">{args}</u:{action}></s:Body></s:Envelope>')
            return dl("POST", f"/dlna/control/{service}", envelope,
                      {"Content-Type": 'text/xml; charset="utf-8"', "SOAPACTION": f'"urn:schemas-upnp-org:service:{service}:1#{action}"'})

        def browse(obj, flag="BrowseDirectChildren", start=0, count=0):
            st, _, body = soap("ContentDirectory", "Browse", f"<ObjectID>{obj}</ObjectID><BrowseFlag>{flag}</BrowseFlag><Filter>*</Filter>"
                                                             f"<StartingIndex>{start}</StartingIndex><RequestedCount>{count}</RequestedCount><SortCriteria></SortCriteria>")
            text = body.decode(errors="replace")
            if st != 200:
                return st, text, None
            return st, html.unescape(re.search(r"<Result>(.*)</Result>", text, re.S).group(1)), int(re.search(r"<TotalMatches>(\d+)</TotalMatches>", text).group(1))

        st_off = dl("GET", "/dlna/description.xml")[0]
        dlna = call("GET", "/dlna", headers=owner)
        check("DLNA is off until someone switches it on", st_off == 404 and dlna.get("enabled") is False and dlna.get("running") is False, str(dlna)[:200])
        r = call("PUT", "/settings", {"dlna.enabled": True, "dlna.name": "Smoke library", "dlna.announce_to": "192.168.6.154, 192.168.6.154"}, headers=owner)
        bad = call("PUT", "/settings", {"dlna.announce_to": "8.8.8.8"}, headers=owner)
        settings = call("GET", "/settings", headers=owner)
        dlna = call("GET", "/dlna", headers=owner)
        silent = dl("GET", "/dlna/description.xml")[0]
        check("switched on, the server announces itself, but stays silent while everyone at home must sign in; only home addresses are taken",
              r.get("ok") is True and bad.get("http_error") == 400 and settings.get("dlna.enabled") is True
              and settings.get("dlna.announce_to") == "192.168.6.154" and dlna.get("running") is True and dlna.get("sign_in_at_home") is True
              and dlna.get("named") == ["192.168.6.154"] and silent == 404, str([settings.get("dlna.announce_to"), dlna, silent])[:300])
        call("PUT", "/access", {"home": "watch"}, headers=owner)
        search = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        search.settimeout(5)
        search.sendto(b'M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: "ssdp:discover"\r\nMX: 1\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n',
                      ("127.0.0.1", ssdp_port))
        try:
            answer = search.recv(2048).decode(errors="replace")
        except socket.timeout:
            answer = ""
        search.close()
        check("a television's search is answered with where the library describes itself",
              "ST: urn:schemas-upnp-org:device:MediaServer:1" in answer and f"LOCATION: http://127.0.0.1:{port}/dlna/description.xml" in answer, answer[:300])
        st, _, desc = dl("GET", "/dlna/description.xml")
        check("the description names the library and its services",
              st == 200 and b"<friendlyName>Smoke library</friendlyName>" in desc and b"<controlURL>/dlna/control/ContentDirectory</controlURL>" in desc
              and dl("GET", "/dlna/ContentDirectory.xml")[0] == 200 and dl("GET", "/dlna/icon/180.png")[1].get("Content-Type") == "image/png", desc[:300])
        st, top, total = browse("0")
        libs = {l["kind"]: l["id"] for l in call("GET", "/libraries", headers=owner)["libraries"]}
        check("the top folder holds the libraries of videos, never the photos",
              st == 200 and f'id="L{libs["movies"]}"' in top and f'id="L{libs["shows"]}"' in top and f'id="L{libs["homevideos"]}"' in top
              and f'id="L{libs["photos"]}"' not in top and total == top.count("<container "), top[:400])
        st, films, total = browse(f"L{libs['movies']}")
        res = re.search(r'<item id="I(\d+)"[^>]*><dc:title>The Matrix</dc:title>.*?<res protocolInfo="http-get:\*:([^:]+):DLNA\.ORG_OP=01;[^"]*"[^>]*>([^<]+)</res>', films, re.S)
        check("a library lists its films, each with the file as it is and the converted stream",
              st == 200 and total == 5 and res and res.group(1) == str(movies["The Matrix"]["id"]) and f"/dlna/media/{mfile['id']}/film." in res.group(3)
              and f"/dlna/media/{mfile['id']}/tv.ts" in films and "<upnp:albumArtURI" in films, films[:500])
        st, me, _ = browse(f"I{movies['The Matrix']['id']}", "BrowseMetadata")
        missing = soap("ContentDirectory", "Browse", "<ObjectID>I999999</ObjectID><BrowseFlag>BrowseMetadata</BrowseFlag>")
        check("a film answers for itself; one that is not there is UPnP's 701",
              st == 200 and f'parentID="L{libs["movies"]}"' in me and missing[0] == 500 and b"<errorCode>701</errorCode>" in missing[2], me[:200])
        url = res.group(3) if res else ""
        st, hd, head = dl("GET", url[len(base):], headers={"Range": "bytes=0-99"})
        check("a television fetches the film as it is, with DLNA's headers and byte ranges",
              st == 206 and len(head) == 100 and hd.get("transferMode.dlna.org") == "Streaming" and "DLNA.ORG_OP=01" in (hd.get("contentFeatures.dlna.org") or ""),
              str([st, dict(hd)])[:300])
        st, hd, ts = dl("GET", f"/dlna/media/{mfile['id']}/tv.ts", headers={"TimeSeekRange.dlna.org": "npt=1.0-"}, limit=188 * 4)
        check("or converted, from where it asks, as MPEG-TS",
              st == 200 and hd.get("Content-Type") == "video/mpeg" and (hd.get("TimeSeekRange.dlna.org") or "").startswith("npt=1.000-")
              and len(ts) == 188 * 4 and ts[0] == 0x47 and ts[188] == 0x47, str([st, dict(hd), ts[:8]])[:300])
        st, hd, poster = dl("GET", f"/dlna/art/{movies['The Matrix']['id']}/poster.jpg")
        check("and its poster", st == 200 and hd.get("Content-Type", "").startswith("image/") and len(poster) > 500, str([st, dict(hd)])[:200])
        # A television asks for the start of a film more than once before it plays: that is still one film.
        dl("GET", url[len(base):], headers={"Range": "bytes=0-99"})
        tvs = [d for d in call("GET", "/devices", headers=owner).get("devices", []) if d["platform"] == "dlna"]
        check("the television is listed with what it played, under the name it gives itself",
              len(tvs) == 1 and tvs[0]["name"] == "Samsung Q60 Series (55)" and tvs[0]["recent"]
              and tvs[0]["recent"][0]["what"] == "dlna" and tvs[0]["recent"][0]["title"] == "The Matrix", str(tvs)[:300])
        check("once, however many requests it made for the film", tvs and tvs[0]["played"] == 1, str(tvs)[:300])
        out_tv = call("PUT", f"/devices/{tvs[0]['id']}", {"outside": True}, headers=owner) if tvs else {}
        check("it plays at home only", out_tv.get("http_error") == 400, str(out_tv)[:200])
        st_photo = browse(f"L{libs['photos']}")[0]
        st_away = dl("GET", "/dlna/description.xml", headers=outside)[0]
        check("nothing for the photos, and nothing for outside", st_photo == 500 and st_away == 403, str([st_photo, st_away]))

        print("The adult PIN")
        # The Matrix is rated R by its NFO. The browser here watches without signing in; the phone is a paired app.
        play_matrix = lambda headers=None: call("POST", f"/files/{mfile['id']}/playback", {"caps": WEB}, headers=headers)
        pin = get("/pin")
        check("there is no PIN at first: everything plays", pin.get("on") is False and "http_error" not in play_matrix(), str(pin))
        check("setting it is for an admin", call("PUT", "/pin", {"pin": "2468"}).get("http_error") == 403)
        check("a PIN is digits", call("PUT", "/pin", {"pin": "24a8"}, headers=owner).get("http_error") == 400)
        pin = call("PUT", "/pin", {"pin": "2468", "age": 12}, headers=owner)
        check("it is set with an age, and says how many films and shows ask for it", pin.get("on") is True and pin.get("age") == 12 and pin.get("titles", 0) >= 1, str(pin))
        listed = {i["title"]: i for i in get("/items?kind=movie&limit=100")["items"]}
        check("a film rated above the age says it is locked, one without a rating says nothing",
              listed["The Matrix"].get("locked") is True and "locked" not in listed["Big Buck Bunny"], str({k: v.get("locked") for k, v in listed.items()}))
        refused = play_matrix()
        check("it asks for the PIN before it plays, naming the title", refused.get("http_error") == 403 and json.loads(refused["body"]).get("pin") is True
              and json.loads(refused["body"]).get("item") == movies["The Matrix"]["id"], str(refused)[:200])
        st, _, _ = call("GET", f"/files/{mfile['id']}/stream", headers={"Range": "bytes=0-99"}, raw=True)
        check("its file is not sent without it either", st == 403)
        check("a wrong PIN opens nothing", call("POST", "/pin/unlock", {"pin": "1111", "item": movies["The Matrix"]["id"]}).get("http_error") == 403
              and get(f"/pin?file={mfile['id']}").get("open") is False)
        opened = call("POST", "/pin/unlock", {"pin": "2468", "file": mfile["id"]})
        check("the PIN opens it, for a few hours, for whoever entered it", opened.get("ok") is True and opened.get("until", 0) > time.time() + 3600
              and get(f"/pin?file={mfile['id']}").get("open") is True and "http_error" not in play_matrix(), str(opened))
        check("…not for the phone", play_matrix(phone).get("http_error") == 403)
        episode = s1["children_items"][0]
        efile = get(f"/items/{episode['id']}")["files"][0]
        check("any title can be marked to ask for it: a show, for each of its episodes", call("PUT", f"/items/{bb['id']}", {"pin": True}, headers=owner).get("ok") is True
              and get(f"/items/{bb['id']}").get("pin") is True and get(f"/items/{episode['id']}").get("locked") is True
              and call("POST", f"/files/{efile['id']}/playback", {"caps": WEB}, headers=phone).get("http_error") == 403)
        opened = call("POST", "/pin/unlock", {"pin": "2468", "item": episode["id"]}, headers=phone)
        other = get(f"/items/{s1['children_items'][1]['id']}")["files"][0]
        check("an episode's PIN opens its whole show", opened.get("item") == bb["id"]
              and "http_error" not in call("POST", f"/files/{other['id']}/playback", {"caps": WEB}, headers=phone), str(opened))
        unmark = call("PUT", f"/items/{bb['id']}", {"pin": False}, headers=owner)
        check("letting a title go without it takes the PIN", unmark.get("http_error") == 403 and get(f"/items/{bb['id']}").get("pin") is True
              and call("PUT", f"/items/{movies['The Matrix']['id']}", {"content_rating": "PG"}, headers=owner).get("http_error") == 403, str(unmark)[:200])
        check("…with it, it goes", call("PUT", f"/items/{bb['id']}", {"pin": False, "pin_code": "2468"}, headers=owner).get("ok") is True
              and get(f"/items/{bb['id']}").get("pin") is False)
        picks = {get("/items?kind=movie&sort=random&limit=1")["items"][0]["title"] for _ in range(20)}
        check("a pick at random never takes a locked title", picks and "The Matrix" not in picks, str(picks))
        st, films, total = browse(f"L{libs['movies']}")
        locked_films = sum(1 for f in listed.values() if f.get("locked"))
        check("a television without the app does not see it, nor gets its file", st == 200 and "<dc:title>The Matrix</dc:title>" not in films
              and total == 5 - locked_films and dl("GET", url[len(base):], headers={"Range": "bytes=0-99"})[0] == 404, f"{total} {locked_films} {films[:300]}")
        check("the PIN is in no setting a client reads or writes", not any(k.startswith("pin") for k in call("GET", "/settings", headers=owner))
              and call("PUT", "/settings", {"pin.hash": "x"}, headers=owner).get("http_error") == 400)
        check("the age is changed only with the PIN", call("PUT", "/pin", {"age": 17}, headers=owner).get("http_error") == 400
              and call("PUT", "/pin", {"age": 17, "current": "2468"}, headers=owner).get("age") == 17
              and "locked" not in get(f"/items/{movies['The Matrix']['id']}"))
        call("PUT", "/pin", {"age": 12, "current": "2468"}, headers=owner)
        check("a change closes what was opened", play_matrix().get("http_error") == 403)
        tries = [call("POST", "/pin/unlock", {"pin": "0000", "item": movies["The Matrix"]["id"]}).get("http_error") for _ in range(6)]
        check("wrong PINs in a row make the next try wait, the right one too", tries == [403] * 5 + [429]
              and call("POST", "/pin/unlock", {"pin": "2468", "item": movies["The Matrix"]["id"]}).get("http_error") == 429, str(tries))
        status = subprocess.run([binary, "--data", data, "pin"], capture_output=True, text=True)
        off = subprocess.run([binary, "--data", data, "pin", "--off"], capture_output=True, text=True)
        time.sleep(6)  # a running server reads the PIN again every few seconds
        check("a forgotten PIN is taken off from the command line", "is on" in status.stdout and off.returncode == 0 and get("/pin").get("on") is False
              and "http_error" not in play_matrix(phone), status.stdout + off.stdout + off.stderr)
        check("taking it off from the web needs it", call("PUT", "/pin", {"pin": "1357"}, headers=owner).get("on") is True
              and call("DELETE", "/pin", {"pin": "2468"}, headers=owner).get("http_error") == 403
              and call("DELETE", "/pin", {"pin": "1357"}, headers=owner).get("on") is False)

        call("PUT", "/settings", {"dlna.enabled": False}, headers=owner)
        check("switched off, it is gone", dl("GET", "/dlna/description.xml")[0] == 404 and call("GET", "/dlna", headers=owner).get("running") is False)

        print("The pages for a television's browser")
        st, hd, tv_page = dl("GET", "/tv")
        # The page names each script by what is in it (`?v=` and the start of its hash), so a proxy's cache cannot pair a new page with old scripts.
        check("/tv leads to the television pages, with the web client's rules on what a page may load",
              st == 200 and re.search(rb'src="js/main\.js\?v=[0-9a-f]{12}"', tv_page) and "script-src 'self'" in (hd.get("Content-Security-Policy") or ""), f"{st} {tv_page[:120]}")
        named = [u.decode() for u in re.findall(rb'(?:src|href)="([^"]+)"', tv_page)]
        parts = [urllib.parse.urljoin("/tv/", u) for u in named]
        named_css = [u.decode() for u in re.findall(rb'url\("([^"]+)"\)', dl("GET", "/tv/tv.css")[2])]
        parts += [urllib.parse.urljoin("/tv/tv.css", u) for u in named_css]
        missing = [u for u in parts if dl("GET", u)[0] != 200]
        foreign = [u for u in named + named_css if "//" in u]
        check("every file the pages name is there, and none of them is anywhere else", len(parts) >= 14 and not missing and not foreign, f"{missing} {foreign}")
        st, hd, hello = dl("GET", "/tv/hello", headers={"Origin": "file://"})
        check("an app's first page, which is a file on the television, may ask whether a server with these pages is here",
              st == 200 and json.loads(hello) == {"product": "kinoteka", "tv": 1, "app": 1} and hd.get("Access-Control-Allow-Origin") == "*", f"{st} {hello[:120]}")
        check("and that is all it is: nothing is taken there", dl("POST", "/tv/hello", "{}", headers={"Content-Type": "application/json"})[0] in (403, 405))
        st, _, client = dl("GET", "/")
        sender = dl("GET", "/js/to-tv.js")[2]
        check("the web client's page starts with the script that sends a television, or a browser too old for it, to those pages",
              st == 200 and client.index(b'<script src="/js/to-tv.js">') < client.index(b'type="module"')
              and b"location.replace('/tv/')" in sender and b"Tizen|Web0S" in sender and b"=>" not in sender, f"{st}")
        call("PUT", "/access", {"home": "signin"}, headers=owner)

        print("Playing on a television")
        # The stand-in Chromecast speaks the Cast protocol over TLS, fetches what it is handed and reports that it plays.
        tv_log = os.path.join(tmp, "television.jsonl")
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            tv_port = s.getsockname()[1]
        fake_tv = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-chromecast.py"), "--bind", "127.0.0.1", "--port", str(tv_port),
                                    "--log", tv_log, "--name", "Smoke TV"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        fake_tv.stdout.readline()

        def tv_heard():
            try:
                return [json.loads(line) for line in open(tv_log)]
            except FileNotFoundError:
                return []

        def tv_now(headers, name="Smoke TV"):
            for t in call("GET", "/cast", headers=headers).get("tvs", []):
                if t["name"] == name:
                    return t.get("playing") or {}
            return {}

        def tv_until(headers, want, seconds=20, name="Smoke TV"):
            end = time.time() + seconds
            while time.time() < end:
                now = tv_now(headers, name)
                if now.get("state") == want:
                    return now
                time.sleep(0.25)
            return tv_now(headers, name)

        class StandInTv:
            """A stand-in television of its own, which a server is told of by its address: what it was handed, what it
            fetched, and how it plays. `forwarded`: it fetches as through a proxy in front of the server. `manage`: who
            adds and removes it, where whoever watches may not. `at`: its address; a second one beside another needs
            one of its own, as a server keeps one television an address."""

            def __init__(self, name, headers, forwarded=None, manage=None, at="127.0.0.1"):
                self.name, self.headers, self.manage = name, headers, manage or headers
                self.log = os.path.join(tmp, "television-" + name.lower().replace(" ", "-") + ".jsonl")
                with socket.socket() as sock:
                    sock.bind((at, 0))
                    self.port = sock.getsockname()[1]
                args = [sys.executable, os.path.join(ROOT, "scripts", "fake-chromecast.py"), "--bind", at, "--port", str(self.port),
                        "--log", self.log, "--name", name, "--id", hashlib.sha256(name.encode()).hexdigest()[:32]]
                self.process = subprocess.Popen(args + (["--forwarded", forwarded] if forwarded else []), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                self.process.stdout.readline()
                self.id = call("POST", "/cast/tvs", {"address": f"{at}:{self.port}", "name": name}, headers=self.manage).get("tv", {}).get("id")

            def heard(self, event="fetched", after=0):
                try:
                    lines = [json.loads(line) for line in open(self.log)]
                except FileNotFoundError:
                    lines = []
                return [e for e in lines if e["event"] == event][after:]

            def now(self):
                return tv_now(self.headers, self.name)

            def play(self, body, want="playing", seconds=30):
                """Plays on it, and waits for it to say so: the answer to the request, what plays, and what it fetched for it."""
                seen = len(self.heard())
                answer = call("POST", "/cast/play", {"tv": self.id, **body}, headers=self.headers)
                now, end = {}, time.time() + seconds
                while time.time() < end and "http_error" not in answer:
                    now = self.now()
                    if now.get("state") == want:
                        break
                    time.sleep(0.2)
                return answer, now, {e["kind"]: e for e in self.heard(after=seen)}

            def control(self, action, **more):
                return call("POST", "/cast/control", {"tv": self.id, "action": action, **more}, headers=self.headers)

            def said(self):
                """Everything it heard and fetched, as written down."""
                try:
                    return open(self.log).read()
                except FileNotFoundError:
                    return ""

            def close(self):
                call("DELETE", f"/cast/tvs/{self.id}", headers=self.manage)
                self.process.terminate()

        try:
            added = call("POST", "/cast/tvs", {"address": f"127.0.0.1:{tv_port}", "name": "Smoke TV"}, headers=owner)
            refused = call("POST", "/cast/tvs", {"address": f"127.0.0.1:{port}"}, headers=owner)
            check("a television is added by its address once it answers as one; a web server is not one",
                  added.get("tv", {}).get("name") == "Smoke TV" and refused.get("http_error") == 400, str([added, refused])[:300])
            tv_id = added.get("tv", {}).get("id")
            # Home connections must sign in by now: the television, which cannot, gets in with the key in its address.
            # Who asks it to play is a viewer, signed in.
            at_home = guest
            started = call("POST", "/cast/play", {"tv": tv_id, "file": mfile["id"], "start": 6}, headers=at_home)
            playing = tv_until(at_home, "playing")
            fetched = {e["kind"]: e for e in tv_heard() if e["event"] == "fetched"}
            check("a film that needs converting plays on the television, which fetches it without signing in, open to the page it plays in",
                  started.get("tv") == tv_id and started.get("playing", {}).get("state") == "starting"
                  and playing.get("converted") is True and playing.get("by") == "guest"
                  and all(fetched.get(k, {}).get("status") == 200 and fetched[k].get("cors") == "*" for k in ("master", "index", "segment")),
                  str([started, playing, fetched])[:600])
            # The remote is told how the film travels. The television answers a sign of life within the first seconds.
            for _ in range(40):
                playing = tv_now(at_home)
                if (playing.get("flow") or {}).get("tv_ms"):
                    break
                time.sleep(0.25)
            flow = playing.get("flow") or {}
            # The film's own picture is what goes out, repackaged: the whole of it comes to about the file's own size.
            check("the remote is told how the film travels: what the television fetched, how fast, how far ahead the stream is made and how far away the television",
                  flow.get("bytes") == fetched.get("segment", {}).get("bytes") and flow.get("requests") == 1 and "kbps" in flow and "wait_ms" in flow
                  and flow.get("ahead", -1) >= 0 and flow.get("tv_ms", 0) >= 1 and flow.get("estimate") is True
                  and 0 < flow.get("total", 0) <= mfile["size"] * 1.2, str([flow, mfile["size"]]))
            check("and what picture goes out: the server's choice, which is the film's own picture repackaged, with the qualities that can be asked for instead",
                  playing.get("quality") == "auto" and playing.get("qualities") == [360] and (playing.get("transcode") or {}).get("height") == 360
                  and playing["transcode"].get("copy") is True and playing["transcode"].get("video_kbps") == playing.get("source", {}).get("kbps")
                  and len(playing.get("variant", "")) == 16 and playing["source"].get("codec") == "h264"
                  and playing["source"].get("height") == 360, str(playing)[:500])
            call("POST", "/cast/control", {"tv": tv_id, "action": "pause"}, headers=at_home)
            paused = tv_until(at_home, "paused", 5)
            call("POST", "/cast/control", {"tv": tv_id, "action": "seek", "position": 40}, headers=at_home)
            time.sleep(0.6)
            check("the remote pauses and seeks it", paused.get("state") == "paused" and abs(tv_now(at_home).get("position", 0) - 40) < 1, str([paused, tv_now(at_home)]))
            # A quality has a rate, which only a conversion keeps to: asked for by name, the film is converted, at its own size too.
            call("POST", "/cast/play", {"tv": tv_id, "file": mfile["id"], "start": 40, "quality": "360"}, headers=at_home)
            by_name = tv_until(at_home, "playing")
            check("asked for a quality by name, the television is sent a conversion at that quality's rate, under another word than the film's own picture",
                  by_name.get("quality") == "360" and (by_name.get("transcode") or {}).get("copy") is False and by_name["transcode"].get("video_kbps") == 900
                  and len(by_name.get("variant", "")) == 16 and by_name["variant"] != playing.get("variant")
                  and 0 < by_name.get("flow", {}).get("total", 0) <= most * 1.25, str(by_name)[:500])
            call("POST", f"/cast/play", {"tv": tv_id, "file": bunny["id"], "start": 0}, headers=at_home)
            direct = tv_until(at_home, "playing")
            files = [e for e in tv_heard() if e["event"] == "fetched" and e["kind"] == "file"]
            check("a film the television plays as it is goes as it is, over the same connection",
                  direct.get("converted") is False and files and files[-1]["status"] == 206 and len([e for e in tv_heard() if e["event"] == "connected"]) == 2,
                  str([direct, files])[:400])
            check("as it is, its bytes are counted the same, with no conversion to speak of",
                  direct.get("transcode") is None and direct.get("quality") == "auto" and direct.get("qualities") == [720, 480, 360]
                  and direct.get("flow", {}).get("bytes") == files[-1]["bytes"] == 65536 and "ahead" not in direct["flow"]
                  and direct["flow"].get("total") == bunny["size"] and direct["flow"].get("estimate") is False, str(direct)[:400])
            # A lower quality: the same film is handed over again, converted down, from where it was.
            lower = call("POST", "/cast/play", {"tv": tv_id, "file": bunny["id"], "start": 20, "quality": "480"}, headers=at_home)
            low = tv_until(at_home, "playing")
            segments = [e for e in tv_heard() if e["event"] == "fetched" and e["kind"] == "segment"]
            check("asked for a lower quality, the television is handed the film again, converted down to it, from the same place",
                  lower.get("playing", {}).get("quality") == "480" and low.get("converted") is True and low.get("quality") == "480"
                  and (low.get("transcode") or {}).get("height") == 480 and low["transcode"].get("width") == 854 and low["transcode"].get("video_kbps") == 1800
                  and 20 <= low.get("position", 0) < 26 and segments and segments[-1]["url"].endswith("/seg-5.ts")
                  and low.get("flow", {}).get("bytes") == segments[-1]["bytes"], str([lower, low, segments[-1:]])[:600])
            too_much = call("POST", "/cast/play", {"tv": tv_id, "file": bunny["id"], "start": 20, "quality": "2160"}, headers=at_home)
            check("a quality above the film's own is the film as it is, the server's own choice", too_much.get("playing", {}).get("converted") is False
                  and too_much["playing"].get("quality") == "auto" and tv_until(at_home, "playing").get("transcode") is None, str(too_much)[:300])
            call("POST", "/cast/control", {"tv": tv_id, "action": "stop"}, headers=at_home)
            stopped = tv_until(at_home, "stopped", 8)
            time.sleep(1.5)
            gone = call("GET", "/cast/media/" + fetched.get("master", {}).get("url", "x/x/x/x/x/x/x").split("/cast/media/")[-1], raw=True)[0]
            seen = open(events_file).read().splitlines() if os.path.exists(events_file) else []
            check("stopped from here, the television closes its player, the address it had stops working, and plugins hear of it",
                  stopped.get("state") == "stopped" and ("media", "STOP") in [(e.get("ns"), e.get("type")) for e in tv_heard()] and gone == 404
                  and "playback.started The Matrix" in seen and "playback.stopped Big Buck Bunny" in seen, str([stopped, gone, seen[-6:]]))
            # A phone that found this television itself, on the Wi-Fi or through a VPN, is told the server plays on it.
            theirs = call("POST", "/cast/away", {"file": mfile["id"], "tv": "Smoke TV", "tv_id": "made-up-cast-id", "tv_address": "127.0.0.1"}, headers=phone)
            told = json.loads(theirs.get("body") or "{}") if theirs.get("http_error") else {}
            check("a phone that found a television the server reaches is told to hand the film to the server, and which one it is",
                  theirs.get("http_error") == 409 and told.get("tv") == tv_id and told.get("name") == "Smoke TV", str(theirs)[:300])
            call("DELETE", f"/cast/tvs/{tv_id}", headers=owner)
            check("a television added by hand can be removed", not any(t["name"] == "Smoke TV" for t in call("GET", "/cast", headers=owner).get("tvs", [])))

            # A television behind a firewall takes the film and never fetches it: the server says why, and puts it back.
            walled_log = os.path.join(tmp, "walled-television.jsonl")
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                walled_port = sock.getsockname()[1]
            walled = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-chromecast.py"), "--bind", "127.0.0.1", "--port", str(walled_port),
                                       "--log", walled_log, "--name", "Walled TV", "--unreachable"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            walled.stdout.readline()
            try:
                walled_id = call("POST", "/cast/tvs", {"address": f"127.0.0.1:{walled_port}", "name": "Walled TV"}, headers=owner).get("tv", {}).get("id")
                call("POST", "/cast/play", {"tv": walled_id, "file": bunny["id"], "start": 0}, headers=at_home)
                waiting = tv_until(at_home, "buffering", 2, name="Walled TV")
                failed = tv_until(at_home, "failed", 10, name="Walled TV")
                heard = [json.loads(line) for line in open(walled_log)]
                check("a television that never fetches the film is stopped, with the port the firewall has to open",
                      waiting.get("state") == "buffering" and failed.get("state") == "failed"
                      and "never fetched the film" in (failed.get("error") or "") and f"TCP port {port}" in (failed.get("error") or "")
                      and ("media", "STOP") in [(e.get("ns"), e.get("type")) for e in heard], str([waiting, failed, heard[-4:]])[:600])
                call("DELETE", f"/cast/tvs/{walled_id}", headers=owner)
            finally:
                walled.terminate()
                walled.wait(timeout=10)
        finally:
            fake_tv.terminate()
            fake_tv.wait(timeout=10)

        print("Playing on a television away from home")
        # Away from home the server cannot reach the television in front of the phone: the app drives it, and fetches
        # the film here over its pinned connection to pass it on from the phone.
        def fetch_tls(path, headers=None):
            req = urllib.request.Request(f"https://127.0.0.1:{port}" + path, headers=headers or {})
            try:
                with urllib.request.urlopen(req, timeout=60, context=unverified) as r:
                    return r.status, r.read()
            except urllib.error.HTTPError as e:
                return e.code, e.read()

        def plugin_heard():
            return open(events_file).read().splitlines() if os.path.exists(events_file) else []

        heard_before = len(plugin_heard())
        bunny_item = movies["Big Buck Bunny"]["id"]
        # A television the server does not reach, seen from home (another network at home, or through a VPN), goes
        # through the phone as well.
        home_try = call("POST", "/cast/away", {"file": bunny["id"], "tv": "Hotel TV", "tv_id": "hotel-tv-0001", "tv_address": "10.9.8.7"}, headers=phone)
        check("a television the server does not reach goes through the phone, from home or through a VPN too",
              len(home_try.get("key", "")) == 32, str(home_try)[:200])
        call("DELETE", f"/cast/away/{home_try.get('key', 'x')}", headers=phone)
        handed = over_tls("POST", "/cast/away", {"file": bunny["id"], "start": 12, "tv": "Hotel TV"}, headers=away)
        key = handed.get("key", "")
        check("away, an app is handed a film for the television near it",
              len(key) == 32 and handed.get("url") == f"/api/v1/cast/media/{key}/film" and handed.get("title") == "Big Buck Bunny"
              and handed.get("start") == 12 and handed.get("converted") is False and handed.get("duration", 0) > 0
              and handed.get("poster") in (None, f"/api/v1/cast/media/{key}/poster.jpg"), str(handed)[:300])
        check("with the picture that goes out and the qualities it could ask for instead",
              handed.get("quality") == "auto" and handed.get("qualities") == [720, 480, 360] and handed.get("transcode") is None
              and handed.get("source", {}).get("height") == 720 and handed.get("flow", {}).get("bytes") == 0
              and handed["flow"].get("total") == bunny["size"], str(handed)[:400])
        st, body = fetch_tls(handed.get("url", "/x"), {**away, "Range": "bytes=0-99"})
        check("the app fetches it with its own token, to pass on", st == 206 and len(body) == 100, f"{st} {len(body)}")
        others = [fetch_tls(handed.get("url", "/x"), outside)[0], call("GET", handed.get("url", "/x").removeprefix("/api/v1"), raw=True)[0]]
        check("the key opens nothing without that app's token, from outside or at home", others == [404, 404], str(others))
        beat = over_tls("POST", f"/cast/away/{key}", {"state": "playing", "position": 21, "duration": 60}, headers=away)
        place = call("GET", f"/items/{bunny_item}", headers=owner).get("state") or {}
        check("the app's word on how the television plays keeps the place in the film",
              beat.get("ok") is True and abs(place.get("position", 0) - 21) < 0.5, str([beat, place])[:300])
        check("and is answered with what the app has fetched of it, as the server counted",
              beat.get("flow", {}).get("bytes") == 100 and beat["flow"].get("requests") == 1 and beat.get("quality") == "auto", str(beat)[:300])
        over_tls("POST", f"/cast/away/{key}", {"state": "paused", "position": 33}, headers=away)
        ended = over_tls("DELETE", f"/cast/away/{key}", headers=away)
        place = call("GET", f"/items/{bunny_item}", headers=owner).get("state") or {}
        st, _ = fetch_tls(handed.get("url", "/x"), away)
        for _ in range(50):
            if len(plugin_heard()) >= heard_before + 2:
                break
            time.sleep(0.1)
        news = plugin_heard()[heard_before:]
        mine = [d for d in call("GET", "/devices", headers=owner).get("devices", []) if d["name"] == "Smoke iPhone"]
        played_before = mine[0]["played"] if mine else -1
        check("stopped by the app, the place is kept, the key opens nothing, plugins hear of it and the owner sees it",
              ended.get("ok") is True and abs(place.get("position", 0) - 33) < 0.5 and st == 404
              and news == ["playback.started Big Buck Bunny", "playback.stopped Big Buck Bunny"]
              and mine and mine[0]["recent"][0].get("what") == "television" and mine[0]["recent"][0].get("outside") is True,
              str([ended, place, st, news, mine[:1]])[:500])
        # Where the way home is narrow, the app asks for less: the film is converted down for it.
        low = over_tls("POST", "/cast/away", {"file": bunny["id"], "start": 30, "quality": "360", "tv": "Hotel TV"}, headers=away)
        st, seg = fetch_tls(low.get("url", "/x").rsplit("/", 1)[0] + "/seg-7.ts", away)
        beat = over_tls("POST", f"/cast/away/{low.get('key', 'x')}", {"state": "buffering", "position": 30}, headers=away)
        logged = [d for d in call("GET", "/devices", headers=owner).get("devices", []) if d["name"] == "Smoke iPhone"]
        check("away, an app can ask for a quality, and hears what it has fetched and how far ahead the conversion is",
              low.get("converted") is True and low.get("url", "").endswith("/master.m3u8") and low.get("quality") == "360"
              and (low.get("transcode") or {}).get("height") == 360 and st == 200 and seg[:1] == b"G"
              and beat.get("flow", {}).get("bytes") == len(seg) and beat["flow"].get("ahead", -1) >= 0
              and beat["flow"].get("estimate") is True and 0 < beat["flow"].get("total", 0) <= 1141 * 125 * 60 * 1.25, str([low, st, beat])[:500])
        check("the same film asked for again in another quality is not written down twice", logged and logged[0]["played"] == played_before,
              str([logged[0]["played"] if logged else None, played_before]))
        over_tls("DELETE", f"/cast/away/{low.get('key', 'x')}", headers=away)
        silent = over_tls("POST", "/cast/away", {"file": bunny["id"], "tv": "Hotel TV"}, headers=away)
        time.sleep(4.5)
        st, _ = fetch_tls(silent.get("url", "/x"), away)
        gone = over_tls("POST", f"/cast/away/{silent.get('key', 'x')}", {"state": "playing", "position": 1}, headers=away)
        check("an app that falls silent loses the film it was handed", st == 404 and gone.get("http_error") == 404, str([st, gone])[:200])

        # A film taken along, to watch where the server cannot be reached: only by an app that may watch away from home.
        signed_in = {"Authorization": owner["Authorization"]}  # the owner in a browser at home
        tablet = call("POST", "/devices", {"name": "Smoke tablet", "platform": "android"}, headers=signed_in)
        stays = {"Authorization": "Bearer " + tablet.get("token", "")}
        refusals = [call("POST", f"/files/{bunny['id']}/keep", {}, headers=signed_in).get("http_error"),
                    call("POST", f"/files/{bunny['id']}/keep", {}, headers=stays).get("http_error")]
        check("a film is kept only by a paired app that may watch away from home: not by a browser, not by a device that stays in",
              tablet.get("device", {}).get("outside") is False and refusals == [403, 403], str([tablet.get("device"), refusals]))
        call("DELETE", f"/devices/{tablet.get('device', {}).get('id')}", headers=owner)
        told = call("GET", f"/items/{bunny_item}", headers=phone).get("files", [{}])[0]
        check("a file says what could be asked for instead of it, before anything plays",
              told.get("qualities") == [720, 480, 360] and told.get("quality_kbps") == [4303, 2059, 1141], str([told.get("qualities"), told.get("quality_kbps")]))
        watched_before = [d for d in call("GET", "/devices", headers=owner).get("devices", []) if d["name"] == "Smoke iPhone"][0]["played"]
        plays = {"containers": ["mp4"], "video": ["h264"], "audio": ["aac"], "max_height": 2160}
        whole = call("POST", f"/files/{bunny['id']}/keep", {"caps": plays}, headers=phone)
        st, _, part = call("GET", whole.get("url", "/x").removeprefix("/api/v1"), headers={**phone, "Range": "bytes=0-99"}, raw=True)
        check("a film that plays as it is, is kept as it is: its address to fetch by ranges, and its size",
              whole.get("method") == "direct" and whole.get("variant") == "original" and whole.get("total") == bunny["size"]
              and whole.get("estimate") is False and st == 206 and len(part) == 100, str(whole)[:300])
        small = call("POST", f"/files/{bunny['id']}/keep", {"caps": plays, "quality": "360"}, headers=phone)
        _, _, listed = call("GET", small.get("url", "/x").removeprefix("/api/v1").replace("master.m3u8", "index.m3u8"), headers=phone, raw=True)
        pieces = (small.get("transcode") or {}).get("segments", 0)
        check("asked for smaller, it is a conversion with every piece listed, under a word of its own, and a reckoning of its size",
              small.get("method") == "hls" and len(small.get("variant", "")) == 16 and small.get("estimate") is True
              and 0 < small.get("total", 0) <= 1141 * 125 * 60 * 1.25 and pieces > 0 and listed.decode().count("\nseg-") == pieces,
              str([small, listed[:120]])[:500])
        again = call("POST", f"/files/{bunny['id']}/keep", {"caps": plays, "quality": "360", "start": 20}, headers=phone)
        other = call("POST", f"/files/{bunny['id']}/keep", {"caps": plays, "quality": "480"}, headers=phone)
        st, _, piece = call("GET", again.get("url", "/x").removeprefix("/api/v1").replace("master.m3u8", f"seg-{pieces - 1}.ts"), headers=phone, raw=True)
        check("asked again later it goes on under the same word, to its last piece; another quality has another word",
              again.get("variant") == small.get("variant") and again.get("session") != small.get("session") and st == 200 and piece[:1] == b"G"
              and other.get("variant") not in (None, "original", small.get("variant")), str([again.get("variant"), small.get("variant"), other.get("variant"), st]))
        for kept in (small, again, other):
            call("DELETE", f"/hls/{kept.get('session')}", headers=phone)
        # A film the phone holds, on a television near it: when what it holds is the picture the television would be
        # sent, the phone passes on its own, and nothing is converted here again.
        def converting():
            return len(call("GET", "/sessions", headers=owner).get("sessions", []))
        before = converting()
        told_before = len(plugin_heard())
        own = call("POST", "/cast/away", {"file": bunny["id"], "tv": "Hotel TV", "quality": "360", "have": small.get("variant")}, headers=phone)
        k = own.get("key", "x")
        lists = [call("GET", f"/cast/media/{k}/{n}", headers=phone, raw=True) for n in ("master.m3u8", "index.m3u8", "seg-0.ts")]
        check("a film the phone holds all of, in the picture a television would be sent, is not converted again: its playlists are all that is answered",
              own.get("kept") is True and own.get("variant") == small.get("variant") and own.get("converted") is True
              and own.get("url") == f"/api/v1/cast/media/{k}/master.m3u8" and converting() == before
              and lists[0][0] == 200 and b"index.m3u8" in lists[0][2] and lists[1][2].decode().count("\nseg-") == pieces and lists[2][0] == 404,
              str([own, before, converting(), [l[0] for l in lists]])[:500])
        beat = call("POST", f"/cast/away/{k}", {"state": "playing", "position": 14, "duration": 60}, headers=phone)
        place = (call("GET", f"/items/{bunny_item}", headers=owner).get("state") or {}).get("position", 0)
        check("where the television is in it is kept all the same, and nothing is counted as fetched",
              beat.get("ok") is True and beat.get("kept") is True and beat.get("flow", {}).get("bytes") == 0 and "total" not in beat.get("flow", {})
              and abs(place - 14) < 0.5, str([beat, place])[:300])
        call("DELETE", f"/cast/away/{k}", headers=phone)
        another = call("POST", "/cast/away", {"file": bunny["id"], "tv": "Hotel TV", "quality": "360", "have": "0123456789abcdef"}, headers=phone)
        during = converting()
        as_it_is = call("POST", "/cast/away", {"file": bunny["id"], "tv": "Hotel TV", "have": "original"}, headers=phone)
        check("another picture than the phone holds is converted here as ever; a file held as it is counts where the television plays it as it is",
              another.get("kept") is False and another.get("variant") == small.get("variant") and during == before + 1
              and as_it_is.get("kept") is True and as_it_is.get("converted") is False
              and as_it_is.get("url", "").endswith("/film") and as_it_is.get("flow", {}).get("total") == bunny["size"],
              str([another.get("kept"), another.get("variant"), small.get("variant"), before, during, as_it_is])[:400])
        for handed_over in (another, as_it_is):
            call("DELETE", f"/cast/away/{handed_over.get('key', 'x')}", headers=phone)
        call("DELETE", f"/items/{bunny_item}/played", headers=phone)
        # Plugins hear that it began and stopped: both words are let through before the next checks count them.
        for _ in range(50):
            if len(plugin_heard()) >= told_before + 2:
                break
            time.sleep(0.1)
        mine = [d for d in call("GET", "/devices", headers=owner).get("devices", []) if d["name"] == "Smoke iPhone"][0]
        check("the owner sees that the film was taken along, once, and that is no film watched",
              [r.get("what") for r in mine["recent"][:2]].count("kept") == 1 and mine["recent"][0].get("title") == "Big Buck Bunny"
              and mine["played"] == watched_before, str([mine["recent"][:2], mine["played"], watched_before])[:300])
        # What was watched meanwhile is told afterwards, with when it happened.
        heard_before = len(plugin_heard())
        call("POST", f"/items/{bunny_item}/progress", {"position": 40, "duration": 60, "event": "progress"}, headers=phone)
        earlier = call("POST", f"/items/{bunny_item}/progress", {"position": 10, "duration": 60, "event": "stop", "at": int(time.time()) - 3600}, headers=phone)
        place = (call("GET", f"/items/{bunny_item}", headers=owner).get("state") or {}).get("position", 0)
        check("progress from before what the server already knows is left aside",
              earlier.get("stale") is True and abs(place - 40) < 0.5, str([earlier, place]))
        call("DELETE", f"/items/{bunny_item}/played", headers=phone)
        later = call("POST", f"/items/{bunny_item}/progress", {"position": 25, "duration": 60, "event": "stop", "at": int(time.time()) - 600}, headers=phone)
        state = call("GET", f"/items/{bunny_item}", headers=owner).get("state") or {}
        time.sleep(0.5)
        check("progress nothing newer is known of is taken, and plugins are not told that a film stops now",
              later.get("ok") is True and "stale" not in later and abs(state.get("position", 0) - 25) < 0.5 and len(plugin_heard()) == heard_before,
              str([later, state, plugin_heard()[heard_before:]])[:300])
        # The film's own picture in another wrapping is for watching now, at home. A film to keep is a conversion, and
        # so is what a television away from home is sent of a film larger than one: what leaves the house does not grow.
        only_mp4 = {"containers": ["mp4"], "video": ["h264"], "audio": ["aac"]}
        watched = call("POST", f"/files/{mfile['id']}/playback", {"caps": only_mp4}, headers=phone)
        to_keep = call("POST", f"/files/{mfile['id']}/keep", {"caps": only_mp4}, headers=phone)
        check("a film watched at home has its picture passed on; kept, it is a conversion, under another word",
              (watched.get("transcode") or {}).get("copy") is True and to_keep.get("method") == "hls"
              and (to_keep.get("transcode") or {}).get("copy") is False and to_keep.get("estimate") is True
              and len(to_keep.get("variant", "")) == 16 and to_keep["variant"] != watched.get("variant"), str([watched, to_keep])[:500])
        tv_away = call("POST", "/cast/away", {"file": mfile["id"], "tv": "Hotel TV"}, headers=phone)
        tv_held = call("POST", "/cast/away", {"file": mfile["id"], "tv": "Hotel TV", "have": to_keep.get("variant")}, headers=phone)
        check("a television away from home is sent a conversion of a film larger than one, and nothing of a film the phone holds as that conversion",
              tv_away.get("kept") is False and (tv_away.get("transcode") or {}).get("copy") is False and tv_away.get("variant") == to_keep.get("variant")
              and tv_held.get("kept") is True and tv_held.get("variant") == to_keep.get("variant")
              and (tv_held.get("transcode") or {}).get("copy") is False, str([tv_away, tv_held])[:500])
        for handed_over in (tv_away, tv_held):
            call("DELETE", f"/cast/away/{handed_over.get('key', 'x')}", headers=phone)
        for made in (watched, to_keep):
            call("DELETE", f"/hls/{made.get('session')}", headers=phone)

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
        # And one that writes down what live television does.
        tv_events = os.path.join(tmp, "tv-events.txt")
        with open(os.path.join(data2, "plugins", "television.py"), "w") as f:
            f.write("# kinoteka: events=live.*, recording.*, portal.*\nimport json, sys\ne = json.load(sys.stdin)\n"
                    f"open({tv_events!r}, 'a').write(e['event'] + '\\n')\n")
        # Where a stand-in Dropbox (scripts/fake-dropbox.py) will answer, once the storage accounts are what is checked;
        # and a minute that is a second long, for the server's look at what changed there.
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            dbx_port = sock.getsockname()[1]
        dbx = f"http://127.0.0.1:{dbx_port}"
        env2 = {**os.environ, "KINOTEKA_TMDB_API": far + "/3", "KINOTEKA_TMDB_IMG": far + "/t/p", "KINOTEKA_THEMES_API": far + "/themes",
                "KINOTEKA_IP_LOOKUP": f"{far}/ip-gone,{far}/ip", "KINOTEKA_DROPBOX_API": dbx, "KINOTEKA_DROPBOX_CONTENT": dbx,
                "KINOTEKA_DROPBOX_SITE": dbx, "KINOTEKA_CLOUD_MINUTE": "1"}
        # On every address, as a server reached from outside listens.
        server = subprocess.Popen([binary, "--data", data2, "--bind", f"0.0.0.0:{port}", "--yt-dlp", fake, "--trusted-proxies", "127.0.0.1"],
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
        # This server has the films alone for the checks that follow. The shows that lie beside them would become a
        # library by themselves: that is switched off until it is what is being checked.
        call("PUT", "/settings", {"libraries.find_shows": False}, headers=home)
        call("POST", "/libraries", {"name": "Movies", "kind": "movies", "paths": [os.path.join(media, "movies")]}, headers=home)
        for _ in range(600):
            libs = call("GET", "/libraries", headers=home)["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        # The plugin opens its file before its request is answered: wait for the answer in it.
        for _ in range(150):
            if os.path.exists(probe2) and open(probe2).read().strip():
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

        print("Names in Cyrillic, and the language of details (second server)")
        cyr = os.path.join(tmp, "cyrillic")
        clip = os.path.join(tmp, "clip.mkv")
        ff = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y"]
        subprocess.run(ff + ["-f", "lavfi", "-t", "2", "-i", "testsrc2=size=160x90:rate=12", "-f", "lavfi", "-t", "2", "-i", "sine=frequency=440",
                             "-f", "lavfi", "-t", "2", "-i", "sine=frequency=660", "-map", "0:v", "-map", "1:a", "-map", "2:a", "-c:v", "libx264",
                             "-preset", "ultrafast", "-c:a", "aac", "-metadata:s:a:0", "language=rus", "-metadata:s:a:0", "title=Дубляж",
                             "-metadata:s:a:1", "language=eng", clip], check=True)
        picture = os.path.join(tmp, "picture.jpg")
        subprocess.run(ff + ["-f", "lavfi", "-i", "color=c=teal:s=200x300", "-frames:v", "1", picture], check=True)
        StandIn.picture = open(picture, "rb").read()

        def place(rel):
            path = os.path.join(cyr, rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            shutil.copyfile(clip, path)
            return path

        import unicodedata
        inside_out = place("movies/Головоломка 2_2024_BDRip-AVC.mkv")
        for rel in ["movies/Побег из Шоушенка (The Shawshank Redemption) 1994 BDRip.mkv", "movies/Ёлки (2010).mkv", "movies/Яма (1990).mkv",
                    "movies/Иван Васильевич меняет профессию 1973г HDRip.mkv", "movies/Брат 2 (2000)/Брат 2.mkv",
                    # The way macOS stores this name: "ё" and "й" as a letter and a mark each.
                    "movies/" + unicodedata.normalize("NFD", "Тёмный рыцарь (2008).mkv"),
                    "shows/Во все тяжкие/Сезон 1/Во все тяжкие - 1 сезон 1 серия.mkv", "shows/Во все тяжкие/Сезон 1/02 серия.mkv",
                    "shows/Во все тяжкие/Сезон 1/3-я серия.mkv", "shows/Чернобыль. Сезон 1. Серия 2.mkv"]:
            place(rel)
        speech = ("1\n00:00:00,200 --> 00:00:01,000\nВы гангстеры? Нет, мы русские.\n\n2\n00:00:01,100 --> 00:00:01,900\n"
                  "В чём сила, брат? Сила в правде, у кого правда, тот и сильней.\n")
        with open(os.path.join(cyr, "movies/Брат 2 (2000)/Брат 2.srt"), "wb") as f:
            f.write(speech.encode("cp1251"))   # no language in its name, and in the encoding older files use
        os.makedirs(os.path.join(cyr, "movies/Брат 2 (2000)/Субтитры"))
        with open(os.path.join(cyr, "movies/Брат 2 (2000)/Субтитры/Брат 2.eng.srt"), "w") as f:
            f.write("1\n00:00:00,200 --> 00:00:01,000\nAre you gangsters?\n")
        # A name in Windows-1251 bytes, as an old FTP client would have left it. Some file systems refuse such names.
        try:
            with open(os.fsencode(os.path.join(cyr, "movies")) + b"/" + "Старый фильм (1985).mkv".encode("cp1251"), "wb") as f:
                f.write(open(clip, "rb").read())
            odd_name = True
        except OSError:
            odd_name = False
        for name, kind in [("Фильмы", "movies"), ("Сериалы", "shows")]:
            call("POST", "/libraries", {"name": name, "kind": kind, "paths": [os.path.join(cyr, kind)]}, headers=home)
        for _ in range(600):
            libs = call("GET", "/libraries", headers=home)["libraries"]
            if all(l["scanned_at"] and not (l["scan"] or {}).get("running") for l in libs):
                break
            time.sleep(0.2)
        lib = {l["name"]: l for l in libs}
        films = call("GET", f"/items?kind=movie&library={lib['Фильмы']['id']}&limit=100", headers=home)["items"]
        film = {m["title"]: m["id"] for m in films}
        check("names in Cyrillic are read, and stand in the order of their alphabet (Ё with Е, not after Я)",
              [(m["title"], m["year"]) for m in films] == [("Брат 2", 2000), ("Головоломка 2", 2024), ("Ёлки", 2010), ("Иван Васильевич меняет профессию", 1973),
                                                           ("Побег из Шоушенка", 1994), ("Тёмный рыцарь", 2008), ("Яма", 1990)],
              str([(m["title"], m["year"]) for m in films]))
        shawshank = call("GET", f"/items/{film.get('Побег из Шоушенка', 0)}", headers=home)
        check("a name that gives the title in two alphabets keeps the second as the original title", shawshank.get("original_title") == "The Shawshank Redemption",
              str(shawshank.get("original_title")))
        found = {q: [i["title"] for i in call("GET", "/items?kind=movie&q=" + urllib.parse.quote(q), headers=home)["items"]]
                 for q in ["темный рыцарь", "ТЁМНЫЙ", "елки", "shawshank", "головоломка"]}
        check("search finds them however the letters are typed or stored",
              found == {"темный рыцарь": ["Тёмный рыцарь"], "ТЁМНЫЙ": ["Тёмный рыцарь"], "елки": ["Ёлки"], "shawshank": ["Побег из Шоушенка"],
                        "головоломка": ["Головоломка 2"]}, str(found))
        note = (lib["Фильмы"].get("scan") or {}).get("error") or ""
        check("a name that is not UTF-8 is left out, and the library says so", not odd_name or ("not written in UTF-8" in note and "1 file or folder" in note), note)
        brat = call("GET", f"/items/{film.get('Брат 2', 0)}", headers=home)
        bfile = (brat.get("files") or [{}])[0]
        labels = [x["label"] for x in bfile.get("subtitles", [])]
        vtt = call("GET", f"/files/{bfile.get('id', 0)}/subtitles/s0.vtt", headers=home, raw=True)
        check("subtitles: the language is told from the text when the name has none, the Субтитры folder is found, Windows-1251 is read",
              labels == ["Russian", "English"] and vtt[0] == 200 and "мы русские" in vtt[2].decode("utf-8", "replace"), str(labels) + str(vtt[0]))
        check("audio tracks carry the languages the file names", [a["label"] for a in bfile.get("audio", [])] == ["Russian — Дубляж (AAC Mono)", "English (AAC Mono)"],
              str(bfile.get("audio")))
        gfile = call("GET", f"/items/{film.get('Головоломка 2', 0)}", headers=home)["files"][0]
        part = call("GET", f"/files/{gfile['id']}/stream", headers={**home, "Range": "bytes=0-99"}, raw=True)
        check("a file with a Cyrillic name is served", part[0] == 206 and part[2] == open(inside_out, "rb").read(100), str(part[0]))
        eps = {}
        for show in call("GET", f"/items?kind=show&library={lib['Сериалы']['id']}", headers=home)["items"]:
            eps[show["title"]] = sorted((e["season"], e["index"])
                                        for e in call("GET", f"/items?root={show['id']}&kind=episode&limit=100", headers=home)["items"])
        check("seasons and episodes named in Russian are read, in a show's folder and loose", eps == {"Во все тяжкие": [(1, 1), (1, 2), (1, 3)], "Чернобыль": [(1, 2)]}, str(eps))

        def asked_for(prefix):
            """The query of the last request the stand-in got for a path."""
            for path, _ in reversed(StandIn.asked):
                url = urllib.parse.urlparse(path)
                if url.path == prefix:
                    return {k: v[0] for k, v in urllib.parse.parse_qs(url.query).items()}
            return {}

        settings2 = call("GET", "/settings", headers=home)
        check("the language of details starts on automatic, and nothing is fetched unasked",
              settings2.get("tmdb.language") == "auto" and settings2.get("fetch.auto") is False and {"tag": "ru-RU", "name": "Russian"} in settings2.get("tmdb.languages", []),
              str(settings2.get("tmdb.language")))
        gid = film.get("Головоломка 2", 0)
        StandIn.asked.clear()
        r = call("GET", f"/items/{gid}/fetch/search", headers=home)
        sent = asked_for("/3/search/movie")
        first = (r.get("results") or [{}])[0]
        check("a title named in Cyrillic is looked up in Russian",
              (sent.get("query"), sent.get("language"), sent.get("year")) == ("Головоломка 2", "ru-RU", "2024")
              and (r.get("language"), r.get("language_name"), r.get("language_auto")) == ("ru-RU", "Russian", True)
              and (first.get("title"), first.get("original_title"), first.get("tmdb_id")) == ("Головоломка 2", "Inside Out 2", 1022789), str(sent) + str(r)[:300])
        out = call("POST", f"/items/{gid}/fetch", {"tmdb_id": 1022789}, headers=home)
        sent = asked_for("/3/movie/1022789")
        d = call("GET", f"/items/{gid}", headers=home)
        check("…and fetched in Russian: title, description, genres, the Russian logo before the English one",
              (sent.get("language"), sent.get("include_image_language")) == ("ru-RU", "ru,en,null") and "translations" in sent.get("append_to_response", "")
              and (out.get("language"), out.get("from_english")) == ("ru-RU", 0)
              and (d["title"], d["original_title"], d["year"], d["tagline"]) == ("Головоломка 2", "Inside Out 2", 2024, "Освободи место для новых эмоций")
              and d["overview"].startswith("Райли") and sorted(d["genres"]) == ["Комедия", "Мультфильм"]
              and d.get("collections") == [] and "Головоломка" not in [c["name"] for c in call("GET", "/collections", headers=home)["collections"]]
              and any(p.startswith("/t/p/w500/logo-ru.png") for p in StandIn.seen) and not any("logo-en" in p for p in StandIn.seen)
              and out.get("images", 0) >= 3, str(sent) + str(out) + str({k: d.get(k) for k in ("title", "original_title", "overview", "genres", "collections")}))
        both = [i["title"] for i in call("GET", "/items?kind=movie&q=inside%20out", headers=home)["items"]]
        check("…and is found by its original title too", both == ["Головоломка 2"], str(both))
        listing = call("GET", f"/items/{gid}/pull?refresh=1", headers=home)
        sent = asked_for("/3/movie/1022789/videos")
        check("its trailers are asked for in Russian and English, the Russian one first",
              sent.get("include_video_language") == "ru,en,null" and [v["key"] for v in listing.get("videos", [])] == ["youtube:ruTrailerAA", "youtube:enTrailerAA"],
              str(sent) + str(listing)[:300])
        # English for every title, a fetch, and back: what was fetched in a language before comes back without TMDB.
        call("PUT", "/settings", {"tmdb.language": "en-US"}, headers=home)
        still = call("GET", f"/items/{gid}", headers=home)
        call("POST", f"/items/{gid}/fetch", {"tmdb_id": 1022789}, headers=home)
        d_en = call("GET", f"/items/{gid}", headers=home)
        # What the fetch set going in the background (its set's pictures) is let finish first.
        for _ in range(40):
            seen_before = len(StandIn.seen)
            time.sleep(0.5)
            if len(StandIn.seen) == seen_before:
                break
        StandIn.asked.clear()
        StandIn.seen.clear()
        call("PUT", "/settings", {"tmdb.language": "auto"}, headers=home)
        d_ru = call("GET", f"/items/{gid}", headers=home)
        call("PUT", "/settings", {"tmdb.language": "en-US"}, headers=home)
        d_en2 = call("GET", f"/items/{gid}", headers=home)
        call("PUT", "/settings", {"tmdb.language": "auto"}, headers=home)
        d_ru2 = call("GET", f"/items/{gid}", headers=home)
        check("a language fetched before comes back at once without TMDB: title, description, tagline, genres, poster",
              still["title"] == "Головоломка 2" and d_en["title"] == "Inside Out 2"
              and (d_ru["title"], d_ru["tagline"], sorted(d_ru["genres"])) == ("Головоломка 2", "Освободи место для новых эмоций", ["Комедия", "Мультфильм"])
              and d_ru["overview"].startswith("Райли") and d_en2["title"] == "Inside Out 2" and d_en2["overview"].startswith("Riley")
              and d_en2["images"]["poster"] == d_en["images"]["poster"] and d_ru["images"]["poster"] != d_en["images"]["poster"]
              and d_ru2["images"]["poster"] == d_ru["images"]["poster"] and StandIn.seen == [],
              str([(x["title"], x.get("tagline"), x["images"].get("poster")) for x in (still, d_en, d_ru, d_en2, d_ru2)]) + str(StandIn.seen[:4]))
        cast = lambda d: [(c["name"], c.get("character")) for c in d.get("credits", []) if c["role"] == "actor"]
        waits = call("GET", "/fetch", headers=home).get("other_language")
        check("…and the cast with it, named and cast as that language has them: no English title over a Russian cast",
              cast(d_en) == [("Amy Poehler", "Joy (voice)")] and cast(d_ru) == [("Эми Полер", "Радость (озвучка)")]
              and cast(d_en2) == cast(d_en) and cast(d_ru2) == cast(d_ru) and waits == 0,
              str([cast(x) for x in (d_en, d_ru, d_en2, d_ru2)]) + str(waits))
        sid = film.get("Побег из Шоушенка", 0)
        out = call("POST", f"/items/{sid}/fetch", {"tmdb_id": 278}, headers=home)
        d = call("GET", f"/items/{sid}", headers=home)
        check("what TMDB lacks in Russian is filled in from English, and nothing else is",
              out.get("from_english") == 1 and (d["title"], d["overview"], d["tagline"]) == ("Побег из Шоушенка", "A banker is sent to Shawshank prison.", None),
              str(out) + str((d["title"], d["overview"], d["tagline"])))
        # A title someone changed by hand is still found by the name its file has.
        yid = film.get("Ёлки", 0)
        call("PUT", f"/items/{yid}", {"title": "Новогодняя комедия"}, headers=home)
        r = call("GET", f"/items/{yid}/fetch/search", headers=home)
        check("a title is also looked up by the name its file has", r.get("query") == "Ёлки" and [c["tmdb_id"] for c in r.get("results", [])] == [39420], str(r)[:300])
        StandIn.asked.clear()
        r = call("GET", f"/items/{mid}/fetch/search", headers=home)
        check("a title named in Latin letters is looked up in English", asked_for("/3/search/movie").get("language") == "en-US"
              and (r.get("language"), r.get("language_auto")) == ("en-US", True), str(asked_for("/3/search/movie")) + str(r)[:200])
        tv = [i for i in call("GET", f"/items?kind=show&library={lib['Сериалы']['id']}", headers=home)["items"] if i["title"] == "Во все тяжкие"][0]["id"]
        StandIn.asked.clear()
        r = call("GET", f"/items/{tv}/fetch/search", headers=home)
        out = call("POST", f"/items/{tv}/fetch", {"tmdb_id": 1396}, headers=home)
        season_asks = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query)["language"][0] for p, _ in StandIn.asked if p.startswith("/3/tv/1396/season/1")]
        episodes = sorted(call("GET", f"/items?root={tv}&kind=episode&limit=100", headers=home)["items"], key=lambda e: e["index"])
        texts = [(e["title"], call("GET", f"/items/{e['id']}", headers=home)["overview"]) for e in episodes]
        check("a show: episodes TMDB has in Russian stay Russian, the others get their English name and description, with one more request",
              asked_for("/3/search/tv").get("language") == "ru-RU" and (r.get("results") or [{}])[0].get("title") == "Во все тяжкие"
              and season_asks == ["ru-RU", "en-US"] and (out.get("episodes"), out.get("from_english")) == (3, 5)
              and texts == [("Пилот", "Уолтер узнаёт диагноз."), ("Cat's in the Bag...", "They clean up."), ("...And the Bag's in the River", "A decision.")],
              str(season_asks) + str(out) + str(texts))
        r = call("PUT", "/settings", {"tmdb.language": "klingon"}, headers=home)
        check("a language that is not one is refused", r.get("http_error") == 400 and "ru-RU" in r["body"], str(r)[:200])
        call("PUT", "/settings", {"tmdb.language": "en"}, headers=home)
        StandIn.asked.clear()
        r = call("GET", f"/items/{gid}/fetch/search", headers=home)
        fixed = (call("GET", "/settings", headers=home).get("tmdb.language"), asked_for("/3/search/movie").get("language"), r.get("language_auto"),
                 (r.get("results") or [{}])[0].get("title"))
        r = call("GET", f"/items/{gid}/fetch/search?language=ru", headers=home)
        once = (asked_for("/3/search/movie").get("language"), r.get("language"), r.get("language_auto"), (r.get("results") or [{}])[0].get("title"))
        r = call("GET", f"/items/{gid}/fetch/search?language=no%26such", headers=home)
        check("one language can be set for everything, and another asked for one fetch",
              fixed == ("en-US", "en-US", False, "Inside Out 2") and once == ("ru-RU", "ru-RU", False, "Головоломка 2") and r.get("http_error") == 400,
              str(fixed) + str(once) + str(r)[:120])
        call("PUT", "/settings", {"tmdb.language": "auto"}, headers=home)

        print("Film series, plain names, and fetching on its own (second server)")
        hunger = ["01. Голодные игры (2012) BDRip 1080p [HEVC] 10 bit.mkv", "02. Голодные игры - И вспыхнет пламя (2013) BDRip 1080p [HEVC] 10 bit.mkv",
                  "03. Голодные игры - Сойка-пересмешница. Часть 1(2014) BDRip 1080p [HEVC] 10 bit.mkv",
                  "04. Голодные игры - Сойка-пересмешница. Часть 2(2015) BDRip 1080p [HEVC] 10 bit.mkv"]
        for rel in ["series/The Hunger Games/" + f for f in hunger] + ["series/Ghibli/Princess Mononoke (1997).mkv", "series/Ghibli/Porco Rosso (1992).mkv", "series/Оно.mkv"]:
            place(rel)
        call("POST", "/libraries", {"name": "Серии", "kind": "movies", "paths": [os.path.join(cyr, "series")]}, headers=home)

        def scans_done():
            for _ in range(600):
                libs = call("GET", "/libraries", headers=home)["libraries"]
                if all(l["scanned_at"] and not (l["scan"] or {}).get("running") and not (l["scan"] or {}).get("queued") for l in libs):
                    return {l["name"]: l for l in libs}
                time.sleep(0.2)
            return {}

        def fetch_done():
            """Waits for a run of the automatic fetch to end, and gives where it stands."""
            for _ in range(600):
                f = call("GET", "/fetch", headers=home)
                if not f["run"]["running"] and f["run"]["finished_at"]:
                    return f
                time.sleep(0.2)
            return call("GET", "/fetch", headers=home)

        series_lib = scans_done()["Серии"]["id"]
        every = call("GET", f"/items?kind=movie&library={series_lib}&sort=year&order=asc&limit=100", headers=home)
        check("numbers that keep a series in order are not part of the names",
              [i["title"] for i in every["items"] if i["year"]] == ["Porco Rosso", "Princess Mononoke", "Голодные игры", "Голодные игры - И вспыхнет пламя",
                                                                    "Голодные игры - Сойка-пересмешница. Часть 1", "Голодные игры - Сойка-пересмешница. Часть 2"]
              and every["grouped"] is False, str([i["title"] for i in every["items"]]))
        cards = call("GET", f"/items?kind=movie&library={series_lib}&group=series&limit=100", headers=home)
        as_cards = sorted((i["title"], (i.get("series") or {}).get("name"), (i.get("series") or {}).get("count")) for i in cards["items"])
        check("films numbered in one folder are one series, listed once; films that only share a folder are not",
              cards["grouped"] is True and cards["total"] == 4
              and as_cards == [("Porco Rosso", None, None), ("Princess Mononoke", None, None), ("Голодные игры", "Голодные игры", 4), ("Оно", None, None)], str(as_cards))
        series = [i["series"] for i in cards["items"] if i.get("series")][0]
        in_order = [i["title"] for i in call("GET", f"/collections/{series['id']}", headers=home)["items"]]
        check("the series lists its films in the order of their numbers", in_order == ["Голодные игры", "Голодные игры - И вспыхнет пламя",
              "Голодные игры - Сойка-пересмешница. Часть 1", "Голодные игры - Сойка-пересмешница. Часть 2"], str(in_order))
        home_row = [r for r in call("GET", "/home", headers=home)["rows"] if r["library"]["id"] == series_lib][0]
        check("the home row shows the series once too", home_row["grouped"] is True and len(home_row["items"]) == 4
              and sum(1 for i in home_row["items"] if i.get("series")) == 1, str([(i["title"], i.get("series")) for i in home_row["items"]])[:300])
        filtered = call("GET", f"/items?kind=movie&library={series_lib}&group=series&q=" + urllib.parse.quote("голодные"), headers=home)
        check("a search lists the films themselves", filtered["grouped"] is False and filtered["total"] == 4, str(filtered["total"]))
        part2 = [i for i in every["items"] if i["title"].endswith("Часть 2")][0]
        still = call("GET", f"/items/{part2['id']}/thumb?w=320", headers=home, raw=True)
        check("a film without a poster has no picture to show, and says which languages it can be heard in",
              part2["images"]["poster"] is None and part2["images"]["thumb"] is None and still[0] == 404
              and part2["languages"] == ["ru", "en"], str(part2["images"]) + str(part2["languages"]) + str(still[0]))
        StandIn.asked.clear()
        r = call("GET", f"/items/{part2['id']}/fetch/search", headers=home)
        tried = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query)["query"][0] for p, _ in StandIn.asked if p.startswith("/3/search/movie")]
        check("Fetch finds a film TMDB spells differently, by trying plainer forms of its name",
              r.get("query") == "Голодные игры" and [c["tmdb_id"] for c in r.get("results", [])] == [131634]
              and tried[0] == "Голодные игры - Сойка-пересмешница. Часть 2" and tried[-1] == "Голодные игры", str(r)[:200] + str(tried))

        StandIn.asked.clear()
        pasted = "02. Голодные игры - И вспыхнет пламя (2013) BDRip 1080p [HEVC] 10 bit"
        r = call("GET", f"/items/{part2['id']}/fetch/search?q=" + urllib.parse.quote(pasted), headers=home)
        asked = [(q["query"][0], q.get("year", [""])[0]) for q in (urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked if p.startswith("/3/search/movie"))]
        check("a name typed or pasted into Fetch is cleaned up the same way: no number, no rip tags, its year used",
              [c["tmdb_id"] for c in r.get("results", [])] == [101299] and r.get("query") == "Голодные игры - И вспыхнет пламя" and r.get("year") == 2013
              and asked[0] == (pasted, "") and asked[-1] == ("Голодные игры - И вспыхнет пламя", "2013"), str(r)[:200] + str(asked))

        f = call("GET", "/fetch", headers=home)
        check("fetching on its own is off until it is switched on", f["auto"] is False and f["possible"] is True and f["waiting"] >= 7 and f["run"]["running"] is False
              and all(i["tmdb_id"] is None for i in [call("GET", f"/items/{i['id']}", headers=home) for i in every["items"]]), str(f)[:300])
        # One film gets its language chosen by hand first: Russian, though its file is named in English.
        mononoke = [i for i in every["items"] if i["title"] == "Princess Mononoke"][0]["id"]
        call("POST", f"/items/{mononoke}/fetch", {"tmdb_id": 128, "language": "ru"}, headers=home)
        call("PUT", "/settings", {"fetch.auto": True}, headers=home)
        f = fetch_done()
        after = {i["id"]: call("GET", f"/items/{i['id']}", headers=home) for i in every["items"]}
        titles = sorted(d["title"] for d in after.values())
        left = sorted((t["title"], t["why"]) for t in f["needs_a_look"] if t["id"] in after)
        check("switched on, every film it can place is fetched in the language of its name",
              f["auto"] is True and titles == ["Porco Rosso", "Голодные игры", "Голодные игры: И вспыхнет пламя", "Голодные игры: Сойка-пересмешница. Часть I",
                                               "Голодные игры: Сойка-пересмешница. Часть II", "Оно", "Принцесса Мононоке"]
              and after[part2["id"]]["tmdb_id"] == 131634 and after[part2["id"]]["overview"] == "Финал.", str(titles) + str(f["run"]))
        check("a film it cannot place is left as it is and listed, with the reason",
              left == [("Porco Rosso", "Nothing on TMDB under this name."), ("Оно", "More than one title on TMDB fits this name.")]
              and f["run"]["unsure"] >= 2 and f["waiting"] == 0, str(left) + str(f["run"]))
        every_set = [c["name"] for c in call("GET", "/collections", headers=home)["collections"]]
        check("the series its folder makes stays one series, not a second one from TMDB",
              [(c["id"], c["name"]) for c in after[part2["id"]]["collections"] if c.get("kind") == "series"] == [(series["id"], "Голодные игры")]
              and every_set.count("Голодные игры") == 1 and "Голодные игры (Коллекция)" not in every_set, str(after[part2["id"]]["collections"]) + str(every_set))
        # A new film appears: the scan that finds it is followed by its details, with nobody pressing anything.
        place("series/Головоломка (2015).mkv")
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        fetch_done()
        new_film = [i for i in call("GET", f"/items?kind=movie&library={series_lib}&q=" + urllib.parse.quote("головоломка"), headers=home)["items"]]
        new_detail = call("GET", f"/items/{new_film[0]['id']}", headers=home) if new_film else {}
        for _ in range(100):
            if new_detail.get("tmdb_id"):
                break
            time.sleep(0.2)
            new_detail = call("GET", f"/items/{new_film[0]['id']}", headers=home) if new_film else {}
        check("a film added later is fetched after the scan that finds it", (new_detail.get("tmdb_id"), new_detail.get("overview")) == (150540, "Эмоции Райли."), str(new_detail)[:200])
        sets = {c["name"]: c["count"] for c in call("GET", "/collections", headers=home)["collections"]}
        check("the set TMDB keeps a film in is a collection once there are two films of it, under its plain name",
              sets.get("Головоломка") == 2 and [c["name"] for c in new_detail.get("collections", []) if c.get("kind") == "series"] == ["Головоломка"]
              and not any("Коллекция" in name or name.endswith("Collection") and name != "The Matrix Collection" for name in sets), str(sets))
        # Another language is chosen: what was fetched is fetched again in it, except where a language was chosen by hand.
        fetch_done()
        call("PUT", "/settings", {"tmdb.language": "en"}, headers=home)
        time.sleep(0.5)
        f = fetch_done()
        after = {i: call("GET", f"/items/{i}", headers=home) for i in after}
        check("choosing another language fetches the titles again in it, but leaves a title whose language was chosen by hand",
              after[part2["id"]]["title"] == "The Hunger Games: Mockingjay - Part 2" and after[part2["id"]]["overview"] == "The end."
              and after[mononoke]["title"] == "Принцесса Мононоке", str((after[part2["id"]]["title"], after[mononoke]["title"])) + str(f["run"]))
        def series_cards():
            listed = call("GET", f"/items?kind=movie&library={series_lib}&group=series&limit=100", headers=home)["items"]
            return [(i["series"]["id"], i["series"]["name"], i["series"]["count"], i["title"]) for i in listed if i.get("series")]

        check("the series is then called what TMDB calls it in that language, and is the same series",
              series_cards() == [(series["id"], "The Hunger Games", 4, "The Hunger Games")]
              and call("GET", f"/collections/{series['id']}", headers=home)["name"] == "The Hunger Games", str(series_cards()))
        # A second copy of one of its films lies outside the folder, and is fetched once Russian is chosen again.
        # The films fetched in Russian before take their Russian details back at once, and so does the series;
        # TMDB keeps the copy in the same set, so it joins that series.
        call("PUT", "/settings", {"fetch.auto": False}, headers=home)
        copy = place("series/Голодные игры - И вспыхнет пламя 720p (2013).mkv")
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        loose = [i for i in call("GET", f"/items?kind=movie&library={series_lib}&limit=100", headers=home)["items"] if i["title"] == "Голодные игры - И вспыхнет пламя"]
        call("PUT", "/settings", {"tmdb.language": "ru"}, headers=home)
        one = call("POST", f"/items/{loose[0]['id']}/fetch/auto", headers=home) if len(loose) == 1 else {}
        joined = call("GET", f"/items/{loose[0]['id']}", headers=home) if loose else {}
        check("a copy of a film outside the folder of its series joins that series when it is fetched",
              one.get("fetched") is True and joined.get("tmdb_id") == 101299 and joined.get("title") == "Голодные игры: И вспыхнет пламя"
              and [(c["id"], c["name"]) for c in joined.get("collections", [])] == [(series["id"], "Голодные игры")], str(one)[:200] + str(joined.get("collections")))
        # Two copies of one film are shown once: the lists leave the second out, and the film's page has both to play.
        listed = lambda extra="": {i["id"]: i["title"] for i in call("GET", f"/items?kind=movie&library={series_lib}&limit=100{extra}", headers=home)["items"]}
        second = [i for i, title in listed().items() if title == "Голодные игры: И вспыхнет пламя"]
        shown = call("GET", f"/items/{second[0]}", headers=home) if len(second) == 1 else {"files": []}
        check("a second copy of a film is left out of the lists, and is a version on the film's page",
              loose[0]["id"] not in listed() and len(second) == 1 and loose[0]["id"] in listed("&copies=true")
              and series_cards() == [(series["id"], "Голодные игры", 4, "Голодные игры")]
              and [f.get("copy_item") for f in shown["files"]] == [None, loose[0]["id"]] and shown.get("copies") == [loose[0]["id"]]
              and [f.get("copy_item") for f in joined["files"]] == [None] + second, str(listed()) + str(series_cards()) + str([f.get("copy_item") for f in shown["files"]]))
        call("POST", "/fetch/run", {}, headers=home)
        fetch_done()
        in_series = [i["title"] for i in call("GET", f"/collections/{series['id']}", headers=home)["items"]]
        check("…and the series still takes its name in that language, and shows each of its films once",
              series_cards() == [(series["id"], "Голодные игры", 4, "Голодные игры")]
              and in_series == ["Голодные игры", "Голодные игры: И вспыхнет пламя",
                                "Голодные игры: Сойка-пересмешница. Часть I", "Голодные игры: Сойка-пересмешница. Часть II"]
              and [c["name"] for c in call("GET", "/collections", headers=home)["collections"]].count("Голодные игры") == 1, str(series_cards()) + str(in_series))
        # The copy goes again, and everything is as it was: English, fetched on its own.
        os.remove(copy)
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        call("PUT", "/settings", {"tmdb.language": "en", "fetch.auto": True}, headers=home)
        time.sleep(0.5)
        fetch_done()
        check("without the copy the series is as it was", series_cards() == [(series["id"], "The Hunger Games", 4, "The Hunger Games")], str(series_cards()))
        # Details are wanted in English and a new film is named in Russian. TMDB answers a search with names in the
        # language asked for, so the film is looked for in the language of its own name, and then fetched in English.
        StandIn.asked.clear()
        new_film = place("series/Побег из Шоушенка (1994).mkv")
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        time.sleep(0.5)
        fetch_done()
        found = [i for i in call("GET", f"/items?kind=movie&library={series_lib}&limit=100", headers=home)["items"] if i.get("year") == 1994]
        searched = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked if p.startswith("/3/search/movie")]
        fetched_as = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query).get("language") for p, _ in StandIn.asked if p.startswith("/3/movie/278?")]
        check("a film named in Russian is found when details are wanted in English, and fetched in English",
              len(found) == 1 and found[0]["title"] == "The Shawshank Redemption" and found[0]["fetched"] is True
              and [(q["query"], q["language"]) for q in searched] == [(["Побег из Шоушенка"], ["ru-RU"])] and fetched_as[:1] == [["en-US"]],
              str([(i["title"], i["fetched"]) for i in found]) + str(searched) + str(fetched_as))
        os.remove(new_film)
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        r = call("POST", "/fetch/run", {"again": True}, headers=home)
        f = fetch_done()
        check("the unplaced can be tried again, and stay unplaced when nothing changed", r.get("started") is True and f["run"]["unsure"] >= 2 and f["run"]["fetched"] == 0
              and len([t for t in f["needs_a_look"] if t["id"] in after]) == 2, str(r) + str(f["run"]))
        # Renamed by hand, the series keeps that name, and a film that joins its folder later still joins it.
        call("PUT", f"/collections/{series['id']}", {"name": "Сойка"}, headers=home)
        place("series/The Hunger Games/05. Голодные игры - Баллада о змеях и певчих птицах (2023) BDRip 1080p [HEVC] 10 bit.mkv")
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        fifth = {}
        for _ in range(100):
            fifth = ([t for t in call("GET", "/fetch", headers=home)["needs_a_look"] if "Баллада" in t["title"]] or [{}])[0]
            if fifth:
                break
            time.sleep(0.2)
        fetch_done()
        check("a series renamed by hand keeps its name and its place among the films, and takes in a film its folder gains",
              series_cards() == [(series["id"], "Сойка", 5, "The Hunger Games")], str(series_cards()))
        newest_home = [r for r in call("GET", "/home", headers=home)["rows"] if r["library"]["id"] == series_lib][0]["items"][0]
        newest_grid = call("GET", f"/items?kind=movie&library={series_lib}&group=series&sort=added&order=desc&limit=1", headers=home)["items"][0]
        check("a series that gains a film comes first among the recently added",
              (newest_home.get("series") or {}).get("id") == series["id"] and (newest_grid.get("series") or {}).get("id") == series["id"],
              str((newest_home["title"], newest_home.get("series"), newest_grid["title"], newest_grid.get("series"))))
        check("a film TMDB has only namesakes of is left alone, and the reason says so",
              (fifth.get("title"), fifth.get("why"), fifth.get("kind")) == ("Голодные игры - Баллада о змеях и певчих птицах",
                                                                         "TMDB has titles like this one, but none with the same name and year.", "movie"), str(fifth))
        # Switched off, a change of language fetches nothing: what was fetched in that language before comes back at once.
        StandIn.asked.clear()
        call("PUT", "/settings", {"fetch.auto": False, "tmdb.language": "auto"}, headers=home)
        f = call("GET", "/fetch", headers=home)
        back = call("GET", f"/items/{part2['id']}", headers=home)["title"]
        check("with the switch off a change of language fetches nothing, and what was fetched in it before comes back at once",
              f["auto"] is False and f["run"]["running"] is False and f["other_language"] == 0 and f["waiting"] == 0
              and back == "Голодные игры: Сойка-пересмешница. Часть II" and series_cards() == [(series["id"], "Сойка", 5, "Голодные игры")]
              and not [p for p, _ in StandIn.asked if p.startswith("/3/")],
              str({k: f[k] for k in ("auto", "waiting", "other_language")}) + back + str(series_cards()) + str(StandIn.asked[:3]))
        print("Search by field, hiding, kept searches and a series' own page (second server)")
        found = lambda q: sorted(i["title"] for i in call("GET", f"/items?kind=movie&library={series_lib}&limit=100&q=" + urllib.parse.quote(q), headers=home)["items"])
        by_field = (found('director:"Kelsey Mann" year:2015'), found("режиссёр: mann год:2013"), found("year:soon"), found("@genre фантастика"))
        check("a search can ask one field, in English or Russian, and a field's value that means nothing finds nothing",
              by_field[0] == ["Головоломка", "Голодные игры: Сойка-пересмешница. Часть II"] and by_field[1] == ["Голодные игры: И вспыхнет пламя"]
              and by_field[2] == [] and len(by_field[3]) == 4, str(by_field))
        fields = call("GET", "/search/suggest", headers=home).get("fields", [])
        names = call("GET", "/search/suggest?field=director&kind=movie&q=kel", headers=home).get("values", [])
        decades = [v["value"] for v in call("GET", "/search/suggest?field=" + urllib.parse.quote("год") + "&q=201", headers=home).get("values", [])]
        check("the search box is told the fields there are, and the names and decades the library has as you type",
              fields[:3] == ["director", "actor", "genre"] and names[:1] and names[0]["value"] == "Kelsey Mann" and names[0]["term"] == 'director:"Kelsey Mann"'
              and names[0]["count"] >= 4 and decades == ["2010s"], str(fields) + str(names[:1]) + str(decades))
        inside_out = [i["id"] for i in call("GET", f"/items?kind=movie&library={series_lib}&q=" + urllib.parse.quote("головоломка"), headers=home)["items"]]
        hid = call("POST", f"/items/{inside_out[0]}/hide", headers=home) if inside_out else {}
        gone = (found("головоломка"), [i["id"] for i in call("GET", f"/items?library={series_lib}&hidden=true", headers=home)["items"]],
                "Головоломка" in [c["name"] for c in call("GET", "/collections", headers=home)["collections"]], call("GET", f"/items/{inside_out[0]}", headers=home).get("hidden"))
        call("DELETE", f"/items/{inside_out[0]}/hide", headers=home)
        check("a hidden film leaves the lists, the search and its collection, and is listed with the hidden ones; shown again it is back",
              hid.get("hidden") is True and gone == ([], inside_out, False, True) and found("головоломка") == ["Головоломка"]
              and "Головоломка" in [c["name"] for c in call("GET", "/collections", headers=home)["collections"]], str(hid) + str(gone))
        kept = call("POST", "/collections", {"name": "Пятнадцатый год", "rule": {"q": "year:2015", "kind": "movie"}}, headers=home)
        page = call("GET", f"/collections/{kept.get('id')}", headers=home)
        check("a search can be kept as a collection, and holds what the search finds",
              page.get("kind") == "custom" and (page.get("rule") or {}).get("q") == "year:2015"
              and sorted(i["title"] for i in page.get("items", [])) == ["Головоломка", "Голодные игры: Сойка-пересмешница. Часть II"], str(page)[:300])
        call("DELETE", f"/collections/{kept.get('id')}", headers=home)
        r = call("POST", f"/collections/{series['id']}/fetch", headers=home)
        page = {}
        for _ in range(150):
            page = call("GET", f"/collections/{series['id']}", headers=home)
            if page.get("jobs") and all(j["state"] in ("done", "failed") for j in page["jobs"]) and page.get("theme"):
                break
            time.sleep(0.2)
        parts = [(p["title"], p["item"] is not None, p["upcoming"]) for p in page.get("parts", [])]
        check("a series' page tells the story of the whole set and lists every film of it, those the library lacks and those to come",
              r.get("ok") is True and page.get("overview") == "Панем и его игры." and page.get("fetched") is True
              and len(parts) == 6 and parts[4] == ("Голодные игры: Баллада о змеях и певчих птицах", False, False)
              and parts[5] == ("Голодные игры: Рассвет жатвы", False, True) and sum(1 for p in parts if p[1]) == 4
              and page["facts"]["missing"] == 1 and page["facts"]["upcoming"] == 1 and page["facts"]["count"] == 5, str(parts) + str(page.get("facts")))
        pictures = [call("GET", u.replace("/api/v1", ""), headers=home, raw=True) for u in (page.get("poster"), page.get("backdrop"), page["parts"][4]["poster"])] if len(page.get("parts", [])) == 6 else []
        theme = call("GET", page["theme"]["url"].replace("/api/v1", ""), headers=home, raw=True) if page.get("theme") else (0, {}, b"")
        check("…with its own poster, backdrop and posters of the missing films, and a theme of its own to play",
              [p[0] for p in pictures] == [200, 200, 200] and all(p[1]["Content-Type"].startswith("image/") for p in pictures)
              and page.get("poster", "").endswith("/art/poster") and page["theme"]["own"] is True and theme[0] == 200
              and theme[1]["Content-Type"] == "audio/mp4" and len(theme[2]) > 1000, str([p[0] for p in pictures]) + str(page.get("theme")) + str(theme[0]))
        print("Media for every film: what a fetch also gets (second server)")
        by_tmdb = {}
        for i in call("GET", f"/items?kind=movie&library={series_lib}&limit=100", headers=home)["items"]:
            by_tmdb[call("GET", f"/items/{i['id']}", headers=home).get("tmdb_id")] = i["id"]
        hg1, hg2, hg4 = by_tmdb[70160], by_tmdb[101299], by_tmdb[131634]

        def media_of(item):
            d = call("GET", f"/items/{item}", headers=home)
            return sorted(f["origin"] for f in d["extras"] if f.get("origin")), sorted(f["origin"] for f in d["music"] if f.get("origin"))

        def pulls_done(item):
            jobs = []
            for _ in range(300):
                jobs = call("GET", f"/pulls?item={item}", headers=home)["jobs"]
                if jobs and all(j["state"] not in ("queued", "running") for j in jobs):
                    break
                time.sleep(0.2)
            return jobs

        f = call("GET", "/fetch", headers=home)
        check("a fetch gets no media unless some is chosen", call("GET", "/settings", headers=home)["fetch.media"] == [] and f["media"]["kinds"] == []
              and f["media"]["waiting"] == 0 and f["media"]["downloader"] is True and media_of(hg1) == ([], []), str(f["media"]))
        r = call("PUT", "/settings", {"fetch.media": ["theme", "posters"]}, headers=home)
        call("PUT", "/settings", {"fetch.media": ["theme", "trailer"]}, headers=home)
        f = call("GET", "/fetch", headers=home)
        check("the media a fetch also gets is chosen from trailer, extras and theme", r.get("http_error") == 400
              and call("GET", "/settings", headers=home)["fetch.media"] == ["trailer", "theme"] and f["media"]["kinds"] == ["trailer", "theme"]
              and f["media"]["waiting"] >= 6 and f["run"]["running"] is False and media_of(hg1) == ([], []), str(r)[:120] + str(f["media"]))
        r = call("POST", "/fetch/run", {}, headers=home)
        f = fetch_done()
        run1 = f["run"]
        check("Fetch all then goes through every title and downloads its trailer and its theme song",
              r.get("started") is True and run1["phase"] == "collection_media" and run1["media_total"] >= 6 and run1["media_done"] == run1["media_total"]
              and run1["download_failed"] == 0 and run1["downloaded"] >= 4 and f["media"]["waiting"] == 0
              and media_of(hg1) == (["youtube:hg1TrailerA"], ["youtube:hg1ThemeAAA"]) and media_of(hg2) == (["youtube:hg2TrailerA"], [])
              and media_of(hg4) == (["youtube:hg4TrailerA"], []), str(run1) + str(media_of(hg1)) + str(media_of(hg4)))
        r = call("POST", "/fetch/run", {}, headers=home)
        f = fetch_done()
        p = call("GET", "/fetch/progress", headers=home)
        check("a second run finds nothing left to do, and the line that says how far a run is has nothing to count",
              f["run"]["media_total"] == 0 and f["run"]["downloaded"] == 0 and p["running"] is False and (p["done"], p["total"]) == (0, 0)
              and p["phase"] in ("collections", "collection_media"), str(f["run"]) + str(p))
        # Every extra is asked for as well: the titles are gone through once more, and what is there is not downloaded twice.
        call("PUT", "/settings", {"fetch.media": ["trailer", "extras", "theme"]}, headers=home)
        waiting = call("GET", "/fetch", headers=home)["media"]["waiting"]
        call("POST", "/fetch/run", {}, headers=home)
        f = fetch_done()
        run2 = f["run"]
        check("with every extra chosen the rest comes down too; a video that is gone fails without holding up the others",
              waiting == run1["media_total"] and run2["media_done"] == run2["media_total"] == waiting and run2["download_failed"] >= 1 and run2["error"] is None
              and media_of(hg1) == (["youtube:hg1FeaturAA", "youtube:hg1TrailerA"], ["youtube:hg1ThemeAAA"])
              and media_of(hg4) == (["youtube:hg4ClipAAAA", "youtube:hg4TrailerA"], []) and f["media"]["waiting"] == 0, str(run2) + str(media_of(hg1)))
        gone = [j for j in call("GET", f"/pulls?item={hg1}", headers=home)["jobs"] if j["key"] == "youtube:goneBBBBBBB"]
        check("a download of a run says it was one, and why it failed", len(gone) == 1 and gone[0]["auto"] is True and gone[0]["state"] == "failed"
              and "Video unavailable" in (gone[0]["error"] or ""), str(gone)[:300])
        call("POST", "/fetch/run", {"media_again": True}, headers=home)
        f = fetch_done()
        check("the failed downloads can be tried again", f["run"]["media_total"] == waiting and f["run"]["downloaded"] == 0
              and f["run"]["download_failed"] == run2["download_failed"], str(f["run"]))
        # One click on one title: its details, and its media ahead of any run.
        place("series/Heat (1995).mkv")
        call("POST", f"/libraries/{series_lib}/scan", headers=home)
        scans_done()
        heat = [i for i in call("GET", f"/items?kind=movie&library={series_lib}&q=heat", headers=home)["items"]][0]
        ono = [i for i in call("GET", f"/items?kind=movie&library={series_lib}&q=" + urllib.parse.quote("оно"), headers=home)["items"]][0]
        outside = call("POST", f"/items/{heat['id']}/fetch/auto", {})
        r = call("POST", f"/items/{heat['id']}/fetch/auto", {}, headers=home)
        jobs = pulls_done(heat["id"])
        after_click = call("GET", f"/items?kind=movie&library={series_lib}&q=heat", headers=home)["items"][0]
        check("one click fetches one title: its details, and the media a fetch gets",
              heat["fetched"] is False and heat["images"]["poster"] is None and outside.get("http_error") in (401, 403)
              and (r.get("fetched"), r.get("why"), r.get("media_queued")) == (True, None, 1) and r["item"]["title"] == "Heat"
              and after_click["fetched"] is True and after_click["images"]["poster"] and [(j["state"], j["auto"]) for j in jobs] == [("done", False)]
              and media_of(heat["id"]) == (["youtube:heatTrailer"], []), str(r)[:300] + str(jobs)[:200])
        r = call("POST", f"/items/{ono['id']}/fetch/auto", {}, headers=home)
        check("…and says why when it cannot tell which title it is", (r.get("fetched"), r.get("why"), r.get("media_queued")) == (False, "More than one title on TMDB fits this name.", 0)
              and ono["fetched"] is False, str(r)[:300])
        r = call("POST", f"/items/{ono['id']}/fetch", {"tmdb_id": 346364}, headers=home)
        jobs = pulls_done(ono["id"])
        check("a title placed by hand gets its media as well", r.get("media_queued") == 1 and media_of(ono["id"]) == (["youtube:itTrailerAA"], []), str(r)[:200] + str(jobs)[:200])
        # Heat is in two libraries now. Each library lists its own copy; a list across the libraries has the film once,
        # and its page has the other copy to play.
        libs_now = {l["name"]: l["id"] for l in call("GET", "/libraries", headers=home)["libraries"]}
        heats = lambda extra="": [i["id"] for i in call("GET", f"/items?kind=movie&limit=200&q=heat{extra}", headers=home)["items"] if i["title"] == "Heat"]
        across, in_movies, in_series = heats(), heats(f"&library={libs_now['Movies']}"), heats(f"&library={series_lib}")
        page = call("GET", f"/items/{across[0]}", headers=home) if len(across) == 1 else {}
        check("a film in two libraries is listed once across them, each library lists its own, and its page has the other to play",
              len(across) == 1 and len(in_movies) == 1 and len(in_series) == 1 and in_movies != in_series and set(across) <= set(in_movies + in_series)
              and page.get("copies") == [i for i in in_movies + in_series if i != across[0]]
              and [f.get("copy_item") for f in page.get("files", [])][-1:] == page.get("copies"), str([across, in_movies, in_series, page.get("copies")]))
        # Before anything is fetched, two films of one name and year are copies too.
        svoi_files = [place("movies/Свои (2004).mkv"), place("series/Свои (2004).mkv")]
        for lib in (libs_now["Фильмы"], series_lib):
            call("POST", f"/libraries/{lib}/scan", headers=home)
        scans_done()
        svoi = lambda extra="": [i for i in call("GET", "/items?kind=movie&limit=200&q=" + urllib.parse.quote("свои") + extra, headers=home)["items"]
                                 if i["title"] == "Свои"]
        once, both = svoi(), svoi("&copies=true")
        check("two films not fetched yet, of one name and year, are listed once, with the other as a version",
              len(once) == 1 and len(both) == 2 and once[0]["fetched"] is False
              and call("GET", f"/items/{once[0]['id']}", headers=home).get("copies") == [i["id"] for i in both if i["id"] != once[0]["id"]],
              str([once, both])[:400])
        for path in svoi_files:
            os.remove(path)
        for lib in (libs_now["Фильмы"], series_lib):
            call("POST", f"/libraries/{lib}/scan", headers=home)
        scans_done()
        # A Russian name spelled in Latin letters is looked for as Russian spells it, and, with the language on
        # "auto", fetched in Russian.
        was = call("GET", "/settings", headers=home).get("tmdb.language")
        call("PUT", "/settings", {"tmdb.language": "auto"}, headers=home)
        StandIn.asked.clear()
        spelled_file = place("movies/Tainaya zhizn` domashnih zhyvotnyh (2016).mkv")
        call("POST", f"/libraries/{libs_now['Фильмы']}/scan", headers=home)
        scans_done()
        time.sleep(0.5)
        fetch_done()
        pets_of = lambda: [i for i in call("GET", f"/items?kind=movie&library={libs_now['Фильмы']}&limit=200", headers=home)["items"] if i.get("year") == 2016]
        pets = pets_of()
        if pets and not pets[0]["fetched"]:
            call("POST", f"/items/{pets[0]['id']}/fetch/auto", {}, headers=home)
            pets = pets_of()
        searched = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked if p.startswith("/3/search/movie")]
        # Typed without the mark for ь, the name written back is a word off; TMDB still finds the film by its first words.
        window = call("GET", f"/items/{pets[0]['id']}/fetch/search?q=" + urllib.parse.quote("Tainaya zhizn domashnih zhivotnyh"), headers=home) if pets else {}
        check("a Russian name spelled in Latin letters is found as Russian spells it, fetched in Russian, and found so in the Fetch window too",
              len(pets) == 1 and pets[0]["title"] == "Тайная жизнь домашних животных" and pets[0]["fetched"] is True
              and (["Тайная жизнь домашних животных"], ["ru-RU"]) in [(q.get("query"), q.get("language")) for q in searched]
              and (window.get("query") or "").startswith("Тайная") and window.get("language") == "ru-RU"
              and [c["tmdb_id"] for c in window.get("results", [])][:1] == [328111],
              str([(i["title"], i["fetched"]) for i in pets]) + str([(q.get("query"), q.get("language")) for q in searched])
              + str([window.get("query"), window.get("language"), [c["tmdb_id"] for c in window.get("results", [])]]))
        os.remove(spelled_file)
        call("POST", f"/libraries/{libs_now['Фильмы']}/scan", headers=home)
        scans_done()
        call("PUT", "/settings", {"tmdb.language": was}, headers=home)
        # A run can be stopped while it downloads; what it did not get to waits for the next one.
        call("POST", "/fetch/run", {"media_again": True}, headers=home)
        call("POST", "/fetch/stop", headers=home)
        f = fetch_done()
        check("a run that is going through the media can be stopped", f["run"]["stopped"] is True and f["run"]["media_done"] < f["run"]["media_total"], str(f["run"]))
        # A run over the library leaves room on the disk. With less left than it is to leave, it downloads nothing and says why.
        refused = [call("PUT", "/settings", {"fetch.keep_free_gb": wrong}, headers=home).get("http_error") for wrong in (-1, 2.5, "plenty")]
        as_installed = call("GET", "/settings", headers=home)["fetch.keep_free_gb"]
        call("PUT", "/settings", {"fetch.keep_free_gb": 1000000000}, headers=home)
        call("POST", "/fetch/run", {"media_again": True}, headers=home)
        f = fetch_done()
        check("a run over the library stops while the disk has less room than it is to leave, and says why",
              refused == [400, 400, 400] and as_installed == 5 and f["media"]["keep_free_gb"] == 1000000000 and f["run"]["stopped"] is False
              and "less than 1000000000 GB is left on the disk" in (f["run"]["error"] or "") and f["run"]["downloaded"] == 0 and f["run"]["media_done"] == 0
              and f["media"]["waiting"] >= 1, str(refused) + str(as_installed) + str(f["run"]))
        call("PUT", "/settings", {"fetch.keep_free_gb": 0}, headers=home)
        call("POST", "/fetch/run", {}, headers=home)
        f = fetch_done()
        check("…and with no room to leave it goes on where it was", f["run"]["error"] is None and f["run"]["media_done"] >= 1 and f["media"]["waiting"] == 0, str(f["run"]))
        call("PUT", "/settings", {"fetch.keep_free_gb": 5}, headers=home)
        call("PUT", "/settings", {"fetch.media": []}, headers=home)

        print("Studios, directors and actors: pages of their own (second server)")
        subject_cards = lambda: {c["name"]: c for c in call("GET", "/collections", headers=home)["collections"] if c["kind"] in ("studio", "director", "actor")}
        # Most of this library's films are named in Russian and each is in its own language: the actress every one
        # of them credits goes by her name as most of them give it. Nobody wrote the director's name in Russian.
        amy_name = "Эми Полер"
        cards = {}
        for _ in range(100):
            cards = subject_cards()
            if {"Studio", "Kelsey Mann", amy_name} <= set(cards):
                break
            time.sleep(0.2)
        check("a studio, a director and an actor with two films or more in the library get collections of their own, one for an actor whatever her films call her",
              [cards.get(n, {}).get("kind") for n in ("Studio", "Kelsey Mann", amy_name)] == ["studio", "director", "actor"]
              and all(cards[n]["count"] >= 2 for n in ("Studio", "Kelsey Mann", amy_name)) and "Amy Poehler" not in cards,
              str({n: (c["kind"], c["count"]) for n, c in cards.items()}))
        studio_id, director_id, actor_id = (cards.get(n, {}).get("id") for n in ("Studio", "Kelsey Mann", amy_name))

        def subject_page(cid, fetch=True):
            r = call("POST", f"/collections/{cid}/fetch", headers=home) if fetch else {}
            page = {}
            for _ in range(300):
                page = call("GET", f"/collections/{cid}", headers=home)
                if len(page.get("jobs", [])) >= r.get("queued", 0) and all(j["state"] in ("done", "failed") for j in page.get("jobs", [])):
                    break
                time.sleep(0.2)
            return r, page

        r, page = subject_page(director_id)
        who = page.get("subject") or {}
        parts = {p["tmdb"]: p for p in page.get("parts", [])}
        owned = [p for p in page.get("parts", []) if p["item"]]
        check("a director's page tells who they are, in English where nobody wrote it in the page's language, and lists every film of theirs",
              r.get("ok") is True and (who.get("name"), who.get("role"), who.get("kind")) == ("Kelsey Mann", "director", "person")
              and who.get("overview") == "Kelsey Mann is an animator and director." and page.get("overview") == who.get("overview")
              and who["facts"].get("born") == "1980-01-01" and who["facts"].get("birthplace") == "Michigan, USA"
              and len(owned) == cards["Kelsey Mann"]["count"] and parts.get(1003, {}).get("item") is None and parts.get(1003, {}).get("rating") == 7.1
              and parts.get(1003, {}).get("poster", "").endswith("/art/part-1003") and parts.get(1004, {}).get("upcoming") is True
              and [p["date"] for p in page["parts"]] == sorted(p["date"] for p in page["parts"]),
              str(r) + str({k: who.get(k) for k in ("name", "role", "overview", "facts")}) + str([(p["title"], p["item"] is not None) for p in page.get("parts", [])]))
        extras = page.get("extras", [])
        kinds = sorted(e["what"] for e in extras)
        trailer = [e for e in extras if e["what"] == "trailer"]
        check("…its portrait, photos and wallpaper, a trailer of a film the library lacks, interviews and a documentary, and the theme of their best-known film",
              kinds == ["documentary", "interview", "interview", "trailer"] and len(page.get("photos", [])) == 2
              and page.get("poster", "").endswith("/art/image") and "/media/" in (page.get("backdrop") or "")
              and len(trailer) == 1 and (trailer[0]["film"] or {}).get("tmdb") == 1003 and trailer[0]["label"] == "Elio Shorts (2020)"
              and (trailer[0]["poster"] or "").endswith("/art/part-1003") and (page.get("theme") or {}).get("own") is True,
              str(r) + str(kinds) + str(page.get("theme")) + str(trailer)[:300] + str(page.get("photos")))
        got = {}
        for name, url in [("portrait", page.get("poster")), ("wallpaper", page.get("backdrop"))] + [("photo", p["url"]) for p in page.get("photos", [])] \
                + [(e["what"], e["url"]) for e in extras] + [("theme", (page.get("theme") or {}).get("url"))]:
            got.setdefault(name, []).append(call("GET", url.replace("/api/v1", ""), headers=home, raw=True) if url else (0, {}, b""))
        part = call("GET", extras[0]["url"].replace("/api/v1", ""), headers={**home, "Range": "bytes=0-99"}, raw=True) if extras else (0, {}, b"")
        check("…every one of which plays or shows, a part of a video at a time as well",
              all(g[0] == 200 and g[1]["Content-Type"].startswith("image/") for k in ("portrait", "wallpaper", "photo") for g in got.get(k, []))
              and all(g[0] == 200 and g[1]["Content-Type"] == "video/mp4" and len(g[2]) > 1000 for k in ("trailer", "interview", "documentary") for g in got.get(k, []))
              and [(g[0], g[1]["Content-Type"]) for g in got.get("theme", [])] == [(200, "audio/mp4")] and part[0] == 206 and len(part[2]) == 100,
              str({k: [(g[0], g[1].get("Content-Type")) for g in v] for k, v in got.items()}) + str(part[0]))
        studio_view = call("GET", extras[0]["url"].replace("/api/v1", "").replace(f"/collections/{director_id}/", f"/collections/{studio_id}/"),
                           headers=home, raw=True) if extras else (0, {}, b"")
        check("a page's videos are not to be had through another collection", studio_view[0] == 404, str(studio_view[:2]))
        # On a television: the server hands it the video by the address a client plays it from.
        page_tv = StandInTv("Page TV", home, forwarded="192.168.50.78")
        try:
            one = trailer[0] if trailer else {}
            answer, now, got = page_tv.play({"clip": one.get("url", "")})
            check("a video of a collection's page plays on a television, as the file it is, with no place kept in it",
                  answer.get("tv") == page_tv.id and now.get("clip") == one.get("url") and now.get("title") == "Elio Shorts (2020)" and now.get("item") == 0
                  and now.get("file") == 0 and now.get("converted") is False and now.get("state") == "playing" and now.get("duration", 0) > 1
                  and got.get("file", {}).get("status") == 206 and got["file"].get("type") == "video/mp4" and got["file"].get("cors") == "*"
                  and got["file"]["url"].endswith("/film"), f"{answer} {now} {got}"[:600])
            photo, _, _ = page_tv.play({"clip": (page.get("photos") or [{}])[0].get("url", "")}, want="never", seconds=0)
            through, _, _ = page_tv.play({"clip": one.get("url", "").replace(f"/collections/{director_id}/", f"/collections/{studio_id}/")}, want="never", seconds=0)
            elsewhere, _, _ = page_tv.play({"clip": "http://films.example/api/v2/video.mp4"}, want="never", seconds=0)
            not_one, _, _ = page_tv.play({"clip": f"/api/v1/items/{movies['The Matrix']['id']}/thumb"}, want="never", seconds=0)
            two, _, _ = page_tv.play({"clip": one.get("url", ""), "file": mfile["id"]}, want="never", seconds=0)
            check("a photo, another collection's video, an address that is none of the server's videos, or two things at once are refused",
                  (photo.get("http_error"), through.get("http_error"), elsewhere.get("http_error"), not_one.get("http_error"), two.get("http_error")) == (400, 404, 400, 400, 400)
                  and page_tv.now().get("clip") == one.get("url"), f"{photo} {through} {elsewhere} {not_one} {two}"[:500])
            # From its middle: the video is two seconds long, and from its very end it would be over before anyone looked.
            answer, now, lower = page_tv.play({"clip": one.get("url", ""), "quality": "360", "start": 1})
            # (The stand-in's video is smaller than any quality there is to ask for: it goes as it is all the same.)
            check("it is handed over again in a quality asked for, from the place given",
                  now.get("clip") == one.get("url") and now.get("quality") == "360" and now.get("state") == "playing" and now.get("position", 0) >= 0.9
                  and lower.get("file", {}).get("status") == 206, f"{answer} {now} {lower}"[:500])
            page_tv.control("stop")
            time.sleep(1.2)
            gone_now = call("GET", urllib.parse.urlparse(got.get("file", {}).get("url", "/api/v1/x")).path[len("/api/v1"):], headers={**home, "Range": "bytes=0-9"}, raw=True)
            check("once stopped, the address the television was handed opens nothing", gone_now[0] == 404, str(gone_now[0]))
        finally:
            page_tv.close()
        # Someone at the server removes an interview that is not about him: it goes, and is not taken again.
        interview = next((e for e in extras if e["what"] == "interview"), {})
        outside = call("DELETE", f"/collections/{director_id}/media/{interview.get('id')}", raw=True)
        gone = call("DELETE", f"/collections/{director_id}/media/{interview.get('id')}", headers=home)
        r, page = subject_page(director_id)
        now_interviews = [e for e in page.get("extras", []) if e["what"] == "interview"]
        check("a video removed from a page is gone, and another fetch takes the next one in its place, not it",
              outside[0] in (401, 403) and gone.get("ok") is True and r.get("queued") == 1 and len(now_interviews) == 2
              and interview.get("id") not in [e["id"] for e in now_interviews] and interview.get("label") not in [e["label"] for e in now_interviews],
              str(outside[0]) + str(gone) + str(r) + str([(e["id"], e["label"]) for e in now_interviews]) + str(interview.get("label")))

        r, page = subject_page(actor_id)
        who = page.get("subject") or {}
        parts = {p["tmdb"]: p for p in page.get("parts", [])}
        check("an actor's page is in the language of the library, with whom they played in every film",
              (who.get("name"), who.get("role"), who.get("overview")) == ("Amy Poehler", "actor", "Эми Полер — актриса и комедиантка.")
              and page.get("name") == amy_name and parts.get(1001, {}).get("role") == "Kate" and parts.get(1001, {}).get("item") is None
              and all(p["role"] in ("Joy (voice)", "Радость (озвучка)") for p in page.get("parts", []) if p["item"]) and r.get("ok") is True
              and sorted(e["what"] for e in page.get("extras", [])) == ["documentary", "interview", "interview", "trailer"]
              and any(e["label"].startswith("Эми Полер") for e in page.get("extras", [])),
              str(r) + str({k: who.get(k) for k in ("name", "role", "overview")}) + str([(e["what"], e["label"]) for e in page.get("extras", [])]))

        r, page = subject_page(studio_id)
        who = page.get("subject") or {}
        parts = {p["tmdb"]: p for p in page.get("parts", [])}
        cards = subject_cards()
        logo = call("GET", cards.get("Studio", {}).get("logo", "").replace("/api/v1", ""), headers=home, raw=True) if cards.get("Studio", {}).get("logo") else (0, {}, b"")
        check("a studio's page has its story, its logos and its films; its card has its logo, a person's card a portrait",
              (who.get("name"), who.get("kind"), who.get("overview")) == ("Studio", "company", "A studio founded in 1980 that makes films of every kind.")
              and who["facts"].get("headquarters") == "Burbank, California" and parts.get(1005, {}).get("rating") == 8.0 and parts[1005]["item"] is None
              and r.get("ok") is True and sorted(e["what"] for e in page.get("extras", [])) == ["documentary", "documentary", "trailer"]
              and len(page.get("photos", [])) == 1 and logo[0] == 200 and logo[1]["Content-Type"].startswith("image/")
              and cards["Kelsey Mann"].get("poster", "").endswith("/art/image") and not cards["Studio"].get("poster"),
              str(r) + str({k: who.get(k) for k in ("name", "kind", "overview", "facts")}) + str(page.get("photos")) + str(cards.get("Studio")))

        print("Collections someone makes of a studio, director or actor (second server)")
        outsider = call("GET", "/collections/candidates?kind=actor")
        hint = call("GET", "/collections/candidates?kind=actor", headers=home)
        amy = next((p for p in hint.get("library", []) if p["name"] == amy_name), {})
        check("whom one could add: the library's actors with how many films of theirs it has, each saying whether they have a collection",
              outsider.get("http_error") in (401, 403) and amy.get("films") == cards[amy_name]["count"] and amy.get("collection") == actor_id
              and hint.get("tmdb") == [] and hint.get("tmdb_note") is None, str(outsider)[:100] + str(hint)[:400])
        found = call("GET", "/collections/candidates?kind=actor&q=lindq", headers=home)
        ada = next((p for p in found.get("tmdb", []) if p["name"] == "Ada Lindqvist"), {})
        face = call("GET", ada["image"].replace("/api/v1", ""), headers=home, raw=True) if ada.get("image") else (0, {}, b"")
        check("a name typed is asked of TMDB too: whoever it knows by it, what they are known for, and their face through the server",
              ada.get("tmdb") == 3 and ada.get("collection") is None and ada.get("known_for") == ["Northern Lights", "Long Winter"]
              and face[0] == 200 and face[1]["Content-Type"].startswith("image/") and found.get("library") == [],
              str(found)[:400] + str(face[:2]))
        known = call("GET", "/collections/candidates?kind=actor&q=keanu", headers=home)
        check("…but whoever the library has comes once, from the library", [p["name"] for p in known.get("library", [])] == ["Keanu Reeves"]
              and known.get("tmdb") == [], str(known)[:300])
        made = call("POST", "/collections", {"kind": "actor", "name": "Ada Lindqvist", "tmdb": 3}, headers=home)
        again = call("POST", "/collections", {"kind": "actor", "name": "Ada Lindqvist", "tmdb": 3}, headers=home)
        card = {}
        for _ in range(150):
            card = subject_cards().get("Ada Lindqvist", {})
            if card.get("poster") and len(card.get("more", [])) == 2:
                break
            time.sleep(0.2)
        strip = [call("GET", u.replace("/api/v1", ""), headers=home, raw=True)[0] for u in card.get("more", [])]
        check("one made for someone with no film in the library yet stays, with their portrait and the posters of their best-known films",
              made.get("existing") is False and again == {"id": made.get("id"), "existing": True}
              and (card.get("id"), card.get("count"), card.get("kind"), card.get("auto")) == (made.get("id"), 0, "actor", False)
              and card.get("poster", "").endswith("/art/image") and card.get("more", [""])[0].endswith("/art/part-1006") and strip == [200, 200],
              str(made) + str(again) + str(card))
        look = call("POST", f"/collections/{made.get('id')}/fetch", {"videos": False}, headers=home)
        check("Look again goes through the library and TMDB, and asks for no videos",
              (look.get("ok"), look.get("found"), look.get("films"), look.get("added"), look.get("queued")) == (True, True, 0, 0, 0), str(look))
        studios = call("GET", "/collections/candidates?kind=studio&q=stud", headers=home)
        check("studios too: the library's, with the collection one has, and those TMDB knows besides",
              [(c["name"], c["collection"]) for c in studios.get("library", [])][:1] == [("Studio", studio_id)]
              and [c["name"] for c in studios.get("tmdb", [])] == ["Other Studio"], str(studios)[:400])
        gone = call("DELETE", f"/collections/{made.get('id')}", headers=home)
        check("deleted, it is gone from the collections", gone.get("ok") is True and "Ada Lindqvist" not in subject_cards(), str(gone))

        print("The release calendar (second server)")
        dated = sorted((t["date"], i) for (kind, i), t in CATALOG.items() if kind == "movie")
        year = dated[0][0][:4]
        in_year = [d for d in dated if d[0][:4] == year]
        refused = call("GET", f"/calendar/counts?ranges={year}-01-01..{year}-12-31")
        counted = call("GET", f"/calendar/counts?ranges={year}-01-01..{year}-12-31,2098-01-01..2098-12-31", headers=home)
        first, empty = (counted.get("counts") or [{}, {}])[:2]
        check("the calendar counts a stretch's films: TMDB's count and the library's own, for whoever may watch",
              refused.get("http_error") in (401, 403) and first.get("tmdb") == len(in_year) * 100 + 7 and first.get("own", 0) >= 1
              and empty.get("tmdb") == 7 and empty.get("own") == 0 and counted.get("tmdb_note") is None, str(counted)[:400])
        bad = call("GET", "/calendar/counts?ranges=2020-02-01..2020-01-01", headers=home)
        films_of_year = call("GET", f"/calendar/films?from={year}-01-01&to={year}-12-31", headers=home)
        owned_ids = {it["id"] for it in films_of_year.get("own", [])}
        tmdb_films = films_of_year.get("films", [])
        poster = call("GET", tmdb_films[0]["poster"].replace("/api/v1", ""), headers=home, raw=True) if tmdb_films and tmdb_films[0].get("poster") else (0, {}, b"")
        again = call("GET", tmdb_films[0]["poster"].replace("/api/v1", ""), headers=home, raw=True) if tmdb_films and tmdb_films[0].get("poster") else (0, {}, b"")
        # A year with a film of the library that was fetched: TMDB's entry for it opens the library's.
        named = []
        for y in sorted({d[0][:4] for d in dated}):
            listed = call("GET", f"/calendar/films?from={y}-01-01&to={y}-12-31", headers=home)
            named = [f for f in listed.get("films", []) if f.get("item")]
            if named:
                break
        check("…and lists them: the library's own, and TMDB's with the library's film named where it has it, posters through the server",
              bad.get("http_error") == 400 and len(tmdb_films) == len(in_year) and all(f.get("item") in owned_ids for f in tmdb_films if f.get("item"))
              and bool(named) and films_of_year.get("count") == len(in_year) * 100 + 7
              and poster[0] == 200 and poster[1]["Content-Type"].startswith("image/") and again[0] == 200,
              str(films_of_year)[:400] + str(poster[:2]))

        # Narrowed down: by a country's cinemas, to an actor's or a director's films, to a title's words.
        stretch = f"{year}-01-01..{year}-12-31"
        before = len(StandIn.asked)
        us = call("GET", f"/calendar/counts?ranges={stretch}&country=us", headers=home)
        asked_us = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/movie")]
        check("a country's calendar goes by the days films came out in its cinemas, leaving out old films shown there again",
              (us.get("counts") or [{}])[0].get("tmdb") == len(in_year) * 50 + 3 and us.get("country") == "US"
              and any(q.get("region") == ["US"] and q.get("release_date.gte") == [f"{year}-01-01"] and q.get("with_release_type") == ["2|3"]
                      and q.get("primary_release_date.gte") == [f"{int(year) - 2}-01-01"] for q in asked_us),
              str(us)[:300] + str(asked_us)[:300])
        amy = [(d, i) for d, i in dated] + [(m[2], m[0]) for m in PEOPLE[1]["missing"]]
        first_year = min(d for d, _ in amy)[:4]
        her = call("GET", f"/calendar/counts?ranges={first_year}-01-01..{first_year}-12-31,2008-01-01..2008-12-31,2099-01-01..2099-12-31&actor=1&country=US",
                   headers=home)
        expected = [sum(1 for d, _ in amy if d[:4] == y) for y in (first_year, "2008", "2099")]
        her_films = call("GET", "/calendar/films?from=2008-01-01&to=2008-12-31&actor=1", headers=home)
        own_her = call("GET", f"/calendar/counts?ranges=1900-01-01..2100-12-31&actor=1", headers=home)
        nobody = call("GET", f"/calendar/counts?ranges=1900-01-01..2100-12-31&director=1", headers=home)
        check("an actor's calendar is their films, TMDB's and the library's, by the day each first came out (a country does not apply)",
              [c.get("tmdb") for c in her.get("counts", [])] == expected and her.get("country") is None
              and [f.get("tmdb") for f in her_films.get("films", [])] == [1001] and her_films.get("count") == 1
              and (own_her.get("counts") or [{}])[0].get("own", 0) >= 1 and (nobody.get("counts") or [{}])[0].get("tmdb") == 0,
              str(her)[:300] + str(her_films)[:300] + str(nobody)[:200])
        word = CATALOG[("movie", in_year[0][1])]["en"]["title"].split()[0]
        titled = call("GET", f"/calendar/counts?ranges={stretch}&q={urllib.parse.quote(word)}", headers=home)
        searched_words = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked if p.startswith("/3/search/movie")]
        check("a title's words find their films across the years",
              (titled.get("counts") or [{}])[0].get("tmdb", 0) >= 1 and any(q.get("query") == [word] for q in searched_words), str(titled)[:300])
        actors = call("GET", "/calendar/people?q=amy&role=actor", headers=home)
        directors = call("GET", "/calendar/people?q=kel&role=director", headers=home)
        short = call("GET", "/calendar/people?q=a", headers=home)
        firsts = [(p.get("tmdb"), p.get("films", 0) > 0) for p in actors.get("people", [])]
        check("people to narrow it to: the library's first, TMDB's after them, nobody twice",
              firsts[:1] == [(1, True)] and [t for t, _ in firsts].count(1) == 1
              and [(p.get("tmdb"), p.get("films", 0) > 0) for p in directors.get("people", [])][:1] == [(2, True)]
              and short.get("people") == [], str(actors)[:300] + str(directors)[:200])

        print("The calendar of shows (second server)")
        aired = CATALOG[("tv", 1396)]["date"][:4]
        before = len(StandIn.asked)
        shows_counted = call("GET", f"/calendar/counts?ranges={aired}-01-01..{aired}-12-31,2099-01-01..2099-12-31,2098-01-01..2098-12-31&kind=show", headers=home)
        asked_shows = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/tv")]
        films_counted = call("GET", "/calendar/counts?ranges=2098-01-01..2098-12-31", headers=home)
        check("asked for shows, the calendar counts those that first aired in each stretch, apart from the films",
              [c.get("tmdb") for c in shows_counted.get("counts", [])] == [35, 35, 5] and shows_counted.get("kind") == "show"
              and shows_counted.get("country") is None and shows_counted.get("tmdb_note") is None
              and any(q.get("first_air_date.gte") == [f"{aired}-01-01"] and q.get("first_air_date.lte") == [f"{aired}-12-31"]
                      and "with_origin_country" not in q for q in asked_shows)
              and films_counted.get("kind") == "movie" and (films_counted.get("counts") or [{}])[0].get("tmdb") == 7,
              str(shows_counted)[:400] + str(asked_shows)[:300])
        before = len(StandIn.asked)
        shows_made = call("GET", "/calendar/counts?ranges=2099-01-01..2099-12-31&kind=show&country=us", headers=home)
        asked_made = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/tv")]
        check("a country narrows the shows to those made there",
              (shows_made.get("counts") or [{}])[0].get("tmdb") == 11 and shows_made.get("country") == "US"
              and any(q.get("with_origin_country") == ["US"] for q in asked_made), str(shows_made)[:300] + str(asked_made)[:300])
        shows_listed = call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31&kind=show", headers=home)
        films_listed = call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31", headers=home)
        coming = [f for f in shows_listed.get("films", []) if f.get("tmdb") == COMING_SHOW["id"]]
        check("…and lists them as it lists films: a show is not pinned, and a film of the same number is another title",
              shows_listed.get("kind") == "show" and shows_listed.get("can_pin") is False and shows_listed.get("count") == 35
              and len(shows_listed.get("films", [])) == 1 and bool(coming) and coming[0].get("title") in (COMING_SHOW["ru"], COMING_SHOW["en"])
              and coming[0].get("date") == COMING_SHOW["date"] and coming[0].get("item") is None and coming[0].get("pinned") is False
              and films_listed.get("kind") == "movie" and films_listed.get("can_pin") is True
              and COMING_SHOW["date"] not in [f.get("date") for f in films_listed.get("films", [])],
              str(shows_listed)[:400] + str(films_listed)[:200])
        her_shows = call("GET", "/calendar/films?from=2009-01-01&to=2009-12-31&actor=1&kind=show", headers=home)
        his_shows = call("GET", "/calendar/counts?ranges=2021-01-01..2021-12-31,2009-01-01..2009-12-31&director=2&kind=show", headers=home)
        named_shows = call("GET", f"/calendar/counts?ranges={aired}-01-01..{aired}-12-31&q=breaking&kind=show", headers=home)
        searched_shows = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked if p.startswith("/3/search/tv")]
        check("an actor's shows, those someone created (but not those they only worked on), and a name's",
              [f.get("tmdb") for f in her_shows.get("films", [])] == [2001] and her_shows.get("films", [{}])[0].get("title") == "Parks and Recreation"
              and [c.get("tmdb") for c in his_shows.get("counts", [])] == [1, 0]
              and (named_shows.get("counts") or [{}])[0].get("tmdb") == 1 and any(q.get("query") == ["breaking"] for q in searched_shows),
              str(her_shows)[:300] + str(his_shows)[:200] + str(named_shows)[:200])

        print("Films and shows together (second server)")
        spans = f"{aired}-01-01..{aired}-12-31,2099-01-01..2099-12-31,2098-01-01..2098-12-31"
        before = len(StandIn.asked)
        apart = [call("GET", f"/calendar/counts?ranges={spans}{kind}", headers=home) for kind in ("", "&kind=show")]
        asked_apart = len(StandIn.asked) - before
        both_counted = call("GET", f"/calendar/counts?ranges={spans}&kind=all", headers=home)
        asked_together = len(StandIn.asked) - before - asked_apart
        summed = [[sum(c.get(what) or 0 for c in pair) for pair in zip(*(a.get("counts", []) for a in apart))] for what in ("tmdb", "own")]
        check("asked for both, each stretch counts its films and its shows together, with nothing asked of TMDB again",
              both_counted.get("kind") == "all" and both_counted.get("tmdb_note") is None and len(both_counted.get("counts", [])) == 3
              and [c.get("tmdb") for c in both_counted.get("counts", [])] == summed[0] and [c.get("own") for c in both_counted.get("counts", [])] == summed[1]
              and summed[0][1] > (apart[1]["counts"][1].get("tmdb") or 0) > 0 and sum(summed[1]) >= 2 and asked_together == 0,
              str(both_counted)[:300] + str(summed) + str((asked_apart, asked_together)))
        told_apart = [[(c.get("of") or {}).get(kind) for c in both_counted.get("counts", [])] for kind in ("movie", "show")]
        check("…and beside each sum, its films and its shows apart; asked for one kind, there is nothing to tell apart",
              told_apart == [[{"own": c.get("own"), "tmdb": c.get("tmdb")} for c in a.get("counts", [])] for a in apart]
              and not any("of" in c for a in apart for c in a.get("counts", [])), str(told_apart)[:400])
        each = {}
        for y in (aired, year, "2099"):
            of_films = call("GET", f"/calendar/films?from={y}-01-01&to={y}-12-31", headers=home)
            of_shows = call("GET", f"/calendar/films?from={y}-01-01&to={y}-12-31&kind=show", headers=home)
            of_both = call("GET", f"/calendar/films?from={y}-01-01&to={y}-12-31&kind=all", headers=home)
            each[y] = (of_films, of_shows, of_both)
        def as_listed(y):
            of_films, of_shows, of_both = each[y]
            wanted = sorted([("movie", f["tmdb"], f.get("item")) for f in of_films.get("films", [])] + [("show", f["tmdb"], f.get("item")) for f in of_shows.get("films", [])],
                            key=lambda t: (t[0], t[1]))
            got = sorted([(f.get("kind"), f["tmdb"], f.get("item")) for f in of_both.get("films", [])], key=lambda t: (t[0], t[1]))
            return (of_both.get("kind") == "all" and got == wanted and of_both.get("count") == (of_films.get("count") or 0) + (of_shows.get("count") or 0)
                    and of_both.get("counts") == {"movie": of_films.get("count"), "show": of_shows.get("count")}
                    and "counts" not in of_films and "counts" not in of_shows
                    and sorted(i["id"] for i in of_both.get("own", [])) == sorted([i["id"] for i in of_films.get("own", [])] + [i["id"] for i in of_shows.get("own", [])])
                    and of_both.get("can_pin") is True and of_both.get("tmdb_note") is None)
        kinds_mixed = {y: sorted({f.get("kind") for f in each[y][2].get("films", [])}) for y in each}
        own_mixed = {y: sorted({i.get("kind") for i in each[y][2].get("own", [])}) for y in each}
        check("…and lists them together, each title saying which it is: the films and the shows listed apart, no more and no less",
              all(as_listed(y) for y in each) and ["movie", "show"] in kinds_mixed.values() and ["movie", "show"] in own_mixed.values()
              and all(f.get("kind") == "movie" for f in each[aired][0].get("films", [])) and all(f.get("kind") == "show" for f in each[aired][1].get("films", [])),
              str(kinds_mixed) + str(own_mixed) + str({y: [(f.get("kind"), f.get("tmdb")) for f in each[y][2].get("films", [])][:6] for y in each})[:500])
        her_all = call("GET", "/calendar/films?from=2008-01-01&to=2009-12-31&actor=1&kind=all", headers=home)
        her_counts = call("GET", "/calendar/counts?ranges=2008-01-01..2009-12-31&actor=1&kind=all", headers=home)
        people_all = call("GET", "/calendar/people?q=amy&role=actor&kind=all", headers=home)
        people_apart = [call("GET", f"/calendar/people?q=amy&role=actor{kind}", headers=home) for kind in ("", "&kind=show")]
        of_amy = lambda answer: next((p.get("films", 0) for p in answer.get("people", []) if p.get("tmdb") == 1), 0)
        check("an actor's films and shows together, and the library's count of both beside their name",
              sorted((f.get("kind"), f.get("tmdb")) for f in her_all.get("films", [])) == [("movie", 1001), ("show", 2001)]
              and her_all.get("count") == 2 and (her_counts.get("counts") or [{}])[0].get("tmdb") == 2
              and of_amy(people_all) == of_amy(people_apart[0]) + of_amy(people_apart[1]) and of_amy(people_all) >= 1,
              str(her_all)[:300] + str(her_counts)[:200] + str([of_amy(a) for a in [people_all] + people_apart]))

        print("The calendar narrowed to a genre (second server)")
        ids = lambda answer: [g.get("id") for g in answer.get("genres", [])]
        names = lambda answer: [g.get("name") for g in answer.get("genres", [])]
        before = len(StandIn.asked)
        film_genres, show_genres, both_genres = (call("GET", f"/calendar/genres{kind}", headers=home) for kind in ("", "?kind=show", "?kind=all"))
        own_of_shows = {10762, 10763, 10764, 10766, 10767}
        # TMDB writes some languages' genres in small letters: a chooser shows each with a capital, in the library's language.
        written = lambda kind, answer: any(names(answer) == sorted((n[lang][:1].upper() + n[lang][1:] for n in GENRES[kind].values()), key=str.lower)
                                           for lang in (0, 1))
        check("the calendar's genres are TMDB's, by name: the films', the shows', and of both the films' with those shows alone have",
              sorted(ids(film_genres)) == sorted(GENRES["movie"]) and sorted(ids(show_genres)) == sorted(GENRES["tv"])
              and sorted(ids(both_genres)) == sorted(set(GENRES["movie"]) | own_of_shows)
              and (film_genres.get("kind"), show_genres.get("kind"), both_genres.get("kind")) == ("movie", "show", "all")
              and written("movie", film_genres) and written("tv", show_genres) and film_genres.get("tmdb_note") is None
              and call("GET", "/calendar/genres").get("http_error") in (401, 403),
              str(film_genres)[:300] + str(show_genres)[:300] + str(ids(both_genres)))
        again = [call("GET", f"/calendar/genres{kind}", headers=home) for kind in ("", "?kind=show", "?kind=all")]
        lists_asked = [p for p, _ in StandIn.asked[before:] if p.startswith("/3/genre/")]
        check("…asked of TMDB once a kind, and kept",
              again == [film_genres, show_genres, both_genres] and len(lists_asked) == 2
              and sorted(urllib.parse.urlparse(p).path for p in lists_asked) == ["/3/genre/movie/list", "/3/genre/tv/list"], str(lists_asked))
        chosen = {(kind, genre): call("GET", f"/calendar/genres?kind={kind}&genre={genre}", headers=home).get("chosen", "missing")
                  for kind, genre in (("show", 28), ("show", 14), ("movie", 10759), ("all", 10768), ("all", 10762), ("show", 27), ("movie", 10762),
                                      ("movie", 35), ("show", 35))}
        check("a genre chosen under one kind is told as the other kind has it: a joined one for its halves, none where the kind has no such genre",
              chosen == {("show", 28): 10759, ("show", 14): 10765, ("movie", 10759): 28, ("all", 10768): 10752, ("all", 10762): 10762,
                         ("show", 27): None, ("movie", 10762): None, ("movie", 35): 35, ("show", 35): 35}
              and film_genres.get("chosen") is None, str(chosen))

        ever = "1900-01-01..2100-12-31"
        cartoons = [i for (kind, i), t in CATALOG.items() if kind == "movie" and 16 in genre_ids("movie", t)]
        before = len(StandIn.asked)
        drawn = call("GET", f"/calendar/counts?ranges={ever}&genre=16", headers=home)
        asked_drawn = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/movie")]
        whole = call("GET", f"/calendar/counts?ranges={ever}", headers=home)
        drawn_films = call("GET", "/calendar/films?from=1900-01-01&to=2100-12-31&genre=16", headers=home)
        own_drawn = [call("GET", f"/items/{it['id']}", headers=home) for it in drawn_films.get("own", [])]
        is_cartoon = lambda item: any(g.lower() in ("animation", "мультфильм") for g in item.get("genres", []))
        check("a genre narrows the calendar: TMDB is asked for the stretch's films of it, and the library's own are those of that genre",
              (drawn.get("counts") or [{}])[0].get("tmdb") == len(cartoons) * 20 and any(q.get("with_genres") == ["16"] for q in asked_drawn)
              and 1 <= (drawn.get("counts") or [{}])[0].get("own", 0) < (whole.get("counts") or [{}])[0].get("own", 0)
              and (whole.get("counts") or [{}])[0].get("tmdb", 0) > len(cartoons) * 20
              and sorted(f.get("tmdb") for f in drawn_films.get("films", [])) == sorted(cartoons) and drawn_films.get("count") == len(cartoons) * 20
              and len(own_drawn) == drawn["counts"][0]["own"] and all(is_cartoon(item) for item in own_drawn),
              str(drawn)[:200] + str(whole)[:200] + str(asked_drawn)[:200] + str([(i.get("title"), i.get("genres")) for i in own_drawn])[:300])
        before = len(StandIn.asked)
        joined = call("GET", f"/calendar/counts?ranges={ever}&genre=10765", headers=home)
        asked_joined = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/movie")]
        fiction = [i for (kind, i), t in CATALOG.items() if kind == "movie" and 878 in genre_ids("movie", t)]
        before = len(StandIn.asked)
        of_shows = call("GET", f"/calendar/counts?ranges={ever}&genre=28&kind=show", headers=home)
        asked_of_shows = [urllib.parse.parse_qs(urllib.parse.urlparse(p).query) for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/tv")]
        check("each kind is asked for a genre as it numbers it: the shows' joined genre as either half of films, a film's genre as the shows' joined one",
              (joined.get("counts") or [{}])[0].get("tmdb") == len(fiction) * 20 and len(fiction) >= 1
              and any(q.get("with_genres") == ["878|14"] for q in asked_joined)
              and any(q.get("with_genres") == ["10759"] for q in asked_of_shows) and (of_shows.get("counts") or [{}])[0].get("tmdb") == 0,
              str(joined)[:200] + str(asked_joined)[:200] + str(of_shows)[:200] + str(asked_of_shows)[:200])
        before = len(StandIn.asked)
        frights = call("GET", f"/calendar/counts?ranges={ever}&genre=27&kind=show", headers=home)
        frights_listed = call("GET", "/calendar/films?from=1900-01-01&to=2100-12-31&genre=27&kind=show", headers=home)
        asked_frights = [p for p, _ in StandIn.asked[before:] if p.startswith("/3/discover/")]
        horror = [i for (kind, i), t in CATALOG.items() if kind == "movie" and 27 in genre_ids("movie", t)]
        frights_both = call("GET", f"/calendar/counts?ranges={ever}&genre=27&kind=all", headers=home)
        both_listed = call("GET", "/calendar/films?from=1900-01-01&to=2100-12-31&genre=27&kind=all", headers=home)
        check("a genre shows lack finds no show, with nothing asked of TMDB; of both kinds, the films of it alone",
              (frights.get("counts") or [{}])[0].get("tmdb") == 0 and (frights.get("counts") or [{}])[0].get("own") == 0 and asked_frights == []
              and frights_listed.get("films") == [] and frights_listed.get("own") == [] and frights_listed.get("count") == 0
              and frights.get("tmdb_note") is None
              and (frights_both.get("counts") or [{}])[0].get("tmdb") == len(horror) * 20 and len(horror) >= 1
              and ((frights_both.get("counts") or [{}])[0].get("of") or {}).get("show") == {"own": 0, "tmdb": 0}
              and sorted((f.get("kind"), f.get("tmdb")) for f in both_listed.get("films", [])) == sorted(("movie", i) for i in horror)
              and both_listed.get("counts") == {"movie": len(horror) * 20, "show": 0},
              str(frights)[:200] + str(asked_frights)[:200] + str(frights_both)[:300] + str(both_listed)[:200])
        dramas = call("GET", f"/calendar/counts?ranges={aired}-01-01..{aired}-12-31,2099-01-01..2099-12-31&genre=18&kind=all", headers=home)
        drama_shows = call("GET", f"/calendar/films?from={aired}-01-01&to={aired}-12-31&genre=18&kind=show", headers=home)
        comedies = call("GET", f"/calendar/films?from={aired}-01-01&to={aired}-12-31&genre=35&kind=show", headers=home)
        check("a genre both kinds have counts the films and the shows of it together, and the library's shows of it are its own",
              [((c.get("of") or {}).get("movie") or {}).get("tmdb") for c in dramas.get("counts", [])] == [0, 20]
              and [((c.get("of") or {}).get("show") or {}).get("tmdb") for c in dramas.get("counts", [])] == [3, 3]
              and [c.get("tmdb") for c in dramas.get("counts", [])] == [3, 23]
              and [f.get("tmdb") for f in drama_shows.get("films", [])] == [1396] and [i.get("kind") for i in drama_shows.get("own", [])] == ["show"]
              and comedies.get("films") == [] and comedies.get("own") == [] and comedies.get("count") == 0,
              str(dramas)[:400] + str(drama_shows)[:200] + str(comedies)[:200])
        before = len(StandIn.asked)
        her_comedies = call("GET", "/calendar/films?from=2008-01-01&to=2008-12-31&actor=1&genre=35", headers=home)
        her_dramas = call("GET", "/calendar/counts?ranges=2008-01-01..2008-12-31,2099-01-01..2099-12-31&actor=1&genre=18", headers=home)
        her_frights = call("GET", "/calendar/films?from=2008-01-01&to=2099-12-31&actor=1&genre=27&kind=show", headers=home)
        her_shows_funny = call("GET", "/calendar/films?from=2009-01-01&to=2009-12-31&actor=1&genre=35&kind=all", headers=home)
        asked_her = [p for p, _ in StandIn.asked[before:] if p.startswith("/3/person/") or p.startswith("/3/discover/")]
        check("someone's films of a genre are picked out of their list, which is not asked for again",
              [f.get("tmdb") for f in her_comedies.get("films", [])] == [1001] and her_comedies.get("count") == 1
              and [c.get("tmdb") for c in her_dramas.get("counts", [])] == [0, 1]
              and her_frights.get("films") == [] and her_frights.get("count") == 0
              and [(f.get("kind"), f.get("tmdb")) for f in her_shows_funny.get("films", [])] == [("show", 2001)]
              and asked_her == [], str(her_comedies)[:200] + str(her_dramas)[:200] + str(her_shows_funny)[:200] + str(asked_her))
        unread = [call("GET", f"/calendar/counts?ranges={ever}&genre={text}", headers=home) for text in ("", "0", "drama", "-5")]
        check("a genre that is no number of TMDB's narrows nothing",
              all((a.get("counts") or [{}])[0] == (whole.get("counts") or [{}])[0] for a in unread), str(unread)[:300])

        print("A film pinned from the release calendar (second server)")
        movie_libs = sorted(l["id"] for l in call("GET", "/libraries", headers=home)["libraries"] if l["kind"] == "movies")
        check("pinning is refused to a stranger the server does not let in, and offered to whoever watches",
              call("POST", "/calendar/wanted", {"tmdb": PINNED["id"]}).get("http_error") in (401, 403)
              and call("GET", f"/calendar/films?from={PINNED['date']}&to={PINNED['date']}", headers=home).get("can_pin") is True)
        # A look at the film before it is pinned: what TMDB tells of it, and its trailer, pulled the moment it is asked for.
        glance_path = f"/calendar/films/{PINNED['id']}"
        glance_first = call("GET", glance_path, headers=home)
        glance = glance_first
        for _ in range(200):
            if (glance.get("trailer") or {}).get("state") not in ("queued", "running"):
                break
            time.sleep(0.2)
            glance = call("GET", glance_path, headers=home)
        glance_ru = glance.get("title") == PINNED["ru"]
        glance_trailer = glance.get("trailer") or {}
        glance_clip = (call("GET", glance_trailer["url"][len("/api/v1"):], headers={**home, "Range": "bytes=0-99"}, raw=True)
                       if glance_trailer.get("url") else (0, {}, b""))
        glance_jobs = [j for j in call("GET", "/pulls", headers=home)["jobs"] if j["what"] == "look"]
        check("a film of the calendar is looked at before it is pinned: what TMDB tells of it, and its trailer pulled at once, ahead of every other download",
              call("GET", glance_path).get("http_error") in (401, 403)
              and (glance_first.get("trailer") or {}).get("state") in ("queued", "running", "ready")
              and glance.get("title") == PINNED["ru" if glance_ru else "en"]
              and glance.get("overview") == ("Он ещё не вышел." if glance_ru else "It is not out yet.")
              and glance.get("date") == PINNED["date"] and glance.get("runtime") == 101 and glance.get("rating") == PINNED["rating"]
              and glance.get("directors") == ["Ana Lumen"] and [c["name"] for c in glance.get("cast", [])] == ["Marek Oleander"]
              and glance.get("item") is None and glance.get("pinned") is False and glance.get("can_pin") is True
              and glance_trailer.get("state") == "ready" and glance_trailer.get("name") == "Teaser Trailer"
              and glance_clip[0] == 206 and glance_clip[1].get("Content-Type") == "video/mp4" and len(glance_clip[2]) == 100
              and len(glance_jobs) == 1 and glance_jobs[0]["state"] == "done" and glance_jobs[0].get("now") is True and glance_jobs[0]["auto"] is False,
              str(glance)[:500] + str(glance_clip[0]) + str(glance_jobs))
        glance_backdrop = call("GET", (glance.get("backdrop") or "/api/v1/nowhere")[len("/api/v1"):], headers=home, raw=True)
        check("its pictures come larger than a card's, in the sizes there are",
              glance_backdrop[0] == 200 and glance_backdrop[1].get("Content-Type") == "image/jpeg" and "size=w780" in (glance.get("backdrop") or "")
              and call("GET", "/calendar/picture?path=/pinned-backdrop.jpg&size=original", headers=home).get("http_error") == 400
              and any(p.startswith("/t/p/w780/pinned-backdrop.jpg") for p in StandIn.seen), str(glance_backdrop[0]) + str(glance.get("backdrop")))
        glance_away = call("DELETE", glance_path + "/trailer", headers=home)
        check("looking away stops only a trailer that still waited for its turn", glance_away == {"ok": True, "stopped": 0}
              and call("GET", glance_trailer.get("url", "/api/v1/nowhere")[len("/api/v1"):], headers=home, raw=True)[0] == 200, str(glance_away))
        # A look at a show: the same, of what TMDB tells of a show. Its number is the film's own, and it is another title.
        show_path = f"/calendar/films/{COMING_SHOW['id']}?kind=show"
        show_first = call("GET", show_path, headers=home)
        show_look = show_first
        for _ in range(200):
            if (show_look.get("trailer") or {}).get("state") not in ("queued", "running"):
                break
            time.sleep(0.2)
            show_look = call("GET", show_path, headers=home)
        show_trailer = show_look.get("trailer") or {}
        show_clip = (call("GET", show_trailer["url"][len("/api/v1"):], headers={**home, "Range": "bytes=0-99"}, raw=True)
                     if show_trailer.get("url") else (0, {}, b""))
        film_still = call("GET", glance_path, headers=home)
        show_away = call("DELETE", f"/calendar/films/{COMING_SHOW['id']}/trailer?kind=show", headers=home)
        check("a show of the calendar is looked at like a film: what TMDB tells of it and its trailer, kept apart from the film of the same number",
              (show_first.get("trailer") or {}).get("state") in ("queued", "running", "ready")
              and show_look.get("kind") == "show" and show_look.get("title") in (COMING_SHOW["ru"], COMING_SHOW["en"])
              and show_look.get("date") == COMING_SHOW["date"] and show_look.get("runtime") == 48 and show_look.get("certification") == "TV-14"
              and show_look.get("creators") == ["Vera Holm"] and show_look.get("directors") == [] and show_look.get("networks") == ["Northern"]
              and (show_look.get("seasons"), show_look.get("episodes")) == (1, 8) and [c["name"] for c in show_look.get("cast", [])] == ["Ilse Brandt"]
              and show_look.get("item") is None and show_look.get("can_pin") is False
              and show_trailer.get("state") == "ready" and show_trailer.get("name") == "Series Trailer" and show_trailer.get("url", "").endswith("&kind=show")
              and show_clip[0] == 206 and show_clip[1].get("Content-Type") == "video/mp4"
              and film_still.get("kind") == "movie" and film_still.get("title") == glance.get("title")
              and (film_still.get("trailer") or {}).get("name") == "Teaser Trailer" and (film_still.get("trailer") or {}).get("url") == glance_trailer.get("url")
              and show_away == {"ok": True, "stopped": 0},
              str(show_look)[:500] + str(show_clip[0]) + str(film_still.get("trailer")))
        # The trailers on a television: each by its own address, under the title it is of.
        look_tv = StandInTv("Look TV", home, forwarded="192.168.50.79")
        try:
            answer, now, got = look_tv.play({"clip": glance_trailer.get("url", "")})
            check("the trailer pulled for a film of the calendar plays on a television, under the film's name",
                  now.get("clip") == glance_trailer.get("url") and now.get("title") == glance.get("title") and now.get("state") == "playing"
                  and now.get("converted") is False and got.get("file", {}).get("status") == 206 and got["file"].get("type") == "video/mp4",
                  f"{answer} {now} {got}"[:500])
            loaded = [e["message"] for e in look_tv.heard("heard") if e.get("type") == "LOAD"]
            answer, now, got = look_tv.play({"clip": show_trailer.get("url", "")})
            check("a show's trailer is the show's, and the television is told what each is",
                  now.get("clip") == show_trailer.get("url") and now.get("title") == show_look.get("title") and now.get("state") == "playing"
                  and got.get("file", {}).get("status") == 206
                  and loaded and loaded[-1]["media"]["metadata"].get("title") == glance.get("title") and loaded[-1]["media"]["metadata"].get("subtitle") == "Teaser Trailer"
                  and loaded[-1]["media"].get("streamType") == "BUFFERED", f"{now} {loaded[-1:]}"[:500])
            never, _, _ = look_tv.play({"clip": "/api/v1/calendar/films/987654321/trailer"}, want="never", seconds=0)
            check("a trailer nobody looked at is not there to play", never.get("http_error") == 404 and look_tv.now().get("clip") == show_trailer.get("url"), str(never)[:200])
            look_tv.control("stop")
        finally:
            look_tv.close()
        # An adult PIN set while the film is looked at: rated for thirteen and up, it asks for a PIN that lets twelve through.
        glance_url = glance_trailer.get("url", "/api/v1/nowhere")[len("/api/v1"):]
        glance_pin = call("PUT", "/pin", {"pin": "2468", "age": 12}, headers=home)
        glance_held = call("GET", glance_path, headers=home).get("trailer") or {}
        glance_refused = call("GET", glance_url, headers=home, raw=True)[0]
        show_held = call("GET", show_path, headers=home).get("trailer") or {}
        show_refused = call("GET", show_trailer.get("url", "/api/v1/nowhere")[len("/api/v1"):], headers=home, raw=True)[0]
        call("PUT", "/pin", {"age": 13, "current": "2468"}, headers=home)
        glance_let = call("GET", glance_path, headers=home).get("trailer") or {}
        glance_let_clip = call("GET", glance_url, headers=home, raw=True)[0]
        glance_unpin = call("DELETE", "/pin", {"pin": "2468"}, headers=home)
        check("under an adult PIN, a film rated for older plays no trailer before it is pinned: neither offered nor handed out; one the PIN's age lets through plays",
              glance.get("certification") == "PG-13" and glance_pin.get("on") is True
              and glance_held.get("state") == "none" and "PIN" in (glance_held.get("why") or "") and not glance_held.get("url") and glance_refused == 403
              and glance_let.get("state") == "ready" and glance_let_clip == 200 and glance_unpin.get("on") is False
              # A show rated for fourteen and up is held back the same way, by its own rating.
              and show_held.get("state") == "none" and "PIN" in (show_held.get("why") or "") and show_refused == 403,
              str(glance.get("certification")) + str(glance_pin) + str(glance_held) + str(glance_refused) + str(glance_let) + str(glance_let_clip)
              + str(show_held) + str(show_refused))
        pinned = call("POST", "/calendar/wanted", {"tmdb": PINNED["id"], "title": PINNED["en"], "date": PINNED["date"]}, headers=home)
        pin_id = pinned.get("item")
        pin_page = call("GET", f"/items/{pin_id}", headers=home)
        glance_after = call("GET", glance_path, headers=home)
        glance_adopted = [f for f in pin_page.get("extras", []) if f.get("origin") == "youtube:pinTrailerA"]
        check("pinned, the trailer it was looked at with is its own at once, and is not pulled a second time",
              pinned.get("trailer_there") is True and len(glance_adopted) == 1
              and glance_adopted[0].get("extra_type") == "trailer" and glance_adopted[0].get("label") == "Teaser Trailer"
              and "youtube:pinTrailerA" not in [j["key"] for j in call("GET", f"/pulls?item={pin_id}", headers=home)["jobs"]]
              and glance_after.get("item") == pin_id and glance_after.get("pinned") is True and (glance_after.get("trailer") or {}).get("state") == "none",
              str(pinned) + str(pin_page.get("extras"))[:300] + str(glance_after)[:200])
        check("a film the library lacks is pinned from the calendar: a title in the first library of films, with TMDB's details and artwork, and no film",
              pinned.get("created") is True and pin_page.get("wanted") is True and pin_page.get("library_id") == movie_libs[0]
              and pin_page.get("title") == PINNED["en"] and pin_page.get("release_date") == PINNED["date"] and pin_page.get("rating") == PINNED["rating"]
              and pin_page.get("overview") == "It is not out yet." and pin_page["images"]["poster"] and pin_page.get("files") == [], str(pin_page)[:400])
        pin_jobs = pulls_done(pin_id)
        check("its trailers, extras and theme are fetched at once, whatever Settings say a fetch also gets",
              media_of(pin_id) == (["youtube:pinFeatureA", "youtube:pinTrailerA"], ["youtube:pinThemeAAA"]), str(pin_jobs)[:300])
        again = call("POST", "/calendar/wanted", {"tmdb": PINNED["id"], "title": PINNED["en"]}, headers=home)
        in_list = [i for i in call("GET", f"/items?kind=movie&library={movie_libs[0]}&limit=200", headers=home)["items"] if i["id"] == pin_id]
        check("pinned again, it is the same title; it stands among the films, said to be pinned, with the day it comes out",
              again == {"item": pin_id, "created": False} and in_list and in_list[0].get("wanted") is True
              and in_list[0].get("release_date") == PINNED["date"], str(again) + str(in_list)[:300])
        june = call("GET", "/calendar/films?from=2099-06-01&to=2099-06-30", headers=home)
        june_counts = call("GET", "/calendar/counts?ranges=2099-06-01..2099-06-30", headers=home)
        on_calendar = [f for f in june.get("films", []) if f.get("tmdb") == PINNED["id"]]
        check("on the calendar it stays among TMDB's films, pinned, opening its page; it is not counted as the library's own",
              on_calendar and on_calendar[0].get("item") == pin_id and on_calendar[0].get("pinned") is True
              and pin_id not in [i["id"] for i in june.get("own", [])] and (june_counts.get("counts") or [{}])[0].get("own") == 0
              and not [f for f in june.get("films", []) if f.get("tmdb") != PINNED["id"] and f.get("pinned")],
              str(june)[:400] + str(june_counts))
        picks = {i["id"] for _ in range(25) for i in call("GET", f"/items?kind=movie&library={movie_libs[0]}&sort=random&limit=1", headers=home)["items"]}
        rows = [it["id"] for row in call("GET", "/home", headers=home).get("rows", []) for it in row.get("items", [])]
        check("it is never picked at random, nor among the films recently added", picks and pin_id not in picks and pin_id not in rows, str(picks))
        teaser = [f for f in call("GET", f"/items/{pin_id}", headers=home)["extras"] if f.get("origin") == "youtube:pinTrailerA"]
        played = call("POST", f"/files/{teaser[0]['id']}/playback", {"caps": WEB}, headers=home) if teaser else {}
        call("POST", f"/libraries/{movie_libs[0]}/scan", {}, headers=home)
        time.sleep(0.5)
        scans_done()
        told = call("POST", f"/items/{pin_id}/progress", {"position": 2.0, "duration": 2.0, "event": "ended"}, headers=home)
        after = call("GET", f"/items/{pin_id}", headers=home)
        check("its trailer plays, a scan leaves it be, and what a player tells of it counts for nothing",
              played.get("url") and after.get("wanted") is True and told.get("played") is False and not (after.get("state") or {}).get("played"),
              str(played)[:200] + str(told) + str(after.get("state")))
        # The film itself comes, into another library, not fetched yet: found by its name and year.
        place("pinned/The Pinned One (2099)/The Pinned One (2099).mkv")
        came = call("POST", "/libraries", {"name": "Пришедшие", "kind": "movies", "paths": [os.path.join(cyr, "pinned")]}, headers=home)
        came_id = came.get("id") or came.get("library", {}).get("id")
        scans_done()
        for _ in range(100):
            if call("GET", f"/items/{pin_id}", headers=home).get("http_error") == 404:
                break
            time.sleep(0.2)
        arrived = call("GET", f"/items?kind=movie&library={came_id}", headers=home).get("items", [])
        film = call("GET", f"/items/{arrived[0]['id']}", headers=home) if arrived else {}
        moved = [f for f in film.get("extras", []) if f.get("origin") == "youtube:pinTrailerA"]
        st_moved = call("GET", f"/files/{moved[0]['id']}/stream", headers={**home, "Range": "bytes=0-99"}, raw=True)[0] if moved else 0
        check("when the film itself comes, the pin goes into it: its trailers, extras and theme move over, and it is fetched as the pin was",
              call("GET", f"/items/{pin_id}", headers=home).get("http_error") == 404 and film.get("tmdb_id") == PINNED["id"] and not film.get("wanted")
              and media_of(film.get("id", 0)) == (["youtube:pinFeatureA", "youtube:pinTrailerA"], ["youtube:pinThemeAAA"]) and st_moved in (200, 206)
              and not os.path.exists(os.path.join(data2, "metadata", "items", str(pin_id))), str(film)[:400])
        call("DELETE", f"/libraries/{came_id}", headers=home)
        top = max(i["id"] for i in call("GET", "/items?limit=500&sort=added&order=desc", headers=home)["items"])
        repinned = call("POST", "/calendar/wanted", {"tmdb": PINNED["id"], "title": PINNED["en"], "date": PINNED["date"]}, headers=home)
        pulls_done(repinned.get("item", 0))
        unpinned = call("DELETE", f"/calendar/wanted/{repinned.get('item')}", headers=home)
        real_film = next(i["id"] for i in call("GET", f"/items?kind=movie&library={movie_libs[0]}&limit=50", headers=home)["items"] if not i.get("wanted"))
        again = call("POST", "/calendar/wanted", {"tmdb": PINNED["id"], "title": PINNED["en"], "date": PINNED["date"]}, headers=home)
        again_page = call("GET", f"/items/{again.get('item')}", headers=home)
        call("DELETE", f"/calendar/wanted/{again.get('item')}", headers=home)
        check("a film pinned after one was unpinned is a title of its own: a number never given before, its pictures by new addresses",
              again.get("created") is True and again.get("item", 0) > max(top, repinned.get("item", 0))
              and again_page.get("images", {}).get("poster") and again_page["images"]["poster"] != pin_page["images"]["poster"]
              and not call("GET", f"/pulls?item={repinned.get('item')}", headers=home)["jobs"], str(again) + str(again_page.get("images")))
        check("unpinned, it goes, with what was fetched for it", repinned.get("created") is True and unpinned.get("ok") is True
              and call("GET", f"/items/{repinned.get('item')}", headers=home).get("http_error") == 404
              and not os.path.exists(os.path.join(data2, "metadata", "items", str(repinned.get("item"))))
              and call("DELETE", f"/calendar/wanted/{real_film}", headers=home).get("http_error") == 404
              and call("GET", f"/items/{real_film}", headers=home).get("id") == real_film, str(unpinned))

        print("A show pinned from the release calendar (second server)")
        show_libs = sorted(l["id"] for l in call("GET", "/libraries", headers=home)["libraries"] if l["kind"] == "shows")
        check("whoever may pin a film may pin a show, where there is a library of shows: the calendar says which of its titles may be pinned",
              shows_listed.get("can_pin_shows") is True and shows_listed.get("can_pin") is False
              and films_listed.get("can_pin_shows") is False and films_listed.get("can_pin") is True
              and each["2099"][2].get("can_pin") is True and each["2099"][2].get("can_pin_shows") is True
              and show_look.get("can_pin_shows") is True and glance.get("can_pin_shows") is False and len(show_libs) >= 1
              and call("POST", "/calendar/wanted", {"tmdb": COMING_SHOW["id"], "kind": "show"}).get("http_error") in (401, 403),
              str([shows_listed.get("can_pin_shows"), films_listed.get("can_pin_shows"), each["2099"][2].get("can_pin_shows"), show_look.get("can_pin_shows")]))
        # The film of the same number is pinned beside it: TMDB counts its films and its shows apart, and so do the pins.
        film_twin = call("POST", "/calendar/wanted", {"tmdb": PINNED["id"], "title": PINNED["en"], "date": PINNED["date"]}, headers=home)
        pulls_done(film_twin.get("item", 0))
        show_ready = call("GET", show_path, headers=home)
        show_pinned = call("POST", "/calendar/wanted", {"tmdb": COMING_SHOW["id"], "kind": "show", "title": COMING_SHOW["en"], "date": COMING_SHOW["date"]},
                           headers=home)
        show_pin = show_pinned.get("item") or 0
        show_jobs = pulls_done(show_pin)
        show_page = call("GET", f"/items/{show_pin}", headers=home)
        check("a show the library lacks is pinned from the calendar: a title in the first library of shows, with TMDB's details, and no season or episode",
              show_pinned.get("created") is True and show_page.get("kind") == "show" and show_page.get("wanted") is True
              and show_page.get("library_id") == show_libs[0] and show_page.get("tmdb_id") == COMING_SHOW["id"]
              and show_page.get("title") in (COMING_SHOW["ru"], COMING_SHOW["en"]) and show_page.get("release_date") == COMING_SHOW["date"]
              and show_page.get("year") == 2099 and show_page.get("rating") == COMING_SHOW["rating"] and show_page.get("fetched") is True
              and not show_page.get("children_items") and not show_page.get("play_next") and bool(show_page.get("images", {}).get("poster")),
              str(show_pinned) + str({k: show_page.get(k) for k in ("kind", "wanted", "library_id", "tmdb_id", "title", "release_date", "year", "rating", "fetched")}))
        check("…with the trailer it was looked at with, its other videos and its theme music; the film of its number is another title with its own",
              (show_ready.get("trailer") or {}).get("state") == "ready" and show_pinned.get("trailer_there") is True
              and "youtube:showTrailrA" not in [j["key"] for j in show_jobs]
              and media_of(show_pin) == (["youtube:showFeatrtA", "youtube:showTrailrA"], ["youtube:showThemeAA"])
              and film_twin.get("created") is True and film_twin.get("item") != show_pin
              and call("GET", f"/items/{film_twin.get('item')}", headers=home).get("kind") == "movie"
              and media_of(film_twin.get("item", 0)) == (["youtube:pinFeatureA", "youtube:pinTrailerA"], ["youtube:pinThemeAAA"]),
              str(show_pinned) + str(show_jobs)[:300] + str(film_twin))
        show_again = call("POST", "/calendar/wanted", {"tmdb": COMING_SHOW["id"], "kind": "shows", "title": COMING_SHOW["en"]}, headers=home)
        among_shows = [i for i in call("GET", f"/items?kind=show&library={show_libs[0]}&limit=200", headers=home)["items"] if i["id"] == show_pin]
        on_shows = [f for f in call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31&kind=show", headers=home).get("films", []) if f.get("tmdb") == COMING_SHOW["id"]]
        on_both = {f.get("kind"): f for f in call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31&kind=all", headers=home).get("films", [])
                   if f.get("tmdb") == COMING_SHOW["id"]}
        on_films = [f for f in call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31", headers=home).get("films", []) if f.get("tmdb") == PINNED["id"]]
        look_after = call("GET", show_path, headers=home)
        lucky = {i["id"] for _ in range(20) for i in call("GET", f"/items?kind=show&library={show_libs[0]}&sort=random&limit=1", headers=home)["items"]}
        check("pinned again, it is the same title; it stands among the shows, said to be pinned, with the day it starts, and is never the pick at random",
              show_again == {"item": show_pin, "created": False} and bool(among_shows) and among_shows[0].get("wanted") is True
              and among_shows[0].get("release_date") == COMING_SHOW["date"] and show_pin not in lucky and len(lucky) >= 1, str(show_again) + str(among_shows)[:300])
        check("on the calendar it is pinned among the shows and opens its page, of shows alone or with the films; the film of its number opens the film's",
              bool(on_shows) and on_shows[0].get("item") == show_pin and on_shows[0].get("pinned") is True
              and (on_both.get("show") or {}).get("item") == show_pin and (on_both.get("show") or {}).get("pinned") is True
              and (on_both.get("movie") or {}).get("item") == film_twin.get("item") and (on_both.get("movie") or {}).get("pinned") is True
              and bool(on_films) and on_films[0].get("item") == film_twin.get("item")
              and look_after.get("item") == show_pin and look_after.get("pinned") is True and (look_after.get("trailer") or {}).get("state") == "none",
              str(on_shows)[:200] + str(on_both)[:400] + str(look_after)[:200])
        call("POST", f"/libraries/{show_libs[0]}/scan", {}, headers=home)
        time.sleep(0.5)
        scans_done()
        show_clip_of = [f for f in call("GET", f"/items/{show_pin}", headers=home).get("extras", []) if f.get("origin") == "youtube:showTrailrA"]
        show_played = call("POST", f"/files/{show_clip_of[0]['id']}/playback", {"caps": WEB}, headers=home) if show_clip_of else {}
        show_told = call("POST", f"/items/{show_pin}/progress", {"position": 2.0, "duration": 2.0, "event": "ended"}, headers=home)
        check("a scan of its library leaves it be, its trailer plays, and what a player tells of it counts for nothing",
              call("GET", f"/items/{show_pin}", headers=home).get("wanted") is True and bool(show_played.get("url")) and show_told.get("played") is False,
              str(show_played)[:200] + str(show_told))
        show_unpinned = call("DELETE", f"/calendar/wanted/{show_pin}", headers=home)
        show_gone = call("GET", f"/items/{show_pin}", headers=home).get("http_error")
        film_stays = call("GET", f"/items/{film_twin.get('item')}", headers=home).get("wanted")
        show_anew = call("POST", "/calendar/wanted", {"tmdb": COMING_SHOW["id"], "kind": "show", "title": COMING_SHOW["en"], "date": COMING_SHOW["date"]}, headers=home)
        show_pin2 = show_anew.get("item") or 0
        pulls_done(show_pin2)
        check("unpinned, it goes, with what was fetched for it, and the film of its number stays pinned; pinned anew, it is a title of its own",
              show_unpinned.get("ok") is True and show_gone == 404 and film_stays is True
              and not os.path.exists(os.path.join(data2, "metadata", "items", str(show_pin)))
              and show_anew.get("created") is True and show_pin2 > max(show_pin, film_twin.get("item", 0))
              and media_of(show_pin2) == (["youtube:showFeatrtA", "youtube:showTrailrA"], ["youtube:showThemeAA"]), str(show_unpinned) + str(show_anew))
        # The show itself comes, into another library, its folder saying no year and not fetched yet: found by its name.
        place("coming/The Coming Show/Season 01/The Coming Show S01E01.mkv")
        place("coming/The Coming Show/Season 01/The Coming Show S01E02.mkv")
        show_came = call("POST", "/libraries", {"name": "Пришедшие сериалы", "kind": "shows", "paths": [os.path.join(cyr, "coming")]}, headers=home)
        show_came_id = show_came.get("id") or show_came.get("library", {}).get("id")
        scans_done()
        for _ in range(100):
            if call("GET", f"/items/{show_pin2}", headers=home).get("http_error") == 404:
                break
            time.sleep(0.2)
        came_shows = call("GET", f"/items?kind=show&library={show_came_id}", headers=home).get("items", [])
        real_show = call("GET", f"/items/{came_shows[0]['id']}", headers=home) if came_shows else {}
        show_moved = [f for f in real_show.get("extras", []) if f.get("origin") == "youtube:showTrailrA"]
        show_moved_plays = call("GET", f"/files/{show_moved[0]['id']}/stream", headers={**home, "Range": "bytes=0-99"}, raw=True)[0] if show_moved else 0
        on_shows_now = [f for f in call("GET", "/calendar/films?from=2099-01-01&to=2099-12-31&kind=show", headers=home).get("films", []) if f.get("tmdb") == COMING_SHOW["id"]]
        check("when the show itself comes, the pin goes into it: its trailers, extras and theme move over, and it is fetched as the pin was",
              call("GET", f"/items/{show_pin2}", headers=home).get("http_error") == 404 and real_show.get("tmdb_id") == COMING_SHOW["id"]
              and not real_show.get("wanted") and len(real_show.get("children_items") or []) == 1
              and media_of(real_show.get("id", 0)) == (["youtube:showFeatrtA", "youtube:showTrailrA"], ["youtube:showThemeAA"]) and show_moved_plays in (200, 206)
              and not os.path.exists(os.path.join(data2, "metadata", "items", str(show_pin2)))
              and bool(on_shows_now) and on_shows_now[0].get("item") == real_show.get("id") and on_shows_now[0].get("pinned") is False,
              str(real_show)[:400] + str(on_shows_now)[:200])
        show_once_more = call("POST", "/calendar/wanted", {"tmdb": COMING_SHOW["id"], "kind": "show", "title": COMING_SHOW["en"]}, headers=home)
        check("a show the library has is not pinned over, and is not unpinned; the film of its number is still the film's pin",
              show_once_more == {"item": real_show.get("id"), "created": False}
              and call("DELETE", f"/calendar/wanted/{real_show.get('id')}", headers=home).get("http_error") == 404
              and call("GET", f"/items/{real_show.get('id')}", headers=home).get("id") == real_show.get("id")
              and call("GET", f"/items/{film_twin.get('item')}", headers=home).get("wanted") is True, str(show_once_more))
        call("DELETE", f"/libraries/{show_came_id}", headers=home)
        call("DELETE", f"/calendar/wanted/{film_twin.get('item')}", headers=home)

        print("The home's address: the router left alone unless asked, the internet asked once at a press (second server)")
        reach = lambda: call("GET", "/access", headers=home).get("from_outside", {})
        before = reach()
        check("as installed the router is left alone and nothing is looked up on the internet",
              call("GET", "/settings", headers=home).get("outside.router") == "off" and before.get("router", {}).get("choice") == "off"
              and before["router"].get("error") is None and not any(p.startswith("/ip") for p in StandIn.seen), str(before.get("router")))
        outsider = call("POST", "/access/outside/lookup")
        found = call("POST", "/access/outside/lookup", headers=home)
        asked_ip = [p for p in StandIn.seen if p.startswith("/ip")]
        call("PUT", "/settings", {"outside.address": found.get("address", "")}, headers=home)
        after = reach()
        check("Look up asks the internet once, the next service when one fails, and what it finds is given to apps once saved",
              outsider.get("http_error") in (401, 403) and found.get("address") == "203.0.113.7" and asked_ip == ["/ip-gone", "/ip"]
              and after.get("addresses", [])[:1] == ["203.0.113.7"] and not any(p.startswith("/ip") for p in StandIn.seen[len(StandIn.seen) - 5:] if p not in asked_ip),
              str(outsider)[:120] + str(found) + str(asked_ip) + str(after.get("addresses")))
        call("PUT", "/settings", {"outside.router": "ask"}, headers=home)
        asking = {}
        for _ in range(60):
            asking = reach().get("router", {})
            if asking.get("error") or asking.get("public"):
                break
            time.sleep(0.25)
        check("asked for, the router is asked, and says why when it does not answer", asking.get("choice") == "ask" and (asking.get("error") or asking.get("public")),
              str(asking))
        call("PUT", "/settings", {"outside.router": "off", "outside.address": ""}, headers=home)
        upnp = {}
        for _ in range(60):
            upnp = reach().get("upnp", {})
            if upnp.get("state") in ("on", "off", "unknown") and not upnp.get("checking"):
                break
            time.sleep(0.25)
        check("whether the router has UPnP is looked at for the settings, without asking anything of the internet",
              upnp.get("state") in ("on", "off", "unknown") and upnp.get("checked_at") and not any(p.startswith("/ip") for p in StandIn.seen[-20:] if p not in asked_ip),
              str(upnp))

        print("Deleting a title from disk (second server)")
        doomed = os.path.join(tmp, "doomed")

        def put(rel, what=None):
            """A file in the folder the next checks delete from: a clip, a picture, or a line of text."""
            path = os.path.join(doomed, rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            if what is None:
                shutil.copyfile(clip if rel.endswith(".mkv") else picture, path)
            else:
                open(path, "w").write(what)
            return path

        # A film in a folder of its own with subtitles, notes, a poster and a file that is none of the film's;
        # a loose film with subtitles; one to keep; and a show with two episodes.
        own = [put("films/Own Folder (2001)/Own Folder (2001).mkv"), put("films/Own Folder (2001)/Own Folder (2001).ru.srt", "1\n00:00:00,000 --> 00:00:01,000\nПривет\n"),
               put("films/Own Folder (2001)/movie.nfo", "<movie><title>Own Folder</title></movie>"), put("films/Own Folder (2001)/poster.jpg")]
        stray = put("films/Own Folder (2001)/shopping list.txt", "milk")
        loose = [put("films/Loose (2002).mkv"), put("films/Loose (2002).srt", "1\n00:00:00,000 --> 00:00:01,000\nHello\n")]
        keep = put("films/Keep (2003).mkv")
        episodes = [put("shows/Short Show (2010)/Season 01/Short Show S01E01.mkv"), put("shows/Short Show (2010)/Season 01/Short Show S01E02.mkv")]
        show_notes = put("shows/Short Show (2010)/tvshow.nfo", "<tvshow><title>Short Show</title></tvshow>")
        call("POST", "/libraries", {"name": "Doomed films", "kind": "movies", "paths": [os.path.join(doomed, "films")]}, headers=home)
        call("POST", "/libraries", {"name": "Doomed shows", "kind": "shows", "paths": [os.path.join(doomed, "shows")]}, headers=home)
        libs = scans_done()
        films = {i["title"]: i for i in call("GET", f"/items?kind=movie&library={libs['Doomed films']['id']}", headers=home)["items"]}
        show = call("GET", f"/items?kind=show&library={libs['Doomed shows']['id']}", headers=home)["items"][0]
        plan = call("GET", f"/items/{films['Own Folder']['id']}/disk", headers=home)
        refused = call("DELETE", f"/items/{films['Own Folder']['id']}/disk", headers=home)
        check("as installed nothing can be deleted from disk",
              call("GET", "/settings", headers=home)["files.delete"] is False and call("GET", "/auth/me", headers=home)["can_delete"] is False
              and plan["cannot"] == "Deleting from disk is switched off in Settings." and refused.get("http_error") == 403 and all(os.path.exists(f) for f in own),
              str(plan)[:300] + str(refused)[:200])
        call("PUT", "/settings", {"files.delete": True}, headers=home)
        plan = call("GET", f"/items/{films['Own Folder']['id']}/disk", headers=home)
        check("switched on, a film's files are listed: the film, its subtitles, its notes and its poster, and nothing else in its folder",
              call("GET", "/auth/me", headers=home)["can_delete"] is True and plan["cannot"] is None
              and sorted((os.path.basename(f["path"]), f["what"]) for f in plan["files"])
              == [("Own Folder (2001).mkv", "film"), ("Own Folder (2001).ru.srt", "subtitles"), ("movie.nfo", "notes"), ("poster.jpg", "picture")]
              and plan["bytes"] == sum(os.path.getsize(f) for f in own), str(plan)[:600])
        r = call("DELETE", f"/items/{films['Own Folder']['id']}/disk", headers=home)
        check("deleting removes exactly those files, keeps the folder for what else is in it, and takes the film out of the library",
              (r.get("deleted"), r.get("kept"), r.get("gone"), r.get("folders")) == (4, [], True, 0) and not any(os.path.exists(f) for f in own)
              and os.path.exists(stray) and os.path.exists(keep) and call("GET", f"/items/{films['Own Folder']['id']}", headers=home).get("http_error") == 404
              and sorted(i["title"] for i in call("GET", f"/items?kind=movie&library={libs['Doomed films']['id']}", headers=home)["items"]) == ["Keep", "Loose"], str(r)[:300])
        r = call("DELETE", f"/items/{films['Loose']['id']}/disk", headers=home)
        check("a loose film goes with its subtitles; the library's own folder is never removed",
              r.get("deleted") == 2 and r.get("gone") is True and not any(os.path.exists(f) for f in loose) and os.path.isdir(os.path.join(doomed, "films")) and os.path.exists(keep), str(r)[:300])
        season = (call("GET", f"/items?parent={show['id']}", headers=home).get("items") or [{}])[0]
        first = sorted(call("GET", f"/items?parent={season.get('id')}", headers=home).get("items") or [{}], key=lambda e: e.get("index_number") or 0)[0]
        r = call("DELETE", f"/items/{first.get('id')}/disk", headers=home)
        left = call("GET", f"/items/{show['id']}", headers=home)
        check("one episode can be deleted and the show stays",
              r.get("deleted") == 1 and r.get("gone") is True and not os.path.exists(episodes[0]) and os.path.exists(episodes[1]) and left.get("title") == "Short Show", str(r)[:300] + str(first)[:200])
        plan = call("GET", f"/items/{show['id']}/disk", headers=home)
        r = call("DELETE", f"/items/{show['id']}/disk", headers=home)
        check("a whole show goes with its notes, and its folders with it once they are empty",
              sorted(os.path.basename(f["path"]) for f in plan["files"]) == ["Short Show S01E02.mkv", "tvshow.nfo"] and r.get("deleted") == 2 and r.get("gone") is True
              and r.get("folders") == 2 and not os.path.exists(os.path.join(doomed, "shows", "Short Show (2010)")) and os.path.isdir(os.path.join(doomed, "shows"))
              and call("GET", f"/items/{show['id']}", headers=home).get("http_error") == 404, str(plan)[:300] + str(r)[:300])
        if os.geteuid() != 0:
            # A folder the server's user may not change (root may change everything, so this is only for an ordinary user).
            locked = put("films/Locked (2004)/Locked (2004).mkv")
            call("POST", f"/libraries/{libs['Doomed films']['id']}/scan", headers=home)
            scans_done()
            lock_id = [i for i in call("GET", f"/items?kind=movie&library={libs['Doomed films']['id']}", headers=home)["items"] if i["title"] == "Locked"][0]["id"]
            os.chmod(os.path.dirname(locked), 0o555)
            plan = call("GET", f"/items/{lock_id}/disk", headers=home)
            r = call("DELETE", f"/items/{lock_id}/disk", headers=home)
            os.chmod(os.path.dirname(locked), 0o755)
            check("where the system does not allow it, nothing is deleted and the reason is given",
                  "has no right to change it" in (plan.get("cannot") or "") and r.get("http_error") == 403 and "has no right" in r.get("body", "") and os.path.exists(locked), str(plan)[:300] + str(r)[:200])
        off = call("DELETE", f"/items/{films['Keep']['id']}/disk")
        check("deleting from disk is the owner's business", off.get("http_error") in (401, 403) and os.path.exists(keep), str(off)[:120])
        call("PUT", "/settings", {"files.delete": False}, headers=home)
        for name in ("Doomed films", "Doomed shows"):
            call("DELETE", f"/libraries/{libs[name]['id']}", headers=home)

        print("TV shows the server comes upon (second server)")
        # Films in a folder with two shows among them, one in a season's folder and one lying loose; beside it a folder
        # of shows nobody told the server about, whose name is misspelt and says nothing; more films; and a NAS's bin.
        # This server has a library of shows already: what is found joins it, as more of its folders.
        upon = os.path.join(tmp, "upon")
        for rel in ["Films/Heat (1995)/Heat (1995).mkv", "Films/Alien (1979).mkv",
                    "Films/Lost/Season 01/Lost S01E01.mkv", "Films/Lost/Season 01/Lost S01E02.mkv",
                    "Films/The.Wire.S01E01.mkv", "Films/The.Wire.S01E02.mkv",
                    "TW Shows/Fargo/Fargo.S01E01.mkv", "TW Shows/Fargo/Fargo.S01E02.mkv",
                    "TW Shows/Old Show/01 - One.mkv", "TW Shows/Old Show/02 - Two.mkv", "TW Shows/Old Show/03 - Three.mkv",
                    "More Films/Up (2009)/Up (2009).mkv", "#recycle/Gone/Gone.S01E01.mkv", "#recycle/Gone/Gone.S01E02.mkv"]:
            os.makedirs(os.path.dirname(os.path.join(upon, rel)), exist_ok=True)
            shutil.copyfile(clip, os.path.join(upon, rel))
        before = scans_done()
        shows_lib, shows_before = before["Сериалы"]["id"], before["Сериалы"]["paths"]

        def upon_shows(want):
            """Which of these folders the library of shows has, once it has just `want` of them and every scan has ended."""
            for _ in range(300):
                libs = call("GET", "/libraries", headers=home)["libraries"]
                mine = [os.path.relpath(p, upon) for l in libs if l["id"] == shows_lib for p in l["paths"] if p.startswith(upon)]
                if sorted(mine) == sorted(want) and all(l["scanned_at"] and not (l["scan"] or {}).get("running") and not (l["scan"] or {}).get("queued") for l in libs):
                    break
                time.sleep(0.2)
            return sorted(mine), {l["id"]: l for l in libs}

        def titles_in(kind, lib):
            return sorted(i["title"] for i in call("GET", f"/items?kind={kind}&library={lib}&limit=200", headers=home)["items"])

        upon_films = call("POST", "/libraries", {"name": "Upon films", "kind": "movies", "paths": [os.path.join(upon, "Films")]}, headers=home)["id"]
        time.sleep(1)
        mine, libs = upon_shows([])
        check("switched off, nothing is added, and a show among the films is taken for films",
              mine == [] and len(libs) == len(before) + 1 and len(titles_in("movie", upon_films)) == 6, str(mine) + str(titles_in("movie", upon_films)))
        shows_then = titles_in("show", shows_lib)
        call("PUT", "/settings", {"libraries.find_shows": True}, headers=home)
        call("POST", f"/libraries/{upon_films}/scan", headers=home)
        mine, libs = upon_shows(["Films", "TW Shows"])
        time.sleep(1)
        mine, libs = upon_shows(["Films", "TW Shows"])
        joined = [p for p in libs[shows_lib]["paths"] if p not in shows_before]
        check("shows among the films, and a folder of shows beside a library, join the library of shows there is",
              mine == ["Films", "TW Shows"] and len(libs) == len(before) + 1 and libs[shows_lib]["name"] == "Сериалы"
              and libs[shows_lib]["paths"][:len(shows_before)] == shows_before, str(libs[shows_lib]["paths"]))
        check("…their shows are shows there, however they are numbered, and the films stay films",
              sorted(set(titles_in("show", shows_lib)) - set(shows_then)) == ["Breaking Bad", "Fargo", "Lost", "Old Show", "The Expanse", "The Wire"]
              and titles_in("movie", upon_films) == ["Alien", "Heat"], str(titles_in("show", shows_lib)) + str(titles_in("movie", upon_films)))
        check("more films and a bin are no shows; the shows beside the first films are found on the way",
              sorted(os.path.relpath(p, tmp) for p in joined) == sorted([os.path.join("media", "shows"), os.path.join("upon", "Films"), os.path.join("upon", "TW Shows")]),
              str(joined))
        # Taken out of the library again, a folder stays out: the next scan does not put it back.
        call("PUT", f"/libraries/{shows_lib}", {"paths": [p for p in libs[shows_lib]["paths"] if not p.endswith("TW Shows")]}, headers=home)
        call("POST", f"/libraries/{upon_films}/scan", headers=home)
        time.sleep(1.5)
        mine, libs = upon_shows(["Films"])
        check("a folder of shows someone takes out of the library is not added again", mine == ["Films"] and "Fargo" not in titles_in("show", shows_lib), str(mine))
        call("PUT", f"/libraries/{shows_lib}", {"paths": shows_before}, headers=home)
        time.sleep(1.5)
        mine, libs = upon_shows([])
        time.sleep(1)
        mine, libs = upon_shows([])
        check("…nor the one among the films: they have their folder to themselves again",
              mine == [] and libs[shows_lib]["paths"] == shows_before and len(titles_in("movie", upon_films)) == 6 and titles_in("show", shows_lib) == shows_then,
              str(libs[shows_lib]["paths"]) + str(titles_in("movie", upon_films)))
        call("PUT", "/settings", {"libraries.find_shows": False}, headers=home)
        call("DELETE", f"/libraries/{upon_films}", headers=home)
        scans_done()

        print("The frame that stands for a home video (second server)")
        # A video that opens on black, goes on in the dark, shows something for nine seconds and is a dim blur for the rest.
        dark = os.path.join(tmp, "dark")
        os.makedirs(dark)
        subprocess.run(ff + ["-f", "lavfi", "-i", "color=c=black:s=320x180:r=12:d=9", "-f", "lavfi", "-i", "color=c=0x1a1c1e:s=320x180:r=12:d=12",
                             "-f", "lavfi", "-i", "testsrc2=s=320x180:r=12:d=9", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=12:d=30", "-filter_complex",
                             "[1:v]noise=alls=6:allf=t[wall];[3:v]gblur=sigma=12,eq=brightness=-0.3[blur];[0:v][wall][2:v][blur]concat=n=4:v=1[v]",
                             "-map", "[v]", "-c:v", "libx264", "-preset", "ultrafast", "-g", "12", "-pix_fmt", "yuv420p",
                             os.path.join(dark, "Dark Start (2001).mkv")], check=True)
        call("POST", "/libraries", {"name": "Dark", "kind": "homevideos", "paths": [dark]}, headers=home)
        dark_lib = scans_done()["Dark"]["id"]
        film = call("GET", f"/items?kind=video&library={dark_lib}", headers=home)["items"][0]
        st, hd, body = call("GET", f"/items/{film['id']}/thumb?w=480", headers=home, raw=True)
        # What the frame shows: how bright it is, and how much its neighbouring pixels differ.
        grey = subprocess.run(ff + ["-f", "image2pipe", "-i", "-", "-vf", "scale=96:54:flags=area", "-pix_fmt", "gray", "-f", "rawvideo", "-"],
                              input=body if st == 200 else b"", capture_output=True).stdout
        bright = sum(grey) / max(len(grey), 1)
        detail = sum(abs(grey[y * 96 + x] - grey[y * 96 + x + 1]) for y in range(54) for x in range(95)) / (54 * 95) if len(grey) == 96 * 54 else 0
        check("the frame for a home video is the best-looking of several moments, not black, a wall or a blur",
              st == 200 and body[:2] == b"\xff\xd8" and bright > 80 and detail > 4, f"{st} brightness {bright:.1f} detail {detail:.2f}")
        again = call("GET", f"/items/{film['id']}/thumb?w=480", headers=home, raw=True)
        check("…and is made once", again[0] == 200 and again[2] == body)
        call("DELETE", f"/libraries/{dark_lib}", headers=home)
        off = call("GET", "/fetch")
        check("the automatic fetch is the owner's business", off.get("http_error") in (401, 403), str(off)[:120])
        off = call("GET", "/ops")
        check("what the server has been doing is the owner's business", off.get("http_error") in (401, 403), str(off)[:120])
        stand_in.shutdown()
        stand_in.server_close()
        r = call("GET", f"/items/{mid}/fetch/search", headers=home)
        check("a failed lookup never repeats the API key", r.get("http_error") == 503 and "sekret" not in r["body"] and "api_key" not in r["body"], str(r)[:300])

        print("Live television (second server, a stand-in provider)")
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            tv_port = sock.getsockname()[1]
        tv_key = "k3y-n0body-may-see"
        tv = f"http://127.0.0.1:{tv_port}"
        provider = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-tv-provider.py"), "--port", str(tv_port), "--key", tv_key,
                                     "--short", "8", "--flaky-after", "4"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            def tv_stats():
                with urllib.request.urlopen(tv + "/stats", timeout=10) as r:
                    return json.loads(r.read())

            def wait_for(what, seconds=20, every=0.25):
                """Asks until the answer is something, and gives it; None when that never came."""
                end = time.time() + seconds
                while time.time() < end:
                    try:
                        found = what()
                    except Exception:
                        found = None
                    if found:
                        return found
                    time.sleep(every)
                return None

            # Everything a client is told, to see at the end that the subscription's key is in none of it.
            told = []

            def live(method, path="", body=None, headers=home, raw=False):
                r = call(method, "/live" + path, body, headers=headers, raw=raw)
                told.append(r[2].decode(errors="replace") if raw and r[2][:1] in (b"{", b"#", b"[") else "" if raw else json.dumps(r, ensure_ascii=False))
                return r

            def streams_in(path):
                """What a file holds, a stream each: a transport stream lists its streams under its program too."""
                try:
                    return json.loads(ffprobe("-show_entries", "stream=codec_name,height", "-of", "json", path) or "{}").get("streams", [])
                except ValueError:
                    return []

            def piece_of(play, headers=home):
                """The newest piece of a viewer's stream: what its playlist says, and the codecs ffprobe finds in the piece."""
                st, _, listing = live("GET", f"/play/{play}/index.m3u8", headers=headers, raw=True)
                names = [l for l in listing.decode(errors="replace").splitlines() if l.startswith("seg-")] if st == 200 else []
                if not names:
                    return st, []
                st, hd, body = live("GET", f"/play/{play}/{names[-1]}", headers=headers, raw=True)
                with open(os.path.join(tmp, "live-piece.ts"), "wb") as f:
                    f.write(body)
                return st, [x.get("codec_name") for x in streams_in(os.path.join(tmp, "live-piece.ts"))]

            def tune(channel, **more):
                return live("POST", f"/channels/{channel}/play", {"caps": WEB, **more})

            def open_at(number):
                return tv_stats()["channels"].get(str(number), {}).get("open", 0)

            wait_for(tv_stats, 10)
            r = live("POST", "/sources", {"url": tv + "/page"})
            check("a link that answers with a web page is refused, and why is said", r.get("http_error") == 400 and "web page" in r.get("body", ""), str(r)[:200])
            r = live("POST", "/sources", {"url": f"{tv}/not-the-key/playlist.m3u8"})
            check("a link the provider refuses is said to be refused", r.get("http_error") == 503 and "403" in r.get("body", ""), str(r)[:200])
            added = live("POST", "/sources", {"url": f"{tv}/{tv_key}/playlist.m3u8"})
            check("a playlist link is added: its channels are counted, a film in it is left out",
                  (added.get("channels"), added.get("on_demand"), added.get("guide"), added.get("name")) == (8, 1, True, "127.0.0.1"), str(added)[:200])
            again = live("POST", "/sources", {"url": f"{tv}/{tv_key}/playlist.m3u8"})
            check("the same link is not added twice", again.get("http_error") == 400, str(again)[:160])
            src = wait_for(lambda: [x for x in live("GET", "/sources")["sources"] if x["guide_at"] and not x["reading"]], 20)
            src = src[0] if src else {}
            check("its guide is read by itself, from where the playlist says",
                  (src.get("with_guide"), src.get("guide_host"), src.get("host"), src.get("error"), src.get("guide_error")) == (5, "127.0.0.1", "127.0.0.1", None, None), str(src)[:300])
            summary = live("GET")
            check("everyone is told there is television, with its groups in the playlist's order",
                  summary.get("channels") == 8 and [(g["name"], g["count"]) for g in summary.get("groups", [])] == [("News", 2), ("Films", 4), ("Кино", 1), ("Radio", 1)]
                  and summary.get("watchable") is True and summary.get("can_manage") is True, str(summary)[:300])
            listed = live("GET", "/channels?limit=50")
            ch = {c["name"]: c for c in listed.get("channels", [])}
            at = listed.get("at", 0)
            check("channels come in the playlist's order",
                  list(ch) == ["First HD", "Far Away", "Old Films", "Short Films", "Flaky", "Gone Dark", "Кино ТВ", "Radio Wave"], str(list(ch)))
            first, far_away, old, short, flaky, gone, kino, radio = (ch[n]["id"] for n in ch) if len(ch) == 8 else [0] * 8
            now = ch.get("First HD", {}).get("now") or {}
            check("a channel the playlist only names finds its guide by that name, quality marks aside: what is on now, and next",
                  now.get("start", at + 1) <= at < now.get("stop", 0) and now.get("category") == "News" and (ch["First HD"].get("next") or {}).get("start") == now.get("stop"),
                  str(ch.get("First HD"))[:300])
            check("a channel is matched by its id where it has one, and a guide in Cyrillic is read",
                  (ch["Old Films"]["now"] or {}).get("category") == "Film" and (ch["Кино ТВ"]["now"] or {}).get("category") == "Кино"
                  and ch["Radio Wave"]["guide"] is False and ch["Radio Wave"]["radio"] is True and ch["Radio Wave"]["now"] is None, str(ch.get("Кино ТВ"))[:200])
            found = [c["name"] for c in live("GET", "/channels?q=" + urllib.parse.quote("кино"))["channels"]]
            films = [c["name"] for c in live("GET", "/channels?group=Films")["channels"]]
            check("channels are found by name and by group", found == ["Кино ТВ"] and films == ["Old Films", "Short Films", "Flaky", "Gone Dark"], str(found) + str(films))
            day = live("GET", f"/channels/{first}/guide?from={at - 3600}&to={at + 4 * 3600}")
            progs = day.get("programmes", [])
            check("a channel's guide for a stretch of time is in order and without gaps",
                  len(progs) >= 9 and all(a["stop"] == b["start"] for a, b in zip(progs, progs[1:])) and day.get("first", at) < at < day.get("last", 0), str(progs[:2])[:300])
            # The guide searched by what a programme is called, in any case; and every channel at another moment.
            sessions = live("GET", "/programmes?q=" + urllib.parse.quote("СЕАНС"))
            hits = sessions.get("programmes", [])
            check("the guide is searched by what a programme is called: from what is on now, soonest first, each with its channel",
                  len(hits) >= 3 and all("сеанс" in p["title"].lower() and p["channel"]["name"] == "Кино ТВ" for p in hits)
                  and all(a["start"] <= b["start"] for a, b in zip(hits, hits[1:])) and hits[0]["stop"] > at and "url" not in json.dumps(hits)
                  and live("GET", "/programmes?q=" + urllib.parse.quote("nothing like this")).get("programmes") == [], str(hits[:2])[:300])
            later = at + 26 * 3600
            sliced = {c["name"]: c for c in live("GET", f"/channels?at={later}").get("channels", [])}
            then = sliced.get("First HD", {}).get("now") or {}
            check("what every channel shows at another moment, a slice through their schedules",
                  then.get("start", later + 1) <= later < then.get("stop", 0) and sliced["Кино ТВ"]["now"]["start"] <= later
                  and sliced["Radio Wave"]["now"] is None and abs(live("GET", f"/channels?at={later}").get("now", 0) - at) < 120, str(then)[:200])
            st, hd, logo = live("GET", f"/channels/{old}/logo", raw=True)
            st2, _, logo2 = live("GET", f"/channels/{far_away}/logo", raw=True)
            live("GET", f"/channels/{old}/logo", raw=True)
            size = (int.from_bytes(logo[16:20], "big"), int.from_bytes(logo[20:24], "big")) if logo[:8] == b"\x89PNG\r\n\x1a\n" else None
            asked = tv_stats()["asked"]
            check("a logo is fetched once, made smaller and kept; one the guide has serves a channel whose playlist has none",
                  st == 200 and size == (320, 180) and hd.get("Content-Type") == "image/png" and st2 == 200 and logo2[:4] == b"\x89PNG"
                  and (asked.get("logo/102.png"), asked.get("logo/105.png")) == (1, 1) and live("GET", f"/channels/{first}/logo", raw=True)[0] == 404,
                  str([st, size, st2, asked]))

            # Who may do what: a visitor at home watches; the playlists and recording are the admin's.
            call("POST", "/users", {"name": "owner", "password": "television is watched here"}, headers=home)
            call("PUT", "/access", {"home": "watch", "outside": "signin"}, headers=home)
            token = call("POST", "/auth/login", {"name": "owner", "password": "television is watched here", "token": True}, headers=home).get("token", "")
            admin = {**home, "Authorization": "Bearer " + token}
            away = {"X-Forwarded-For": "203.0.113.9", "Authorization": "Bearer " + token}
            seen = live("GET")
            refused = [live(m, path, body).get("http_error") for m, path, body in (
                ("GET", "/sources", None), ("POST", "/sources", {"url": tv + "/x"}), ("DELETE", f"/sources/{added.get('id')}", None), ("GET", "/groups", None),
                ("POST", "/channels/hide", {"hidden": True, "channel": first}), ("POST", "/recordings", {"channel": first}))]
            fav = live("POST", f"/channels/{kino}/favorite")
            starred = [c["name"] for c in live("GET", "/channels?favorites=1")["channels"]]
            check("a visitor at home sees the channels and stars one, and changes nothing else",
                  seen.get("can_manage") is False and seen.get("watchable") is True and refused == [403] * 6 and fav.get("favorite") is True and starred == ["Кино ТВ"]
                  and "folder" not in live("GET", "/recordings"), str(refused) + str(fav) + str(starred))
            outside_view = live("GET", headers=away)
            outside_play = live("POST", f"/channels/{first}/play", {"caps": WEB}, headers=away)
            away_listing = wait_for(lambda: (lambda st: st if st == 200 else None)(
                live("GET", f"/play/{outside_play.get('play', 'x')}/index.m3u8", headers=away, raw=True)[0]), 20)
            live("DELETE", f"/play/{outside_play.get('play', 'x')}", headers=away)
            wait_for(lambda: open_at(101) == 0, 4)
            check("away from home the channels are listed and played too, fetched and relayed by the server",
                  outside_view.get("watchable") is True and outside_view.get("channels") == 8 and outside_play.get("method") == "hls"
                  and away_listing == 200, str(outside_view)[:160] + str(outside_play)[:160])

            # Watching, as a visitor at home.
            before = tv_stats()["channels"].get("101", {}).get("opened", 0)
            one = tune(first)
            st, codecs = piece_of(one.get("play", "x"))
            check("a channel is tuned in to: a live stream of this viewer's own, the picture as the channel sends it",
                  one.get("method") == "hls" and one.get("url", "").startswith("/api/v1/live/play/") and (one.get("transcode") or {}).get("copy") is True
                  and st == 200 and codecs[:2] == ["h264", "aac"] and (one.get("source") or {}).get("codec") == "h264"
                  and (one.get("channel") or {}).get("name") == "First HD", str(one)[:400] + str(codecs))
            two = tune(first)
            opened = tv_stats()["channels"].get("101", {})
            check("a second viewer joins the same fetch: the provider is connected to once",
                  two.get("play") not in (None, one.get("play")) and two.get("viewers") == 2 and (opened.get("opened", 0) - before, opened.get("open"), opened.get("most")) == (1, 1, 1),
                  str(two)[:200] + str(opened))
            going = wait_for(lambda: (lambda x: x if x.get("state") == "playing" and x.get("flow", {}).get("bytes") else None)(live("GET", f"/play/{one['play']}")), 10)
            check("the stream says how it is going, and what this viewer fetched of it", bool(going) and going["viewers"] == 2 and going["channel"]["now"] is not None, str(going)[:300])
            live("DELETE", f"/play/{one['play']}")
            time.sleep(1)
            check("one viewer leaving leaves the other watching",
                  open_at(101) == 1 and piece_of(two["play"])[0] == 200 and live("GET", f"/play/{one['play']}/index.m3u8", raw=True)[0] == 404, str(open_at(101)))
            live("DELETE", f"/play/{two['play']}")
            check("when the last viewer leaves, the channel stops being fetched at once",
                  bool(wait_for(lambda: open_at(101) == 0, 4)) and live("GET", "/sources", headers=admin).get("streams") == [], str(tv_stats()["channels"].get("101")))

            conv = tune(old)
            piece = wait_for(lambda: (lambda got: got if got[1] else None)(piece_of(conv.get("play", "x"))), 20)
            mpeg = tv_stats()["channels"].get("102", {})
            check("a channel no browser plays as it comes (MPEG-2) is converted, over one connection to the provider at a time",
                  (conv.get("transcode") or {}).get("copy") is False and bool(piece) and piece[1][:2] == ["h264", "aac"] and (conv.get("source") or {}).get("codec") == "mpeg2video"
                  and (mpeg.get("opened"), mpeg.get("most")) == (2, 1), str(conv)[:300] + str(piece) + str(mpeg))
            live("DELETE", f"/play/{conv.get('play')}")
            wait_for(lambda: open_at(102) == 0, 4)
            again = tune(old)
            wait_for(lambda: tv_stats()["channels"]["102"]["opened"] >= 3, 6)
            time.sleep(1)
            check("what a channel is made of is remembered: the next viewer waits for no trial",
                  (again.get("transcode") or {}).get("copy") is False and tv_stats()["channels"]["102"]["opened"] == 3, str(again)[:200] + str(tv_stats()["channels"].get("102")))
            live("DELETE", f"/play/{again.get('play')}")
            small = tune(first, quality="144")
            piece = wait_for(lambda: (lambda got: got if got[1] else None)(piece_of(small.get("play", "x"))), 20)
            height = [x.get("height") for x in streams_in(os.path.join(tmp, "live-piece.ts")) if x.get("height")] if piece else []
            check("a smaller picture can be asked for", (small.get("transcode") or {}).get("height") == 144 and height == [144], str(small.get("transcode")) + str(height))
            live("DELETE", f"/play/{small.get('play')}")

            hls = tune(far_away)
            st, codecs = piece_of(hls.get("play", "x"))
            check("a channel the provider sends as HLS itself plays the same way", st == 200 and codecs[:2] == ["h264", "aac"] and (hls.get("transcode") or {}).get("copy") is True, str(hls)[:300])
            live("DELETE", f"/play/{hls.get('play')}")
            time.sleep(3)
            asked_then = tv_stats()["asked"].get("iptv/105/index.m3u8", 0)
            time.sleep(3)
            check("…and is left alone once nobody watches it", tv_stats()["asked"].get("iptv/105/index.m3u8", 0) == asked_then, str(asked_then))
            sound = tune(radio)
            st, codecs = piece_of(sound.get("play", "x"))
            check("a radio channel plays as sound alone", st == 200 and codecs == ["aac"] and sound.get("source") is None, str(sound.get("source")) + str(codecs))
            live("DELETE", f"/play/{sound.get('play')}")
            dark = tune(gone)
            check("a channel the provider no longer has is said to be gone, at once", dark.get("http_error") == 503 and "no such channel" in dark.get("body", ""), str(dark)[:240])
            shaky = tune(flaky)
            time.sleep(11)
            st, codecs = piece_of(shaky.get("play", "x"))
            state = live("GET", f"/play/{shaky.get('play')}")
            check("a channel the provider keeps hanging up on is fetched again and plays on",
                  st == 200 and codecs[:1] == ["h264"] and state.get("state") == "playing" and tv_stats()["channels"]["106"]["opened"] >= 2, str(state)[:200] + str(tv_stats()["channels"].get("106")))
            live("DELETE", f"/play/{shaky.get('play')}")

            # On a television: the server tunes in for it, and the television asks for the stream by its own key.
            # (Whoever watches plays on them; adding one is the admin's.)
            den_tv, room_tv = StandInTv("Den TV", home, "192.168.50.80", admin), StandInTv("Room TV", home, "192.168.50.81", admin, at="127.0.0.2")
            try:
                open_before = tv_stats()["channels"]["101"]["opened"]
                on_first = ((live("GET", f"/channels?ids={first}").get("channels") or [{}])[0].get("now") or {}).get("title")
                answer, now, got = den_tv.play({"channel": first})
                told.extend([json.dumps(answer, ensure_ascii=False), json.dumps(now, ensure_ascii=False)])
                loaded = [e["message"] for e in den_tv.heard("heard") if e.get("type") == "LOAD"]
                den_at = time.time()
                check("a channel plays on a television: its stream under the television's own key, joined where it is now",
                      answer.get("tv") == den_tv.id and now.get("channel") == first and now.get("live") is True and now.get("title") == "First HD"
                      and now.get("item") == 0 and now.get("file") == 0 and now.get("state") == "playing" and (now.get("transcode") or {}).get("copy") is True
                      and got.get("index", {}).get("status") == 200 and got["index"].get("type") == "application/vnd.apple.mpegurl" and got["index"].get("cors") == "*"
                      and got["index"]["url"].endswith("/index.m3u8") and "/api/v1/cast/media/" in got["index"]["url"]
                      and got.get("segment", {}).get("status") == 200 and got["segment"].get("type") == "video/mp2t" and got["segment"].get("cors") == "*"
                      and loaded and loaded[-1]["media"].get("streamType") == "LIVE" and "currentTime" not in loaded[-1]
                      and loaded[-1]["media"]["metadata"].get("title") == "First HD" and on_first and loaded[-1]["media"]["metadata"].get("subtitle") == on_first,
                      f"{answer} {now} {got} {loaded[-1:]}"[:800])
                streams = {x["name"]: x for x in live("GET", "/sources", headers=admin).get("streams", [])}
                check("the television is one more viewer of the channel, which is fetched once",
                      streams.get("First HD", {}).get("viewers") == 1 and tv_stats()["channels"]["101"]["open"] == 1
                      and tv_stats()["channels"]["101"]["opened"] == open_before + 1, str(streams)[:200] + str(tv_stats()["channels"].get("101")))
                seek = den_tv.control("seek", position=30)
                den_tv.control("pause")
                check("a channel has no place to go to; it can be paused", seek.get("http_error") == 400 and tv_until(home, "paused", 10, "Den TV").get("state") == "paused", str(seek)[:200])
                # The other television meanwhile: what a television does not play is converted for it, sound alone
                # goes as sound, and a channel that is gone is said to be gone.
                answer, now, got = room_tv.play({"channel": old})
                told.extend([json.dumps(answer, ensure_ascii=False), json.dumps(now, ensure_ascii=False)])
                check("a channel whose picture no television plays is converted for it",
                      now.get("channel") == old and now.get("state") == "playing" and (now.get("transcode") or {}).get("copy") is False
                      and (now.get("transcode") or {}).get("height") and got.get("segment", {}).get("status") == 200
                      and got.get("poster", {}).get("type") in ("image/png", None), f"{answer} {now} {got}"[:500])
                answer, now, got = room_tv.play({"channel": radio})
                check("a radio station plays on a television as sound",
                      now.get("channel") == radio and now.get("state") == "playing" and now.get("source") is None and got.get("segment", {}).get("status") == 200, f"{answer} {now}"[:300])
                dark, _, _ = room_tv.play({"channel": gone}, want="never", seconds=0)
                nothing, _, _ = room_tv.play({"channel": 987654321}, want="never", seconds=0)
                check("a channel that is gone, or that there never was, is refused in words, and what played plays on",
                      dark.get("http_error") == 503 and "no such channel" in dark.get("body", "") and nothing.get("http_error") == 404
                      and room_tv.now().get("channel") == radio, f"{dark} {nothing}"[:300])
                room_tv.control("stop")
                # The paused television has asked for nothing for longer than a silent viewer is kept: it is watching still.
                time.sleep(max(0, 23 - (time.time() - den_at)))
                den_index = urllib.parse.urlparse((den_tv.heard() or [{"url": "/api/v1/x"}])[0]["url"]).path[len("/api/v1"):]
                still = call("GET", den_index, headers=home, raw=True)
                streams = {x["name"]: x for x in live("GET", "/sources", headers=admin).get("streams", [])}
                den_tv.control("play")
                check("a television that is paused, and asks for nothing, is still watching: its channel goes on being fetched",
                      still[0] == 200 and b"seg-" in still[2] and streams.get("First HD", {}).get("viewers") == 1 and streams["First HD"].get("state") == "playing"
                      and tv_until(home, "playing", 10, "Den TV").get("state") == "playing", str(still[0]) + str(streams)[:200])
                den_tv.control("stop")
                wait_for(lambda: open_at(101) == 0, 10)
                after = call("GET", den_index, headers=home, raw=True)
                check("stopped, the television leaves the channel: it is fetched no more, and its address opens nothing",
                      open_at(101) == 0 and after[0] == 404 and not live("GET", "/sources", headers=admin).get("streams"), str(after[0]) + str(tv_stats()["channels"].get("101")))
                told.extend([den_tv.said(), room_tv.said()])
            finally:
                den_tv.close()
                room_tv.close()

            # Recording, which is the admin's.
            bad = call("PUT", "/settings", {"live.record_late_seconds": 99999}, headers=admin)
            call("PUT", "/settings", {"live.record_early_seconds": 0, "live.record_late_seconds": 0}, headers=admin)
            padding = call("GET", "/settings", headers=admin)
            kept_in = os.path.realpath(os.path.join(data2, "recordings"))
            check("how early a recording starts and how late it ends can be set, within reason",
                  bad.get("http_error") == 400 and (padding.get("live.record_early_seconds"), padding.get("live.record_late_seconds")) == (0, 0)
                  and os.path.realpath(padding.get("live.recordings_dir", "")) == kept_in, str(bad)[:120] + str(padding.get("live.recordings_dir")))
            recordings = lambda: {x["id"]: x for x in live("GET", "/recordings", headers=admin)["recordings"]}

            def on_air(channel):
                """What a channel shows now; when that is about to end, what follows it, once it has begun."""
                for _ in range(40):
                    got = live("GET", f"/channels?ids={channel}")
                    on = got["channels"][0]["now"]
                    if on and on["stop"] - got["at"] > 25:
                        return on
                    time.sleep(1)
                return {}

            # A programme of the channel whose programmes last eight seconds: one that starts in a few seconds.
            soon = live("GET", f"/channels/{short}/guide?from={int(time.time())}&to={int(time.time()) + 40}")
            coming = [p for p in soon["programmes"] if p["start"] >= soon["at"] + 4][0]
            asked = live("POST", "/recordings", {"channel": short, "start": coming["start"]}, headers=admin)
            twice = live("POST", "/recordings", {"channel": short, "start": coming["start"]}, headers=admin)
            marked = [p["recording"] for p in live("GET", f"/channels/{short}/guide?from={coming['start']}&to={coming['stop']}")["programmes"] if p["start"] == coming["start"]]
            library = {l["id"]: l for l in call("GET", "/libraries", headers=admin)["libraries"]}.get(live("GET").get("recordings_library"), {})
            check("one press records a programme that is still to come: it waits, named and timed, in a library made for recordings",
                  asked.get("state") == "scheduled" and (asked.get("title"), asked.get("start"), asked.get("stop")) == (coming["title"], coming["start"], coming["stop"])
                  and twice.get("id") == asked.get("id") and marked == [{"id": asked.get("id"), "state": "scheduled"}]
                  and (library.get("name"), library.get("kind"), [os.path.realpath(p) for p in library.get("paths", [])]) == ("Recorded", "homevideos", [kept_in]),
                  str(asked)[:300] + str(marked) + str(library)[:200])
            states = [asked.get("state")]

            def follow(ident, until, seconds):
                """Watches a recording until it reaches a state (and, once recorded, is in the library), noting the states it passes."""
                def look():
                    rec = recordings().get(ident)
                    if rec is None:
                        return {"state": "gone"}
                    if rec["state"] not in states:
                        states.append(rec["state"])
                    return rec if rec["state"] in until and (rec["state"] != "recorded" or rec["item"]) else None
                return wait_for(look, seconds, 0.3) or {}

            done = follow(asked.get("id"), ("recorded", "failed"), 60)
            path = os.path.join(data2, "recordings", "Short Films")
            files = os.listdir(path) if os.path.isdir(path) else []
            made = os.path.join(path, files[0]) if files else ""
            inside = [x.get("codec_name") for x in streams_in(made)] if made else []
            named = ffprobe("-show_entries", "format_tags=title", "-of", "csv=p=0", made).strip() if made else ""
            check("…and is recorded when it comes on: as the channel sent it, in one file named after it",
                  states[:2] == ["scheduled", "recording"] and done.get("state") == "recorded" and 5 <= (done.get("duration") or 0) <= 14 and done.get("note") is None
                  and len(files) == 1 and files[0].startswith("Short film ") and files[0].endswith(".mkv") and inside == ["h264", "aac"] and named == coming["title"],
                  str(states) + str(done)[:300] + str(files) + str(inside) + named)
            item = call("GET", f"/items/{done.get('item')}", headers=home) if done.get("item") else {}
            plays = call("POST", f"/files/{item['files'][0]['id']}/playback", {"caps": WEB}, headers=home) if item.get("files") else {}
            check("the recording is a title of its library, named as the programme was, and plays like any other",
                  (item.get("title"), item.get("studio"), item.get("overview"), item.get("kind")) == (coming["title"], "Short Films", "8 seconds, and over.", "video")
                  and plays.get("method") in ("direct", "hls"), str({k: item.get(k) for k in ("title", "studio", "overview", "kind")}) + str(plays)[:120])
            showing = on_air(first)
            on_now = live("POST", "/recordings", {"channel": first}, headers=admin)
            follow(on_now.get("id"), ("recording",), 10)
            time.sleep(5)
            live("POST", f"/recordings/{on_now.get('id')}/stop", headers=admin)
            cut = follow(on_now.get("id"), ("recorded", "failed"), 30)
            check("what is on now is recorded from this moment, and stopping it keeps what there is",
                  on_now.get("title") == showing.get("title") and cut.get("state") == "recorded" and (cut.get("duration") or 0) >= 2
                  and "stopped before" in (cut.get("note") or ""), str(on_now)[:200] + str(cut)[:300])
            on_air(far_away)
            later = live("GET", f"/channels?ids={far_away}")["channels"][0]["next"]
            waiting = live("POST", "/recordings", {"channel": far_away, "start": later["start"]}, headers=admin)
            taken_back = live("DELETE", f"/recordings/{waiting.get('id')}", headers=admin)
            past = live("POST", "/recordings", {"channel": first, "start": progs[0]["start"] if progs else 0}, headers=admin)
            unsaid = live("POST", "/recordings", {"channel": flaky}, headers=admin)
            check("a recording that waits can be taken back; what is over cannot be recorded, nor a channel without a guide unless for so many minutes",
                  waiting.get("state") == "scheduled" and taken_back.get("ok") is True and waiting.get("id") not in recordings()
                  and past.get("http_error") == 400 and unsaid.get("http_error") == 400, str([waiting.get("state"), taken_back, past, unsaid])[:400])
            # A series: one press on a programme records it every week, wherever the guide has it around that day and time.
            on_air(far_away)
            upcoming_far = live("GET", f"/channels?ids={far_away}")["channels"][0]["next"]
            rule = live("POST", "/series", {"channel": far_away, "start": upcoming_far["start"]}, headers=admin)
            same_rule = live("POST", "/series", {"channel": far_away, "start": upcoming_far["start"]}, headers=admin)
            by_viewer_rule = live("POST", "/series", {"channel": far_away, "start": upcoming_far["start"]})
            seen_rules = live("GET", "/series")["series"]
            its_rec = [r for r in recordings().values() if r.get("series") == rule.get("id")]
            check("a programme can be recorded every week: the rule keeps its channel, name, day and time, and writes its next airing down at once",
                  rule.get("title") == upcoming_far["title"] and same_rule.get("id") == rule.get("id") and by_viewer_rule.get("http_error") == 403
                  and len(rule.get("weekdays") or []) == 1 and isinstance(rule.get("minute"), int) and rule.get("slack") == 180
                  and [a["start"] for a in rule.get("upcoming", [])][:1] == [upcoming_far["start"]]
                  and (rule.get("upcoming") or [{}])[0].get("recording", {}).get("state") == "scheduled"
                  and [r["start"] for r in its_rec] == [upcoming_far["start"]] and [x["id"] for x in seen_rules] == [rule.get("id")],
                  str([rule, its_rec])[:500])
            marked = live("GET", f"/channels/{far_away}/guide?from={upcoming_far['start'] - 60}&to={upcoming_far['start'] + 86400}")["programmes"]
            check("the channel's schedule marks the airings the rule records",
                  [p.get("series") for p in marked if p["start"] == upcoming_far["start"]] == [rule.get("id")]
                  and all("series" in p for p in marked), str([(p["start"], p.get("series")) for p in marked])[:300])
            daily = live("PUT", f"/series/{rule.get('id')}", {"weekdays": [0, 1, 2, 3, 4, 5, 6], "slack": 0}, headers=admin)
            daily_recs = sorted(r["start"] for r in recordings().values() if r.get("series") == rule.get("id"))
            check("…on any day chosen: every airing the guide has at that time is written down, each once",
                  len(daily.get("upcoming", [])) >= 2 and all((a["start"] - upcoming_far["start"]) % 86400 == 0 for a in daily["upcoming"])
                  and daily_recs == sorted(set(daily_recs)) and len(daily_recs) >= 2 and daily.get("missing") is None,
                  str([daily.get("upcoming"), daily_recs])[:500])
            moved_time = live("PUT", f"/series/{rule.get('id')}", {"minute": (rule.get("minute", 0) + 30) % 1440}, headers=admin)
            summary_missing = live("GET").get("series_missing")
            check("…and when the guide reaches the day it is usually on and has nothing there, it says so ahead of time",
                  moved_time.get("upcoming") == [] and isinstance(moved_time.get("missing"), int) and moved_time["missing"] > int(time.time()) - 3600
                  and summary_missing == 1 and live("GET").get("series") == 1, str([moved_time, summary_missing])[:400])
            gone_rule = live("DELETE", f"/series/{rule.get('id')}", headers=admin)
            check("a series no longer recorded takes what it wrote down with it",
                  gone_rule.get("ok") is True and live("GET", "/series")["series"] == []
                  and not [r for r in recordings().values() if r.get("series") == rule.get("id") and r["state"] == "scheduled"],
                  str(gone_rule))
            fetched = tv_stats()["channels"].get("106", {}).get("opened", 0)
            minute = live("POST", "/recordings", {"channel": flaky, "minutes": 1}, headers=admin)
            follow(minute.get("id"), ("recording",), 10)
            # The provider hangs up after four seconds; the recorder comes back for more.
            twice = wait_for(lambda: tv_stats()["channels"]["106"]["opened"] - fetched >= 2, 20)
            time.sleep(3)
            live("POST", f"/recordings/{minute.get('id')}/stop", headers=admin)
            patched = follow(minute.get("id"), ("recorded", "failed"), 30)
            check("a channel that hangs up while it is recorded is fetched again, and the recording goes on past it",
                  minute.get("title") == "Flaky" and bool(twice) and patched.get("state") == "recorded" and (patched.get("duration") or 0) >= 5,
                  str(patched)[:300])

            # The server stopped in the middle of a recording: the channel is let go with it, and taken up again when it
            # is back, in a piece of its own; the pieces make one file.
            longer = live("POST", "/recordings", {"channel": first, "minutes": 3}, headers=admin)
            follow(longer.get("id"), ("recording",), 10)
            work = os.path.join(data2, "recordings", ".recording", str(longer.get("id")))
            time.sleep(4)
            server.terminate()
            server.wait(timeout=20)
            left = subprocess.run(["pgrep", "-f", work], capture_output=True, text=True).stdout.split()
            server = subprocess.Popen([binary, "--data", data2, "--bind", f"0.0.0.0:{port}", "--yt-dlp", fake, "--trusted-proxies", "127.0.0.1"],
                                      stdout=log, stderr=subprocess.STDOUT, env=env2)
            wait_for(lambda: call("GET", "/ping", headers=home).get("product") == "kinoteka", 15, 0.1)
            resumed = wait_for(lambda: len([f for f in os.listdir(work) if f.startswith("part-")]) >= 2, 15)
            time.sleep(4)
            live("POST", f"/recordings/{longer.get('id')}/stop", headers=admin)
            whole = follow(longer.get("id"), ("recorded", "failed"), 30)
            check("a recording outlasts the server stopping: its channel goes with the server, is taken up again when it is back, and the two pieces are one file",
                  left == [] and bool(resumed) and whole.get("state") == "recorded" and (whole.get("duration") or 0) >= 6
                  and "a gap" in (whole.get("note") or "") and not os.path.exists(work), str(left) + str(whole)[:300])
            # A finished recording moved into a library of films, another into a library of shows: named as the
            # libraries' scans read them, and titles of those libraries once scanned.
            moved = os.path.join(tmp, "moved")
            os.makedirs(os.path.join(moved, "films"), exist_ok=True)
            os.makedirs(os.path.join(moved, "shows"), exist_ok=True)
            films_lib = call("POST", "/libraries", {"name": "Moved films", "kind": "movies", "paths": [os.path.join(moved, "films")]}, headers=admin).get("id")
            shows_lib = call("POST", "/libraries", {"name": "Moved shows", "kind": "shows", "paths": [os.path.join(moved, "shows")]}, headers=admin).get("id")
            places = live("GET", "/recordings", headers=admin).get("move_to") or {}
            by_viewer = live("POST", f"/recordings/{whole.get('id')}/move", {"to": "movies"})
            nowhere = live("POST", f"/recordings/{whole.get('id')}/move", {"to": "music"}, headers=admin)
            to_films = live("POST", f"/recordings/{whole.get('id')}/move", {"to": "movies", "library": films_lib}, headers=admin)
            to_shows = live("POST", f"/recordings/{patched.get('id')}/move", {"to": "shows", "library": shows_lib}, headers=admin)
            check("a finished recording can be moved, by the admin, into a library of films or of shows: it is being moved at once",
                  films_lib in [l["id"] for l in places.get("movies", [])] and shows_lib in [l["id"] for l in places.get("shows", [])]
                  and "move_to" not in live("GET", "/recordings") and by_viewer.get("http_error") == 403 and nowhere.get("http_error") == 400
                  and (to_films.get("state"), to_films.get("note"), to_shows.get("state"), to_shows.get("note")) == ("moving", "Moved films", "moving", "Moved shows"),
                  str([places, by_viewer.get("http_error"), nowhere.get("http_error"), to_films, to_shows])[:600])
            gone_both = wait_for(lambda: whole.get("id") not in recordings() and patched.get("id") not in recordings(), 20)
            film_files = [f for f in os.listdir(os.path.join(moved, "films")) if not f.startswith(".")]
            show_files = sorted(os.path.relpath(os.path.join(d, f), os.path.join(moved, "shows")) for d, _, fs in os.walk(os.path.join(moved, "shows")) for f in fs)
            episode = [f for f in show_files if f.endswith(".mkv")]
            nfo = open(os.path.join(moved, "shows", episode[0][:-4] + ".nfo")).read() if episode else ""
            year = time.strftime("%Y")
            check("…and is moved: a film by its name, an episode with no numbers under its show, the year it was on as its season, with what the guide said beside it",
                  bool(gone_both) and len(film_files) == 1 and film_files[0].endswith(".mkv") and film_files[0][:-4] == whole.get("title")
                  and len(episode) == 1 and episode[0].startswith(os.path.join("Flaky", f"Season {year}", f"Flaky - S{year}E01 - "))
                  and f"<season>{year}</season>" in nfo and "<episode>1</episode>" in nfo,
                  str([gone_both, whole.get("title"), film_files, show_files, nfo[:300]]))
            again = live("POST", f"/recordings/{whole.get('id')}/move", {"to": "shows"}, headers=admin)
            film_titles = wait_for(lambda: call("GET", f"/items?library={films_lib}&kind=movie", headers=admin).get("items"), 20) or []
            show_titles = wait_for(lambda: call("GET", f"/items?library={shows_lib}&kind=show", headers=admin).get("items"), 20) or []
            check("…where the scan makes them titles of those libraries, and they are moved once",
                  len(film_titles) == 1 and [t.get("title") for t in show_titles] == ["Flaky"] and again.get("http_error") == 400 and "moved already" in again.get("body", ""),
                  str([[t.get("title") for t in film_titles], [t.get("title") for t in show_titles], again])[:300])
            lost = live("POST", "/recordings", {"channel": gone, "minutes": 1}, headers=admin)
            why = wait_for(lambda: (recordings().get(lost.get("id")) or {}).get("note"), 15)
            live("DELETE", f"/recordings/{lost.get('id')}", headers=admin)
            check("a recording of a channel that is not there says so while it keeps trying, and can be thrown away",
                  "no such channel" in (why or "") and bool(wait_for(lambda: lost.get("id") not in recordings(), 10)), str(why))
            live("DELETE", f"/recordings/{done.get('id')}", headers=admin)
            check("deleting a recording deletes its file", not os.path.exists(made) and done.get("id") not in recordings(), made)

            # The playlist moves on: read again, a channel it no longer has goes, and the rest keep what they had.
            call("PUT", "/access", {"home": "open", "outside": "off"}, headers=admin)
            live("PUT", f"/sources/{added.get('id')}", {"url": f"{tv}/{tv_key}/playlist.m3u8?without=108"})
            fewer = wait_for(lambda: (lambda x: x if x["channels"] == 7 and not x["reading"] else None)(live("GET", "/sources")["sources"][0]), 15) or {}
            kept = {c["name"]: c["id"] for c in live("GET", "/channels?limit=50")["channels"]}
            check("a playlist read again loses the channel it no longer has, and the others stay the channels they were",
                  fewer.get("channels") == 7 and "Кино ТВ" not in kept and kept.get("First HD") == first and kept.get("Radio Wave") == radio, str(fewer)[:200] + str(kept))
            hidden = live("POST", "/channels/hide", {"hidden": True, "group": "Radio"})
            only = [c["name"] for c in live("GET", "/channels?hidden=only")["channels"]]
            check("a group that is switched off leaves the lists, and is listed among what is hidden",
                  hidden.get("channels") == 1 and live("GET").get("channels") == 6 and only == ["Radio Wave"], str(hidden) + str(only))
            file_given = live("POST", "/sources", {"name": "From a file", "text": f"#EXTM3U\n#EXTINF:-1,Inside\n{tv}/iptv/{tv_key}/101/mpegts\n#EXTINF:-1,Not a link\nrtp://239.0.0.1:1234\n"})
            inside = [c for c in live("GET", "/channels?limit=50")["channels"] if c["name"] == "Inside"]
            sent_in = tune(inside[0]["id"]) if inside else {}
            check("a playlist given as a file is taken too; not having been read from the home network, it may not send the server to addresses inside it",
                  (file_given.get("channels"), file_given.get("refused"), file_given.get("name")) == (1, 1, "From a file") and sent_in.get("http_error") == 403
                  and "home network" in sent_in.get("body", ""), str(file_given)[:200] + str(sent_in)[:200])
            live("DELETE", f"/sources/{file_given.get('id')}")
            heard = set(open(tv_events).read().split()) if os.path.exists(tv_events) else set()
            check("plugins hear of what television does",
                  {"live.source_added", "live.started", "live.stopped", "recording.scheduled", "recording.started", "recording.finished"} <= heard, str(sorted(heard)))
            log.flush()
            written = open(log.name, errors="replace").read()
            check("the subscription's key is in nothing a client was told, and in nothing the server logged",
                  len(told) > 60 and not any(tv_key in text for text in told) and tv_key not in written and tv_port and f":{tv_port}/iptv" not in written,
                  str([text[:200] for text in told if tv_key in text][:2]))
            live("DELETE", f"/sources/{added.get('id')}")
            gone_now = live("GET")
            check("removing the playlist removes its channels; what was recorded stays",
                  gone_now.get("channels") == 0 and gone_now.get("sources") == 0 and cut.get("id") in recordings() and tv_stats()["channels"]["101"]["open"] == 0, str(gone_now)[:200])
        finally:
            provider.terminate()

        print("The provider's library of films (second server, a stand-in portal)")
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            vp_port = sock.getsockname()[1]
        vp_key = "p0rtal-key-n0body-sees"
        vp = f"http://127.0.0.1:{vp_port}"
        vp_media = os.path.join(tmp, "portal-media")
        portal_stand_in = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-portal.py"), "--port", str(vp_port), "--key", vp_key,
                                            "--media", vp_media], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        fussy = None
        try:
            vp_line = portal_stand_in.stdout.readline().strip()

            def vp_stats():
                with urllib.request.urlopen(vp + "/stats", timeout=10) as r:
                    return json.loads(r.read())

            # Everything a client is told, to see at the end that neither the key nor a film's address is in any of it.
            heard_by_clients = []

            def portal(method, path="", body=None, headers=home, raw=False):
                r = call(method, "/portal" + path, body, headers=headers, raw=raw)
                heard_by_clients.append(r[2].decode(errors="replace") if raw and r[2][:1] in (b"{", b"#", b"[") else "" if raw else json.dumps(r, ensure_ascii=False))
                return r

            def fetch(url, headers=home):
                st, hd, body = call("GET", url.replace("/api/v1", "", 1), headers=headers, raw=True)
                heard_by_clients.append(body.decode(errors="replace") if body[:1] in (b"{", b"#") else "")
                return st, hd, body

            def uris(text):
                return [l for l in text.decode(errors="replace").splitlines() if l and not l.startswith("#")]

            check("the stand-in portal is up", vp_line.startswith("portal::[key:") and vp_stats()["posts"] == 0, vp_line)
            r = portal("PUT", "/source", {"line": vp + "/api/v1/"})
            check("a line that is not a portal's is refused, and what one looks like is said", r.get("http_error") == 400 and "portal::[key:" in r.get("body", ""), str(r)[:200])
            none_yet = portal("GET")
            set_ = portal("PUT", "/source", {"line": vp_line.replace("[", "%5B").replace("]", "%5d")})
            told = portal("GET")
            check("the portal's line is taken however it was pasted, and the server says only where the library is",
                  none_yet.get("set") is False and set_.get("host") == "127.0.0.1" and told.get("set") is True and told.get("watchable") is True
                  and told.get("host") == "127.0.0.1" and vp_key not in json.dumps(told), str(none_yet) + str(told))
            root = portal("GET", "/root")
            sections = {s["title"]: s for s in root.get("sections", [])}
            check("the library's first page is its sections, its filters with their choices, and whether it searches",
                  list(sections) == ["Фильмы", "Сериалы", "Мультфильмы", "Для взрослых"]
                  and [(f["title"], f["by"], len(f["choices"])) for f in root.get("filters", [])] == [("Жанры", "genre", 2), ("Годы", "years", 2)]
                  and root.get("search") is True and vp_stats()["ways"] == {"json": 1}, str(root)[:400])
            films = portal("GET", f"/list?id={sections['Фильмы']['id']}")
            more = portal("GET", f"/list?id={films.get('next')}") if films.get("next") else {}
            check("a section is listed a page at a time, by the numbers the server gives",
                  len(films.get("items", [])) == 100 and films.get("count") == 130 and len(more.get("items", [])) == 30 and more.get("next") is None
                  and [i["title"] for i in films["items"][:3]] == ["Брат", "Москва слезам не верит", "Ирония судьбы"]
                  and films["items"][0]["year"] == 2024 and films["items"][0]["duration"] == 96 and films["items"][0]["age"] == 6
                  and films["items"][0]["description"] == "Фильм номер 1.\nСнят для проверки." and films["items"][1]["picture"] is None,
                  str(films)[:300] + str(more)[:200])
            cartoons = portal("GET", f"/list?id={sections['Мультфильмы']['id']}")
            later = portal("GET", f"/list?id={cartoons.get('next')}") if cartoons.get("next") else {}
            folder = portal("GET", f"/list?id={cartoons['items'][0]['id']}") if cartoons.get("items") else {}
            check("a page that only says there is more is followed by the next one; a folder lists what it holds",
                  [i["kind"] for i in cartoons.get("items", [])] == ["folder", "film", "film", "film", "film"] and len(later.get("items", [])) == 3
                  and later.get("next") is None and [i["title"] for i in folder.get("items", [])] == ["Фильм 20", "Фильм 21"], str(cartoons)[:200] + str(later)[:200])
            by = {i["title"]: i for i in films.get("items", [])}
            st, hd, poster = fetch(by["Брат"]["picture"])
            pictures_then = vp_stats()["pictures"]
            st2, _, again = fetch(by["Брат"]["picture"])
            check("a picture comes from the server, made anew as a JPEG and kept",
                  st == 200 and hd.get("Content-Type") == "image/jpeg" and poster[:2] == b"\xff\xd8" and st2 == 200 and again == poster
                  and vp_stats()["pictures"] == pictures_then and fetch(by["Фильм 11"]["picture"])[0] == 404, str([st, hd.get("Content-Type"), st2]))
            card = portal("GET", f"/item/{by['Брат']['id']}")
            check("a film's page says the versions it comes in", card.get("kind") == "film" and card.get("versions") == ["HD", "SD"] and card.get("playable") is True, str(card)[:300])
            WEB_CAPS = {"caps": WEB}

            # A file the browser plays as it is, behind a redirect: relayed, ranges and all.
            plain = portal("POST", "/play", {"id": by["Ирония судьбы"]["id"], **WEB_CAPS})
            st, hd, piece = fetch(plain.get("url", "/api/v1/portal/none"), headers={**home, "Range": "bytes=100-1099"})
            with open(os.path.join(vp_media, "film.mp4"), "rb") as f:
                f.seek(100)
                same = f.read(1000)
            check("a film the browser plays as it is comes through the server as it is, with the range asked for, redirects and all",
                  plain.get("method") == "direct" and plain.get("how") == "relay-file" and plain.get("url", "").startswith("/api/v1/portal/relay/")
                  and st == 206 and piece == same and hd.get("Content-Range") == f"bytes 100-1099/{os.path.getsize(os.path.join(vp_media, 'film.mp4'))}"
                  and plain.get("duration", 0) > 39, str(plain)[:300] + str([st, hd.get("Content-Range")]))
            flow = call("GET", f"/plays/{plain.get('play')}", headers=home)
            check("…and what went out of it is counted", flow.get("flow", {}).get("bytes", 0) >= 1000, str(flow)[:200])
            portal("DELETE", f"/relay/{plain.get('relay')}")
            check("a film closed is no longer relayed", fetch(plain.get("url", "/api/v1/portal/none"))[0] == 404)

            # The provider's own HLS, relayed: its playlists rewritten, its pieces passed on.
            relayed = portal("POST", "/play", {"id": by["Джентльмены удачи"]["id"], **WEB_CAPS})
            base_ = relayed.get("url", "/x/0").rsplit("/", 1)[0]
            st, _, master = fetch(relayed.get("url", "/api/v1/portal/none"))
            variants = uris(master)
            st2, _, listing = fetch(f"{base_}/{variants[-1]}") if variants else (0, {}, b"")
            pieces = uris(listing)
            st3, hd3, first_piece = fetch(f"{base_}/{pieces[0]}") if pieces else (0, {}, b"")
            check("the provider's HLS is relayed: its playlists name only the server's own addresses, its pieces come as they are",
                  relayed.get("method") == "hls" and relayed.get("transcode", {}).get("relayed") is True and relayed.get("source", {}).get("height") == 360
                  and st == 200 and variants == ["1", "2"] and b"http" not in master and st2 == 200 and len(pieces) == 10 and all(p.isdigit() for p in pieces)
                  and st3 == 200 and first_piece[:1] == b"G" and hd3.get("Content-Type") == "video/mp2t", str(relayed)[:300] + str(master[:200]))
            portal("DELETE", f"/relay/{relayed.get('relay')}")

            # What the browser cannot play is converted, by ffmpeg reading the film from its address.
            def first_converted(info):
                url = info.get("url", "")
                if not url.endswith("master.m3u8"):
                    return 0, b""
                _, _, m = fetch(url)
                index = uris(m)
                for _ in range(120):
                    st, _, listing = fetch(url.rsplit("/", 1)[0] + "/" + index[0]) if index else (0, {}, b"")
                    names = [l for l in uris(listing) if l.startswith("seg-")]
                    if names:
                        st, _, body = fetch(url.rsplit("/", 1)[0] + "/" + names[0])
                        return st, body
                    time.sleep(0.25)
                return 0, b""
            old_film = portal("POST", "/play", {"id": by["Служебный роман"]["id"], **WEB_CAPS})
            st, body = first_converted(old_film)
            check("a film the browser cannot play (MPEG-2 in Matroska) is converted as it plays",
                  old_film.get("how") == "convert" and old_film.get("transcode", {}).get("copy") is False and st == 200 and body[:1] == b"G"
                  and old_film.get("audio", [{}])[0].get("codec") == "mp2", str(old_film)[:300])
            call("DELETE", f"/hls/{old_film.get('session')}", headers=home)
            loud = portal("POST", "/play", {"id": by["Фильм 7"]["id"], **WEB_CAPS})
            st, body = first_converted(loud)
            files = vp_stats()["files"]
            check("the provider's HLS with sound a browser does not play is converted from its best variant alone",
                  loud.get("how") == "convert" and loud.get("version") == "HD" and loud.get("source", {}).get("height") == 360 and st == 200
                  and any(k.startswith("ac3/360/seg-") for k in files) and "ac3/180/seg-3.ts" not in files, str(loud)[:300] + str(files))
            call("DELETE", f"/hls/{loud.get('session')}", headers=home)
            sd = portal("POST", "/play", {"id": by["Брат"]["id"], "version": "SD", **WEB_CAPS})
            check("another version is played when asked for", sd.get("version") == "SD" and sd.get("versions") == ["HD", "SD"] and sd.get("how") == "relay-file"
                  and sd.get("source", {}).get("height") == 180, str(sd)[:300])
            portal("DELETE", f"/relay/{sd.get('relay')}")

            # Series: seasons, episodes, and where the household got to.
            shows = portal("GET", f"/list?id={sections['Сериалы']['id']}")
            series = portal("GET", f"/item/{shows['items'][0]['id']}") if shows.get("items") else {}
            seasons = [c for c in series.get("children", []) if c["kind"] == "folder"]
            episodes = portal("GET", f"/list?id={seasons[1]['id']}&series={series.get('id')}&season={seasons[1]['id']}") if len(seasons) > 1 else {}
            episode = (episodes.get("items") or [{}])[1]
            ep_card = portal("GET", f"/item/{episode.get('id')}")
            ep_play = portal("POST", "/play", {"id": episode.get("id"), **WEB_CAPS})
            portal("DELETE", f"/relay/{ep_play.get('relay')}")
            portal("POST", "/progress", {"id": episode.get("id"), "position": 600, "duration": 2400})
            time.sleep(1.1)  # the newest first: a second apart
            portal("POST", "/progress", {"id": by["Москва слезам не верит"]["id"], "position": 1800, "duration": 5800})
            on = portal("GET", "/continue")
            series_again = portal("GET", f"/item/{series.get('id')}")
            mini = portal("GET", f"/item/{shows['items'][1]['id']}") if len(shows.get("items", [])) > 1 else {}
            check("a series lists its seasons, a season its episodes; an episode knows its series and plays",
                  series.get("kind") == "series" and [s["title"] for s in seasons] == ["Сезон 1", "Сезон 2"]
                  and [e["title"] for e in episodes.get("items", [])] == ["Серия 1", "Серия 2", "Серия 3"]
                  and ep_card.get("series_title") == "Тестовый сериал" and ep_card.get("season") == seasons[1]["id"] and ep_play.get("how") == "relay-hls"
                  and [c["kind"] for c in mini.get("children", [])] == ["film"] * 3, str(series)[:300] + str(ep_card)[:200])
            check("what was left off is listed to go on with, and a series says its episode watched last",
                  [(i["title"], i.get("series_title"), i.get("position")) for i in on.get("items", [])]
                  == [("Москва слезам не верит", None, 1800.0), ("Серия 2", "Тестовый сериал", 600.0)]
                  and (series_again.get("last") or {}).get("id") == episode.get("id"), str(on)[:300])
            # Taken out of the row: a film by itself, a series whole, whichever of its episodes was named.
            moscow_id, online_row = by["Москва слезам не верит"]["id"], lambda: [i["title"] for i in portal("GET", "/continue").get("items", [])]
            film_taken = portal("POST", f"/item/{moscow_id}/aside")
            film_out = online_row()
            film_put = portal("DELETE", f"/item/{moscow_id}/aside")
            film_back = online_row()
            portal("POST", f"/item/{episode.get('id')}/aside")
            series_out = online_row()
            series_kept = portal("GET", f"/item/{series.get('id')}")
            portal("DELETE", f"/item/{series.get('id')}/aside")
            series_back = online_row()
            portal("POST", f"/item/{series.get('id')}/aside")
            series_named = online_row()
            time.sleep(1.1)  # watched after it was taken out: a second apart
            portal("POST", "/progress", {"id": episode.get("id"), "position": 660, "duration": 2400})
            watched_again = online_row()
            check("a film taken out of Online's row is out of it and comes back when put back",
                  film_taken == {"ok": True, "aside": True} and film_out == ["Серия 2"] and film_put == {"ok": True, "aside": False}
                  and film_back == ["Москва слезам не верит", "Серия 2"], str([film_taken, film_out, film_put, film_back]))
            check("a series goes out whole by one of its episodes, keeps where the household got to, and comes back by its own name",
                  series_out == ["Москва слезам не верит"] and (series_kept.get("last") or {}).get("id") == episode.get("id")
                  and series_back == ["Москва слезам не верит", "Серия 2"], str([series_out, series_kept.get("last"), series_back]))
            check("taken out by its own name too, and back by itself once an episode is watched again",
                  series_named == ["Москва слезам не верит"] and watched_again == ["Серия 2", "Москва слезам не верит"], str([series_named, watched_again]))
            check("a title of the provider's nobody has begun has no place in the row to lose",
                  portal("POST", f"/item/{by['Ирония судьбы']['id']}/aside") == {"ok": True, "aside": False} and online_row() == watched_again)
            portal("POST", "/progress", {"id": episode.get("id"), "position": 600, "duration": 2400})
            time.sleep(1.1)
            portal("POST", "/progress", {"id": moscow_id, "position": 1800, "duration": 5800})
            found = portal("GET", "/search?q=" + urllib.parse.quote("судьб"))
            genre = portal("GET", f"/list?id={root['filters'][0]['choices'][0]['id']}")
            check("the library is searched by name, and a filter's choice lists what it holds",
                  [i["title"] for i in found.get("items", [])] == ["Ирония судьбы"] and len(genre.get("items", [])) == 65, str(found)[:200])

            # On a television: the server plays on it, and the television fetches the film with its own key.
            online_tv_log = os.path.join(tmp, "television-online.jsonl")
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                online_tv_port = sock.getsockname()[1]
            online_tv = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-chromecast.py"), "--bind", "127.0.0.1", "--port", str(online_tv_port),
                                          "--log", online_tv_log, "--name", "Online TV", "--forwarded", "192.168.50.77"],
                                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                online_tv.stdout.readline()

                def online_fetched(after=0):
                    try:
                        heard = [json.loads(line) for line in open(online_tv_log)]
                    except FileNotFoundError:
                        heard = []
                    return [e for e in heard if e["event"] == "fetched"][after:]

                def on_tv(body, want="playing", seconds=25):
                    """Plays on the television, and waits for it to say so; the answer to the request, and what plays."""
                    answer = call("POST", "/cast/play", {"tv": online_tv_id, **body}, headers=home)
                    heard_by_clients.append(json.dumps(answer, ensure_ascii=False))
                    now = {}
                    end = time.time() + seconds
                    while time.time() < end and "http_error" not in answer:
                        now = tv_now(home, "Online TV")
                        if now.get("state") == want:
                            break
                        time.sleep(0.2)
                    heard_by_clients.append(json.dumps(now, ensure_ascii=False))
                    return answer, now

                online_tv_id = call("POST", "/cast/tvs", {"address": f"127.0.0.1:{online_tv_port}", "name": "Online TV"}, headers=home).get("tv", {}).get("id")
                irony = by["Ирония судьбы"]
                seen = len(online_fetched())
                answer, now = on_tv({"portal": irony["id"], "start": 12})
                got = {e["kind"]: e for e in online_fetched(seen)}
                check("a film of the provider's library plays on a television: the file relayed to it, by the key it was handed",
                      answer.get("tv") == online_tv_id and now.get("portal") == irony["id"] and now.get("title") == "Ирония судьбы" and now.get("item") == 0
                      and now.get("converted") is False and now.get("state") == "playing" and now.get("position", 0) >= 12
                      and got.get("file", {}).get("status") == 206 and got["file"].get("bytes") == 65536 and got["file"].get("cors") == "*"
                      and got["file"].get("type") == "video/mp4" and "/api/v1/cast/media/" in got["file"].get("url", "") and got["file"]["url"].endswith("/0"),
                      f"{answer} {now} {got}"[:600])
                check("…with its poster from the server", got.get("poster", {}).get("status") == 200 and got["poster"].get("type") == "image/jpeg", str(got.get("poster")))
                no_key = fetch(urllib.parse.urlparse(got.get("file", {}).get("url", "/x")).path.rsplit("/", 2)[0] + "/0123456789abcdef0123456789abcdef/0")
                check("a key that was not handed out opens nothing of it", no_key[0] == 404, str(no_key[0]))
                time.sleep(1.3)  # the server looks at a television once a second: it has seen this one play
                call("POST", "/cast/control", {"tv": online_tv_id, "action": "seek", "position": 25}, headers=home)
                time.sleep(0.6)
                call("POST", "/cast/control", {"tv": online_tv_id, "action": "stop"}, headers=home)
                left = {}
                for _ in range(50):
                    left = portal("GET", f"/item/{irony['id']}")
                    if (left.get("position") or 0) >= 25:
                        break
                    time.sleep(0.2)
                gone = fetch(urllib.parse.urlparse(got.get("file", {}).get("url", "/x")).path, headers={**home, "Range": "bytes=0-9"})
                check("the place it got to on the television is kept, and once stopped its address opens nothing",
                      25 <= (left.get("position") or 0) < 35 and gone[0] == 404, f"{left.get('position')} {gone[0]}")

                # The provider's own HLS is relayed to a television that plays it; a named quality converts it.
                gents = by["Джентльмены удачи"]
                seen = len(online_fetched())
                answer, now = on_tv({"portal": gents["id"]})
                got = {e["kind"]: e for e in online_fetched(seen)}
                check("the provider's HLS is relayed to the television: playlists and pieces by their numbers, under its key",
                      now.get("portal") == gents["id"] and now.get("converted") is True and (now.get("transcode") or {}).get("relayed") is True
                      and [got.get(k, {}).get("status") for k in ("master", "index", "segment")] == [200, 200, 200]
                      and all("/api/v1/cast/media/" in got[k]["url"] and got[k]["url"].rsplit("/", 1)[1].isdigit() for k in ("master", "index", "segment"))
                      and got["segment"].get("type") == "video/mp2t" and got["master"].get("cors") == "*", f"{now} {got}"[:600])
                seen = len(online_fetched())
                answer, now = on_tv({"portal": gents["id"], "quality": "240", "start": 4})
                got = {e["kind"]: e for e in online_fetched(seen)}
                check("a quality chosen on the remote converts it for the television",
                      now.get("quality") == "240" and (now.get("transcode") or {}).get("height") == 240 and (now.get("transcode") or {}).get("copy") is False
                      and [got.get(k, {}).get("status") for k in ("master", "index", "segment")] == [200, 200, 200]
                      and got["master"]["url"].endswith("/master.m3u8"), f"{now} {got}"[:600])
                # A film no television plays as it is (MPEG-2 in Matroska) is converted; a version is chosen by its name.
                seen = len(online_fetched())
                answer, now = on_tv({"portal": by["Служебный роман"]["id"]})
                got = {e["kind"]: e for e in online_fetched(seen)}
                check("a film the television cannot play is converted for it as it plays",
                      now.get("converted") is True and (now.get("transcode") or {}).get("copy") is False and got.get("segment", {}).get("status") == 200, f"{now} {got}"[:500])
                answer, now = on_tv({"portal": by["Брат"]["id"], "version": "SD"})
                check("a version is played on the television when asked for", now.get("version") == "SD" and now.get("versions") == ["HD", "SD"]
                      and (now.get("source") or {}).get("height") == 180, str(now)[:300])
                series_play, _ = on_tv({"portal": series.get("id")}, want="never", seconds=0)
                nothing, _ = on_tv({"portal": 987654321}, want="never", seconds=0)
                check("a series, or what the library does not have, is refused in words",
                      series_play.get("http_error") == 400 and "episodes" in series_play.get("body", "") and nothing.get("http_error") in (400, 404), f"{series_play} {nothing}"[:300])
                call("POST", "/cast/control", {"tv": online_tv_id, "action": "stop"}, headers=home)
                heard_by_clients.append(open(online_tv_log).read())
                call("DELETE", f"/cast/tvs/{online_tv_id}", headers=home)
            finally:
                online_tv.terminate()

            # A film saved into a library of films at one press, and the calendar's films found in the portal.
            saved_dir = os.path.join(tmp, "saved-films")
            os.makedirs(saved_dir)
            saved_lib = call("POST", "/libraries", {"name": "Saved", "kind": "movies", "paths": [saved_dir]}, headers=home).get("id")
            told_now = portal("GET")
            hls_film = portal("POST", "/save", {"id": by["Джентльмены удачи"]["id"], "library": saved_lib})
            mkv_film = portal("POST", "/save", {"id": by["Служебный роман"]["id"], "library": saved_lib})
            twice = portal("POST", "/save", {"id": by["Джентльмены удачи"]["id"], "library": saved_lib})
            done = {}
            for _ in range(240):
                done = {sv["title"]: sv for sv in portal("GET", "/saves").get("saves", [])}
                if all(done.get(t, {}).get("state") in ("done", "failed") for t in ("Джентльмены удачи", "Служебный роман")):
                    break
                time.sleep(0.25)
            files = sorted(os.listdir(saved_dir))
            hls_item = done.get("Джентльмены удачи", {}).get("item")
            page_says = portal("GET", f"/item/{by['Джентльмены удачи']['id']}").get("save") or {}
            again = portal("POST", "/save", {"id": by["Джентльмены удачи"]["id"], "library": saved_lib})
            check("a film of the portal is saved at one press into a library of films, as it is, one after another, and becomes a title there",
                  hls_film.get("state") == "waiting" and twice.get("id") == hls_film.get("id") and {"id": saved_lib, "name": "Saved"} in told_now.get("libraries", [])
                  and told_now.get("can_save") is True and files == ["Джентльмены удачи (2024).mp4", "Служебный роман (2023).mkv"]
                  and [done[t]["state"] for t in ("Джентльмены удачи", "Служебный роман")] == ["done", "done"] and hls_item
                  and call("GET", f"/items/{hls_item}", headers=home).get("title") == "Джентльмены удачи" and page_says.get("item") == hls_item
                  and again.get("http_error") == 409 and "already" in again.get("body", ""), str(done)[:400] + str(files))
            probed = [json.loads(ffprobe("-show_entries", "stream=codec_name", "-of", "json", os.path.join(saved_dir, f)) or "{}").get("streams", []) for f in files]
            check("…its picture and sound copied, nothing converted",
                  [[x["codec_name"] for x in p] for p in probed] == [["h264", "aac"], ["mpeg2video", "mp2"]], str(probed))
            # A film on its way says how far it has got, how fast it comes and how long is left. The portal takes its
            # time over this one (600 kB a second: a quarter of a minute for the film), and then it is called off.
            def vp_pace(bytes_a_second):
                with urllib.request.urlopen(f"{vp}/slow?bytes={bytes_a_second}", timeout=10) as r:
                    return json.loads(r.read())

            def save_now(save_id):
                return next((sv for sv in portal("GET", "/saves").get("saves", []) if sv.get("id") == save_id), {})

            vp_pace(600000)
            slow_film = by["Кавказская пленница"]["id"]
            slow = portal("POST", "/save", {"id": slow_film, "library": saved_lib})
            paces, page_pace = [], {}
            for _ in range(100):
                on_its_way = save_now(slow.get("id"))
                if on_its_way.get("state") not in ("waiting", "saving"):
                    break
                if on_its_way.get("speed") and on_its_way.get("eta") and on_its_way.get("total"):
                    paces.append(on_its_way)
                    page_pace = portal("GET", f"/item/{slow_film}").get("save") or {}
                    if len(paces) >= 3:
                        break
                time.sleep(0.25)
            part_there = any(f.endswith(".part") for f in os.listdir(saved_dir))
            portal("DELETE", f"/saves/{slow.get('id')}")
            called_off = {}
            for _ in range(60):
                called_off = save_now(slow.get("id"))
                if called_off.get("state") == "cancelled":
                    break
                time.sleep(0.25)
            # Only now at once again: let go of sooner, the rest of the film would be there before the save had stopped.
            vp_pace(0)
            pace = paces[-1] if paces else {}
            check("a film on its way says how much of it is there, how fast it comes and how long is left; called off, it stops and what there was of it goes",
                  len(paces) == 3 and 0 < pace.get("progress", 0) < 1 and 0 < pace.get("bytes", 0) < pace.get("total", 0)
                  and 200_000 < pace.get("speed", 0) < 1_500_000 and 7_000_000 < pace.get("total", 0) < 13_000_000 and 1 <= pace.get("eta", 0) <= 60
                  and bool(page_pace.get("speed")) and part_there and called_off.get("state") == "cancelled"
                  and [called_off.get(k, 0) for k in ("total", "speed", "eta")] == [None, None, None]
                  and not any(f.endswith(".part") for f in os.listdir(saved_dir)),
                  str(paces[-1:])[:400] + str(called_off)[:300] + str(os.listdir(saved_dir)))
            asked_before = vp_stats()["posts"]
            films_asked = [{"tmdb": 1, "title": "Брат", "original_title": "Brat", "year": 2024}, {"tmdb": 2, "title": "Москва слезам не верит", "year": 2023},
                           {"tmdb": 3, "title": "Нет такого фильма", "year": 2000}] + [{"tmdb": 100 + n, "title": f"Фильм {n}", "year": 2023 + n % 2} for n in range(101, 106)]
            first = portal("POST", "/match", {"films": films_asked})
            second = portal("POST", "/match", {"films": films_asked})
            asked_more = vp_stats()["posts"] - asked_before
            third = portal("POST", "/match", {"films": films_asked})
            check("the calendar's films are looked up in the portal a few at a time, and what was found out is kept",
                  first.get("found", {}).get("1") == by["Брат"]["id"] and first["found"].get("2") == by["Москва слезам не верит"]["id"] and "3" not in first["found"]
                  and len(first.get("pending", [])) == 2 and second.get("pending") == [] and len(second.get("found", {})) == 7
                  and third.get("found") == second.get("found") and third.get("pending") == [] and vp_stats()["posts"] - asked_before == asked_more,
                  str(first)[:300] + str(second)[:300])
            shows_asked = [{"tmdb": 1, "title": "Тестовый сериал", "year": 2024}, {"tmdb": 2, "title": "Москва слезам не верит", "year": 2023}]
            as_shows = portal("POST", "/match", {"films": shows_asked, "kind": "show"})
            as_films = portal("POST", "/match", {"films": films_asked[:2]})
            series_page = portal("GET", f"/item/{as_shows.get('found', {}).get('1')}")
            check("the calendar's shows are looked for among the portal's series, and kept apart from the films of the same numbers",
                  series_page.get("kind") == "series" and series_page.get("title") == "Тестовый сериал" and "2" not in as_shows.get("found", {})
                  and as_shows.get("pending") == [] and as_films.get("found", {}).get("1") == by["Брат"]["id"]
                  and as_films["found"].get("2") == by["Москва слезам не верит"]["id"], str(as_shows)[:300] + str(series_page)[:200])

            # What the portal marks as for adults is left out until the owner lists it.
            hidden = portal("GET", f"/list?id={sections['Для взрослых']['id']}")
            portal("PUT", "/source", {"adult": True})
            shown = portal("GET", f"/list?id={sections['Для взрослых']['id']}")
            portal("PUT", "/source", {"adult": False})
            refused = portal("GET", f"/item/{(shown.get('items') or [{}])[0].get('id')}")
            refused_play = portal("POST", "/play", {"id": (shown.get("items") or [{}])[0].get("id"), **WEB_CAPS})
            check("films for adults are left out unless the owner lists them",
                  hidden.get("items") == [] and [i["title"] for i in shown.get("items", [])] == ["Взрослый фильм 1", "Взрослый фильм 2"]
                  and refused.get("http_error") == 403 and refused_play.get("http_error") == 403, str(hidden)[:200] + str(shown)[:200])

            # Who may do what, and from where.
            call("PUT", "/access", {"home": "watch", "outside": "signin"}, headers=admin)
            visitor = [portal(m, p, b).get("http_error") for m, p, b in (("PUT", "/source", {"line": vp_line}), ("DELETE", "/source", None), ("POST", "/check", None),
                                                                        ("GET", "/saves", None))]
            visitor_sees = portal("GET")
            from_away = portal("GET", "/root", headers=away)
            away_play = portal("POST", "/play", {"id": by["Ирония судьбы"]["id"], **WEB_CAPS}, headers=away)
            away_sees = portal("GET", headers=away)
            away_st, _, away_piece = fetch(away_play.get("url", "/api/v1/portal/none"), headers={**away, "Range": "bytes=0-99"})
            if away_play.get("relay"):
                portal("DELETE", f"/relay/{away_play['relay']}", headers=away)
            call("PUT", "/access", {"home": "open", "outside": "off"}, headers=admin)
            check("a visitor at home browses, plays and may save a film; setting the library up and checking it are the admin's; away from home it opens too, through the server",
                  visitor == [403, 403, 403, None] and visitor_sees.get("set") is True and "host" not in visitor_sees
                  and visitor_sees.get("can_save") is True and visitor_sees.get("libraries") and portal("GET", "/root", headers=home).get("sections")
                  and from_away.get("sections") and away_sees.get("watchable") is True and away_sees.get("at_home") is False
                  and away_play.get("how") == "relay-file" and away_st == 206 and len(away_piece) == 100 and "SECRET-TOKEN" not in json.dumps(away_play),
                  str(visitor) + str(from_away)[:200] + str(away_play)[:300] + str(away_st))

            checked = portal("POST", "/check")
            lines = [l["text"] for l in checked.get("lines", [])]
            check("the check says what the portal answers, a step at a time",
                  checked.get("ok") is True and "Asked as JSON: it answers." in lines and "Sections: Фильмы, Сериалы, Мультфильмы, Для взрослых." in lines
                  and any(l.startswith("“Брат” is streamed as an HLS playlist from 127.0.0.1, in HD, SD") for l in lines)
                  and any(l.startswith("It is HLS, the best of its variants: h264 640×360") for l in lines), str(lines)[:600])

            # A portal that reads only forms, and writes its JSON untidily: found, and read.
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                fussy_port = sock.getsockname()[1]
            fussy = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-portal.py"), "--port", str(fussy_port), "--key", vp_key,
                                      "--media", vp_media, "--wants", "form", "--dirty"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            fussy_line = fussy.stdout.readline().strip()
            portal("PUT", "/source", {"line": fussy_line})
            fussy_root = portal("GET", "/root")
            fussy_check = [l["text"] for l in portal("POST", "/check").get("lines", [])]
            check("a portal that reads only forms and writes JSON untidily is found out and read",
                  len(fussy_root.get("sections", [])) == 4 and "Asked as a form: it answers." in fussy_check
                  and "Asked as JSON: the library says: Key required." in fussy_check, str(fussy_root)[:200] + str(fussy_check)[:300])
            wrong = portal("PUT", "/source", {"line": fussy_line.replace(vp_key, "not-the-key")})
            wrong_root = portal("GET", "/root")
            check("another key for the same portal is asked for the way the portal answers, and a wrong one is said to be wrong",
                  wrong.get("ok") is True and wrong_root.get("http_error") == 503 and "Invalid key" in wrong_root.get("body", "")
                  and "not-the-key" not in wrong_root.get("body", ""), str(wrong_root)[:200])
            fussy.terminate()

            # Pasted where playlists go, a portal's line sets the library.
            through_live = call("POST", "/live/sources", {"url": vp_line}, headers=home)
            check("a portal's line pasted where playlists go sets the library of films", through_live.get("portal") is True and portal("GET").get("set") is True
                  and len(portal("GET", "/root").get("sections", [])) == 4, str(through_live)[:200])
            heard = set(open(tv_events).read().split()) if os.path.exists(tv_events) else set()
            check("plugins hear of a film started from the library", "portal.started" in heard, str(sorted(heard)))
            log.flush()
            written = open(log.name, errors="replace").read()
            check("neither the portal's key nor a film's address is in anything a client was told, or in the server's log",
                  len(heard_by_clients) > 40 and not any(vp_key in text or "SECRET-TOKEN" in text or f":{vp_port}/" in text or f":{fussy_port}/" in text
                                                         for text in heard_by_clients)
                  and vp_key not in written and "SECRET-TOKEN" not in written,
                  str([text[:200] for text in heard_by_clients if vp_key in text or "SECRET" in text or str(vp_port) in text][:2]))
            portal("DELETE", "/source")
            gone = portal("GET")
            check("removing the library takes its tab away", gone.get("set") is False and portal("GET", "/root").get("http_error") == 404, str(gone))
        finally:
            portal_stand_in.terminate()
            if fussy:
                fussy.terminate()

        print("Films kept with a storage service (second server, a stand-in Dropbox)")
        account = os.path.join(tmp, "dropbox-account")
        ffm = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y"]

        def stored_film(path, seconds=3, hue=0, subtitle=None):
            os.makedirs(os.path.dirname(path), exist_ok=True)
            cmd = ffm + ["-f", "lavfi", "-t", str(seconds), "-i", f"testsrc2=size=160x90:rate=12,hue=h={hue}",
                         "-f", "lavfi", "-t", str(seconds), "-i", "sine=frequency=440:sample_rate=44100"]
            if subtitle:
                with open(path + ".srt", "w") as f:
                    f.write(f"1\n00:00:00,500 --> 00:00:02,000\n{subtitle}\n")
                cmd += ["-i", path + ".srt", "-map", "0:v", "-map", "1:a", "-map", "2:s", "-c:s", "srt"]
            cmd += ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "12", "-c:a", "aac", "-b:a", "48k"]
            subprocess.run(cmd + (["-movflags", "+faststart"] if path.endswith(".mp4") else []) + [path], check=True)
            if subtitle:
                os.remove(path + ".srt")

        atlas_dir = os.path.join(account, "Films", "Cloud Atlas (2012)")
        atlas_file = os.path.join(atlas_dir, "Cloud Atlas (2012).mp4")
        stored_film(atlas_file)
        with open(os.path.join(atlas_dir, "Cloud Atlas (2012).en.srt"), "w") as f:
            f.write("1\n00:00:00,500 --> 00:00:02,000\nOur lives are not our own.\n")
        with open(os.path.join(atlas_dir, "Cloud Atlas (2012).nfo"), "w") as f:
            f.write("<movie><title>Cloud Atlas</title><year>2012</year><plot>Six lives, told by a stand-in.</plot></movie>")
        subprocess.run(ffm + ["-f", "lavfi", "-i", "color=c=teal:s=200x300", "-frames:v", "1", os.path.join(atlas_dir, "poster.jpg")], check=True)
        stored_film(os.path.join(account, "Films", "Stalker (1979).mkv"), hue=120, subtitle="The Zone wants to be respected.")
        for episode in (1, 2):
            stored_film(os.path.join(account, "Shows", "Dekalog", "Season 01", f"Dekalog S01E0{episode}.mp4"), 2, 200)
        os.makedirs(os.path.join(account, "Papers", "Taxes"))
        dropbox_stand_in = subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "fake-dropbox.py"), "--root", account, "--port", str(dbx_port)],
                                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        try:
            dropbox_stand_in.stdout.readline()

            def dbx_asked():
                with urllib.request.urlopen(dbx + "/asked", timeout=10) as r:
                    return json.loads(r.read())

            def dbx_control(do):
                urllib.request.urlopen(f"{dbx}/control?do={do}", timeout=10).read()

            def dbx_connect(key="standinkey123"):
                begun = call("POST", "/cloud/begin", {"service": "dropbox", "app_key": key}, headers=home)
                with urllib.request.urlopen(begun["url"], timeout=10) as r:
                    shown = re.search(r'id=code readonly size=48 value="([^"]+)"', r.read().decode())
                return begun, shown.group(1)

            def films_named(*wanted, gone=()):
                """Waits until the films listed are all there and those of `gone` are not; gives the films by title."""
                for _ in range(150):
                    listed = {i["title"]: i for i in call("GET", "/items?kind=movie&limit=200", headers=home)["items"]}
                    if all(w in listed for w in wanted) and not any(g in listed for g in gone):
                        return listed
                    time.sleep(0.2)
                return listed

            before = call("GET", "/cloud", headers=home)
            check("the services a library's folder can be at are told, and no account is connected",
                  [s["id"] for s in before.get("services", [])] == ["dropbox"] and before.get("sources") == [] and before.get("off") is None
                  and before["services"][0].get("key") is False, str(before)[:200])
            outsider = call("GET", "/cloud", headers={"X-Forwarded-For": "203.0.113.9"})
            check("nobody from outside is told of them", outsider.get("http_error") in (401, 403), str(outsider)[:120])
            no_key = call("POST", "/cloud/begin", {"service": "dropbox"}, headers=home)
            odd_key = call("POST", "/cloud/begin", {"service": "dropbox", "app_key": "not a key!"}, headers=home)
            unknown = call("POST", "/cloud/begin", {"service": "elsewhere", "app_key": "abc"}, headers=home)
            check("a sign-in needs the key of an app, one that looks like a key, at a service there is",
                  no_key.get("http_error") == 400 and odd_key.get("http_error") == 400 and unknown.get("http_error") == 400, f"{no_key} {odd_key} {unknown}"[:300])
            begun, code = dbx_connect()
            check("a sign-in begins at the service's own page, asked for reading only, with no page to come back to",
                  begun["url"].startswith(dbx + "/oauth2/authorize?client_id=standinkey123&") and "token_access_type=offline" in begun["url"]
                  and "code_challenge_method=S256" in begun["url"] and "redirect_uri" not in begun["url"]
                  and "scope=account_info.read%20files.metadata.read%20files.content.read" in begun["url"], begun.get("url", str(begun))[:300])
            wrong = call("POST", "/cloud/finish", {"id": begun["id"], "code": "not-the-code"}, headers=home)
            spaced = call("POST", "/cloud/finish", {"id": begun["id"], "code": "two words"}, headers=home)
            check("a wrong code is refused in words", wrong.get("http_error") == 400 and "open Dropbox again" in wrong.get("body", "")
                  and spaced.get("http_error") == 400 and call("GET", "/cloud", headers=home)["sources"] == [], f"{wrong} {spaced}"[:300])
            # A code mistyped does not end the sign-in: the one the service showed is taken after it.
            connected = call("POST", "/cloud/finish", {"id": begun["id"], "code": code}, headers=home)
            source = connected.get("id")
            signins = dbx_asked()["signins"]
            check("the code the service showed connects the account, proved by what only the server kept, with no secret sent",
                  connected.get("name") == "Stand-in Account" and connected.get("account") == "owner@stand-in.example" and connected.get("again") is False
                  and signins[-1] == {"ok": True, "pkce": True, "scope": "account_info.read files.metadata.read files.content.read", "secret_sent": False},
                  f"{connected} {signins[-1:]}"[:300])
            over = call("POST", "/cloud/finish", {"id": begun["id"], "code": code}, headers=home)
            check("a sign-in that connected is over", over.get("http_error") == 400 and "begin it again" in over.get("body", ""), str(over)[:200])
            top = call("GET", f"/cloud/{source}/folders", headers=home)
            inside = call("GET", f"/cloud/{source}/folders?folder=papers", headers=home)
            nowhere = call("GET", f"/cloud/{source}/folders?folder=Nowhere", headers=home)
            check("its folders are listed to choose from, whatever case they are asked in",
                  top.get("dirs") == ["Films", "Papers", "Shows"] and top.get("parent") is None and top.get("path") == f"cloud:{source}"
                  and inside.get("dirs") == ["Taxes"] and inside.get("parent") == "" and nowhere.get("http_error") == 404, f"{top} {inside} {nowhere}"[:300])

            # A folder of it joins the films that are on the server's own disk.
            movies_lib = [l for l in call("GET", "/libraries", headers=home)["libraries"] if l["kind"] == "movies"][0]
            local_paths = list(movies_lib["paths"])
            photos = call("POST", "/libraries", {"name": "Cloud photos", "kind": "photos", "paths": [f"cloud:{source}/Papers"]}, headers=home)
            stranger = call("PUT", f"/libraries/{movies_lib['id']}", {"paths": local_paths + ["cloud:999/Films"]}, headers=home)
            check("a folder at a service is for films or shows, of an account that is connected",
                  photos.get("http_error") == 400 and stranger.get("http_error") == 400, f"{photos} {stranger}"[:300])
            call("PUT", f"/libraries/{movies_lib['id']}", {"paths": local_paths + [f"cloud:{source}/films/"]}, headers=home)
            listed = films_named("Cloud Atlas", "Stalker")
            # A title is listed as soon as it is found; what it is made of is read after that, through the server.
            for _ in range(150):
                if all(listed.get(title, {}).get("duration") for title in ("Cloud Atlas", "Stalker")):
                    break
                time.sleep(0.2)
                listed = films_named("Cloud Atlas", "Stalker")
            scans_done()
            atlas, stalker, matrix = listed.get("Cloud Atlas", {}), listed.get("Stalker", {}), listed.get("The Matrix", {})
            check("what is found there is listed with the films on disk, each saying where it is kept",
                  atlas.get("source") == "dropbox" and stalker.get("source") == "dropbox" and atlas.get("year") == 2012 and stalker.get("year") == 1979
                  and matrix and "source" not in matrix, str({t: (i.get("source"), i.get("year")) for t, i in listed.items()})[:300])
            check("its length is read through the server, by ranges and not by fetching it whole",
                  abs((atlas.get("duration") or 0) - 3) < 0.5 and any(c.get("range") for c in dbx_asked()["calls"] if c["call"] == "files/download"),
                  f"{atlas.get('duration')} {[c.get('range') for c in dbx_asked()['calls'] if c['call'] == 'files/download'][:6]}")
            detail = call("GET", f"/items/{atlas['id']}", headers=home)
            stored = detail["files"][0]
            check("a description and a subtitle beside a film there are its own", detail.get("overview") == "Six lives, told by a stand-in."
                  and [(s["id"], s["language"], s["external"]) for s in stored["subtitles"]] == [("s0", "en", True)]
                  and stored["path"] == f"cloud:{source}/films/Cloud Atlas (2012)/Cloud Atlas (2012).mp4", f"{detail.get('overview')} {stored.get('subtitles')} {stored.get('path')}"[:300])
            poster = call("GET", atlas["images"]["poster"].replace("/api/v1", "") + "&w=200", headers=home, raw=True) if atlas.get("images", {}).get("poster") else (0, {}, b"")
            check("a poster kept beside it there is its poster", poster[0] == 200 and poster[1].get("Content-Type") == "image/jpeg" and len(poster[2]) > 500,
                  f"{poster[0]} {len(poster[2])}")
            whole = open(atlas_file, "rb").read()
            part = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": "bytes=10-109"}, raw=True)
            every = call("GET", f"/files/{stored['id']}/stream", headers=home, raw=True)
            tail = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": f"bytes={len(whole) - 7}-"}, raw=True)
            past = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": f"bytes={len(whole) + 5}-"}, raw=True)
            head = call("HEAD", f"/files/{stored['id']}/stream", headers=home, raw=True)
            check("it plays as it is through the server: the range asked for, the whole of it, its end, and what lies past it",
                  part[0] == 206 and part[2] == whole[10:110] and part[1].get("Content-Range") == f"bytes 10-109/{len(whole)}" and part[1].get("Content-Type") == "video/mp4"
                  and every[0] == 200 and every[2] == whole and tail[0] == 206 and tail[2] == whole[-7:] and past[0] == 416
                  and past[1].get("Content-Range") == f"bytes */{len(whole)}" and head[0] == 200 and head[1].get("Content-Length") == str(len(whole))
                  and head[1].get("Accept-Ranges") == "bytes", f"{part[0]} {every[0]} {tail[0]} {past[0]} {head[0]} {part[1].get('Content-Range')}")
            direct = call("POST", f"/files/{stored['id']}/playback", {"caps": WEB}, headers=home)
            forced = call("POST", f"/files/{stored['id']}/playback", {"caps": WEB, "force_transcode": True}, headers=home)
            playlist = call("GET", f"/hls/{forced.get('session')}/index.m3u8", headers=home, raw=True) if forced.get("session") else (0, {}, b"")
            piece = call("GET", f"/hls/{forced.get('session')}/seg-0.ts", headers=home, raw=True) if forced.get("session") else (0, {}, b"")
            check("a player that takes it plays it as it is, and it is converted here for one that does not",
                  direct.get("method") == "direct" and forced.get("method") == "hls" and playlist[0] == 200 and b"seg-0.ts" in playlist[2]
                  and piece[0] == 200 and piece[2][:1] == b"G" and len(piece[2]) > 5000, f"{direct.get('method')} {forced.get('method')} {playlist[0]} {piece[0]} {len(piece[2])}")
            told = json.dumps(forced) + json.dumps(direct)
            check("where the server reads it is told to no player", "cloud-read" not in told and str(dbx_port) not in told, told[:300])
            if forced.get("session"):
                call("DELETE", f"/hls/{forced['session']}", headers=home)
            beside = call("GET", f"/files/{stored['id']}/subtitles/s0", headers=home, raw=True)
            stalker_file = call("GET", f"/items/{stalker['id']}", headers=home)["files"][0]
            within = call("GET", f"/files/{stalker_file['id']}/subtitles/{stalker_file['subtitles'][0]['id']}", headers=home, raw=True) if stalker_file["subtitles"] else (0, {}, b"")
            check("subtitles beside a film there and inside it are read out", beside[0] == 200 and b"Our lives are not our own." in beside[2]
                  and within[0] == 200 and b"The Zone wants to be respected." in within[2], f"{beside[0]} {within[0]} {within[2][:80]}")
            still = call("GET", f"/files/{stalker_file['id']}/frame?w=160", headers=home, raw=True)
            check("a still is cut from a film there", still[0] == 200 and still[1].get("Content-Type") == "image/jpeg" and len(still[2]) > 300, f"{still[0]} {len(still[2])}")
            base = api.replace("/api/v1", "")

            # A television that finds the library by DLNA fetches a film kept there as it fetches any other.
            def television(path, headers=None, limit=None):
                req = urllib.request.Request(base + path, headers={**home, "User-Agent": "SEC_HHP_[TV] Samsung Q60 Series (55)/1.0 UPnP/1.0", **(headers or {})})
                try:
                    with urllib.request.urlopen(req, timeout=60) as r:
                        return r.status, r.headers, r.read(limit) if limit else r.read()
                except urllib.error.HTTPError as e:
                    return e.code, e.headers, e.read()

            call("PUT", "/settings", {"dlna.enabled": True}, headers=home)
            as_it_is = television(f"/dlna/media/{stored['id']}/film.mp4", {"Range": "bytes=100-299"})
            converted = television(f"/dlna/media/{stored['id']}/tv.ts", limit=188 * 4)
            its_poster = television(f"/dlna/art/{atlas['id']}/poster.jpg")
            its_words = television(f"/dlna/subs/{stored['id']}/0.srt")
            call("PUT", "/settings", {"dlna.enabled": False}, headers=home)
            check("a television that found the library by DLNA is sent it as it is, by ranges, or converted",
                  as_it_is[0] == 206 and as_it_is[2] == whole[100:300] and "DLNA.ORG_OP=01" in (as_it_is[1].get("contentFeatures.dlna.org") or "")
                  and converted[0] == 200 and converted[1].get("Content-Type") == "video/mpeg" and len(converted[2]) == 188 * 4 and converted[2][0] == 0x47,
                  f"{as_it_is[0]} {len(as_it_is[2])} {dict(as_it_is[1])} {converted[0]} {len(converted[2])}"[:400])
            check("…with the poster and the subtitles kept beside it there", its_poster[0] == 200 and its_poster[1].get("Content-Type") == "image/jpeg"
                  and len(its_poster[2]) > 500 and its_words[0] == 200 and "Our lives are not our own." in its_words[2].decode(errors="replace"),
                  f"{its_poster[0]} {len(its_poster[2])} {its_words[0]} {its_words[2][:80]}")
            made_up = urllib.request.Request(f"{base}/cloud-read/0123456789abcdef0123456789abcdef/cloud%3A{source}/films/Stalker%20%281979%29.mkv", headers=home)
            try:
                with urllib.request.urlopen(made_up, timeout=10) as r:
                    guessed = r.status
            except urllib.error.HTTPError as e:
                guessed = e.code
            owner_page = json.dumps(call("GET", "/cloud", headers=home))
            check("the page ffmpeg reads through is not there for anyone else, and nothing that reads the account is told",
                  guessed == 404 and "refresh" not in owner_page and "standinkey123" not in owner_page and "access-" not in owner_page, f"{guessed} {owner_page[:200]}")
            call("PUT", "/settings", {"files.delete": True}, headers=home)
            plan = call("GET", f"/items/{atlas['id']}/disk", headers=home)
            tried = call("DELETE", f"/items/{atlas['id']}/disk", headers=home)
            call("PUT", "/settings", {"files.delete": False}, headers=home)
            check("a title kept there is not deleted from here, and why is said", plan.get("files") == [] and "storage service" in (plan.get("cannot") or "")
                  and tried.get("http_error") == 403 and "storage service" in tried.get("body", "") and os.path.exists(atlas_file)
                  and "Cloud Atlas" in films_named("Cloud Atlas"), f"{plan} {tried}"[:400])

            # Shows, and a collection all of whose films are there.
            call("POST", "/libraries", {"name": "Stored shows", "kind": "shows", "paths": [f"cloud:{source}/Shows"]}, headers=home)
            for _ in range(150):
                dekalog = [i for i in call("GET", "/items?kind=show&limit=200", headers=home)["items"] if i["title"] == "Dekalog"]
                if dekalog:
                    break
                time.sleep(0.2)
            scans_done()
            episodes = call("GET", f"/items?root={dekalog[0]['id']}&kind=episode&limit=10", headers=home).get("items", []) if dekalog else []
            check("a show there is a show with its episodes, and says where it is kept", bool(dekalog) and dekalog[0].get("source") == "dropbox"
                  and len(episodes) == 2 and all(e.get("source") == "dropbox" for e in episodes), f"{dekalog} {episodes}"[:300])
            both_there = call("POST", "/collections", {"name": "All in the cloud"}, headers=home)
            mixed = call("POST", "/collections", {"name": "Here and there"}, headers=home)
            for made, films in ((both_there, (atlas, stalker)), (mixed, (atlas, matrix))):
                for film in films:
                    call("POST", f"/collections/{made.get('id')}/items", {"item_id": film["id"]}, headers=home)
            tiles = {c["name"]: c.get("source") for c in call("GET", "/collections", headers=home)["collections"]}
            check("a collection says so when all its films are kept there, and not when some are on disk",
                  tiles.get("All in the cloud") == "dropbox" and tiles.get("Here and there") is None, f"{both_there} {mixed} {tiles}"[:300])
            for made in (both_there, mixed):
                if made.get("id"):
                    call("DELETE", f"/collections/{made['id']}", headers=home)

            # What changes there is found by asking, with nobody pressing anything.
            call("PUT", "/settings", {"cloud.every": 1}, headers=home)
            bad_every = call("PUT", "/settings", {"cloud.every": 99999}, headers=home)
            stored_film(os.path.join(account, "Films", "Mirror (1975).mp4"), 2, 300)
            listed = films_named("Mirror")
            os.remove(os.path.join(account, "Films", "Mirror (1975).mp4"))
            after = films_named("Cloud Atlas", gone=("Mirror",))
            check("a film put into the folder turns up by itself, and one taken out goes",
                  listed.get("Mirror", {}).get("source") == "dropbox" and "Mirror" not in after and "Cloud Atlas" in after and "The Matrix" in after
                  and bad_every.get("http_error") == 400 and call("GET", "/settings", headers=home).get("cloud.every") == 1, f"{sorted(listed)} {sorted(after)} {bad_every}"[:300])
            call("PUT", "/settings", {"cloud.every": 0}, headers=home)

            # Tokens: one gone stale is asked for again; access taken back is said, and nothing is dropped for it.
            refreshes = dbx_asked()["refreshes"]
            dbx_control("expire")
            stale = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": "bytes=0-9"}, raw=True)
            check("a token the service no longer takes is asked for again without a word", stale[0] == 206 and stale[2] == whole[:10]
                  and dbx_asked()["refreshes"] == refreshes + 1, f"{stale[0]} {dbx_asked()['refreshes']} {refreshes}")
            dbx_control("revoke")
            refused = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": "bytes=0-9"}, raw=True)
            state = call("GET", "/cloud", headers=home)["sources"][0]
            call("POST", f"/libraries/{movies_lib['id']}/scan", headers=home)
            for _ in range(100):
                note = (scans_done().get(movies_lib["name"], {}).get("scan") or {}).get("error") or ""
                if "Nothing from that folder was removed" in note:
                    break
                time.sleep(0.2)
            kept = films_named("Cloud Atlas", "Stalker")
            check("access taken back at the service is said on the owner's page, and the films stay listed",
                  refused[0] == 403 and b"connect it again" in refused[2] and state["state"] == "refused" and "connect it again" in (state["note"] or "")
                  and "Nothing from that folder was removed" in note and "Cloud Atlas" in kept and "Stalker" in kept, f"{refused[0]} {state} {note}"[:400])
            begun, code = dbx_connect()
            back = call("POST", "/cloud/finish", {"id": begun["id"], "code": code}, headers=home)
            reads = call("GET", f"/files/{stored['id']}/stream", headers={**home, "Range": "bytes=0-9"}, raw=True)
            check("connected again it is the same account, and reads again", back.get("id") == source and back.get("again") is True
                  and reads[0] == 206 and call("GET", "/cloud", headers=home)["sources"][0]["state"] == "ok", f"{back} {reads[0]}")

            log.flush()
            written = open(log.name, errors="replace").read()
            check("nothing that reads the account, and no address the server reads a film at, is in the server's log",
                  "refresh-" not in written and "access-" not in written and "cloud-read" not in written and "standinkey123" not in written,
                  str([line[:200] for line in written.splitlines() if "cloud-read" in line or "access-" in line or "refresh-" in line][:2]))

            # Taken away, its folders leave the libraries and its titles go; the films on disk stay.
            removed = call("DELETE", f"/cloud/{source}", headers=home)
            left = films_named("The Matrix", gone=("Cloud Atlas", "Stalker"))
            libs_after = {l["name"]: l["paths"] for l in call("GET", "/libraries", headers=home)["libraries"]}
            check("an account taken away takes its folders out of the libraries, and its titles with them",
                  removed.get("ok") is True and "Cloud Atlas" not in left and "Stalker" not in left and "The Matrix" in left
                  and libs_after.get(movies_lib["name"]) == local_paths and libs_after.get("Stored shows") == [] and call("GET", "/cloud", headers=home)["sources"] == [],
                  f"{removed} {sorted(left)[:6]} {libs_after}"[:400])
            stored_shows = [l["id"] for l in call("GET", "/libraries", headers=home)["libraries"] if l["name"] == "Stored shows"]
            for lib in stored_shows:
                call("DELETE", f"/libraries/{lib}", headers=home)
            scans_done()
        finally:
            dropbox_stand_in.terminate()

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
        # The shows that lie beside its films may have become a library of their own already, once its scan ended.
        check("…and it left a library and the chosen switches: watch freely at home, outside refused",
              [(l["kind"], l["paths"]) for l in libs if l["kind"] != "shows"] == [("movies", [os.path.realpath(os.path.join(media, "movies"))])]
              and [l["paths"] for l in libs if l["kind"] == "shows"] in ([], [[os.path.realpath(os.path.join(media, "shows"))]])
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

        # What the server says can go into a file instead: where nobody reads what it prints (started with no
        # window on Windows), that is where it writes.
        with socket.socket() as sk:
            sk.bind(("127.0.0.1", 0))
            quiet_port = sk.getsockname()[1]
        said_to = os.path.join(tmp, "said", "in a folder not there yet", "kinoteka.log")

        def run_quietly():
            """A server of its own that writes to that file: started, waited for, stopped. What it printed."""
            quiet = subprocess.Popen([binary, "--data", os.path.join(tmp, "quiet-data"), "--bind", f"127.0.0.1:{quiet_port}", "--log", said_to],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env3, cwd=work)
            for _ in range(150):
                try:
                    urllib.request.urlopen(f"http://127.0.0.1:{quiet_port}/api/v1/ping", timeout=2).read()
                    break
                except Exception:
                    time.sleep(0.1)
            quiet.terminate()
            return quiet.communicate(timeout=30)[0]

        printed = run_quietly()
        said = open(said_to, encoding="utf-8").read() if os.path.exists(said_to) else ""
        check("with --log the server says what it has to say into that file, in plain letters, and prints nothing",
              f"is listening on http://127.0.0.1:{quiet_port}" in said and "\x1b" not in said and any(line.endswith(" stopping") for line in said.splitlines())
              and printed == b"",
              (said[-300:] or "no file") + " | printed: " + printed.decode(errors="replace")[-200:])
        if said:
            with open(said_to, "ab") as grown:
                grown.write(b"x" * (5 * 1024 * 1024 + 1))
            run_quietly()
            aside = said_to + ".old"
            check("a file that has grown large is put aside as .old at the next start, and a new one begun",
                  os.path.exists(aside) and os.path.getsize(aside) > 5 * 1024 * 1024 and open(aside, encoding="utf-8").read().startswith(said[:60])
                  and 0 < os.path.getsize(said_to) < 100_000 and "is listening on" in open(said_to, encoding="utf-8").read(),
                  f"{os.path.exists(aside)} {os.path.getsize(said_to)}")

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

        print("A public demo (a server of its own)")
        demo_dir = os.path.join(tmp, "demo")
        def clip(path, seconds):
            os.makedirs(os.path.dirname(path), exist_ok=True)
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", f"color=c=0x203040:s=320x180:r=2:d={seconds}",
                            "-f", "lavfi", "-i", f"anullsrc=r=22050:cl=mono", "-t", str(seconds), "-c:v", "libx264", "-preset", "ultrafast",
                            "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "16k", "-metadata:s:a:0", "language=eng", "-movflags", "+faststart", path],
                           check=True)
        long_film = os.path.join(demo_dir, "Movies", "Film One (2001)", "Film One (2001).mp4")
        clip(long_film, 1800)
        clip(os.path.join(demo_dir, "Movies", "Film Two (2002)", "Film Two (2002).mp4"), 20)
        for n, name in [(1, "Pilot"), (2, "Second")]:
            clip(os.path.join(demo_dir, "Shows", "Show One (2010)", "Season 01", f"Show One - S01E{n:02d} - {name}.mp4"), 12)
        for folder, title, year, genre in [("Film One (2001)", "Film One", 2001, "Science Fiction"), ("Film Two (2002)", "Film Two", 2002, "Comedy")]:
            with open(os.path.join(demo_dir, "Movies", folder, "movie.nfo"), "w") as f:
                f.write(f'<?xml version="1.0" encoding="UTF-8"?>\n<movie><title>{title}</title><year>{year}</year><genre>{genre}</genre></movie>\n')
        with open(os.path.join(demo_dir, "Movies", "Film One (2001)", "Film One (2001).en.srt"), "w") as f:
            f.write("1\n00:00:01,000 --> 00:00:04,000\nHello\n")
        plan = {"name": "The smoke test's demo", "id": "kinoteka-smoke-demo",
                "libraries": [{"name": "Films", "kind": "movies", "path": "Movies"}, {"name": "Shows", "kind": "shows", "path": "Shows"}],
                "collections": [{"name": "Rockets", "overview": "Science fiction.", "rule": 'genre:"Science Fiction"'},
                                {"name": "Start here", "overview": "Two films.", "items": ["Film Two", "Film One"]}],
                "watched": ["Film Two"], "progress": [{"title": "Film One", "fraction": 0.8}],
                "episodes": [{"show": "Show One", "through": 1}],
                "media": {"Movies/Film One (2001)/Film One (2001).mp4": "films/Film One – 2001.mp4"}}
        with open(os.path.join(demo_dir, "demo.json"), "w") as f:
            json.dump(plan, f)
        with socket.socket() as sk:
            sk.bind(("127.0.0.1", 0))
            demo_port = sk.getsockname()[1]
        demo_api = f"http://127.0.0.1:{demo_port}/api/v1"
        def demo_call(method, path, body=None, headers=None):
            h = {"Content-Type": "application/json"} if body is not None else {}
            h.update(headers or {})
            req = urllib.request.Request(demo_api + path, data=json.dumps(body).encode() if body is not None else None, headers=h, method=method)
            class Keep(urllib.request.HTTPRedirectHandler):
                def redirect_request(self, *a, **k):
                    return None
            try:
                with urllib.request.build_opener(Keep).open(req, timeout=60) as r:
                    payload = r.read()
                    return r.status, r.headers, payload
            except urllib.error.HTTPError as e:
                return e.code, e.headers, e.read()
        demo_get = lambda path: json.loads(demo_call("GET", path)[2] or b"null")
        demo_data = os.path.join(tmp, "demo-data")
        demo_args = [binary, "--data", demo_data, "--bind", f"127.0.0.1:{demo_port}", "--demo", demo_dir, "--demo-media", "https://media.example.org/"]
        demo_server = subprocess.Popen(demo_args, stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(100):
                try:
                    early = demo_call("GET", "/home")
                    break
                except Exception:
                    time.sleep(0.05)
            check("a demo asks everyone to wait until it is set up",
                  early[0] == 503 and json.loads(early[2]).get("demo") is True and early[1].get("Retry-After") == "30" or early[0] == 200, str(early[:1]))
            for _ in range(300):
                if demo_call("GET", "/home")[0] == 200:
                    break
                time.sleep(0.2)
            ping, me = demo_get("/ping"), demo_get("/auth/me")
            check("a demo says what it is, under the same id at every start",
                  (ping.get("id"), ping.get("name"), ping.get("demo")) == ("kinoteka-smoke-demo", "The smoke test's demo", True), str(ping))
            check("everyone in a demo watches, away from home, with nothing to sign in to",
                  (me.get("role"), me.get("zone"), me.get("sign_in_required"), me.get("can_manage"), me.get("demo")) == ("viewer", "outside", False, False, True), str(me))
            home = demo_get("/home")
            films = {i["title"]: i for i in demo_get("/items?kind=movie&sort=title")["items"]}
            two = demo_get(f"/items/{films['Film Two']['id']}")
            check("a demo is set up as demo.json says: what was begun, watched and is next",
                  [i["title"] for i in home["resume"]] == ["Film One"] and two["state"]["played"] is True
                  and [i["title"] for i in home["next_up"]] == ["Second"], str({k: home[k] for k in ("resume", "next_up")})[:300])
            cols = {c["name"]: c for c in demo_get("/collections")["collections"]}
            start = demo_get(f"/collections/{cols['Start here']['id']}") if "Start here" in cols else {}
            check("a demo's collections are made, the picked one in its order",
                  {"Rockets", "Start here"} <= set(cols) and [i["title"] for i in start.get("items", [])] == ["Film Two", "Film One"], str(list(cols))[:200])
            one = demo_get(f"/items/{films['Film One']['id']}")
            fid = one["files"][0]["id"]
            answer = json.loads(demo_call("POST", f"/files/{fid}/playback",
                                          {"caps": {"containers": ["webm"], "video": ["vp9"], "audio": ["opus"], "max_height": 360}, "quality": "360", "start": 0})[2])
            check("a demo converts nothing: every film is sent as it is, with no qualities to choose",
                  answer.get("method") == "direct" and answer.get("qualities") == [] and answer.get("url", "").startswith(f"/api/v1/files/{fid}/stream"), str(answer)[:200])
            moved = demo_call("GET", f"/files/{fid}/stream")
            check("a film kept on the demo's media host is fetched from there",
                  moved[0] == 302 and moved[1].get("Location") == "https://media.example.org/films/Film%20One%20%E2%80%93%202001.mp4", str(moved[:2]))
            other = demo_get(f"/items/{films['Film Two']['id']}")["files"][0]["id"]
            own = demo_call("GET", f"/files/{other}/stream")
            check("a film the host does not keep is sent by the demo", own[0] == 200 and own[1].get("Content-Type") == "video/mp4" and len(own[2]) > 1000, str(own[:2]))
            vtt = demo_call("GET", one["files"][0]["subtitles"][0]["url"].removeprefix("/api/v1"))
            check("a demo's subtitles are its own to send", vtt[0] == 200 and b"Hello" in vtt[2], str(vtt[:2]))
            refused = []
            for method, path in [("GET", "/settings"), ("GET", "/users"), ("GET", "/devices"), ("GET", "/system/info"), ("GET", "/cast"),
                                 ("GET", "/connect"), ("GET", "/calendar/key"), ("GET", "/auth/sessions"), ("GET", "/no/such/thing"),
                                 ("POST", "/auth/login"), ("POST", "/devices"), ("POST", "/libraries"), ("PUT", "/settings"), ("POST", "/scan"),
                                 ("POST", f"/files/{fid}/keep"), ("POST", f"/items/{one['id']}/hide"), ("POST", "/collections"),
                                 ("POST", "/cast/play"), ("POST", "/cast/away"), ("DELETE", f"/items/{one['id']}/disk"), ("PUT", f"/items/{one['id']}")]:
                status, _, body = demo_call(method, path, {} if method != "GET" else None)
                if status != 403 or json.loads(body or b"{}").get("demo") is not True:
                    refused.append(f"{method} {path}: {status}")
            check("a demo refuses all that would change it, and what only its owner sees", not refused, "; ".join(refused))
            told = [demo_call("POST", f"/items/{films['Film Two']['id']}/progress", {"position": 10, "duration": 20, "event": "pause"})[0],
                    demo_call("DELETE", f"/items/{films['Film Two']['id']}/played")[0], demo_call("POST", f"/items/{one['id']}/played", {})[0],
                    demo_call("POST", f"/items/{one['id']}/aside", {})[0], demo_call("DELETE", f"/items/{one['id']}/aside")[0]]
            after = demo_get("/home")
            check("what a visitor's player tells is taken and dropped",
                  told == [204, 204, 204, 204, 204] and [i["title"] for i in after["resume"]] == ["Film One"]
                  and demo_get(f"/items/{films['Film Two']['id']}")["state"]["played"] is True, str(told))
            check("a token or a proxy's word makes nobody anybody in a demo",
                  demo_call("GET", "/settings", headers={"Authorization": "Bearer " + "0" * 64})[0] == 403
                  and demo_call("GET", "/settings", headers={"X-Forwarded-For": "192.168.1.5"})[0] == 403
                  and demo_call("GET", "/home", headers={"Authorization": "Bearer nonsense"})[0] == 200)
            web = urllib.request.urlopen(f"http://127.0.0.1:{demo_port}/", timeout=10)
            check("a demo shows the web client to everyone", web.status == 200)
            demo_server.terminate()
            demo_server.wait(timeout=10)
            demo_server = subprocess.Popen(demo_args, stdout=log, stderr=subprocess.STDOUT)
            for _ in range(100):
                try:
                    again = demo_call("GET", "/collections")
                    break
                except Exception:
                    time.sleep(0.05)
            check("started again on its data, a demo is open at once and made nothing twice",
                  again[0] == 200 and sorted(c["name"] for c in json.loads(again[2])["collections"] if c["name"] in ("Rockets", "Start here")) == ["Rockets", "Start here"]
                  and demo_get("/ping").get("id") == "kinoteka-smoke-demo", str(again[:1]))
        finally:
            demo_server.terminate()
            try:
                demo_server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                demo_server.kill()
        with open(os.path.join(demo_dir, "demo.json"), "w") as f:
            json.dump({**plan, "libraries": [{"name": "Films", "kind": "movies", "path": "../Movies"}]}, f)
        bad = subprocess.run([binary, "--data", os.path.join(tmp, "demo-bad"), "--bind", "127.0.0.1:1", "--demo", demo_dir], capture_output=True, text=True, timeout=30)
        check("a demo whose demo.json reaches outside its folder does not start, and says why",
              bad.returncode != 0 and "under the demo's folder" in bad.stderr, bad.stderr[-300:])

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
