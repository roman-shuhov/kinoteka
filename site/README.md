# kinotk.com

The website: a landing page, the set-up guides, and a live demo of the web client at `/demo`; and the demo server at
`demo.kinotk.com`, which the apps open in their Settings, under Demo mode.

```
site/
  www/          the landing page (index.html, site.css, site.js); build.py fills in its shelf, apps, guides and pictures
  apps.json     the apps beside the demo: an app given its store address links there and shows its QR code at a press, others "Coming soon"
  guides/       the guides, one Markdown file each: a title and a summary, then the text
  demo/
    catalog.py        the demo library: public-domain films (and Big Buck Bunny, CC BY 3.0), with descriptions written for it
    art/              their posters and backgrounds, drawn as SVG and rendered with Chromium
    make-library.py   the library on disk: NFO files, posters, subtitles, a stand-in reel as long as each film, and
                      demo.json, which says how the demo is set up (its libraries, collections, what was watched)
    record.py         sets the real server up as a demo server sets itself up, and records what the web client is told
                      (data.json)
    demo.js           answers the web client's API calls in the browser from that recording
    shots.py          pictures of the demo for the landing page
  build.py      builds everything into site/dist
  deploy.sh     publishes site/dist to a box that runs Caddy
  setup-demo.sh starts the demo server on that box, once
```

## The demo

The demo is the real web client from `web/`, byte for byte, with `demo/demo.js` loaded before it. That script answers
`/api/v1` in the browser from `data.json`: a recording of the real server playing the demo library, with lists,
searches and the home screen worked out the way the server works them out. What a visitor watches, marks or hides is
kept in their browser; anything that would change the server says that the demo cannot. A television in the living
room is played to, for show.

Every film plays a stand-in reel as long as the film (a countdown, then a card saying what the film is), so its page,
its length and "continue watching" read as they would at home; *Big Buck Bunny* plays its real first minute. A new
version of the web client is in the demo at the next build.

## The demo server

The apps cannot use the recording: they open a real server. `demo.kinotk.com` is Kinoteka run as a public demo
(`kinoteka --demo`, see the README) on the same library, set up from the same `demo.json`, so the apps and the web demo
show the same films, collections and "continue watching". The `kinotk.com` workflow publishes the library beside the
site, in `/var/www/kinotk/.library`, and the box starts the server again when a new library or a new image comes.

Once, at home, with the box's SSH key (after `setup-remote.sh`, and with `demo.kinotk.com` pointing at the box through
Cloudflare like `kinotk.com`):

```sh
bash site/setup-demo.sh ubuntu@<box> -i <key>.pem
```

It installs Docker if the box has none, runs `ghcr.io/roman-shuhov/kinoteka:latest` with its data in memory and the
library read only, keeps it up to date every 15 minutes (`sudo kinotk-demo now` does it at once), and adds
`demo.kinotk.com` to Caddy.

## The media host

The films the demo really plays are kept on Cloudflare R2, served at `https://media.kinotk.com` (Cloudflare's own
storage is what its terms allow video from). The media workflow puts them there with `demo/make-media.py` and writes
`media.json`, which says what is kept, with each film's length, picture size and sound. The site's build reads it: a
film kept there gets a stand-in of the same shape in the library, `demo.json` names it, and both the web demo and the
demo server send players to the host for it. Without the host, every film plays its stand-in reel.

Everything on the host fits in 9 GB, so that it stays within R2's free 10 GB: `media.py` gives each film a share by
its length and kind, and its bitrate is held down to it (Blender's films at most 3.2 Mbit/s in 1080p, the old films
0.82 Mbit/s in 720p, with 128 or 96 kbit/s of sound). The listing takes off the host what no film names any more and
says how much it keeps.

## Building

```sh
cargo build                     # the server the recording is made with
pip install pillow fonttools brotli markdown playwright segno && playwright install chromium
python3 site/build.py           # site/dist; --again makes the demo library and its recording anew
```

Making the library needs `ffmpeg` and `npm` (for the posters' typefaces, all SIL OFL). The finished site is about
36 MB, most of it the reels.

## Publishing

kinotk.com is served like termit.group: Cloudflare in front, Caddy on the box behind it. Once the domain's DNS points
at the box (an `A` record for `@` and a `CNAME` for `www`, both proxied; SSL/TLS *Full (strict)*, *Always Use HTTPS*
off), the first run adds the site to Caddy:

```sh
SETUP=1 bash site/deploy.sh ubuntu@<box> -i <key>.pem
```

Later updates are the same command without `SETUP=1`. A box that does not serve kinotk.com yet is left alone.

## Publishing from GitHub

Once, at home, on the computer that holds the box's SSH key:

```sh
bash site/setup-remote.sh ubuntu@<box> -i <key>.pem
```

It publishes the site and adds it to Caddy, as above; then makes a deploy key that can only copy files into
`/var/www/kinotk` on the box (a `kinotk` user held to `rrsync` in that folder: no shell, no sudo), and stores it with
the box's address and host key as the repository's Actions secrets, with `gh`. From then on the `kinotk.com`
workflow builds the site on every push that changes it (or the web client) and publishes it; **Run workflow** in the
Actions tab, or in GitHub's phone app, publishes the branch it is run on. Without the secrets the workflow only
builds the site.
