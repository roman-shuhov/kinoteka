#!/usr/bin/env python3
"""Walks through the television pages (web/tv, served at /tv/) in Chrome with a remote's keys and checks what they do.

    scripts/make-test-library.sh /tmp/kinoteka-media
    python3 scripts/more-test-films.py /tmp/kinoteka-media        # three dozen more films, for a full grid
    kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --offline   # with those folders as its libraries
    python3 scripts/tv-walkthrough.py http://127.0.0.1:8321 [--shots DIR]

Nobody may have to sign in at home on that server. Needs Python's playwright and a Chrome that plays H.264 (set
CHROME to its path; /usr/bin/google-chrome otherwise). Not part of the automatic checks: those have no browser.
"""
import json, os, sys, urllib.parse, urllib.request
from playwright.sync_api import sync_playwright

BASE = sys.argv[1].rstrip("/") if len(sys.argv) > 1 else "http://127.0.0.1:8321"
SHOTS = sys.argv[sys.argv.index("--shots") + 1] if "--shots" in sys.argv else None
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")
URL = BASE + "/tv/"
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
        browser = p.chromium.launch(executable_path=CHROME, headless=True, args=["--autoplay-policy=no-user-gesture-required", "--disable-background-networking", "--disable-sync", "--no-first-run", "--disable-component-update"])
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
        check("and names the film and the place", any(o.startswith("Interstellar21:30") for o in tv.js("KT.map(document.querySelectorAll('.opt'), function (o) { return o.textContent; })")))
        tv.press("Backspace")

        print("Collections")
        tv.js("KT.focus.set(document.querySelector('.bar .tab.now'))")
        tv.press("ArrowRight", 2); tv.press("Enter"); tv.wait(900)
        groups = tv.js("KT.map(document.querySelectorAll('.group .fold b'), function (b) { return b.textContent; })")
        check("collections come by kind, the shows among them as a group of their own", groups == ["Series of films", "Shows", "Studios", "Directors", "Actors"], groups)
        shows = tv.js("KT.map(document.querySelectorAll('.group')[1].querySelectorAll('.tile .name'), function (n) { return n.textContent; })")
        check("each show stands there as a tile", sorted(shows) == ["Breaking Bad", "The Expanse"], shows)
        check("the Shows tab is there, between Movies and Collections, as the library has shows",
              tv.js("KT.map(document.querySelectorAll('.bar .tab'), function (t) { return t.textContent + (t.classList.contains('off') ? ' (off)' : ''); })") == ["Movies", "Shows", "Collections"])
        tv.press("ArrowDown"); tv.press("Enter"); tv.wait(300)
        check("a kind folds away", tv.js("document.querySelector('.group').classList.contains('folded')") and tv.js("document.querySelector('.group .grid').offsetHeight") == 0)
        tv.reload()
        check("and stays folded, on the Collections tab, when the app is opened again",
              tv.js("document.querySelector('.group') && document.querySelector('.group').classList.contains('folded')") and tv.on() == "Collections", tv.on())
        tv.shot("07-collections")
        tv.js("KT.store.set('folded', {}); KT.store.set('mode', 'movies'); KT.store.set('sorts', {})")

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
            return [Math.round(a.left), Math.round(window.innerWidth - b.right), bar.querySelector('.brand b').offsetWidth > 0]; })()""")
        check("longer words still leave the bar its margins, and its name", edges[0] == edges[1] and edges[2], edges)
        check("a smaller screen keeps seven films to a line, inside the screen",
              ru.js("(function () { var t = document.querySelectorAll('.browse .tile'); return t[6].offsetTop === t[0].offsetTop && t[7].offsetTop > t[0].offsetTop && t[6].getBoundingClientRect().right <= window.innerWidth; })()"))
        ru.press("ArrowDown"); ru.press("ArrowRight", 6)
        check("the last film of a line is whole on the screen", ru.in_view())
        ru.shot("08-russian-720p")
        check("no script errors", not ru.errors, ru.errors[:3])
        ru.close()
        browser.close()

    print(f"{checks - len(failures)} of {checks} checks passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
