#!/usr/bin/env bash
# Publishes the built site (dist/, or kinotk-site.tar.gz next to this script) as https://kinotk.com, from a box that
# runs Caddy: the same way termit.group is served.
#
#   bash deploy.sh ubuntu@<box IP> -i <key>.pem     any sudo login on the box; ssh options may follow it
#   SETUP=1 bash deploy.sh ubuntu@<box IP> -i …     the first time: also adds kinotk.com to Caddy (again: reloads Caddy)
#
# A run copies the files to /var/www/kinotk, and that is all it does. A box that does not serve kinotk.com yet is left
# alone: nothing is copied and nothing is changed, unless SETUP=1. That run also adds kinotk.com to Caddy's
# configuration (www.kinotk.com redirects to it) and Caddy fetches the certificate, so point kinotk.com's DNS at the
# box through Cloudflare first (SSL/TLS "Full (strict)", "Always Use HTTPS" off). Works with macOS rsync.
set -euo pipefail
if [ $# -lt 1 ]; then
  echo "usage: bash deploy.sh ubuntu@<box IP> [-i <key>.pem] [more ssh options]   (SETUP=1 the first time)" >&2
  exit 2
fi
HOST=$1; shift
SSH_OPTS=("$@"); NOPTS=$#
SETUP=${SETUP:-0}
cd "$(dirname "$0")"
box() { ssh ${SSH_OPTS[@]+"${SSH_OPTS[@]}"} "$HOST" "$@"; }

# The site itself: a fresh dist/ from the bundle when there is one, whole or in parts (kinotk-site.tar.gz.part-00…).
if [ -f kinotk-site.tar.gz ]; then
  rm -rf dist && mkdir dist && tar -xzf kinotk-site.tar.gz -C dist
elif compgen -G 'kinotk-site.tar.gz.part-*' > /dev/null; then
  rm -rf dist && mkdir dist && cat kinotk-site.tar.gz.part-* | tar -xzf - -C dist
fi
if [ ! -f dist/index.html ] || [ ! -f dist/demo/data.json ]; then
  echo "No built site here: dist/ (or kinotk-site.tar.gz) is missing. Build it with python3 build.py." >&2
  exit 1
fi

if [ "$SETUP" != 1 ]; then
  rc=0; box 'test -d /var/www/kinotk' || rc=$?
  if [ "$rc" = 255 ]; then
    echo "Cannot reach $HOST over SSH, so nothing was changed. If the box needs a key: bash deploy.sh ubuntu@<box IP> -i <key>.pem" >&2
    exit 1
  elif [ "$rc" != 0 ]; then
    echo "$HOST has no /var/www/kinotk: it does not serve kinotk.com yet, so nothing was changed." >&2
    echo "To set kinotk.com up on this box, run it once with SETUP=1." >&2
    exit 1
  fi
fi

if [ "$NOPTS" -gt 0 ]; then
  RSH=ssh   # rsync splits this on spaces; an option with a space in it (a key's path, say) goes in double quotes
  for o in "${SSH_OPTS[@]}"; do case "$o" in *" "*) RSH="$RSH \"$o\"" ;; *) RSH="$RSH $o" ;; esac; done
  rsync -rlptz --delete --exclude '.*' -e "$RSH" dist/ "$HOST":kinotk-site/
else
  rsync -rlptz --delete --exclude '.*' dist/ "$HOST":kinotk-site/
fi

box "SETUP=$SETUP bash -s" <<'REMOTE'
set -euo pipefail
CADDYFILE=/etc/caddy/Caddyfile
WEBROOT=/var/www/kinotk
S=; [ "$(id -u)" = 0 ] || S=sudo

$S mkdir -p "$WEBROOT"
$S rsync -a --delete --chmod=D755,F644 ~/kinotk-site/ "$WEBROOT"/
# Where GitHub publishes too (setup-remote.sh), the folder stays its deploy user's.
if id kinotk >/dev/null 2>&1; then $S chown -R kinotk:kinotk "$WEBROOT"; fi

if [ "${SETUP:-0}" = 1 ] && grep -qs '^kinotk\.com {' "$CADDYFILE" /etc/caddy/sites.d/*.caddy; then
  # Set up already: a reload makes Caddy try for the certificate again at once, say once the DNS points here.
  if $S caddy validate --config "$CADDYFILE" --adapter caddyfile >/dev/null 2>&1; then
    $S systemctl reload caddy
    echo "kinotk.com was already in Caddy's configuration; Caddy reloaded, and tries for the certificate again."
  fi
elif [ "${SETUP:-0}" = 1 ]; then
  $S cp -a "$CADDYFILE" "$CADDYFILE.kinotk-bak"
  $S tee -a "$CADDYFILE" >/dev/null <<'CADDY'

www.kinotk.com {
	redir https://kinotk.com{uri} permanent
}

kinotk.com {
	root * /var/www/kinotk
	encode zstd gzip
	@kept path /demo/media/* /img/* /fonts/*
	header @kept Cache-Control "public, max-age=86400"
	@pages not path /demo/media/* /img/* /fonts/*
	header @pages Cache-Control "public, max-age=600"
	header X-Content-Type-Options nosniff
	file_server
}
CADDY
  if $S caddy validate --config "$CADDYFILE" --adapter caddyfile >/dev/null 2>&1; then
    $S systemctl reload caddy
    echo "Caddy now serves kinotk.com and is fetching its certificate."
  else
    $S cp -a "$CADDYFILE.kinotk-bak" "$CADDYFILE"
    echo "Caddy rejected the kinotk.com block, so the previous configuration is back:" >&2
    $S caddy validate --config "$CADDYFILE" --adapter caddyfile 2>&1 | tail -3 >&2 || true
    exit 1
  fi
fi
echo "Published to $WEBROOT: https://kinotk.com"
REMOTE
