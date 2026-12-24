#!/usr/bin/env python3
"""Walks through the web client's settings for one device (Settings, This device) in Chrome, and checks that its
player starts a film as they ask.

    scripts/make-test-library.sh /tmp/kinoteka-media
    python3 scripts/more-test-films.py /tmp/kinoteka-media
    kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --offline   # with those folders as its libraries
    python3 scripts/web-walkthrough.py http://127.0.0.1:8321

The home network has to be Open on that server, as installed. Needs Python's playwright and a Chrome that plays
H.264 (set CHROME to its path; /usr/bin/google-chrome otherwise). Not part of the automatic checks: those have no
browser. The rules themselves are checked without one by scripts/web-checks.mjs.
"""
import json, os, sys, urllib.parse, urllib.request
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
