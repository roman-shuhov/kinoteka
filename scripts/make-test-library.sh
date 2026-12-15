#!/usr/bin/env bash
# Builds a small synthetic media library that exercises every scanner and
# playback path: versions, extras, theme music, NFO files, local artwork, sidecar
# and embedded subtitles, several audio tracks, HEVC/HDR, shows, photos with EXIF.
#
#   scripts/make-test-library.sh /tmp/kinoteka-media
#
# Needs ffmpeg. Photos get EXIF data when python3 with Pillow is available.
set -euo pipefail

DEST="${1:?usage: make-test-library.sh <destination folder>}"
FF="timeout 600 ffmpeg -nostdin -hide_banner -loglevel error -y"
mkdir -p "$DEST"/{movies,shows,photos,homevideos}

# Synthetic inputs. The duration goes BEFORE -i: lavfi sources never end on
# their own, and a -t after the input would limit the next input instead.
video_src() { echo "-f lavfi -t $1 -i testsrc2=size=$2:rate=$3,hue=h=$4"; }   # <seconds> <size> <rate> <hue>
tone() { echo "-f lavfi -t $2 -i sine=frequency=$1:sample_rate=48000"; }       # <frequency> <seconds>
still() { $FF -f lavfi -i "color=c=$2:s=$3,drawgrid=w=80:h=80:t=2:c=white@0.25" -frames:v 1 "$1"; }

# ── Movies ────────────────────────────────────────────────────────────────
M="$DEST/movies/The Matrix (1999)"
mkdir -p "$M/Trailers" "$M/Behind The Scenes"
cat > "$M/subs.srt" <<'EOF'
1
00:00:01,000 --> 00:00:04,000
Wake up, Neo...

2
00:00:05,000 --> 00:00:08,000
The Matrix has you.

3
00:00:20,000 --> 00:00:24,000
Follow the white rabbit.
EOF
cat > "$M/chapters.txt" <<'EOF'
;FFMETADATA1
[CHAPTER]
TIMEBASE=1/1000
START=0
END=30000
title=Opening
[CHAPTER]
TIMEBASE=1/1000
START=30000
END=90000
title=The Rabbit Hole
EOF
# MKV, H.264 + two AC-3 tracks (English, Russian) + an embedded text subtitle. The picture has B-frames and
# keyframes at uneven moments, as films do where a scene changes: a copy of it can only be cut at those.
$FF $(video_src 90 640x360 24000/1001 0) $(tone 440 90) $(tone 660 90) -i "$M/subs.srt" -i "$M/chapters.txt" \
  -map 0:v -map 1:a -map 2:a -map 3:s -map_chapters 4 \
  -c:v libx264 -preset ultrafast -bf 2 -g 240 -force_key_frames 7.5,11,13.2,31.7,58 -c:a ac3 -b:a 192k -c:s srt \
  -metadata:s:a:0 language=eng -metadata:s:a:0 title="Original" -metadata:s:a:1 language=rus -metadata:s:a:1 title="Дубляж" \
  -metadata:s:s:0 language=eng -disposition:a:0 default -disposition:a:1 0 -t 90 "$M/The Matrix (1999).mkv"
rm "$M/subs.srt" "$M/chapters.txt"
# A Russian sidecar subtitle in Windows-1251, like most older files.
printf '1\n00:00:01,000 --> 00:00:04,000\nПроснись, Нео...\n\n2\n00:00:05,000 --> 00:00:08,000\nМатрица поймала тебя.\n' \
  | iconv -f UTF-8 -t WINDOWS-1251 > "$M/The Matrix (1999).ru.srt"
$FF $(video_src 12 640x360 25 90) $(tone 550 12) -c:v libx264 -preset ultrafast -c:a aac "$M/Trailers/Teaser.mp4"
$FF $(video_src 15 640x360 25 180) $(tone 330 15) -c:v libx264 -preset ultrafast -c:a aac "$M/Behind The Scenes/Making Of.mkv"
still "$M/poster.jpg" 0x0b3d2e 600x900
still "$M/fanart.jpg" 0x102a22 1920x1080
cat > "$M/movie.nfo" <<'EOF'
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<movie>
  <title>The Matrix</title>
  <originaltitle>The Matrix</originaltitle>
  <year>1999</year>
  <plot>A computer hacker learns from mysterious rebels about the true nature of his reality and his role in the war against its controllers.</plot>
  <tagline>Welcome to the Real World.</tagline>
  <mpaa>R</mpaa>
  <rating>8.2</rating>
  <genre>Action</genre>
  <genre>Science Fiction</genre>
  <studio>Warner Bros. Pictures</studio>
  <director>Lana Wachowski</director>
  <director>Lilly Wachowski</director>
  <premiered>1999-03-31</premiered>
  <uniqueid type="imdb">tt0133093</uniqueid>
  <uniqueid type="tmdb" default="true">603</uniqueid>
  <set><name>The Matrix Collection</name></set>
  <actor><name>Keanu Reeves</name><role>Neo</role></actor>
  <actor><name>Carrie-Anne Moss</name><role>Trinity</role></actor>
  <actor><name>Laurence Fishburne</name><role>Morpheus</role></actor>
</movie>
EOF

# Second film of the same collection, two versions of it.
M2="$DEST/movies/The Matrix Reloaded (2003)"
mkdir -p "$M2"
$FF $(video_src 30 640x360 25 40) $(tone 300 30) -c:v libx264 -preset ultrafast -c:a aac "$M2/The Matrix Reloaded (2003) - 360p.mp4"
$FF $(video_src 30 1280x720 25 40) $(tone 300 30) -c:v libx264 -preset ultrafast -c:a aac "$M2/The Matrix Reloaded (2003) - 720p.mp4"
printf '<movie><title>The Matrix Reloaded</title><year>2003</year><set>The Matrix Collection</set><genre>Action</genre></movie>\n' > "$M2/movie.nfo"

# Plays directly in every browser.
B="$DEST/movies/Big Buck Bunny (2008)"
mkdir -p "$B"
$FF $(video_src 60 1280x720 30 120) $(tone 500 60) -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -movflags +faststart "$B/Big Buck Bunny (2008).mp4"

# Loose release-style file: HEVC 10-bit tagged as HDR10, E-AC-3 audio.
$FF $(video_src 20 1920x1080 24 200) $(tone 220 20) -c:v libx265 -preset ultrafast -pix_fmt yuv420p10le \
  -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -x265-params log-level=error -c:a eac3 \
  "$DEST/movies/Heat.1995.2160p.UHD.BluRay.x265-GRP.mkv"
still "$DEST/movies/Heat.1995.2160p.UHD.BluRay.x265-GRP-poster.jpg" 0x3d1f0b 600x900

# Old-school AVI with a Cyrillic name.
S="$DEST/movies/Солярис (1972)"
mkdir -p "$S"
$FF $(video_src 25 640x480 25 280) $(tone 380 25) -c:v mpeg4 -q:v 5 -c:a libmp3lame "$S/Солярис.1972.avi"

# Theme music next to the film, and a soundtrack folder.
mkdir -p "$M/Soundtrack"
$FF $(tone 330 6) -c:a libmp3lame -q:a 6 "$M/theme.mp3"
$FF $(tone 440 5) -c:a libmp3lame -q:a 6 "$M/Soundtrack/01 - Main Title.mp3"
$FF $(tone 550 5) -c:a flac "$M/Soundtrack/02. Trinity Infinity.flac"

# ── Shows ─────────────────────────────────────────────────────────────────
T="$DEST/shows/Breaking Bad (2008)"
mkdir -p "$T/Season 01" "$T/Season 02" "$T/Specials" "$T/theme-music"
$FF $(tone 660 5) -c:a aac "$T/theme-music/Main Theme.m4a"
ep() { $FF $(video_src 20 640x360 25 "$2") $(tone "$3" 20) -c:v libx264 -preset ultrafast -c:a ac3 "$1"; }
ep "$T/Season 01/Breaking.Bad.S01E01.Pilot.720p.BluRay.mkv" 10 400
ep "$T/Season 01/Breaking.Bad.S01E02.Cat's.in.the.Bag.720p.BluRay.mkv" 50 420
ep "$T/Season 01/Breaking.Bad.S01E03.720p.BluRay.mkv" 90 440
ep "$T/Season 02/Breaking Bad - S02E01 - Seven Thirty-Seven.mkv" 130 460
ep "$T/Specials/Breaking Bad - S00E01 - Good Cop Bad Cop.mkv" 170 480
printf '1\n00:00:01,000 --> 00:00:05,000\nYeah, science!\n' > "$T/Season 01/Breaking.Bad.S01E01.Pilot.720p.BluRay.en.srt"
still "$T/poster.jpg" 0x1d3b12 600x900
still "$T/fanart.jpg" 0x12260c 1920x1080
still "$T/season01-poster.jpg" 0x2c5a1b 600x900
printf '<tvshow><title>Breaking Bad</title><year>2008</year><plot>A chemistry teacher turns to making drugs.</plot><genre>Drama</genre><genre>Crime</genre><actor><name>Bryan Cranston</name><role>Walter White</role></actor></tvshow>\n' > "$T/tvshow.nfo"
# Episodes dropped straight into the library root.
ep "$DEST/shows/The.Expanse.S01E01.Dulcinea.1080p.WEB-DL.mkv" 220 300
ep "$DEST/shows/The.Expanse.S01E02.The.Big.Empty.1080p.WEB-DL.mkv" 260 320

# ── Photos ────────────────────────────────────────────────────────────────
P="$DEST/photos/2024/Hawaii"
W="$DEST/photos/2023/Winter"
mkdir -p "$P" "$W"
i=0
for color in 0x1e6fa8 0x2a9d8f 0xe9c46a 0xf4a261 0xe76f51 0x264653; do
  i=$((i + 1))
  still "$P/IMG_000$i.jpg" "$color" 2400x1600
done
still "$W/snow-1.png" 0xdfe7ee 1600x1200
still "$W/snow-2.jpg" 0xb8c6d1 1600x1200
# A phone clip: landscape pixels plus rotation metadata, with a recording date.
$FF $(video_src 8 1280x720 30 0) $(tone 700 8) -c:v libx264 -preset ultrafast -c:a aac "$P/.clip.mp4"
$FF -display_rotation 90 -i "$P/.clip.mp4" -c copy -metadata creation_time=2024-05-18T10:15:00Z "$P/VID_0007.mov" 2>/dev/null \
  || $FF -i "$P/.clip.mp4" -c copy -metadata creation_time=2024-05-18T10:15:00Z "$P/VID_0007.mov"
rm -f "$P/.clip.mp4"
if python3 -c 'import PIL' 2>/dev/null; then
  python3 - "$P" <<'PY'
import sys, glob
from PIL import Image
for n, path in enumerate(sorted(glob.glob(sys.argv[1] + "/IMG_*.jpg"))):
    img = Image.open(path)
    exif = Image.Exif()
    exif[0x010F] = "Kinoteka"                 # Make
    exif[0x0110] = "Test Camera"              # Model
    if n == 1:
        exif[0x0112] = 6                      # Orientation: rotate 90° CW
    exif.get_ifd(0x8769)[0x9003] = f"2024:05:{17 + n // 3:02d} {9 + n:02d}:30:00"   # DateTimeOriginal
    img.save(path, quality=88, exif=exif)
PY
fi

# ── Home videos ───────────────────────────────────────────────────────────
H="$DEST/homevideos"
mkdir -p "$H/Birthday 2022" "$H/Road trip"
$FF $(video_src 15 1280x720 30 30) $(tone 520 15) -c:v libx264 -preset ultrafast -c:a aac -metadata creation_time=2022-08-14T16:00:00Z "$H/Birthday 2022/cake.mp4"
$FF $(video_src 10 1280x720 30 70) $(tone 540 10) -c:v libx264 -preset ultrafast -c:a aac -metadata creation_time=2022-08-14T17:30:00Z "$H/Birthday 2022/presents.mp4"
$FF $(video_src 12 1920x1080 30 150) $(tone 260 12) -c:v libx264 -preset ultrafast -c:a aac -metadata creation_time=2023-07-02T09:00:00Z "$H/Road trip/coast.mov"

echo "Test library ready in $DEST"
