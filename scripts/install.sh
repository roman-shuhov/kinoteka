#!/usr/bin/env bash
# Sets Kinoteka up on this machine, in one of the two supported ways:
#
#   scripts/install.sh container    in a container (Docker Compose)
#   scripts/install.sh systemd      as a systemd service, from a kinoteka binary
#
# In one line, on a machine with git:
#
#   git clone https://github.com/roman-shuhov/kinoteka && kinoteka/scripts/install.sh
#
# The systemd way takes the program for this machine (x86-64, 64-bit or 32-bit
# ARM) from the project's latest release on GitHub when there is none here, and
# checks it against the release's SHA256SUMS. Set KINOTEKA_REPO=owner/name to
# take it from a fork.
#
# Without an argument it asks which. Options:
#
#   --media DIR    a media folder on this machine; repeat for more (container)
#   --port N       port to listen on (default 8321)
#   --name NAME    name of the container (default kinoteka), to run beside another
#   --image NAME   use this image instead of the published one (container)
#   --build        build the image from this source instead of fetching it (container)
#   --yes          take the defaults and ask nothing
#
# Either way the server is running when this ends, and its setup wizard takes
# over: in a browser at the address printed last, or right in this terminal.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
REPO=${KINOTEKA_REPO:-roman-shuhov/kinoteka}
MODE=""
PORT=8321
NAME=kinoteka
IMAGE=""
BUILD=0
YES=0
MEDIA=()

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

usage() { sed -n '2,18s/^# \{0,1\}//p' "$0"; }

while [ $# -gt 0 ]; do
  case "$1" in
    container|docker) MODE=container ;;
    systemd|service) MODE=systemd ;;
    --media) [ $# -ge 2 ] || die "--media needs a folder"; MEDIA+=("$2"); shift ;;
    --port) [ $# -ge 2 ] || die "--port needs a number"; PORT=$2; shift ;;
    --name) [ $# -ge 2 ] || die "--name needs a name"; NAME=$2; shift ;;
    --image) [ $# -ge 2 ] || die "--image needs an image name"; IMAGE=$2; shift ;;
    --build) BUILD=1 ;;
    --yes|-y) YES=1 ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown argument: $1 (see --help)" ;;
  esac
  shift
done
case "$PORT" in ''|*[!0-9]*) die "--port takes a number, got \"$PORT\"" ;; esac
if [ "$PORT" -lt 1 ] || [ "$PORT" -gt 65535 ]; then die "--port must be between 1 and 65535"; fi
case "$NAME" in ''|[!a-zA-Z0-9]*|*[!a-zA-Z0-9_.-]*) die "--name takes letters, digits, dots, dashes and underscores, got \"$NAME\"" ;; esac
if [ "$BUILD" = 1 ] && [ -n "$IMAGE" ]; then die "--build and --image do not go together: build from this source, or use that image"; fi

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

  # 0. Is something with this name, or on this port, here already? An earlier
  # Kinoteka often is. Nothing of it is touched; this only says what is in the way.
  local existing ex_image ex_status ex_dir holder
  existing=$(docker ps -a --filter "name=^/${NAME}\$" --format '{{.Image}}|{{.Status}}|{{.Label "com.docker.compose.project.working_dir"}}' 2>/dev/null | head -1)
  if [ -n "$existing" ]; then
    IFS='|' read -r ex_image ex_status ex_dir <<<"$existing"
    if [ "$ex_dir" != "$ROOT" ]; then
      die "a container named \"$NAME\" is already on this machine (image $ex_image, $ex_status${ex_dir:+, set up from $ex_dir}). To replace it: docker rm -f $NAME (its data folder stays where it is), then run this again. To keep it and run both: add --name kinoteka2 --port 8322"
    fi
  elif (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then
    holder=$(docker ps --filter "publish=$PORT" --format '{{.Names}}' 2>/dev/null | head -1)
    die "port $PORT is already in use on this machine${holder:+ (by the container \"$holder\")}. Choose another one, for example: --port 8322"
  fi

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
  local override="$ROOT/docker-compose.override.yml" names="|" entry name base n volumes="" environment="" service="" propagation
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
    # A disk or a network share that gets mounted under this folder later, or
    # again after an outage, has to appear inside the container too. Docker
    # can pass such mounts on when the folder sits on a shared mount, which it
    # does on any machine run by systemd.
    propagation=$(findmnt -n -o PROPAGATION -T "$entry" 2>/dev/null || true)
    if [[ "$propagation" == *shared* ]]; then
      volumes+="        bind:"$'\n'
      volumes+="          propagation: rslave"$'\n'
    fi
  done
  if [ "$PORT" != 8321 ]; then
    environment+="      KINOTEKA_BIND: \"0.0.0.0:$PORT\""$'\n'
  fi
  # The data folder and the media should belong to the person installing, not to whoever has id 1000.
  local uid=${SUDO_UID:-$(id -u)} gid=${SUDO_GID:-$(id -g)}
  if [ "$uid" != 0 ]; then
    environment+="      KINOTEKA_RUN_AS: \"$uid:$gid\""$'\n'
  fi
  if [ "$NAME" != kinoteka ]; then service+="    container_name: $(yaml_str "$NAME")"$'\n'; fi
  if [ -n "$IMAGE" ]; then service+="    image: $(yaml_str "$IMAGE")"$'\n'; fi
  if [ -e "$override" ]; then
    cp -p "$override" "$override.bak"
    say "Kept your previous settings as docker-compose.override.yml.bak"
  fi
  {
    say "# Written by scripts/install.sh. Yours to edit; after a change run: docker compose up -d"
    say "services:"
    say "  kinoteka:"
    printf '%s' "$service"
    if [ -n "$environment" ]; then say "    environment:"; printf '%s' "$environment"; fi
    if [ -n "$volumes" ]; then say "    volumes:"; printf '%s' "$volumes"; fi
    if [ -z "$service$environment$volumes" ]; then say "    {}"; fi
  } > "$override"
  if [ "$uid" != 0 ] && [ "$(id -u)" = 0 ]; then chown "$uid:$gid" "$override"; fi
  if [ ${#MEDIA[@]} -eq 0 ]; then
    say "No media folders given. Add them later in docker-compose.override.yml (see docker-compose.yml for the form)."
  fi

  # 3. Get the image and start. The published image is fetched; if that is not
  # possible (no network, or nothing published yet), it is built here instead.
  local image
  image=$(compose config --images 2>/dev/null | head -1)
  if [ "$BUILD" = 1 ]; then
    say "Building the image from this source. The first build takes several minutes."
    compose up -d --build
  elif [ -n "$IMAGE" ] && docker image inspect "$IMAGE" >/dev/null 2>&1; then
    say "Using the image $IMAGE that is already on this machine."
    compose up -d --no-build
  else
    say "Fetching the image ${image:-for Kinoteka}."
    compose pull || true
    if [ -n "$image" ] && docker image inspect "$image" >/dev/null 2>&1; then
      compose up -d --no-build
    elif [ -n "$IMAGE" ]; then
      die "the image $IMAGE is not on this machine and could not be fetched"
    else
      say "The image could not be fetched. Building it from this source instead, which takes several minutes."
      compose up -d --build
    fi
  fi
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
    docker exec -it "$NAME" kinoteka setup
  else
    say "(From a terminal, the same wizard is: docker exec -it $NAME kinoteka setup)"
  fi
}

# ──────────────────────────────── systemd ────────────────────────────────

# The release's name for this machine's processor, as `kinoteka-linux-<name>.tar.gz` has it. A 64-bit kernel
# under a 32-bit system (Raspberry Pi OS 32-bit on a Pi 4) runs the 64-bit program: it needs nothing of the system.
release_arch() {
  case "$(uname -m)" in
    x86_64|amd64) echo x86_64 ;;
    aarch64|arm64) echo aarch64 ;;
    armv6l|armv7l|armv8l|armhf|arm) echo arm ;;
    *) return 1 ;;
  esac
}

download() {
  if have curl; then curl -fsSL --retry 2 -o "$2" "$1"
  elif have wget; then wget -q -O "$2" "$1"
  else return 1
  fi
}

# Puts the program for this machine from the latest release on GitHub into $ROOT, checked against the release's
# SHA256SUMS. Fails quietly (to build it instead) where there is no release for this machine or no way to fetch it.
fetch_release() {
  local arch name tmp want got
  arch=$(release_arch) || { say "There is no release of Kinoteka for this processor ($(uname -m))."; return 1; }
  have tar && have sha256sum || return 1
  name="kinoteka-linux-$arch.tar.gz"
  tmp=$(mktemp -d)
  say "Fetching $name from the latest release of $REPO on GitHub."
  if ! download "https://github.com/$REPO/releases/latest/download/$name" "$tmp/$name" \
     || ! download "https://github.com/$REPO/releases/latest/download/SHA256SUMS" "$tmp/SHA256SUMS"; then
    say "The latest release has no $name (or GitHub could not be reached)."
    rm -rf "$tmp"
    return 1
  fi
  want=$(awk -v f="$name" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  got=$(sha256sum "$tmp/$name" | cut -d' ' -f1)
  if [ -z "$want" ] || [ "$want" != "$got" ]; then
    rm -rf "$tmp"
    die "$name does not match the release's SHA256SUMS: it was not installed"
  fi
  tar -xzf "$tmp/$name" -C "$tmp" kinoteka || { rm -rf "$tmp"; die "$name holds no kinoteka program"; }
  install -m 755 "$tmp/kinoteka" "$ROOT/kinoteka"
  rm -rf "$tmp"
}

install_systemd() {
  [ -d /run/systemd/system ] || die "this machine is not run by systemd. Use: $0 container"
  local bin=${KINOTEKA:-} candidate
  for candidate in "$ROOT/kinoteka" "$ROOT/target/release/kinoteka" "$(command -v kinoteka || true)"; do
    if [ -z "$bin" ] && [ -n "$candidate" ] && [ -f "$candidate" ] && [ -x "$candidate" ]; then bin=$candidate; fi
  done
  if [ -z "$bin" ] && fetch_release; then
    bin="$ROOT/kinoteka"
  fi
  if [ -z "$bin" ]; then
    if have cargo && confirm "No kinoteka binary found. Build it from this source now? It takes a few minutes."; then
      (cd "$ROOT" && cargo build --release --locked)
      bin="$ROOT/target/release/kinoteka"
    else
      die "no kinoteka binary found. Download the archive for this machine from https://github.com/$REPO/releases and unpack it into $ROOT, build one (cargo build --release), or set KINOTEKA=/path/to/kinoteka"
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
