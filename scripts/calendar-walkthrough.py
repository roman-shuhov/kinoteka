#!/usr/bin/env python3
"""Walks through the web client's release calendar in Chrome: films when it opens, shows at a press of the switch.

    python3 scripts/fake-tmdb.py --port 8398 &
    python3 scripts/fake-portal.py --port 8397 &        # optional: it prints the line to give the server
    KINOTEKA_TMDB_KEY=stand-in KINOTEKA_TMDB_API=http://127.0.0.1:8398/3 KINOTEKA_TMDB_IMG=http://127.0.0.1:8398/t/p \\
        kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321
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

    def of(self, name):
        self.page.locator(".cal-kinds button", has_text=name).click()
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
    with sync_playwright() as p:
        chrome = p.chromium.launch(executable_path=CHROME, headless=True, args=["--disable-background-networking", "--disable-sync", "--no-first-run", "--disable-component-update"])

        print("Films when it opens, shows at a press")
        c = Calendar(chrome)
        c.open()
        check("the calendar opens on films, with the switch beside its name", c.pressed() == [["Movies", "true"], ["Shows", "false"]], c.pressed())
        check("…counting films", "films" in c.center() and "show" not in c.center(), c.center())
        films = c.titles()
        check("…and listing the month's films, a film to pin among them",
              c.heads() == ["Coming out then"] and "The Long Way Round" in films and c.js("document.querySelectorAll('.cal-panel .pin-film').length") >= 1,
              [c.heads(), films])
        check("the filters speak of films", c.js("document.querySelector('.cal-country span').textContent") == "Released in"
              and "Director" in c.js("[...document.querySelectorAll('.cal-filters .pill-label')].map((x) => x.textContent)"),
              c.js("document.querySelector('.cal-filters').innerText"))
        c.shot("01-films")

        c.of("Shows")
        check("a press of Shows turns it to shows, and the address says so",
              c.pressed() == [["Movies", "false"], ["Shows", "true"]] and "kind=show" in c.js("location.hash"), [c.pressed(), c.js("location.hash")])
        check("the ring counts shows", "shows" in c.center() and "film" not in c.center()
              and "show" in (c.js("document.querySelector('.cal-ring .seg.on').getAttribute('aria-label')") or ""), c.center())
        shows = c.titles()
        check("the month lists the shows that start in it, and none is pinned",
              c.heads() == ["Starting then"] and "Harbour Lights" in shows and "The Long Way Round" not in shows
              and c.js("document.querySelectorAll('.cal-panel .pin-film').length") == 0
              and "start" in c.js("document.querySelector('.cal-panel .lede').textContent"), [c.heads(), shows, c.js("document.querySelector('.cal-panel .lede').textContent")])
        check("a show still to come says when it starts", "Starts" in c.card("Harbour Lights").locator(".badge").inner_text(), c.card("Harbour Lights").inner_text())
        check("the filters speak of shows: where they were made, and who created them",
              c.js("document.querySelector('.cal-country span').textContent") == "Made in"
              and c.js("document.querySelector('.cal-country select option').textContent") == "Anywhere"
              and "Creator" in c.js("[...document.querySelectorAll('.cal-filters .pill-label')].map((x) => x.textContent)"),
              c.js("document.querySelector('.cal-filters').innerText"))
        c.shot("02-shows")

        # A look at a show.
        c.card("Harbour Lights").click()
        c.page.wait_for_selector("dialog .facts", timeout=10000)
        c.page.wait_for_function("() => /Creator/.test(document.querySelector('dialog .facts').textContent)", timeout=10000)
        facts = c.js("Object.fromEntries([...document.querySelectorAll('dialog .facts > div')].map((d) => [d.querySelector('dt').textContent, d.querySelector('dd').textContent]))")
        check("a show opens in a window with what TMDB tells of a show",
              facts.get("Creator") == "Vera Holm" and facts.get("Seasons") == "2" and facts.get("Shown on") == "Northern" and facts.get("Rated") == "TV-14"
              and "Episode length" in facts and "Starts" in facts and "Director" not in facts and "Length" not in facts, facts)
        check("…and that TMDB lists no trailer of it, where it lists none",
              c.js("(document.querySelector('dialog .look-note') || {}).textContent") == "TMDB lists no trailer of this show yet.", c.js("(document.querySelector('dialog .look-note') || {}).textContent"))
        check("…and no Pin: a show is not pinned", c.js("document.querySelector('dialog footer .btn.primary:not([hidden])') === null")
              and c.js("[...document.querySelectorAll('dialog footer button')].filter((b) => !b.hidden).map((b) => b.textContent.trim())") == ["Close"],
              c.js("document.querySelector('dialog footer').innerText"))
        c.shot("03-a-show")
        c.page.locator("dialog footer button", has_text="Close").click()
        c.page.wait_for_timeout(300)

        # The address keeps it; a calendar opened afresh is of films.
        c.page.reload()
        c.page.wait_for_selector(".cal-kinds button", timeout=15000)
        c.settle()
        check("the page loaded again from its address is still of shows", c.pressed()[1] == ["Shows", "true"] and "Harbour Lights" in c.titles(), c.pressed())
        c.of("Movies")
        check("back to films at a press: the address no longer says shows, and films are listed",
              "kind=" not in c.js("location.hash") and "The Long Way Round" in c.titles() and c.heads() == ["Coming out then"], [c.js("location.hash"), c.titles()])
        c.open("#/calendar")
        check("opened afresh, the calendar is of films", c.pressed()[0] == ["Movies", "true"], c.pressed())
        # Zoomed all the way out: a decade is numbers only.
        c.open("#/calendar?kind=show&level=decades")
        check("the decades of shows give numbers, and say what to zoom in for",
              "shows" in c.center() and "see its shows" in c.js("document.querySelector('.cal-panel').innerText"), c.js("document.querySelector('.cal-panel').innerText")[:200])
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
            o.of("Shows")
            shows, series = marked()
            check("a show it has opens Online as the series it is there, though a film carries its number",
                  [f[0] for f in shows] == ["Тестовый сериал"] and series.get("kind") == "series" and shows[0][1] != films[0][1], [shows, series.get("kind")])
            check("…under a mark that says so", "Online" in o.js("document.querySelector('.cal-panel a.card.online').innerText"), o.js("document.querySelector('.cal-panel a.card.online').innerText"))
            o.shot("04-shows-online")
            o.of("Movies")
            again, _ = marked()
            check("and back at the films, the film is still the one marked", again == films, [again, films])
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
        check("the switch fits a phone's width, both words in sight", fits[0] >= 0 and fits[1] <= fits[2] and fits[3] <= fits[2]
              and r.js("[...document.querySelectorAll('.cal-kinds button span')].every((s) => s.getBoundingClientRect().width > 0)"), fits)
        r.shot("05-shows-ru-phone")
        check("no script errors", not r.errors, r.errors[:3])
        r.quit()
        chrome.close()

    print(f"{checks - len(failures)} of {checks} checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
