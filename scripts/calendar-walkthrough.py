#!/usr/bin/env python3
"""Walks through the web client's release calendar in Chrome: films when it first opens, its films and its shows a switch
each (one of them or both together), a show among films marked as one, and a show pinned like a film.

    python3 scripts/fake-tmdb.py --port 8398 &
    python3 scripts/fake-portal.py --port 8397 &        # optional: it prints the line to give the server
    KINOTEKA_TMDB_KEY=stand-in KINOTEKA_TMDB_API=http://127.0.0.1:8398/3 KINOTEKA_TMDB_IMG=http://127.0.0.1:8398/t/p \\
        kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --yt-dlp scripts/fake-ytdlp.py   # optional: trailers, made up
    curl -X PUT -H 'Content-Type: application/json' -d '{"line": "portal::[key:…]http://127.0.0.1:8397/api/v1/"}' \\
        http://127.0.0.1:8321/api/v1/portal/source      # optional: the calendar then marks what is Online
    python3 scripts/calendar-walkthrough.py http://127.0.0.1:8321 [--shots DIR]

The server must be able to ask its TMDB (not offline), and the home network has to be Open on it, as installed. The
titles it looks for are the stand-in's (scripts/fake-tmdb.py). Needs Python's playwright and a Chrome (set CHROME to
its path; /usr/bin/google-chrome otherwise). Not part of the automatic checks: those have no browser.
"""
import json, os, sys, urllib.request
from playwright.sync_api import sync_playwright

BASE = sys.argv[1].rstrip("/") if len(sys.argv) > 1 and not sys.argv[1].startswith("--") else "http://127.0.0.1:8321"
SHOTS = sys.argv[sys.argv.index("--shots") + 1] if "--shots" in sys.argv else None
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")
failures, checks = [], 0


def check(name, condition, detail=""):
    global checks
    checks += 1
    print(("  ok    " if condition else "  FAIL  ") + name + ("" if condition else "  " + str(detail)[:400]))
    if not condition:
        failures.append(name)


def api(path):
    with urllib.request.urlopen(BASE + "/api/v1" + path, timeout=20) as r:
        return json.loads(r.read())


class Calendar:
    def __init__(self, chrome, locale="en-US", width=1280, kept=None):
        self.ctx = chrome.new_context(viewport={"width": width, "height": 900}, locale=locale)
        if kept:
            self.ctx.add_init_script("(() => { const kept = %s; for (const k in kept) localStorage.setItem(k, kept[k]); })()" % json.dumps(kept))
        self.page = self.ctx.new_page()
        self.errors = []
        self.page.on("pageerror", lambda e: self.errors.append(str(e)))
        self.page.on("console", lambda m: self.errors.append(m.text) if m.type == "error" and "favicon" not in m.text else None)

    def open(self, hash_="#/calendar?level=year&at=2027&pick=2027-03"):
        self.page.goto(BASE + "/" + hash_)
        self.page.wait_for_selector(".cal-kinds button", timeout=15000)
        self.settle()

    def settle(self):
        """Waits until the ring is counted and the picked part is listed."""
        self.page.wait_for_function("""() => { const how = document.querySelector('.cal-center .how-many'); const panel = document.querySelector('.cal-panel');
            return how && !/…$/.test(how.textContent) && panel && !panel.querySelector('.loading') && !/…$/.test((panel.querySelector('.lede') || {}).textContent || ''); }""",
                                    timeout=15000)
        self.page.wait_for_timeout(250)

    def js(self, expression):
        return self.page.evaluate(expression)

    def pressed(self):
        return self.js("[...document.querySelectorAll('.cal-kinds button')].map((b) => [b.textContent.trim(), b.getAttribute('aria-pressed')])")

    def turn(self, name):
        """Presses the switch of the films, or of the shows."""
        self.page.locator(".cal-kinds button", has_text=name).click()
        self.page.wait_for_timeout(150)
        self.settle()

    def center(self):
        return self.js("document.querySelector('.cal-center .how-many').textContent")

    def heads(self):
        return self.js("[...document.querySelectorAll('.cal-panel h3')].map((x) => x.firstChild.textContent.trim())")

    def titles(self):
        return self.js("[...document.querySelectorAll('.cal-panel .card .title')].map((x) => x.textContent.trim())")

    def card(self, title):
        return self.page.locator(".cal-panel .card", has=self.page.locator(".title", has_text=title)).first

    def shot(self, name):
        if SHOTS:
            os.makedirs(SHOTS, exist_ok=True)
            self.page.screenshot(path=os.path.join(SHOTS, name + ".png"))

    def quit(self):
        self.ctx.close()


def main():
    asked = api("/calendar/counts?ranges=2027-03-01..2027-03-31")
    if (asked.get("counts") or [{}])[0].get("tmdb") is None:
        print("This server cannot ask TMDB (" + str(asked.get("tmdb_note")) + "): start it as the first lines say.")
        sys.exit(2)
    portal = api("/portal")
    online = bool(portal.get("set") and portal.get("watchable"))
    # Whether this server can bring a trailer down at all (scripts/fake-ytdlp.py stands in for yt-dlp).
    trailers = (api("/calendar/films/2027031").get("trailer") or {}).get("state") in ("queued", "running", "ready")
    # A pin an earlier, interrupted run left behind would be in this one's way.
    for left in [i for i in api("/items?kind=show&limit=200").get("items", []) if i.get("wanted") and i.get("title") == "Harbour Lights"]:
        urllib.request.urlopen(urllib.request.Request(BASE + f"/api/v1/calendar/wanted/{left['id']}", method="DELETE"), timeout=20).read()
    with sync_playwright() as p:
        chrome = p.chromium.launch(executable_path=CHROME, headless=True, args=["--disable-background-networking", "--disable-sync", "--no-first-run", "--disable-component-update"])

        print("Films when it first opens; its films and its shows each have a switch")
        c = Calendar(chrome)
        c.open()
        check("the calendar first opens on films, with the two switches beside its name", c.pressed() == [["Movies", "true"], ["Shows", "false"]], c.pressed())
        check("…counting films", "films" in c.center() and "show" not in c.center(), c.center())
        films = c.titles()
        check("…and listing the month's films, a film to pin among them, none of them marked",
              c.heads() == ["Coming out then"] and "The Long Way Round" in films and c.js("document.querySelectorAll('.cal-panel .pin-film').length") >= 1
              and c.js("document.querySelectorAll('.cal-panel .kind-mark').length") == 0, [c.heads(), films])
        check("the filters speak of films", c.js("document.querySelector('.cal-country span').textContent") == "Released in"
              and "Director" in c.js("[...document.querySelectorAll('.cal-filters .pill-label')].map((x) => x.textContent)"),
              c.js("document.querySelector('.cal-filters').innerText"))
        c.shot("01-films")

        # A trailer takes the server a few seconds: resting on a title asks for it before its window is opened.
        asked_for = []
        c.page.on("request", lambda r: asked_for.append((r.method, r.url.split("/api/v1", 1)[-1])) if "/api/v1/calendar/films/" in r.url else None)
        if trailers:
            c.card("Night Ferry").hover()
            c.page.wait_for_timeout(1100)
            rested = list(asked_for)
            c.page.mouse.move(4, 4)
            c.page.wait_for_timeout(500)
            left = asked_for[len(rested):]
            check("resting the pointer on a title asks for its trailer already, and moving on lets go of one that still waits its turn",
                  len(rested) == 1 and rested[0][0] == "GET" and "/trailer" not in rested[0][1]
                  and len(left) == 1 and left[0][0] == "DELETE" and left[0][1].split("?")[0].endswith("/trailer")
                  and left[0][1].split("/trailer")[0] == rested[0][1].split("?")[0], [rested, left])
            before = len(asked_for)
            c.card("The Long Way Round").hover()
            c.page.wait_for_timeout(1100)
            c.card("The Long Way Round").click()
            c.page.wait_for_selector("dialog .look-stage video", timeout=25000)
            played = c.js("""(() => { const v = document.querySelector('dialog .look-stage video'); const box = v.getBoundingClientRect();
                return { src: v.getAttribute('src') || '', controls: v.controls, wide: Math.round(box.width), inside: !!v.closest('dialog') }; })()""")
            since = asked_for[before:]
            check("its window plays the trailer right there once it is down, the one asked for while the pointer rested on it",
                  "/calendar/films/" in played["src"] and "/trailer" in played["src"] and played["controls"] and played["wide"] > 300 and played["inside"]
                  and since and since[0][0] == "GET" and not [1 for m, u in since if m == "DELETE"], [played, since])
            c.page.wait_for_function("() => { const v = document.querySelector('dialog .look-stage video'); return v && v.readyState >= 1 && v.duration > 1; }", timeout=15000)
            check("…with Pin beside it", c.js("[...document.querySelectorAll('dialog footer button')].filter((b) => !b.hidden).map((b) => b.textContent.trim())") == ["Close", "Pin"],
                  c.js("document.querySelector('dialog footer').innerText"))
            c.shot("01b-a-film-with-its-trailer")
            c.page.locator("dialog footer button", has_text="Close").click()
            c.page.wait_for_timeout(300)
        else:
            print("  (this server has no yt-dlp: trailers are not tried)")

        c.turn("Shows")
        check("a press of Shows turns the shows on beside the films, and the address says both",
              c.pressed() == [["Movies", "true"], ["Shows", "true"]] and "kind=all" in c.js("location.hash"), [c.pressed(), c.js("location.hash")])
        both_said = c.center()
        ring_said = c.js("document.querySelector('.cal-ring .seg.on').getAttribute('aria-label')") or ""
        check("the ring counts each: so many films, so many shows", "films" in both_said and "shows" in both_said
              and "films" in ring_said and "shows" in ring_said, [both_said, ring_said])
        mixed = c.titles()
        lede = c.js("document.querySelector('.cal-panel .lede').textContent")
        check("the month lists its films and its shows together, and says how many of each",
              c.heads() == ["Coming out then"] and "The Long Way Round" in mixed and "Harbour Lights" in mixed
              and "films come out" in lede and "shows start" in lede, [c.heads(), mixed, lede])
        marks = c.js("""[...document.querySelectorAll('.cal-panel .card')].map((card) => [card.querySelector('.title').textContent.trim(),
            (card.querySelector('.kind-mark') || {}).textContent || ''])""")
        check("each show carries a mark that says it is one, and no film does",
              dict(map(tuple, marks)).get("Harbour Lights") == "TV show" and dict(map(tuple, marks)).get("The Long Way Round") == ""
              and sorted({m for _, m in marks}) == ["", "TV show"], marks)
        seen = c.js("""(() => { const card = [...document.querySelectorAll('.cal-panel .card')].find((x) => x.querySelector('.kind-mark'));
            const mark = card.querySelector('.kind-mark').getBoundingClientRect(); const art = card.querySelector('.art').getBoundingClientRect();
            const pin = card.querySelector('.pin-film'); const p = pin ? pin.getBoundingClientRect() : null;
            return { inside: mark.left >= art.left && mark.right <= art.right && mark.top >= art.top && mark.width > 20 && mark.height > 8,
                     clear: !p || p.top >= mark.bottom - 1 || p.bottom <= mark.top + 1 }; })()""")
        check("the mark stands on the poster, and Pin is not over it", seen.get("inside") and seen.get("clear"), seen)
        check("a show may be pinned like a film: every title of the month offers Pin",
              c.js("document.querySelectorAll('.cal-panel .card.ghost .pin-film').length") == c.js("document.querySelectorAll('.cal-panel .card.ghost').length") >= 4
              and "shows" in c.card("Harbour Lights").locator(".pin-film").get_attribute("aria-label"),
              c.card("Harbour Lights").locator(".pin-film").get_attribute("aria-label"))
        check("the filters speak of both: a country, and a director who may have created shows",
              c.js("document.querySelector('.cal-country span').textContent") == "Country"
              and c.js("document.querySelector('.cal-country select option').textContent") == "Anywhere"
              and "Director" in c.js("[...document.querySelectorAll('.cal-filters .pill-label')].map((x) => x.textContent)"),
              c.js("document.querySelector('.cal-filters').innerText"))
        c.shot("02-films-and-shows")

        c.turn("Movies")
        check("a press of Movies turns the films off: shows alone, and the address says so",
              c.pressed() == [["Movies", "false"], ["Shows", "true"]] and "kind=show" in c.js("location.hash"), [c.pressed(), c.js("location.hash")])
        check("the ring counts shows", "shows" in c.center() and "film" not in c.center()
              and "show" in (c.js("document.querySelector('.cal-ring .seg.on').getAttribute('aria-label')") or ""), c.center())
        shows = c.titles()
        check("the month lists the shows that start in it, unmarked among themselves",
              c.heads() == ["Starting then"] and "Harbour Lights" in shows and "The Long Way Round" not in shows
              and c.js("document.querySelectorAll('.cal-panel .kind-mark').length") == 0
              and "start" in c.js("document.querySelector('.cal-panel .lede').textContent"), [c.heads(), shows, c.js("document.querySelector('.cal-panel .lede').textContent")])
        check("a show still to come says when it starts", "Starts" in c.card("Harbour Lights").locator(".badge").inner_text(), c.card("Harbour Lights").inner_text())
        check("the filters speak of shows: where they were made, and who created them",
              c.js("document.querySelector('.cal-country span').textContent") == "Made in"
              and c.js("document.querySelector('.cal-country select option').textContent") == "Anywhere"
              and "Creator" in c.js("[...document.querySelectorAll('.cal-filters .pill-label')].map((x) => x.textContent)"),
              c.js("document.querySelector('.cal-filters').innerText"))
        c.turn("Shows")
        check("the last switch on stays on: a press of it changes nothing", c.pressed() == [["Movies", "false"], ["Shows", "true"]] and "Harbour Lights" in c.titles(),
              [c.pressed(), c.titles()])
        c.shot("03-shows")

        # A look at a show, and Pin.
        c.card("Harbour Lights").click()
        c.page.wait_for_selector("dialog .facts", timeout=10000)
        c.page.wait_for_function("() => /Creator/.test(document.querySelector('dialog .facts').textContent)", timeout=10000)
        facts = c.js("Object.fromEntries([...document.querySelectorAll('dialog .facts > div')].map((d) => [d.querySelector('dt').textContent, d.querySelector('dd').textContent]))")
        check("a show opens in a window with what TMDB tells of a show",
              facts.get("Creator") == "Vera Holm" and facts.get("Seasons") == "2" and facts.get("Shown on") == "Northern" and facts.get("Rated") == "TV-14"
              and "Episode length" in facts and "Starts" in facts and "Director" not in facts and "Length" not in facts, facts)
        check("…and that TMDB lists no trailer of it, where it lists none",
              c.js("(document.querySelector('dialog .look-note') || {}).textContent") == "TMDB lists no trailer of this show yet.", c.js("(document.querySelector('dialog .look-note') || {}).textContent"))
        buttons = lambda: c.js("[...document.querySelectorAll('dialog footer button')].filter((b) => !b.hidden).map((b) => b.textContent.trim())")
        check("…and Pin, as a film has", buttons() == ["Close", "Pin"], buttons())
        c.shot("04-a-show")
        c.page.locator("dialog footer button", has_text="Pin").click()
        c.page.wait_for_function("() => { const l = document.querySelector('dialog .look-pinned'); return l && !l.hidden; }", timeout=20000)
        said = c.js("document.querySelector('dialog .look-pinned').textContent.trim()")
        check("pinned from its window, it is among the shows, a press from its page", said == "Pinned: it is among your shows now" and buttons() == ["Close", "Open its page"],
              [said, buttons()])
        c.page.locator("dialog footer button", has_text="Open its page").click()
        c.page.wait_for_selector(".hero.wanted .wanted-note", timeout=15000)
        note = c.js("document.querySelector('.wanted-note').innerText")
        page = c.js("document.querySelector('.hero').innerText")
        check("a pinned show's page says that only its trailers and extras are here, and when the show starts",
              "Only its trailers and extras are here" in note and "The show itself starts" in note and "is not in your library" in note
              and "Unpin" in note and "Starts" in page and "Harbour Lights" in c.js("document.querySelector('.hero h1').textContent"), [note, page[:300]])
        check("…with no episodes to list, and nothing to mark as watched",
              c.js("[...document.querySelectorAll('.section h2')].map((x) => x.textContent)").count("Episodes") == 0
              and c.js("document.querySelectorAll('.episodes .episode').length") == 0
              and not c.js("[...document.querySelectorAll('.hero .btn-row button')].some((b) => /watched/i.test(b.textContent + (b.title || '')))"),
              c.js("[...document.querySelectorAll('.hero .btn-row button')].map((b) => b.textContent.trim() || b.title)"))
        c.shot("05-a-pinned-show")
        pinned = api("/items?kind=show&limit=200")
        pin = [i for i in pinned.get("items", []) if i.get("wanted")]
        shows_library = next(l["id"] for l in api("/libraries")["libraries"] if l["kind"] == "shows")
        c.page.goto(BASE + f"/#/library/{shows_library}")
        c.page.wait_for_selector(".card.wanted", timeout=15000)
        c.page.wait_for_timeout(400)
        among = c.js("[...document.querySelectorAll('.card.wanted')].map((x) => x.innerText)")
        check("among the shows it stands greyed, saying that only trailers are here and when it starts",
              len(pin) == 1 and len(among) == 1 and "Harbour Lights" in among[0] and "Trailers only" in among[0] and "Starts" in among[0], [len(pin), among])
        c.shot("06-among-the-shows")
        c.open("#/calendar?kind=all&level=year&at=2027&pick=2027-03")
        card = c.card("Harbour Lights")
        check("on the calendar its card is the pinned show's: greyed, marked as a show, opening its page",
              "wanted" in (card.get_attribute("class") or "") and (card.get_attribute("href") or "") == f"#/item/{pin[0]['id']}"
              and "Trailers only" in card.inner_text() and "TV show" in card.inner_text(), [card.get_attribute("class"), card.get_attribute("href"), card.inner_text()])
        c.page.goto(BASE + f"/#/item/{pin[0]['id']}")
        c.page.wait_for_selector(".wanted-note button", timeout=15000)
        c.page.locator(".wanted-note button", has_text="Unpin").click()
        c.page.wait_for_function("() => !document.querySelector('.wanted-note')", timeout=15000)
        check("unpinned from its page, it is gone from the shows", not [i for i in api("/items?kind=show&limit=200").get("items", []) if i.get("wanted")])

        # What was chosen is kept in this browser; an address that says which is obeyed.
        c.open("#/calendar?kind=show&level=year&at=2027&pick=2027-03")
        c.page.reload()
        c.page.wait_for_selector(".cal-kinds button", timeout=15000)
        c.settle()
        check("the page loaded again from its address is still of shows", c.pressed() == [["Movies", "false"], ["Shows", "true"]] and "Harbour Lights" in c.titles(), c.pressed())
        c.turn("Movies")
        c.turn("Shows")
        check("films on and shows off again: the address no longer says a kind, and films are listed",
              c.pressed() == [["Movies", "true"], ["Shows", "false"]] and "kind=" not in c.js("location.hash") and "The Long Way Round" in c.titles()
              and c.heads() == ["Coming out then"], [c.pressed(), c.js("location.hash"), c.titles()])
        c.turn("Shows")
        c.open("#/calendar")
        check("opened afresh, the calendar is as it was left: films and shows together", c.pressed() == [["Movies", "true"], ["Shows", "true"]], c.pressed())
        c.open("#/calendar?kind=show&level=decades")
        check("an address that says shows is of shows, whatever was left: the decades give numbers, and say what to zoom in for",
              c.pressed() == [["Movies", "false"], ["Shows", "true"]] and "shows" in c.center()
              and "see its shows" in c.js("document.querySelector('.cal-panel').innerText"), c.js("document.querySelector('.cal-panel').innerText")[:200])
        c.open("#/calendar?kind=all&level=decades")
        check("…and of both, they say so", "see its films and shows" in c.js("document.querySelector('.cal-panel').innerText")
              and "films" in c.center() and "shows" in c.center(), [c.center(), c.js("document.querySelector('.cal-panel').innerText")[:200]])
        fits = c.js("""(() => { const ring = document.querySelector('.cal-ring svg').getBoundingClientRect(); const how = document.querySelector('.cal-center .how-many').getBoundingClientRect();
            const moves = document.querySelector('.cal-center .moves').getBoundingClientRect(); const when = document.querySelector('.cal-center .when').getBoundingClientRect();
            const r = ring.width * 176 / 600; const cx = ring.left + ring.width / 2; const cy = ring.top + ring.height / 2;
            const far = Math.max(...[[how.left, how.top], [how.right, how.top], [how.left, how.bottom], [how.right, how.bottom]].map(([x, y]) => Math.hypot(x - cx, y - cy)));
            return { far: Math.round(far), r: Math.round(r), over: how.bottom > moves.top + 1 || when.bottom > how.top + 1 }; })()""")
        check("the numbers of both still stand inside the ring, clear of the buttons under them", fits["far"] <= fits["r"] and not fits["over"], fits)
        c.shot("07-decades-of-both")
        check("no script errors", not c.errors, c.errors[:3])
        c.quit()

        if online:
            # The stand-in's provider has a film and a series that the stand-in's TMDB lists in every month, under one
            # number (TMDB counts films and shows apart). Its film is of 2024, and a film is told by its year too.
            print("What the provider's library has")
            o = Calendar(chrome)

            def marked():
                o.page.wait_for_selector(".cal-panel a.card.online", timeout=20000)
                o.page.wait_for_timeout(600)
                found = o.js("[...document.querySelectorAll('.cal-panel a.card.online')].map((a) => [a.querySelector('.title').textContent.trim(), a.getAttribute('href')])")
                return found, (api("/portal/item/" + found[0][1].rsplit("/", 1)[-1]) if found else {})

            o.open("#/calendar?level=year&at=2024&pick=2024-03")
            films, film = marked()
            check("a film the provider's library has opens Online, as the film it is there",
                  [f[0] for f in films] == ["Брат"] and films[0][1].startswith("#/online/item/") and film.get("kind") == "film", [films, film.get("kind")])
            o.turn("Shows")
            o.page.wait_for_function("() => document.querySelectorAll('.cal-panel a.card.online').length >= 2", timeout=20000)
            together, _ = marked()
            kinds_there = {title: api("/portal/item/" + href.rsplit("/", 1)[-1]).get("kind") for title, href in together}
            check("of films and shows together, each opens Online as what it is there: the film as the film, the show as the series, though they carry one number",
                  kinds_there == {"Брат": "film", "Тестовый сериал": "series"} and len({href for _, href in together}) == 2, [together, kinds_there])
            check("…the show under both marks: that it is a show, and that it is Online",
                  o.js("""(() => { const card = [...document.querySelectorAll('.cal-panel a.card.online')].find((a) => a.querySelector('.kind-mark'));
                      return card ? card.innerText : ''; })()""").count("Online") == 1
                  and o.js("document.querySelectorAll('.cal-panel a.card.online .kind-mark').length") == 1,
                  o.js("[...document.querySelectorAll('.cal-panel a.card.online')].map((a) => a.innerText)"))
            o.shot("08-both-online")
            o.turn("Movies")
            shows, series = marked()
            check("of shows alone, the show it has opens Online as the series it is there",
                  [f[0] for f in shows] == ["Тестовый сериал"] and series.get("kind") == "series" and shows[0][1] != films[0][1], [shows, series.get("kind")])
            check("…under a mark that says so", "Online" in o.js("document.querySelector('.cal-panel a.card.online').innerText"), o.js("document.querySelector('.cal-panel a.card.online').innerText"))
            o.turn("Movies")
            o.turn("Shows")
            again, _ = marked()
            check("and back at the films alone, the film is still the one marked", again == films, [again, films])
            check("no script errors", not o.errors, o.errors[:3])
            o.quit()
        else:
            print("  (no provider's library on this server: what is Online is not tried)")

        print("In Russian, and on a phone's width")
        r = Calendar(chrome, locale="ru-RU", width=390, kept={"language": "ru"})
        r.open("#/calendar?kind=show&level=year&at=2027&pick=2027-03")
        said = r.js("document.querySelector('.calendar-page').innerText")
        check("the calendar of shows is said in Russian", r.pressed() == [["Фильмы", "false"], ["Сериалы", "true"]] and "сериал" in r.center()
              and "Выходят в это время" in said and "Страна производства" in said, [r.pressed(), r.center(), said[:300]])
        fits = r.js("(() => { const k = document.querySelector('.cal-kinds').getBoundingClientRect(); return [Math.round(k.left), Math.round(k.right), innerWidth, document.documentElement.scrollWidth]; })()")
        check("the switches fit a phone's width, both words in sight", fits[0] >= 0 and fits[1] <= fits[2] and fits[3] <= fits[2]
              and r.js("[...document.querySelectorAll('.cal-kinds button span')].every((s) => s.getBoundingClientRect().width > 0)"), fits)
        r.shot("09-shows-ru-phone")
        r.turn("Фильмы")
        said = r.js("document.querySelector('.calendar-page').innerText")
        marks = r.js("[...document.querySelectorAll('.cal-panel .kind-mark')].map((x) => x.textContent.trim())")
        wide = r.js("[innerWidth, document.documentElement.scrollWidth]")
        inside = r.js("""[...document.querySelectorAll('.cal-panel .kind-mark')].every((m) => { const a = m.closest('.art').getBoundingClientRect(); const b = m.getBoundingClientRect();
            return b.left >= a.left && b.right <= a.right; })""")
        check("…and of both: a number for the films and one for the shows, the shows marked, nothing wider than the phone",
              r.pressed() == [["Фильмы", "true"], ["Сериалы", "true"]] and "фильм" in r.center() and "сериал" in r.center()
              and marks and set(marks) == {"Сериал"} and "Страна" in said and wide[1] <= wide[0] and inside, [r.pressed(), r.center(), marks, wide, inside])
        r.shot("10-both-ru-phone")
        check("no script errors", not r.errors, r.errors[:3])
        r.quit()
        chrome.close()

    print(f"{checks - len(failures)} of {checks} checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
