#!/usr/bin/env python3
"""Walks through the television pages (web/tv, served at /tv/) in Chrome with a remote's keys and checks what they do.

    scripts/make-test-library.sh /tmp/kinoteka-media
    python3 scripts/more-test-films.py /tmp/kinoteka-media        # three dozen more films, for a full grid
    kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --offline   # with those folders as its libraries
    python3 scripts/tv-walkthrough.py http://127.0.0.1:8321 [--shots DIR] [--inside FOLDER]

`--inside` tries the pages as the Samsung app carries them: files of the device, asking the server for data only. The
folder is what kinoteka-apps' `shell/assemble.sh inside <folder>` makes.

Nobody may have to sign in at home on that server. Needs Python's playwright and a Chrome that plays H.264 (set
CHROME to its path; /usr/bin/google-chrome otherwise). Not part of the automatic checks: those have no browser.

On a server that can ask TMDB and has a provider's library (the stand-ins of scripts/fake-tmdb.py and
scripts/fake-portal.py: scripts/calendar-walkthrough.py says how they are started), the search of the Online tab
and the calendar's films and shows are walked through as well; on any other they are passed over, and it says so.
Where that server can bring trailers down too (scripts/fake-ytdlp.py stands in for yt-dlp), so is the look at a
title with its trailer.
"""
import json, os, sys, urllib.parse, urllib.request
from playwright.sync_api import sync_playwright

BASE = sys.argv[1].rstrip("/") if len(sys.argv) > 1 else "http://127.0.0.1:8321"
SHOTS = sys.argv[sys.argv.index("--shots") + 1] if "--shots" in sys.argv else None
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")
INSIDE = os.path.abspath(sys.argv[sys.argv.index("--inside") + 1]) if "--inside" in sys.argv else None
URL = "file://" + INSIDE + "/index.html" if INSIDE else BASE + "/tv/"
failures, checks = [], 0


def check(name, condition, detail=""):
    global checks
    checks += 1
    print(("  ok    " if condition else "  FAIL  ") + name + ("" if condition else "  " + str(detail)[:300]))
    if not condition:
        failures.append(name)


def api(method, path, body=None):
    req = urllib.request.Request(BASE + "/api/v1" + path, method=method, data=None if body is None else json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=20) as r:
        raw = r.read()
        return json.loads(raw) if raw else None


def find(q, kind="movie"):
    items = api("GET", "/items?" + urllib.parse.urlencode({"q": q, "kind": kind}))["items"]
    return items[0] if items else None


class Remote:
    """One television: a page, and the keys of its remote."""

    def __init__(self, browser, locale="en-US", size=(1920, 1080), query=""):
        self.ctx = browser.new_context(viewport={"width": size[0], "height": size[1]}, locale=locale)
        self.page = self.ctx.new_page()
        if INSIDE:   # the server its first page found the last time
            self.page.add_init_script("if (localStorage.getItem('kt.tv.server') === null) localStorage.setItem('kt.tv.server', JSON.stringify(%s))" % json.dumps(BASE))
            # The Samsung app never needs hls.js, and a page of its own may not take it from the server; Chrome does here.
            self.page.route("**/vendor/hls.light.min.js", lambda route: route.fulfill(
                path=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "web", "vendor", "hls.light.min.js"),
                content_type="text/javascript", headers={"Cross-Origin-Resource-Policy": "cross-origin"}))
        self.errors = []
        self.page.on("pageerror", lambda e: self.errors.append(str(e)))
        self.page.on("console", lambda m: self.errors.append(m.text) if m.type == "error" and "favicon" not in m.text else None)
        self.page.goto(URL + query)
        self.settle()

    def settle(self, seconds=15):
        """Waits until the first page has its films (asked from here, since the page's own rules forbid scripts made of text)."""
        for _ in range(int(seconds * 10)):
            try:
                if self.page.evaluate("!!(window.KT && KT.nav && KT.nav.stack.length > 0 && document.querySelector('.browse .tile, .browse .empty, .message'))"):
                    break
            except Exception:
                pass
            self.wait(100)
        self.wait(400)

    def reload(self):
        self.page.reload()
        self.settle()

    def wait(self, ms):
        self.page.wait_for_timeout(ms)

    def press(self, key, times=1, pause=120):
        for _ in range(times):
            self.page.keyboard.press(key)
            self.wait(pause)

    def js(self, expression, arg=None):
        return self.page.evaluate(expression, arg) if arg is not None else self.page.evaluate(expression)

    def on(self):
        """The words of what the remote has picked out."""
        return self.js("KT.focus.current ? KT.focus.current.textContent : null")

    def top(self, selector, what="textContent"):
        """Something of the page on top of the pile (the pages under it are still there)."""
        return self.js("(function (a) { var el = KT.nav.stack[KT.nav.stack.length - 1].el.querySelector(a[0]); return el ? el[a[1]] : null; })", [selector, what])

    def at(self):
        """Which tile of the first page is picked out, counting from 0 (-1: none of them)."""
        return self.js("KT.map(document.querySelectorAll('.browse .tile'), function (t) { return t; }).indexOf(KT.focus.current)")

    def in_view(self):
        """Whether what is picked out is wholly on the screen once the page has stopped sliding."""
        self.wait(450)
        return self.js("""(function () { var r = KT.focus.current.getBoundingClientRect();
            return r.left >= 0 && r.top >= 0 && r.right <= window.innerWidth && r.bottom <= window.innerHeight; })()""")

    def shot(self, name):
        if SHOTS:
            os.makedirs(SHOTS, exist_ok=True)
            self.page.screenshot(path=os.path.join(SHOTS, name + ".png"))

    def video(self):
        return self.js("""(function () { var v = document.querySelector('video'); return v ? {t: v.currentTime, paused: v.paused,
            src: v.currentSrc, error: v.error ? v.error.code : null} : null; })()""")

    def close(self):
        self.ctx.close()


def beyond_the_library(browser):
    """The search of the Online tab, and the calendar's films and shows: only where the server has both to show."""
    portal = api("GET", "/portal")
    asked = api("GET", "/calendar/counts?ranges=2027-03-01..2027-03-31")
    if not (portal.get("set") and portal.get("watchable")) or (asked.get("counts") or [{}])[0].get("tmdb") is None:
        print("(This server has no provider's library, or cannot ask TMDB: the Online search and the calendar's shows are not tried.)")
        return
    tools = "KT.map(KT.filter(document.querySelectorAll('.browse .bar .tool'), function (x) { return !x.classList.contains('off'); }), function (x) { return x.textContent; })"
    tiles = "(function () { var top = KT.nav.stack[KT.nav.stack.length - 1].el; return KT.map(top.querySelectorAll('.tile'), function (x) { return x.querySelector('.name, .title, b') ? x.querySelector('.name, .title, b').textContent : x.textContent; }); })()"
    options = "KT.map(document.querySelectorAll('.sheet .answers .btn'), function (o) { return o.textContent; })"

    def to(tv, words, key="ArrowRight", most=14):
        """Presses a key until the remote is on these words."""
        for _ in range(most):
            if tv.on() == words:
                return True
            tv.press(key)
        return tv.on() == words

    def down_to_tiles(tv):
        """Down from the months (which take a line or two) to the first of what is listed."""
        for _ in range(4):
            if tv.js("KT.focus.current.classList.contains('tile')"):
                return True
            tv.press("ArrowDown")
        return tv.js("KT.focus.current.classList.contains('tile')")

    def tab(tv, mode):
        tv.js("(KT.store.set('mode', '%s'), KT.store.set('calendarShift', 1), 1)" % mode)
        tv.reload(); tv.wait(900)

    print("The Online tab")
    # Something to go on with stands above the provider's sections.
    film = api("GET", "/portal/search?q=" + urllib.parse.quote("брат"))["items"][0]
    api("POST", "/portal/progress", {"id": film["id"], "position": 600, "duration": 5700})
    tv = Remote(browser)
    tab(tv, "online")
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    tv.press("ArrowDown")
    check("down from the bar is what there is to go on with", "Брат" in (tv.on() or "") and tv.js("!!KT.closest(KT.focus.current, '.track')"), tv.on())
    # The row's last tile takes a title out of it: a remote has no corner of a tile to hover.
    row = "KT.map(document.querySelectorAll('.browse .track .wide'), function (x) { return (x.querySelector('.name') || x).textContent; })"
    going = tv.js(row)
    check("the row ends with the way to take a title out of it", going[-1] == "Remove from this row…" and "Брат" in going[:-1], going)
    check("the remote reaches it along the row", to(tv, "Remove from this row…", most=len(going) + 2) and tv.in_view(), tv.on())
    tv.shot("09b-online-row-tidy")
    tv.press("Enter"); tv.wait(400)
    asked = tv.js("KT.map(document.querySelectorAll('.sheet .opt .label'), function (o) { return o.textContent; })")
    check("which one is asked, of the row's titles", tv.js("document.querySelector('.sheet h2').textContent") == "Remove which one?" and asked == going[:-1], asked)
    for _ in range(len(asked)):
        if (tv.on() or "").startswith("Брат"):
            break
        tv.press("ArrowDown")
    tv.press("Enter"); tv.wait(1500)
    check("chosen, it is out of the row on the server and on the screen",
          film["id"] not in [i["id"] for i in api("GET", "/portal/continue")["items"]] and "Брат" not in tv.js(row), tv.js(row))
    check("and the television says how it comes back", tv.js("document.querySelector('.toast.show').textContent") == "Removed. Watching it again brings it back.")
    check("the remote is left on something", tv.js("!!KT.focus.current && document.body.contains(KT.focus.current)"), tv.on())
    api("DELETE", "/portal/item/%d/aside" % film["id"])
    check("put back, it is in the server's row again", film["id"] in [i["id"] for i in api("GET", "/portal/continue")["items"]])
    tab(tv, "online")
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    tv.press("ArrowDown")
    tv.press("ArrowDown")
    check("and below that row the provider's sections are reached", tv.js("KT.focus.current.classList.contains('tile') && !KT.closest(KT.focus.current, '.track')")
          and tv.js("KT.focus.current === KT.nav.stack[0].el.querySelector('.grid .tile')"), tv.on())
    tv.press("ArrowDown")
    check("and what is under them", tv.js("KT.focus.current !== KT.nav.stack[0].el.querySelector('.grid .tile') && !KT.closest(KT.focus.current, '.track')"), tv.on())

    print("Searching Online")
    check("on the Online tab, the bar's Search says it searches Online", "Search Online" in tv.js(tools) and "Search" not in tv.js(tools), tv.js(tools))
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    check("the remote reaches it along the bar", to(tv, "Search Online"), tv.on())
    tv.press("Enter"); tv.wait(600)
    check("it opens a search of the provider's library", tv.top(".bar .brand b") == "Search Online" and tv.top(".field", "placeholder") == "A film or a series…",
          [tv.top(".bar .brand b"), tv.top(".field", "placeholder")])
    tv.page.keyboard.type("брат", delay=40); tv.wait(1800)
    check("a film of the provider's is found by its name", tv.js(tiles) == ["Брат"] and tv.top(".note") == "1 title", [tv.js(tiles), tv.top(".note")])
    tv.shot("10-online-search")
    tv.press("ArrowDown")
    check("down from the field is what was found", tv.js("KT.focus.current.classList.contains('tile')"), tv.on())
    tv.press("Enter"); tv.wait(1500)
    check("OK opens its page, to watch it from", tv.top("h1") == "Брат" and any(w in (tv.top(".actions") or "") for w in ("Play", "Resume")), [tv.top("h1"), tv.top(".actions")])
    tv.press("Backspace"); tv.wait(600)
    check("Back returns to what was found", tv.top(".field", "value") == "брат" and tv.js(tiles) == ["Брат"], [tv.top(".field", "value"), tv.js(tiles)])
    tv.press("ArrowUp")
    tv.js("(function () { var f = KT.nav.stack[KT.nav.stack.length - 1].el.querySelector('.field'); f.value = ''; f.focus(); })()")
    tv.page.keyboard.type("тест", delay=40); tv.wait(1800)
    check("a series is found as well", tv.js(tiles) == ["Тестовый сериал"], tv.js(tiles))
    tv.js("(function () { var f = KT.nav.stack[KT.nav.stack.length - 1].el.querySelector('.field'); f.value = ''; f.focus(); })()")
    tv.page.keyboard.type("zzzz", delay=40); tv.wait(1800)
    check("and what it has not is said", tv.js(tiles) == [] and tv.top(".note") == "Nothing found for “zzzz”.", [tv.js(tiles), tv.top(".note")])
    tv.press("Backspace"); tv.wait(600)
    tab(tv, "movies")
    check("on the other tabs Search is the library's, as before", "Search" in tv.js(tools) and "Search Online" not in tv.js(tools), tv.js(tools))
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    to(tv, "Search"); tv.press("Enter"); tv.wait(600)
    tv.page.keyboard.type("nolan", delay=40); tv.wait(1500)
    check("…finding the library's films", tv.top(".bar .brand b") == "Search" and tv.top(".note") == "4 titles", [tv.top(".bar .brand b"), tv.top(".note")])
    tv.press("Backspace"); tv.wait(500)
    check("no script errors", not tv.errors, tv.errors[:3])

    print("The calendar's films and shows")
    kinds = "KT.map(KT.filter(document.querySelectorAll('.kinds .chip'), function (c) { return !c.classList.contains('genre'); }), function (c) { return [c.textContent, c.classList.contains('now')]; })"
    heads = "KT.map(document.querySelectorAll('.browse .part h2'), function (x) { return x.firstChild.textContent; })"
    marks = "KT.map(KT.filter(document.querySelectorAll('.browse .tile'), function (x) { return !!x.querySelector('.kind-mark'); }), function (x) { return x.querySelector('.name').textContent; })"
    look = "(function () { var top = KT.nav.stack[KT.nav.stack.length - 1].el; return top.classList.contains('look') ? top : null; })()"
    acts = "KT.map(KT.nav.stack[KT.nav.stack.length - 1].el.querySelectorAll('.actions .btn'), function (b) { return b.textContent; })"
    # A pin an earlier, interrupted run left behind would be in this one's way.
    for left in [i for i in api("GET", "/items?kind=show&limit=200").get("items", []) if i.get("wanted") and i.get("title") == "Harbour Lights"]:
        api("DELETE", f"/calendar/wanted/{left['id']}")
    # Whether this server can bring a trailer down (scripts/fake-ytdlp.py stands in for yt-dlp).
    trailers = (api("GET", "/calendar/films/2027031").get("trailer") or {}).get("state") in ("queued", "running", "ready")
    tv.js("(KT.store.set('calendarKind', null), 1)")
    asked_for = []
    tv.page.on("request", lambda r: asked_for.append((r.method, r.url.split("/api/v1", 1)[-1])) if "/api/v1/calendar/films/" in r.url else None)
    tab(tv, "calendar")
    tv.wait(900)
    check("the calendar is of films the first time, Movies and Shows above its months", tv.js(kinds) == [["Movies", True], ["Shows", False]], tv.js(kinds))
    check("next month's films are still to come out, and none is marked", tv.js(heads) == ["Coming out then"] and "The Long Way Round" in tv.js(tiles) and tv.js(marks) == [],
          [tv.js(heads), tv.js(tiles), tv.js(marks)])
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    tv.press("ArrowDown")
    check("down from the bar is Movies, the one that is on", tv.on() == "Movies", tv.on())
    tv.press("ArrowRight")
    check("Shows is beside it", tv.on() == "Shows", tv.on())
    tv.press("Enter"); tv.wait(1500)
    both = tv.js(tiles)
    check("OK turns the shows on beside the films: both are listed, and the set keeps it",
          tv.js(kinds) == [["Movies", True], ["Shows", True]] and tv.js(heads) == ["Coming out then"] and "Harbour Lights" in both and "The Long Way Round" in both
          and tv.js("KT.store.get('calendarKind', null)") == "all" and tv.on() == "Shows", [tv.js(kinds), tv.js(heads), both])
    check("each show carries a mark that says it is one, and no film does", sorted(tv.js(marks)) == ["Harbour Lights", "Тестовый сериал"]
          and tv.js("document.querySelector('.browse .kind-mark').textContent") == "TV show", tv.js(marks))
    seen = tv.js("""(function () { var m = document.querySelector('.browse .kind-mark'); var a = m.parentNode.getBoundingClientRect(), b = m.getBoundingClientRect();
        var o = m.parentNode.querySelector('.online-mark'); var c = o ? o.getBoundingClientRect() : null;
        return { inside: b.left >= a.left && b.right <= a.right && b.top >= a.top && b.width > 30, clear: !c || c.right <= b.left || c.bottom <= b.top }; })()""")
    check("the mark stands on the poster, clear of the one that says Online", seen.get("inside") and seen.get("clear"), seen)
    tv.wait(2500)
    marked = tv.js("KT.map(KT.filter(document.querySelectorAll('.browse .tile.ghost'), function (x) { return !!x.querySelector('.online-mark'); }), function (x) { return [x._kind, x.querySelector('.name').textContent]; })")
    check("of both, what the provider's library has is marked Online as what it is there", marked == [["show", "Тестовый сериал"]], marked)
    tv.shot("11-calendar-films-and-shows")
    tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(1500)
    check("OK on Movies turns the films off: shows alone, unmarked among themselves", tv.js(kinds) == [["Movies", False], ["Shows", True]] and tv.js(heads) == ["Starting then"]
          and "Harbour Lights" in tv.js(tiles) and "The Long Way Round" not in tv.js(tiles) and tv.js(marks) == [], [tv.js(kinds), tv.js(heads), tv.js(tiles)])
    tv.press("ArrowRight"); tv.press("Enter"); tv.wait(900)
    check("the last one on stays on", tv.js(kinds) == [["Movies", False], ["Shows", True]] and "Harbour Lights" in tv.js(tiles), tv.js(kinds))
    tv.press("ArrowDown")
    check("down from Shows is the month chosen", tv.js("KT.focus.current.classList.contains('now') && !!KT.closest(KT.focus.current, '.months')"), tv.on())
    check("and below the months the first show", down_to_tiles(tv) and "Тестовый сериал" in (tv.on() or ""), tv.on())
    tv.press("Enter"); tv.wait(700)
    check("a show opens a look at it: its name, and the day it starts", tv.js("!!" + look) and tv.top("h1") == "Тестовый сериал" and "Starts" in (tv.top(".meta") or ""),
          [tv.top("h1"), tv.top(".meta")])
    check("one the provider has is offered Online first, and the remote is on that", tv.js(acts)[:1] == ["Open Online"] and tv.on() == "Open Online", [tv.js(acts), tv.on()])
    tv.press("Enter"); tv.wait(1500)
    check("and opens there as the series it is, with its seasons", tv.top("h1") == "Тестовый сериал" and "Сезон 1" in (tv.js("KT.nav.stack[KT.nav.stack.length - 1].el.textContent") or ""),
          [tv.top("h1"), tv.js("KT.nav.stack[KT.nav.stack.length - 1].el.textContent")])
    tv.press("Backspace"); tv.wait(600)
    check("Back from there is the calendar again", tv.js("KT.nav.stack.length") == 1 and "Тестовый сериал" in (tv.on() or ""), [tv.js("KT.nav.stack.length"), tv.on()])
    tv.press("ArrowRight")
    tv.press("Enter"); tv.wait(1500)
    check("a show it has not is looked at too: what TMDB tells of it, and that it lists no trailer",
          tv.top("h1") == "Harbour Lights" and "2 seasons" in (tv.top(".meta") or "") and "TV-14" in (tv.top(".meta") or "")
          and "Vera Holm" in (tv.top(".people") or "") and (tv.top(".look-status span") or "") == "TMDB lists no trailer of this show yet.",
          [tv.top("h1"), tv.top(".meta"), tv.top(".people"), tv.top(".look-status span")])
    check("…and Pin, as a film has", tv.js(acts) == ["Pin"] and tv.on() == "Pin", [tv.js(acts), tv.on()])
    tv.shot("11b-a-look-at-a-show")
    tv.press("Enter"); tv.wait(2500)
    note = tv.top(".wanted-note") or ""
    check("pinned, its own page opens: only its trailers and extras are here, and the day the show starts",
          tv.top("h1") == "Harbour Lights" and "Only its trailers and extras are here" in note and "The show itself starts" in note
          and tv.js("KT.nav.stack[KT.nav.stack.length - 1].el.querySelectorAll('.chips .chip').length") == 0, [tv.top("h1"), note])
    tv.shot("11c-a-pinned-show")
    tv.press("Backspace"); tv.wait(700)
    tile = tv.js("KT.focus.current && KT.focus.current.classList.contains('tile') ? [KT.focus.current.classList.contains('wanted'), KT.focus.current.textContent] : null")
    check("Back is the calendar, where its tile is the pinned show's: greyed, trailers only, the day it starts",
          tv.js("KT.nav.stack.length") == 1 and tile and tile[0] and "Harbour Lights" in tile[1] and "Trailers only" in tile[1] and "Starts" in tile[1], tile)
    pinned = [i for i in api("GET", "/items?kind=show&limit=200").get("items", []) if i.get("wanted")]
    check("it is among the shows, and the film of its number is not pinned with it", len(pinned) == 1 and pinned[0]["title"] == "Harbour Lights"
          and not [i for i in api("GET", "/items?kind=movie&limit=500").get("items", []) if i.get("wanted")], [p.get("title") for p in pinned])
    for left in pinned:
        api("DELETE", f"/calendar/wanted/{left['id']}")
    tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(900)
    tv.js("KT.focus.set(document.querySelector('.bar .tab.calendar') || KT.find(document.querySelectorAll('.bar .tab'), function (x) { return x.textContent === 'Calendar'; }))")
    tv.press("Enter"); tv.wait(1500)
    check("it stays on shows while the pages stay open", tv.js(kinds) == [["Movies", False], ["Shows", True]] and tv.js(heads) == ["Starting then"], [tv.js(kinds), tv.js(heads)])
    tv.press("ArrowDown")
    check("…and the remote lands on Shows, the one that is on", tv.on() == "Shows", tv.on())
    tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(1200)
    tv.press("ArrowRight"); tv.press("Enter"); tv.wait(1500)
    check("Movies on and Shows off brings the films back alone", tv.js(kinds) == [["Movies", True], ["Shows", False]] and tv.js(heads) == ["Coming out then"], [tv.js(kinds), tv.js(heads)])
    down_to_tiles(tv)
    for _ in range(3):
        if "The Long Way Round" in (tv.on() or ""):
            break
        tv.press("ArrowRight")
    if trailers:
        before = len(asked_for)
        tv.wait(2200)
        rested = asked_for[before:]
        check("a trailer is asked for as soon as the remote rests on a title", len(rested) == 1 and rested[0][0] == "GET" and "/trailer" not in rested[0][1], rested)
        tv.press("Enter")
        tv.page.wait_for_function("() => { var v = document.querySelector('.look .stage video'); return v && !v.paused && v.currentTime > 0.3; }", timeout=25000)
        playing = tv.video()
        check("the look at a film plays its trailer right there, behind what TMDB tells of it",
              tv.top("h1") == "The Long Way Round" and "/calendar/films/" in playing["src"] and "/trailer" in playing["src"] and not playing["paused"] and playing["error"] is None
              and tv.js("getComputedStyle(document.querySelector('.look .view')).display") != "none", [tv.top("h1"), playing])
        check("a film is still pinned from here, and Pin is where the remote stays while the trailer comes", tv.js(acts) == ["Pin", "Pause", "Full screen"] and tv.on() == "Pin",
              [tv.js(acts), tv.on()])
        check("…with its director and the first of its cast", "Ana Lumen" in (tv.top(".people") or "") and "Ada Lindqvist" in (tv.top(".people") or "")
              and "1 h 44 min" in (tv.top(".meta") or "") and "PG-13" in (tv.top(".meta") or ""), [tv.top(".people"), tv.top(".meta")])
        tv.wait(600)
        tv.shot("11d-a-look-at-a-film")
        tv.press("ArrowRight")
        check("Pause is beside it", tv.on() == "Pause", tv.on())
        tv.press("Enter"); tv.wait(400)
        check("OK pauses the trailer, and the button says Trailer", tv.video()["paused"] and tv.js(acts)[1] == "Trailer" and tv.on() == "Trailer", [tv.video(), tv.js(acts), tv.on()])
        tv.press("ArrowRight"); tv.press("Enter"); tv.wait(600)
        full = tv.js("(function () { var p = document.querySelector('.look'); var v = p.querySelector('video').getBoundingClientRect(); return [p.classList.contains('full'), getComputedStyle(p.querySelector('.view')).display, Math.round(v.width), Math.round(v.height)]; })()")
        check("Full screen leaves the trailer alone on the screen, playing", full == [True, "none", 1920, 1080] and not tv.video()["paused"], [full, tv.video()])
        tv.shot("11e-the-trailer-full-screen")
        tv.press("Enter"); tv.wait(300)
        paused = tv.video()["paused"]
        tv.press("Enter"); tv.wait(300)
        at = tv.video()["t"]
        tv.press("ArrowRight"); tv.wait(400)
        check("there OK stops and starts it, and the arrows move through it", paused and not tv.video()["paused"] and tv.video()["t"] > at + 2, [paused, at, tv.video()])
        tv.press("Backspace"); tv.wait(400)
        check("Back brings the page back, the look still open", tv.js("!!" + look) and not tv.js("document.querySelector('.look').classList.contains('full')")
              and tv.on() == "Full screen", [tv.js("KT.nav.stack.length"), tv.on()])
        before = len(asked_for)
        tv.press("Backspace"); tv.wait(700)
        check("Back again is the calendar, the remote on the film; its trailer, down already, is not let go of",
              tv.js("KT.nav.stack.length") == 1 and "The Long Way Round" in (tv.on() or "") and not tv.js("document.querySelector('video')")
              and not [1 for m, u in asked_for[before:] if m == "DELETE"], [tv.on(), asked_for[before:]])
    else:
        print("  (this server has no yt-dlp: trailers are not tried)")
        tv.press("Enter"); tv.wait(900)
        check("a film is still pinned from here", tv.top("h1") == "The Long Way Round" and tv.js(acts) == ["Pin"], [tv.top("h1"), tv.js(acts)])
        tv.press("Backspace"); tv.wait(500)
    # An app may carry these pages to an older server. One from before films and shows were listed together answers
    # with films when asked for both; one from before the calendar of shows answers with films, and says no kind.
    tv.js("KT.focus.set(document.querySelector('.kinds .chip.now'))")
    films_only = lambda route: route.fulfill(content_type="application/json", body=json.dumps(
        {"kind": "movie", "own": [], "films": [{"tmdb": 5, "title": "A film", "date": "2027-01-05"}], "can_pin": True}))
    tv.page.route("**/api/v1/calendar/films?*", films_only)
    tv.press("ArrowRight"); tv.press("Enter"); tv.wait(900)
    check("a server from before they were listed together is asked to be updated, and its films are listed as films",
          tv.js(kinds) == [["Movies", True], ["Shows", True]] and tv.js("(document.querySelector('.browse .note.behind') || {}).textContent")
          == "The server has to be updated before films and shows are listed together." and tv.js(tiles) == ["A film"] and tv.js(marks) == [],
          [tv.js("(document.querySelector('.browse .note.behind') || {}).textContent"), tv.js(tiles)])
    tv.page.unroute("**/api/v1/calendar/films?*", films_only)
    older = lambda route: route.fulfill(content_type="application/json", body=json.dumps({"own": [], "films": [{"tmdb": 5, "title": "A film", "date": "2027-01-05"}], "can_pin": True}))
    tv.page.route("**/api/v1/calendar/films?*", older)
    tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(900)
    check("a server from before the calendar of shows is asked to be updated, and its films are not listed as shows",
          tv.js(kinds) == [["Movies", False], ["Shows", True]]
          and tv.js("(document.querySelector('.browse .empty') || {}).textContent") == "The server has to be updated before shows are listed here." and tv.js(tiles) == [],
          [tv.js("(document.querySelector('.browse .empty') || {}).textContent"), tv.js(tiles)])
    tv.page.unroute("**/api/v1/calendar/films?*", older)
    tv.reload(); tv.wait(1200)
    check("opened again, the pages are as the set was left: on shows", tv.js(kinds) == [["Movies", False], ["Shows", True]] and "Harbour Lights" in tv.js(tiles), tv.js(kinds))

    # A genre narrows the calendar: Genre stands beside the switches and opens a list to choose from.
    genre = "(function () { var c = document.querySelector('.kinds .chip.genre'); return c ? [c.textContent, c.classList.contains('now')] : null; })()"
    offered = "KT.map(document.querySelectorAll('.sheet .opt .label'), function (x) { return x.textContent; })"

    def choose(name):
        """Opens Genre's list and presses OK on one of its genres; answers the list."""
        tv.js("KT.focus.set(document.querySelector('.kinds .chip.genre'))")
        tv.press("Enter"); tv.wait(400)
        listed = tv.js(offered)
        at = tv.js("KT.map(document.querySelectorAll('.sheet .opt'), function (x) { return x === KT.focus.current; })").index(True)
        for _ in range(abs(listed.index(name) - at)):
            tv.press("ArrowDown" if listed.index(name) > at else "ArrowUp")
        on = tv.on()
        tv.press("Enter"); tv.wait(1300)
        return listed, on

    def bar_tab(name):
        """Goes to another tab of the bar by the remote, the pages staying open."""
        tv.js("KT.focus.set(KT.find(document.querySelectorAll('.bar .tab'), function (x) { return x.textContent === '%s'; }))" % name)
        tv.press("Enter"); tv.wait(1300)

    check("beside the switches stands Genre, on nothing yet", tv.js(genre) == ["Genre", False], tv.js(genre))
    tv.js("KT.focus.set(document.querySelector('.kinds .chip.now'))")
    tv.press("ArrowRight")
    check("right of Shows is Genre", tv.on() == "Genre", tv.on())
    tv.press("Enter"); tv.wait(400)
    listed = tv.js(offered)
    check("OK opens the genres of shows to choose from, the remote on all of them",
          listed[:2] == ["All genres", "Action & Adventure"] and "Reality" in listed and "Horror" not in listed and tv.on() == "All genres", [listed[:6], tv.on()])
    tv.press("Backspace"); tv.wait(300)
    check("Back leaves the list and the calendar as they were", tv.on() == "Genre" and tv.js(genre) == ["Genre", False] and "Тестовый сериал" in tv.js(tiles), [tv.on(), tv.js(tiles)])
    _, on = choose("Comedy")
    check("a genre chosen narrows the month to it, and Genre says which",
          on == "Comedy" and tv.js(genre) == ["GenreComedy", True] and tv.js(tiles) == ["Harbour Lights"] and tv.on() == "GenreComedy", [on, tv.js(genre), tv.js(tiles), tv.on()])
    tv.shot("11b-calendar-a-genre")
    tv.press("ArrowLeft"); tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(1500)
    check("with the films turned on the genre stays: the films and the shows of it",
          tv.js(kinds) == [["Movies", True], ["Shows", True]] and tv.js(genre) == ["GenreComedy", True] and sorted(tv.js(tiles)) == ["Harbour Lights", "The Long Way Round"],
          [tv.js(kinds), tv.js(genre), tv.js(tiles)])
    listed, on = choose("Adventure")
    check("of both, the genres are the films' with those shows alone have; a film's genre finds the shows of the one shows join it in",
          "Kids" in listed and "Horror" in listed and "Action & Adventure" not in listed and tv.js(genre) == ["GenreAdventure", True]
          and sorted(tv.js(tiles)) == ["The Long Way Round", "Тестовый сериал"], [listed[:6], tv.js(genre), tv.js(tiles)])
    tv.js("KT.focus.set(document.querySelector('.kinds .chip'))")
    tv.press("Enter"); tv.wait(1500)
    check("with the films turned off, Genre says it as shows have it",
          tv.js(kinds) == [["Movies", False], ["Shows", True]] and tv.js(genre) == ["GenreAction & Adventure", True] and tv.js(tiles) == ["Тестовый сериал"],
          [tv.js(kinds), tv.js(genre), tv.js(tiles)])
    bar_tab("Movies")
    bar_tab("Calendar")
    check("left for another tab and come back to, the calendar is still narrowed to it",
          tv.js(genre) == ["GenreAction & Adventure", True] and tv.js(tiles) == ["Тестовый сериал"], [tv.js(genre), tv.js(tiles)])
    tv.js("KT.focus.set(document.querySelector('.kinds .chip'))")
    tv.press("Enter"); tv.wait(1500)
    choose("Horror")
    check("a genre films alone have lists the films of it, among both", tv.js(genre) == ["GenreHorror", True] and tv.js(tiles) == ["Night Ferry"], [tv.js(genre), tv.js(tiles)])
    tv.js("KT.focus.set(document.querySelector('.kinds .chip'))")
    tv.press("Enter"); tv.wait(1500)
    check("…and is let go of when the films are turned off: every show is listed again",
          tv.js(kinds) == [["Movies", False], ["Shows", True]] and tv.js(genre) == ["Genre", False] and sorted(tv.js(tiles)) == ["Harbour Lights", "Тестовый сериал"],
          [tv.js(kinds), tv.js(genre), tv.js(tiles)])
    # A server from before it told the genres answers that there is no such page: Genre is not offered there.
    no_genres = lambda route: route.fulfill(status=404, content_type="application/json", body=json.dumps({"error": "not found"}))
    tv.page.route("**/api/v1/calendar/genres*", no_genres)
    bar_tab("Movies")
    bar_tab("Calendar")
    check("a server that tells no genres is offered none, and its calendar is listed as before",
          tv.js(genre) is None and tv.js(kinds) == [["Movies", False], ["Shows", True]] and "Harbour Lights" in tv.js(tiles), [tv.js(genre), tv.js(tiles)])
    tv.page.unroute("**/api/v1/calendar/genres*", no_genres)
    # The browser notes the answer made up above as a failed request: that one is this check's own doing.
    tv.errors[:] = [e for e in tv.errors if "404 (Not Found)" not in e]
    tv.js("(KT.store.set('calendarKind', null), 1)")
    check("no script errors", not tv.errors, tv.errors[:3])
    tv.close()

    print("Both in Russian, on a 720p television")
    ru = Remote(browser, locale="ru-RU", size=(1280, 720))
    tab(ru, "online")
    ru.wait(1200)
    check("the bar says it in Russian, inside the screen", "Поиск в Онлайне" in ru.js(tools)
          and ru.js("(function () { var b = document.querySelector('.bar').lastChild.lastChild.getBoundingClientRect(); return b.right <= window.innerWidth; })()"), ru.js(tools))
    ru.shot("12-online-russian-720p")
    tab(ru, "calendar")
    ru.wait(900)
    ru.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
    ru.press("ArrowDown"); ru.press("ArrowRight"); ru.press("Enter"); ru.wait(1500)
    check("and the calendar's films and shows together, the shows marked",
          ru.js(kinds) == [["Фильмы", True], ["Сериалы", True]] and ru.js(heads) == ["Выходят тогда"] and ru.js("document.querySelector('.browse .kind-mark').textContent") == "Сериал",
          [ru.js(kinds), ru.js(heads)])
    ru.shot("13-calendar-both-russian-720p")
    ru.press("ArrowLeft"); ru.press("Enter"); ru.wait(1500)
    check("…and its shows alone", ru.js(kinds) == [["Фильмы", False], ["Сериалы", True]] and ru.js(heads) == ["Выходят тогда"], [ru.js(kinds), ru.js(heads)])
    ru.js("(KT.store.set('calendarKind', null), 1)")
    # Every tab a server can have: television too (made up here: the bar is what is measured, not the channels).
    ru.page.route("**/api/v1/live", lambda route: route.fulfill(content_type="application/json",
                  body=json.dumps({"channels": 3, "watchable": True, "groups": [{"name": "News", "count": 2}, {"name": "Sport", "count": 1}]})))
    edges = "(function () { var bar = document.querySelector('.bar'); var a = bar.firstChild.getBoundingClientRect(), b = bar.lastChild.lastChild.getBoundingClientRect(); return [Math.round(a.left), Math.round(window.innerWidth - b.right)]; })()"
    tabs = "KT.filter(document.querySelectorAll('.browse .tab'), function (x) { return !x.classList.contains('off'); }).length"
    kept = {}
    for mode in ("movies", "online"):
        tab(ru, mode)
        ru.wait(900)
        kept[mode] = [ru.js(tabs)] + ru.js(edges)
    check("with every tab there is, the bar's longer words are set smaller and keep its margins",
          all(v[0] == 6 and v[1] == v[2] and v[1] > 0 for v in kept.values()), kept)
    ru.shot("14-every-tab-russian-720p")
    check("no script errors", not ru.errors, ru.errors[:3])
    ru.close()


def main():
    matrix, bunny, nolan = find("The Matrix"), find("Big Buck Bunny"), find("Interstellar")
    show = find("Breaking Bad", "show")
    if not (matrix and bunny and nolan and show):
        print("The test library is not on this server (see the top of this file).")
        return 2
    for item in (matrix, bunny):
        api("DELETE", f"/items/{item['id']}/played")
        api("POST", f"/items/{item['id']}/progress", {"position": 0, "duration": item["duration"], "event": "stop"})
    api("POST", f"/items/{nolan['id']}/progress", {"position": 1290.5, "duration": nolan["duration"], "event": "pause"})

    with sync_playwright() as p:
        browser = p.chromium.launch(executable_path=CHROME, headless=True, args=(["--allow-file-access-from-files"] if INSIDE else []) + ["--autoplay-policy=no-user-gesture-required", "--disable-background-networking", "--disable-sync", "--no-first-run", "--disable-component-update"])
        tv = Remote(browser)

        print("Starting up")
        check("the television pairs by itself and only watches", tv.js("KT.me && KT.me.device && KT.me.role") == "viewer", tv.js("KT.me"))
        check("a television's own browser would not be handed hls.js", not tv.js("!!window.Hls"))
        check("it is listed as a television that stays at home",
              any(d["platform"] == "tv" and d["outside"] is False and d["id"] == tv.js("KT.me.device.id") for d in api("GET", "/devices")["devices"]))
        check("films are on the first page, seven to a line", tv.js("document.querySelectorAll('.browse .tile').length") >= 14
              and tv.js("(function () { var t = document.querySelectorAll('.browse .tile'); return t[6].offsetTop === t[0].offsetTop && t[7].offsetTop > t[0].offsetTop; })()"))
        check("the remote starts on the Movies tab", tv.on() == "Movies", tv.on())
        check("photos are not for a television", tv.js("KT.api('GET', 'home').then(function (h) { return KT.map(h.rows, function (r) { return r.library.kind; }).join(); })").find("photos") < 0)
        tv.shot("01-films")

        print("Moving about")
        tv.press("ArrowDown")
        check("down from the bar goes to the first film", tv.at() == 0, tv.at())
        tv.press("ArrowRight", 3)
        check("right moves along the line", tv.at() == 3, tv.at())
        tv.press("ArrowUp")
        check("up goes back to the tab it came from", tv.on() == "Movies", tv.on())
        tv.press("ArrowDown")
        check("and down again to the film it left", tv.at() == 3, tv.at())
        tv.press("ArrowRight", 9)
        check("right stops at the end of the line", tv.at() == 6, tv.at())
        tv.press("ArrowDown", 3)
        check("down the page, what is picked out stays on the screen", tv.at() == 27 and tv.in_view(), (tv.at(), tv.js("KT.focus.current.getBoundingClientRect().top")))
        check("the page slid to follow", tv.js("document.querySelector('.browse .inner')._sy") > 0)
        tv.press("Backspace")
        check("Back climbs to the bar and the top of the page", tv.on() == "Movies" and tv.js("document.querySelector('.browse .inner')._sy") == 0, tv.on())
        tv.press("ArrowDown")
        check("from the top of the page, down starts at the first film again", tv.at() == 0, tv.at())
        tv.press("ArrowUp"); tv.press("ArrowRight", 9)
        check("the bar ends at Settings", tv.on() == "Settings", tv.on())
        tv.press("ArrowLeft", 9)
        check("and begins at Movies", tv.on() == "Movies", tv.on())

        print("A series of films, and a film")
        tv.js("KT.store.set('sorts', {movies: {key: 'title', order: 'asc'}})")
        tv.reload()
        check("the order chosen is kept", tv.js("document.querySelector('.browse .tile .name').textContent") == "Alien Collection", tv.js("document.querySelector('.browse .tile .name').textContent"))
        tv.press("ArrowDown"); tv.press("Enter"); tv.wait(900)
        check("a series opens its own page", tv.top("h1") == "Alien Collection", tv.top("h1"))
        check("with its films in order", tv.js("KT.map(document.querySelectorAll('.collection .tile .name'), function (n) { return n.textContent; })") == ["Alien", "Aliens"])
        check("and starts on the film to watch next", (tv.on() or "").startswith("Play: Alien"), tv.on())
        tv.shot("02-series")
        tv.press("ArrowRight"); tv.press("ArrowDown")
        check("down from its buttons is its first film", (tv.on() or "").startswith("Alien1979"), tv.on())
        tv.press("Enter"); tv.wait(900)
        check("a film opens its page", tv.top("h1") == "Alien" and tv.on() == "Play", (tv.top("h1"), tv.on()))
        tv.press("Backspace"); tv.wait(300)
        check("Back is the series again, on that film", tv.top("h1") == "Alien Collection" and (tv.on() or "").startswith("Alien1979"), tv.on())
        tv.press("Backspace"); tv.wait(300)
        check("Back again is the first page, on the same tile", tv.js("KT.nav.stack.length") == 1 and tv.on().startswith("2Alien Collection"), tv.on())

        print("Playing")
        tv.js(f"(KT.nav.open(KT.detailPage({bunny['id']})), 1)"); tv.wait(900)
        tv.press("Enter"); tv.wait(3500)
        v = tv.video()
        check("a film the browser decodes plays as it is", v and not v["paused"] and v["t"] > 1 and v["src"].split("?")[0].endswith("/stream") and v["error"] is None, v)
        tv.shot("03-playing")
        tv.wait(3500)
        check("the bar over the film goes away by itself", not tv.js("document.querySelector('.osd').classList.contains('show')"))
        before = tv.video()["t"]
        tv.press("ArrowRight", 3); tv.wait(1600)
        after = tv.video()["t"]
        check("three presses of right move thirty seconds on", 28 < after - before < 36, (before, after))
        tv.press("Enter"); tv.wait(400)
        check("OK pauses", tv.video()["paused"])
        tv.press("ArrowDown")
        check("down from the line is the Play button", tv.on() == "Play", tv.on())
        tv.press("Enter"); tv.wait(600)
        check("which goes on", not tv.video()["paused"])
        at = tv.video()["t"]
        tv.press("Backspace"); tv.wait(900)
        state = api("GET", f"/items/{bunny['id']}")["state"]
        check("Back leaves the film and the server knows where it stopped", tv.js("!document.querySelector('.player')") and state and abs(state["position"] - at) < 3, (state, at))
        check("its page now offers to go on, and the remote is on that", (tv.on() or "").startswith("Resume 0:"), tv.on())
        tv.press("Enter"); tv.wait(3000)
        check("and goes on from there", abs(tv.video()["t"] - at) < 6, (tv.video(), at))
        tv.press("Backspace"); tv.wait(600); tv.press("Backspace"); tv.wait(300)

        print("A film that has to be converted, with subtitles and two sound tracks")
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        v = tv.video()
        check("a film the browser cannot decode is converted and plays", v and not v["paused"] and v["t"] > 1 and "/hls/" in v["src"], v)
        tv.press("ArrowDown", 2)
        check("the first button is Pause", tv.on() == "Pause", tv.on())
        tv.press("ArrowRight", 2)
        check("subtitles are off to begin with", tv.on() == "Subtitles: off", tv.on())
        tv.press("Enter"); tv.wait(400)
        check("the list has Off and both languages", tv.js("KT.map(document.querySelectorAll('.opt'), function (o) { return o.textContent; })") == ["Off", "Russian", "English"])
        tv.press("ArrowDown"); tv.press("Enter"); tv.wait(1200)
        tv.js("document.querySelector('video').currentTime = 1.5"); tv.wait(1500)
        check("Russian subtitles are drawn over the film", tv.js("document.querySelector('.subs').textContent") == "Проснись, Нео...", tv.js("document.querySelector('.subs').textContent"))
        tv.shot("04-subtitles")
        tv.press("ArrowDown", 2); tv.press("ArrowLeft", 3); tv.press("ArrowRight")
        check("the sound button names the track", (tv.on() or "").startswith("Sound: English"), tv.on())
        old = tv.video()["src"]
        tv.press("Enter"); tv.wait(400); tv.press("ArrowDown"); tv.press("Enter"); tv.wait(6000)
        v = tv.video()
        check("the other sound track starts a new conversion and plays on", v["src"] != old and not v["paused"] and "Russian" in tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent"), v)
        tv.press("Backspace"); tv.wait(700)
        check("what was chosen is remembered for the next film", tv.js("[KT.store.get('subs', null), KT.store.get('sound', null)]") == ["ru", "ru"])
        tv.js("KT.store.set('subs', null); KT.store.set('sound', null)")

        print("A show")
        tv.js(f"(KT.nav.open(KT.detailPage({show['id']})), 1)"); tv.wait(1000)
        check("a show offers its first episode", (tv.on() or "").startswith("Play S1 E1"), tv.on())
        tv.press("ArrowDown")
        check("below are its seasons, on the one it would play", tv.on().startswith("Season 1"), tv.on())
        check("and that season's episodes", tv.js("document.querySelectorAll('.episodes .wide').length") == 3)
        tv.press("ArrowDown")
        check("down from the seasons is the episode to go on with", (tv.on() or "").startswith("1. "), tv.on())
        tv.press("ArrowRight"); tv.press("ArrowUp"); tv.press("ArrowDown")
        check("the episodes keep their place when the remote comes back to them", (tv.on() or "").startswith("2. "), tv.on())
        tv.press("ArrowUp"); tv.press("ArrowRight"); tv.press("Enter"); tv.wait(300)
        check("another season shows its own", tv.js("document.querySelectorAll('.episodes .wide').length") == 1 and tv.js("document.querySelector('.chip.now').textContent").startswith("Season 2"))
        tv.press("ArrowDown")
        check("and down is its first episode", (tv.on() or "").startswith("1. "), tv.on())
        tv.shot("05-show")
        tv.press("Backspace"); tv.wait(300)

        print("The bar's tools")
        tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
        tv.press("ArrowRight", 9)
        check("Settings is at the end of the bar", tv.on() == "Settings", tv.on())
        tv.press("ArrowLeft", 3)
        check("Search is three to the left", tv.on() == "Search", tv.on())
        tv.press("Enter"); tv.wait(500)
        tv.page.keyboard.type("nolan", delay=40); tv.wait(1400)
        check("search finds a director's films", tv.js("document.querySelectorAll('.search .tile').length") == 4 and tv.js("document.querySelector('.search .note').textContent") == "4 titles")
        tv.shot("06-search")
        tv.press("ArrowDown")
        check("down from the field is the first of them", tv.js("KT.focus.current.classList.contains('tile')"))
        tv.press("Backspace"); tv.wait(300)
        tv.press("ArrowLeft")
        check("something to go on with is offered once twenty minutes were watched", (tv.on() or "").startswith("Continue"), tv.on())
        tv.press("Enter"); tv.wait(400)
        opts = "KT.map(document.querySelectorAll('.sheet .opt'), function (o) { return o.textContent; })"
        check("and names the film and the place", any(o.startswith("Interstellar21:30") for o in tv.js(opts)))
        # A film nobody means to finish is taken out of the list with the remote: its last line asks which one.
        begun = [i["title"] for i in api("GET", "/home")["resume"]]
        check("the list's last line offers to take one out", tv.js(opts)[-1] == "Remove from this list…", tv.js(opts))
        tv.press("ArrowDown", len(tv.js(opts)) - 1)
        check("the remote gets down to it", tv.on() == "Remove from this list…", tv.on())
        tv.press("Enter"); tv.wait(400)
        check("which one is asked, of the same titles and nothing else",
              tv.js("document.querySelector('.sheet h2').textContent") == "Remove which one?" and "Interstellar" in tv.js(opts)
              and "Remove from this list…" not in tv.js(opts), tv.js(opts))
        tv.shot("06b-remove-which")
        for _ in range(4):
            if tv.on() == "Interstellar":
                break
            tv.press("ArrowDown")
        tv.press("Enter"); tv.wait(900)
        stellar = find("Interstellar")
        check("chosen, it is out of what the server offers to go on with, its place kept",
              "Interstellar" not in [i["title"] for i in api("GET", "/home")["resume"]]
              and stellar["state"].get("aside") is True and round(stellar["state"]["position"]) == 1290, str(stellar["state"]))
        check("the television says so, and how it comes back", tv.js("document.querySelector('.toast.show').textContent") == "Removed. Watching it again brings it back.")
        left = len([i for i in api("GET", "/home")["resume"] if i["state"]["position"] >= 1200][:3])
        check("and the bar's list is one shorter, or gone with its last title",
              tv.js("(function () { var b = KT.filter(document.querySelectorAll('.bar .tool'), function (x) { return x.textContent.indexOf('Continue') === 0; })[0];"
                    " return b.classList.contains('off') ? 0 : parseInt(b.textContent.split('·')[1], 10); })()") == left, left)
        api("DELETE", "/items/%d/aside" % stellar["id"])
        check("put back, the server offers it as before", [i["title"] for i in api("GET", "/home")["resume"]] == begun, begun)
        tv.reload()

        print("Collections")
        tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
        tv.press("ArrowRight", 2); tv.press("Enter"); tv.wait(900)
        groups = tv.js("KT.map(document.querySelectorAll('.group .fold b'), function (b) { return b.textContent; })")
        check("collections come by kind, the shows among them as a group of their own", groups == ["Series of films", "Shows", "Studios", "Directors", "Actors"], groups)
        shows = tv.js("KT.map(document.querySelectorAll('.group')[1].querySelectorAll('.tile .name'), function (n) { return n.textContent; })")
        check("each show stands there as a tile", sorted(shows) == ["Breaking Bad", "The Expanse"], shows)
        check("the Shows tab is there, between Movies and Collections, as the library has shows",
              tv.js("KT.map(document.querySelectorAll('.bar .tab'), function (t) { return t.textContent + (t.classList.contains('off') ? ' (off)' : ''); })")[:3] == ["Movies", "Shows", "Collections"])
        tv.press("ArrowDown"); tv.press("Enter"); tv.wait(300)
        check("a kind folds away", tv.js("document.querySelector('.group').classList.contains('folded')") and tv.js("document.querySelector('.group .grid').offsetHeight") == 0)
        tv.reload()
        check("and stays folded, on the Collections tab, when the app is opened again",
              tv.js("document.querySelector('.group') && document.querySelector('.group').classList.contains('folded')") and tv.on() == "Collections", tv.on())
        tv.shot("07-collections")
        tv.js("KT.store.set('folded', {}); KT.store.set('mode', 'movies'); KT.store.set('sorts', {})")

        print("What the television is set to")
        tv.reload()
        tv.press("ArrowLeft", 12); tv.press("ArrowRight", 12); tv.press("Enter"); tv.wait(500)
        rows = "KT.map(KT.filter(document.querySelectorAll('.settings .set'), function (s) { return !s.classList.contains('off'); }), function (s) { return s.firstChild.textContent + ': ' + s.lastChild.textContent; })"
        check("Settings open on what the television is set to, each as it was before there were settings",
              tv.top("h1") == "Settings" and tv.js(rows) == ["Language: The television’s", "Sound: As last chosen while watching",
                                                            "Subtitles: As last chosen while watching", "Quality: Automatic", "Theme music: Off",
                                                            "Next episode by itself: Off", "Tabs: All"], tv.js(rows))
        check("the remote starts on the first of them", (tv.on() or "").startswith("Language"), tv.on())

        def go(row):
            """Goes to a setting with the remote: from the top of the page down to the line that begins so."""
            tv.press("ArrowUp", 8)
            for _ in range(8):
                if (tv.on() or "").startswith(row):
                    return True
                tv.press("ArrowDown")
            return False

        def choose(row, label):
            """Goes to a setting, opens its choices, and takes the one called `label`."""
            if not go(row):
                return False
            tv.press("Enter"); tv.wait(400)
            return take(label)

        def take(label):
            """Takes the choice called `label` from the list that is open."""
            found = tv.js("(function (label) { var o = KT.find(document.querySelectorAll('.opt'), function (o) { return o.firstChild.textContent === label; }); if (!o) return false; o._act(); return true; })", label)
            tv.wait(300)
            return found

        def button(label):
            """Goes to one of the player's buttons with the remote: down to them, to the first, then along."""
            tv.press("ArrowDown", 2); tv.press("ArrowLeft", 5)
            for _ in range(6):
                if (tv.on() or "").startswith(label):
                    return True
                tv.press("ArrowRight")
            return False

        def picture():
            """How many lines the picture on the screen has."""
            return tv.js("(function () { var v = document.querySelector('video'); return v ? v.videoHeight : null; })()")

        tv.press("ArrowDown"); tv.press("Enter"); tv.wait(400)
        first = tv.js("KT.map(document.querySelectorAll('.opt'), function (o) { return o.textContent; }).slice(0, 5)")
        check("the sound can be as last chosen, the film's own, the pages' language, or a language by name",
              first == ["As last chosen while watching", "The film’s own", "Same as these pages", "Arabic", "Armenian"], first)
        tv.press("ArrowDown", 30); tv.wait(300)
        check("a long list of languages slides under the remote", tv.in_view() and tv.js("document.querySelectorAll('.opt').length") == 43, tv.on())
        tv.press("Backspace"); tv.wait(300)
        check("Back leaves the choice as it was", tv.js("KT.prefs.sound()") == "last" and (tv.on() or "").startswith("Sound"), tv.on())

        check("a language chosen for the sound is kept and shown", choose("Sound", "Russian") and tv.js("KT.prefs.sound()") == "ru" and tv.on() == "SoundRussian", tv.on())
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        check("a film then starts with its Russian sound", "Russian" in (tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent") or ""), tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent"))
        tv.press("Backspace"); tv.wait(700)
        check("the film's own sound can be asked for instead", choose("Sound", "The film’s own") and tv.js("KT.prefs.sound()") == "own")

        check("subtitles can be asked for always", choose("Subtitles", "Always") and tv.js("KT.prefs.subs()") == "always")
        check("their language is then a setting of its own, the pages' to begin with", tv.js(rows)[3] == "Subtitle language: Same as these pages", tv.js(rows))
        check("and can be another", choose("Subtitle language", "Russian") and tv.js("KT.prefs.subsLang()") == "ru")
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        tv.js("document.querySelector('video').currentTime = 1.5"); tv.wait(1500)
        check("a film then starts with Russian subtitles, and its own sound",
              tv.js("document.querySelector('.subs').textContent") == "Проснись, Нео..." and "English" in tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent"),
              [tv.js("document.querySelector('.subs').textContent"), tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent")])
        tv.press("ArrowDown", 2); tv.press("ArrowLeft", 3); tv.press("ArrowRight", 2); tv.press("Enter"); tv.wait(400)
        tv.press("ArrowUp", 3); tv.press("Enter"); tv.wait(400)
        tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(400); tv.press("ArrowDown"); tv.press("Enter"); tv.wait(6000)
        check("switched off while watching, they stay off when the sound is changed",
              tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent") == "Subtitles: off" and "Russian" in tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent"),
              tv.js("KT.map(document.querySelectorAll('.pbtns .btn'), function (b) { return b.textContent; })"))
        tv.press("Backspace"); tv.wait(700)
        check("settings are not what the player remembers: they stay as set", tv.js("[KT.prefs.subs(), KT.prefs.subsLang(), KT.prefs.sound()]") == ["always", "ru", "own"])

        check("subtitles only when the sound is in another language", choose("Subtitles", "When the sound is in another language"))
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        check("English sound for someone who reads Russian: subtitles", tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent") == "Subtitles: Russian",
              tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent"))
        took = button("Sound") and (tv.press("Enter") or tv.wait(400) or True) and tv.js(
            "(function () { var o = KT.find(document.querySelectorAll('.opt'), function (o) { return o.firstChild.textContent.indexOf('Russian') === 0; }); if (!o) return false; o._act(); return true; })()")
        tv.wait(6000)
        check("and they go when the sound is changed to Russian while watching", took and tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent") == "Subtitles: off"
              and "Russian" in tv.js("document.querySelectorAll('.pbtns .btn')[1].textContent"), tv.js("KT.map(document.querySelectorAll('.pbtns .btn'), function (b) { return b.textContent; })"))
        tv.js("KT.store.set('sound', null)")
        tv.press("Backspace"); tv.wait(700)
        choose("Sound", "Russian")
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        check("Russian sound: none", tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent") == "Subtitles: off", tv.js("document.querySelectorAll('.pbtns .btn')[2].textContent"))
        tv.press("Backspace"); tv.wait(700)
        choose("Subtitles", "Off")
        check("with subtitles off their language is not asked for",
              not any(r.startswith("Subtitle language") for r in tv.js(rows)) and tv.js("KT.prefs.subs()") == "off", tv.js(rows))
        choose("Subtitles", "As last chosen while watching"); choose("Sound", "As last chosen while watching")
        check("and both can go back to what was last chosen while watching", tv.js("[KT.store.get('sound.pref', null), KT.store.get('subs.pref', null)]") == [None, None])

        print("The picture")
        tv.js("KT.store.set('subs', null); KT.store.set('sound', null); KT.store.set('subs.lang', null)")
        larger, twice = bunny, find("The Matrix Reloaded")
        tv.js(f"KT.play({larger['id']}, {{resume: false}})"); tv.wait(6000)
        check("left alone, a film comes as it is", picture() == 720 and button("Quality") and tv.on() == "Quality: Automatic", [picture(), tv.on()])
        tv.press("Backspace"); tv.wait(700)
        check("a smaller picture can be asked for", choose("Quality", "480p") and tv.js("KT.prefs.quality()") == "480" and tv.on() == "Quality480p", tv.on())
        tv.js(f"KT.play({larger['id']}, {{resume: false}})"); tv.wait(9000)
        check("a larger film then comes in it, made smaller by the server", picture() == 480 and button("Quality") and tv.on() == "Quality: 480p", [picture(), tv.on()])
        tv.press("Enter"); tv.wait(400)
        offered = tv.js("KT.map(document.querySelectorAll('.opt'), function (o) { return o.firstChild.textContent; })")
        check("its player offers what the server has for the film", offered == ["Automatic", "720p", "480p", "360p"], offered)
        check("and another picture can be taken while it plays", take("Automatic"))
        tv.wait(7000)
        check("which the film goes on in", picture() == 720 and tv.video() and not tv.video()["paused"], [picture(), tv.video()])
        tv.press("Backspace"); tv.wait(700)
        check("that was for the film: Settings stay as set", tv.js("KT.prefs.quality()") == "480")
        tv.js(f"KT.play({twice['id']}, {{resume: false}})"); tv.wait(6000)
        check("a film kept in two sizes comes from the one that fits, untouched",
              picture() == 360 and "/stream" in tv.video()["src"] and button("Quality") and tv.on() == "Quality: Automatic", [picture(), tv.video(), tv.on()])
        tv.press("Backspace"); tv.wait(700)
        tv.js(f"KT.play({matrix['id']}, {{resume: false}})"); tv.wait(6000)
        check("a film no larger than that comes as it is", picture() == 360 and button("Quality") and tv.on() == "Quality: Automatic", [picture(), tv.on()])
        tv.press("Backspace"); tv.wait(700)
        check("and Automatic can be asked for again", choose("Quality", "Automatic") and tv.js("KT.store.get('quality', null)") is None)
        tv.js(f"KT.play({twice['id']}, {{resume: false}})"); tv.wait(6000)
        check("and then the larger of the two sizes plays, as before", picture() == 720, picture())
        tv.press("Backspace"); tv.wait(700)
        for film in (larger, twice, matrix):
            api("POST", f"/items/{film['id']}/progress", {"position": 0, "duration": film["duration"], "event": "stop"})

        print("Theme music")
        tv.press("Backspace"); tv.wait(400)
        tv.js(f"(KT.nav.open(KT.detailPage({matrix['id']})), 1)"); tv.wait(1500)
        check("a title's page is silent while Settings do not ask for its theme", tv.js("KT.music.playing()") is None)
        tv.press("Backspace"); tv.wait(400)
        tv.js("(KT.nav.open(KT.settingsPage()), 1)"); tv.wait(400)
        check("the theme is a switch", go("Theme music") and tv.on() == "Theme musicOff", tv.on())
        tv.press("Enter"); tv.wait(200)
        check("OK turns it on", tv.on() == "Theme musicOn" and tv.js("KT.prefs.theme()") is True, tv.on())
        tv.press("Backspace"); tv.wait(400)
        tv.js(f"(KT.nav.open(KT.detailPage({matrix['id']})), 1)"); tv.wait(2500)
        theme = tv.js("KT.music.playing()")
        check("the title's page then plays its theme", bool(theme) and theme.startswith("/api/v1/files/") and theme.endswith("/stream"), theme)
        heard = tv.js("KT.music.state()")
        check("softly, and for real", bool(heard) and heard["time"] > 0 and not heard["paused"] and 0 < heard["volume"] <= 0.36, heard)
        tv.press("Enter"); tv.wait(5000)
        check("which stops when the film starts", tv.js("KT.music.playing()") is None and tv.video() and not tv.video()["paused"], tv.video())
        tv.press("Backspace"); tv.wait(900)
        check("and does not start again when the page is come back to", tv.js("KT.music.playing()") is None and tv.top("h1") == "The Matrix", tv.top("h1"))
        tv.press("Backspace"); tv.wait(400)
        tv.js(f"(KT.nav.open(KT.detailPage({matrix['id']})), 1)"); tv.wait(2000)
        check("opened anew, it plays again", bool(tv.js("KT.music.playing()")))
        tv.press("Backspace"); tv.wait(400)
        check("and stops when the page is left", tv.js("KT.music.playing()") is None)
        tv.js("KT.store.set('theme', null)")
        api("POST", f"/items/{matrix['id']}/progress", {"position": 0, "duration": matrix["duration"], "event": "stop"})

        print("The next episode")
        episodes = sorted(api("GET", f"/items?root={show['id']}&kind=episode&limit=50")["items"], key=lambda e: (e["season"], e["index"]))
        one, two = episodes[0], episodes[1]
        for e in (one, two):
            api("DELETE", f"/items/{e['id']}/played")

        def to_the_end():
            tv.js(f"KT.play({one['id']}, {{resume: false}})"); tv.wait(4000)
            tv.js("(function () { var v = document.querySelector('video'); v.currentTime = Math.max(0, v.duration - 1.5); })()")
            for _ in range(60):
                if tv.js("!!document.querySelector('.sheet.ask')"):
                    break
                tv.wait(250)

        to_the_end()
        check("an episode that ends asks about the next one, and waits for an answer",
              tv.js("document.querySelector('.sheet.ask h2').textContent") == "Next: " + two["title"] and tv.on() == "Not now" and not tv.js("!!document.querySelector('.sheet.ask p')"),
              [tv.js("document.querySelector('.sheet.ask h2').textContent"), tv.on()])
        tv.wait(9500)
        check("as long as it takes", tv.js("!!document.querySelector('.sheet.ask')") and not tv.js("!!document.querySelector('.player')"))
        tv.press("Enter"); tv.wait(400)
        tv.js("KT.store.set('next', true)")
        to_the_end()
        said = tv.js("document.querySelector('.sheet.ask p') ? document.querySelector('.sheet.ask p').textContent : null")
        check("where Settings ask for the next episode by itself, the question counts down, the remote on Play",
              (said or "").startswith("Starts in ") and tv.on() == "Play", [said, tv.on()])
        tv.wait(2200)
        later = tv.js("document.querySelector('.sheet.ask p') ? document.querySelector('.sheet.ask p').textContent : null")
        check("second by second", said != later and (later or "").startswith("Starts in "), [said, later])
        tv.wait(12000)
        v = tv.video()
        check("and then the next episode plays", v is not None and not v["paused"] and not tv.js("!!document.querySelector('.sheet.ask')")
              and tv.js("document.querySelector('.player .top') ? document.querySelector('.player .top').textContent : ''").find(two["title"]) >= 0,
              [v, tv.js("document.querySelector('.player .top') ? document.querySelector('.player .top').textContent : ''")])
        tv.press("Backspace"); tv.wait(900)
        to_the_end()
        tv.press("ArrowLeft"); tv.press("Enter"); tv.wait(400)
        tv.wait(9500)
        check("Not now calls it off", not tv.js("!!document.querySelector('.player')") and not tv.js("!!document.querySelector('.sheet.ask')"))
        tv.js("KT.store.set('next', null)")
        for e in (one, two):
            api("DELETE", f"/items/{e['id']}/played")

        print("The tabs")
        bar = "KT.map(KT.filter(document.querySelectorAll('.browse .tab'), function (x) { return !x.classList.contains('off'); }), function (x) { return x.textContent; })"
        lit = "(function () { var x = document.querySelector('.browse .tab.now'); return x ? x.textContent : null; })()"
        tabrows = "KT.map(document.querySelectorAll('.tabset .set'), function (s) { return s.firstChild.textContent + ': ' + s.lastChild.textContent; })"
        tv.js("(KT.store.set('mode', 'movies'), 1)")
        tv.reload()
        before = tv.js(bar)
        check("the bar has the tabs the server has", before[:1] == ["Movies"] and "Collections" in before and "Calendar" in before, before)

        def tabs_page():
            """Opens Settings over the first page, and the tabs' page from its line."""
            tv.js("(KT.nav.open(KT.settingsPage()), 1)"); tv.wait(400)
            found = go("Tabs")
            tv.press("Enter"); tv.wait(400)
            return found and tv.top("h1") == "Tabs"

        tv.js("(KT.nav.open(KT.settingsPage()), 1)"); tv.wait(400)
        check("Settings have a line for them", go("Tabs") and tv.on() == "TabsAll", tv.on())
        tv.press("Enter"); tv.wait(400)
        check("it opens each on a line of its own, all on, and where the first page opens",
              tv.top("h1") == "Tabs" and tv.js(tabrows) == [name + ": On" for name in before] + ["Opens on: Where it was left"], tv.js(tabrows))
        check("the remote starts on the first", tv.on() == "MoviesOn", tv.on())
        go("Calendar"); tv.press("Enter"); tv.wait(200)
        check("OK switches a tab off", tv.on() == "CalendarOff" and tv.js("KT.prefs.hiddenTabs()") == ["calendar"], [tv.on(), tv.js("KT.prefs.hiddenTabs()")])
        tv.shot("09-tabs")
        tv.press("Backspace"); tv.wait(400)
        check("Settings say how many are left", tv.top("h1") == "Settings" and tv.on() == f"Tabs{len(before) - 1} of {len(before)}", tv.on())
        tv.press("Backspace"); tv.wait(700)
        check("and the bar no longer has it", tv.js(bar) == [n for n in before if n != "Calendar"], tv.js(bar))
        tv.press("ArrowUp", 3); tv.press("ArrowLeft", 12)
        walked = []
        for _ in range(len(before) + 1):
            walked.append(tv.on())
            tv.press("ArrowRight")
        check("the remote passes over where it was", walked[0] == "Movies" and "Calendar" not in walked and "Collections" in walked, walked)

        check("the tabs' page opens again", tabs_page())
        for name in before:
            if name not in ("Movies", "Calendar"):
                go(name); tv.press("Enter"); tv.wait(150)
        shown = "KT.tabs.shown(KT.tabs.there(), KT.prefs.hiddenTabs())"
        check("all but one can be switched off", tv.js(shown) == ["movies"], tv.js(shown))
        go("Movies"); tv.press("Enter"); tv.wait(200)
        check("the last one in sight stays on", tv.on() == "MoviesOn" and tv.js(shown) == ["movies"], [tv.on(), tv.js(shown)])
        for name in before:
            if name != "Movies":
                go(name); tv.press("Enter"); tv.wait(150)
        check("and they come back one by one", tv.js(tabrows)[:len(before)] == [name + ": On" for name in before] and tv.js("KT.store.get('tabs.hidden', null)") is None, tv.js(tabrows))

        go("Opens on"); tv.press("Enter"); tv.wait(400)
        opts = tv.js("KT.map(document.querySelectorAll('.opt'), function (o) { return o.textContent; })")
        check("the first page opens where it was left, on the first tab, or on a tab by name", opts == ["Where it was left", "The first tab"] + before, opts)
        check("a tab by name is kept and shown", take("Collections") and tv.js("KT.prefs.opens()") == "collections" and tv.on() == "Opens onCollections", tv.on())
        tv.reload()
        check("the pages then open on it, though they were left on the films", tv.js(lit) == "Collections" and tv.on() == "Collections", [tv.js(lit), tv.on()])
        tv.js("(KT.store.set('tabs.first', 'first'), 1)")
        tv.reload()
        check("or on the first tab, wherever they were left", tv.js(lit) == "Movies" and tv.js("KT.store.get('mode', null)") == "movies", tv.js(lit))
        tv.js("(KT.store.set('tabs.first', null), KT.store.set('mode', 'calendar'), 1)")
        tv.reload()
        check("untouched, they open where they were left", tv.js(lit) == "Calendar", tv.js(lit))

        check("with the calendar open, the tabs' page", tabs_page())
        go("Calendar"); tv.press("Enter"); tv.wait(200)
        tv.press("Backspace"); tv.wait(400); tv.press("Backspace"); tv.wait(1500)
        check("a tab switched off while it is open gives way to the first", tv.js(lit) == "Movies" and "Calendar" not in tv.js(bar)
              and tv.js("document.querySelectorAll('.browse .tile').length") >= 14, [tv.js(lit), tv.js(bar)])
        tv.reload()
        check("and the pages do not open on a hidden tab", tv.js(lit) == "Movies", tv.js(lit))
        check("a tab the server lacks now stays hidden for when it is back, and the last one shown stays",
              tv.js("KT.tabs.hiding('shows', true, ['movies', 'shows', 'collections'], ['live'])") == ["live", "shows"]
              and tv.js("KT.tabs.hiding('movies', true, ['movies', 'shows'], ['shows'])") == ["shows"]
              and tv.js("KT.tabs.hiding('shows', false, ['movies', 'shows'], ['shows', 'live'])") == ["live"]
              and tv.js("KT.tabs.shown(['movies', 'shows'], ['movies', 'shows'])") == ["movies", "shows"]
              and tv.js("KT.tabs.opening(['shows', 'collections'], 'last', 'live')") == "shows"
              and tv.js("KT.tabs.opening(['shows', 'collections'], 'collections', 'shows')") == "collections")
        tv.js("(KT.store.set('tabs.hidden', null), KT.store.set('tabs.first', null), KT.store.set('mode', 'movies'), 1)")
        tv.reload()
        check("all of it undone, the bar is as it was", tv.js(bar) == before and tv.js(lit) == "Movies", tv.js(bar))

        print("The pages' language")
        tv.js("(KT.nav.reset(KT.settingsPage()), 1)"); tv.wait(400)
        check("the language is chosen on the television too", choose("Language", "Русский"))
        tv.settle()
        check("the pages are drawn again in it", tv.on() == "Фильмы" and tv.js("KT.lang") == "ru", tv.on())
        tv.js("(KT.nav.open(KT.settingsPage()), 1)"); tv.wait(400)
        check("Settings say so in that language", tv.on() == "ЯзыкРусский" and tv.js(rows)[1] == "Звук: Как выбрано при последнем просмотре", [tv.on(), tv.js(rows)])
        check("a switch that is off says so as of one thing, not of many", "Музыкальная тема: Выкл." in tv.js(rows) and "Следующая серия сама: Выкл." in tv.js(rows), tv.js(rows))
        check("and the tabs have their line", "Вкладки: Все" in tv.js(rows), tv.js(rows))
        check("and offer the way back", choose("Язык", "Как на телевизоре"))
        tv.settle()
        check("to the television's own", tv.on() == "Movies" and tv.js("KT.store.get('lang', null)") is None, tv.on())

        print("Leaving")
        tv.reload()
        tv.press("Backspace"); tv.wait(300)
        check("Back on the first page asks before leaving", tv.js("document.querySelector('.sheet h2').textContent") == "Leave Kinoteka?" and tv.on() == "Stay", tv.on())
        tv.press("Enter"); tv.wait(200)
        check("Stay stays", tv.js("!document.querySelector('.veil')") and tv.on() == "Movies", tv.on())
        check("no script errors", not tv.errors, tv.errors[:3])
        tv.close()

        print("In a browser that cannot play a converted film by itself")
        other = Remote(browser, query="?hlsjs=1")
        other.js(f"KT.play({matrix['id']}, {{resume: false}})"); other.wait(7000)
        v = other.video()
        check("the film is played through hls.js, fetched from the server only now",
              v and not v["paused"] and v["t"] > 1 and v["src"].startswith("blob:") and other.js("!!window.Hls"), v)
        other.js("document.querySelector('video').currentTime = 12"); other.wait(2500)
        check("moving through it works there too", 11 < other.video()["t"] < 20 and not other.video()["paused"], other.video())
        other.press("Backspace"); other.wait(900)
        check("and Back lets go of it", other.js("!document.querySelector('.player')"))
        check("no script errors", not other.errors, other.errors[:3])
        other.close()

        print("In Russian, on a 720p television")
        ru = Remote(browser, locale="ru-RU", size=(1280, 720))
        check("the pages follow the television's language", ru.on() == "Фильмы", ru.on())
        ru.wait(1600)
        edges = ru.js("""(function () { var bar = document.querySelector('.bar'); var a = bar.firstChild.getBoundingClientRect(), b = bar.lastChild.lastChild.getBoundingClientRect();
            return [Math.round(a.left), Math.round(window.innerWidth - b.right), bar.querySelector('.brand b').offsetWidth > 0 || bar.classList.contains('tighter')]; })()""")
        check("longer words still leave the bar its margins, and its name where there is room for it", edges[0] == edges[1] and edges[2], edges)
        check("a smaller screen keeps seven films to a line, inside the screen",
              ru.js("(function () { var t = document.querySelectorAll('.browse .tile'); return t[6].offsetTop === t[0].offsetTop && t[7].offsetTop > t[0].offsetTop && t[6].getBoundingClientRect().right <= window.innerWidth; })()"))
        ru.press("ArrowDown"); ru.press("ArrowRight", 6)
        check("the last film of a line is whole on the screen", ru.in_view())
        ru.shot("08-russian-720p")
        check("no script errors", not ru.errors, ru.errors[:3])
        ru.close()
        beyond_the_library(browser)
        browser.close()

    print(f"{checks - len(failures)} of {checks} checks passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
