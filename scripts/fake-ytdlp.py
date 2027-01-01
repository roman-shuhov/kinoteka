#!/usr/bin/env python3
"""A stand-in for yt-dlp, for trying trailers in a browser without the internet.

    kinoteka --data /tmp/kinoteka-data --bind 127.0.0.1:8321 --yt-dlp scripts/fake-ytdlp.py

Whatever it is asked to bring down is a test picture with a tone, made with ffmpeg (which has to be installed): an
MP4 of H.264 with AAC, as the server asks of the real one. It takes a moment over it and says how far it is the way
yt-dlp does, so a page can be watched waiting. A search finds nothing, and an address with "gone" in it is a video
that is not there any more.

    FAKE_YTDLP_SECONDS   how long the video is (30)
    FAKE_YTDLP_WAIT      how long bringing it down takes, in seconds (2)

The end-to-end test (scripts/smoke-test.py) has a stand-in of its own; this one is for the walkthroughs
(scripts/calendar-walkthrough.py, scripts/tv-walkthrough.py) and for looking at the pages.
"""
import os
import subprocess
import sys
import time

args = sys.argv[1:]
if "--version" in args:
    print("2026.01.01")
    sys.exit(0)
if "--flat-playlist" in args:
    sys.exit(0)
url, audio = args[-1], "-x" in args
if "gone" in url:
    print("ERROR: [youtube] goneAAAAAAA: Video unavailable", file=sys.stderr)
    sys.exit(1)
seconds = os.environ.get("FAKE_YTDLP_SECONDS", "30")
wait = float(os.environ.get("FAKE_YTDLP_WAIT", "2"))
out = args[args.index("-o") + 1].replace("%(ext)s", "m4a" if audio else "mp4")
src = ["-f", "lavfi", "-t", seconds, "-i", "sine=frequency=440"]
if not audio:
    src = (["-f", "lavfi", "-t", seconds, "-i", "testsrc2=size=1280x720:rate=24"] + src
           + ["-c:v", "libx264", "-preset", "ultrafast", "-crf", "34", "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
for pct in (4.0, 25.0, 50.0, 75.0, 100.0):
    print(f"[download] {pct:5.1f}% of 1.00MiB at 1.00MiB/s ETA 00:01", flush=True)
    time.sleep(wait / 5)
subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y"] + src + ["-c:a", "aac", out], check=True)
