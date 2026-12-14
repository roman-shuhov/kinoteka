#!/usr/bin/env bash
# Once, at home: publishes kinotk.com, and lets GitHub publish it by itself from then on.
#
#   bash setup-remote.sh ubuntu@<box IP> -i <key>.pem
#
# 1. Publishes the site and adds kinotk.com to Caddy (deploy.sh with SETUP=1).
# 2. Makes a deploy key that can do one thing only: copy files into /var/www/kinotk on the box (a "kinotk" user whose
#    key is held to rrsync in that folder; no shell, no sudo, nothing else on the box).
# 3. Stores that key, the box's address and its host key as Actions secrets of the kinoteka repository, with gh.
#
# From then on every push that changes the site or the web client builds it on GitHub and publishes it, and it can be
# published by hand from the repository's Actions tab (or GitHub's phone app) with "Run workflow".
set -euo pipefail
if [ $# -lt 1 ]; then
  echo "usage: bash setup-remote.sh ubuntu@<box IP> [-i <key>.pem] [more ssh options]" >&2
  exit 2
fi
HOST=$1; shift
SSH_OPTS=("$@")
REPO=${KINOTK_REPO:-roman-shuhov/kinoteka}
ADDRESS=${HOST#*@}
cd "$(dirname "$0")"
box() { ssh ${SSH_OPTS[@]+"${SSH_OPTS[@]}"} "$HOST" "$@"; }

if ! command -v gh >/dev/null; then
  echo "This needs GitHub's command line, signed in: brew install gh && gh auth login" >&2
  exit 1
fi
if ! gh auth status >/dev/null 2>&1; then
  echo "Sign GitHub's command line in first: gh auth login" >&2
  exit 1
fi

# The box's host key as this Mac already trusts it, so GitHub talks to the same box and no other.
KNOWN=$(ssh-keygen -F "$ADDRESS" -f "$HOME/.ssh/known_hosts" 2>/dev/null | grep -v '^#' || true)
if [ -z "$KNOWN" ]; then
  echo "This Mac has no host key on file for $ADDRESS: ssh to it once (ssh $HOST), then run this again." >&2
  exit 1
fi

echo "1/3  Publishing the site and adding kinotk.com to Caddy"
SETUP=1 bash ./deploy.sh "$HOST" ${SSH_OPTS[@]+"${SSH_OPTS[@]}"}

echo "2/3  A deploy key that can only copy files into /var/www/kinotk"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ssh-keygen -q -t ed25519 -N '' -C 'kinotk.com, published from GitHub' -f "$tmp/key"
box "PUB='$(cat "$tmp/key.pub")' bash -s" <<'REMOTE'
set -euo pipefail
S=; [ "$(id -u)" = 0 ] || S=sudo
RRSYNC=$(command -v rrsync || true)
if [ -z "$RRSYNC" ]; then
  # Older rsync packages keep rrsync among their examples rather than on the PATH.
  for f in /usr/share/doc/rsync/scripts/rrsync /usr/share/doc/rsync/scripts/rrsync.gz; do
    [ -f "$f" ] || continue
    case "$f" in *.gz) gzip -dc "$f" | $S tee /usr/local/bin/rrsync >/dev/null ;; *) $S cp "$f" /usr/local/bin/rrsync ;; esac
    $S chmod 755 /usr/local/bin/rrsync
    RRSYNC=/usr/local/bin/rrsync
    break
  done
fi
if [ -z "$RRSYNC" ]; then
  echo "The box has no rrsync, so the deploy key was not made. sudo apt install rsync, then run this again." >&2
  exit 1
fi
id kinotk >/dev/null 2>&1 || $S useradd --system --create-home --home-dir /var/lib/kinotk-deploy --shell /bin/sh kinotk
HOME_DIR=$(getent passwd kinotk | cut -d: -f6)
$S mkdir -p /var/www/kinotk "$HOME_DIR/.ssh"
$S chown -R kinotk:kinotk /var/www/kinotk
echo "command=\"$RRSYNC /var/www/kinotk\",restrict $PUB" | $S tee "$HOME_DIR/.ssh/authorized_keys" >/dev/null
$S chown -R kinotk:kinotk "$HOME_DIR/.ssh"
$S chmod 700 "$HOME_DIR/.ssh"
$S chmod 600 "$HOME_DIR/.ssh/authorized_keys"
echo "The kinotk user may copy files into /var/www/kinotk, and nothing else."
REMOTE

# The key works, for its folder.
rsync --list-only -e "ssh -i $tmp/key -o IdentitiesOnly=yes -o BatchMode=yes" "kinotk@$ADDRESS:" >/dev/null
echo "The deploy key reaches /var/www/kinotk."

echo "3/3  Storing the key, the address and the host key with $REPO"
gh secret set KINOTK_DEPLOY_KEY --repo "$REPO" < "$tmp/key"
gh secret set KINOTK_DEPLOY_HOST --repo "$REPO" --body "$ADDRESS"
gh secret set KINOTK_KNOWN_HOSTS --repo "$REPO" --body "$KNOWN"
echo "Done. Pushes that change the site now publish it, and so does Run workflow under Actions → kinotk.com."
