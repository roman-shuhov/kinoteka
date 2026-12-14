#!/usr/bin/env python3
"""Draws the demo's posters, backdrops and reel cards with Chromium (Playwright), into the folder given."""
import http.server, json, os, sys, threading, functools
from pathlib import Path
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent

def serve():
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(HERE))
    handler.log_message = lambda *a: None
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv

def main(out, jobs):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    srv = serve()
    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        page = browser.new_page(viewport={"width": 1400, "height": 1000}, device_scale_factor=1)
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(f"http://127.0.0.1:{srv.server_port}/render.html")
        page.wait_for_function("window.ready === true")
        for job in jobs:
            kind, slug, name = job["kind"], job["slug"], job["name"]
            if kind == "poster":
                page.evaluate("([s, w, h]) => window.poster(s, w, h)", [slug, job.get("w", 600), job.get("h", 900)])
            elif kind == "backdrop":
                page.evaluate("([s, w, h]) => window.backdrop(s, w, h)", [slug, job.get("w", 1280), job.get("h", 720)])
            else:
                page.evaluate("([s, t, l, n, w, h]) => window.card(s, t, l, n, w, h)", [slug, job["title"], job["line"], job["note"], job.get("w", 1280), job.get("h", 720)])
            el = page.query_selector("#stage svg")
            path = out / name
            if path.suffix == ".png":
                el.screenshot(path=str(path))
            else:
                el.screenshot(path=str(path), type="jpeg", quality=job.get("q", 84))
        browser.close()
    if errors:
        print("page errors:", errors, file=sys.stderr)
        sys.exit(1)

if __name__ == "__main__":
    main(sys.argv[1], json.load(open(sys.argv[2])))
