#!/usr/bin/env python3
"""Walks through the web client's settings for one device (Settings, This device) in Chrome, and checks that its
player starts a film as they ask, and that its bar shows the tabs the device asks for and opens on the one it names.
Then the lines of a page: the tabs beside the name and a page's buttons beside its title where they fit, the tab a
title's page lights, and a title taken out of "Continue watching" and put back.

    scripts/make-test-library.sh /tmp/kinoteka-media
    python3 scripts/more-test-films.py /tmp/kinoteka-media
    kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --offline   # with those folders as its libraries
    python3 scripts/web-walkthrough.py http://127.0.0.1:8321

The home network has to be Open on that server, as installed. Needs Python's playwright and a Chrome that plays
H.264 (set CHROME to its path; /usr/bin/google-chrome otherwise). Not part of the automatic checks: those have no
browser. The rules themselves are checked without one by scripts/web-checks.mjs.
"""
import json, os, sys, time, urllib.parse, urllib.request
from playwright.sync_api import sync_playwright

BASE = sys.argv[1].rstrip("/") if len(sys.argv) > 1 else "http://127.0.0.1:8321"
CHROME = os.environ.get("CHROME", "/usr/bin/google-chrome")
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


class Browser:
    """One browser: the page, and what it asked the server when a film started."""

    def __init__(self, chrome, locale="en-US", app=False, kept=None):
        self.ctx = chrome.new_context(viewport={"width": 1280, "height": 900}, locale=locale)
        if kept:
            # What this device was set to before the page opens.
            self.ctx.add_init_script("(() => { const kept = %s; for (const k in kept) localStorage.setItem(k, kept[k]); })()" % json.dumps(kept))
        if app:
            # A stand-in for the app around the page that plays films on a screen of its own (Kinoteka for Meta Quest).
            self.ctx.add_init_script("""window.__handed = []; window.KinotekaApp = { platform: () => 'quest', name: () => 'Kinoteka', version: () => '0', chooseServer() {},
                cinemaCaps: () => JSON.stringify({ containers: ['mp4', 'mkv'], video: ['h264', 'hevc'], audio: ['aac', 'ac3', 'eac3'], ten_bit: true, hdr: false }),
                cinema: (json) => { window.__handed.push(JSON.parse(json)); return true; } };""")
        self.page = self.ctx.new_page()
        self.errors, self.asked = [], []
        self.page.on("pageerror", lambda e: self.errors.append(str(e)))
        self.page.on("console", lambda m: self.errors.append(m.text) if m.type == "error" and "favicon" not in m.text else None)
        self.page.on("request", self.note)
        self.open("#/settings")

    def note(self, request):
        if request.method == "POST" and request.url.endswith("/playback"):
            try:
                self.asked.append({"file": int(request.url.split("/files/")[1].split("/")[0]), **(request.post_data_json or {})})
            except Exception:
                pass

    def open(self, hash_):
        self.page.goto(BASE + "/" + hash_)
        self.page.wait_for_selector("section h2", timeout=15000)
        self.wait(400)

    def wait(self, ms):
        self.page.wait_for_timeout(ms)

    def js(self, expression, arg=None):
        return self.page.evaluate(expression, arg) if arg is not None else self.page.evaluate(expression)

    def device(self):
        """The section of Settings that is this device's."""
        return self.page.locator("section", has=self.page.locator("h2", has_text="This device")).first

    def field(self, label):
        return self.device().locator("label.field", has=self.page.locator("span", has_text=label)).first

    def pick(self, label, words, name):
        """Chooses from one of the lists with a search: opens it, types, and takes what is left on top."""
        f = self.field(label)
        f.locator(".spick-now").click()
        f.locator(".spick-search").fill(words)
        self.wait(150)
        top = f.locator(".spick-list button").first.inner_text().split("\n")[0]
        self.page.keyboard.press("Enter")
        self.wait(250)
        return top == name

    def shown(self, label):
        """What a list with a search, or a select, shows as chosen."""
        f = self.field(label)
        if f.locator(".spick-now").count():
            return f.locator(".spick-now").inner_text().strip()
        return f.locator("select").evaluate("s => s.options[s.selectedIndex].textContent")

    def play(self, item, wait=6000):
        """Starts a title in the page's own player, from its beginning; what was asked of the server for it."""
        self.asked.clear()
        self.js("(id) => import('/js/player.js').then((m) => { m.playItem({ id }, { start: 0 }); })", item)
        self.wait(wait)
        return self.asked[-1] if self.asked else None

    def film(self):
        return self.js("""(() => { const v = document.querySelector('.player video'); if (!v) return null;
            return { t: v.currentTime, paused: v.paused, height: v.videoHeight,
                     texts: [...v.querySelectorAll('track')].filter((x) => x.track.mode === 'showing').map((x) => x.dataset.id) }; })()""")

    def close(self):
        self.page.keyboard.press("Escape")
        self.wait(700)
        return self.js("!document.querySelector('.player')")

    def menu(self, column, name):
        """Takes a choice from the player's menu (Audio, Subtitles, Quality) by its first words."""
        self.page.mouse.move(640, 450)
        self.page.locator(".player button[aria-label='Audio, subtitles and quality']").click()
        self.wait(250)
        item = self.page.locator(f".player .menu [data-section={column}] button", has_text=name).first
        found = item.count() > 0
        if found:
            item.click()
        self.wait(300)
        return found

    def to_the_end(self):
        self.js("(() => { const v = document.querySelector('.player video'); v.currentTime = Math.max(0, v.duration - 1.5); })()")
        self.wait(5000)

    def quit(self):
        self.ctx.close()


def the_tabs(chrome):
    """The bar's tabs on this device: each switched off and on, and the tab the client opens on."""
    print("The tabs of this device")
    c = Browser(chrome)
    part = lambda: c.device().locator(".device-tabs")
    bar = lambda: [x.strip() for x in c.page.locator("#tabs a").all_inner_texts()]
    lit = lambda: [x.strip() for x in c.page.locator("#tabs a[aria-current]").all_inner_texts()]
    names = lambda: [x.strip() for x in part().locator(".list li .main b").all_inner_texts()]
    on = lambda: {n: part().locator(f"input[aria-label='{n}']").is_checked() for n in names()}
    offered = lambda: part().locator("select").evaluate("s => [...s.options].map((o) => o.textContent)")
    chosen = lambda: part().locator("select").evaluate("s => s.options[s.selectedIndex].textContent")
    kept = lambda key: c.js("(k) => localStorage.getItem(k)", key)

    def turn(name, to):
        box = part().locator(f"input[aria-label='{name}']")
        box.check() if to else box.uncheck()
        c.wait(250)

    def opened(hash_=""):
        """The client opened at an address: where it is then, and what it shows."""
        c.page.goto("about:blank")
        c.page.goto(BASE + "/" + hash_)
        c.page.wait_for_selector("#tabs a", timeout=15000)
        c.wait(900)
        return c.js("location.hash")

    every = bar()
    shows_key = c.js("""(() => { const a = [...document.querySelectorAll('#tabs a')].find((x) => x.getAttribute('href').startsWith('#/library/')); return a ? a.getAttribute('href') : null; })()""")
    check("the bar has the films, the shows, the collections and the calendar",
          every[0] == "Movies" and "Collections" in every and "Release calendar" in every and shows_key is not None and len(every) >= 4, [every, shows_key])
    shows = [x.strip() for x in c.page.locator(f"#tabs a[href='{shows_key}']").all_inner_texts()][0] if shows_key else ""
    check("untouched, each of them has a switch that is on, in the bar's order", names() == every and all(on().values()), [names(), on()])
    check("and the client opens on the first tab", chosen() == "The first tab" and offered() == ["The first tab", "Where it was left"] + every, [chosen(), offered()])
    check("opened by itself it shows the films, as it always did", opened() in ("", "#/") and lit() == ["Movies"], [c.js("location.hash"), lit()])
    c.open("#/settings")
    c.page.set_viewport_size({"width": 390, "height": 844}); c.wait(400)
    check("at a phone's width Settings are no wider than the screen",
          c.js("document.documentElement.scrollWidth <= document.documentElement.clientWidth"), c.js("[document.documentElement.scrollWidth, document.documentElement.clientWidth]"))
    c.page.set_viewport_size({"width": 1280, "height": 900}); c.wait(300)

    turn("Release calendar", False)
    check("a tab switched off leaves the bar at once", bar() == [n for n in every if n != "Release calendar"] and kept("tabs-hidden") == "calendar", [bar(), kept("tabs-hidden")])
    check("and is no longer among the tabs to open on", "Release calendar" not in offered(), offered())
    check("its page still opens by its address, no tab lit", opened("#/calendar") == "#/calendar" and lit() == [] and c.page.locator(".cal-kinds, .cal-ring, .calendar").count() > 0, [c.js("location.hash"), lit()])
    c.open("#/settings")
    check("after a reload the switch says what was chosen", on().get("Release calendar") is False and bar() == [n for n in every if n != "Release calendar"], [on(), bar()])

    for name in every:
        if name not in ("Movies", "Release calendar"):
            turn(name, False)
    last = part().locator("input[aria-label='Movies']")
    check("the last one in sight stays: its switch waits for another", bar() == ["Movies"] and last.is_checked() and last.is_disabled(), [bar(), on()])
    turn("Collections", True)
    check("which it does once one is back", bar() == ["Movies", "Collections"] and not last.is_disabled(), [bar(), last.is_disabled()])

    part().locator("select").select_option(label="Collections"); c.wait(250)
    check("a tab to open on is kept", kept("tabs-first") == "collections" and chosen() == "Collections", [kept("tabs-first"), chosen()])
    check("opened by itself, the client shows that tab", opened() == "#/collections" and lit() == ["Collections"] and c.page.locator("h1", has_text="Collections").count() == 1,
          [c.js("location.hash"), lit()])
    check("the start page's own address counts as opened by itself", opened("#/") == "#/collections" and lit() == ["Collections"], [c.js("location.hash"), lit()])
    c.page.go_back(); c.wait(400)
    check("Back does not land on an empty address in between", c.js("location.href") == "about:blank", c.js("location.href"))
    check("an address that names a page opens that page", opened("#/settings") == "#/settings" and c.page.locator("h1", has_text="Settings").count() == 1, c.js("location.hash"))
    check("and so does a search, which is the start page narrowed", opened("#/?q=matrix").startswith("#/?q=matrix") and lit() == ["Movies"], [c.js("location.hash"), lit()])
    c.open("#/settings")
    c.page.locator("#tabs a", has_text="Movies").click(); c.wait(700)
    check("the films are still a press away", c.js("location.hash") == "#/" and lit() == ["Movies"], [c.js("location.hash"), lit()])
    c.open("#/settings")

    turn("Collections", False)
    check("the tab to open on, hidden since, stays named", chosen() == "Collections" and kept("tabs-first") == "collections" and bar() == ["Movies"], [chosen(), bar()])
    check("and the client opens on the first tab meanwhile", opened() in ("", "#/") and lit() == ["Movies"], [c.js("location.hash"), lit()])
    c.open("#/settings")

    turn(shows, True)
    part().locator("select").select_option(label="Where it was left"); c.wait(250)
    c.page.locator("#tabs a", has_text=shows).click(); c.wait(900)
    check("the tab in use is kept as the one it was left on", kept("tabs-last") == shows_key[2:] and kept("tabs-first") == "last", [kept("tabs-last"), kept("tabs-first")])
    c.page.locator("#settings-link").click(); c.wait(900)
    check("Settings leave that as it was", kept("tabs-last") == shows_key[2:] and lit() == [], [kept("tabs-last"), lit()])
    check("opened by itself, the client shows the tab it was left on", opened() == shows_key and lit() == [shows], [c.js("location.hash"), lit()])
    c.open("#/settings")
    turn(shows, False)
    check("left on a tab hidden since, it opens on the first", opened() in ("", "#/") and lit() == ["Movies"], [c.js("location.hash"), lit()])
    c.open("#/settings")

    for name in every:
        turn(name, True)
    part().locator("select").select_option(label="The first tab"); c.wait(250)
    check("everything on again and the first tab to open on: nothing of it is left in storage but where it was left",
          bar() == every and kept("tabs-hidden") is None and kept("tabs-first") is None, [bar(), kept("tabs-hidden"), kept("tabs-first")])
    check("no script errors", not c.errors, c.errors[:3])
    c.quit()

    r = Browser(chrome, kept={"ui.language.device": "ru", "tabs-hidden": "collections"})
    tabs = r.page.locator(".device-tabs")
    said = [tabs.locator("h3").inner_text().strip(), tabs.locator("p.hint").inner_text().strip(), tabs.locator("label.field > span").first.inner_text().strip()]
    check("in Russian the part is in Russian", said == ["Вкладки", "Выключенные вкладки скрыты только на этом устройстве.", "Открывать на"], said)
    check("with the choices and the tabs' own names",
          tabs.locator("select").evaluate("s => [...s.options].map((o) => o.textContent).slice(0, 3)") == ["Первая вкладка", "Там, где остановились", "Фильмы"],
          tabs.locator("select").evaluate("s => [...s.options].map((o) => o.textContent)"))
    check("what was kept before the page opened is what it shows", not tabs.locator("input[aria-label='Коллекции']").is_checked()
          and "Коллекции" not in [x.strip() for x in r.page.locator("#tabs a").all_inner_texts()], [x.strip() for x in r.page.locator("#tabs a").all_inner_texts()])
    check("no script errors", not r.errors, r.errors[:3])
    r.quit()


def the_lines(chrome):
    """The header and a page's title line on a wide window and a narrow one, the tab a title lights, and the corner
    button of "Continue watching"."""
    print("The lines of a page, and Continue watching")
    films = api("GET", "/items?kind=movie&sort=title&limit=4")["items"][:4]
    for n, it in enumerate(films):   # four begun, a second apart: more than the row shows, in a known order
        api("DELETE", f"/items/{it['id']}/played")
        api("POST", f"/items/{it['id']}/progress", {"position": 1500 + n * 60, "duration": 6000})
        time.sleep(1.05)
    row = lambda: [i["title"] for i in api("GET", "/home")["resume"] if i["kind"] == "movie" and i["state"]["position"] >= 1200][:3]
    ctx = chrome.new_context(viewport={"width": 1440, "height": 900}, locale="en-US")
    page = ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))

    def go(address, wait="#main .page"):
        page.goto(BASE + "/" + address)
        page.wait_for_selector(wait, timeout=15000)
        page.wait_for_timeout(700)

    one_line = "() => document.querySelector('.top').classList.contains('one-line')"
    head_line = "() => document.querySelector('.page-head').classList.contains('one-line')"
    lit = "() => [...document.querySelectorAll('#tabs a[aria-current]')].map((a) => a.textContent.trim())"
    # Whether the tabs begin above the name's foot, and the order's buttons above the title's.
    beside = """() => { const r = (s) => document.querySelector(s).getBoundingClientRect();
        return [r('#tabs').top < r('.wordmark').bottom, r('.filters').top < r('.page-head h1').bottom]; }"""
    try:
        go("#/")
        check("on a wide window the tabs stand beside the name, and the order and the genres beside the page's title",
              page.evaluate(one_line) and page.evaluate(head_line) and page.evaluate(beside) == [True, True], page.evaluate(beside))
        check("nothing is wider than the window", page.evaluate("() => document.documentElement.scrollWidth <= innerWidth"))
        page.click(".pill.genres"); page.wait_for_timeout(300)
        box = page.evaluate("""() => { const b = (s) => { const r = document.querySelector(s).getBoundingClientRect(); return [r.top, r.bottom]; };
            return { head: b('.page-head'), list: b('.genre-list'), grid: b('.grid') }; }""")
        check("the genres open between the title's line and the films", box["head"][1] <= box["list"][0] and box["list"][1] <= box["grid"][0], box)
        page.click(".pill.genres"); page.wait_for_timeout(200)

        # The row: folded away until opened, then a small button in each card's corner under the pointer.
        page.click(".resume-strip .fold"); page.wait_for_timeout(300)
        cards = page.locator(".resume-strip .card-wrap")
        titles = lambda: [t.inner_text() for t in page.locator(".resume-strip .card-wrap .title").all()]
        before = row()
        check("the row shows the three begun last, each with its button", titles() == before and page.locator(".resume-strip .card-x").count() == 3, [titles(), before])
        opacity = "() => getComputedStyle(document.querySelector('.resume-strip .card-x')).opacity"
        hidden = page.evaluate(opacity)
        cards.first.hover(); page.wait_for_timeout(350)
        check("the button is out of sight until the pointer is on its card", hidden == "0" and page.evaluate(opacity) == "1", [hidden, page.evaluate(opacity)])
        cards.first.locator(".card-x").click()
        page.wait_for_selector(".toast.act", timeout=5000); page.wait_for_timeout(500)
        gone = find(before[0])
        check("a press takes the title out: the next one begun comes up, and the server keeps its place",
              titles() == row() and before[0] not in titles() and len(titles()) == 3 and gone["state"].get("aside") is True and gone["state"]["position"] >= 1200,
              [titles(), gone["state"]])
        check("the row stays open", page.evaluate("() => !document.querySelector('.resume-strip .scroller').hidden"))
        page.click(".toast.act button"); page.wait_for_timeout(700)
        check("Undo puts it back where it was", titles() == before and "aside" not in find(before[0])["state"], titles())

        go(f"#/item/{films[0]['id']}", "#main .hero, #main .page")
        check("a film's page lights the tab of its films", page.evaluate(lit) == ["Movies"], page.evaluate(lit))

        # A phone's width: narrower than a name, its tabs and a search field take side by side, whatever the server
        # has, and than a title with its buttons (which are pictures alone there).
        page.set_viewport_size({"width": 390, "height": 800})
        go("#/")
        check("on a phone's width the tabs stand under the name and the buttons under the title, as before",
              not page.evaluate(one_line) and not page.evaluate(head_line) and page.evaluate(beside) == [False, False], page.evaluate(beside))
        check("no script errors", not errors, errors[:3])
    finally:
        ctx.close()
        for it in films:
            api("DELETE", f"/items/{it['id']}/aside")
            api("DELETE", f"/items/{it['id']}/played")


def main():
    matrix, bunny, twice = find("The Matrix"), find("Big Buck Bunny"), find("The Matrix Reloaded")
    show = api("GET", "/items?kind=show&q=Breaking")["items"][0]
    episodes = sorted(api("GET", f"/items?root={show['id']}&kind=episode&limit=50")["items"], key=lambda e: (e["season"], e["index"]))
    special, pilot = episodes[0], episodes[1]
    files = {f["video"]["height"]: f["id"] for f in api("GET", f"/items/{twice['id']}")["files"]}

    def forget(*items):
        for it in items:
            api("POST", f"/items/{it['id']}/progress", {"position": 0, "duration": it["duration"], "event": "stop"})
            api("DELETE", f"/items/{it['id']}/played")

    with sync_playwright() as p:
        chrome = p.chromium.launch(executable_path=CHROME, headless=True, args=["--autoplay-policy=no-user-gesture-required"])
        b = Browser(chrome)

        print("This device, as it starts")
        check("the device's settings are there, each as the player was before them",
              [b.shown("Menus on this device"), b.shown("Audio"), b.shown("Subtitles"), b.shown("Quality")] == ["As the server says", "The film’s own", "Off", "Automatic"],
              [b.shown("Menus on this device"), b.shown("Audio"), b.shown("Subtitles"), b.shown("Quality")])
        check("the lists with a search are as wide as their fields",
              b.js("[...document.querySelectorAll('.spick')].filter((el) => el.offsetWidth > 0).every((el) => el.offsetWidth > 150 && el.querySelector('.spick-now').offsetWidth > 0.9 * el.offsetWidth)"))
        check("subtitles off: their language is not asked for", not b.field("Subtitle language").is_visible())
        check("the next episode follows by itself until switched off", b.device().locator("input[aria-label='Next episode by itself']").is_checked())
        asked = b.play(matrix["id"])
        film = b.film()
        check("untouched, a film starts with its own sound, no subtitles, as it is",
              asked is not None and asked.get("audio") is None and asked.get("quality") == "auto" and film and film["texts"] == [] and film["height"] == 360, [asked, film])
        check("and plays", film and not film["paused"] and film["t"] > 1, film)
        check("Escape closes it", b.close())

        print("The sound")
        check("a language is found by typing its name", b.pick("Audio", "russ", "Russian") and b.shown("Audio") == "Russian", b.shown("Audio"))
        asked = b.play(matrix["id"])
        check("a film that has it starts in it", asked and asked.get("audio") == 1, asked)
        b.close()
        asked = b.play(bunny["id"])
        check("a film that lacks it starts with its own", asked and asked.get("audio") is None, asked)
        b.close()
        check("the film's own can be asked for again", b.pick("Audio", "film", "The film’s own") and b.js("localStorage.getItem('start-sound')") is None)

        print("Subtitles")
        b.device().locator("select[aria-label=Subtitles]").select_option("always"); b.wait(200)
        check("a rule has a language, the menus' to begin with", b.field("Subtitle language").is_visible() and b.shown("Subtitle language") == "Same as the menus", b.shown("Subtitle language"))
        b.play(matrix["id"])
        check("always, in English: the film's English subtitles", b.film() and b.film()["texts"] == ["e3"], b.film())
        b.close()
        check("their language can be another", b.pick("Subtitle language", "russian", "Russian"))
        b.play(matrix["id"])
        check("always, in Russian: the Russian ones", b.film() and b.film()["texts"] == ["s0"], b.film())
        check("switched off in the player", b.menu("subtitles", "Off") and b.film()["texts"] == [], b.film())
        check("they stay off when the sound is changed there", b.menu("audio", "Russian") and (b.wait(5000) or True) and b.film()["texts"] == [] and b.asked[-1].get("audio") == 1,
              [b.film(), b.asked[-1] if b.asked else None])
        b.close()
        b.device().locator("select[aria-label=Subtitles]").select_option("foreign"); b.wait(200)
        b.play(matrix["id"])
        check("only for a foreign sound: English sound for someone who reads Russian has them", b.film() and b.film()["texts"] == ["s0"], b.film())
        check("and they go when the sound is changed to Russian", b.menu("audio", "Russian") and (b.wait(5000) or True) and b.film()["texts"] == [], b.film())
        b.close()
        b.device().locator("select[aria-label=Subtitles]").select_option("forced"); b.wait(200)
        b.play(matrix["id"])
        check("only forced ones: a film without any has none", b.film() and b.film()["texts"] == [], b.film())
        b.close()

        print("The next episode")
        b.device().locator("select[aria-label=Subtitles]").select_option("always"); b.wait(200)
        b.pick("Subtitle language", "english", "English")
        forget(special, pilot)
        b.play(special["id"], 5000)
        check("an episode without subtitles has none", b.film() and b.film()["texts"] == [], b.film())
        b.to_the_end()
        title = b.js("document.querySelector('.player .p-top b') ? document.querySelector('.player .p-top b').textContent : (document.querySelector('.player b') || {}).textContent")
        check("at its end the next one starts by itself, with the subtitles Settings ask for",
              b.film() and b.film()["texts"] == ["s0"] and b.asked[-1]["file"] != b.asked[0]["file"] and title == pilot["title"], [b.film(), title, b.asked])
        b.close()
        forget(special, pilot)
        b.device().locator("input[aria-label='Next episode by itself']").uncheck(); b.wait(200)
        b.play(special["id"], 5000)
        b.to_the_end()
        check("switched off, the player closes at an episode's end", b.js("!document.querySelector('.player')") and len(b.asked) == 1, b.asked)
        b.device().locator("input[aria-label='Next episode by itself']").check(); b.wait(200)
        forget(special, pilot)
        b.device().locator("select[aria-label=Subtitles]").select_option("off"); b.wait(200)

        print("The picture")
        asked = b.play(bunny["id"])
        check("automatic: a 720p film as it is", asked and asked.get("quality") == "auto" and b.film()["height"] == 720, [asked, b.film()])
        b.close()
        b.device().locator("select[aria-label=Quality]").select_option("480"); b.wait(200)
        asked = b.play(bunny["id"], 9000)
        check("480p asked for: the server makes it smaller", asked and asked.get("quality") == "480" and b.film()["height"] == 480, [asked, b.film()])
        check("another picture taken in the player", b.menu("quality", "720p") and (b.wait(7000) or True) and b.film()["height"] == 720 and b.asked[-1].get("quality") == "720", [b.film(), b.asked[-1]])
        b.close()
        check("is for that film: Settings stay as set", b.shown("Quality") == "480p", b.shown("Quality"))
        asked = b.play(twice["id"])
        check("a film kept in two sizes plays from the one that fits, untouched", asked and asked["file"] == files[360] and asked.get("quality") == "auto" and b.film()["height"] == 360, [asked, files, b.film()])
        b.close()
        asked = b.play(matrix["id"])
        check("a film no larger than asked comes as it is", asked and asked.get("quality") == "auto" and b.film()["height"] == 360, [asked, b.film()])
        b.close()
        b.device().locator("select[aria-label=Quality]").select_option("auto"); b.wait(200)
        asked = b.play(twice["id"])
        check("automatic again: the larger of the two sizes", asked and asked["file"] == files[720] and b.film()["height"] == 720, [asked, b.film()])
        b.close()
        forget(matrix, bunny, twice)

        print("The menus")
        check("the menus can be in another language on this device alone", b.pick("Menus on this device", "русск", "Русский"))
        b.page.wait_for_selector("section h2", timeout=15000); b.wait(600)
        check("the page is drawn again in it", b.js("document.documentElement.lang") == "ru" and b.page.locator("h2", has_text="Это устройство").count() == 1, b.js("document.documentElement.lang"))
        check("the server's own setting is as it was", api("GET", "/settings").get("ui.language") in (None, "", "auto"), api("GET", "/settings").get("ui.language"))
        device = b.page.locator("section", has=b.page.locator("h2", has_text="Это устройство")).first
        said = [x.strip() for x in device.locator("label.field > span:first-child").all_inner_texts()]
        check("with its words in that language", said[:3] == ["Меню на этом устройстве", "Звук", "Качество"], said)
        f = device.locator("label.field").first
        f.locator(".spick-now").click(); f.locator(".spick-search").fill("сервер"); b.wait(150); b.page.keyboard.press("Enter")
        b.page.wait_for_selector("section h2", timeout=15000); b.wait(600)
        check("and follows the server again when asked to", b.js("document.documentElement.lang") == "en" and b.js("localStorage.getItem('ui.language.device')") is None, b.js("document.documentElement.lang"))
        check("nothing of this left the browser: every choice is in its storage, at the start again",
              sorted(k for k in json.loads(b.js("JSON.stringify(Object.keys(localStorage))")) if k.startswith("start-") or k == "next-episode") == ["start-subtitle-language"],
              b.js("JSON.stringify(Object.fromEntries(Object.entries(localStorage)))"))
        check("no script errors", not b.errors, b.errors[:3])
        b.quit()

        the_tabs(chrome)
        the_lines(chrome)

        print("On an app's own screen (Kinoteka for Meta Quest)")
        a = Browser(chrome, app=True, kept={"start-sound": "ru", "start-subtitles": "always", "start-subtitle-language": "ru", "start-quality": "480"})
        asked = a.play(matrix["id"], 2500)
        handed = a.js("window.__handed")
        check("the page asks the server for the sound this device wants, with the app's word on what it plays",
              asked and asked.get("audio") == 1 and asked.get("quality") == "auto" and "mkv" in asked["caps"]["containers"], asked)
        check("and hands the film over with that sound, the subtitles to begin with, and the same question to ask again",
              len(handed) == 1 and handed[0]["info"]["audio_selected"] == 1 and handed[0]["text"] == "s0" and handed[0]["again"]["body"].get("audio") == 1
              and handed[0]["again"]["body"].get("force_transcode") is True, str(handed)[:300])
        check("no player opens in the page", a.js("!document.querySelector('.player')"))
        a.js("window.KinotekaCinema.closed(JSON.stringify({ item: %d, ended: false }))" % matrix["id"]); a.wait(500)
        asked = a.play(bunny["id"], 3000)
        handed = a.js("window.__handed")
        check("a larger film is asked for in the picture this device wants", asked and asked.get("quality") == "480" and handed[-1]["info"]["method"] == "hls" and handed[-1]["text"] is None,
              [asked, handed[-1]["info"].get("method"), handed[-1].get("text")])
        a.js("window.KinotekaCinema.closed(JSON.stringify({ item: %d, ended: false }))" % bunny["id"]); a.wait(500)
        forget(special, pilot)
        a.play(special["id"], 2500)
        count = len(a.js("window.__handed"))
        a.js("window.KinotekaCinema.closed(JSON.stringify({ item: %d, ended: true }))" % special["id"]); a.wait(2500)
        handed = a.js("window.__handed")
        check("an episode that ended there is followed by the next one", len(handed) == count + 1 and handed[-1]["item"] == pilot["id"], [count, len(handed)])
        a.js("window.KinotekaCinema.closed(JSON.stringify({ item: %d, ended: false }))" % pilot["id"]); a.wait(500)
        a.js("localStorage.setItem('next-episode', '0')")
        a.play(special["id"], 2500)
        count = len(a.js("window.__handed"))
        a.js("window.KinotekaCinema.closed(JSON.stringify({ item: %d, ended: true }))" % special["id"]); a.wait(2500)
        check("but not where this device asks for no next episode by itself", len(a.js("window.__handed")) == count, [count, len(a.js("window.__handed"))])
        check("no script errors", not a.errors, a.errors[:3])
        a.quit()
        forget(matrix, bunny, special, pilot)

    print(f"{checks - len(failures)} of {checks} checks passed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
