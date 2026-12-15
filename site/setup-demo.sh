#!/usr/bin/env bash
# Once, at home: the demo server at https://demo.kinotk.com, on the box that serves kinotk.com.
#
#   bash setup-demo.sh ubuntu@<box IP> -i <key>.pem
#
# The demo server is Kinoteka itself, as main makes it (the image ghcr.io/roman-shuhov/kinoteka:latest), run with
# --demo on the demo library that GitHub publishes beside the site, in /var/www/kinotk/.library. Everyone may look
# and watch; nothing can be changed. The apps open it from Settings, under Demo mode, and their store reviewers too.
# The films kinotk.com's media host keeps (https://media.kinotk.com, filled by the media workflow) are fetched from
# there by the players; the rest are sent by the demo server.
#
# 1. Docker, when the box has none (and, on an ARM box, the means to run the image, which is made for x86_64).
# 2. /usr/local/bin/kinotk-demo, which starts the container, and again when a new image or a new library has come;
#    a systemd timer runs it every 15 minutes. The container's data is in memory: every start sets the demo up anew
#    from the library's demo.json. `sudo kinotk-demo now` starts it again at once.
# 3. demo.kinotk.com in Caddy, passed to the container on 127.0.0.1:8322.
#
# Point demo.kinotk.com at the box first: an A record, proxied through Cloudflare, like kinotk.com. Run it again
# whenever you like: it changes only what is missing or different.
set -euo pipefail
if [ $# -lt 1 ]; then
  echo "usage: bash setup-demo.sh ubuntu@<box IP> [-i <key>.pem] [more ssh options]" >&2
  exit 2
fi
HOST=$1; shift
SSH_OPTS=("$@")
box() { ssh ${SSH_OPTS[@]+"${SSH_OPTS[@]}"} "$HOST" "$@"; }

rc=0; box 'test -d /var/www/kinotk' || rc=$?
if [ "$rc" = 255 ]; then
  echo "Cannot reach $HOST over SSH, so nothing was changed. If the box needs a key: bash setup-demo.sh ubuntu@<box IP> -i <key>.pem" >&2
  exit 1
elif [ "$rc" != 0 ]; then
  echo "$HOST does not serve kinotk.com yet (no /var/www/kinotk): run setup-remote.sh first." >&2
  exit 1
fi

box 'bash -s' <<'REMOTE'
set -euo pipefail
S=; [ "$(id -u)" = 0 ] || S=sudo
CADDYFILE=/etc/caddy/Caddyfile

echo "1/3  Docker"
if ! command -v docker >/dev/null; then
  $S apt-get update -qq
  $S apt-get install -y -qq docker.io >/dev/null
  $S systemctl enable --now docker >/dev/null
  echo "Docker installed."
else
  echo "Docker is there."
fi
PLATFORM=
case "$(uname -m)" in
  x86_64|amd64) ;;
  aarch64|arm64)
    # The image is made for x86_64. An ARM box runs it through QEMU: slower to start, and the demo sends little.
    if ! [ -e /proc/sys/fs/binfmt_misc/qemu-x86_64 ]; then
      $S apt-get install -y -qq qemu-user-static binfmt-support >/dev/null
    fi
    PLATFORM=linux/amd64
    echo "An ARM box: the x86_64 image runs through QEMU." ;;
  *) echo "This box is $(uname -m): the demo's image is made for x86_64." >&2; exit 1 ;;
esac

echo "2/3  The demo server, kept up to date"
$S mkdir -p /var/www/kinotk/.library /var/lib/kinotk-demo
if id kinotk >/dev/null 2>&1; then $S chown kinotk:kinotk /var/www/kinotk/.library; fi
$S tee /usr/local/bin/kinotk-demo >/dev/null <<SCRIPT
#!/usr/bin/env bash
# Keeps the demo server at https://demo.kinotk.com running: starts it, and starts it again when a new image or a new
# demo library has come. Run by kinotk-demo.timer; "kinotk-demo now" starts it again regardless. Made by setup-demo.sh.
set -euo pipefail
IMAGE=ghcr.io/roman-shuhov/kinoteka:latest
NAME=kinotk-demo
LIBRARY=/var/www/kinotk/.library
MEDIA=https://media.kinotk.com
PLATFORM=$PLATFORM
STATE=/var/lib/kinotk-demo/running
if [ ! -f "\$LIBRARY/demo.json" ]; then
  echo "No demo library in \$LIBRARY yet: GitHub publishes it with the site."
  exit 0
fi
docker pull -q \${PLATFORM:+--platform "\$PLATFORM"} "\$IMAGE" >/dev/null || echo "Could not fetch \$IMAGE just now; the one here is used."
if ! image=\$(docker image inspect -f '{{.Id}}' "\$IMAGE" 2>/dev/null); then
  echo "\$IMAGE could not be fetched, and there is none here yet. Is the package public on GitHub?" >&2
  exit 1
fi
library=\$(cd "\$LIBRARY" && find . -type f -printf '%P %s %T@\n' | sort | sha256sum | cut -c1-16)
want="\$image \$library"
running=\$(docker inspect -f '{{.State.Running}}' "\$NAME" 2>/dev/null || echo false)
if [ "\${1:-}" != now ] && [ "\$running" = true ] && [ "\$(cat "\$STATE" 2>/dev/null)" = "\$want" ]; then
  exit 0
fi
docker rm -f "\$NAME" >/dev/null 2>&1 || true
# Nothing of it is kept: the data is in memory, the library is read only, and so is everything else in the container.
docker run -d --name "\$NAME" --restart unless-stopped \${PLATFORM:+--platform "\$PLATFORM"} \\
  --memory 768m --cpus 1 --pids-limit 256 --security-opt no-new-privileges \\
  --read-only --tmpfs /data:rw,size=512m --tmpfs /tmp:rw,size=256m \\
  -v "\$LIBRARY":/library:ro \\
  -e KINOTEKA_DEMO=/library -e KINOTEKA_DEMO_MEDIA="\$MEDIA" \\
  -p 127.0.0.1:8322:8321 \\
  "\$IMAGE" >/dev/null
echo "\$want" > "\$STATE"
echo "The demo server started: image \${image:7:12}, library \$library."
SCRIPT
$S chmod 755 /usr/local/bin/kinotk-demo
$S tee /etc/systemd/system/kinotk-demo.service >/dev/null <<'UNIT'
[Unit]
Description=Kinoteka's public demo at demo.kinotk.com: started, and again after a new image or library
Requires=docker.service
After=docker.service network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/local/bin/kinotk-demo
UNIT
$S tee /etc/systemd/system/kinotk-demo.timer >/dev/null <<'UNIT'
[Unit]
Description=Keeps Kinoteka's public demo up to date

[Timer]
OnBootSec=2min
OnUnitActiveSec=15min

[Install]
WantedBy=timers.target
UNIT
$S systemctl daemon-reload
$S systemctl enable --now kinotk-demo.timer >/dev/null
$S /usr/local/bin/kinotk-demo now

echo "3/3  demo.kinotk.com in Caddy"
if grep -qs '^demo\.kinotk\.com {' "$CADDYFILE" /etc/caddy/sites.d/*.caddy; then
  echo "demo.kinotk.com is in Caddy's configuration already."
else
  $S cp -a "$CADDYFILE" "$CADDYFILE.kinotk-demo-bak"
  $S tee -a "$CADDYFILE" >/dev/null <<'CADDY'

demo.kinotk.com {
	encode zstd gzip
	reverse_proxy 127.0.0.1:8322
}
CADDY
  if $S caddy validate --config "$CADDYFILE" --adapter caddyfile >/dev/null 2>&1; then
    $S systemctl reload caddy
    echo "Caddy now serves demo.kinotk.com and is fetching its certificate."
  else
    $S cp -a "$CADDYFILE.kinotk-demo-bak" "$CADDYFILE"
    echo "Caddy rejected the demo.kinotk.com block, so the previous configuration is back:" >&2
    $S caddy validate --config "$CADDYFILE" --adapter caddyfile 2>&1 | tail -3 >&2 || true
    exit 1
  fi
fi
echo "Done: https://demo.kinotk.com (once its DNS points here, and the library has been published)."
REMOTE
