# Changelog

## 0.3.0

### Added

- **Two supported ways to run it, each with an installer.** `sudo kinoteka install` sets the server up as a systemd service: a user of its own, the program in `/opt/kinoteka`, a hardened unit, a settings file in `/etc/kinoteka`, started now and at boot (`--dry-run` shows it all first; `kinoteka uninstall` removes it and keeps your data). `scripts/install.sh container` asks for your media folders, writes them into a Compose override, builds and starts the container. `scripts/install.sh` alone asks which of the two.
- **A setup wizard at the first start**, in the browser and in the terminal (`kinoteka setup`): pick the folders (found ones are suggested with a guess at what they hold), see whether Fetch has a TMDB key, and decide who may open the server. It can be skipped, and run again from Settings → About.
- **The server makes its own data folder.** Without `--data` it uses `~/.local/share/kinoteka` (`/var/lib/kinoteka` for root, the state directory under systemd). Started as root, as in a container, it creates the folder, hands it to the right user and gives up root for good; `KINOTEKA_RUN_AS` names that user for a folder that is new or root's.
- **A TMDB key can come with a build** (`KINOTEKA_BUILD_TMDB_KEY` at build time) or with a server (`KINOTEKA_TMDB_KEY`), so Fetch works with nothing typed. A key saved in Settings always takes its place. TMDB's long "read access token" is accepted as well as the short API key.
- Clearer answers when a folder cannot be used: whether it is missing, a file, or closed to the user the server runs as, and what to do about it.
- **A published container image**, `ghcr.io/roman-shuhov/kinoteka`, built by a workflow from every commit on main and every release, after the image has been run as a real container (`scripts/test-image.py`) and installed with the script on real Docker Compose. `scripts/install.sh container` fetches it, and builds from the checkout only when asked (`--build`) or when it cannot be fetched.
- `scripts/install.sh container` notices a container of the same name or a taken port before it starts anything, and says how to replace the old one or run both (`--name`, `--port`).
- **Media on a NAS**: the setup wizard offers a share's folders one by one (three levels deep on a plain machine, and whatever was mounted in a container), guesses films, shows, photos and home videos from what is inside when a name says nothing, and skips a NAS's snapshot and recycle folders. `scripts/install.sh` lets a share that is mounted late, or again after an outage, appear inside the container. See "Media on a NAS" in the README.
- The server refuses to open a database that another program made (the earlier Python Kinoteka used the same file name) instead of adding its tables to it.
- **The language of fetched details follows the title.** The language setting now starts on *Automatic*: a title whose file or folder is named in Cyrillic is looked up and fetched in Russian (or Ukrainian, Belarusian, Serbian, Macedonian, Kazakh when the letters say so), one named in Greek, Hebrew, Arabic, Georgian, Armenian, Thai, Hindi, Japanese, Korean or Chinese in that language, and one in Latin letters in English. Title, description, genres, poster, logo, seasons and episodes all come in that language, the original title is kept beside it, and trailers in that language are listed first. One language for everything can still be chosen, by name instead of by typing a code, and the Fetch window shows the language it is about to use and can change it for one fetch.
- **English fills what TMDB lacks in a language**: a missing description, and the names and descriptions of episodes nobody has translated ("Эпизод 4" becomes the episode's real name).
- **Russian names are read the way they are written**: the year as `1973г`, `1973 г.` or `(1973 год)`; `Сезон 2. Серия 5`, `3-я серия`, `1-й сезон`, `Выпуск 15`; folders called `Субтитры`, `Трейлеры`, `Бонусы`, `Удалённые сцены`, `Саундтрек`; `Режиссёрская версия` as the cut; the release tags of Russian trackers (`WEB-DLRip`, `HDTVRip`, `BDRip-AVC`, `DVD9`). The setup wizard recognises `Фильмы`, `Сериалы`, `Мультфильмы`, `Фото` and the like.
- A name that gives the title in two alphabets, `Побег из Шоушенка (The Shawshank Redemption)` or `Брат - Brother`, is split: the first is the title, the second the original title, and search finds both.
- A subtitle file that does not name its language gets one from its text when the alphabet tells it (Russian, Ukrainian, Greek…) or when it is English.
- When a search for a title finds nothing, Fetch tries the title's other names: its original title and what its file is called.

### Fixed

- **A scan no longer takes an unreachable folder for deleted films.** A library folder that is completely empty (an unmounted disk or network share), or that could not be read all the way through, now keeps everything the library knows about it, and the library says why. Before, only a missing folder was protected. Titles are removed only where the scan could really look, or when a folder is taken out of the library, which until now left its titles behind.
- A film asked for in the first seconds after a start could be refused with "ffmpeg with H.264 encoding is not available": the server was still looking at what its ffmpeg can do. Playback now waits for that answer. Found by running the image as a real container.
- **Search and alphabetical order with letters beyond A to Z.** Names a Mac stored with letters and their marks apart ("й" as "и" and a breve) were not found by typing them; "Ёлки" stood after "Яма", and "Élan" after "Zebra"; "amelie" did not find "Amélie". Titles are now brought to one form, "ё" counts as "е", and accents no longer stand in the way. Existing libraries are re-keyed once at the first start.
- A title that ended in brackets lost the closing one (`Побег из Шоушенка (The Shawshank Redemption`), and one that began with them lost the opening one (`500) Days of Summer`). A cut named in brackets, `Blade Runner (Final Cut)`, is now read as the cut.
- A file whose name is not UTF-8 text (Windows-1251 or KOI8-R bytes left by an old FTP or Windows client) became a title made of question marks that could not be played. Such files are left out, and the library says how many there are and which comes first.

### Changed

- The Docker image no longer has a fixed user. It starts as root and drops to the owner of `/data` (or `KINOTEKA_RUN_AS`), so `mkdir data` and matching user ids are no longer needed. Start it with `--user` to choose the user yourself, as before.
- The Compose file no longer lists placeholder media folders; add yours, or let `scripts/install.sh container` write them.
- `--data` no longer defaults to `./data`. An existing `./data` folder is still found and used when the server is started in the same place.
- `packaging/kinoteka.service` is now exactly the unit `kinoteka install` writes (data in `/var/lib/kinoteka` through `StateDirectory`, settings from `/etc/kinoteka/kinoteka.env`).
- The `tmdb.language` setting is `auto` unless set, and takes `auto` or a language tag (`ru`, `ru-RU`, `pt-BR`); anything else is refused. It used to be `en-US` and took any text.
- Among a title's trailers, one in the title's language now comes before an official one in another language.
- The database moves to schema version 3 (the re-keying above). A database opened by this version can no longer be opened by an older one.

## 0.2.0

### Added

- **Access control.** Connections are sorted into home and outside by their address. Outside connections are refused by default; switch them to *Sign in* to let them in with an account. The home network can be *Open*, *Watch freely* (sign in only to manage) or *Sign in*.
- **Accounts** with two roles, admin and viewer, managed in Settings → Access or with `kinoteka user …`. Argon2id password hashes, hashed session tokens, sign-in throttling, a list of signed-in devices.
- `--home-nets` and `--trusted-proxies` to define what home means and which reverse proxies are believed.
- **Theme music and soundtracks**: `theme.mp3`, `theme-music/` and `Soundtrack/` next to a movie or show are picked up and play from the title's page; optional quiet theme playback per device.
- **Pull extras and music**: lists a title's trailers and extras (TMDB) and theme song (ThemerrDB on GitHub) and downloads what you tick with yt-dlp into the data folder.
- A token for plugins (`KINOTEKA_TOKEN`) and three new events: `auth.signed_in`, `auth.failed`, `access.changed`.
- `scripts/demo.sh`: a real, openly licensed film to try all of this on.

### Changed

- **Upgrading from 0.1:** anything that does not come from a private address, the machine itself, or the server's own IPv6 network is now refused until outside access is switched on. That includes VPN ranges such as Tailscale's `100.64.0.0/10` (add them with `--home-nets +100.64.0.0/10`) and anything arriving through a reverse proxy (list it in `--trusted-proxies`).
- The Compose file uses host networking so the server sees real client addresses, and the image now contains python3, yt-dlp and Deno.
- Viewers do not see server file paths; internal error details are shown to admins only.
- The database moves to schema 2 on first start; older databases are upgraded in place.

### Fixed

- A failed TMDB request could show the request address, including the API key, in its error message.
- The Docker image had no Python, so Python plugins could not run in a container.

## 0.1.0

First working cut: libraries for movies, shows, photos and home videos; direct play and on-demand HLS conversion; local artwork, NFO, extras and subtitles; collections; the opt-in TMDB fetch; plugins and hooks; signed updates from GitHub or a file; the embedded web client.
