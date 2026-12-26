#!/bin/sh
# Installs Kinoteka from its release on GitHub as a systemd service, with no
# git and nothing to build: the program for this machine's processor (x86-64,
# 64-bit or 32-bit ARM), checked against the release's SHA256SUMS, put in
# /opt/kinoteka with a user of its own, started now and at every boot.
#
#   curl -fsSL https://github.com/roman-shuhov/kinoteka/releases/latest/download/install.sh | sh
#
# Every release carries this file as install.sh. KINOTEKA_VERSION=0.5.0 takes
# that release instead of the latest; KINOTEKA_REPO=owner/name, a fork's;
# KINOTEKA_BASE_URL, a copy of a release's files somewhere else. Words after
# `sh -s --` go to `kinoteka install` (`--dry-run` shows what it would do).
# Needs Linux run by systemd, curl or wget, tar and sha256sum, and root or
# sudo. Kinoteka reads films with ffmpeg: where it is missing it is installed
# with apt-get, or named for you to install.
set -eu

REPO=${KINOTEKA_REPO:-roman-shuhov/kinoteka}
if [ -n "${KINOTEKA_BASE_URL:-}" ]; then
  BASE=${KINOTEKA_BASE_URL%/}
elif [ -n "${KINOTEKA_VERSION:-}" ]; then
  BASE="https://github.com/$REPO/releases/download/$KINOTEKA_VERSION"
else
  BASE="https://github.com/$REPO/releases/latest/download"
fi

say() { printf '%s\n' "$*"; }
die() { printf 'kinoteka: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

as_root() {
  if [ "$(id -u)" = 0 ]; then "$@"
  elif have sudo; then sudo "$@"
  else die "installing a service needs root: run this as root, or install sudo"
  fi
}

fetch() {
  if have curl; then curl -fsSL --retry 2 -o "$2" "$1"
  elif have wget; then wget -q -O "$2" "$1"
  else die "curl or wget is needed to fetch the release"
  fi
}

[ "$(uname -s)" = Linux ] || die "the release is for Linux; elsewhere, run the container or build it from the source"
# A 64-bit kernel under a 32-bit system (Raspberry Pi OS 32-bit on a Pi 4)
# runs the 64-bit program: it needs nothing of the system.
case "$(uname -m)" in
  x86_64|amd64) arch=x86_64 ;;
  aarch64|arm64) arch=aarch64 ;;
  armv6l|armv7l|armv8l|armhf|arm) arch=arm ;;
  *) die "there is no release of Kinoteka for this processor ($(uname -m))" ;;
esac
have tar || die "tar is needed to unpack the release"
have sha256sum || die "sha256sum is needed to check the release"

name="kinoteka-linux-$arch.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT TERM
say "Fetching $name from $BASE"
fetch "$BASE/$name" "$tmp/$name" || die "the release has no $name, or GitHub could not be reached"
fetch "$BASE/SHA256SUMS" "$tmp/SHA256SUMS" || die "the release has no SHA256SUMS to check $name against"
want=$(awk -v f="$name" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
got=$(sha256sum "$tmp/$name" | cut -d' ' -f1)
if [ -z "$want" ] || [ "$want" != "$got" ]; then
  die "$name does not match the release's SHA256SUMS: nothing was installed"
fi
tar -xzf "$tmp/$name" -C "$tmp" kinoteka || die "$name holds no kinoteka program"
"$tmp/kinoteka" --version >/dev/null 2>&1 || die "the program for $arch does not start on this machine ($(uname -m))"

if ! have ffmpeg || ! have ffprobe; then
  if have apt-get; then
    say "Installing ffmpeg, which Kinoteka reads every film with. On a small board this takes several minutes."
    as_root apt-get update -qq
    as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ffmpeg
  else
    say "ffmpeg is not installed: install it with this system's packages. Kinoteka reads every film with it."
  fi
fi

# The program installs itself: a user of its own, /opt/kinoteka, a unit and a
# settings file, started now and at boot. From a terminal it then offers to set
# the library up right there; the browser does it as well.
if (: < /dev/tty) 2>/dev/null; then
  as_root "$tmp/kinoteka" install "$@" < /dev/tty
else
  as_root "$tmp/kinoteka" install "$@"
fi
