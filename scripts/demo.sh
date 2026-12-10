#!/bin/sh
# A real film to try Kinoteka on.
#
# Downloads "Sintel" (© Blender Foundation, durian.blender.org, Creative
# Commons Attribution 3.0) into ./demo and starts a server on it, so you can
# see a fully fetched title: details, artwork, extras and theme music.
#
#   scripts/demo.sh             use a kinoteka binary (target/release, target/debug, PATH or $KINOTEKA)
#   scripts/demo.sh --docker    build the Docker image and run the demo in a container
#
# Options (environment): DEMO_DIR (default ./demo), PORT (default 8322),
# DEMO_MOVIE_URL (another place to get the film from).
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DEMO=${DEMO_DIR:-$ROOT/demo}
PORT=${PORT:-8322}
MODE=${1:-binary}
# The folder name carries the TMDB id, so the film is identified without a search.
FILM_DIR="$DEMO/media/Movies/Sintel (2010) {tmdb-45745}"
FILM="$FILM_DIR/Sintel (2010).mkv"

mkdir -p "$FILM_DIR" "$DEMO/data"
if [ ! -s "$FILM" ]; then
  echo "Downloading Sintel (about 650 MB)…"
  ok=0
  for url in ${DEMO_MOVIE_URL:-} \
      "https://download.blender.org/durian/movies/Sintel.2010.720p.mkv" \
      "https://download.blender.org/durian/movies/Sintel.2010.1080p.mkv"; do
    if curl -fL --retry 2 -o "$FILM.part" "$url"; then
      mv "$FILM.part" "$FILM"
      ok=1
      break
    fi
    echo "  $url did not work, trying the next source" >&2
  done
  if [ "$ok" != 1 ]; then
    rm -f "$FILM.part"
    echo "Could not download the film. Get any copy of Sintel from https://durian.blender.org/download/" >&2
    echo "and save it as: $FILM" >&2
    exit 1
  fi
fi

BASE="http://127.0.0.1:$PORT"
if [ "$MODE" = "--docker" ]; then
  LIBRARY=/media/Movies
  docker build -t kinoteka:demo "$ROOT"
  docker rm -f kinoteka-demo >/dev/null 2>&1 || true
  # No --user: the server finds that $DEMO/data is yours and runs as you.
  docker run -d --name kinoteka-demo --network host \
    -e KINOTEKA_BIND="0.0.0.0:$PORT" -v "$DEMO/data:/data" -v "$DEMO/media:/media:ro" kinoteka:demo >/dev/null
  STOP="docker rm -f kinoteka-demo"
else
  LIBRARY="$DEMO/media/Movies"
  BIN=${KINOTEKA:-}
  for candidate in "$ROOT/target/release/kinoteka" "$ROOT/target/debug/kinoteka" "$(command -v kinoteka || true)"; do
    if [ -z "$BIN" ] && [ -n "$candidate" ] && [ -x "$candidate" ]; then BIN=$candidate; fi
  done
  if [ -z "$BIN" ]; then
    echo "No kinoteka binary found. Build one (cargo build --release), set KINOTEKA=/path/to/kinoteka," >&2
    echo "or run: scripts/demo.sh --docker" >&2
    exit 1
  fi
  "$BIN" --data "$DEMO/data" --bind "0.0.0.0:$PORT" >"$DEMO/server.log" 2>&1 &
  PID=$!
  STOP="kill $PID"
fi

# Wait for the server, then add the library once.
tries=0
until curl -fs "$BASE/api/v1/ping" >/dev/null 2>&1; do
  tries=$((tries + 1))
  if [ "$tries" -gt 100 ]; then
    echo "The server did not start; see $DEMO/server.log (or: docker logs kinoteka-demo)" >&2
    exit 1
  fi
  sleep 0.3
done
if ! curl -fs "$BASE/api/v1/libraries" | grep -q '"kind":"movies"'; then
  curl -fs -X POST "$BASE/api/v1/libraries" -H 'Content-Type: application/json' \
    -d "{\"name\": \"Movies\", \"kind\": \"movies\", \"paths\": [\"$LIBRARY\"]}" >/dev/null
fi

ADDRESS=$(hostname -I 2>/dev/null | awk '{print $1}')
cat <<TEXT

Kinoteka's demo is running:  http://${ADDRESS:-127.0.0.1}:$PORT

To see a fully fetched title:
  1. If this build came without a TMDB key: Settings → Fetching details, paste yours
     (free at themoviedb.org) and save.
  2. Open Sintel → More → Fetch details from TMDB → pick the match.
  3. In the window that follows, press "Pull selected" for the trailer and the theme music.

Stop it with:   $STOP
Everything lives in $DEMO; delete that folder to start over.

Sintel © Blender Foundation | durian.blender.org, licensed under Creative Commons Attribution 3.0.
TEXT
