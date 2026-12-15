# Plugins and hooks

There are two ways to connect Kinoteka to something else:

- a **plugin**: a script on the server that Kinoteka starts when something happens, or when someone presses a button the plugin added;
- a **hook**: an address Kinoteka posts events to, for apps that already listen for webhooks.

Both receive the same events.

## Plugins

A plugin is a file in `<data>/plugins/` — a Python script, a shell script, any executable — or a folder there with a `main.py`, `main.sh`, `main.js` or `main` inside. It says what it wants in comment lines near the top:

```python
#!/usr/bin/env python3
# kinoteka: name=Lights
# kinoteka: description=Dims the lights while something plays
# kinoteka: events=playback.started,playback.paused,playback.stopped
# kinoteka: timeout=10
```

| Directive | Meaning |
|---|---|
| `events=` | Comma-separated events to be started for. `*` is everything, `playback.*` a family |
| `action=` | Adds a button with this label to title pages (under **More**) |
| `kinds=` | Limits the action to some kinds of item: `movie`, `show`, `season`, `episode`, `album`, `video` |
| `timeout=` | Seconds before the script is stopped (default 60) |
| `name=`, `description=` | Shown in Settings |

Several directives can share a line, separated by `;`. Files are run directly when they are executable, otherwise by extension (`.py` → `python3`, `.sh` → `sh`, `.js` → `node`). New and changed scripts are picked up immediately; **Settings → Plugins** lists them, shows their last run and lets you switch them off. A file whose name ends in `.disabled`, or starts with `_` or `.`, is ignored.

### What a plugin receives

One JSON object on standard input:

```json
{
  "event": "playback.started",
  "time": 1765300000,
  "data": {
    "item": {"id": 3, "kind": "movie", "title": "The Matrix", "year": 1999, "show": null, "season": null, "episode": null,
             "path": "/media/movies/The Matrix (1999)", "files": ["/media/movies/The Matrix (1999)/The Matrix (1999).mkv"]},
    "library": {"id": 1, "name": "Movies", "kind": "movies"},
    "position": 0, "duration": 8160.0
  },
  "server": {"name": "Kinoteka", "version": "0.4.0", "url": "http://127.0.0.1:8321"}
}
```

and these environment variables: `KINOTEKA_EVENT`, `KINOTEKA_URL` (the local API — see [API.md](API.md)), `KINOTEKA_TOKEN`, `KINOTEKA_DATA_DIR`, `KINOTEKA_VERSION`. The working directory is the plugins folder (or the plugin's own folder).

A plugin that calls the API should send `Authorization: Bearer $KINOTEKA_TOKEN`. The token gives it full rights however the access switches are set, is made new at every server start, and is accepted only from the server's own machine:

```python
import os, urllib.request
request = urllib.request.Request(os.environ["KINOTEKA_URL"] + "/api/v1/scan", method="POST",
                                 headers={"Authorization": "Bearer " + os.environ["KINOTEKA_TOKEN"]})
urllib.request.urlopen(request, timeout=10)
```

### What a plugin may answer

Nothing at all is fine. If it prints a JSON object, two keys are understood:

```json
{"message": "Trailer saved", "rescan": true}
```

`message` is shown to the person who pressed an action button; `rescan` asks for the item's library to be scanned again (useful after writing files into a media folder). Anything written to standard error, and a non-zero exit status, show up as the plugin's last run in Settings.

Events for one plugin are delivered one at a time, in the order they happened.

### Events

| Event | When | `data` |
|---|---|---|
| `server.started` | The server is up | `version` |
| `library.scan.started` | A scan begins | `library` |
| `library.scan.finished` | A scan ends | `library`, `first_scan`, `added`, `removed`, `updated`, `missing_folders`, `empty_folders`, `unreadable_folders` (how many), `odd_names` (how many files and folders were left out because their names are not UTF-8) |
| `item.added`, `item.removed` | A movie, show, episode, photo or video appears or disappears (not sent during a library's very first scan) | `item`, `library` |
| `item.updated` | Details were edited or fetched (by hand, or by the fetch for every film and show), or an extra or theme was pulled or removed | `item`, `library` |
| `fetch.finished` | A run of the fetch for every film and show ended | `fetched`, `unsure` (titles left for a person to place), `failed` (how many), `downloaded` and `download_failed` (media files, when a fetch also gets media), `stopped` (someone stopped it), `error` (why it ended early, or null) |
| `playback.started`, `.paused`, `.resumed`, `.stopped` | A client plays something | `item`, `library`, `position`, `duration`; `television`, the television's name, when the server plays it on one (which says only `started` and `stopped`) |
| `item.played` | A title was watched to the end | `item`, `library` |
| `update.available` | The daily check found a newer version | `current`, `latest` |
| `server.updating` | An update was installed and the server restarts | `from`, `to` |
| `action` | Someone pressed this plugin's button | `item`, `library`, `action` |
| `auth.signed_in` | Somebody signed in | `user`, `role`, `address`, `zone` (`home` or `outside`), `device` |
| `auth.failed` | A sign-in was refused (wrong name or password) | `address`, `zone`, `device` |
| `access.changed` | The access switches were changed | `outside`, `home`, `address` |
| `live.source_added` | A television playlist was added | `name`, `channels` |
| `live.started`, `live.stopped` | Someone tunes in to a channel, or leaves it | `channel` (`id`, `name`); `address` of whoever tuned in, with `started` |
| `recording.scheduled` | A programme was asked to be recorded | `id`, `title`, `channel`, `start`, `stop` |
| `recording.started` | It began | `id`, `title`, `channel`, `start`, `stop` |
| `recording.finished` | It is in its file, which its library is about to scan | `id`, `title`, `channel`, `path`, `seconds` |
| `recording.failed` | Nothing of it could be kept | `id`, `title`, `channel`, `reason` |
| `recording.moved` | A finished recording was moved into a library of films or of shows; its scan follows | `id`, `title`, `library`, `path` |
| `portal.saved` | A film of the provider's library was saved into a library of films; its scan follows | `id`, `title`, `path` |
| `portal.started` | A film or an episode of the provider's library begins to play | `id`, `title`, `series` (its title, or `null`), `how` (`relay-hls`, `relay-file` or `convert`), `address` of whoever started it |

### Trust

Plugins run as the server's user and can do whatever that user can. They are only ever loaded from the plugins folder on the server's own disk — there is no way to install one through the web client or the API — so installing a plugin requires access to the machine, on purpose.

## Hooks

**Settings → Hooks for other apps** takes an address, an optional list of events and an optional secret. For each matching event Kinoteka sends

```http
POST <address>
Content-Type: application/json
X-Kinoteka-Event: playback.started
X-Kinoteka-Signature: sha256=<hex HMAC-SHA256 of the body, keyed with the secret>   (only when a secret is set)

{"event": "playback.started", "time": 1765300000, "data": {…}}
```

Requests time out after 8 seconds and are not retried. To verify a signature in Python:

```python
import hashlib, hmac
expected = "sha256=" + hmac.new(SECRET.encode(), body, hashlib.sha256).hexdigest()
ok = hmac.compare_digest(expected, request.headers["X-Kinoteka-Signature"])
```

### Home Assistant example

Add a hook with the address `http://homeassistant.local:8123/api/webhook/kinoteka` and the events `playback.started, playback.paused, playback.resumed, playback.stopped`, then:

```yaml
automation:
  - alias: Movie lights
    trigger:
      - platform: webhook
        webhook_id: kinoteka
        local_only: true
    action:
      - choose:
          - conditions: "{{ trigger.json.event in ['playback.started', 'playback.resumed'] }}"
            sequence:
              - service: light.turn_on
                target: { entity_id: light.living_room }
                data: { brightness_pct: 10 }
        default:
          - service: light.turn_on
            target: { entity_id: light.living_room }
            data: { brightness_pct: 70 }
```

## Calling Kinoteka from other apps

The other direction needs no plugin: the API is plain HTTP. For example, to rescan everything from a script or a Home Assistant `rest_command`:

```sh
curl -X POST http://192.168.1.10:8321/api/v1/scan
```

That works as it stands while the home network is **Open**. With **Watch freely** or **Sign in**, the caller needs an admin session first; ask for a token once and keep it (it stays valid while it is used at least every thirty days):

```sh
curl -s http://192.168.1.10:8321/api/v1/auth/login -H 'Content-Type: application/json' \
     -d '{"name": "automation", "password": "…", "token": true}'          # → {"token": "…"}
curl -X POST http://192.168.1.10:8321/api/v1/scan -H 'Authorization: Bearer <token>'
```

The `auth.signed_in` and `auth.failed` events make a good hook: a Home Assistant notification whenever somebody signs in from outside, for instance.
