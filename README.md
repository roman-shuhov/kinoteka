# Kinoteka

An offline-first home media server for movies, TV shows, photos and home videos.

Kinoteka reads the folders you already have — video files, artwork, NFO files, subtitles, trailers, extras and theme music — and turns them into a library you can browse and play from a phone, a laptop or a TV. It is one binary with the web client built in. There is no cloud service, no telemetry, and no account anywhere but on your own server.

- **Your files are the source of truth.** Posters, backgrounds, descriptions, extras and subtitles that sit next to a movie are picked up as they are. Anything missing can be edited or uploaded by hand.
- **Plays everywhere, with no work that is not needed.** Files a device can play are sent untouched. Where only the container or the sound is in the way, the picture is still sent untouched, repackaged as HLS. Everything else is converted on the fly to H.264/AAC HLS. Full seeking, audio-track and subtitle selection either way.
- **Four kinds of library:** movies, TV shows, photos (with videos), home videos.
- **Film series and collections.** Films kept together in a folder, numbered or named alike, are one card that opens to its films in order. NFO sets and the sets TMDB knows become collections too, with a page of their own: the story of the whole series, its wallpaper and theme, every film of it in order (the ones you lack and the ones still to come too), what to watch next. Studios, directors and actors with two or more of your films get collections by themselves (the twenty best known directors and actors), each a page of its own: a studio's story and logos, a person's life and photos, every film of theirs with the ones you lack dimmed beside their rating, and their theme, trailers of the films you lack, interviews and documentaries. Anyone else can be added by hand, from your library or from TMDB before you have a film of theirs. Any search can be kept as a collection that follows the library.
- **A release calendar.** A year as a ring of its months with how many films came out in each and which of them you have; zoom out to decades or in to a month's weeks and a week's days, where the films are listed, yours first, best known first or by rating, date or title, and narrowed, if you like, to a country's cinemas, a genre, an actor, a director or the words of a title. TMDB is asked only while you look. A film you don't have can be **pinned** from there: it joins your films, greyed, with its details, trailers and extras, until the film itself arrives. **Movies | Shows** at the top turns the calendar to the shows that started in each part: films when it opens, shows at a press.
- **Tiles and one search box.** The start page is every film as tiles (a series of films as one), or every show where there are no films, sorted at one press; the search box narrows them as you type, anything about a title or one field at a time (`director:"Hayao Miyazaki"`, `year:1990s`; `@` offers the fields and the names). A title that should not be seen can be hidden from every list.
- **Everything about a title, on request.** One click on a film fetches its description, cast, poster and backgrounds, in the language you choose; **Fetch all** does it for the whole library, and a switch keeps doing it for what you add. A fetch can also bring the trailer, every extra and the theme music, if you tick them. All of it is stored on your server and works offline afterwards.
- **Live television, and recording it.** Paste the playlist link of a television subscription in Settings and a Live TV tab lists its channels, each with what is on and what comes next; a channel's schedule shows its days, and one press records a programme. The server fetches a channel once for everyone who watches it, at home or away, passes its picture on untouched where the device plays it, and keeps recordings as a library of their own.
- **A provider's library of films and series.** Some providers sell films and series with their channels, as a "portal" (`portal::[key:…]http://…/api/v1/`). Paste that line in Settings and an Online tab browses it: its sections, filters and search, a film's page, a series by its seasons, and what was left off. Films play through the server, passed on untouched where the device plays them and converted where it does not.
- **Films kept with a storage service.** Connect a Dropbox account once in Settings and give one of its folders to a library: what is found there is listed with the rest of your films and shows, a small cloud on each poster. The server only reads there, notices by itself what was added or removed, and plays from it as it does from a disk.
- **Stays at home unless you say otherwise.** Connections from outside the home network are refused. Turn on outside access and they must sign in; accounts are either admins or viewers.
- **Plugins and hooks:** drop a Python (or any) script into a folder to react to events or add buttons; send events to other apps such as Home Assistant.
- **Sets itself up.** One command installs it as a container or as a systemd service; a wizard in the browser or the terminal does the rest.
- **Signed updates** from GitHub Releases, or from a file on machines with no internet.
- **An API for apps.** The web client uses the same documented JSON API that native apps do.

## Network behaviour

As installed, Kinoteka never contacts the internet on its own. These are the only places where the server itself makes an outbound connection; each happens when you ask for it, and two of them, once you have switched them on, by themselves from then on:

| What | When | Where |
|---|---|---|
| Fetch details for one title | You press the fetch button on its card, or **Fetch** on its page (needs a TMDB key: yours from Settings, or one that came with your copy) | `api.themoviedb.org`, `image.tmdb.org` |
| Fetch details for every film and show | Off as installed. You press **Fetch all**, or turn on **Fetch every film and show on its own** in Settings or the wizard. With the switch on it runs after each scan and when you change the language. What is sent is each title's name and year | Same |
| Get the trailer, extras or theme music with every fetch | Off as installed. You tick them under **A fetch also gets** in Settings. Each fetch, of one title or of all, then looks them up and downloads them | The three rows below |
| List a title's trailers and extras | You open **Pull extras and music** on its page | `api.themoviedb.org` |
| Look up a title's theme music | Same | ThemerrDB on GitHub (`raw.githubusercontent.com`); if nothing is found there, its own site `themerr.lizardbyte.dev` |
| The set a fetched film is in (its story, pictures and other films), and the set's theme music | With the fetch of a film TMDB keeps in a set, and in a run over the library for the sets of films fetched before; once a month at most for each set, and only for sets with two or more of your films in a run. The theme only when a fetch also gets theme music. **Fetch again** on a series' page asks at once | `api.themoviedb.org`, `image.tmdb.org`; ThemerrDB as above |
| Download what you ticked | You press **Pull selected** | YouTube or Vimeo, through `yt-dlp` |
| Updates | You press **Check now** / **Install**, or enable the daily check | `api.github.com` and the release download |
| A television playlist and its guide | Once you add a playlist (*Settings → Live TV*): at once, then the playlist once a day and its guide twice a day, while the server runs. Nothing at all with no playlist | The playlist's own link, and the guide it names (or one you give) |
| A channel's logo | The first time a list shows the channel; kept afterwards (one that could not be had is asked for again six hours later) | Where the playlist or the guide says |
| A channel | While someone at home watches it, once for everyone watching; and for each recording, from a minute before its programme to three minutes after | Where the playlist says |
| A provider's library of films (a portal) | Once you paste its line (*Settings → Online library*): while someone at home browses the Online tab (what it lists is kept for twenty minutes), each picture the first time it is shown (then kept), a film while it plays or is saved, and the release calendar's films looked up by name (each once a week at most). Nothing at all with no line | The portal's own address, and the addresses it gives for pictures and films |
| A storage service (Dropbox) | Once you connect an account (*Settings → Cloud storage*): when it is connected, while a folder of it is scanned, every 15 minutes to ask whether anything changed in those folders (Settings says how often, or never), and a film kept there while it plays, is looked into, or has a still or its subtitles taken from it. Nothing at all with no account | `api.dropboxapi.com`, `content.dropboxapi.com` (signing in is your own browser's visit to `www.dropbox.com`) |

`--offline` (or `KINOTEKA_OFFLINE=1`) disables all of them for good; updates are then installed from a file, and there is no live television, online library or storage service.

A playlist link carries the key to its subscription, and so does the address of every channel in it. The server keeps them to itself: no client is ever sent one (an admin is shown where a playlist comes from, by its host name), and they are taken out of what is logged. A playlist read from the internet may not send the server to an address inside the home network (a channel, a logo or a guide); one read from the home network may.

What reading a storage account takes (the key of the app that asks, and the token the service gave it) is kept in the server's database and nowhere else: no client is sent either, and neither is logged. The server asks the service for reading only.

Inside the home network, when someone opens the list of televisions the server starts listening for Chromecasts by mDNS, and when asked to play on one it connects to it on port 8009. With DLNA switched on, it announces itself on the home network and answers televisions' searches (SSDP, UDP port 1900). The television then fetches the film from the server. (A Chromecast loads Google's player for the film from Google: that is the television's own connection, not the server's.)

Two more things can make connections, and both are yours: **hooks** post events to addresses you enter, and **plugins** are scripts you install and can do whatever you wrote them to do.

The web client loads nothing from other origins (fonts and the player library are embedded), and a Content-Security-Policy enforces that.

## Install

Kinoteka runs in one of two ways: **in a container**, or **as a systemd service** from the single binary. Either way the server makes its own data folder, and a setup wizard takes over at the first start. Nothing has to be created or edited by hand first.

In one line, on any Linux computer, a Raspberry Pi too:

```sh
# As a service: the program for this processor (x86-64, 64-bit or 32-bit ARM) from the latest release, checked
# against its SHA256SUMS; ffmpeg with apt-get where it is missing.
curl -fsSL https://github.com/roman-shuhov/kinoteka/releases/latest/download/install.sh | sh
# In Docker, on x86-64, from the published image, with your films' folder in place of /srv/films.
docker run -d --name kinoteka --network host --restart unless-stopped -v kinoteka:/data -v /srv/films:/media/films:ro ghcr.io/roman-shuhov/kinoteka
```

In a checkout, `scripts/install.sh` asks which of the two, and the container way asks for your media folders.

### What it needs

- **A computer** with Linux on x86-64 or ARM, 64- or 32-bit: a mini PC, a NAS, the PC under the TV, or a Raspberry Pi down to the Zero 2 W. The container image is for x86-64; an ARM board takes the service.
- **Memory**: about 45 MB at rest with 2,000 films, and under 80 MB while it is browsed. 512 MB in the whole computer is enough.
- **A processor**: one small core browses the library and plays films as they are. Converting the films a device cannot play takes a hardware encoder (Intel Quick Sync, VAAPI) or a fast processor. Without one, the server times its processor once (Settings, Playback, shows it): one that converts 720p in real time converts at most that, and a smaller one converts nothing, so that films play as they are or with their picture repackaged and a film a device cannot play that way is refused with the reason (*Settings → Playback → Converting video* overrides it).
- **ffmpeg**, 25 MB for the program, and room for posters and pictures: about a megabyte per film.

Measured with [`scripts/small-cpu.py`](scripts/small-cpu.py) on one core of a 2.3 GHz Xeon, with 2,000 films and 1,200 episodes, fetched as from TMDB (cast, studios, genres, a series for every four films):

| One core of a 2.3 GHz Xeon | |
|---|---|
| Start | 0.06 s |
| Memory: started, at rest, after browsing | 38 MB, 47 MB, 75 MB |
| Processor at rest | 0.02% of the core, under one wake-up a second |
| First scan of the 2,000 films and 1,200 episodes | 2 min 13 s, nearly all of it ffprobe reading each file |
| Home page | 64 ms |
| A page of 60 films, a search, a search by actor | 32 ms, 30 ms, 41 ms |
| A film's, a show's or a person's page | 2 ms |
| A poster for a card: made, then kept | 16 ms, 0.3 ms |

A Raspberry Pi's core is slower than this one: expect a few times these numbers there.

### As a container

```sh
git clone https://github.com/roman-shuhov/kinoteka && cd kinoteka
scripts/install.sh container
```

The script asks for your media folders, writes them into `docker-compose.override.yml` (mounted read-only under `/media`), fetches the image, starts it and hands over to the setup wizard. `--media DIR` (repeatable), `--port N` and `--yes` answer its questions ahead of time.

By hand it is the same thing: add your folders to [`docker-compose.yml`](docker-compose.yml) under `volumes`, then `docker compose pull && docker compose up -d`.

- **The image** is `ghcr.io/roman-shuhov/kinoteka:latest`, built by this repository's [workflow](.github/workflows/image.yml) from every commit on main and published only after it has been started and played from as a real container (`scripts/test-image.py`); releases also get their version number as a tag. It is for x86-64 for now. With `--build` the script builds the image from the checkout instead, and it does the same by itself when the image cannot be fetched. `--image NAME` uses an image of your own.
- **Something called `kinoteka` already there?** The script stops and says so rather than touching it: an earlier Kinoteka in a container of that name, or anything on port 8321. Remove the old container, or run both with `--name kinoteka2 --port 8322`. A data folder of another program is never reused: the server refuses a database it did not make.

- **No data folder to prepare, no user ids to match.** The container starts as root only long enough to make sure it can write to `/data`, then gives up root for good. It runs as whoever owns that folder; a folder that is new, or that Docker has just created as root, is first handed to `KINOTEKA_RUN_AS` (`1000:1000` in the image; the install script sets it to you). Started with `--user`, the server simply runs as that user (set one if you drop all capabilities with `cap_drop: ALL`, since giving up root needs two of them). In rootless Docker or Podman it stays the user it already is.
- **Host networking** is used so the server sees where connections really come from (see [Access](#access)).
- The image also contains `python3` (for plugins) and, for pulling trailers and theme music, `yt-dlp` with the Deno runtime it needs. Rebuild it now and then: YouTube changes often and old yt-dlp versions stop working.
- Updates: `docker compose pull && docker compose up -d` (with a self-built image: `git pull && docker compose up -d --build`). The server tells you when a newer release exists but never replaces itself inside a container.

### As a systemd service

```sh
tar -xzf kinoteka-linux-x86_64.tar.gz      # from https://github.com/roman-shuhov/kinoteka/releases, or build it: cargo build --release
sudo ./kinoteka install
```

That one command creates a `kinoteka` user, puts the program into `/opt/kinoteka`, writes the unit ([`packaging/kinoteka.service`](packaging/kinoteka.service) shows it) and a settings file, starts the service now and at every boot, and offers the setup wizard right in the terminal. `sudo ./kinoteka install --dry-run` prints all of it and changes nothing.

| | |
|---|---|
| Program | `/opt/kinoteka/kinoteka`, linked as `/usr/local/bin/kinoteka`; owned by the service user so signed updates can replace it |
| Data | `/var/lib/kinoteka`, created by systemd (`StateDirectory`) |
| Settings | `/etc/kinoteka/kinoteka.env`: port, home network ranges, proxies. After a change: `sudo systemctl restart kinoteka` |
| Logs | `journalctl -u kinoteka` |
| Remove | `sudo kinoteka uninstall` stops and removes the service; data, settings and the user are kept |

Two things to know. `ffmpeg` has to be installed (`sudo apt install ffmpeg` or your system's equivalent); the installer says so if it is missing. And the service's user must be able to read your media: if a folder is closed to it, the wizard says which one and how to open it (`sudo setfacl -R -m u:kinoteka:rX /path`), or run the service as yourself with `sudo ./kinoteka install --service-user "$USER"`.

`scripts/install.sh systemd` does the same from a source checkout: it finds or builds the binary and runs its `install`.

### Just running it

```sh
./kinoteka                    # listens on 0.0.0.0:8321
```

Without `--data` the server keeps its files in `~/.local/share/kinoteka` (`$XDG_DATA_HOME/kinoteka` if that is set; `/var/lib/kinoteka` for root) and creates the folder itself. A `./data` folder left by an earlier version is still found and used.

## First start: the setup wizard

Open `http://<server>:8321` on a phone or laptop at home. A new server opens its setup wizard instead of an empty library:

1. **Folders.** Media folders found in the usual places (`/media`, `/mnt`, `/srv`, home folders, NAS shares) are listed with a guess at what they hold; in a container, everything mounted under `/media` is listed. Tick, correct, or pick others.
2. **Details from the internet.** Whether the Fetch button has a TMDB key, the language for titles and descriptions, and whether every film and show is fetched on its own (off unless you turn it on). Nothing is fetched here.
3. **Who may open it.** As installed, the home network is open and the outside is refused. Give yourself an admin account to tighten that.

The same wizard runs in a terminal: `kinoteka setup` (`docker exec -it kinoteka kinoteka setup` in a container). Every step can be left as it is, the whole thing can be skipped, and it can be run again from **Settings → About**. It is only offered to someone who may manage the server, and only until a library exists or it has been finished once.

## Media on a NAS

Mount the share on the machine that runs Kinoteka, read-only, and hand the mount point over as a media folder. With NFS, after allowing this machine on the NAS:

```sh
sudo apt install -y nfs-common
sudo mkdir -p /mnt/nas/video
echo '192.168.1.20:/volume1/video /mnt/nas/video nfs ro,soft,nofail,_netdev,x-systemd.automount 0 0' | sudo tee -a /etc/fstab
sudo systemctl daemon-reload && sudo mount -a

scripts/install.sh container --media /mnt/nas/video
```

Give it the mount point, not folders inside the share. The mount point is always there, so the server starts whether or not the NAS is up, and the install script lets the share appear inside the container whenever it gets mounted. The setup wizard then offers the folders in the share one by one (`Movies`, `TV Shows`, …).

A network share is not always there, and Kinoteka does not take that for deleted films:

- A library folder that is missing, completely empty, or could not be read all the way through keeps everything the library knows about it: titles, artwork, edits, where you stopped watching. The library says which folder and why, and the next scan picks up where things are.
- Titles are removed only from folders the scan could read from top to bottom, or when you take a folder out of the library.
- A NAS's own housekeeping folders (`#snapshot`, `#recycle`, `@eaDir`) are skipped.

New files on a share are found by the regular scan (Settings sets how often), not instantly: a network share does not announce changes.

### Deleting from disk

As installed, nothing in Kinoteka can remove a file of yours. *Settings → Libraries → Let titles be deleted from disk* changes that: the **More** menu of a film, show, season, episode, video or photo then has **Delete from disk…**. A window lists what would go, with sizes: the title's own files, the subtitle files next to them, its NFO file and the pictures in its folder that were read for it. **Delete** removes them for good; there is no bin.

- Only files the scanner read for that title are deleted. A folder goes once it is empty, so anything else lying beside a film stays, and nothing outside the library's own folders is ever touched.
- The system has to allow it. Media mounted read-only stays untouched, and the window says so: for a container, change `:ro` to `:rw` on that folder's line in `docker-compose.yml`; for a share, mount it `rw` and let the NAS give the server's user the right to write.
- At home, where no sign-in is asked, anyone on the network who can open Settings can use this once it is on. Leave it off, or [ask for sign-in at home](#access), if that is not what you want.

## How to lay out your folders

Kinoteka follows the conventions used by Kodi, Jellyfin and Plex, so an existing library usually just works.

```
Movies/
  The Matrix (1999)/
    The Matrix (1999).mkv
    The Matrix (1999).ru.srt          subtitle; language and "forced"/"sdh" are read from the name
    movie.nfo                         title, plot, cast, genres, set (collection), ids
    poster.jpg   fanart.jpg   logo.png
    Trailers/  Behind The Scenes/  Deleted Scenes/  Featurettes/  Interviews/  Extras/
    theme.mp3                         theme music (also a theme-music/ folder)
    Soundtrack/                       more music: mp3, m4a, flac, ogg, opus, wav
    backdrops/                        more backgrounds
  Alien (1979)/
    Alien (1979) - 1080p.mkv          several files of the same film are offered as versions
    Alien (1979) - 4K.mkv
  Heat.1995.1080p.BluRay.x264.mkv     loose files work too; "-poster.jpg", "-fanart.jpg", "-trailer.mp4" attach by name

Shows/
  Breaking Bad (2008)/
    tvshow.nfo   poster.jpg   season01-poster.jpg   theme.mp3
    Season 01/
      Breaking Bad - S01E01 - Pilot.mkv
      Breaking Bad - S01E01 - Pilot.en.srt
    Specials/
      Breaking Bad - S00E01.mkv

Photos/                               every folder is an album; the timeline uses EXIF dates
Home videos/                          every folder is an album; dates come from the recordings
```

Names like `Blade.Runner.2049.2017.2160p.UHD.BluRay.x265-GRP`, `2012 (2009)`, `1x07` are understood. Folder tags `{tmdb-603}` / `[imdbid-tt0133093]` and `{edition-Director's Cut}` are honoured. Text subtitles in any common encoding (including Windows-1251) are converted for the player.

TV shows need no telling. When a folder of shows turns up next to a library's folder (`Movies` is a library, and `TV Shows` appears beside it), the next scan adds it to your library of TV shows, or makes one, and the Shows tab appears. Shows kept in the films folder are found too: that folder goes to the library of TV shows as well, and from then on each takes its own there, a folder with a season's folder in it or with episodes named `S01E02` being a show and the rest films. Only shows are added so. A folder you take out of the TV shows library, or remove with it, is not added again, and Settings → Libraries has a switch for the whole of it (`libraries.find_shows`).

A film or show that has no artwork is shown by its title on an empty card, until its details are fetched or a picture is put next to it. Nothing is cut out of a film to fill the card: from a network share that takes a second or two a title, and a page of such titles held up every page opened after it. A home video, which has nothing but itself to show, an episode without a thumbnail of its own, and a film's trailers and other extras are shown by a frame of themselves: the server looks at a few moments in the first half and keeps the one that makes the best picture, lit, detailed, and not black or a blur, once. Under each film stand the languages it can be heard in (`RU` `EN`), as its audio tracks name them.

### Film series

Films kept together in a folder of their own are a series when they are numbered or named alike. The library shows a series as one card, which opens to its films in order; a search or a filter lists the films themselves.

```
Movies/
  The Hunger Games/
    01. Голодные игры (2012) BDRip 1080p.mkv                  "Голодные игры": the number keeps the order and is no part of the name
    02. Голодные игры - И вспыхнет пламя (2013) BDRip.mkv     also "2) …" and "02 - …"
  Назад в будущее/
    Назад в будущее (1985).mkv                                named alike is enough; these stand in order of their years
    Назад в будущее 2 (1989).mkv
  Брат/
    1. Брат (1997)/Брат.mkv                                   one film to a folder works the same
    2. Брат 2 (2000)/Брат 2.mkv
  Советские комедии/
    1. Бриллиантовая рука (1968).mkv                          numbered films that share no name are a series called what their folder is
    2. Кавказская пленница (1966).mkv
```

- The series is called what the names of its films share ("Голодные игры"), not what the folder is called, unless the names share nothing.
- Numbers only count as an order when at least two films in the folder carry one, no two carry the same, and at most half carry none: "1. Mai" on its own stays "1. Mai".
- Films that merely sit in one folder ("Ghibli", "Мультфильмы") are no series, and nothing in the library's own top folder is.
- Once its films are fetched, a series takes the name TMDB has for it in that language (see below). Rename it under **Collections** and it keeps your name.

### Two copies of one film

Two films in one library that TMDB knows as the same film are two copies of it, wherever they lie: a 1080p file and a 4K one, or a film kept both in its series' folder and beside it. The library shows the film once, by the copy with the largest file, and on that film's page the small arrow beside the play button lists every copy, each playable, told apart by resolution and size. The play button itself picks one: in a browser, the largest whose picture plays without converting (the file as it is, or H.264 in Matroska repackaged), otherwise the first. With deleting from disk switched on (see [Deleting from disk](#deleting-from-disk)), a copy can be deleted from the page's **Files** section. Copies are only recognised once both are fetched: before that, nothing says they are the same film.

### Names that are not in English

Names in any alphabet work; Russian ones are read the way they are usually written:

```
Головоломка 2_2024_BDRip-AVC.mkv                              Головоломка 2, 2024
Иван Васильевич меняет профессию 1973г HDRip.avi              the year as "1973г", "1973 г.", "(1973 год)"
Побег из Шоушенка (The Shawshank Redemption) 1994.mkv         the second title is kept as the original title, and search finds both
Кухня/Сезон 2/Кухня. Сезон 2. Серия 5.mkv                     also "2 сезон 5 серия", "5 серия", "3-я серия", "1-й сезон", "Спецвыпуски"
Брат 2 (2000)/Субтитры/   Трейлеры/   Бонусы/   Саундтрек/    folders of subtitles, extras and music under their Russian names
```

- Search does not care about case, about "ё" and "е", or about accents ("amelie" finds "Amélie"), and titles stand in alphabetical order with "Ё" next to "Е". Names a Mac stored with letters and their marks apart ("й" as "и" and a breve) are read as the same names.
- A subtitle file that does not name its language (`Брат 2.srt`) gets one from its text when the alphabet tells it, or when it is English. Audio and subtitle tracks inside a file carry the languages the file gives them.
- A file or folder whose name is not UTF-8 text (bytes of Windows-1251 or KOI8-R that an old FTP or Windows client left as they were) is left out, and the library says how many and which one comes first. Rename them to bring them in.

Kinoteka only reads your media folders. It never renames, moves or deletes media. Its own data (database, uploaded and fetched artwork, pulled extras and music, cache, plugins) lives in the data folder.

## Language

The menus, buttons and messages come in twenty languages. *Settings → Language* chooses one for everyone, or *Automatic*, where each browser gets its own language (English where there are no menus in it); *Settings → This device → Menus on this device* chooses one for a single browser, whatever everyone else has. Films and shows have a language of their own, chosen under *Fetching details*: Russian menus with English titles, or the other way round, are both fine.

A new language is a file beside `web/js/lang/ru.js`, keyed by the English text, and its code in `web/js/i18n.js` and in `UI_LANGUAGES` in `src/api/system.rs`. Text without a translation stays English.

## Tabs, device by device

*Settings → This device → Tabs* has a switch for each tab of the bar (the films, a library with a tab of its own, Live TV, Online, Collections, the release calendar) and *Opens on*: the first tab, the one this device was left on, or a tab by name. It is kept in the browser, for that device alone, and the server is told nothing: a headset can show the shows alone while the laptop shows everything. The last tab in sight cannot be switched off. A tab switched off is only gone from the bar: its page still opens by its address, and a search still looks through the films. *Opens on* is for the client opened by itself; an address that names a page (a film, a tab, a search) opens that page. The apps and the television pages have the same setting of their own.

## Playback

For every play request the client says what it can decode, and the server does the cheapest thing that works:

1. **The file as it is**, with range requests, when the device plays it.
2. **The picture as it is, repackaged**, when the device decodes the picture but not the file around it or its sound: an H.264 film in Matroska on a phone or in a browser, say, or one whose only fault is DTS sound. The picture is copied bit for bit into HLS, which takes next to no processor time and loses nothing; stereo AAC sound is copied too, any other sound is converted to it.
3. **Everything converted** to H.264 and AAC, when the device cannot decode the picture, or a quality was asked for by name: each quality has its rate, which only a conversion keeps to, so the film's own picture is what *Automatic* means.

**On a small computer** there is no 3. A server without a hardware encoder that works times its processor once, at its first start (60 frames of 720p, encoded as conversions encode them; it is kept in the cache folder and timed again for another ffmpeg or another processor). What counts is the processor time the encoder spent, so a scan running beside it does not make the machine look slower. One that converts 720p one and a half times faster than real time converts up to 720p, one that does 1080p so converts up to 1080p, and anything slower converts nothing: films play as they are or repackaged (1 and 2), the quality menu offers only the film's own picture, and a film a device cannot play that way is refused with the reason, rather than started on a conversion that cannot keep up. *Settings → Playback → Converting video* says *Automatic*, *Always* or *Never* (`transcode.video`: `auto`, `on`, `off`).

For 2 and 3 the server starts an ffmpeg session and serves HLS: the playlist describes the whole film up front, segments are produced on demand, and seeking simply restarts ffmpeg at the right spot — so any HLS player (hls.js, AVPlayer, ExoPlayer, VLC) can seek anywhere.

A copied picture can only be cut where the film has a keyframe, so its segments follow the film's own keyframes (a few seconds each, as the film was encoded). Where those are is read from the file's index, in a few small reads however large the film is, and a dozen of them are looked at to see that a player can start there. The server trusts none of it blindly: at start-up it has its ffmpeg cut a small film from two different starts and compares the results, and every finished segment is held against the plan before it is sent, as is whether it begins with a picture a decoder can start with. A film that does not pass is converted as in 3. Today this covers 8-bit H.264 in Matroska whose keyframes all start anew (nearly every film; one encoded with open GOPs is converted, as browsers cannot jump into those); other films are converted as before. A device away from home is sent a picture this way only when the film is no larger than a conversion may be (8 Mbit/s at 1080p, 4 at 720p), so passing pictures on never sends more out of the house than converting them did; at home, where the network costs nothing, every such film is passed on. *Settings → Playback → Repackaging* switches it off.

- Software encoding uses libx264. Intel/AMD hardware encoding (VAAPI) is detected with a real test encode at start-up and falls back to software if a session fails.
- HDR sources are tone-mapped for SDR screens when ffmpeg has the `zscale` filter.
- Text subtitles kept inside a Matroska film (SubRip, SubStation, WebVTT) are read where the film's index says each line is, two small reads a line, so they come at once even from a large film on a network drive. A film whose index does not say that, or whose subtitles are compressed, has them read out of the whole film once, which can take minutes on a network drive; either way they are kept for next time.
- Image-based subtitles (PGS, VobSub) are listed but not rendered yet.
- **What a film starts with, device by device.** *Settings → This device* keeps in the browser, for that device alone: the sound a film starts with (its own, the menus' language, or a language by name), when subtitles come on by themselves (never, only forced ones, when the sound is in another language, always) and in which language, the largest picture to ask for (a film kept in several sizes then plays from the one that fits, and a larger one is made smaller where the server converts), and whether the next episode follows by itself. Untouched, a film starts as before: its own sound, no subtitles, as it is. The player still changes any of it for the film that plays, and what is chosen there by hand goes on into the next episode. The apps and the television pages have the same settings of their own.
- **How it travels.** The server counts what it sends of each film as it leaves: how much so far, how fast now, and how long the last piece asked for took to begin. The player's menu can show it in a corner of the picture (or press **I**): the picture that goes out and what the whole film comes to in it (a file's own size, or "about" so much for a conversion, reckoned from what it has weighed so far), the rate and the amount so far, how far away the server is, and how much the browser holds ahead. It takes no presses, sits clear of the middle and of the subtitles, and stays off until asked for. The quality menu says what each quality sends in a second and the most that comes to for this film.

**On a television.** The television button in the player lists the Chromecasts and televisions with Google Cast that the server knows, and AirPlay in Safari. Everything the server plays goes there: a film, an episode, an extra or a home video of your libraries, wherever it is kept; a film of the provider's library; a channel of live television; and the short videos the server fetched itself, a trailer in the calendar or an interview on a director's page. Each has the button where it is played from, and beside **Play** or **Watch** on its page.

- **Chromecast and Google Cast**, from any browser: the server plays on the television itself, and the page is only the remote. It finds televisions on its own network by mDNS, or is given one's address in *Settings → Televisions*. It opens Google's player on the television and hands it an address on the server for that one film, which works without signing in while the film plays and stops working when it ends. A film the television cannot play as it is (anything but H.264 in MP4 or WebM, up to 1080p) is repackaged for it when its picture is H.264 the oldest Chromecasts decode (up to level 4.1), and converted otherwise; subtitles chosen in the player go with it. Closing the player, or the phone going to sleep, leaves the film playing: a bar at the foot of every page says what plays where, with pause and stop, and the server keeps the place in the film as it plays. The remote says how the film travels (the picture that goes out and what the whole film comes to in it, how fast and how much so far, how far away the television and the server are, how far ahead a conversion is) and has the quality one press away: the television is handed the film again, converted down, from where it was.
- **DLNA**, with no app on the television at all: switched on in *Settings → Televisions without the app*, the server announces itself on the home network as a media server, and smart TVs, game consoles and players such as VLC or Kodi list it among their sources. They see each library of films, shows and home videos as a folder (a show opens into its seasons and episodes), the collections and the newest titles; never the photos, and nothing hidden. A film goes as it is, and one most televisions cannot play (DTS sound, 10-bit H.264, AV1) is offered converted to H.264 and AAC first, which jumps by time. Every television is listed with what it played. A television cannot sign in, so DLNA stays silent while everyone at home has to.
- **AirPlay**, in Safari on a Mac, an iPhone or an iPad: the Apple TV (or a television with AirPlay) fetches the film from the server by itself, the file or the converted stream. So it has to be able to reach the server's address, and it carries no sign-in: this works where the home network is let in without one, which is how Kinoteka is installed.

mDNS stays inside one network, and so does DLNA's SSDP. When the televisions are on another one (a separate network for smart devices, say), turn on your router's mDNS reflector (UniFi calls it *Multicast DNS*) or add each television by its IP address; for DLNA, type their addresses under *Also tell these televisions*, and the server tells them it is there. Either way the server has to reach the television on TCP port 8009, and the television the server on its own port (8321): allow both in the firewall between the two networks. The container needs host networking for mDNS, which is how the Compose file runs it.

## Live television (optional)

A television subscription, or the playlist a TV tuner on the network makes, comes as a link to an M3U playlist of channels; *Settings → Live TV* takes it, or the playlist as a file. A Live TV tab then lists the channels in the playlist's order, with their groups, a search and favourites, and each says what it shows now and next. Most playlists name their XMLTV guide; one that does not can be given its guide by hand. Channels are matched to the guide by the id the playlist gives them, else by their names, the way providers' players do it (`Первый канал HD` is the guide's `Первый канал`). A playlist from a provider often holds every country's channels: switch off the groups you never watch, and no guide is kept for them either.

- **Watching** works at home and away: away, a paired app or a signed-in visitor tunes in through the server, which fetches the channel for the house it is paid for. The server fetches a channel once for everyone watching it and lets it go when the last of them leaves. A picture the device plays (H.264, which is what most channels send) is passed on untouched in HLS; one it does not (MPEG-2, say) is converted as a film would be. The first time a channel is watched takes a few seconds, while the server sees what it is made of; it remembers. Up and down go through the channels, as on a remote.
- **On a television.** The television button in the channel's player, and the one beside **Watch** on a channel's page, put the channel on a Chromecast or a television with Google Cast: the server tunes in for the television, which is one more viewer of the channel, and the page is its remote, with pause, the next and the previous channel, a quality, recording as ever, and **Play here instead**. A picture in whole frames goes to the television as it comes; an interlaced one, which is how many channels are sent and which not every Chromecast shows, is converted for it, as is one no television plays. The channel goes on being fetched while the television is paused, and is let go when it stops. Tried with a stand-in television and a stand-in provider, not with a Chromecast and a real subscription.
- **Recording** is one press on a programme in a channel's schedule, or on **Record** while watching. It starts a minute early and runs three minutes late (*Settings → Live TV* says otherwise), is written as the channel sends it, nothing converted, and is fetched again if the channel drops out. A recording outlasts the server stopping: it is taken up again when the server is back. The pieces are joined into one Matroska file named after the programme, in `recordings/<channel>/` in the data folder or a folder you choose, and the Live TV page lists it first, with the programme's name, its description and the channel. Until it has been on, a programme to be recorded stands there greyed, with its name and time. A finished recording is moved into your films or your shows at one press (**Move to Movies**, **Move to Shows**): named as the guide named it, a film by its name and year, an episode under its show with its season and number where the guide gives them (else by the day it was on), and fetched like any title found there. Recording, adding playlists and hiding channels are for admins; anyone who may watch, at home or away (where the server relays it), watches and keeps favourites.
- **Finding a programme.** The search box on the Live TV tab finds channels by name and, below them, every programme in the guide with the words in its title or subtitle, from what is on now onwards, day by day, each with its channel: one press records it, or watches it if it is on. The clock button beside it shows every channel at another moment, a slice through their schedules: a day (today and the week ahead) and a time, and what each channel shows then, with one press to record it; a channel's name opens its schedule at that programme.
- The guide is kept in a file of its own, `guide.db` beside the database: a provider's guide can be hundreds of thousands of programmes, and it changes twice a day. Each programme's title is kept folded for searching too (a search of 600,000 programmes takes a tenth of a second).

Not done yet: playing a channel's archive (catch-up), Xtream Codes logins, choosing a channel's sound track, sharing one connection between watching a channel and recording it. See [ROADMAP.md](ROADMAP.md).

## A provider's library of films (optional)

Some television providers (Edem among them) sell a library of films and series with their channels, which their apps call a portal or VPortal. It comes as one line, `portal::[key:…]http://…/api/v1/`, with the key to the subscription in it. *Settings → Online library* takes it (so does the field for a playlist's link, which sends it there), and an **Online** tab appears: the portal's sections as chips, its filters (genres, years) as menus, a search, and **Continue watching**. A film's page has its poster, year, length and age, and the versions the portal gives it in (HD, SD…); a series lists its seasons and their episodes, and plays on from the episode watched last. **Check** asks the portal a step at a time and says what it answered, with neither the key nor any address in it: whether it is found, which way of asking it understands, its sections and filters, one film's card, and how that film would play.

- **Everything goes through the server.** The portal is asked by the server alone: the key never leaves it, and neither does any address the portal gives. A poster is fetched once, made anew as a small JPEG and kept (400 MB at most, the oldest going first). A film comes through the server however it is played: the provider's own HLS is relayed, its playlists rewritten to name only the server's own addresses; a file the device plays as it is (H.264 in MP4) is relayed with the ranges the player asks for, so seeking costs nothing; anything else (another picture, AC-3 sound, Matroska) is converted as it plays, as a film of the library would be, from the best variant of the provider's HLS only. Choosing a quality converts too.
- **Saving a film into your films.** An admin's press on **Save to Movies** on a film's page saves it into the library of films (the first, or the one chosen) as `Title (Year)`: its picture and sound copied as they come, nothing converted (H.264 and AAC as MP4, anything else as Matroska), one film at a time, with how it is coming along on the page and in Settings (how much of it is there, how fast it comes, about how long is left), where a save can be called off. Once the library has scanned it, it is fetched like a film found there: its details from TMDB, and its trailer and extras. A film your library has already is not saved twice.
- **On a television.** The television button in the player, and the one beside **Play** on a film's page, send a film or an episode of the provider's library to a Chromecast or a television with Google Cast, as they do a film of your own: the server plays on the television itself, relays the provider's stream to it where the television plays it as it is and converts it where it does not, and keeps the place. The next episode follows on the television by itself.
- **In the release calendar**, a film your library does not have but the provider's does is marked **Online** and opens there. The films on screen are looked up a few at a time, and what was found out is kept for a week.
- **At home and away.** Away from home it opens for a paired app or after signing in, as the rest of the library does, and the server still fetches every film and relays it, so the provider sees only your home. A portal on the internet may not send the server to an address at home, redirects included.
- **Where you left off** is kept on the server for each film and episode, beside the library's own; films and series the portal marks as for adults are left out until you switch them on in Settings. A portal is asked the way the players that speak it ask (a JSON POST with the key, a device's address and the program's name, else the key alone, else a form); the way that worked is remembered, and untidy JSON (a byte-order mark, stray commas, words around it) is read anyway.

The television pages and the apps have it too. The protocol was learned from the open-source players that speak it (EdemPlayer and OTT-Play) and is tested against a stand-in written from them, `scripts/fake-portal.py`; it has not met a provider's real portal yet, which is what **Check** is for.

## Films kept with a storage service (optional)

Films and shows kept at Dropbox can be part of the library without being copied home. *Settings → Cloud storage → Connect Dropbox*, once:

1. **An app of your own at Dropbox.** Dropbox is read through an app registered there, and Kinoteka has none of its own that every server shares: nobody stands between your server and your Dropbox. In the [Dropbox App Console](https://www.dropbox.com/developers/apps) press *Create app*, choose *Scoped access* and how much it may see (the whole Dropbox, or one folder of its own), give it a name nobody has taken, tick `files.metadata.read` and `files.content.read` on its *Permissions* tab, and copy the *App key* from its *Settings* tab into Kinoteka. The key is not a password; it says which app asks. (A copy of Kinoteka built with a key of its own skips this step: `KINOTEKA_DROPBOX_KEY`, or `KINOTEKA_BUILD_DROPBOX_KEY` when building.)
2. **The code.** *Open Dropbox* takes your browser to Dropbox, which asks whether the app may read your files and then shows a code. Paste it into Kinoteka. The server needs no address Dropbox could reach, so this works on a server that is only ever seen at home.
3. **A folder for a library.** *Add a folder* on the account lists its folders; the one you choose joins a library of films or of shows, an existing one or a new one (*Libraries → Edit → Cloud storage…* does the same from the library's side). A library can hold folders on disk and folders at the service together.

From then on:

- **One list.** What is found there is laid out by the same rules as a folder on disk ([How to lay out your folders](#how-to-lay-out-your-folders)): posters, NFO files and subtitles beside a film are read, and details are fetched as for any title. Each of its films and episodes has a small cloud at the bottom left of its poster, on the web client and the television pages; a show, a season or a collection has it when all of it is kept there.
- **Looked after by itself.** Every 15 minutes the server asks whether anything changed in those folders (one small question a folder) and scans the library when something did; *Look for new and removed files* in Settings says how often, down to never. **Scan now** on a library, and every start of the server, look in any case. When the service cannot be reached, or lets the server in no longer, nothing is taken out of the library for it: the account's line says *Connect again*, and connecting brings it back as it was.
- **Playing goes through the server.** A device that plays the file as it is gets it from the server, which fetches from Dropbox exactly the ranges the player asks for, so seeking costs nothing. Anything else is converted as it plays, as a film on disk would be. Away from home it plays for a paired app or after signing in, as everything does.
- **Only reading.** The server asks Dropbox for reading and for nothing else, so **Delete from disk…** refuses a title kept there and says why. *Remove account* forgets the account: its folders leave your libraries with the titles found in them, and nothing at Dropbox is touched.

What this first version does not do yet: fetch a film straight from Dropbox to the device (everything passes through the server, and so through your home's connection); repackage a film whose picture the device plays but whose container or sound it does not (such a film is converted whole); read subtitles inside a film without reading the film through (subtitle files beside it cost nothing); find shows lying in a folder of films (give the folder to a library of shows); Google Drive and OneDrive. The apps list and play what is kept there, without the cloud on the poster yet. It is tested against a stand-in written from Dropbox's documentation, `scripts/fake-dropbox.py`, and has not met the real Dropbox yet.

## Fetching details (optional)

If a title has no description or artwork, **More → Fetch details from TMDB** on its page looks it up on [The Movie Database](https://www.themoviedb.org/) and saves text, artwork and cast photos into the data folder. Hand-edited fields are never overwritten; fetched fields survive rescans.

**The language follows the title.** With the language left on *Automatic* (Settings, or the setup wizard), each title is fetched in the language its file or folder is named in: `Головоломка 2_2024_BDRip-AVC.mkv` gets its Russian title, description, genres, poster and logo, with "Inside Out 2" kept as the original title; `Inside.Out.2.2024.mkv` gets the English ones. The alphabet is what tells: Cyrillic means Russian unless letters only Ukrainian, Belarusian, Serbian, Macedonian or Kazakh have are in the name, and Greek, Hebrew, Arabic, Georgian, Armenian, Thai, Hindi, Japanese, Korean and Chinese names are recognised the same way. A name in Latin letters could be any of a hundred languages, so it means English. To have everything in one language whatever the files are called, choose that language instead of *Automatic*; the Fetch window also shows the language it is about to use and lets you change it for that one fetch.

TMDB leaves empty what nobody has written in a language. Where that is a description, or the name or description of an episode, the English one is used, so a show with two episodes translated out of ten still gets all ten. Names of people stay as TMDB has them.

**A name does not have to be tidy to be found.** TMDB finds nothing under a name with one word too many, so the lookup tries the title, its original title and the file's name, and then each of them made plainer: without a number in front (`02. Голодные игры - И вспыхнет пламя`), without what stands in brackets, and by the part in front of the dash, with the year to tell the parts of a series apart. What you type or paste into the Fetch window is treated the same way, rip tags and all.

### For every film and show

**Settings → Fetching details → Fetch every film and show on its own** (also in the setup wizard) does the above without the pressing. It is off as installed. Switched on:

- every film and show without details is looked up after each scan, and fetched in the language chosen there;
- when you choose another language, a title fetched in it before takes those details back at once, without asking TMDB (its cast as that language names them, and its poster and logo in that language too); only titles never fetched in it are fetched, once. A title whose language you picked by hand in the Fetch window keeps it. With one language chosen, directors' and actors' collections go by their names as that language writes them;
- a series of films is then called what TMDB calls it in that language ("The Hunger Games", "Голодные игры"), and films TMDB keeps in one set are shown as a series even where they are not in one folder. A film of the set that lies outside the folder of its series, a later part or a second copy, joins that series at the place its year gives it.

A title is only fetched when it is plain which one it is: a TMDB title of the same name and year (a year either side counts when only one fits), or the one title of that year whose name begins with the film's or with the name of the series the film is kept in; without a year, the only title of that name. TMDB is asked in the language the file is named in, whatever language the details are wanted in, so a film called «Голодные игры» is found and then fetched as "The Hunger Games" when English is what you chose. Anything else is left exactly as it is and listed under the switch with the reason, and **Find it** next to each opens the Fetch window for it. A wrong guess would put another film's poster and plot on a title where nobody would think to look, so the server does not guess.

With the switch off, one such run happens when you ask for it. While titles lack details, Home and every film or show library carry a line that says how many, with a **Fetch all** button (**Not now** puts it away until more titles arrive). Fetch all first asks what should come along with the details, the trailer, every extra or the theme music, and keeps the answer for every later fetch; Settings has the same button and the same three boxes. Home and the library pages show a line while a run is going and fill in as titles arrive; **Stop** ends it after the title it is on. Three failures in a row (the key was rejected, TMDB cannot be reached) end a run with the reason, which that line and Settings then show.

**One film at one click.** A film or show without details carries a small button on its card, on Home, in its library and in its series. One click fetches it by the same rule; if it is not plain which title it is, the Fetch window opens for you to pick.

**Media with every fetch.** *Settings → Fetching details → A fetch also gets* has three boxes, none ticked as installed: the trailer, every extra TMDB lists, and theme music (see the next section for what these are and where they come from). Whatever is ticked is downloaded for a title each time it is fetched: at one click, by hand, by Fetch all, or by the switch. A run fetches the details of every title first, which takes a minute or two, and then goes through the media title by title, which can take hours and a good deal of disk: a trailer is some tens of megabytes, and every extra of one film can be dozens of videos and several gigabytes. A title is ticked off when its downloads are through, so a run that is stopped, or a server that is restarted, carries on where it was; ticking another box later sends a run through the titles again for that alone. A download that fails does not hold up the others, **Try the failed downloads again** is offered afterwards, and five failures in a row (YouTube refuses, yt-dlp is out of date) end the run with the reason. So does a disk that is nearly full: a run stops when less than 5 GB is left on the disk the server keeps its data on, where these files go (the setting `fetch.keep_free_gb`, through the API, changes that figure). Something you pick for one title in its own window is downloaded ahead of whatever a run has waiting.

Fetching needs a TMDB key. The server uses the first of these that exists:

1. **Your own key**, entered in Settings or in the setup wizard. Either TMDB credential works: the short "API Key" or the long "API Read Access Token". Both are free at themoviedb.org under your account's settings, API.
2. **A key for this server**: `KINOTEKA_TMDB_KEY` in the environment (the Compose file, or `/etc/kinoteka/kinoteka.env`).
3. **A key that came with the build**: whoever builds Kinoteka can compile one in with `KINOTEKA_BUILD_TMDB_KEY` (a Docker build argument, or the `KINOTEKA_TMDB_KEY` secret of the release workflow), so that Fetch works with nothing typed.

A built-in key is never sent to a browser and never shown, but it is part of the program and can be read out of it, so it is not a secret: use a key registered for the purpose, and expect that TMDB can switch it off. If that happens the server says so and asks for a key of your own. Builds from this repository contain no key unless you add one.

If you publish builds with a key, the terms of TMDB's API are yours to meet. As of this writing they allow free use for non-commercial projects, ask for the notice below and TMDB's logo wherever its data is credited, and do not allow passing off the application as something else (the server identifies itself as `kinoteka/<version>` in every request). The notice is already in **Settings → About**; save TMDB's logo from its brand page as `web/tmdb.svg` before building and it appears beside it. Read the current terms yourself before shipping a key: this paragraph is a summary, not legal advice.

This product uses the TMDB API but is not endorsed or certified by TMDB.

## Extras and theme music (optional)

After a fetch, or any time from **More → Pull extras and music**, the server lists what exists for the title:

- **Trailers, teasers, featurettes, behind-the-scenes and clips** as TMDB lists them, in the title's language and in English. A trailer in the title's language comes first and is ticked for you; tick whatever else you want, or **Select all**.
- **Theme music** from [ThemerrDB](https://github.com/Themerr/ThemerrDB), an open, community-kept database on GitHub that maps titles to a theme song.

**Pull selected** downloads the ticked items one after another and shows progress. Videos are saved as H.264/AAC MP4 (up to 1080p) so they play everywhere without converting; music is saved as AAC. Everything lands in `<data>/metadata/items/<id>/`, appears on the title's page under **Extras** and **Music**, survives rescans, and can be removed again from the same window. Your media folders are not written to.

The downloads themselves are done by [yt-dlp](https://github.com/yt-dlp/yt-dlp), a separate program, because trailers and theme songs live on YouTube and Vimeo. Kinoteka starts it only for the items you ticked, in this window or under *A fetch also gets* in Settings. It needs to be installed on the server together with a JavaScript runtime (Deno, or Node 22+ with `KINOTEKA_YTDLP_ARGS="--js-runtimes node"`); the Docker image has both. Sites change, so a download can fail until yt-dlp is updated — the window shows yt-dlp's own explanation when that happens.

Music you already have is picked up by the scanner (`theme.mp3`, `theme-music/`, `Soundtrack/`). On a title's page a track plays when you tap it; **Settings → This device → Theme music** makes a title's theme start quietly whenever its page opens.

### The calendar of shows, and of films and shows together

**Movies** and **Shows** beside the calendar's name are two switches: its films, its shows, or both together, and never neither (the last one on stays on). It opens on films the first time; after that it opens as this browser left it, and its address says what it is of (`#/calendar?kind=show`, `?kind=all`), so a link and the Back button bring it back. A show stands on the day it **first aired**: a new season of a show that started years ago is not listed again. The ring counts the shows that started in each part and which of them your library has; the list has yours first, then TMDB's best known.

- **Together**, the ring and its middle say a number for each (*about 1,440 films*, *about 480 shows*), the list has the best known of either first, and every show carries a **TV show** mark on its poster, your own among them too. The country then goes each to its own: the films that came out there, the shows made there.

- **The filters are a show's.** *Made in* narrows to the shows made in a country (a show has no day of its own in each country, as a film has in each country's cinemas); *Creator* to whoever created or directed it; *Actor* and the words of a title as for films. With an actor, a creator or words, shows are listed wherever they were made.
- **A press looks at a show** as at a film: what TMDB tells of it (its story, the day it starts, how long an episode is, its seasons, score and rating, who created it, where it is shown and the first of its cast) and its trailer, pulled the same way. Under an [adult PIN](#the-adult-pin), a show rated for older than its age (TV-MA, say) plays no trailer in the window.
- **A show is pinned like a film**, where there is a library of shows: it joins your first library of shows with TMDB's details, its trailers, extras and theme music, and no season or episode. Among the shows its poster is greyed, with *Trailers only* and the day it starts; its page says so before anything else and offers the **Trailer** where **Play** would stand, and **Unpin**. When the show itself arrives with an episode to play, the next scan finds it (by TMDB's id, or before it is fetched by its name, and by its year where its folder says one): what was fetched for the pin moves to it and the pin goes. A film and a show that TMDB gives one number are two titles and two pins.
- **Online.** A show the provider's library has, among its series, is marked **Online** and opens there, as a film is.

The television pages have the same two switches above the months of their calendar, each with a tick while it is on, and the same mark on shows; what was chosen is kept on the set.

### The calendar narrowed to a genre, and a wide page filled

**Genre**, beside the country in the bar over the calendar, narrows it to one of TMDB's genres: the ring counts the films of that genre in each part, the list has them, and your own are those your library keeps under that genre. The address keeps it (`&genre=27`), so a link and the Back button bring it back; *All genres* widens the calendar again. It works with the country, an actor, a director and the words of a title together.

- **The genres are those of what the calendar is of.** TMDB numbers most genres alike for films and for shows, joins some for shows (*Action & Adventure*, *Sci-Fi & Fantasy*, *War & Politics*) and has some for one kind alone (*Horror* and *Romance* for films; *Kids*, *Reality* or *Talk* for shows). Of films and shows together the chooser has the films' genres and those shows alone have, and a film's genre finds the shows of the joined one that holds it: *Adventure* lists adventure films and *Action & Adventure* shows.
- **When a switch changes the kinds**, the genre stays where the new kinds have it, by the name they give it (*Adventure*, with the films turned off, becomes *Action & Adventure*), and is let go of where they have none such (*Horror*, with only shows left).
- **The names are TMDB's**, in the language your titles are fetched in. The chooser is not shown while the server cannot ask TMDB.
- **On the television pages** *Genre* stands beside the two switches and opens a list; what was chosen holds for as long as the pages are open.

On a wide page the ring stands at the left and the lists flow round it: beside the ring as far down as it goes, and under it across the whole width, on the same columns, so a long list leaves no empty column under the ring. On a narrow page the ring stands over the lists, as before.

### Looking at a film on the release calendar, and pinning it

A press on a film your library lacks opens a window over the calendar: what TMDB tells of it (its story, the day it comes out, its length, score and rating, its director and the first of its cast) and its trailer. The server starts pulling the trailer the moment the window opens, ahead of every other download and beside whatever is coming down already, and it plays in the window as soon as it is down. It takes a few seconds, so it is asked for sooner where that can be told: as soon as the pointer (or the keyboard) **rests on a film** for a moment, or a television's remote does, and let go of again if it moves on while the trailer still waits its turn. The trailer is the server's own copy, brought down with yt-dlp and played from your server: nothing is embedded from YouTube, so it plays on every screen, a television's too, and nobody's device talks to anyone but your server. **Pin** in the window keeps the film, as below, and the trailer you looked at is the pinned film's own at once: it is not pulled a second time. The trailer of a film looked at and not pinned stays in the cache folder for a few hours (the eight newest are kept), and is no part of your library. Closing the window before a trailer's turn has come takes it out of the queue. Under an [adult PIN](#the-adult-pin), a film rated for older than its age plays no trailer in the window: pin it, and its trailer plays from its page, where the PIN is asked for.

The quicker way: a film your library lacks also shows a **Pin** button when you point at it (on a phone or tablet, it is always shown; in the iPhone, iPad and Android apps, on its poster). Anyone who may watch may pin a film and unpin it, as it asks for details, trailers and extras and never for a film. Pinning it adds the film to your first library of films without a file: TMDB's details, artwork and cast are fetched at once, and so are its trailers, extras and theme music, whatever *A fetch also gets* says. Its page opens and says, before anything else, that only its trailers and extras are here and when the film comes out; the **Trailer** button stands where **Play** would. In the list of films its poster is greyed, with *Trailers only*, the day it comes out and its score. It is never picked at random or listed as recently added, and the calendar keeps it among TMDB's films, marked as pinned, without counting it as yours.

When the film itself arrives in any library, the next scan finds it (by TMDB's id, or, before it is fetched, by its name and year): what was fetched for the pin moves to the film, the film is fetched as the pin was, and the pin goes. **Unpin** on its page removes it with everything fetched for it. The television pages look at a film or a show the same way: a press opens a page of what TMDB tells of it, over its backdrop, and the trailer starts playing right there, behind the words, as soon as it is down; **Full screen** leaves the trailer alone on the screen (OK stops and starts it, the arrows move through it, Back brings the page back), and **Pin** or **Open Online** is where the remote starts. They show a pinned film or show greyed and play its trailers. A pinned film's first trailer does not wait for its other downloads, nor for anyone else's: it comes down at once, beside whatever is under way. Trailers need yt-dlp, as above, and room on the data disk.

## A real example in two minutes

`scripts/demo.sh` downloads *Sintel*, the Blender Foundation's open film (CC BY 3.0), into `./demo` and starts a server on it:

```sh
scripts/demo.sh                 # needs curl and a built kinoteka (or KINOTEKA=/path/to/kinoteka)
```

Open the address it prints, add your TMDB key under **Settings → Fetching details**, open the film, choose **More → Fetch details from TMDB**, pick the match, and then **Pull selected**. You end up with its description, cast, poster, backgrounds, trailer and theme music, all stored under `./demo/data`.

## Plugins and hooks

See [docs/PLUGINS.md](docs/PLUGINS.md). In short: put a script in `<data>/plugins/`, declare what it wants in a comment, and it receives events as JSON on stdin.

```python
#!/usr/bin/env python3
# kinoteka: events=playback.started,playback.stopped
import json, sys
event = json.load(sys.stdin)
print(event["event"], event["data"]["item"]["title"], file=sys.stderr)
```

Ready-made examples are in [`examples/plugins`](examples/plugins): an event log, a Home Assistant bridge, an NFO writer and a trailer downloader that writes into the media folder itself.

## Apps

The server is built API-first so that native apps are thin clients: [docs/API.md](docs/API.md) describes the endpoints and the playback handshake. It announces itself on the home network (mDNS, `_kinoteka._tcp`), so an app at home finds it without being told; where an app is on another network, the few letters under *Settings → Phones and other devices* say where the server is (`xu` for 192.168.2.10), and the QR code there opens the web client on a phone. Today the bundled web client covers phones (add it to the home screen) and desktops, and a television's browser gets pages of its own, at `/tv/`. The web client is usable with a remote's arrow keys too, for whoever asks for it: `?tv=1` gives it larger type. Native Android/Android TV and iOS/tvOS apps are on the [roadmap](ROADMAP.md).

### In a television's browser

`http://<server>:8321/tv/` is Kinoteka for a remote: films, shows and collections as tiles, the release calendar a month at a time, of films, of shows or of both, narrowed to a genre if you like (a title looked at with its trailer playing, pinned at a press, or opened Online), live television (channels as tiles, up and down change the channel, as a set's own do) and the provider's library (its sections, filters, films and series, its search, and what to go on with), a title's page with its seasons, extras and cast, search, and a player with sound tracks, subtitles and the picture's quality. **Search** in the bar looks through your library; on the Online tab it reads **Search Online** and looks through the provider's. One thing is picked out at a time; the arrows move, OK opens, Back goes up. *Settings → Phones and other devices* shows the address to type.

- **From the server's plain address.** A television's browser is sent to these pages by itself (it is told by what it calls itself), and so is any browser too old for the web client. `?tv=0` in the address keeps a television on the web client, `?tv=1` on the web client's larger layout, and either is remembered.
- **Old televisions too.** The pages are plain scripts with no build step, written for the browsers televisions keep for life (LG's webOS from 2016, Samsung's Tizen from 2017).
- **A television only watches.** It pairs by itself and is listed under *Settings → Phones and other devices* as an LG TV, a Samsung TV or a Television. It sees films and shows, never photos, changes nothing in the library, and stays at home. It cannot sign in, so the home network has to be *Open* or *Watch freely*.
- **Converted films.** LG's and Samsung's browsers play the server's converted stream themselves; any other browser is handed hls.js from the web client's files, and only then.
- **Its own settings.** *Settings* there keeps, for that television alone: the pages' language (the television's, English or Russian); the sound and the subtitles a film starts with (as last chosen while watching, to begin with; or the film's own sound or a language, and subtitles off, only forced ones, when the sound is in another language, or always); the largest picture to ask for (a film kept in several sizes then plays from the one that fits, and a larger one is made smaller where the server converts); a title's theme, softly, as its page opens; the next episode by itself, eight seconds after one ends; and the first page's tabs: each can be switched off (the last one in sight stays), and the page opens where it was left, on its first tab, or on one chosen by name. Nothing of it leaves the television.
- **For apps.** An app for a television can be a first page that finds the server and opens these pages: `GET /tv/hello` tells it a server that has them is at an address. Or it can carry these pages in its own package and ask the server for data alone, as Kinoteka for Samsung televisions does ([docs/API.md](docs/API.md), "The television pages").

They load nothing from anywhere but the server. Not yet run on a television: they are driven in Chrome at a television's size (`scripts/tv-walkthrough.py`).

## Updates and releasing

Updates are single files, `kinoteka-<os>-<arch>.tar.gz`, containing the binary, a manifest and an Ed25519 signature. A server installs one only if the signature matches a key compiled into it, the target matches and the version is newer; it then smoke-tests the new binary, keeps the old one as `kinoteka.old` and restarts in place. The same file works for the **Install from a file** button on machines without internet.

To publish your own builds:

1. `kinoteka keygen --out release.key` — keep `release.key` secret.
2. Put the printed public key into [`keys/release.pub`](keys/release.pub) and commit it.
3. Add the contents of `release.key` as the repository secret `KINOTEKA_SIGNING_KEY`.
4. Push a tag `vX.Y.Z` that matches `Cargo.toml`. The [release workflow](.github/workflows/release.yml) builds static Linux binaries, signs the bundles and attaches them to the GitHub release.

Without steps 1 to 3 the workflow still publishes the binaries, unsigned: a server installed from them cannot update itself, and is updated by hand.

Builds made by that workflow look for updates in the repository they were built from; others can set it in Settings. In containers, self-update is off (`KINOTEKA_NO_SELF_UPDATE=1`): pull a new image instead.

## What the server is doing

Settings → Ops shows what the server has been doing since it started: the requests it answered and the data it sent, in the last hour minute by minute and in all; how long answers usually took, and how long the slow ones; the same by what was asked for (pages, lists and details, pictures, films and music); what is going on right now (films going out, conversions, scans, load, memory); and the room on each disk the data and the libraries are on, with what Kinoteka keeps there itself. Nothing of it is written down or sent anywhere: the count begins again with the server.

## Configuration

| Flag | Environment | Default | |
|---|---|---|---|
| `--data` | `KINOTEKA_DATA` | chosen and created for you (see [Just running it](#just-running-it)) | Database, artwork, cache, plugins |
| `--bind` | `KINOTEKA_BIND` | `0.0.0.0:8321` | Listen address |
| `--ffmpeg`, `--ffprobe` | `KINOTEKA_FFMPEG`, `KINOTEKA_FFPROBE` | from `PATH` | |
| `--yt-dlp` | `KINOTEKA_YTDLP` | from `PATH` | Downloader for extras and theme music; optional |
| `--yt-dlp-args` | `KINOTEKA_YTDLP_ARGS` | | Extra options for it, space separated (`--js-runtimes node`, `--proxy …`) |
| `--offline` | `KINOTEKA_OFFLINE` | off | Never contact the internet |
| `--no-self-update` | `KINOTEKA_NO_SELF_UPDATE` | off | Report updates, never install them |
| `--log` | `KINOTEKA_LOG` | printed | Write what the server says into this file instead of printing it. One that has grown past 5 MB is put aside as `FILE.old` at the next start |
| `--home-nets` | `KINOTEKA_HOME_NETS` | private ranges | What counts as the home network (see below) |
| `--trusted-proxies` | `KINOTEKA_TRUSTED_PROXIES` | | Reverse proxies whose `X-Forwarded-For` is believed |
| `--allowed-hosts` | `KINOTEKA_ALLOWED_HOSTS` | | Extra host names that count as home-network names |
| | `KINOTEKA_RUN_AS` | `1000:1000` in the image | When started as root with a data folder that is new or root's: the user id (and group id) to hand it to and continue as |
| | `KINOTEKA_TMDB_KEY` | | A TMDB key for this server; one saved in Settings takes its place |
| | `KINOTEKA_DROPBOX_KEY` | | The key of a Dropbox app for this server, so that connecting an account asks for none (see [Films kept with a storage service](#films-kept-with-a-storage-service-optional)) |
| `--demo` | `KINOTEKA_DEMO` | | Run as a public demo of the library in this folder (see [A public demo](#a-public-demo)) |
| `--demo-media` | `KINOTEKA_DEMO_MEDIA` | | Where a demo's players fetch the films its `demo.json` says are kept there |

Everything else (libraries, access switches and accounts, TMDB key, hooks, plugins, update repository) is set in the web client. Accounts and the access switches can also be managed from the command line, which is how you get back in after a forgotten password:

```sh
sudo kinoteka user add roma                              # asks for the password; the first account is an admin
sudo kinoteka user add parents --viewer
sudo kinoteka user passwd roma                           # new password, signs the account out everywhere
sudo kinoteka user list
sudo kinoteka access --outside signin --home watch
docker exec -it kinoteka kinoteka user passwd roma       # the same inside the container
kinoteka --data /somewhere/else user list                # a server you started by hand with --data
```

These commands, and `kinoteka setup`, find the installed service's data folder and port by themselves. Run as root they still act as the data folder's owner, so no file ends up belonging to root. A running server picks such changes up within a few seconds.

## Access

**Out of the box, only the home network gets in.** Every connection is sorted by the address it comes from:

- **Home** means the machine itself, the private IPv4 ranges (`10/8`, `172.16/12`, `192.168/16`), link-local addresses, IPv6 unique-local addresses, and the IPv6 networks the server is directly attached to (at home those are public addresses, but they are still your network).
- **Outside** is everything else.

Two switches under **Settings → Access** decide what each side may do:

| Switch | Choices |
|---|---|
| From outside the home network | **Refuse** (default): the connection gets a short page saying the library only opens at home, and nothing else — no web client, no API. **Paired devices**: only phones and televisions paired at home come in, encrypted by the server itself (see below). **Sign in**: paired devices come in, and anyone else may use the library after signing in. There is no setting that lets the outside in without one or the other. |
| On the home network | **Open** (default): no sign-in, everyone can watch and change everything. **Watch freely**: everyone can watch; changing the library, settings or accounts needs an admin sign-in. **Sign in**: everyone signs in. |

Accounts are **admins** (everything) or **viewers** (browse and play; no settings, no editing, no fetching, no server paths, no folder browser). The first account you add is an admin. The server refuses changes that would lock you out, and `kinoteka user passwd` on the server itself always gets you back in.

### What the server does to keep "home" honest

A media server that trusts local addresses is only as good as its idea of "local", so the rules fail closed:

- **A proxy in front makes everything look local.** With a reverse proxy, tunnel or CDN on the same machine, every request arrives from `127.0.0.1`. Kinoteka therefore treats any request that carries proxy headers (`X-Forwarded-For`, `Forwarded`, `Via`, `X-Real-IP`, `CF-Connecting-IP`…) as coming from outside, unless the proxy is listed in `--trusted-proxies`. For a listed proxy it takes the right-most address in `X-Forwarded-For` that is not itself a trusted proxy, so a client cannot talk its way in by sending its own header. The proxy must set or append that header; if a listed proxy sends none, the request counts as outside. nginx and HAProxy add no such header until told to (`proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`, `option forwardfor`). As a backstop for a bare nginx, requests in HTTP/1.0 — which nginx speaks to the server behind it by default, and no browser or player does — count as outside as well.
- **So does a router or container bridge that rewrites source addresses.** Connections that arrive from the default gateway's own address count as outside. That covers Docker's user-space proxy, rootless containers and routers that masquerade forwarded ports. If your VPN ends on the router and hides clients behind its address, list that address by hand: `--home-nets +192.168.2.1`.
- **Other websites cannot ride on a home browser.** A request that names the server by anything but an IP address or a home-style name (`localhost`, single-label names, `.local`, `.lan`, `.home.arpa`, `.internal`, `.ts.net`, plus `--allowed-hosts`) loses its home status, which stops DNS-rebinding. State-changing requests from another origin are refused, session cookies are `HttpOnly` and `SameSite=Lax`, and responses carry `Cross-Origin-Resource-Policy: same-origin`.
- **What home means is a start-up option, not a web setting.** `--home-nets 192.168.2.0/24` replaces the built-in list (the machine itself always stays), for example to keep a guest Wi-Fi out; a list that starts with `+` adds to it instead, for example `+100.64.0.0/10` for a Tailscale network. Nobody can widen it from a browser, not even an admin whose session was stolen.
- **Passwords** are at least ten characters and stored as Argon2id hashes. Sign-in gives the same answer for a wrong password and an unknown name, and is cut off after five wrong attempts per address (per /64 for IPv6) in ten minutes, and for all outside addresses together after forty. Sessions are random 256-bit tokens of which only a hash is stored; they end after thirty days without use, on sign-out, and everywhere at once when the password changes.

Settings → Access shows the address you are connected from, which side it was sorted to, and the ranges, gateway and proxies the server is working with.

### Phones and televisions, at home and away

Kinoteka's apps **pair by themselves** the first time they open on the home network: the app gets a token of its own and, at the same time, learns how to reach home from outside and the fingerprint of the server's own certificate. Nobody types anything.

- **Apps only watch.** Whatever account they were paired under, they never manage the server, and they are never shown a library of photos: photos stay on the web client at home.
- **Away from home, only paired apps the owner allowed.** The first phone or tablet paired may go out at once (it is the owner's); a television and every other app waits under **Settings → Phones and other devices** for one tap. The same list shows each app, its owner, where it was last seen from (home or outside), and what it watched; an app can be renamed, kept home, or unpaired, which cuts it off at once.
- **A guest pass, for somebody else's phone.** An admin (or a phone the owner lets share: **Hands out guest passes** in the same list, or from that phone itself at home) makes a pass that lasts an hour, a day, a week, or until it is taken back, and hands it over as a QR code or a link. On the guest's phone the link opens Kinoteka, or its store page first; once it is installed, the same code opens it. The guest's phone joins from wherever it is (from outside, over the server's own TLS) and watches as a paired phone does: films and shows, live television, the provider's library, and films kept on it. When the pass ends its phone is cut off; taking the pass back, or unpairing the phone, cuts it off at once. A pass's key pairs one phone, once, and a key nobody used stops working after a week.
- **A settings PIN, against guests at home.** Where the home network may manage the server, anyone on the Wi-Fi can change it. With a settings PIN (Settings → Settings PIN) they watch, and libraries, access, settings and guest passes ask for the PIN in each browser once; a phone gives it to hand out guest passes. Admins signed in with a password are not asked. Forgotten: `kinoteka settings-pin --off` on the server's machine.
- **Encrypted, with nobody in between.** The server answers TLS on the same port as plain HTTP, with a certificate it made for itself the first time it started (in the data folder, `tls/`). No certificate authority is asked and nothing on the internet is contacted: an app trusts exactly the certificate it saw at home. A paired app is refused over plain HTTP from outside.
- **A television where you are.** Away from home (or on a VPN into home, or with a television on a network at home the server does not see) the server cannot reach the television in front of the phone, so the app drives it itself: it finds the televisions with Google Cast on the Wi-Fi it is on, fetches the film from home over its own encrypted connection, and passes it on to the television from the phone's address there, answering only that television and only for that film. The key the app is given opens nothing without its token, and is taken back when it stops or falls silent. The phone stays with the television meanwhile: Android keeps it going with the screen off; an iPhone keeps Kinoteka open with its screen dark, and picks the film up where it stopped if it locks anyway. Which way a film goes is decided for each television, with no setting: one the server reaches, the server plays on.
- **A film taken along.** An app that may watch away from home may also keep a film on its device, to watch where it cannot reach the server at all: the file as it is, or converted down to the quality chosen, fetched in the app's own time. The owner sees in the same list which device kept what. What was watched meanwhile is told to the server afterwards, and gives way to anything watched at home since.
- **Where home is.** Under **Settings → Access → Reaching home from outside**, give the home's address on the internet: type it (or a name that follows it, such as a dynamic-DNS name), or press **Look up**, which asks Cloudflare, then ipify, once which address the home's connection has. If your router has UPnP, the server can instead ask the router for its public address with NAT-PMP (UniFi, OpenWrt, pfSense and most routers answer it when UPnP is on), keep it up to date, and ask it to forward the port too. Nothing is asked of the router or the internet unless you choose it. Apps pick up a changed address the next time they are home.

So for apps away from home: set **From outside the home network** to **Paired devices**, forward the server's port on the router (or, with UPnP, let the server ask the router to), and give the home's address.

### The adult PIN

Under **Settings → Adult PIN**, a PIN of four to eight digits and an age. Every film or show rated for anyone older than that age (PG-13 is 13, R and TV-MA 17, 16+ and FSK 16 are 16; a rating it does not understand, or none, counts for nothing) then asks for the PIN before it plays, goes to a television or is kept on a phone: on the web, on the television pages and in every app, as the server refuses it without. Any title can be marked to ask for it whatever its rating, in its **Edit details**; an episode asks by its show. Entering the PIN opens that title, on that device, for four hours. A locked title shows a lock on its card, is never picked by **I'm lucky**, and is not seen by a television without the app (DLNA).

Changing the age, unmarking a title, rating one down or taking the PIN off all take the PIN. Five wrong ones in a row make every device wait before the next try, longer each time. A forgotten PIN is taken off on the server's machine: `kinoteka pin --off` (in Docker, `docker compose exec kinoteka kinoteka pin --off`).

A film already kept on a phone plays there without asking: the PIN was asked for when it was kept.

### Reaching it from a browser outside

For a browser, Kinoteka's own certificate is a stranger, so either

- **use a VPN** into the home network (WireGuard, Tailscale): nothing is exposed and the access switches can stay as they are — add the VPN's range to `--home-nets` if its clients should count as home, or
- **put a reverse proxy with HTTPS in front** (Caddy, nginx, Traefik), list it in `--trusted-proxies`, switch outside access to **Sign in**, and consider **Watch freely** for the home network so that only admins can add accounts.

Signing in from outside over plain HTTP sends the password in the clear; the sign-in form says so when it happens.

Limits worth knowing:

- A forwarder that adds no headers, speaks HTTP/1.1 and is not the gateway cannot be told from a local program: an SSH tunnel to the server itself, a TCP port forwarder, HAProxy or a hand-tuned nginx without forwarding headers. If you run such a thing, set the home network to **Sign in**. Settings → Access warns when it sees you arriving from the server's own address.
- Once a proxy on the same machine is trusted, requests from that machine that do not come through the proxy count as outside too. Scripts on the server sign in for a token (see [docs/PLUGINS.md](docs/PLUGINS.md)); plugins get their own.
- At home, reach the server by its address or a home-style name. Under your public name you are asked to sign in like everybody else, unless you list the name in `--allowed-hosts`.
- Watch progress is shared by everyone; per-account progress is on the roadmap.

## A public demo

`kinoteka --demo <folder>` runs the server as a public demo of the library in that folder: everyone may look and watch, from anywhere and without signing in, and nothing can be changed. It is how [kinotk.com](https://kinotk.com) lets the apps try a library before anyone has a server of their own (`https://demo.kinotk.com`).

The folder holds a `demo.json` that names its libraries (folders under it, of films or shows) and how the demo starts: collections someone made, films watched through, films begun and shows watched a few episodes in. The first time the server starts on an empty data folder it sets all that up through its own API, as an owner would, and answers `503` until it is done; after that it starts as it was. `site/demo/make-library.py` writes the demo.json of kinotk.com's library.

In a demo, every request is that of someone who watches, away from home: a token or a proxy's word changes nothing. Reading what a viewer may read is open, except the owner's things (the TMDB key, the ways in, sessions) and televisions; asking how to play a film is answered; what a player tells of how far it got, or of a film watched, is taken and dropped; everything else is refused with `403` and `"demo": true`. Nothing is converted: a demo's films are made to be played as they are by every player. A demo never contacts the internet, never replaces itself and does not announce itself on the network.

`--demo-media https://media.example.com` sends players elsewhere for the films' bytes: a film that demo.json lists under `media` (its path under the folder, and its name on that host) is answered with a redirect there. The server still reads its own copy of every file, which for such a film may be a stand-in of the same length, picture size and sound.

## Development

```sh
cargo test                                   # unit tests
scripts/make-test-library.sh /tmp/media      # synthetic library (needs ffmpeg)
python3 scripts/smoke-test.py                # end-to-end: first run, scan, playback, HLS, subtitles, plugins, access, pulling, names and languages, live television, a provider's library of films, films kept with a storage service, setup, updates
python3 scripts/fake-tv-provider.py --more 40   # a stand-in television provider: prints a playlist link to add in Settings
python3 scripts/test-image.py kinoteka:test  # a built image as a real container (needs Docker): data folder, giving up root, playback
python3 scripts/tv-walkthrough.py http://127.0.0.1:8321   # the television pages with a remote's keys (needs playwright and Chrome; see its first lines)
node scripts/web-checks.mjs                  # the web client's rules that need no page: what a film starts with on a device, and which tabs it shows and opens on
python3 scripts/web-walkthrough.py http://127.0.0.1:8321  # Settings → This device, the player and the bar's tabs in Chrome (needs playwright and Chrome; see its first lines)
python3 scripts/fake-dropbox.py --root /tmp/account   # a stand-in Dropbox over a folder of yours, to connect in Settings (its first lines say how the server is pointed at it)
python3 scripts/fake-tmdb.py --port 8398     # a stand-in TMDB, for looking at the release calendar without a key (its first lines say how the server is pointed at it)
# scripts/fake-ytdlp.py stands in for yt-dlp the same way (`--yt-dlp scripts/fake-ytdlp.py`): every trailer is a test picture, brought down in a couple of seconds
python3 scripts/calendar-walkthrough.py http://127.0.0.1:8321  # the release calendar in Chrome, films and shows, on a server that asks the stand-in TMDB (see its first lines)
```

On a server that asks the stand-in TMDB and has the stand-in portal's line, `tv-walkthrough.py` also walks through the Online tab, its search and the calendar's films and shows; on any other it says that it passed them over.

Run as root (in a container, say), the smoke test also checks that the server hands its data folder over and gives up root; otherwise it checks the message for a folder it cannot write to.

In debug builds the web client is read from `web/` at run time, so UI changes need no rebuild. There is no JavaScript build step.

The television pages (`web/tv/`) are held to what a 2016 television's browser reads: JavaScript as it was in 2009 (`var` and `function`; no arrow functions, classes, template strings, `let`, `const`, `fetch` or modules, though `Promise` is there), flexbox with its `-webkit-` names, no CSS variables, grid, `gap` or `inset`, and keys told by `keyCode`. `for f in web/tv/js/*.js; do npx acorn@8 --ecma5 "$f" > /dev/null; done` catches newer syntax.

## Status

Version 0.3 adds the two install paths (container, systemd service), the setup wizard in the browser and the terminal, a data folder the server creates and owns by itself, a TMDB key that can come with a build, the published container image, details fetched in the language each title is named in, film series made from folders, and fetching for the whole library, at a button or a switch, with its trailers, extras and theme music if you tick them. 0.2 added access control, theme music and pulling extras.

Checked on every change by this repository's workflows, on GitHub's Linux x86-64 machines: the unit tests, the end-to-end smoke test, and the container path for real: the image is built, started as a container and played from (`scripts/test-image.py`), and installed with `scripts/install.sh` on Docker Compose. The web client is driven in Chrome during development.

Not yet run for real: a provider's library of films (its protocol was learned from EdemPlayer's and OTT-Play's code and is tested against a stand-in written from them, `scripts/fake-portal.py`; no real portal has answered it yet), live television with a real provider (it is tested against a stand-in, `scripts/fake-tv-provider.py`, and was loaded with a real provider's playlist of 3,383 channels; that provider's guide and its channels have not been fetched by it yet), the television pages (driven in Chrome at a television's size with a remote's keys; no television's own browser has opened them yet), playing on a television (casting, by the server at home and by the apps away from it, is tested against a stand-in Chromecast, `scripts/fake-chromecast.py`, written from the Cast protocol as other open-source senders speak it, and AirPlay in a browser with it made up; no Chromecast or Apple TV has played a film from it yet), DLNA (checked with requests written from the UPnP and DLNA specifications and from what Samsung televisions send; no television has browsed it yet), `kinoteka install` on a machine with real systemd (it was run as root against a stand-in for `systemctl`), hardware encoding (implemented with automatic fallback, never run on real hardware), a picture passed on untouched on anything but a computer (such films were played by ffmpeg's HLS client, by hls.js in Chrome and by Chrome's own HLS player; no iPhone, Roku, Chromecast or television has played one yet, which is what the switch under *Settings → Playback* is for), and the release workflow. TMDB, YouTube downloads through yt-dlp and GitHub releases are tested against local stand-ins: fetching in a title's language, and which answer of a search is taken for a title, are checked against a stand-in written from TMDB's documentation, not against TMDB itself. How many titles of a real library the automatic fetch places on its own is therefore not known yet, and the downloads of a run over the library were made by a stand-in for yt-dlp, not from YouTube. See [ROADMAP.md](ROADMAP.md) for what is next.

## License

MIT — see [LICENSE](LICENSE). Bundled third-party work: [hls.js](https://github.com/video-dev/hls.js) (Apache-2.0) and the [Jost](https://github.com/indestructible-type/Jost) typeface (SIL OFL 1.1); their licenses are in `web/vendor` and `web/fonts`.
