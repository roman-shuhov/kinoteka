#!/usr/bin/env python3
# kinoteka: name=Trailer downloader
# kinoteka: description=Finds a movie's trailer with yt-dlp and saves it into the movie's Trailers folder
# kinoteka: action=Download trailer
# kinoteka: kinds=movie
# kinoteka: timeout=600
"""Adds a "Download trailer" button to movie pages.

Kinoteka can pull trailers into its own data folder (More, then "Pull extras
and music"). This plugin shows the other way: it saves the trailer into the
movie's own Trailers folder, where other media servers find it too. It needs
write access to the media folder and a tool you install yourself:

    pip install yt-dlp        # or your distribution's package

The trailer lands in <movie folder>/Trailers/, which the scanner already
understands, so it shows up under Extras and plays offline from then on.
Movies stored as loose files (no folder of their own) are skipped.
"""
import json
import os
import shutil
import subprocess
import sys

event = json.load(sys.stdin)
item = event["data"]["item"]


def finish(message, ok=True, rescan=False):
    print(json.dumps({"message": message, "rescan": rescan}))
    sys.exit(0 if ok else 1)


if not shutil.which("yt-dlp"):
    finish("yt-dlp is not installed on the server (pip install yt-dlp).", ok=False)
if not os.path.isdir(item["path"]):
    finish("Give this movie a folder of its own first; trailers are stored next to the movie.", ok=False)

folder = os.path.join(item["path"], "Trailers")
os.makedirs(folder, exist_ok=True)
query = f'{item["title"]} {item.get("year") or ""} official trailer'.strip()
result = subprocess.run(
    [
        "yt-dlp", "--no-playlist", "--max-downloads", "1", "--match-filter", "duration < 360",
        "-f", "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/b[ext=mp4]/b", "--merge-output-format", "mp4",
        "-o", os.path.join(folder, "Trailer.%(ext)s"), f"ytsearch1:{query}",
    ],
    capture_output=True,
    text=True,
)
# yt-dlp exits with 101 when --max-downloads stops it, which is a success here.
if result.returncode not in (0, 101) or not any(name.startswith("Trailer.") for name in os.listdir(folder)):
    sys.stderr.write(result.stderr[-2000:])
    finish("No trailer could be downloaded; see the plugin log in Settings.", ok=False)
finish(f'Trailer saved for "{item["title"]}".', rescan=True)
