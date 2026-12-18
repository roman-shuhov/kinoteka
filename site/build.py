#!/usr/bin/env python3
"""Builds kinotk.com into site/dist: the landing page and its guides, and the live demo at /demo.

    python3 site/build.py            # everything that is missing, then dist
    python3 site/build.py --again    # the demo library and its recording made anew

The demo is the web client from web/, unchanged, with demo/demo.js answering its API calls from a recording of the
real server (demo/record.py) playing a library of public-domain films (demo/make-library.py). Making the library
needs ffmpeg, Python with Pillow and fontTools, Playwright's Chromium, npm (for the poster fonts) and a built
server (cargo build). Publishing is deploy.sh's job.
"""
import re, shutil, subprocess, sys, urllib.request
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
BUILD = SITE / "build"
DIST = SITE / "dist"
FONTS = ["bebas-neue", "playfair-display", "unifrakturmaguntia", "limelight", "poiret-one", "abril-fatface", "russo-one",
         "oswald", "rye", "cormorant-garamond", "syne"]
BUNNY = "https://raw.githubusercontent.com/mediaelement/mediaelement-files/master/big_buck_bunny.mp4"
# The demo's media host: the real films the demo plays, and media.json, which says which they are (make-media.py).
MEDIA = __import__("os").environ.get("KINOTK_MEDIA", "").strip().rstrip("/")

def sh(*cmd, **kw):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    subprocess.run([str(c) for c in cmd], check=True, **kw)

def poster_fonts():
    """The typefaces of the demo's posters (all SIL OFL), from npm, as the woff2 files the drawing page loads."""
    dest = SITE / "demo" / "art" / "fonts"
    if dest.is_symlink():
        dest.unlink()
    if dest.exists() and any(dest.iterdir()):
        return
    dest.mkdir(parents=True, exist_ok=True)
    tmp = BUILD / "fonts"
    tmp.mkdir(parents=True, exist_ok=True)
    sh("npm", "pack", "--silent", *[f"@fontsource/{f}" for f in FONTS], cwd=tmp)
    for tgz in tmp.glob("*.tgz"):
        sh("tar", "xzf", tgz.name, "--wildcards", "package/files/*.woff2", cwd=tmp)
        for f in (tmp / "package" / "files").glob("*.woff2"):
            if re.search(r"-(latin|cyrillic)-\d00-(normal|italic)\.woff2$", f.name):
                shutil.copy(f, dest / f.name)
        shutil.rmtree(tmp / "package")

def hosted():
    """What the media host keeps now, as build/media.json. Says whether that differs from what the library was made
    with: a film newly kept there needs a stand-in of its own shape."""
    if not MEDIA:
        return False
    try:
        req = urllib.request.Request(MEDIA + "/media.json", headers={"User-Agent": "kinotk-site-build/1.0 (https://kinotk.com)"})
        with urllib.request.urlopen(req, timeout=30) as r:
            now = r.read()
    except Exception as e:  # noqa: BLE001 — no host yet, or none reachable: the stand-ins stay as they are
        print(f"+ no media.json from {MEDIA} ({e}); every film plays its stand-in", flush=True)
        return False
    (BUILD / "media.json").write_bytes(now)
    used = BUILD / "library" / ".media.json"
    return not used.exists() or used.read_bytes() != now

def demo(again):
    BUILD.mkdir(exist_ok=True)
    poster_fonts()
    again = hosted() or again
    bunny = BUILD / "big_buck_bunny.mp4"
    if not bunny.exists():
        print("+ download", BUNNY, flush=True)
        urllib.request.urlretrieve(BUNNY, bunny)
    if again or not (BUILD / "library").exists():
        sh(sys.executable, SITE / "demo" / "make-library.py", BUILD, bunny)
    binary = ROOT / "target" / "release" / "kinoteka"
    if not binary.exists():
        binary = ROOT / "target" / "debug" / "kinoteka"
    if again or not (BUILD / "demo-out" / "data.json").exists():
        sh(sys.executable, SITE / "demo" / "record.py", binary, BUILD, BUILD / "demo-out")

def web_client(dest):
    """The web client under /demo: its absolute paths moved there, and the demo's script loaded before it."""
    # The television pages stay out of it: they ask a server, and the demo is the web client on recorded answers.
    shutil.copytree(ROOT / "web", dest, ignore=shutil.ignore_patterns("manifest.webmanifest", "tv", "to-tv.js"))
    index = (dest / "index.html").read_text()
    index = index.replace('<link rel="manifest" href="/manifest.webmanifest">\n', "")
    index = index.replace('<script src="/js/to-tv.js"></script>\n', "")
    for path in ("/icon.svg", "/icon-180.png", "/fonts/", "/app.css", "/vendor/", "/js/app.js"):
        index = index.replace(f'"{path}', f'"/demo{path}')
    index = index.replace("<title>Kinoteka</title>", "<title>Kinoteka demo</title>\n<meta name=\"description\" content=\"Kinoteka's web client on a library of public-domain films, in your browser.\">")
    index = index.replace('<link rel="stylesheet" href="/demo/app.css">',
                          '<link rel="stylesheet" href="/demo/app.css">\n<link rel="stylesheet" href="/demo/demo.css">')
    index = index.replace('<script src="/demo/vendor/hls.light.min.js"></script>',
                          '<script src="/demo/demo.js"></script>\n<script src="/demo/vendor/hls.light.min.js"></script>')
    assert index.count("/demo/demo.js") == 1 and '"/js/' not in index and '"/app.css' not in index
    (dest / "index.html").write_text(index)
    css = (dest / "app.css").read_text().replace('url("/fonts/', 'url("/demo/fonts/')
    assert "url(\"/fonts/" not in css
    (dest / "app.css").write_text(css)
    for name in ("demo.js", "demo.css"):
        shutil.copy(SITE / "demo" / name, dest / name)

GUIDE_PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{title}: Kinoteka</title>
<meta name="description" content="{summary}">
<meta name="theme-color" content="#0b1612">
<link rel="icon" href="/icon.svg" type="image/svg+xml">
<link rel="preload" href="/fonts/jost-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/site.css">
</head>
<body>
<a class="skip" href="#main">Skip to the content</a>
<header class="bar">
  <div class="wrap bar-row">
    <a class="wordmark" href="/" aria-label="Kinoteka, home">Kinoteka</a>
    <nav aria-label="Site">
      <a href="/demo/">Demo</a>
      <a href="/guides/docker/" aria-current="page">Guides</a>
      <a href="https://github.com/roman-shuhov/kinoteka">GitHub</a>
    </nav>
  </div>
</header>
<div class="wrap guide">
  <main id="main" class="doc">
    <h1>{title}</h1>
    <p class="summary">{summary}</p>
{body}
    <nav class="next" aria-label="Guides before and after this one">{prev}{next}</nav>
  </main>
  <nav aria-labelledby="all-guides">
    <h2 id="all-guides">Guides</h2>
    <ol>
{toc}
    </ol>
  </nav>
</div>
<footer class="foot">
  <div class="wrap foot-row">
    <p><a class="wordmark" href="/">Kinoteka</a></p>
    <p>Open source under the MIT license, <a href="https://github.com/roman-shuhov/kinoteka">on GitHub</a>. Something wrong in this guide? <a href="https://github.com/roman-shuhov/kinoteka/issues">Tell us there</a>.</p>
    <p><a href="/support/">Support</a> · <a href="/privacy/">Privacy</a></p>
  </div>
</footer>
<script src="/site.js" defer></script>
</body>
</html>
"""

# A page of its own (site/pages/slug.md, as a guide is written): support and privacy, which the stores link to.
PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{title}: Kinoteka</title>
<meta name="description" content="{summary}">
<meta name="theme-color" content="#0b1612">
<link rel="icon" href="/icon.svg" type="image/svg+xml">
<link rel="preload" href="/fonts/jost-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/site.css">
</head>
<body>
<a class="skip" href="#main">Skip to the content</a>
<header class="bar">
  <div class="wrap bar-row">
    <a class="wordmark" href="/" aria-label="Kinoteka, home">Kinoteka</a>
    <nav aria-label="Site">
      <a href="/demo/">Demo</a>
      <a href="/guides/docker/">Guides</a>
      <a href="https://github.com/roman-shuhov/kinoteka">GitHub</a>
    </nav>
  </div>
</header>
<div class="wrap guide">
  <main id="main" class="doc">
    <h1>{title}</h1>
    <p class="summary">{summary}</p>
{body}
  </main>
</div>
<footer class="foot">
  <div class="wrap foot-row">
    <p><a class="wordmark" href="/">Kinoteka</a></p>
    <p>Open source under the MIT license, <a href="https://github.com/roman-shuhov/kinoteka">on GitHub</a>. The apps are published by <a href="https://termit.group">TermiT LLC</a>.</p>
    <p><a href="/support/">Support</a> · <a href="/privacy/">Privacy</a></p>
  </div>
</footer>
<script src="/site.js" defer></script>
</body>
</html>
"""

def guides():
    """The guides, from site/guides/NN-slug.md: a title and a summary, then Markdown."""
    import markdown
    out = []
    for path in sorted((SITE / "guides").glob("*.md")):
        head, body = path.read_text(encoding="utf-8").split("\n---\n", 1)
        meta = dict(line.split(": ", 1) for line in head.strip().splitlines())
        out.append({"slug": path.stem.split("-", 1)[1], "title": meta["title"], "summary": meta["summary"], "body": body})
    return out

def write_pages(dist):
    """site/pages/slug.md at /slug/: written as a guide is, a title and a summary, then Markdown."""
    import html, markdown
    for path in sorted((SITE / "pages").glob("*.md")):
        head, body = path.read_text(encoding="utf-8").split("\n---\n", 1)
        meta = dict(line.split(": ", 1) for line in head.strip().splitlines())
        page = PAGE.format(title=html.escape(meta["title"]), summary=html.escape(meta["summary"]),
                           body=markdown.markdown(body, extensions=["fenced_code", "tables"]))
        (dist / path.stem).mkdir(parents=True, exist_ok=True)
        (dist / path.stem / "index.html").write_text(page, encoding="utf-8")

def write_guides(dist, all_guides):
    import html, markdown
    for i, g in enumerate(all_guides):
        body = markdown.markdown(g["body"], extensions=["fenced_code", "tables"])
        toc = "\n".join(f'      <li><a href="/guides/{o["slug"]}/"{" aria-current=\"page\"" if o is g else ""}>{html.escape(o["title"])}</a></li>' for o in all_guides)
        prev = f'<a href="/guides/{all_guides[i - 1]["slug"]}/"><span>Before this</span><b>{html.escape(all_guides[i - 1]["title"])}</b></a>' if i else ""
        nxt = f'<a class="later" href="/guides/{all_guides[i + 1]["slug"]}/"><span>Next</span><b>{html.escape(all_guides[i + 1]["title"])}</b></a>' if i + 1 < len(all_guides) else ""
        page = GUIDE_PAGE.format(title=html.escape(g["title"]), summary=html.escape(g["summary"]), body=body, prev=prev, next=nxt, toc=toc)
        (dist / "guides" / g["slug"]).mkdir(parents=True, exist_ok=True)
        (dist / "guides" / g["slug"] / "index.html").write_text(page, encoding="utf-8")

# Plain drawings of the screens each app is for, on a 24 × 24 grid, in the page's own line: no company's mark.
APP_ICONS = {
    "phone-tablet": '<rect x="2.5" y="3" width="13" height="18" rx="2"/><rect x="12.5" y="8" width="9" height="13" rx="1.8"/><path d="M8 18h2M16 18.5h1"/>',
    "phone": '<rect x="6.5" y="2.5" width="11" height="19" rx="2.4"/><path d="M10.5 18.5h3"/>',
    "tv-remote": '<rect x="2" y="4" width="16" height="11" rx="1.6"/><path d="M7 19h6M10 15v4"/><rect x="19.2" y="11" width="3" height="9" rx="1.2"/>',
    "box": '<rect x="3" y="12" width="13" height="5.5" rx="1.6"/><path d="M5.5 17.5v1.5M13.5 17.5v1.5"/><rect x="18" y="6" width="3.4" height="13" rx="1.4"/><circle cx="19.7" cy="9" r=".7"/>',
    "tv": '<rect x="2" y="4" width="20" height="12.5" rx="1.6"/><path d="M8 20.5h8M12 16.5v4"/>',
    "stick": '<rect x="2" y="9.6" width="11.5" height="5" rx="1.5"/><path d="M13.5 11h2.6v2.2h-2.6"/><rect x="18" y="6" width="3.4" height="13" rx="1.4"/><circle cx="19.7" cy="9" r=".7"/>',
    "laptop": '<rect x="4.5" y="5" width="15" height="10.5" rx="1.5"/><path d="M2 19h20"/>',
    "desktop": '<rect x="2.5" y="4" width="5.5" height="16" rx="1.3"/><path d="M4.5 7.5h1.5"/><rect x="10.5" y="5.5" width="11.5" height="9" rx="1.4"/><path d="M13.75 19.5h5M16.25 14.5v5"/>',
    "terminal": '<rect x="2.5" y="4" width="19" height="12.5" rx="1.6"/><path d="M6.5 8l2.6 2.2-2.6 2.2M11.5 12.6h4"/><path d="M8.5 20.5h7M12 16.5v4"/>',
    # A headset from the front: the visor with its notch for the nose, the straps over the head and round it.
    "headset": '<path d="M3 10a2.2 2.2 0 0 1 2.2-2.2h13.6A2.2 2.2 0 0 1 21 10v4.3a2.5 2.5 0 0 1-2.5 2.5h-3.3l-1.9-2.1a1.75 1.75 0 0 0-2.6 0l-1.9 2.1H5.5A2.5 2.5 0 0 1 3 14.3z"/><path d="M3 11.6H1.6M21 11.6h1.4M7.5 7.8C8.3 5.6 15.7 5.6 16.5 7.8"/>',
}

# The button that shows an app's QR code: the three corners of a code and a few of its dots.
QR_ICON = ('<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4z"/>'
           '<path class="dots" d="M14 14h2.4v2.4H14zM17.6 14H20v2.4h-2.4zM14 17.6h2.4V20H14zM17.6 17.6H20V20h-2.4z"/></svg>')

def qr_svg(url):
    """A QR code of an address, dark on light (which every phone's camera reads), as SVG to put in the page."""
    import io, segno
    code = segno.make(url, error="m")
    out = io.BytesIO()
    code.save(out, kind="svg", scale=1, border=2, dark="#0b1612", light="#f1e9d6", xmldecl=False, svgns=True, nl=False)
    side = code.symbol_size(scale=1, border=2)[0]
    svg = out.getvalue().decode()
    return svg.replace(f'width="{side}" height="{side}"', f'viewBox="0 0 {side} {side}" shape-rendering="crispEdges" aria-hidden="true"', 1)

def apps():
    """The apps beside the demo (site/apps.json): an app in a store links there, and a button in its tile's corner shows
    the store's QR code for a phone to scan, one at a time and large (a popover: the browser shows one and puts it away at
    a click elsewhere or Escape, with no script). One that is not out yet says that it is coming."""
    import html, json
    out = []
    for app in json.loads((SITE / "apps.json").read_text(encoding="utf-8")):
        icon = f'<svg class="app-icon" viewBox="0 0 24 24" aria-hidden="true">{APP_ICONS[app["icon"]]}</svg>'
        name = html.escape(app["name"])
        if app.get("store"):
            store = html.escape(app["store"], quote=True)
            where = html.escape(app["where"])
            # "the App Store", but "Google Play".
            the = "the " if app["where"].lower().endswith(("store", "appstore")) else ""
            card = f"qr-{len(out)}"
            out.append(f'          <li class="app"><a href="{store}">{icon}<span class="app-name">{name}</span>'
                       f'<span class="app-state">{where}</span></a>'
                       f'<button type="button" class="qr-open" popovertarget="{card}" aria-label="QR code for {name}, to scan with a phone">{QR_ICON}</button>'
                       f'<div class="qr-card" id="{card}" popover><span class="qr">{qr_svg(app["store"])}</span>'
                       f'<p class="qr-for">Kinoteka for {name}</p><p class="qr-how">Scan with a phone\'s camera to open {the}{where}.</p></div></li>')
        else:
            out.append(f'          <li class="app soon">{icon}<span class="app-name">{name}</span><span class="app-state">Coming soon</span></li>')
    return "\n".join(out)

def shelf(dist):
    """The landing page's shelf: the demo's films and shows by year, each opening its page in the demo."""
    import html, json
    from PIL import Image
    data = json.loads((dist / "demo" / "data.json").read_text(encoding="utf-8"))
    titles = sorted((s for s in data["summaries"] if s["kind"] in ("movie", "show")), key=lambda s: (s.get("year") or 0, s["title"]))
    (dist / "img" / "shelf").mkdir(parents=True, exist_ok=True)
    rows = []
    for s in titles:
        src = dist / s["images"]["poster"].lstrip("/")
        im = Image.open(src).convert("RGB")
        im = im.resize((352, round(352 * im.height / im.width)), Image.LANCZOS)
        im.save(dist / "img" / "shelf" / f"{s['id']}.webp", quality=80, method=6)
        rows.append(f'      <li><a href="/demo/#/item/{s["id"]}"><img src="/img/shelf/{s["id"]}.webp" width="{im.width}" height="{im.height}" loading="lazy" alt="">'
                    f'<span class="t">{html.escape(s["title"])}</span><span class="y">{s.get("year") or ""}</span></a></li>')
    return "\n".join(rows)

# Each picture of the demo: the part of the screenshot to keep (CSS pixels at 1440 wide), and its width on the page.
SHOTS = {"film": ((0, 0, 1440, 900), 1600), "search": ((0, 0, 1440, 620), 1600), "series": ((0, 0, 1440, 820), 1600),
         "devices": ((0, 0, 1040, 650), 1600), "player": ((0, 0, 1440, 900), 1600), "phone": (None, 600)}

def pictures(dist, index_html):
    from PIL import Image
    shots = BUILD / "shots"
    if not (shots / "film.png").exists():
        sh(sys.executable, SITE / "demo" / "shots.py", dist, shots)
    for name, (box, width) in SHOTS.items():
        im = Image.open(shots / f"{name}.png").convert("RGB")
        if box:
            k = im.width / 1440
            im = im.crop(tuple(round(v * k) for v in box))
        im = im.resize((width, round(width * im.height / im.width)), Image.LANCZOS)
        im.save(dist / "img" / f"{name}.webp", quality=82, method=6)
        index_html = re.sub(rf'(src="/img/{name}\.webp") width="\d+" height="\d+"', rf'\1 width="{im.width}" height="{im.height}"', index_html)
    return index_html

def main():
    again = "--again" in sys.argv
    demo(again)
    if DIST.exists():
        shutil.rmtree(DIST)
    shutil.copytree(SITE / "www", DIST)
    web_client(DIST / "demo")
    out = BUILD / "demo-out"
    shutil.copy(out / "data.json", DIST / "demo" / "data.json")
    shutil.copytree(out / "media", DIST / "demo" / "media")
    # The fonts of the landing page are the web client's own.
    shutil.copytree(ROOT / "web" / "fonts", DIST / "fonts", ignore=shutil.ignore_patterns("*.txt"))
    shutil.copy(ROOT / "web" / "fonts" / "Jost-OFL.txt", DIST / "fonts" / "Jost-OFL.txt")
    # The landing page: its shelf, its guides, and pictures of the demo.
    (DIST / "img").mkdir(exist_ok=True)
    all_guides = guides()
    write_guides(DIST, all_guides)
    write_pages(DIST)
    import html as _html
    index = (DIST / "index.html").read_text(encoding="utf-8")
    index = index.replace("<!-- shelf -->", shelf(DIST))
    index = index.replace("<!-- apps -->", apps())
    index = index.replace("<!-- guides -->", "\n".join(
        f'      <li><a href="/guides/{g["slug"]}/"><b>{_html.escape(g["title"])}</b><span>{_html.escape(g["summary"])}</span></a></li>' for g in all_guides))
    index = pictures(DIST, index)
    (DIST / "index.html").write_text(index, encoding="utf-8")
    og(DIST)
    size = sum(p.stat().st_size for p in DIST.rglob("*") if p.is_file())
    print(f"dist: {sum(1 for p in DIST.rglob('*') if p.is_file())} files, {size / 1e6:.1f} MB in {DIST}")

def og(dist):
    """The picture a link to kinotk.com shows in chats and posts: the name, the promise, and a row of the demo's posters."""
    out = dist / "img" / "og.png"
    posters = sorted((dist / "img" / "shelf").glob("*.webp"), key=lambda p: int(p.stem))
    pick = [posters[i] for i in (14, 0, 12, 3, 9, 25, 18) if i < len(posters)]
    imgs = "".join(f'<img src="file://{p}">' for p in pick)
    font = dist / "fonts" / "jost-latin-wght-normal.woff2"
    page = f"""<!doctype html><html><head><style>
      @font-face {{ font-family: Jost; font-weight: 100 900; src: url(file://{font}); }}
      body {{ margin: 0; width: 1200px; height: 630px; background: #0f1d18; color: #f1e9d6; font-family: Jost; overflow: hidden; }}
      .t {{ position: absolute; left: 72px; top: 64px; }}
      .w {{ font-size: 34px; font-weight: 600; }}
      h1 {{ font-size: 76px; line-height: 1.02; font-weight: 500; letter-spacing: -2px; margin: 26px 0 0; max-width: 760px; }}
      .row {{ position: absolute; left: 72px; bottom: -70px; display: flex; gap: 22px; }}
      .row img {{ width: 150px; height: 225px; object-fit: cover; border-radius: 10px; box-shadow: 0 16px 40px rgb(0 0 0 / .5); }}
      .u {{ position: absolute; right: 72px; top: 76px; color: #d9b76c; font-size: 26px; font-weight: 500; }}
    </style></head><body><div class="t"><div class="w">Kinoteka</div><h1>A film library that lives in your house</h1></div>
    <div class="u">kinotk.com</div><div class="row">{imgs}</div></body></html>"""
    html_path = BUILD / "og.html"
    html_path.write_text(page, encoding="utf-8")
    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        b = pw.chromium.launch()
        p = b.new_page(viewport={"width": 1200, "height": 630})
        p.goto(f"file://{html_path}")
        p.wait_for_timeout(500)
        p.screenshot(path=str(out))
        b.close()

if __name__ == "__main__":
    main()
