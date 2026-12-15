#!/usr/bin/env python3
"""Puts the demo's real films on kinotk.com's media host (Cloudflare R2, https://media.kinotk.com): each film of
media.py is fetched from Wikimedia Commons, converted once into what every player plays as it is (H.264 and AAC in
MP4, the index at the front), and kept under its name, with media.json beside them saying what is kept: each film's
length, picture size and sound, where it came from and the credit its licence asks for. site/build.py reads it.

    make-media.py --find         only say which file on Commons each film would be fetched from
    make-media.py --shard 2/6    fetch, convert and keep what is missing or has changed of the films that fall to
                                 the third of six runners alike (by length, the longest first); needs the R2 secrets
    make-media.py --list         write media.json from what the runners kept (meta/<film>.json beside each film)

A film is fetched again only when its file on Commons has changed or the way films are converted has (PROFILE).
The R2 secrets come from the environment: R2_ENDPOINT (https://<account>.r2.cloudflarestorage.com), R2_KEY,
R2_SECRET, and BUCKET (kinotk-media). Without them it only finds. Lines starting with :: are for GitHub's run page.
"""
import json, os, re, shutil, subprocess, sys, tempfile, time, unicodedata, urllib.parse, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from media import BUDGET, MEDIA, ceilings, fits, share  # noqa: E402

API = os.environ.get("COMMONS_API", "https://commons.wikimedia.org/w/api.php")
# Wikimedia asks every program that fetches from it to say what it is and how to reach whoever runs it.
UA = "kinotk-media/1.0 (https://kinotk.com; https://github.com/roman-shuhov/kinoteka)"
# Goes up when films are to be converted differently: every film is then made again, under a new name.
PROFILE = 2
# A run of the workflow may last six hours; no film is begun after this many minutes of it.
STOP_AFTER = float(os.environ.get("STOP_AFTER_MINUTES", "300"))
STARTED = time.time()


def say(kind, text):
    print(f"::{kind}::{text}" if os.environ.get("GITHUB_ACTIONS") else f"{kind}: {text}", flush=True)


def fetch(url, timeout=60):
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                return r.read()
        except Exception:  # noqa: BLE001 — a busy server; tried again
            if attempt == 3:
                raise
            time.sleep(5 * (attempt + 1))


def ask(**params):
    """Commons' API. An answer that is an error (too many questions from this address, a busy search) is no answer:
    waited for and asked again, then raised, so that a film is never taken for missing because Commons was busy."""
    params.update(format="json", formatversion="2")
    for attempt in range(6):
        got = json.loads(fetch(API + "?" + urllib.parse.urlencode(params)))
        err = got.get("error")
        if not err:
            return got
        if attempt == 5:
            raise RuntimeError(f"Commons answered {err.get('code')}: {str(err.get('info', ''))[:160]}")
        time.sleep(15 * (attempt + 1))


def files(titles):
    """What Commons says of these files: address, size, checksum, picture size, length, licence and its versions."""
    out = {}
    for i in range(0, len(titles), 40):
        got = ask(action="query", titles="|".join(titles[i:i + 40]), prop="videoinfo",
                  viprop="url|size|sha1|mime|mediatype|extmetadata|derivatives")
        for page in got.get("query", {}).get("pages", []):
            info = (page.get("videoinfo") or [{}])[0]
            if not info or page.get("missing"):
                continue
            meta = info.get("extmetadata") or {}
            out[page["title"]] = {
                "title": page["title"], "url": info.get("url"), "size": info.get("size"), "sha1": info.get("sha1"),
                "width": info.get("width"), "height": info.get("height"), "duration": info.get("duration"),
                "mediatype": info.get("mediatype"), "license": (meta.get("LicenseShortName") or {}).get("value", ""),
                "derivatives": info.get("derivatives") or [],
            }
    return out


def find(entry):
    """The file a film is fetched from: the one media.py names, or the best that a search finds, with what else came
    up. A file found by search must be named as the film is (media.fits) and be about as long as it."""
    if entry.get("commons"):
        got = files([entry["commons"]])
        return got.get(entry["commons"]), []
    titles = entry["title"] if isinstance(entry["title"], list) else [entry["title"]]
    # The search as written first; then each title alone, for a file whose page names neither the maker nor the year.
    names = []
    for query in dict.fromkeys([entry["search"], *titles, *[f"intitle:{t}" for t in titles]]):
        hits = ask(action="query", list="search", srsearch=f"{query} filetype:video", srnamespace=6, srlimit=25)
        names += [h["title"] for h in hits.get("query", {}).get("search", []) if h["title"] not in names]
    found = list(files(names).values()) if names else []
    seconds = entry["minutes"] * 60
    good = [f for f in found if f["mediatype"] == "VIDEO" and f.get("duration")
            and abs(f["duration"] - seconds) <= seconds / 6 + 20 and fits(entry, f["title"])]
    good.sort(key=lambda f: (-min(f.get("height") or 0, entry["height"]), -(f.get("size") or 0)))
    return (good[0] if good else None), found


def source(f, height):
    """Which version of a file to fetch: the smallest Commons made that is at least as tall as is wanted, else the
    tallest there is. The file as uploaded counts as one of them."""
    versions = [{"src": f["url"], "height": f.get("height") or 0, "type": f"original {f.get('width')}x{f.get('height')}"}]
    for d in f["derivatives"]:
        if d.get("src") and d.get("height") and ("webm" in (d.get("type") or "") or "mp4" in (d.get("type") or "")):
            versions.append({"src": d["src"], "height": int(d["height"]), "type": d.get("transcodekey") or d.get("type")})
    tall = [v for v in versions if v["height"] >= height]
    return min(tall, key=lambda v: v["height"]) if tall else max(versions, key=lambda v: v["height"])


def run(*cmd):
    p = subprocess.run([str(c) for c in cmd], capture_output=True, text=True)
    if p.returncode:
        raise RuntimeError(f"{Path(str(cmd[0])).name} failed: {p.stderr.strip()[-600:]}")
    return p.stdout


def probe(path):
    """Length, picture size and frame rate, and the sound's channels, of a converted film."""
    d = json.loads(run("ffprobe", "-v", "error", "-show_format", "-show_streams", "-of", "json", path))
    video = next(s for s in d["streams"] if s["codec_type"] == "video")
    audio = next((s for s in d["streams"] if s["codec_type"] == "audio"), None)
    num, den = (video.get("avg_frame_rate") or "24/1").split("/")
    return {
        "duration": round(float(d["format"]["duration"]), 3), "width": int(video["width"]), "height": int(video["height"]),
        "fps": round(float(num) / float(den or 1), 3), "channels": int(audio["channels"]) if audio else 0,
        "size": os.path.getsize(path),
    }


def convert(src, out, entry, seconds):
    """H.264 (High, 4.1) and stereo AAC in MP4 with its index in front: what every browser, phone and television plays
    as it is. Never made taller than the source, and never larger than the film's share of the host (media.ceilings)."""
    video, sound = ceilings(entry, seconds)
    if video < 250:
        raise RuntimeError(f"its share of the host ({share(entry) / 1e6:.0f} MB) leaves {video} kbit/s for the picture")
    scale = f"scale=-2:min({entry['height']}\\,ih):flags=lanczos,setsar=1,format=yuv420p"
    audio = ["-map", "0:a:0?", "-c:a", "aac", "-b:a", f"{sound}k", "-ac", "2"] if sound else ["-an"]
    run("ffmpeg", "-nostdin", "-hide_banner", "-y", "-i", src, "-map", "0:v:0", "-vf", scale,
        "-c:v", "libx264", "-preset", entry.get("preset", "slow"), "-crf", entry["crf"],
        "-maxrate", f"{video}k", "-bufsize", f"{2 * video}k", "-profile:v", "high", "-level:v", "4.1",
        *audio, "-movflags", "+faststart", "-map_metadata", "-1", out)


def shard_of(i, n):
    """The films that fall to runner i of n: shared out by length, the longest first, each to the least busy."""
    load = [0.0] * n
    mine = []
    for k, entry in sorted(enumerate(MEDIA), key=lambda e: -e[1]["minutes"]):
        at = min(range(n), key=lambda j: load[j])
        load[at] += entry["minutes"]
        if at == i:
            mine.append(k)
    return [MEDIA[k] for k in sorted(mine)]


def main():
    only_find = "--find" in sys.argv
    listing = "--list" in sys.argv
    entries = MEDIA
    if "--shard" in sys.argv:
        i, n = map(int, sys.argv[sys.argv.index("--shard") + 1].split("/"))
        entries = shard_of(i, n)
    endpoint, key, secret = (os.environ.get(k, "").strip() for k in ("R2_ENDPOINT", "R2_KEY", "R2_SECRET"))
    bucket = os.environ.get("BUCKET", "kinotk-media").strip()
    if not only_find and not (endpoint and key and secret):
        say("notice", "No R2 secrets: only finding the films on Commons (set KINOTK_R2_ACCESS_KEY_ID, KINOTK_R2_SECRET_ACCESS_KEY and KINOTK_R2_ENDPOINT).")
        only_find = True

    s3 = None
    if not only_find:
        import boto3
        from botocore.config import Config
        s3 = boto3.client("s3", endpoint_url=endpoint, aws_access_key_id=key, aws_secret_access_key=secret, region_name="auto",
                          config=Config(retries={"max_attempts": 5, "mode": "standard"}, s3={"addressing_style": "path"}))

    def meta(name):
        """What a runner wrote of a film it kept, or nothing."""
        try:
            return json.loads(s3.get_object(Bucket=bucket, Key=f"meta/{name}.json")["Body"].read())
        except Exception as e:  # noqa: BLE001
            if "NoSuchKey" in str(e) or "404" in str(e) or "Not Found" in str(e):
                return None
            raise

    if listing:
        films, wrong = {}, []
        for e in MEDIA:
            m = meta(e["key"])
            if m and fits(e, m.get("source", "")):
                films[e["key"]] = m
            elif m:
                wrong.append(f"{e['key']} ← {m.get('source')}")
        s3.put_object(Bucket=bucket, Key="media.json",
                      Body=json.dumps({"films": films, "updated": int(time.time())}, ensure_ascii=False, indent=1).encode(),
                      ContentType="application/json; charset=utf-8", CacheControl="no-cache")
        say("notice", f"media.json lists {len(films)} of the {len(MEDIA)} films; missing: {', '.join(e['key'] for e in MEDIA if e['key'] not in films) or 'none'}")
        if wrong:
            say("warning", f"left out of media.json, as the file each was made from is not that film (a run takes it off the host): {'; '.join(wrong)}")
        # What no film's meta names any more (a film made another way, a run stopped between the film and its meta)
        # goes, and what the host keeps is weighed against the budget.
        kept = {m["path"] for m in films.values()} | {m["path"] for e in MEDIA if (m := meta(e["key"])) and m.get("path")}
        stored = gone = 0
        for page in s3.get_paginator("list_objects_v2").paginate(Bucket=bucket):
            for o in page.get("Contents", []):
                if re.match(r"v\d+/", o["Key"]) and o["Key"] not in kept:
                    s3.delete_object(Bucket=bucket, Key=o["Key"])
                    gone += o["Size"]
                else:
                    stored += o["Size"]
        if gone:
            say("notice", f"{gone / 1e6:.0f} MB of films no meta names any more were taken off the host")
        say("warning" if stored > BUDGET else "notice", f"the host keeps {stored / 1e9:.2f} GB, of {BUDGET / 1e9:.0f} GB allowed (R2 is free up to 10 GB)")
        return

    work = Path(tempfile.mkdtemp(prefix="kinotk-media-"))
    made = skipped = failed = 0
    left = []
    try:
        for entry in entries:
            name = entry["key"]
            try:
                f, others = find(entry)
            except Exception as e:  # noqa: BLE001
                say("warning", f"{name}: Commons could not be asked ({e})")
                failed += 1
                continue
            if not f:
                seen = "; ".join(f'{o["title"][5:]} ({round((o.get("duration") or 0) / 60, 1)} min)' for o in others[:8]) or "nothing"
                say("warning", f"{name}: no file on Commons fits ({entry.get('commons') or entry['search']}); the search found: {seen}")
                old = meta(name) if s3 is not None else None
                if old and fits(entry, old.get("source", "")):
                    # Made before from a file that is this film: Commons not naming it this time (a search that came
                    # back empty, a file renamed) takes nothing off the host.
                    say("notice", f"{name}: kept as it was, from {old.get('source')}")
                    skipped += 1
                    continue
                failed += 1
                # What was kept under this name before is not this film (it was made from another file): it goes.
                if old:
                    s3.delete_object(Bucket=bucket, Key=f"meta/{name}.json")
                    s3.delete_object(Bucket=bucket, Key=old.get("path") or f"v{PROFILE}/{name}")
                    say("notice", f"{name}: what was kept under this name is taken off the host")
                continue
            pick = source(f, entry["height"])
            line = f'{name} ← {f["title"]} ({round(f["duration"] / 60, 1)} min, {f.get("width")}x{f.get("height")}, {f["license"]}; fetched as {pick["type"]})'
            if only_find:
                say("notice", line)
                continue
            path = f"v{PROFILE}/{name}"
            have = meta(name)
            if have and have.get("sha1") == f["sha1"] and have.get("path") == path:
                try:
                    s3.head_object(Bucket=bucket, Key=path)
                    skipped += 1
                    continue
                except Exception:  # noqa: BLE001 — listed but gone: made again
                    pass
            if (time.time() - STARTED) / 60 > STOP_AFTER:
                left.append(name)
                continue
            src, out = work / "source", work / "film.mp4"
            try:
                print(f"fetching {line}", flush=True)
                with urllib.request.urlopen(urllib.request.Request(pick["src"], headers={"User-Agent": UA}), timeout=120) as r, open(src, "wb") as w:
                    shutil.copyfileobj(r, w, 4 << 20)
                convert(src, out, entry, f["duration"])
                shape = probe(out)
                if abs(shape["duration"] - f["duration"]) > max(3, f["duration"] * 0.02):
                    raise RuntimeError(f"the converted film is {shape['duration']:.0f} s long, the source {f['duration']:.0f} s")
                if shape["size"] > share(entry):
                    raise RuntimeError(f"the converted film is {shape['size'] / 1e6:.0f} MB, more than its share of the host ({share(entry) / 1e6:.0f} MB)")
                s3.upload_file(str(out), bucket, path, ExtraArgs={
                    "ContentType": "video/mp4", "CacheControl": "public, max-age=31536000, immutable",
                    "Metadata": {"source": urllib.parse.quote(f["title"]), "sha1": f["sha1"], "profile": str(PROFILE)}})
                # The licence is the one Commons gives the file: that is what the film is shared under.
                about = {"path": path, **shape, "sha1": f["sha1"], "source": f["title"], "credit": entry["credit"],
                         "license": f["license"] or entry["license"]}
                s3.put_object(Bucket=bucket, Key=f"meta/{name}.json", Body=json.dumps(about, ensure_ascii=False).encode(),
                              ContentType="application/json; charset=utf-8", CacheControl="no-cache")
                # The film as it was made before (another way of converting, or another file) goes: the host keeps one.
                if have and have.get("path") and have["path"] != path:
                    s3.delete_object(Bucket=bucket, Key=have["path"])
                made += 1
                say("notice", f'kept {line}: {shape["width"]}x{shape["height"]}, {shape["size"] / 1e6:.0f} MB')
            except Exception as e:  # noqa: BLE001 — the next film is tried all the same
                say("warning", f"{name}: {e}")
                failed += 1
            finally:
                for p in (src, out):
                    p.unlink(missing_ok=True)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    if not only_find:
        tail = f"; left for the next run: {', '.join(left)}" if left else ""
        say("notice", f"{made} films made, {skipped} kept as they were, {failed} could not be{tail}")
    sys.exit(1 if failed and not made and not skipped and not only_find else 0)


if __name__ == "__main__":
    main()
