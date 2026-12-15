#!/usr/bin/env python3
"""Pictures of the demo for the landing page, and the picture a link to kinotk.com shows: taken with Chromium from
the built site served on this machine. Usage: shots.py <dist folder> <out folder>"""
import functools, http.server, json, os, re, sys, threading
from pathlib import Path
from playwright.sync_api import sync_playwright

class Ranged(http.server.SimpleHTTPRequestHandler):
    """Serves files with byte ranges, as Caddy does, so the player can seek."""
    def log_message(self, *a): pass
    def send_head(self):
        path = self.translate_path(self.path)
        rng = self.headers.get("Range")
        if not rng or not os.path.isfile(path):
            self.range_left = None
            return super().send_head()
        m = re.match(r"bytes=(\d*)-(\d*)", rng)
        size = os.path.getsize(path)
        start = int(m.group(1) or 0)
        end = min(int(m.group(2)) if m.group(2) else size - 1, size - 1)
        f = open(path, "rb"); f.seek(start)
        self.send_response(206)
        self.send_header("Content-Type", self.guess_type(path))
        self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        self.range_left = end - start + 1
        return f
    def copyfile(self, source, out):
        if self.range_left is None:
            return super().copyfile(source, out)
        while self.range_left > 0:
            chunk = source.read(min(65536, self.range_left))
            if not chunk: break
            out.write(chunk); self.range_left -= len(chunk)

def main(dist, out):
    out.mkdir(parents=True, exist_ok=True)
    # Metropolis's page and the Fantômas series, by name: their ids follow the library, which grows.
    data = json.loads((dist / "demo" / "data.json").read_text(encoding="utf-8"))
    film = next(s["id"] for s in data["summaries"] if s["kind"] == "movie" and s["title"] == "Metropolis")
    series = next(c["id"] for c in data["answers"]["/collections"]["collections"] if c["name"] == "Fantômas")
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Ranged, directory=str(dist)))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{srv.server_port}/demo/"
    with sync_playwright() as pw:
        b = pw.chromium.launch(args=["--autoplay-policy=no-user-gesture-required"])
        ctx = b.new_context(viewport={"width": 1440, "height": 900}, device_scale_factor=2)
        page = ctx.new_page()
        page.goto(url)
        page.evaluate("() => localStorage.setItem('kinoteka-demo-v1-hello', '1')")
        def at(hash, wait=1500):
            page.goto(url + hash, wait_until="networkidle")
            page.wait_for_timeout(wait)
        at(f"#/item/{film}"); page.screenshot(path=str(out / "film.png"))
        at("#/", 800)
        page.click("#search-input"); page.keyboard.type("director:", delay=40); page.wait_for_timeout(1500)
        page.screenshot(path=str(out / "search.png")); page.keyboard.press("Escape")
        at(f"#/collection/{series}", 1200); page.evaluate("() => window.scrollTo(0, 330)"); page.wait_for_timeout(600)
        page.screenshot(path=str(out / "series.png"))
        at("#/settings")
        y = page.evaluate("() => { const h = [...document.querySelectorAll('h2')].find(e => /Phones/.test(e.textContent)); return h ? h.getBoundingClientRect().top + scrollY - 24 : 0 }")
        page.evaluate(f"() => window.scrollTo(0, {y})"); page.wait_for_timeout(600)
        page.screenshot(path=str(out / "devices.png"))
        at(f"#/item/{film}", 800)
        page.get_by_role("button", name="Resume", exact=False).first.click(); page.wait_for_timeout(3000)
        page.evaluate("() => { const v = document.querySelector('video'); v.currentTime = 4; v.pause(); }"); page.wait_for_timeout(1200)
        page.screenshot(path=str(out / "player.png"))
        phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
        p2 = phone.new_page(); p2.goto(url)
        p2.evaluate("() => localStorage.setItem('kinoteka-demo-v1-hello', '1')")
        p2.goto(url + "#/", wait_until="networkidle"); p2.reload(wait_until="networkidle"); p2.wait_for_timeout(1500)
        p2.screenshot(path=str(out / "phone.png"))
        b.close()
    srv.shutdown()

if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
