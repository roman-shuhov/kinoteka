#!/usr/bin/env bash
# Sets Kinoteka up on this machine, in one of the two supported ways:
#
#   scripts/install.sh container    in a container (Docker Compose)
#   scripts/install.sh systemd      as a systemd service, from a kinoteka binary
#
# Without an argument it asks which. Options:
#
#   --media DIR    a media folder on this machine; repeat for more (container)
#   --port N       port to listen on (default 8321)
#   --yes          take the defaults and ask nothing
#
# Either way the server is running when this ends, and its setup wizard takes
# over: in a browser at the address printed last, or right in this terminal.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODE=""
PORT=8321
YES=0
MEDIA=()

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

usage() { sed -n '2,15s/^# \{0,1\}//p' "$0"; }

while [ $# -gt 0 ]; do
  case "$1" in
    container|docker) MODE=container ;;
    systemd|service) MODE=systemd ;;
    --media) [ $# -ge 2 ] || die "--media needs a folder"; MEDIA+=("$2"); shift ;;
    --port) [ $# -ge 2 ] || die "--port needs a number"; PORT=$2; shift ;;
    --yes|-y) YES=1 ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown argument: $1 (see --help)" ;;
  esac
  shift
done
case "$PORT" in ''|*[!0-9]*) die "--port takes a number, got \"$PORT\"" ;; esac
if [ "$PORT" -lt 1 ] || [ "$PORT" -gt 65535 ]; then die "--port must be between 1 and 65535"; fi

# Asks only when a person is there to answer.
interactive() { [ "$YES" != 1 ] && [ -t 0 ]; }

# confirm "Question?" y|n  — the second argument is the answer Enter gives.
confirm() {
  local default=${2:-y} answer=""
  if ! interactive; then
    if [ "$default" = y ]; then return 0; else return 1; fi
  fi
  if [ "$default" = y ]; then read -r -p "$1 [Y/n] " answer || true; else read -r -p "$1 [y/N] " answer || true; fi
  case "${answer:-$default}" in y|Y|yes|Yes|YES) return 0 ;; *) return 1 ;; esac
}

# ─────────────────────────────── container ───────────────────────────────

COMPOSE=()
compose() { (cd "$ROOT" && "${COMPOSE[@]}" "$@"); }

# A value as a double-quoted YAML string. Compose reads "$" as a variable, so it is doubled.
yaml_str() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//\$/\$\$}
  printf '"%s"' "$s"
}

answers() {
  local url="http://127.0.0.1:$PORT/api/v1/ping"
  if have curl; then curl -fs -o /dev/null --max-time 3 "$url"
  elif have wget; then wget -q -T 3 -O /dev/null "$url"
  else (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null
  fi
}

install_container() {
  have docker || die "Docker is not installed. Install it with the Compose plugin, or use: $0 systemd"
  if docker compose version >/dev/null 2>&1; then COMPOSE=(docker compose)
  elif have docker-compose; then COMPOSE=(docker-compose)
  else die "Docker is here, but not Compose. Install the Docker Compose plugin, or use: $0 systemd"
  fi
  docker info >/dev/null 2>&1 || die "Docker is installed, but this user may not use it (or it is not running). Run this script with sudo, or add yourself to the docker group."

  # 1. Media folders. A container only sees what is mounted into it.
  if [ ${#MEDIA[@]} -eq 0 ] && interactive; then
    say "Which folders hold your films, shows, photos and home videos?"
    say "They are mounted read-only; Kinoteka never changes them. One folder per line, an empty line to finish."
    local dir
    while :; do
      read -r -e -p "  Folder: " dir || break
      [ -n "$dir" ] || break
      dir=${dir/#\~/$HOME}
      if [ -d "$dir" ]; then MEDIA+=("$dir"); else say "  \"$dir\" is not a folder on this machine."; fi
    done
  fi

  # 2. The override file: media mounts, the port, and who owns the data.
  local override="$ROOT/docker-compose.override.yml" names="|" entry name base n volumes="" environment=""
  for entry in ${MEDIA[@]+"${MEDIA[@]}"}; do
    [ -d "$entry" ] || die "\"$entry\" is not a folder on this machine"
    entry=$(cd "$entry" && pwd -P)
    base=$(basename "$entry")
    [ "$base" != / ] || die "the whole disk (/) cannot be a media folder; name the folders that hold media"
    # Two folders with the same name get different places under /media.
    name=$base
    n=2
    while [[ "$names" == *"|$name|"* ]]; do name="$base-$n"; n=$((n + 1)); done
    names="$names$name|"
    volumes+="      - type: bind"$'\n'
    volumes+="        source: $(yaml_str "$entry")"$'\n'
    volumes+="        target: $(yaml_str "/media/$name")"$'\n'
    volumes+="        read_only: true"$'\n'
  done
  if [ "$PORT" != 8321 ]; then
    environment+="      KINOTEKA_BIND: \"0.0.0.0:$PORT\""$'\n'
  fi
  # The data folder and the media should belong to the person installing, not to whoever has id 1000.
  local uid=${SUDO_UID:-$(id -u)} gid=${SUDO_GID:-$(id -g)}
  if [ "$uid" != 0 ]; then
    environment+="      KINOTEKA_RUN_AS: \"$uid:$gid\""$'\n'
  fi
  if [ -e "$override" ]; then
    cp -p "$override" "$override.bak"
    say "Kept your previous settings as docker-compose.override.yml.bak"
  fi
  {
    say "# Written by scripts/install.sh. Yours to edit; after a change run: docker compose up -d"
    say "services:"
    say "  kinoteka:"
    if [ -n "$environment" ]; then say "    environment:"; printf '%s' "$environment"; fi
    if [ -n "$volumes" ]; then say "    volumes:"; printf '%s' "$volumes"; fi
    if [ -z "$environment$volumes" ]; then say "    {}"; fi
  } > "$override"
  if [ "$uid" != 0 ] && [ "$(id -u)" = 0 ]; then chown "$uid:$gid" "$override"; fi
  if [ ${#MEDIA[@]} -eq 0 ]; then
    say "No media folders given. Add them later in docker-compose.override.yml (see docker-compose.yml for the form)."
  fi

  # 3. Build and start.
  say "Building and starting the container. The first build takes several minutes."
  compose up -d --build
  local tries=0
  until answers; do
    tries=$((tries + 1))
    if [ "$tries" -gt 90 ]; then
      compose logs --tail 30 kinoteka >&2 || true
      die "the container was started but the server does not answer on port $PORT; its last lines are above"
    fi
    sleep 1
  done

  # 4. Hand over to the setup wizard.
  local address
  address=$(hostname -I 2>/dev/null | awk '{print $1}')
  say ""
  say "Kinoteka is running: http://${address:-127.0.0.1}:$PORT"
  say "Open that address on a phone or laptop at home to finish setting it up."
  if interactive && confirm "Or set it up here in the terminal now?" n; then
    docker exec -it kinoteka kinoteka setup
  else
    say "(From a terminal, the same wizard is: docker exec -it kinoteka kinoteka setup)"
  fi
}

# ──────────────────────────────── systemd ────────────────────────────────

install_systemd() {
  [ -d /run/systemd/system ] || die "this machine is not run by systemd. Use: $0 container"
  local bin=${KINOTEKA:-} candidate
  for candidate in "$ROOT/kinoteka" "$ROOT/target/release/kinoteka" "$(command -v kinoteka || true)"; do
    if [ -z "$bin" ] && [ -n "$candidate" ] && [ -f "$candidate" ] && [ -x "$candidate" ]; then bin=$candidate; fi
  done
  if [ -z "$bin" ]; then
    if have cargo && confirm "No kinoteka binary found. Build it from this source now? It takes a few minutes."; then
      (cd "$ROOT" && cargo build --release --locked)
      bin="$ROOT/target/release/kinoteka"
    else
      die "no kinoteka binary found. Download the archive for this machine from the project's Releases page and unpack it into $ROOT, build one (cargo build --release), or set KINOTEKA=/path/to/kinoteka"
    fi
  fi
  [ -x "$bin" ] || die "$bin is not a program that can be run"
  # The binary does the rest: user, program folder, unit, start, and the wizard.
  local args=()
  if [ "$PORT" != 8321 ]; then args+=(--bind "0.0.0.0:$PORT"); fi
  args+=(install)
  if [ "$(id -u)" = 0 ]; then
    "$bin" "${args[@]}"
  else
    have sudo || die "installing a service needs root: run this script as root"
    say "Installing a service needs root; sudo may ask for your password."
    sudo "$bin" "${args[@]}"
  fi
}

# ───────────────────────────────── which ─────────────────────────────────

if [ -z "$MODE" ]; then
  default=2
  if have docker; then default=1; fi
  if interactive; then
    say "Kinoteka runs in one of two ways:"
    say "  1) In a container, with Docker Compose. Updated by rebuilding the image."
    say "  2) As a systemd service, from one binary. Updates itself from signed releases when you tell it to."
    read -r -p "Which one? [$default] " answer || true
    case "${answer:-$default}" in
      1|c*|d*) MODE=container ;;
      2|s*) MODE=systemd ;;
      *) die "that is neither 1 nor 2" ;;
    esac
  elif [ "$default" = 1 ]; then MODE=container
  else MODE=systemd
  fi
fi

case "$MODE" in
  container) install_container ;;
  systemd) install_systemd ;;
esac
