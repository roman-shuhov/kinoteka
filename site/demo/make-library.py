#!/usr/bin/env python3
"""Builds the demo's library on disk, laid out as a real one: films and shows with NFO files, posters, backdrops,
subtitles and a trailer. The server then scans it like any other library (see record.py).

Each video is a stand-in reel as long as the film: a countdown leader, then a card that says what the film is and
that the demo plays this reel in its place. Big Buck Bunny (CC BY 3.0, Blender Foundation) plays its real first
minute. Usage: make-library.py <build folder> [path to big_buck_bunny.mp4]

A film the demo's media host keeps (its `media` in the catalog, listed in <build folder>/media.json, which
make-media.py writes and build.py fetches) gets a stand-in of the real film's length, picture size and sound, so
that the server tells of it what a player gets from the host. The library's demo.json says which they are, and how
the demo was set up: its libraries, its collections and what the household has watched. A demo server
(`kinoteka --demo`) and the recording (record.py) are both set up from it.
"""
import json, math, shutil, subprocess, sys, wave, struct, random
from pathlib import Path
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from catalog import FILMS, SHOWS, MISSING_PARTS, CUSTOM  # noqa: E402
from media import MEDIA, fits  # noqa: E402

W, H = 960, 540
FPS = 24
LEADER = 5      # seconds of countdown
CARD_FPS = 0.25  # the card stands still: a frame every four seconds is plenty

def run(*cmd):
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)

def folder_name(title, year):
    bad = '<>:"/\\|?*'
    return "".join("" if c in bad else c for c in f"{title} ({year})")

def nfo_movie(f):
    x = ["<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>", "<movie>"]
    tag = lambda k, v: x.append(f"  <{k}>{escape(str(v))}</{k}>")
    tag("title", f["title"])
    if f.get("original"):
        tag("originaltitle", f["original"])
    tag("year", f["year"])
    if f.get("premiered"):
        tag("premiered", f["premiered"])
    tag("plot", f["plot"] + (f"\n\n{f['credit']}" if f.get("credit") else ""))
    if f.get("tagline"):
        tag("tagline", f["tagline"])
    if f.get("rating"):
        tag("rating", f["rating"])
    tag("studio", f["studio"])
    for g in f["genres"]:
        tag("genre", g)
    for d in f["directors"]:
        tag("director", d)
    for w in f.get("writers", []):
        tag("credits", w)
    for name, role in f.get("actors", []):
        x.append(f"  <actor><name>{escape(name)}</name><role>{escape(role)}</role></actor>")
    if f.get("set"):
        x.append(f"  <set><name>{escape(f['set'])}</name></set>")
    x.append("</movie>")
    return "\n".join(x) + "\n"

def nfo_show(s):
    x = ["<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>", "<tvshow>"]
    tag = lambda k, v: x.append(f"  <{k}>{escape(str(v))}</{k}>")
    tag("title", s["title"]); tag("year", s["year"]); tag("premiered", s["premiered"]); tag("plot", s["plot"])
    tag("rating", s["rating"]); tag("studio", s["studio"])
    for g in s["genres"]:
        tag("genre", g)
    for d in s.get("directors", []):
        tag("director", d)
    for name, role in s.get("actors", []):
        x.append(f"  <actor><name>{escape(name)}</name><role>{escape(role)}</role></actor>")
    x.append("</tvshow>")
    return "\n".join(x) + "\n"

def credited(real):
    """A hosted film's credit with its licence after it, once: a public-domain film's credit says so already."""
    credit, licence = real["credit"].rstrip(), (real.get("license") or "").strip()
    return credit if not licence or licence.lower() in credit.lower() else f"{credit} {licence}."


def nfo_episode(show, n, ep, credit=None):
    title, original, minutes, aired, plot = ep
    plot = f"{plot}\n\n{credit}" if credit else plot
    x = ["<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>", "<episodedetails>"]
    tag = lambda k, v: x.append(f"  <{k}>{escape(str(v))}</{k}>")
    tag("title", title)
    if original:
        tag("originaltitle", original)
    tag("season", 1); tag("episode", n); tag("aired", aired); tag("plot", plot)
    for d in show.get("directors", []):
        tag("director", d)
    x.append("</episodedetails>")
    return "\n".join(x) + "\n"

# ── sound ──

def projector_wav(path, seconds):
    """A film projector's rattle with the leader's beeps, as a WAV file."""
    rate = 22050
    rnd = random.Random(5)
    frames = bytearray()
    for i in range(int(seconds * rate)):
        t = i / rate
        # 24 clicks a second, each a short burst of noise that dies away.
        phase = (t * 24) % 1
        click = math.exp(-phase * 30) * (rnd.random() * 2 - 1) * 0.35
        hum = 0.04 * math.sin(2 * math.pi * 50 * t) + (rnd.random() * 2 - 1) * 0.025
        beep = 0.0
        if t < LEADER - 1 and (t % 1) < 0.08:
            beep = 0.3 * math.sin(2 * math.pi * 1000 * t)
        fade = min(1.0, t / 0.3) * min(1.0, max(0.0, (seconds - t) / 3))
        v = max(-1.0, min(1.0, (click + hum + beep) * fade))
        frames += struct.pack("<h", int(v * 32000))
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(rate); w.writeframes(bytes(frames))

# ── pictures ──

def leader_frames(folder):
    """The countdown, drawn frame by frame: 5, 4, 3, 2, 1, with a sweep around each number."""
    from PIL import Image, ImageDraw, ImageFont
    font = ImageFont.truetype(str(FONTS / "oswald-latin-400.ttf"), 330)
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(LEADER * FPS):
        sec, frac = divmod(i, FPS)
        number = LEADER - sec
        img = Image.new("RGB", (W, H), (32, 30, 28))
        d = ImageDraw.Draw(img)
        cx, cy, r = W // 2, H // 2, 290
        d.pieslice([cx - 420, cy - 420, cx + 420, cy + 420], -90, -90 + 360 * frac / FPS, fill=(78, 74, 68))
        d.ellipse([cx - r, cy - r, cx + r, cy + r], outline=(225, 220, 205), width=8)
        d.ellipse([cx - r + 40, cy - r + 40, cx + r - 40, cy + r - 40], outline=(225, 220, 205), width=4)
        d.line([0, cy, W, cy], fill=(225, 220, 205), width=4)
        d.line([cx, 0, cx, H], fill=(225, 220, 205), width=4)
        d.text((cx, cy + 10), str(number), font=font, fill=(240, 236, 224), anchor="mm")
        # Scratches and dust, a little different on every frame.
        rnd = random.Random(i)
        for _ in range(3):
            x = rnd.randint(0, W)
            d.line([x, 0, x + rnd.randint(-8, 8), H], fill=(200, 196, 186), width=1)
        for _ in range(6):
            x, y = rnd.randint(0, W), rnd.randint(0, H)
            d.ellipse([x, y, x + rnd.randint(2, 5), y + rnd.randint(2, 5)], fill=(12, 12, 12))
        img.save(folder / f"{i:04d}.png")

FONTS = Path("/tmp/demo-fonts")

def ttf_fonts():
    """Oswald as a TTF for Pillow, from the woff2 the posters use."""
    from fontTools.ttLib import TTFont
    FONTS.mkdir(exist_ok=True)
    src = HERE / "art" / "fonts" / "oswald-latin-400-normal.woff2"
    f = TTFont(str(src)); f.flavor = None; f.save(str(FONTS / "oswald-latin-400.ttf"))

def encode_leader(build):
    out = build / "leader.mp4"
    if out.exists():
        return out
    frames = build / "leader-frames"
    leader_frames(frames)
    run("ffmpeg", "-y", "-framerate", str(FPS), "-i", str(frames / "%04d.png"), "-c:v", "libx264", "-preset", "veryfast",
        "-crf", "24", "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-r", str(FPS),
        "-video_track_timescale", "12288", str(out))
    shutil.rmtree(frames)
    return out

def reel(build, card_png, seconds, out, size=(W, H), channels=1):
    """Leader, then the card fading in, then the card for the rest of the film; sound over the first twenty seconds."""
    w, h = size
    tmp = build / "tmp"
    tmp.mkdir(exist_ok=True)
    leader = encode_leader(build)
    scale = f"scale={w}:{h}:flags=lanczos,setsar=1"
    # The leader at this size.
    run("ffmpeg", "-y", "-i", str(leader), "-vf", scale, "-c:v", "libx264", "-preset", "veryfast", "-crf", "24",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-video_track_timescale", "12288", str(tmp / "a.mp4"))
    # The card fading in over a second, at 24 frames a second for its first five seconds.
    run("ffmpeg", "-y", "-loop", "1", "-framerate", str(FPS), "-t", "5", "-i", str(card_png),
        "-vf", f"{scale},fade=t=in:st=0:d=1:color=black", "-c:v", "libx264", "-preset", "veryfast", "-crf", "24",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-r", str(FPS),
        "-video_track_timescale", "12288", str(tmp / "b.mp4"))
    # The rest stands still: half-hour pieces, encoded once and repeated, and what is left over.
    rest = max(1, int(seconds - LEADER - 5))
    pieces = []
    still = lambda length, name: run("ffmpeg", "-y", "-loop", "1", "-framerate", str(CARD_FPS), "-t", str(length), "-i", str(card_png),
        "-vf", scale, "-c:v", "libx264", "-preset", "veryfast", "-tune", "stillimage", "-crf", "26", "-g", "450",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-r", str(CARD_FPS),
        "-video_track_timescale", "12288", str(tmp / name))
    if rest >= 1800:
        still(1800, "c.mp4")
        pieces += ["c.mp4"] * (rest // 1800)
    if rest % 1800 >= 4:
        still(rest % 1800, "d.mp4")
        pieces.append("d.mp4")
    (tmp / "list.txt").write_text("".join(f"file '{tmp / n}'\n" for n in ["a.mp4", "b.mp4"] + pieces))
    run("ffmpeg", "-y", "-f", "concat", "-safe", "0", "-i", str(tmp / "list.txt"), "-c", "copy", str(tmp / "v.mp4"))
    sound = build / f"projector-{channels}.m4a"
    if not sound.exists():
        projector_wav(tmp / "p.wav", 20)
        run("ffmpeg", "-y", "-i", str(tmp / "p.wav"), "-c:a", "aac", "-b:a", "64k", "-ac", str(channels), str(sound))
    run("ffmpeg", "-y", "-i", str(tmp / "v.mp4"), "-i", str(sound), "-map", "0:v", "-map", "1:a", "-c", "copy",
        "-metadata:s:a:0", "language=eng", "-movflags", "+faststart", str(out))

def bunny(build, src, card_png, seconds, out):
    """The real first minute of Big Buck Bunny, then its card for the rest."""
    tmp = build / "tmp"
    tmp.mkdir(exist_ok=True)
    run("ffmpeg", "-y", "-i", str(src), "-map", "0:v:0", "-c:v", "libx264", "-preset", "veryfast", "-crf", "25",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-r", str(FPS),
        "-video_track_timescale", "12288", str(tmp / "a.mp4"))
    clip = float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(tmp / "a.mp4")],
                                capture_output=True, text=True).stdout.strip())
    run("ffmpeg", "-y", "-loop", "1", "-framerate", str(CARD_FPS), "-t", str(int(seconds - clip)), "-i", str(card_png),
        "-vf", "scale=640:360:flags=lanczos,setsar=1", "-c:v", "libx264", "-preset", "veryfast", "-tune", "stillimage", "-crf", "26", "-g", "450",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0", "-r", str(CARD_FPS),
        "-video_track_timescale", "12288", str(tmp / "c.mp4"))
    (tmp / "list.txt").write_text(f"file '{tmp / 'a.mp4'}'\nfile '{tmp / 'c.mp4'}'\n")
    run("ffmpeg", "-y", "-f", "concat", "-safe", "0", "-i", str(tmp / "list.txt"), "-c", "copy", str(tmp / "v.mp4"))
    run("ffmpeg", "-y", "-i", str(src), "-map", "0:a:0", "-c:a", "aac", "-b:a", "96k", str(tmp / "a.m4a"))
    run("ffmpeg", "-y", "-i", str(tmp / "v.mp4"), "-i", str(tmp / "a.m4a"), "-map", "0:v", "-map", "1:a", "-c", "copy",
        "-metadata:s:a:0", "language=eng", "-movflags", "+faststart", str(out))

SUBS = {
    "en": ["Kinoteka's demo plays this stand-in reel in place of every film.",
           "On your own server, your copy of the film plays here,",
           "with its own sound and its own subtitles."],
    "ru": ["В демо вместо каждого фильма играет эта заставка.",
           "На вашем сервере здесь идёт ваш фильм,",
           "со своим звуком и своими субтитрами."],
}

def srt(lines):
    out = []
    for i, text in enumerate(lines):
        a, b = 6 + i * 4, 9.6 + i * 4
        ts = lambda s: f"00:00:{int(s):02d},{int(round((s % 1) * 1000)):03d}"
        out.append(f"{i + 1}\n{ts(a)} --> {ts(b)}\n{text}\n")
    return "\n".join(out)

def hosted():
    """What the media host keeps, by key: each film's length, picture size and sound (make-media.py's media.json).
    Only films made from a file that is the film (media.fits): one the host still keeps from a wrong file, until a
    run of make-media.py takes it off, plays its stand-in reel."""
    path = Path(sys.argv[1]).resolve() / "media.json"
    if not path.exists():
        return {}
    entries = {e["key"]: e for e in MEDIA}
    films = {}
    for key, real in json.loads(path.read_text(encoding="utf-8")).get("films", {}).items():
        if key in entries and fits(entries[key], real.get("source", "")):
            films[key] = real
        else:
            print(f"  {key}: the host's copy, from {real.get('source')}, is not this film; it plays its stand-in reel")
    return films

def stand_in(build, card, key, seconds, out, size, media, kept):
    """The film's reel; for a film the host keeps, one of the real film's length, size and sound."""
    real = media.get(key) if key else None
    if real:
        reel(build, card, real["duration"], out, (real["width"], real["height"]), channels=min(2, max(1, real.get("channels") or 1)))
        # Under the name the host keeps it by: a new way of converting films is a new name.
        kept[out.relative_to(LIB).as_posix()] = real.get("path") or key
    else:
        reel(build, card, seconds, out, size)

LIB = None

def plan(media_map):
    """demo.json: how the demo is set up, for the demo server and the recording alike."""
    by_slug = {f["slug"]: f["title"] for f in FILMS}
    collections = []
    for c in CUSTOM:
        if c.get("rule"):
            collections.append({"name": c["name"], "overview": c["overview"], "rule": c["rule"]})
        else:
            collections.append({"name": c["name"], "overview": c["overview"], "items": [by_slug[s] for s in c["items"]]})
    return {
        "name": "Kinoteka demo",
        "id": "kinoteka-demo",
        "libraries": [{"name": "Films", "kind": "movies", "path": "Movies"}, {"name": "Shows", "kind": "shows", "path": "Shows"}],
        "collections": collections,
        # What the household has watched: some films through, some begun (the last most recently), a show two episodes in.
        "watched": [f["title"] for f in FILMS if f.get("watched")],
        "progress": [{"title": f["title"], "fraction": f["progress"]} for f in FILMS if f.get("progress")],
        "episodes": [{"show": s["title"], "through": s["watched_through"]} for s in SHOWS if s.get("watched_through")],
        "media": media_map,
    }

def main():
    global LIB
    build = Path(sys.argv[1]).resolve()
    bbb = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    lib = build / "library"
    LIB = lib
    media, kept = hosted(), {}
    if lib.exists():
        shutil.rmtree(lib)
    (lib / "Movies").mkdir(parents=True)
    (lib / "Shows").mkdir(parents=True)
    ttf_fonts()

    # Posters, backdrops and the reels' cards, drawn by Chromium.
    jobs = []
    slugs = [f["slug"] for f in FILMS] + [s["slug"] for s in SHOWS] + [f"fantomas-{p['n']}" for p in MISSING_PARTS["Fantômas"]]
    for slug in slugs:
        jobs += [dict(kind="poster", slug=slug, name=f"{slug}-poster.jpg", w=600, h=900),
                 dict(kind="backdrop", slug=slug, name=f"{slug}-backdrop.jpg")]
    note = "Kinoteka's demo plays this short reel in place of the film. On your own server, your film plays here."
    for f in FILMS:
        people = " and ".join(f["directors"])
        jobs.append(dict(kind="card", slug=f["slug"], name=f"{f['slug']}-card.png", w=W, h=H, title=f["title"].replace(", Part", ",\nPart").replace(": ", ":\n", 1) if len(f["title"]) > 26 else f["title"],
                         line=f"{people}, {f['year']}", note=note if f.get("clip") != "bbb" else "The rest of the film is at peach.blender.org, free to watch and to share (CC BY 3.0, Blender Foundation)."))
    for s in SHOWS:
        for n, ep in enumerate(s["episodes"], 1):
            jobs.append(dict(kind="card", slug=s["slug"], name=f"{s['slug']}-{n}-card.png", w=W, h=H, title=f"{s['title']}\n{ep[0]}",
                             line=f"Episode {n}, {ep[3][:4]}", note=note.replace("the film", "the episode").replace("your film", "your episode")))
    jobs.append(dict(kind="card", slug="metropolis", name="metropolis-trailer-card.png", w=W, h=H, title="Metropolis", line="Trailer",
                     note="A trailer, an extra or a featurette sits on the film's page under Extras, and plays the same way."))
    art = build / "art"
    (build / "jobs.json").write_text(json.dumps(jobs))
    run(sys.executable, str(HERE / "art" / "render.py"), str(art), str(build / "jobs.json"))

    for f in FILMS:
        folder = lib / "Movies" / folder_name(f["title"], f["year"])
        folder.mkdir()
        base = folder_name(f["title"], f["year"])
        real = media.get(f.get("media"))
        # A film played for real says whose it is and under which licence, as its licence asks.
        about = {**f, "credit": credited(real)} if real and real.get("credit") else f
        (folder / "movie.nfo").write_text(nfo_movie(about), encoding="utf-8")
        shutil.copy(art / f"{f['slug']}-poster.jpg", folder / "poster.jpg")
        shutil.copy(art / f"{f['slug']}-backdrop.jpg", folder / "fanart.jpg")
        seconds = f["minutes"] * 60
        card = art / f"{f['slug']}-card.png"
        names = [f"{base} - {v}" for v in f["versions"]] if f.get("versions") else [base]
        for i, name in enumerate(names):
            out = folder / f"{name}.mp4"
            if f.get("clip") == "bbb" and not media.get(f.get("media")):
                bunny(build, bbb, card, seconds, out)
            else:
                stand_in(build, card, f.get("media") if i == 0 else None, seconds, out, (W, H) if i == 0 else (640, 360), media, kept)
            for lang in f.get("subtitles", []):
                (folder / f"{name}.{lang}.srt").write_text(srt(SUBS[lang]), encoding="utf-8")
        if f.get("trailer"):
            (folder / "Trailers").mkdir()
            reel(build, art / "metropolis-trailer-card.png", 30, folder / "Trailers" / f"{base} - Trailer.mp4")
        print("film", base, flush=True)

    for s in SHOWS:
        folder = lib / "Shows" / folder_name(s["title"], s["year"])
        (folder / "Season 01").mkdir(parents=True)
        (folder / "tvshow.nfo").write_text(nfo_show(s), encoding="utf-8")
        shutil.copy(art / f"{s['slug']}-poster.jpg", folder / "poster.jpg")
        shutil.copy(art / f"{s['slug']}-backdrop.jpg", folder / "fanart.jpg")
        for n, ep in enumerate(s["episodes"], 1):
            name = f"{s['title']} - S01E{n:02d} - {ep[0]}"
            key = (s.get("media") or [None] * n)[n - 1] if len(s.get("media") or []) >= n else None
            stand_in(build, art / f"{s['slug']}-{n}-card.png", key, ep[2] * 60, folder / "Season 01" / f"{name}.mp4", (W, H), media, kept)
            real = media.get(key) if key else None
            credit = credited(real) if real and real.get("credit") else None
            (folder / "Season 01" / f"{name}.nfo").write_text(nfo_episode(s, n, ep, credit), encoding="utf-8")
        print("show", s["title"], flush=True)
    shutil.rmtree(build / "tmp", ignore_errors=True)
    (lib / "demo.json").write_text(json.dumps(plan(kept), ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    # What the host said it keeps when the library was made, for build.py to tell when that changes.
    if (build / "media.json").exists():
        shutil.copy(build / "media.json", lib / ".media.json")
    print(f"demo.json: {len(kept)} of the films are fetched from the media host", flush=True)

if __name__ == "__main__":
    main()
