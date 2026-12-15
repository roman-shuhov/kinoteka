title: Support
summary: Help with the Kinoteka apps and server: where to start, and where to ask.
---
## The apps need a server

The Kinoteka apps play the films and shows of a Kinoteka server: a small program that runs on a computer or NAS in
your home and keeps your library. It is free and open source. [Setting one up](/guides/docker/) takes a few minutes;
once it runs, an app on the same network finds it by itself.

To look around first, open **Settings → Demo mode** in the app. It shows this site's [public demo](/demo/): a library of
films in the public domain and open films from the Blender Foundation, to browse and watch. Nothing can be changed
there. Turn Demo mode off to go back to your own server.

## Common questions

**The app does not find my server.** The phone and the server must be on the same network the first time. Type the
server's address on the app's first screen (`http://192.168.1.10:8321`, say) if it is not listed. The guide on
[devices](/guides/devices/) has more.

**Films play away from home?** Once the app has been paired at home, and the server allows it. See
[away from home](/guides/away/).

**Where are Live TV and Online?** They appear in the apps when your server has them: a television subscription's
playlist for Live TV, a provider's library for Online, added in the server's Settings. Both play on the home network.

**A film will not play.** The server converts what a device cannot play as it is; the first seconds of a conversion
can take a moment. If it still fails, the error the app shows is the server's own words: tell us what it says.

## Ask

Open an issue on [GitHub](https://github.com/roman-shuhov/kinoteka/issues): a bug, a film that will not play, a wish.
The apps are published by [TermiT LLC](https://termit.group).
