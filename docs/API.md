# Kinoteka API

Everything the web client does goes through this JSON API, so a native app is "just another client". The base path is `/api/v1`.

Errors are `{"error": "message"}` with a 4xx/5xx status. Image and stream URLs inside responses are paths on the same server.

## Finding a server

`GET /api/v1/ping` answers quickly and identifies a Kinoteka server:

```json
{"product": "kinoteka", "name": "Living room", "version": "0.4.0", "id": "08a7b150aacf7a55", "api": 1}
```

A client that still has to sign in gets only `{"product": "kinoteka", "api": 1, "sign_in_required": true}`.

On the home network the server announces itself by mDNS as `_kinoteka._tcp`, under its name (*Server name* in Settings), with the port to use and these TXT entries: `id` (as `/ping` says), `version`, `api` (`/api/v1`) and `code`. An app looks for that first and confirms what it finds with `/ping`.

An app that cannot browse mDNS (a Roku) asks instead: it broadcasts the nine bytes `kinoteka?` over UDP to port 8321 (the server's port), and every server that hears it answers the asker with one datagram of JSON:

```json
{"product": "kinoteka", "name": "Living room", "id": "08a7b150aacf7a55", "address": "http://192.168.2.10:8321/",
 "code": "xu", "api": "/api/v1", "version": "0.4.0"}
```

Both stay inside one network: an app on another one types the code, or the address.

The code is the server's address in a few lowercase letters, for a television's remote: 24 letters, `abcdefghijkmnpqrstuvwxyz` (no `l`, no `o`), standing for the digits 0 to 23 of a number written most significant first. Up to four letters are an address in 192.168.0.0/16, the number being its last two bytes; exactly five, one in 172.16.0.0/12, the number being its last 20 bits; exactly six, one in 10.0.0.0/8, its last three bytes. Digits after the letters are the port; without them it is 8321. `xu` is 192.168.2.10:8321, `xu9000` the same address at port 9000. Upper case, spaces and dashes are to be ignored. An address outside those ranges has no code.

| Call | What it does |
|---|---|
| `GET /connect` | `address` (where other devices at home reach the server: the address the asking browser used, when it is one, else the server's main one) and `code` (`null` where the address has none) |
| `GET /connect/qr.svg` | That address as a QR code, for a phone's camera |

## Who may do what

The server sorts every connection into **home** or **outside** by its address (the README's "Access" section has the rules) and then applies two switches. Depending on them, a request is let through as an admin, let through as a viewer, asked to sign in, or refused:

| Answer | Meaning |
|---|---|
| `403` `{"refused": true, "address", "why"}` | Outside connections are switched off, or (with `devices`) let in only for paired apps. Nothing else is served, not even the web client. `"device": true` marks a paired app its owner has not allowed out yet. |
| `401` `{"sign_in": true}` | Sign in first. |
| `403` `{"admin": true}` | Signed in (or watching at home), but this needs an admin. |
| `403` `cross-site request refused` | A state-changing request carried another site's `Origin`. Apps send no `Origin` and are not affected. |
| `429` | Too many wrong passwords from this address; try again later. |

`GET /auth/me` tells a client where it stands before it tries anything else:

```json
{"product": "kinoteka", "name": "Living room", "zone": "outside", "address": "203.0.113.9",
 "user": null, "role": null, "sign_in_required": true, "can_sign_in": true, "can_manage": false, "can_delete": false, "ui_language": "auto", "home_mode": null, "secure": false,
 "setup_needed": false}
```

`role` is `admin`, `viewer` or `null`; `device` names the paired app asking (`{id, name, outside, share, guest, ends_at}`: whether it hands out guest passes, and for a guest when its pass ends), `null` for anyone else; `can_manage` says whether to show editing and settings; `can_delete` whether to offer deleting a title's files from disk (the owner has switched that on, and this visitor may manage); `ui_language` is the `ui.language` setting, which a client needs before it draws anything; `home_mode` (`open`, `watch`, `signin`) is only told to those who are already in, and so is `settings_pin` (`{set, here}`, see [The settings PIN](#the-settings-pin)). `setup_needed` is true for someone who may manage a server that has no library yet and whose setup was never finished or skipped: a client should offer its setup flow then (see [First-run setup](#first-run-setup)).

| Request | Effect |
|---|---|
| `POST /auth/login` `{name, password}` | Signs in. Browsers get the session as an `HttpOnly` cookie. |
| `POST /auth/login` `{name, password, "token": true}` | For apps: answers `{"token": "…"}` instead of setting a cookie. Send it as `Authorization: Bearer <token>` on every request, including image, stream and HLS requests. |
| `POST /auth/logout` | Ends this session |
| `POST /auth/password` `{current, new}` | Changes your own password; your other devices are signed out |
| `GET /auth/sessions` (`?all=1` for admins) | Signed-in devices: `id`, `user`, `device`, `address`, `last_seen`, `current` |
| `DELETE /auth/sessions/{id}` | Signs a device out (your own; any for admins) |

A public demo (`kinoteka --demo`) answers otherwise: everyone is someone who watches, away from home, with nothing to sign in to. `GET /ping` and `GET /auth/me` say `"demo": true`. Asking how to play a film is answered, always as the file as it is (`direct`, with no qualities to choose), and a film kept on the demo's media host is answered at `GET /files/{id}/stream` with a `302` to it. What a player tells (`POST /items/{id}/progress`, `POST`/`DELETE /items/{id}/played`, `DELETE /hls/{sid}`, `POST /auth/logout`) is answered `204` and dropped. Everything that would change the server, and what only its owner sees (settings, accounts, devices, the TMDB key, `GET /connect`, `GET /cast`, sessions), is refused with `403` `{"demo": true}`. While the demo is being set up at its first start, the API answers `503` `{"demo": true}` with `Retry-After`.

A session ends after thirty days without use. Viewers may use everything under *Browsing*, *Images* and *Playing* below, plus the watched and progress calls; the responses leave out server file paths for them. Everything under *Changing things* and *Server* needs an admin.

## Paired apps

An app pairs once, on the home network, and from then on carries a token of its own. It watches with it, at home and, once allowed, from outside; it never manages anything, and it is never shown a library of photos (those stay on the web client at home). The owner sees every paired app, what it played and from where, and can rename it, allow it out, or unpair it.

| Call | What it does |
|---|---|
| `POST /devices` `{name, platform}` | Pairs this app. Only at home, and only for someone who may watch there. Answers `{token, device, server, outside}` once: keep the token (a `kd_…` string) and send it as `Authorization: Bearer` from then on. `platform` is `ios`, `ipados`, `tvos`, `android`, `androidtv`, `roku`, `webos` (an LG television), `tizen` (a Samsung one), `tv` (any other television's browser)… |
| `GET /devices/self` | For a paired app, each time it is home: `{device, server, outside}`, the same as at pairing without the token. `device` says `share` (it hands out guest passes), `may_let_share` (it could turn that on itself: at home with the home network open, or paired under an admin's account), `share_needs_pin` (turning it on takes the settings PIN), `guest` and, for a guest, `ends_at` |
| `PUT /devices/self` `{share, pin}` | A phone turns its own handing out of guest passes on (where `may_let_share`; with the settings PIN as `pin` where `share_needs_pin`, else `403`) or off |
| `GET /devices` | For admins: every paired app with `user` (the account it was paired under, or `null`), `outside`, `last_seen`, `address`, `outside_seen`, `played`, `guest`, `ends_at`, `share`, and its `recent` log; and `outside` with what the router said |
| `PUT /devices/{id}` `{name, outside, share}` | Renames an app, allows it (`outside: true`) to connect from outside, or lets it hand out guest passes (`share`: a phone or tablet of the household's, never a guest's or a television) |
| `DELETE /devices/{id}` | Unpairs it; its token stops working at once |
| `GET /devices/{id}/log?limit&offset` | What it played, newest first: `at`, `what` (`play`, `television`, or `kept` for a film taken along to watch later), `item`, `file`, `title`, `address`, `outside` |
| `GET /devices/passes` | The guest passes handed out (an admin sees all; a phone allowed to share, its own): `id`, `label`, `lasts`, `made_at`, `made_by`, `ends_at` (`null`: until taken back), `redeem_by`, `redeemed_at`, `state` (`waiting`, `in_use`, `ended`, `lapsed`: never redeemed in time, `unpaired`: its phone was removed) and `device` |
| `POST /devices/passes` `{lasts, label}` | Makes a guest pass: `lasts` is `hour`, `day`, `week` or `always` (until taken back). Answers `{pass, key, link, qr, outside}` once (`qr`: the link as an SVG QR code): `link` is `https://kinotk.com/join#…`, which opens the app with the pass, or its store page first; what follows `#` (base64url JSON: `v`, `server`, `key`, `until`, `outside`, and `home` where it was made at home) never reaches that site |
| `DELETE /devices/passes/{id}` | Takes a pass back; the phone it paired is unpaired at once |
| `POST /devices/redeem` `{key, name, platform}` | A guest's phone redeems a pass's key, from wherever it is (from outside, over the server's own TLS only): it is paired as a guest, allowed out, until the pass ends, and answered as `POST /devices` answers. A key pairs one phone, once; a key nobody redeemed stops working a week after it was made, or when its pass ends if sooner. Wrong keys count against the limits of wrong passwords |

The first phone or tablet paired is allowed out by itself; a television, and every other app, waits for the owner. `outside`, as an app receives it:

```json
{"enabled": true, "addresses": ["home.example.com", "203.0.113.9"], "port": 8321,
 "certificate": "5a2a67c38d6b9ea7…"}
```

From outside, an app connects with HTTPS to one of `addresses` at `port`. The server answers TLS on the same port as plain HTTP, with a certificate of its own that no authority signed: the app trusts exactly the certificate whose SHA-256 (of its DER encoding, in hex) is `certificate`, learnt at home, and nothing else. A paired app over plain HTTP from outside is turned away. `enabled` is false while outside access is off; `addresses` are what the owner typed (`outside.address`) and what the home router says its public address is (asked with NAT-PMP on the network's gateway, see the README). An app that cannot reach home at its home address tries these. The owner gives the address in `outside.address` (`POST /access/outside/lookup` answers `{address}`: the home connection's address, asked of Cloudflare, then ipify, once; nothing is saved), or lets the server ask the router for it (`outside.router`: `off`, as installed; `ask`; `map`, which also has the router forward the port). `GET /access` tells in `from_outside.upnp` (`state`: `on`, `off`, `unknown`, `checking`) whether the router seems to have UPnP: it answered a NAT-PMP question or a search for an internet gateway (SSDP), looked at again when the last look is five minutes old.

## Browsing

| Request | Returns |
|---|---|
| `GET /home` | Libraries, "continue watching", "next up", one row per library, collections. A row of films carries `grouped: true`: a series of films is in it once (see `group=series` below) |
| `GET /libraries` | Libraries with folders, item counts and scan status |
| `GET /items?…` | A page of item summaries: `{items, total, offset, limit, grouped}` |
| `GET /items/{id}` | Full detail: `files`, their tracks, `extras`, `music` (theme first, then soundtrack; play a track with `/files/{id}/stream`), cast, genres, collections, artwork, children. Extras and music that were pulled carry `pulled: true` and an `origin` |
| `GET /genres?library=&kind=` | Genre names with counts, of one library and one kind of title if asked. A count is what `/items?genre=` lists for that name: hidden titles and second copies of a film are not counted |
| `GET /collections` | Collections, by kind (`series`, `studio`, `director`, `actor`, `custom`), then name: `id`, `name`, `kind`, `rule`, `count`, `covers` (up to four posters), for a series whose set TMDB told about its own `poster` and `backdrop`, for a director or actor their portrait as `poster` (the face their credits came with until TMDB is asked), for a studio its `logo`. A studio's or person's `more` lists the posters of their best-known films the library lacks, enough to make three with `covers`. One a scan, a fetch or the server made (`auto`) is listed once it holds two titles; one someone made, whatever it holds |
| `GET /collections/{id}` | A collection's page, see [Collections](#collections) |
| `GET /calendar/counts?ranges=` | The release calendar: how many films came out in each stretch asked (`2019-01-01..2019-01-31,2019-02-01..2019-02-28`, forty at most): `counts` of `{from, to, tmdb, own}`, `tmdb` TMDB's count (rough; `null` where it could not be asked, offline say, and `tmdb_note` says why), `own` the library's, by the day a film came out or, without one, by its year where the stretch holds the whole year. TMDB is asked only while someone looks, and its answers are kept a day (a week for stretches long past). **The calendar of shows**: with `&kind=show` (on this and on every address below that takes it) the same of television shows, by the day each first aired: `tmdb` and `own` count the shows, and the answer says `kind: "show"` (`"movie"` otherwise). A country (`&country=`) then narrows TMDB's shows to those made there, since a show has no day of its own in each country's cinemas; `&director=` is whoever directed or created a show. **Films and shows together**: with `&kind=all` each stretch's films and shows are added up (`kind: "all"`), and each count tells them apart beside the sum: `of: {movie: {own, tmdb}, show: {own, tmdb}}`. Nothing more is asked of TMDB than for the two apart; where it could be asked about one kind only, `tmdb` is that kind's count, and `tmdb_note` says why |
| `GET /calendar/films?from=&to=` | The films of a stretch: `own` (the library's, in the order they came out; pinned films are not among them), `films` (TMDB's forty best known: `tmdb`, `title`, `original_title`, `date`, `overview`, `rating`, `votes`, `poster`, and `item`, the library's film where it has it, with `pinned: true` where that is a pin), `count` (TMDB's count of all of them), `tmdb_note`, and `can_pin`: whether a film the library lacks may be pinned from here (it may, by whoever may watch, an app included, but not by a guest's phone, nor on a server that may fetch nothing: offline, or the public demo). `GET /calendar/picture?path=` sends one of their posters through the server, kept in the cache folder (`&size=` `w185` as a card's, `w342` or `w780`, TMDB's names for how wide). With `&kind=show`: the shows that first aired in the stretch, told the same way (`own` the library's shows, `films` TMDB's, `item` the library's show; `kind: "show"`). `can_pin` is said of films, so it is `false` there; `can_pin_shows` says whether a show the library lacks may be pinned: by whoever may pin a film, where there is a library of shows to pin it in. With `&kind=all`: the films and the shows of the stretch together (`kind: "all"`), TMDB's forty best known of each in one list, the best known of either first (by the number of votes where the calendar is a person's or a title's); every title of `films` says its own `kind` (`movie` or `show`), as the library's own do; `count` is of both, with `counts: {movie, show}` beside it; `can_pin` and `can_pin_shows` say which of them may be pinned. Where TMDB could be asked about one kind only, the other is listed and `tmdb_note` says why. A server from before the calendar of shows takes no notice of `kind` and answers with films and no `kind`, and one from before films and shows were listed together answers a request for both with films and `kind: "movie"`: a client that may be newer than its server tells by that |
| `GET /calendar/films/{tmdb}` | One film TMDB knows, for a look at it before it is pinned: `tmdb`, `title`, `original_title` (where it differs), `tagline`, `overview` (the English ones where the language asked in has none), `date`, `runtime` (minutes), `genres`, `rating`, `votes`, `certification`, `poster`, `backdrop`, `directors`, `cast` (the first eight: `name`, `character`, `picture`); `item` and `pinned` where the library has it, or has it pinned; `can_pin`; and `trailer`. The server starts pulling the trailer (the best TMDB lists, as a pin would get first) the moment the film is asked for, for whoever may pin a film the library lacks: `trailer.state` is `queued`, `running` (with `percent`), `ready` (with `url`: `GET /calendar/films/{tmdb}/trailer`, an MP4 with H.264 and AAC, served with ranges), `failed` (with `why`; asked again two minutes later it is tried again), or `none` (TMDB lists no trailer, which `listed: false` says; the library has the film; or, with `why` saying so, nothing can be pulled or the film is rated for older than the adult PIN lets through: its trailer then plays from its page once it is pinned, where the PIN is asked for; the trailer's own address answers 403 for such a film, also where it came down before the PIN was set). Ask again to see how far it is. A look's trailer goes before every other download and does not wait for the one under way; the eight newest are kept in the cache folder for six hours. TMDB's answer is kept a day. With `?kind=show`, `{tmdb}` is a show's number (TMDB counts its films and its shows apart) and the answer is of the show: `kind: "show"`, `date` the day it first aired, `runtime` an episode's length, `certification` its television rating, `creators` (where a film has `directors`, which is empty here), `seasons`, `episodes` and `networks`; its trailer is pulled the same way, at an address that ends in `&kind=show`; `can_pin` is `false`, and `can_pin_shows` says whether the show may be pinned. Every answer says its `kind`. A client may ask for a title before it is opened (while the pointer or the remote rests on it), so that its trailer is down sooner, and let go of it with the `DELETE` below when the pointer moves on |
| `DELETE /calendar/films/{tmdb}/trailer` | Nobody looks at the film any more: its trailer is not pulled where it still waited for its turn (`stopped` says how many did). One that is coming down is left to finish. `?kind=show` for a show's |
| `POST /calendar/wanted {tmdb, title?, date?, kind?}` | Pins a film TMDB knows that the library lacks (whoever may watch, an app included, but a guest's phone, `403`: it asks for details, trailers and extras, never for a film): a title in the first library of films, `wanted: true`, no file, fetched from TMDB at once, its trailers, extras and theme music queued whatever Settings say. The trailer pulled for a look at it (`GET /calendar/films/{tmdb}`) is the pin's own at once, and one still coming down arrives as the pin's (`trailer_there: true`); otherwise its first trailer goes before every other download, beside the one under way. Answers `{item, created}` (and `fetch_note`, `media_queued`, `media_note`, `trailer_there` when created); a film the library has already, pinned or for real, answers its `item` with `created: false`. A scan keeps a pin; when the film itself arrives (TMDB's id, or before it is fetched its name and year), what was fetched moves to it and the pin goes. **A show** is pinned with `"kind": "show"` (`{tmdb}` is then a show's number): a title of `kind: "show"` in the first library of shows (`400` where there is none), `wanted: true`, with no season and no episode, fetched and given its trailers, extras and theme music the same way; the trailer of a look at the show is its own at once. It stands among the shows until it is unpinned, or until the show itself arrives with an episode to play (TMDB's id; before it is fetched, its name, and its year where its folder says one): what was fetched moves to it and the pin goes. A film and a show of one number are two titles, and two pins |
| `DELETE /calendar/wanted/{item}` | Unpins a film or a show, with everything fetched for it (whoever may watch). 404 for a title that is not a pin |
| Calendar filters | Both calendar calls take `country` (a two-letter code: films by the day they came out in that country's cinemas; `any` or none: by the day each first came out anywhere), `actor` and `director` (TMDB's ids: their films alone), `q` (words of a title) and `genre` (TMDB's number of a genre, one of `GET /calendar/genres`: the titles of that genre alone). With a person or words, TMDB's numbers are exact, films go by the day each first came out, and `country` in the answer is `null`; the library's own are narrowed to the same people and words. A genre narrows either: TMDB is asked for the stretch's titles of it, a person's or a title's list has those of it picked out, and the library's own are those whose genres go by a name TMDB gives it (in any language the library's titles were fetched in). Any genre's number may be asked of any kind: the server reads it as that kind has it (see `GET /calendar/genres`), and a kind that has no such genre lists nothing, with TMDB not asked. A number that is none of TMDB's narrows nothing |
| `GET /calendar/genres` | The genres the calendar can be narrowed to, as TMDB names them in the language of the library's titles, by name: `genres` of `{id, name}` (`id` is what `genre=` takes), `kind`, and `tmdb_note` with an empty list where TMDB cannot be asked. Of films; with `?kind=show`, of shows; with `?kind=all`, the films' genres and those shows alone have (Kids, News, Reality, Soap, Talk). TMDB numbers most genres alike for films and shows, joins some for shows and has some for one kind alone, and the server translates: a film's genre is asked of shows as the joined one that holds it (Action or Adventure as Action & Adventure, Science Fiction or Fantasy as Sci-Fi & Fantasy, War as War & Politics), and a joined one is asked of films as either of its halves. With `&genre=`, a number chosen before (under another kind, perhaps), `chosen` is the one of this list that stands for it, or `null` where these kinds have no such genre: what a chooser shows after the kind was changed. Kept a day. For whoever may watch |
| `GET /calendar/people?q=&role=actor\|director` | People to narrow the calendar to, for a name being typed (two letters or more): the library's own first (`films`, how many of its films are theirs; with `&kind=show`, how many of its shows; with `&kind=all`, of both), then TMDB's, the line of work asked first; each with `tmdb`, `name` and `image` |
| `GET /calendar/key` | The server's TMDB key, for a paired app's own release calendar, used where the app cannot reach the server: `key` (`null` when the server has none, or runs offline) and `source` (`own`, saved in Settings, or `builtin`, that came with this copy). For paired apps only: a browser is refused |
| `GET /search/suggest?field=&q=&kind=` | For the search box. Without `field`: `{fields: […]}`, the fields to offer. With one: `{field, values: [{value, count, term, image}]}`, the values the library's titles have that contain `q`, most titles first; `term` is what to put in the box (`director:"Hayao Miyazaki"`), `image` a person's picture |
| `GET /fetch/progress` | `{running, phase, done, total}`: whether a run over the library is going right now (see [Fetching for the whole library](#fetching-for-the-whole-library)), for a line to show meanwhile. `phase` is `details` (titles being fetched) or `media` (trailers, extras and music coming down, counted in titles); a run is also busy with the series, studios and people of the films (`collections`) and with their videos (`collection_media`), which count no titles: `done` and `total` are 0 then, and a line has something to say only while `done` is less than `total` |
| `GET /people/{id}` | A person and the titles they appear in |

`/items` filters: `library`, `kind` (comma separated: `movie,show,season,episode,album,photo,video`), `parent`, `root` (all episodes of a show), `collection`, `person`, `genre` (a genre's name, or several with `|` between them for the titles of any of them: `genre=Comedy|Family`), `year`, `q` (one search box: every word has to turn up in the title or original title, the year, a name in the cast or crew, the description or tagline, a genre, a studio or a collection the title is in; case and "ё" do not matter; see [The search box](#the-search-box)), `unplayed=true|false`, `hidden=true` (the hidden titles instead, for the owner). Sorting: `sort=title|added|year|rating|taken|index|played|duration|random`, `order=asc|desc`. Paging: `limit` (≤ 500), `offset`.

`group=series` lists a series of films once, by its first film, which carries `series`; `total` counts cards, not films, and `sort=added` puts a series where its newest film belongs. It applies to a plain list of a library (`library`, `kind`, sorting, paging), or of every library's films (`kind` without `library`), where a series with films in two libraries is one card too. With `parent`, `root`, `collection`, `person`, `genre`, `year`, `q` or `unplayed` every film is listed, and the answer's `grouped` says which of the two it was. Show `series.name` and `series.count` on such a card and open `/collections/{series.id}` from it.

Two films that TMDB knows as the same film (the same `tmdb_id`) are copies of one film, in one library or in two; so are two films not fetched yet with the same name and year. Lists leave out all but the copy with the largest file: across the libraries, or within the one a list asks for with `library=`, which so lists its own copy. `copies=true` lists them all. A film's detail carries the ids of its other copies in `copies`, and their files after its own in `files`, each with `copy_item`: the title that file belongs to on disk.

An item summary:

```json
{
  "id": 3, "kind": "movie", "library_id": 1, "parent_id": null, "root_id": null,
  "title": "The Matrix", "original_title": null, "year": 1999, "overview": "…", "tagline": "…",
  "rating": 8.2, "content_rating": "R", "duration": 8160.0, "width": 1920, "height": 1080,
  "index": null, "season": null, "taken_at": null, "added_at": 1765300000,
  "images": {"poster": "/api/v1/images/3", "backdrop": "/api/v1/images/4", "thumb": "/api/v1/items/3/thumb", "logo": null},
  "state": {"position": 754.7, "duration": 8160.0, "played": false, "updated_at": 1765301000},
  "children": 0, "unplayed": null, "root_title": null,
  "series": {"id": 2, "name": "The Matrix", "count": 3}, "languages": ["en", "ru"], "fetched": true
}
```

`series` is the series a film is part of when its library has two or more of its films, and `null` otherwise: films kept together in a folder (numbered or named alike), the set an NFO file names, or the set TMDB keeps a fetched film in; `count` is how many of its films are in this film's library. `languages` are the languages of a film's audio tracks, two-letter codes where the file's tag is a known one. `images.thumb` is the title's wide picture (a film's background, a show's or season's artwork, an episode's own thumbnail or else a frame of it), and `null` where it has none: nothing is cut out of a film to stand for it, so a client writes the title on an empty card. A photo's is the photo, a home video's a frame of it, an album's its cover. `fetched` says the title's details came from TMDB; a film or show without it is one `POST /items/{id}/fetch/auto` can do at one click. `release_date` is the day it came out or comes out ("2099-06-01"), where known. A film pinned from the release calendar says `"wanted": true` (left out of every other title): it has no file, only what was fetched for it (its trailers and extras under `extras`, its theme under `music`), so a client shows it greyed with that day and offers its trailer where Play would be.

Shows contain seasons, seasons contain episodes (`parent_id`), and every season and episode carries the show in `root_id` / `root_title`. For shows and seasons `unplayed` counts unwatched episodes. Albums contain photos and videos.

A hidden title (see `POST /items/{id}/hide`) is left out of every list, row, count and search; its page still opens, with `hidden: true`.

A title kept with a storage service (see [Films kept with a storage service](#films-kept-with-a-storage-service)) carries `source`, the service's id (`"dropbox"`): a film, an episode or a video when every copy of it is kept with that one service, a show or a season when all its episodes are; otherwise the field is left out. A client marks such a title (the web client draws a small cloud at the bottom left of the poster) and plays it as any other. A collection in `GET /collections` carries `source` the same way, when every film of it does.

### The search box

Plain words are found anywhere about a title. A word with a field in front looks in one place only, and a value with spaces goes in quotes: `director:"Hayao Miyazaki"`, `actor:hanks`, `writer:`, `person:` (anyone in the cast or crew), `genre:animation`, `studio:ghibli`, `collection:"Harry Potter"`, `title:`, `year:1994`, `year:1990s` (or `90s`, `90-е`), `year:1980-1989`, `year:2000+`, `year:<1990`, `rating:8+`, `rating:<5`, `is:unwatched`, `is:started`, `is:watched`. Fields may be written in Russian too (`режиссёр:`, `актёр:`, `жанр:`, `студия:`, `год:`, `коллекция:`, `рейтинг:`), may start with `@`, and may stand before their value with a space (`director: nolan`). Every word and field has to match. Something that only looks like a field (`http:`) is a plain word; a field whose value cannot mean anything (`year:soon`) matches nothing.

### Collections

`GET /collections/{id}` answers `id`, `name`, `kind`, `auto`, `rule` (`{q, kind}`: the search it keeps to, or `null`), `overview`, `items` (in order: a series by its parts, the rest oldest first), `poster` and `backdrop` (the set's own where TMDB told about it, a person's portrait and a studio's or person's wallpaper, else a film's), `theme`, `parts`, `facts`, `next`, `people`, `genres`, `set` (TMDB's id of the set), `subject`, `photos` and `extras` (a studio's or person's, see below), `fetched`, `language` (the language its set's story or its studio's or person's life is in) and `jobs` (the downloads of its theme and videos).

- `theme`: `{url, own, from, format}`. `own: true` is the set's own theme (`/collections/{id}/theme`); otherwise the first of its films that has one (`/files/{id}/stream`, `from` the film), or `null`. `format` is the file's extension (`m4a`, `mp3`…), for a player that has to be told.
- `parts`: every film TMDB puts in the set, in the order they came out: `tmdb`, `title`, `year`, `date`, `overview`, `rating`, `poster`, `item` (the library's film, a summary, or `null` for one it lacks) and `upcoming` (not out yet). For a studio, director or actor: their films (the 60 most voted on, and every one the library has), with `votes` and an actor's `role` too.
- `subject`, for a studio's, director's or actor's collection once fetched: `kind` (`company` or `person`), `role` (`studio`, `director`, `actor`), `tmdb`, `name`, `overview` (a studio's story, a person's life; in English where nobody wrote it in the page's language), `facts` (a person's `born`, `died`, `birthplace`, `known_for`, `also_known_as`, `homepage`; a studio's `headquarters`, `country`, `homepage`, `parent`), `image` (portrait or logo) and `language`; otherwise `null`.
- `photos`: a person's photos or a studio's logos, `{id, kind, url}`.
- `extras`: trailers of their films the library lacks, interviews and documentaries about them, `{id, what, label, film, duration, url, poster}`: `what` is `trailer`, `interview` or `documentary`, `film` (`{tmdb, title, year}`) the film a trailer is of. Every one is an H.264 and AAC MP4 at `url`, to play as it is.
- `facts`: `count`, `first_year`, `last_year`, `runtime` (seconds, all its titles together), `rating` (the average), `watched`, `parts` (how many films the set has), `missing` (out, but not in the library), `upcoming`.
- `next`: the title to watch next, one already begun or else the first not yet watched, or `null`.
- `people`: up to 18 people in two or more of its titles: `id`, `name`, `roles` (`director`, `writer`, `actor`), `films`, `image`.

Kinds: `series` (films kept together in a folder, by an NFO or by TMDB's sets), `studio` (made by the server for every studio with two or more of the library's films, and for a well-known studio whose films people look for as one, such as Studio Ghibli, Pixar or Soyuzmultfilm, under its own name), `director` and `actor` (made by the server for the twenty best known of those with two or more of the library's films, ranked by how they are rated and how known they are; an actor is counted in films where they are among the first five on the cast, and someone who directs and stars has the collection of a director) and `custom` (made by someone: picked by hand, or a kept search). A studio's, director's or actor's collection someone deleted is not made again. A collection with a `rule` holds whatever its search finds, and follows the library as it changes.

The set of a series is fetched from TMDB along with its films, once in each language, with its pictures and the posters of the films the library lacks; its theme comes from the theme database when fetches get theme music. `GET /collections/{id}/art/{name}` sends a picture (`poster`, `backdrop`, `image` for a studio's logo or a person's portrait, `part-<TMDB id>`, `?w=` as for images), `GET /collections/{id}/theme` the set's theme.

A studio, director or actor is fetched from TMDB after the films, once a month in the language of most of their films: their story or life, pictures, and the posters of their films the library lacks. When fetches get media too, their theme (the main theme of their best-known film), trailers of their films the library lacks and, with extras, two interviews and a documentary about a person or two documentaries about a studio come from YouTube through yt-dlp, looked for once a month. `GET /collections/{id}/media/{media}` sends one of a page's `photos`, its wallpaper, its theme or one of its `extras` (pictures with `?w=`, videos with ranges); `DELETE` removes one, and a video removed is not taken again.

## Images

Append `?w=<pixels>` to any image URL; the server snaps to 160, 320, 480, 780, 1280, 1920 or 3840 and caches the result.

- `/images/{id}` — an artwork file (poster, backdrop, logo…).
- `/items/{id}/thumb` — what `images.thumb` names: a film's thumbnail or background, an episode's thumbnail, a show's or season's thumbnail, background or poster, the photo itself, an album's cover, and for an episode without a thumbnail or a home video a frame of it (the best-looking of several moments in its first half, cut once and kept). `404` for a film, show or season without such artwork.
- `/items/{id}/photo?w=0` — a photo at full size in a format any client can show (HEIC is converted).
- `/people/{id}/image`.

## Playing

1. Tell the server what the device can decode and ask how to play a file (the file ids are in the item detail under `files` and `extras`):

   ```http
   POST /api/v1/files/12/playback
   {"caps": {"containers": ["mp4", "mkv"], "video": ["h264", "hevc"], "audio": ["aac", "ac3", "eac3"],
             "ten_bit": true, "hdr": false, "max_height": 2160},
    "audio": 1, "quality": "auto", "start": 754.7}
   ```

   `audio` is the track position from the file's `audio` list, `quality` is `auto` or a height such as `720`, `start` is where playback will begin (so the encoder starts there).

2. The answer says which way to go:

   ```json
   {"method": "direct", "url": "/api/v1/files/12/stream?play=9c41…", "play": "9c41…", "variant": "original", "duration": 8160.0,
    "audio": […], "subtitles": […], "chapters": […],
    "qualities": [1080, 720, 480, 360], "quality_kbps": [8383, 4303, 2059, 1141],
    "source": {"width": 1920, "height": 1080, "codec": "h264", "hdr": false, "kbps": 9400, "bytes": 9588000000}, "reasons": []}
   ```

   or

   ```json
   {"method": "hls", "url": "/api/v1/hls/3f9c…/master.m3u8", "session": "3f9c…", "play": "3f9c…", "variant": "5b0e61c2a94d7f33",
    "transcode": {"width": 1920, "height": 1080, "video_kbps": 9000, "hardware": false, "tonemap": false, "segment_seconds": 10.427, "segments": 1093,
                  "copy": true, "audio_copy": false},
    "reasons": ["container mkv is not supported by this device", "audio codec dts is not supported by this device"], …}
   ```

   `qualities` are the heights `quality` may ask for, and `quality_kbps` what a conversion to each sends in a second at most, in the same order: picture and sound as they travel, with what packing them into a transport stream adds. It is what a player on a narrow line weighs them against. A quality comes to at most that rate for the film's length (`quality_kbps × 125 × duration` bytes), which a player can say before anything is asked for. `source` is the film's own picture, with the whole file's bit rate and its size in `bytes`. A quality above what the device says it shows (`max_height`) is the most it shows. Each file in an item's detail carries the same `qualities` and `quality_kbps`, so a page can offer them before anything is asked for.

   `variant` is a word for the picture that goes out: `original` for the file as it is, and for a conversion sixteen hex digits that are the same whenever the same file is converted to the same picture and sound (whoever asks, from wherever in the film, on whichever encoder). The conversion's playlist lists `transcode.segments` pieces, `seg-0.ts` onwards, each `segment_seconds` long but the last; a piece of one conversion is as good as that piece of another under the same `variant`. An app that keeps pieces of a film may therefore answer a player, or a television it drives, with the ones it has. A picture that is passed on untouched (`transcode.copy`, below) has a word of its own, which is never a conversion's: its pieces are as long as the film's keyframes make them.

   - **direct**: `GET` the URL with range requests.
   - **hls**: hand the URL to the platform player (AVPlayer, ExoPlayer/Media3, hls.js). It is a normal VOD playlist of MPEG-TS segments with H.264 + AAC; seeking anywhere is fine. Changing audio track or quality means asking for a new playback and continuing at the same position.

   `transcode.copy` says how the stream is made. `false`: everything is converted, in segments of one length (`segment_seconds`, about four seconds). `true`: nothing about the picture needed converting, so it is the film's own H.264, passed on bit for bit (`width`, `height` and `video_kbps` are then the film's own); the segments start at the film's keyframes and differ in length, `segment_seconds` being the longest. `audio_copy` says the same of the sound, which is otherwise stereo AAC. A device away from home gets a copied picture only when the film is no larger than a conversion may be (the whole file's bitrate against the converter's limit for a picture of that size, 8 Mbit/s at 1080p); a larger film is converted for it as before, and `reasons` says so. A `quality` asked for by name, up to the film's own height, is always a conversion to that quality's rate (`quality_kbps`); `auto`, or more than the film has, leaves the picture as it is where it can be. A player needs to know none of this to play the stream. One that finds it cannot play a copied picture after all asks again with `"force_transcode": true`, which always converts.

3. Subtitles are WebVTT: each entry in `subtitles` has a `url` (`supported: false` marks image-based tracks that cannot be converted).

4. Report progress so "continue watching" and watched marks work, and so plugins hear about playback:

   ```http
   POST /api/v1/items/3/progress
   {"position": 812.4, "duration": 8160.0, "event": "progress"}
   ```

   `event` is `start`, `progress` (every ~10 s), `pause`, `resume`, `stop` or `ended`. An item becomes "played" near its end.

   What was watched where the server could not be reached is told afterwards with `"at"`, when it happened (seconds since 1970; a time ahead of the server's counts as now). The title's place is then set only if nothing newer is known: watched or marked since, the answer is `{"ok": true, "played": false, "stale": true}` and nothing changes. Plugins are not told that a film starts or stops for something that happened more than two minutes ago.

5. When an HLS session is over: `DELETE /api/v1/hls/{session}`. Forgotten sessions stop by themselves after two idle minutes.

6. To show how the film travels, ask now and then (every two seconds is plenty) with the `play` id of the answer:

   ```http
   GET /api/v1/plays/3f9c…
   {"file": 12, "item": 3, "method": "hls",
    "flow": {"bytes": 431958272, "kbps": 6190, "requests": 108, "wait_ms": 3, "ahead": 92.1, "total": 5270000000, "estimate": true}}
   ```

   The server counts what it sends of the film as it leaves: `bytes` since this playback was asked for, `kbps` over the last ten seconds, the `requests` made for it (segments, or parts of the file) and `wait_ms`, how long the last of them took to begin. For a conversion, `ahead` is the seconds of it ready beyond what has been asked for: none left, with a long wait, means the server converts more slowly than the film plays. `total` is what the whole film comes to in this picture, from its first second to its last: the file's own size when it goes as it is, and for a conversion a reckoning (`estimate` is true), which starts at the most the quality's rate allows and is drawn toward what the segments made so far weigh, as an easy film weighs less. A file as it is is counted through the `?play=` in its address; the same address without it is served uncounted. How far away the server is, a player measures itself: the time this call took, there and back. `404` once the playback is let go (`DELETE /hls/{session}`), or six hours after anything last asked for it.

`POST /items/{id}/played` and `DELETE /items/{id}/played` mark a title (or a whole show or season) watched or unwatched.

`POST /items/{id}/aside` takes a title out of "continue watching" (`resume` in `GET /home`) without losing its place: its `state` keeps `position` and says `"aside": true` (said only where it is so), and the title's own page still offers to go on from there. `DELETE /items/{id}/aside` puts it back. Watching it again brings it back by itself; what is told afterwards with `"at"` of a time before it was taken out moves its place and leaves it out. Both answer `{"ok": true, "aside": true|false}`, `aside` being `false` where nothing of the title was begun (there is nothing to take out then), and `404` for a title the library lacks. Whoever watches may ask, an app included. A demo answers `204` and changes nothing.

### Keeping a film on the device

A paired app that may watch away from home may take a film along, to watch where it cannot reach the server:

```http
POST /api/v1/files/12/keep
{"caps": {…}, "audio": 1, "quality": "720", "start": 0}
```

It is answered as for playback (`method`, `url`, `variant`, `transcode`, `subtitles`…), with `total`, what the whole of it comes to in bytes, and `estimate`, whether that is a reckoning. Nothing is counted as watched; the owner sees in the device's log that the film was kept (`what` is `kept`). A film to keep is the file as it is or a conversion, never the film's own picture repackaged (`transcode.copy` is `false` here whatever the file): every piece but the last is `segment_seconds` long, which the rule for `start` below counts on.

- **direct**: fetch the URL by ranges, in the app's own time.
- **hls**: fetch `index.m3u8` beside the master playlist and then every piece it lists. The server converts as the pieces are asked for, so the first of them take as long as converting takes. The conversion is let go after a day in which nothing was asked of it: ask to keep the file again with `start` at the first piece still missing (`start = piece × segment_seconds`), and go on under the new `session` if its `variant` is the same; if it is not, the file or the server's ways have changed, and the pieces kept so far belong to another picture.

`DELETE /api/v1/hls/{session}` when all of it is fetched. `403` for a browser, and for a device the owner has not let watch away from home: keeping a film is taking it out of the house.

### The adult PIN

While the owner has set a PIN, a title rated for anyone older than its age (`PG-13` is 13, `R` and `TV-MA` 17, `16+` and `FSK 16` 16; a rating not understood, or none, counts for nothing), and a title marked by hand, asks for it. An episode or a season counts by its show. Such a title says `"locked": true` wherever it is listed, and the server refuses to play it, send it to a television or keep it (`POST /files/{id}/playback`, `/keep`, `POST /cast/play`, `/cast/away`, and `GET /files/{id}/stream` without the `play` a playback handed out) with `403` and `{"error": "this title asks for the PIN", "pin": true, "item": 42}`, where `item` is the title it is locked as. Music (a theme, a soundtrack) is never locked. A DLNA television does not see a locked title at all.

```http
GET  /api/v1/pin?file=12        → {"on": true, "age": 12, "titles": 14, "unlocked_for": 14400, "open": false, "item": 42}
POST /api/v1/pin/unlock         {"pin": "2468", "file": 12}   (or "item")  → {"ok": true, "item": 42, "until": 1797340000}
```

`open` says whether that title plays for whoever asks without the PIN now: one that needs none, or one they opened. `POST /pin/unlock` opens the title (a show, for an episode) for whoever entered the PIN, for `unlocked_for` seconds: a paired app by its pairing, a signed-in browser by its session, anyone else by their address. A wrong PIN is `403`; five in a row make every next try wait (`429`), half a minute at first, twice as long after each further one, up to an hour, whoever makes it. A client asks for the PIN when the answer says `pin`, or beforehand when a `locked` title is not `open`, and asks again.

For an admin: `PUT /api/v1/pin` `{"pin": "2468", "age": 12}` sets it; while it is set, any change takes the PIN as `current` (`{"age": 16, "current": "2468"}`), and `DELETE /api/v1/pin` `{"pin": "2468"}` takes it off. Every change closes the titles opened. `PUT /items/{id}` takes `"pin": true` to mark a title; an edit that would let a locked title play without the PIN (unmarking it, rating it down) needs `"pin_code"` too, and is otherwise refused as above. A forgotten PIN is taken off on the server's machine: `kinoteka pin --off`.

### The settings PIN

At home, while the home network may manage the server (`home: open`), anyone on the Wi-Fi can change it, guests included. While the owner has set a settings PIN, a browser there watches only, as in `watch` mode, until the PIN is entered in it: managing (everything `Need::Admin`, guest passes included) answers `403` otherwise. A phone gives the PIN to let itself hand out guest passes (`PUT /devices/self`). Admins signed in with a password are never asked, and nothing changes where the home network only watches or signs in.

```http
POST /api/v1/settings-pin/enter   {"pin": "2468"}   → {"ok": true}       (and the cookie kinoteka_settings)
POST /api/v1/settings-pin/leave                     → {"ok": true}       (this browser is locked again)
PUT  /api/v1/settings-pin         {"pin": "2468", "current": "1357"}   → {"set": true, "stopped_sharing": 2}
DELETE /api/v1/settings-pin       {"pin": "2468"}   → {"set": false}
```

`GET /auth/me` says `"settings_pin": {"set": true, "here": "locked"}` to anyone who may watch: `here` is `locked` for a browser at home that has not entered the PIN, `entered` for one that has, and `null` where the PIN decides nothing. `enter` is for such a browser only (`400` for an app, a signed-in account, or away); the cookie it sets lasts until the browser is closed or twelve hours pass without a request. A wrong PIN is `403`, and wrong ones in a row wait as the adult PIN's do (`429`). `PUT` (an admin's) sets the PIN, or changes it given the one set as `current` (a signed-in admin needs none); a browser at home that does so goes on managing, and every other browser enters the new one. Set where there was none, it also stops every phone not paired under an admin's account from handing out guest passes (`stopped_sharing`): one that let itself share while anyone at home could manage may be a guest's. A forgotten PIN is taken off on the server's machine: `kinoteka settings-pin --off`.

### On a television

The server plays on Chromecasts and televisions with Google Cast by itself; an app is only the remote. Anyone who may watch may do this, and adding or removing a television by hand is for admins.

| Call | What it does |
|---|---|
| `GET /cast` | The televisions: `id`, `name`, `model`, `address`, `by_hand`, and `playing` (`null`, or what it plays from here: `item`, `file`, `title`, `state`, `position`, `duration`, `error`, `converted`, `audio`, `subtitle`, `by`, and how the film travels, below; what is no file of the library says which it is instead, with `item` and `file` 0: `portal`, `channel` with `live`, or `clip`, as `POST /cast/play` tells). `state` is `starting`, `buffering`, `playing`, `paused`, `ended`, `stopped` or `failed`; `error` says why it stopped when that did not come from here. `search_failed` says why the server cannot look for televisions, when it cannot. The first call starts the search: ask again a moment later |
| `POST /cast/play` | `{"tv": "…", "file": 12, "start": 754.7, "audio": 1, "subtitle": "s0", "quality": "720"}` plays a file on a television from `start`. `quality` is `auto` (as when left out) or a height: the film is converted down to it. A television that plays something from here already is handed the new film: the same film again from where it is, with another `quality`, `audio` or `subtitle`, is how those are changed. Answers `{"tv": "…", "playing": {…}}`: the television's id, and what it plays as in `GET /cast`. **A film or an episode of the provider's library** is played with `{"tv": "…", "portal": 12, "version": "HD", "start": 0, "quality": "auto"}` in place of `file`: `portal` is its number there (as `POST /portal/play` takes it), `version` one of its versions (the first when left out). It goes to the television as it goes to a browser: the provider's own HLS or MP4 relayed where the television plays it as it is, converted otherwise, and always when a `quality` is named. `playing` then has `portal` (that number), `versions` and `version`, with `item` and `file` 0, and no `audio` or `subtitle`; the place in it is kept as `POST /portal/progress` keeps it. **A channel of live television** is played with `{"tv": "…", "channel": 7, "quality": "auto"}`: the server tunes in for the television as `POST /live/channels/{id}/play` does for a device, and the television is one more viewer of the channel. Its picture is passed on where a television's own player shows it as it comes (H.264 in whole pictures, up to level 4.1 and 1080 lines) and converted where it does not (an interlaced picture is: not every Chromecast shows one), or to the `quality` named; a radio station goes as sound. `playing` then has `channel` (its id) and `"live": true`, with `item` and `file` 0, `duration` 0 and a `position` that only counts up; it is paused and stopped like a film, and `seek` is refused. While the television plays or is paused the channel goes on being fetched for it, and stopping leaves the channel. **One of the server's own short videos** is played with `{"tv": "…", "clip": "<its address>"}`: the address a client plays it from, a video of a collection's page (`url` of one of its `extras`, `/api/v1/collections/{id}/media/{n}`) or the trailer the calendar pulled for a title it was looked at (`trailer.url` of `GET /calendar/films/{tmdb}`). It goes as the file it is where a television plays that, converted otherwise or to the `quality` named, from `start` when one is given; `playing` has `clip` (the address as it was given, from `/api/v1/` on), with `item` and `file` 0, and no place is kept in it. An address that is none of these is refused with `400`. One request names one thing: `file`, `portal`, `channel` or `clip` |
| `POST /cast/control` | `{"tv": "…", "action": "pause"}`: `play`, `pause`, `stop`, or `seek` with a `position` (refused for a channel, which has no place to go to) |
| `POST /cast/tvs` | `{"address": "192.168.3.20", "name": "Bedroom"}` adds a television by its address (`:port` when it is not 8009), once it has answered as one |
| `DELETE /cast/tvs/{id}` | Forgets a television added by hand |
| `GET /cast/media/{key}/{file}` | What a television fetches: the playlist and segments of a conversion, or the file (`film`), and `poster.jpg`, `subtitles.vtt`; of a film of the provider's library that is relayed, its parts by their numbers (`0` first), as `/portal/relay` names them; of a channel, its playlist (`index.m3u8`) and the pieces that lists, with its logo as `poster.jpg`. Needs no sign-in: the key is the television's, for one film, until it stops. Open to every origin, as Google's player on the television reads it from a page of its own. A key handed out by `POST /cast/away` opens nothing without the token of the app it was handed to |
| `POST /cast/away` | An app plays on a television it found itself and drives it, as the server cannot reach that television (away from home, through a VPN into home, or on a network at home the server does not see): the app fetches the film here and passes it on. `{"file": 12, "start": 754.7, "audio": 1, "subtitle": "s0", "quality": "480", "tv": "Hotel TV", "tv_id": "<its Cast id>", "tv_address": "10.0.5.20"}` answers `key`, `item`, `file`, `url` (what to hand the television, under `/api/v1/cast/media/{key}/`), `content_type`, `title`, `subtitle`, `poster`, `start`, `duration`, `converted`, `text` (`url`, `name`, `language`, or `null`), and how the film travels, below. `quality` as for `POST /cast/play`: the app knows what the way home carries, and asks for what fits it. For paired apps only. Where the server reaches that television itself (the same Cast id, or, from home, the same address), it answers `409` with `tv` and `name`, the server's own television, for the app to play on through `POST /cast/play` instead. With `"have": "<variant>"` the app says which picture of the film it holds all of (see Keeping a film on the device): when that is the picture this television would be sent, the answer says `"kept": true`, nothing is converted here, and of the film only a conversion's two playlists (`master.m3u8`, `index.m3u8`) are still answered under the key; the app passes on the pieces it holds, and tells how the television plays as ever. An app that holds some of the picture leaves `have` out, and may pass on the pieces it has when the answer's `variant` is the word they were kept under |
| `POST /cast/away/{key}` | `{"state": "playing", "position": 801.2, "duration": 7200}`: how the television plays, every few seconds and at each change. The place in the film is kept as for a television at home; `ended`, `stopped` or `failed` end it. Answers `ok` with how the film travels, below: what the app has fetched of it as the server counted, for its screen to show beside what it measures itself (the time this call took is how far away home is). Answers `404` once the film is let go: after `DELETE`, or ten minutes in which the app said nothing and fetched nothing |
| `DELETE /cast/away/{key}` | The app stopped the television: the place in the film is kept and the key taken back |

The place in the film is kept by the server while a television plays it: there is no progress to report.

How the film travels is told the same way in `playing`, in the answer of `POST /cast/away` and in that of each `POST /cast/away/{key}`:

```json
{"converted": true, "quality": "auto", "qualities": [1080, 720, 480, 360], "quality_kbps": [8383, 4303, 2059, 1141],
 "transcode": {"width": 1920, "height": 1080, "video_kbps": 8000, "hardware": true, "tonemap": false, "segment_seconds": 4.004},
 "source": {"width": 3840, "height": 2160, "codec": "hevc", "hdr": true, "kbps": 45200, "bytes": 46104000000},
 "flow": {"bytes": 431958272, "kbps": 6190, "requests": 108, "wait_ms": 3, "ahead": 92.1, "total": 5270000000, "estimate": true, "tv_ms": 4}}
```

`quality` is what was asked for (`auto`, or a height), `qualities` what can be asked for (a television is sent 1080p at most) and `quality_kbps` what each sends in a second; `transcode` is the conversion (`null` when the file goes as it is; with `copy` set when it is the film's own picture repackaged, which a television at home is sent where it decodes it, and one an app drives away from home only for a film no larger than a conversion) and `source` the film's own picture. What an app holds of a film is a conversion, so `have` is held against the conversion first: a film the app holds all of is never sent again as its own picture. `flow` counts what the television, or the app that passes the film on, has fetched with its key, as in `GET /plays/{id}`; `tv_ms` is the television's answer to the server's sign of life, there and back, and is not there for a television an app drives. Beside them, `variant` is the word for this picture of the film (`original`, or a conversion's own), and `kept` says that the app driving the television holds all of it and passes on its own: then `flow` counts nothing, and says no `total` for a conversion.

### Televisions without the app (DLNA)

With DLNA switched on, smart televisions, game consoles and players such as VLC or Kodi find the library on the home network as a UPnP media server and play from it, without the app. A television cannot sign in, so these answer only the home network, only while DLNA is on, and never while everyone at home must sign in.

| Call | What it does |
|---|---|
| `GET /dlna` | For admins: whether DLNA is on (`enabled`), whether the server announces itself now (`running`), `error`, `sign_in_at_home` (`true`: televisions are answered by nobody until home connections may watch without signing in), `name`, `named` (the televisions told by address), `location` (the description's address) and `can_convert` |
| Settings | `dlna.enabled` (off unless switched on), `dlna.name` (what televisions list the library as; empty: the server's name), `dlna.announce_to` (IPv4 addresses on the home network: televisions on another part of it, which do not hear SSDP, are told by address every half a minute) |
| `/dlna/…` | UPnP's MediaServer:1, beside `/api/v1`: `description.xml`; the services' descriptions (`ContentDirectory.xml`, `ConnectionManager.xml`, `MediaReceiverRegistrar.xml`) and their `control/` and `event/` addresses; `media/{file}/film.{ext}`, the file as it is, with byte ranges; `media/{file}/tv.ts`, converted to H.264 and AAC in MPEG-TS from where `TimeSeekRange.dlna.org` asks; `art/{item}/poster.jpg`; `subs/{file}/{n}.srt`, subtitles beside a film, in UTF-8 |

Televisions browse folders: `0` the top, `L{id}` a library of films, shows or home videos, `F{id}` a show, a season or a folder, `I{id}` something that plays, `C` the collections, `K{id}` one, `R` the newest sixty. Photos and hidden titles are never listed. A file most televisions cannot play as it is (DTS or TrueHD sound, 10-bit H.264, AV1, VP9) has the converted stream first. Each television that browses or plays is a device of platform `dlna` in `GET /devices`, named by what it says of itself; a film it starts is written in its log as `dlna`, and plugins hear `playback.started` with `television`. It cannot be let out: `PUT /devices/{id}` with `outside: true` is refused.

### The television pages

`/tv/` is a client of this API like any other, for a television's browser and remote. It is made of plain files (`web/tv/`), served like the web client's and as open as they are. Beyond the API it needs two things from the server:

| Call | What it does |
|---|---|
| `GET /tv/` | The pages. `GET /tv` leads there |
| `GET /tv/hello` | `{"product": "kinoteka", "tv": 1, "app": 1}`: a server with television pages is at this address (`tv`), and an app that carries those pages itself may use the API from them (`app`; servers up to 0.4.1 do not say it, and do not allow it). An app's first page asks it before opening them. That page is a file on the television, so the answer may be read from any origin (`Access-Control-Allow-Origin: *`); it says nothing else, not even the server's name |

The web client's own page sends a television's browser to `/tv/` before anything else loads (`web/js/to-tv.js`: by the user agent, or because the browser is too old for the web client), unless the address says `?tv=0` or `?tv=1`, which the web client remembers.

The pages take two things from the address they are opened with. `?shell=webos` or `?shell=tizen` says Kinoteka's app on that television opened them: Back on the first page then leaves the app, and their Settings offer to choose another server (which goes back one page, to the app's own, with `window.name` set to `kinoteka:choose`). `&name=` is what the television pairs as.

An app may also carry the pages in its own package (Kinoteka for Samsung televisions does: Samsung's store takes no app that loads its screens from a server). They are the same files, with `data-inside` on the page and `KT.base` set to the server's address before `KT.boot()`. Its calls then come from another origin, and the server treats them so:

- **`Origin: file://`** (or an empty one, as some sets send) is a file on the device, which no web site can claim to be. Its calls pass the check that refuses other sites, get `Access-Control-Allow-Origin: *`, and a preflight is answered with `authorization`, `content-type`, `range` and `x-kinoteka-app` allowed.
- **`Origin: null`** is what older sets send, and also what a frame of any web site sends. It passes only with the header `X-Kinoteka-App`, which such a frame would have to ask leave for, and a preflight from `null` is never allowed.
- **It only watches**: whoever is asking, such a page has at most the role `viewer`, before it is paired too.
- **Pictures and films** are fetched with no word of the page they are for, so their addresses carry `pass=` with the `pass` of `GET /auth/me` (told to whoever may watch); only then may another origin's page show them (`Cross-Origin-Resource-Policy: cross-origin`). The addresses under `/hls/`, `/live/play/` and `/portal/relay/` need none: the id in them is as hard to guess. `pass` opens nothing by itself.
- **The public demo** is open to every origin, a page of no origin included.

They pair with `POST /devices` (`platform` `webos`, `tizen`, or `tv` for any other browser), keep the token in the browser's own storage, and ask `POST /files/{id}/playback` like every client, saying what the television decodes. Televisions' browsers under-report what they play, so on webOS and Tizen the usual formats (H.264, AAC, MP3, AC-3, E-AC-3, in MP4 or MKV) are taken for granted, and a file that then fails is asked for again as H.264 and AAC in MP4, at 1080p or less. Where the answer to that is the film's own picture repackaged (`transcode.copy`) and it fails as well, the film is asked for once more with `"force_transcode": true`.

### The web client inside an app

An app can show the web client itself rather than pages of its own (Kinoteka's app for Meta Quest does): it opens the server's address in a web view, and the server sees a browser like any other, at home on the same terms. Such an app may hand the page an object, `window.KinotekaApp`, with `platform()` (`quest`), `name()`, `version()` and `chooseServer()`. Where `chooseServer` is there, *Settings → This device* offers **Choose another server**, which calls it: the app forgets the server and goes back to its own first page.

An app may also play the films itself, on a screen of its own (the immersive Kinoteka for Meta Quest puts each film on a large screen in the room, where the page is only a panel). It then adds `cinemaCaps()`, what it plays as it is, as the `caps` of a playback request (in JSON; `""` where the page is to play films itself), and `cinema(json)`. To play a film of the library or of the provider's (not on a television), the page asks `POST /files/{id}/playback` (a provider's film: `POST /portal/play`) with those `caps` as for itself, so that a sign-in, the adult PIN and the demo work as they do for the page, and hands the app:

```json
{"origin": "http://192.168.1.20:8321", "item": 42, "file": 12, "extra": false, "start": 754.7, "portal": false,
 "again": {"url": "http://192.168.1.20:8321/api/v1/files/12/playback", "body": {"caps": {…}, "quality": "auto", "force_transcode": true}},
 "title": "Sintel", "subtitle": "2010", "userAgent": "…", "text": "s0",
 "info": {"method": "direct", "url": "http://192.168.1.20:8321/api/v1/files/12/stream?play=9c41…", "subtitles": [{"id": "s0", "url": "http://…"}], …}}
```

The page has asked the server as the device's own settings say (*Settings → This device*): the sound to start with is `info.audio_selected`, the picture what `quality` asked for, and `text` is the `id` of the subtitles to show from the start (`null` for none). An app that does not know `text` starts without subtitles, as before.

`info` is the server's answer with its addresses made whole. `cinema` answers `true` when the app takes the film; otherwise the page plays it, and lets the conversion go if there was one. The app fetches the film and the subtitles with the page's own cookies and user agent, and tells the page how far it got through `window.KinotekaCinema.report(json)`, `{"item", "file", "position", "duration", "event"}` with the page player's events (`start`, `pause`, `resume`, `progress` every ten seconds, `ended`, `stop`); the page passes each on as `POST /items/{id}/progress`, nothing for an extra. When the film closes the app calls `window.KinotekaCinema.closed(json)`, `{"item", "file", "position", "ended", "session"}`: the page lets the conversion go (`DELETE /hls/{session}`), with any the app asked for itself, `session` (the app asks for one with `"force_transcode": true` when the headset fails at a file after all), and brings its pages up to date. A provider's film (`portal`: `item` is its number in the provider's library, `file` 0) is told to `POST /portal/progress` and its relay let go. `again` is where the app asks for the film converted when the headset fails at it after all, the body with `start` added. An episode that `closed` says `ended` is followed by the next one, handed to the app the same way.

## Live television

A playlist of channels (extended M3U, as subscriptions and tuners give them) is added by an admin; its channels, their guide and what is recorded of them are then everyone's to see. Watching is at home and away alike: away, the server still fetches the channel and relays it. Nothing of this answers on an offline server but `GET /live`, which says so.

The playlist's link and the channels' addresses carry the subscription's key: no answer ever holds one. `host` and `guide_host` say where a playlist and its guide come from.

| Call | What it does |
|---|---|
| `GET /live` | `{"enabled", "sources", "channels", "favorites", "with_guide", "groups": [{"name", "count"}], "recordings_library", "recording", "scheduled", "watchable", "can_manage"}`: whether there is television here (a client shows its tab when `channels` is more than nought), the groups in the playlist's order (`name` `null` for channels in none), the library recordings are kept in, how many are being recorded and how many wait. `watchable` is whether this visitor may tune in (at home or away, on a server that is not offline: the server fetches the channel for the house it is paid for and relays it); `can_manage` whether it may add playlists, hide channels and record. Counts leave hidden channels out |
| `GET /live/channels` | `?group=`, `?ungrouped=1`, `?favorites=1`, `?q=` (any part of a name, in any case, `ё` as `е`), `?ids=3,17,204` (these, to bring a drawn page up to date), `?offset=`, `?limit=` (60; at most 500). Admins may add `?hidden=1` (hidden ones too) or `?hidden=only`. Answers `{"channels", "total", "at"}`; each channel `{"id", "name", "number", "group", "logo", "favorite", "hidden", "radio", "guide", "now", "next"}`, `logo` an address or `null`, `guide` whether the guide has it, `now` and `next` programmes or `null`. `at` is the server's clock, which the guide's times are told by. `?at=` (Unix seconds, a week back to a month ahead) tells `now` and `next` at that moment instead: what every channel shows then, a slice through their schedules; the answer then adds `now`, the server's own clock |
| `GET /live/programmes?q=` | Programmes of every listed channel whose title or subtitle has the words (in their order, in any case, `ё` as `е`), from what is on now onwards, soonest first: `{"programmes", "more", "at"}`, each programme as in a guide with its `channel` (as in `GET /live/channels`, without `now` and `next`). `?limit=` (100; at most 300); `more` says there were more than that |
| `GET /live/channels/{id}/guide?from=&to=` | What a channel shows between two moments (Unix seconds; a day from two hours ago when left out; eight days at most), in order: `{"channel", "programmes", "first", "last", "at"}`, `first` and `last` how far the guide reaches either way, for a client to know which days to offer |
| `GET /live/channels/{id}/logo` | The logo as a PNG at most 320 wide, fetched the first time it is asked for and kept. `404` for a channel without one |
| `POST /live/channels/{id}/favorite`, `DELETE` | A channel among the household's favourites, or no longer |
| `POST /live/channels/{id}/play` | Tunes in: `{"caps": {…}, "quality": "auto", "force_transcode": false}` as for a film (see Playing). Answers `{"play", "url", "method": "hls", "state", "error", "viewers", "transcode", "source", "qualities", "quality_kbps", "quality", "flow", "channel", "at"}`: `url` is a live HLS playlist of this viewer's own, under `/api/v1/live/play/{play}/`. The channel behind it is fetched once for everyone who watches it. `transcode.copy` says the channel's own picture is passed on; with `force_transcode` it is converted. The first time a channel is watched the answer takes a few seconds: what it is made of is learnt from its first seconds. Home network only (`403` otherwise); `503` with the reason when the channel cannot be had (the provider refused it, has no such channel, or sends nothing) |
| `GET /live/play/{play}` | How the stream goes, as above with the channel's `now` and `next`. Asking counts as watching: a viewer neither asking nor fetching for twenty seconds is let go. `404` once it is |
| `GET /live/play/{play}/index.m3u8`, `…/seg-{n}.ts` | The live playlist and its pieces |
| `DELETE /live/play/{play}` | The viewer leaves. With nobody else watching, the channel stops being fetched at once. A client leaves before it tunes in to the next channel |
| `GET /live/recordings` | `{"recordings", "library", "lead", "tail", "at"}`, and for admins `folder`, `free_bytes` and `move_to` (`{"movies": [{"id", "name"}], "shows": [...]}`: the libraries a finished recording can be moved into). In progress first, then what waits, soonest first, then what is done or failed, newest first; a recording moved into another library is no longer listed. Each `{"id", "channel", "channel_name", "logo", "title", "subtitle", "description", "category", "start", "stop", "state", "note", "size", "duration", "item", "thumb", "missing", "created_at", "finished_at"}`; `state` is `scheduled`, `recording`, `saving`, `recorded`, `moving` or `failed`, `note` says what went short (stopped early, a gap), why it failed, or (`moving`) the library it is being moved into, `item` is the title it became in the library once it is there under the programme's name (`null` until then), `missing` that its file is not where it was written. `start` and `stop` are the programme's; recording begins `lead` seconds before and ends `tail` after |

For admins:

| Call | What it does |
|---|---|
| `GET /live/sources` | `{"enabled", "sources", "streams", "recordings_folder", "free_bytes"}`. Each source `{"id", "name", "host", "guide_host", "guide_by_hand", "loaded_at", "error", "on_demand", "refused", "guide_at", "guide_error", "channels", "with_guide", "hidden", "reading"}`: `host` is `null` for a playlist given as a file, `error` and `guide_error` say why the last reading failed (the channels stay as they were), `on_demand` counts films and episodes left out, `refused` entries whose address is not a web address, `reading` is `"playlist"` or `"guide"` while one is being read. `streams` are the channels being fetched to be watched now |
| `POST /live/sources` | `{"url": "…"}` or `{"text": "#EXTM3U…", "name": "…"}`, and `"guide_url"` for a guide the playlist does not name. The playlist is read before the answer, and refused with the reason when it holds no channels (a web page, an expired link); its guide follows in the background. Answers `{"id", "name", "channels", "on_demand", "refused", "guide"}` |
| `PUT /live/sources/{id}` | `{"name"}`, `{"url"}` (read at once) or `{"guide_url"}` (`""` goes back to the one the playlist names) |
| `POST /live/sources/{id}/refresh` | Reads the playlist and its guide again now. They are read again by themselves too: the playlist once a day, its guide twice |
| `DELETE /live/sources/{id}` | The playlist goes, with its channels and their guide. What was recorded stays |
| `GET /live/groups` | Every group: `{"name", "channels", "hidden"}` |
| `POST /live/channels/hide` | `{"hidden": true, "channel": 5}`, or `"group": "Sport"`, or `"ungrouped": true`. A hidden channel leaves every list and has no guide kept; shown again, its guide is read at once |
| `POST /live/recordings` | `{"channel": 5, "start": 1797318000}` records the programme that starts then, as the guide tells it; without `start`, what is on now; `{"channel": 5, "minutes": 90}` the next so many minutes, for a channel the guide does not cover. Asked twice, it is recorded once. Answers the recording. `400` for a programme that is over |
| `POST /live/recordings/{id}/stop` | Ends a recording in progress and keeps what there is |
| `POST /live/recordings/{id}/move` | `{"to": "movies"}` or `{"to": "shows"}`, with `"library"` for another than the first of its kind: a finished recording goes into a library of films or of shows, named as that library's scan reads it. A film is `Title (Year)` (its year where the guide says it plainly, "(Россия, 1997)"); an episode goes under its show, its season and number where the guide gives them ("2 сезон 5 серия", "Выпуск 12", "S01E05"), else the year it was on as its season and the next number in it, with an `.nfo` beside it holding its name, the day it was on and what the guide said. The guide's marks ("Х/ф", "(16+)") are left out. Answers the recording, `moving`: it is moved in the background (copied first where the library is on another disk) and leaves the list once it is there; the scan makes it a title and its details (a show's, for an episode) are fetched from TMDB. `400` for one that is not finished or was moved already; a move the server stopped in the middle is asked for again |
| `DELETE /live/recordings/{id}` | One that waits is not made; one in progress is thrown away; one that is done is deleted from disk |

| `GET /live/series` | The series recorded every week: `{"series", "at"}`, each `{"id", "channel", "channel_name", "logo", "title", "weekdays", "minute", "slack", "file", "library", "show", "created_at", "upcoming", "missing", "guide_until", "recorded", "channel_gone"}`. `weekdays` are the days it is usually on by the server's clock (0 is Sunday; `[]` any day), `minute` the minute of the day it usually starts (`null` any time), `slack` how many minutes either side an airing may start and still be it. `upcoming` are its airings in the guide from now on, each `{"channel", "channel_name", "title", "subtitle", "description", "start", "stop", "recording": {"id", "state"} or null}`. `missing` is the moment an airing was due, when the guide already reaches that day and has none of it around then (`null` otherwise): a client warns of it. `show` is the show its recordings became in a library of shows, once one was scanned. Whoever may watch sees them |
| `POST /live/series` | `{"channel": 5, "start": 1797318000}`: records the programme that starts then every week from now on. Its name (without the guide's marks, numbers and age ratings: "МастерШеф. 12 выпуск" is "МастерШеф"), the day and the time are what is looked for; the airing itself and every other the guide has are written down at once, and the guide is looked through again each time it is read and every quarter of an hour. Asked twice, made once. Answers the series |
| `PUT /live/series/{id}` | Any of `{"weekdays": [6], "minute": 600 (-1: any time), "slack": 180 (0 to 720), "file": true, "library": 3 (0: the first library of shows)}` |
| `DELETE /live/series/{id}` | No longer recorded: what it wrote down and is not being recorded yet goes; what was recorded stays |

A recording a series made has `series` (its id; `null` for one made by hand). Once done it is filed by itself into the series' show in a library of shows (as `POST /live/recordings/{id}/move` with `"to": "shows"` would, under the series' name), unless the series says `"file": false`; it stays listed under `GET /live/recordings` as `moved`, with `item` the episode it became. An airing of a series taken off by hand (`DELETE` while it waits) is not written down again. A show's `GET /items/{id}` carries `airings`, the coming airings of every series filed into it, as in `upcoming` with `series`: a client shows them as titles to come, leading to the channel's guide. `GET /live` adds `series` (how many) and `series_missing` (how many miss their next airing). Plugins hear `series.missing` (`{"id", "title", "channel", "due"}`), and `recording.scheduled` carries `series`.

Settings: `live.recordings_dir` (an absolute folder the server can write to; `GET` says the one in force), `live.record_early_seconds` and `live.record_late_seconds` (0 to 3600; 60 and 180 when unset).

A recording is written as the channel sends it and joined into one Matroska file, `<folder>/<channel>/<title> (<date> <time>).mkv`. Its folder is the library `recordings_library` (made, as a library of home videos, the first time something is recorded), where it becomes a title named as the programme was, with its description as the overview and the channel as the studio, held against later scans.

## A provider's library of films

Some providers sell a library of films and series with their channels (a "portal", or VPortal). An admin gives the server its line, `portal::[key:KEY]http://…/api/v1/`; the server then asks the portal for whatever a client asks it for, and gives every film, folder, season and picture a number of its own. No answer holds the key or any address the portal gave: pictures and films come from the server's own addresses. It opens at home and away alike: away, the server still fetches and relays every film, so the provider sees only the house. Everything here answers `403` on an offline server, but `GET /portal`.

What the portal lists (`items`, `children`) are each `{"id", "kind", "title", "year", "description", "duration", "age", "adult", "picture", "poster", "position", "watched"}`: `kind` is `folder` (a section's folder, or a season), `film` (a film or an episode) or `series`; `duration` is in minutes, as portals give it; `age` the age it is for (`16`), `picture` the portal's wide picture where it has one, else its poster, and `poster` the other way round, both server addresses or `null`; `position` where it was left off, in seconds, and `watched` whether it was seen to its end. Films and series the portal marks as for adults are left out unless the setting `portal.adult` is on.

| Call | What it does |
|---|---|
| `GET /portal` | `{"set", "watchable", "at_home", "offline", "can_manage"}`, for admins `host` and `adult`, and for all but a guest's phone `libraries` (the libraries of films a film can be saved into, `[{"id", "name"}]`) and `can_save`: whether there is a library here (a client shows its tab when `set`), and whether this visitor may open it (at home or away, on a server that is not offline; `at_home` says only where it is asked from) |
| `GET /portal/root` | The portal's first page: `{"title", "sections": [{"id", "title", "picture"}], "filters": [{"title", "by", "choices": [{"id", "title"}]}], "search"}`. `by` is what a filter goes by (`genre`, `years`); `search` whether the portal searches |
| `GET /portal/list?id=` | A page of a section, a filter's choice or a folder: `{"title", "items", "next", "count"}`. `next` is the number of the next page (asked for the same way), `null` on the last. A season's episodes are asked for with the series and the season too, `?id=…&series=…&season=…`, so that each knows where it belongs |
| `GET /portal/search?q=` | Films and series the portal finds by name: `{"items"}` |
| `GET /portal/item/{id}` | A film's or a series' page, asked of the portal each time (its address may be good for a while only). A film adds `playable` and `versions`, the names of the versions the portal gives it in (`["HD", "SD"]`, the one played by default first), and for all but a guest's phone `save`, its latest save (see `POST /portal/save`) or `null`. A series adds `children` (its seasons as folders, or its episodes where it has no seasons), `next` (as for a list) and `last`, the episode watched last. An episode says `series`, `series_title` and `season` |
| `GET /portal/continue` | What was left off, newest first: `{"items"}`, films not seen to their end and of each series its episode watched last. What was taken out of the row (below) is left out |
| `POST /portal/item/{id}/aside`, `DELETE /portal/item/{id}/aside` | Takes a film out of what `GET /portal/continue` lists, or puts it back: `{"ok": true, "aside": true\|false}` (`false`: nothing of it was begun). A series goes out whole, by its own number or by any of its episodes'. Where the household got to stays (`last` of the series, `position` of a film), and `POST /portal/progress` for it brings it back by itself. Whoever watches may ask |
| `GET /portal/picture/{id}` | A picture as a JPEG at most 480 wide, fetched the first time it is asked for and kept. `404` when the portal had none to give |
| `POST /portal/play` | `{"id": 12, "version": "HD", "caps": {…}, "quality": "auto", "audio": null, "start": 0, "force_transcode": false}`, as for a film (see Playing). Answers as `POST /files/{id}/playback` does (`method`, `url`, `play`, `duration`, `audio`, `audio_selected`, `qualities`, `quality_kbps`, `source`, `transcode`, `reasons`), with `versions`, `version`, `position` and `how`: `relay-hls` (the provider's HLS, relayed: `transcode.copy` and `transcode.relayed`), `relay-file` (`method` `direct`: the file, relayed with ranges) or `convert` (a conversion, `session` to close with `DELETE /hls/{sid}`). A relayed film has `relay`, its number |
| `GET /portal/relay/{relay}/{n}` | The parts of a relayed film: `0` is what `url` names; the playlists it leads to name only the server's own addresses (`1`, `2`…, relative). A range asked for is passed on. `404` once the film was closed, or after six hours unasked |
| `DELETE /portal/relay/{relay}` | The film was closed |
| `POST /portal/progress` | `{"id", "position", "duration"}`: where it was left off, in seconds |
| `POST /portal/match` | `{"films": [{"tmdb", "title", "original_title", "year"}]}`, films TMDB knows (the release calendar's): `{"found": {"<tmdb>": <number>}, "pending": [<tmdb>…], "error"}`. A few films are looked up in the portal at a time, by their names and year; `pending` are the ones still to be looked up, to ask about again. What was found out is kept for a week. With `"kind": "show"` beside `films`, these are shows (the calendar of shows'), looked for among the portal's series and kept apart from the films |

For admins:

| Call | What it does |
|---|---|
| `PUT /portal/source` | `{"line": "portal::[key:…]http://…/api/v1/"}` sets the library (the brackets may be written `%5B` and `%5D`); `{"adult": true}` lists what the portal marks as for adults. A line that is not a portal's is refused with what one looks like. A line pasted into `POST /live/sources` sets the library too, and answers `{"portal": true, "host"}` |
| `DELETE /portal/source` | The library goes. Where films were left off is kept, for when it is back |
| `POST /portal/check` | Asks the portal a step at a time and says what it found: `{"ok", "lines": [{"ok", "text"}]}`, `ok` `null` for a line that only says something. Its words hold neither the key nor an address |
| `POST /portal/save` | Whoever may watch, an app included, but a guest's phone (`403`, as for `GET /portal/saves` and `DELETE`): `{"id", "version", "library"}` saves a film into a library of films (`library` one of `GET /portal`'s `libraries`, the first by default), after those waiting: its picture and sound copied into `<folder>/Title (Year).mp4` (H.264 and AAC) or `.mkv`. Answers the save `{"id", "ref", "title", "year", "version", "state", "progress", "bytes", "item", "error", "created_at", "finished_at", "library", "total", "speed", "eta"}`; `state` is `waiting`, `saving` (`progress` 0 to 1, and 0.999 while the file is being closed; it stays 0 for a film whose length the portal does not say. While it is the one being saved it also says `bytes`, written so far; `total`, what the whole is reckoned to weigh; `speed`, bytes a second over the last ten seconds; and `eta`, seconds left at the pace of the last minute. Each of the three is `null` until it can be told, and on every other save), `placed` (in its folder, being scanned), `done` (`item`, the title it became, whose details, trailer and extras are fetched then), `failed` (`error`) or `cancelled`. One waiting or being saved is answered as it is; `409` for a film the library has already |
| `GET /portal/saves` | `{"saves"}`: what is being saved and waits, then the newest |
| `DELETE /portal/saves/{id}` | One that waits is not saved; one being saved stops, and what there was of it goes; one that is over is forgotten (the file stays) |

The portal is asked by `POST` of JSON with the key, a device's address and the program's name (`key`, `mac`, `app`), as the players that speak it ask; then with the key alone; then as a form. The way it answers is remembered, and kept when only the key changes.

## Films kept with a storage service

An admin connects an account at a storage service once, and gives folders of it to libraries of films or shows. A folder there is written as a library's folder, `cloud:<source>/<folder>` (`cloud:3/Films`; `cloud:3` is all the account lets the app see), in `paths` of `POST /libraries` and `PUT /libraries/{id}`, which take one only for `movies` and `shows` and only of a source that is connected. What a scan finds there are items like any other (see `source` above), with files whose `path` begins `cloud:`; `/files/{id}/stream`, `/files/{id}/playback`, subtitles, pictures and stills answer for them as for files on a disk, the server fetching from the service the ranges a player asks for. All of these are for admins:

| Request | Returns |
|---|---|
| `GET /cloud` | `{"services": [{"id", "name", "key"}], "sources", "off", "every"}`. `services` are the services an account can be connected at (`dropbox`); `key` says that this copy has the key of an app there, so that none is asked for. `off` is `"offline"` on a server that may contact nothing (then nothing can be connected), else `null`; `every` the setting `cloud.every`. Each of `sources` is `{"id", "service", "service_name", "name", "account", "state", "note", "created_at", "listed_at", "folders"}`: `name` and `account` the account's name and e-mail as the service tells them, `state` `ok` or `refused` (the service lets the server in no longer: `note` says so, and the account is to be connected again), `listed_at` when a folder of it was last listed, and `folders` those in libraries, `[{"library", "library_name", "kind", "path", "folder", "films"}]`, `films` how many films (or episodes) of the library are kept there. Nothing that reads the account is in any answer |
| `POST /cloud/begin` `{"service", "app_key"}` | Begins a sign-in: `{"id", "url", "service", "service_name"}`. `url` is the service's own page, for the admin's browser to open: it asks whether the app may read the account's files and then shows a code (Dropbox's code flow with PKCE and no page to come back to, so the server needs no address the service could reach; reading only is asked for). `app_key` is the key of the app at the service that asks, left out where `services` says `key`. A sign-in begun and not ended is forgotten after half an hour (the service's code itself is good for a few minutes, once) |
| `POST /cloud/finish` `{"id", "code"}` | Ends it with the code the service showed: `{"id", "service", "name", "account", "again"}`, `id` the source's. An account connected before is the same source again (`again: true`), with its folders as they were. A code the service refuses is `400` with its reason, and the sign-in stays open for the next one its page shows |
| `GET /cloud/{id}/folders?folder=` | The folders inside a folder of the account, to choose from: `{"source", "folder", "path", "parent", "dirs"}`. `folder` is asked without regard to case, as the service names files; `path` is what to give a library, `parent` the folder above (`null` at the top) |
| `DELETE /cloud/{id}` | Forgets the account: `{"ok", "libraries"}`, the libraries its folders were taken out of, which are scanned at once, so that the titles found there go. Nothing at the service is touched |

The setting `cloud.every` (`GET`/`PUT /settings`) is how many minutes pass between the server's asking whether anything changed in those folders (15 by default, 1440 at most; `0`: only when a library is scanned). A library whose folder changed is scanned. A scan that cannot list a folder there removes nothing for it, and says so in the library's `scan.error`. `DELETE /items/{id}/disk` refuses a title kept there (`403`): the server only reads at the service.

## Changing things

| Request | Effect |
|---|---|
| `POST /libraries` `{name, kind, paths}` | Add a library (`kind`: `movies`, `shows`, `photos`, `homevideos`) and scan it. A library of films and one of shows may be given the same folder: each takes what is its own there (a folder with a season's folder or with episodes named `S01E02` is a show). After a scan the server gives the library of shows the shows it finds next to a library's folder or among a films library's films, as more of its folders (the first library of shows, or one made for them), unless the setting `libraries.find_shows` is off. A folder taken out of a library of shows, or removed with it, is not given to one again. Adding by hand a folder of a library the server has just made answers with that library's `id`, under the name given. |
| `PUT /libraries/{id}`, `DELETE /libraries/{id}` | Rename / change folders / remove |
| `POST /libraries/{id}/scan`, `POST /scan` | Scan one library / all of them; `GET /scan/status` reports progress |
| `GET /fs/browse?path=` | Folder names on the server, for a folder picker: `{path, parent, dirs, media_files, kind}`, `path` the folder by its real path (links followed), `parent` the one above it, `kind` a guess at what the folder holds. Where the server runs on Windows, `/` is the computer and `dirs` its drives (`C:`, `D:`), a drive is `C:/` with `/` above it, and every path has `/` between its parts |
| `PUT /items/{id}` | Edit `title`, `original_title`, `year`, `overview`, `tagline`, `rating`, `content_rating`, `studio`, `release_date`, `genres`. Edited fields are locked against scans; `{"unlock": ["title"]}` releases them |
| `POST /items/{id}/images/{kind}` | Upload artwork (multipart field `file`; `kind`: `poster`, `backdrop`, `logo`, `banner`, `thumb`) |
| `PUT /images/{id}/select`, `DELETE /images/{id}` | Choose which artwork is shown / remove uploaded or fetched artwork |
| `POST /collections` `{name, overview, rule?}`, `PUT`/`DELETE /collections/{id}` | Manage collections. `rule: {q, kind}` keeps a search as a collection (`{"q": "genre:animation year:1980s", "kind": "movie"}`); an empty `q` in a `PUT` makes it a plain collection again. `{name, kind, tmdb?}` with `kind` `studio`, `director` or `actor` makes one of everything of theirs, `tmdb` their TMDB id where they were chosen from TMDB; it answers `{id, existing}`, `existing: true` with the one there is already. TMDB is asked about them in the background |
| `GET /collections/candidates?kind=&q=&only=` | Whom one could make a collection of (`kind`: `studio`, `director`, `actor`): `library` (the library's own, the most films first: `name`, `films`, `image`, `tmdb`, `collection`) and, once two letters are typed, `tmdb` (whoever TMDB knows by the name, the library's own left out: `tmdb`, `name`, `image`, `department`, `known_for`, `country`), `tmdb_note` saying why TMDB could not be asked. `collection` is the id of the one they have already. `only=library` or `only=tmdb` answers one list, so the library's can show at once. Pictures from TMDB come through `GET /collections/candidates/picture?path=` |
| `POST /collections/{id}/items` `{item_id}`, `DELETE /collections/{id}/items/{item}` | Add / remove a title. A title taken out of a kept search stays out |
| `POST /collections/{id}/fetch` | Fetch a series' set from TMDB again (story, pictures, every film of it) and look for its theme; answers `{ok, theme}`, `theme` saying whether a download was queued. For a studio, director or actor: the library looked through for their films again (offline too), who they are and their films fetched again, and their theme, trailers, interviews and documentaries looked for now; answers `{ok, queued, note, found, films, added}` (`note`: why TMDB or YouTube could not be asked; `films`: how many of theirs the library has, `added` how many joined). `{"videos": false}` leaves the videos out and answers even when TMDB cannot be asked |
| `DELETE /collections/{id}/media/{media}` | Take a picture, video or the theme off a studio's or person's page; a video is not taken again |
| `POST /items/{id}/hide`, `DELETE /items/{id}/hide` | Hide a title from every list, row and search, for everyone, or show it again; for what cannot be deleted. A hidden show hides its seasons and episodes, a hidden album its photos |
| `GET /items/{id}/fetch/search?q=&year=&language=`, `POST /items/{id}/fetch` `{tmdb_id, language?}` | The opt-in TMDB fetch. Without `q` the title is looked up by its own name, then by its original title and by the name its file has. Each name is also tried in plainer forms (without a number in front, without what stands in brackets, by the part in front of a dash or colon), and so is a `q`, which may be a pasted file name: a year in it is used when no `year` is given. The search answers `query` (the name that found something), `year`, `results`, and the language in use: `language` (a tag such as `ru-RU`), `language_name`, `language_auto` (the title's own name decided it) and `languages` (`tag`, `name`) to choose from. `language` in the request sets one for this fetch only; otherwise the `tmdb.language` setting decides. The fetch answers `title`, `language`, `from_english` (pieces of text TMDB lacked in that language and that were taken in English), `images`, `people`, `episodes`, `warnings` |
| `POST /items/{id}/fetch/auto` | One title at one click: its details, if it is plain which title it is, and the media a fetch also gets. Answers `{fetched, why, media_queued, item}`; with `fetched: false`, `why` says why it was left alone, and `fetch/search` is the way to choose |
| `GET /fetch`, `POST /fetch/run` `{again?, media_again?}`, `POST /fetch/stop` | The fetch for every film and show: where it stands, one run now, stop the run. See [Fetching for the whole library](#fetching-for-the-whole-library) |
| `GET /items/{id}/pull` (`?refresh=1`) | What can be pulled for a movie or show: `videos` (`key`, `name`, `kind`, `extra_type`, `official`, `height`, `language`, `published`, `have`, `suggested`), `theme` (`key`, `have`) or `null`, `notes`, `downloader` (yt-dlp's version, or `null` when it is not installed) and this title's `jobs` |
| `POST /items/{id}/pull` `{videos: [key…], theme: bool}` | Queue downloads of listed videos and/or the theme; answers `{queued: [job…]}` |
| `GET /items/{id}/disk` | What deleting this title from disk would remove: `files` (`path`, `size`, `what`: `film`, `extra`, `music`, `subtitles`, `notes`, `picture`), `bytes`, `titles` (how many titles it covers: a show's seasons and episodes count), and `cannot`, the reason it cannot be done as things stand (switched off in Settings, a folder the server may not change) or `null`. For a film, show, season, episode, video or photo |
| `DELETE /items/{id}/disk` | Deletes those files for good, then the folders that are empty after it, and takes what is gone out of the library. Answers `{deleted, bytes, folders, kept: [{path, why}], gone}`; `gone` says the title itself is out of the library. Refused with 403 and the reason while `cannot` is set. Files outside the library's folders, and files the scanner did not read for this title, are never touched |
| `GET /pulls` (`?item=`) | Download jobs: `id`, `item_id`, `what` (`video`, `theme`; `look` for the trailer of a film looked at on the release calendar, with `film`, TMDB's id of it, and `item_id` 0), `key`, `name`, `state` (`queued`, `running`, `done`, `failed`, or `stopped` when the run it belonged to was stopped before its turn), `auto` (queued by a run over the library; such a job waits for the ones someone chose), `now: true` (wanted at once, a look's trailer or a pinned film's first: it goes before every other job and comes down beside the download under way, where everything else comes one at a time), `percent`, `error` |
| `DELETE /files/{id}` | Remove an extra or theme that was pulled. Files from a library folder cannot be removed |
| `POST /items/{id}/actions/{plugin}` | Run a plugin's action on an item |

### Fetching for the whole library

A run goes over every film and show in the movie and show libraries. First their details: a title without any is looked up on TMDB and fetched in the language the `tmdb.language` setting gives it, and a title whose details are in another language than is wanted now is fetched again, except one fetched with a `language` of its own. A title is fetched only when one answer is plainly it (the README's "For every film and show" has the rule); the rest are left as they are. Then their media, if the setting `fetch.media` names any (`trailer`: the one that leads the list; `extras`: every video TMDB lists; `theme`: the theme song): title by title, each ticked off when its downloads are through, so that a later run only takes on what is new.

`POST /fetch/run` starts one run. With the setting `fetch.auto` on (it is off unless someone turns it on) a run also starts after each scan, and `PUT /settings` starts one when it switches `fetch.auto` on, or while it is on changes the language, saves a key or changes `fetch.media`.

`GET /fetch`:

```json
{"auto": true, "possible": true,
 "run": {"running": false, "phase": "collection_media", "total": 41, "done": 41, "fetched": 38, "unsure": 3, "failed": 0, "current": null,
         "media_total": 38, "media_done": 38, "downloaded": 52, "download_failed": 1,
         "started_at": 1765400000, "finished_at": 1765403600, "stopped": false, "error": null},
 "waiting": 0, "other_language": 0,
 "needs_a_look": [{"id": 17, "kind": "movie", "title": "Оно", "year": null, "why": "More than one title on TMDB fits this name."}],
 "media": {"kinds": ["trailer", "theme"], "downloader": true, "keep_free_gb": 5, "waiting": 0, "downloading": null}}
```

`possible` is false when the server is offline or has no TMDB key. `run` is the run in progress or the last one since the server started. `phase` says what it is, or was last, busy with: `details`, then `collections` (the series, studios and people the films belong to), then `media` where some title wants any, then `collection_media` (videos and music of studios and people, where `fetch.media` names any). Of its first part: `unsure` counts titles left alone and `failed` requests that went wrong. Of its second: `media_total` and `media_done` count titles, `downloaded` and `download_failed` files. `stopped` says someone stopped it, and `error` why it ended early on its own (three failed lookups or five failed downloads in a row end a run, and so does a disk with less than `media.keep_free_gb` gigabytes left). `waiting` counts titles never looked up and `other_language` titles whose details are in another language than is wanted now, or whose cast is still named in another language than their texts are in. `needs_a_look` lists the titles a run left for a person, each with the reason in `why`; fetching one by hand (`POST /items/{id}/fetch`) takes it off the list. `media.waiting` counts the titles a run has yet to go through for the kinds chosen, `media.downloader` says whether yt-dlp is installed, and `media.downloading` is `{title, name, percent}` while a run's download is coming down.

`POST /fetch/run` answers `{started}` (false when a run was already going; it then goes round once more). `{"again": true}` also takes the titles in `needs_a_look`; `{"media_again": true}` also goes through the media of titles a run has been through, which tries failed downloads once more. `POST /fetch/stop` ends the run after the title it is on, or the download it is on; downloads of that title that still waited become `stopped`. A run emits `item.updated` for each title it fetches and each file it downloads, and `fetch.finished` at its end.

A fetch of one title gets the same media: `POST /items/{id}/fetch` and `POST /items/{id}/fetch/auto` queue it (`media_queued` in their answers), ahead of what a run has waiting.

## First-run setup

Admin only. A wizard is three ordinary steps over the rest of the API (`POST /libraries`, `PUT /settings`, `POST /users` + `PUT /access`); these two requests frame them.

`GET /setup` says what a wizard needs before it asks anything:

```json
{"needed": true, "server_name": "Kinoteka", "address": "http://192.168.2.10:8321",
 "libraries": [],
 "suggestions": [{"path": "/srv/media/Movies", "kind": "movies", "entries": 19}],
 "kinds": [{"kind": "movies", "label": "Movies"}, {"kind": "shows", "label": "TV shows"}, {"kind": "photos", "label": "Photos"}, {"kind": "homevideos", "label": "Home videos"}],
 "tmdb": {"own_key": false, "builtin_key": true, "language": "auto", "languages": [{"tag": "ru-RU", "name": "Russian"}], "auto": false, "offline": false},
 "access": {"outside": "off", "home": "open", "accounts": 0, "min_password": 10},
 "runs_as": "kinoteka", "container": false}
```

`suggestions` are media folders found in the usual places that are not in a library yet; `kind` is a guess from the folder's name (in a container, from its contents too) and `entries` is how many things are directly inside. `address` is where other devices at home reach the server. `tmdb.builtin_key` says a key came with this copy; no key is ever part of an answer. `tmdb.language` is the `tmdb.language` setting and `tmdb.languages` the languages to offer for it; `tmdb.auto` is the `fetch.auto` setting. `runs_as` and `container` help explain a folder the server cannot see.

`POST /setup/finish` records that setup was finished or skipped, so `setup_needed` stays false even with no library. A wizard that tightens the access switches should create the admin account, sign in, call this, and only then `PUT /access`: once sign-in is required, an anonymous client can no longer change anything.

## Server

| Request | Returns |
|---|---|
| `GET /system/info` | Version (with `built_at`, when this build was made, and `commit` where the build knew it), ffmpeg and yt-dlp capabilities, counts, active conversions, update status |
| `GET /ops` | What the server has been doing, counted since it started and kept nowhere: `hour` and `total` (`requests`, `sent` in bytes, `failed`: answers of 500 and up; `hour` also has `usual_ms`, the wait half the answers stayed under, and `long_ms`, the wait nineteen in twenty did), `kinds` (the same for `pages`, `data`, `pictures` and `media`, each with its `total`), `minutes` (the last hour oldest first, `{ago, requests, sent}`, the last one still running), `now` (`playing`, `converting`, `scanning`, `load`, `cores`, `memory`), `disks` (`{path, holds, total, free}`: each disk the data folder (`data`) and the libraries are on, once; no numbers for one that cannot be reached), `kept` (the bytes the server keeps itself: `database`, `artwork`, `cache`, `conversions`), `uptime`, `started_at`, `version`. This request itself is not counted. |
| `GET /access`, `PUT /access` `{outside, home}` | The access switches (`outside`: `off`, `devices` for paired apps only, `signin` for paired apps and accounts; `home`: `open`, `watch`, `signin`), the caller's address and zone, the ranges, gateway and trusted proxies in effect, and `from_outside`: what apps are told (see [Paired apps](#paired-apps)) with what the router said (`router`: `choice`, `public`, `mapped`, `error`, `checked_at`) |
| `GET /users`, `POST /users` `{name, password, role}` | Accounts (`role`: `admin`, `viewer`; the first account is always an admin) |
| `PUT /users/{id}` `{name?, password?, role?}`, `DELETE /users/{id}` | Change or remove an account. A new password signs it out everywhere |
| `GET /settings`, `PUT /settings` | Settings (`server.name`, `tmdb.api_key` (write-only), `tmdb.language`, `ui.language`, `fetch.auto`, `fetch.media`, `fetch.keep_free_gb`, `files.delete`, `libraries.find_shows`, `update.repo`, `update.auto_check`, `transcode.hwaccel`, `transcode.copy`, `scan.interval_hours`, `webhooks`, and those of DLNA, live television, a provider's library and storage services, in their sections). Instead of any key, `GET` reports `tmdb.api_key_set` (one is saved) and `tmdb.builtin_key` (one came with this copy). `tmdb.language` is `auto` (each title in the language its file is named in; the default) or one language for everything, as a tag such as `ru` or `pt-BR`, stored in TMDB's form (`ru-RU`); `GET` adds `tmdb.languages`, the ones a client can offer by name. `fetch.auto` (`true`/`false`, off by default) has every film and show fetched without anyone asking. `fetch.media` is the list of media a fetch also gets, of `trailer`, `extras` and `theme` (empty by default). `fetch.keep_free_gb` is how many gigabytes a run over the library leaves free on the disk the server keeps its data on (5 by default; 0 for no such limit). `files.delete` (`true`/`false`, off by default) lets titles be deleted from disk. `transcode.copy` is `auto` (a picture the device decodes is passed on untouched when only its container or its sound is in the way, away from home only for a film no larger than a conversion; the default) or `off` (such a film is converted). `ui.language` is the language of the web client's menus: `auto` (each browser's own; the default), `en` or `ru`. `outside.address` is the name or address apps are given for reaching home from outside (empty by default), `outside.port` the port forwarded to the server (the server's own by default), `outside.router` whether the home router is asked for its public address (`ask`, the default), also to forward the port (`map`), or left alone (`off`) |
| `GET /plugins`, `PUT /plugins/{id}/enabled` | Installed plugins, recent runs; switch one on or off |
| `GET /sessions` | Running conversions, and films whose picture is being passed on untouched (`copy`) |
| `GET /update`, `POST /update/check`, `POST /update/apply`, `POST /update/upload` | Update status, check GitHub, install the latest, install an uploaded bundle |

The API is versioned in the path. Fields may be added within `v1`; existing ones keep their meaning.
