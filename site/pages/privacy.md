title: Privacy
summary: What Kinoteka's apps, its server and this site know about you, and where it goes.
---
Kinoteka is made so that your library stays yours. This page says plainly what each part of it knows, and who else
sees anything.

## The apps

The Kinoteka apps for iPhone, iPad and Android, published by [TermiT LLC](https://termit.group), collect nothing about
you and send nothing to us. There is no account with us, no analytics, no advertising and no tracking.

An app talks to the Kinoteka server you point it at, your own, and to nothing else, with two exceptions:

- **The release calendar without a server** asks [TMDB](https://www.themoviedb.org) which films are coming out. TMDB
  sees your device's address, as any website does, under [its own privacy policy](https://www.themoviedb.org/privacy-policy).
  Once a server is set up, the calendar asks the server instead.
- **Demo mode** connects to kinotk.com's public demo server, described below.

On the device an app keeps the server's address, the token it was paired or signed in with (in the system's
keychain or keystore), your settings, and the films you chose to keep for watching without the server. Removing the
app removes all of it.

## Your server

Whatever your server knows (your films, what was watched and where, its accounts and devices) stays on your server, on
your own computer. We cannot see any of it. The server asks the internet only for what you turn on: details and
pictures from TMDB, trailers, updates from GitHub, a television subscription's playlist. Its settings say which.

## This site and the demo

kinotk.com, its web demo, demo.kinotk.com and media.kinotk.com are served through Cloudflare, which carries every
request on its way and sees its address, under [Cloudflare's privacy policy](https://www.cloudflare.com/privacypolicy/).
We use what passes through only to run the site.

The site has no cookies, no analytics and no trackers. The web demo remembers what you watched in your own browser
only. The demo server writes nothing down: what is watched there is let go at once, and it starts afresh every time.

## Questions

Ask on [GitHub](https://github.com/roman-shuhov/kinoteka/issues), or through [TermiT LLC](https://termit.group).
