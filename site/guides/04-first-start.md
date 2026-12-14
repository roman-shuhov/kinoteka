title: First start: the setup wizard
summary: Pick your folders, decide about details from the internet, and choose who may open the library.
---
Open `http://<server>:8321` on a phone or laptop at home. A new server opens its setup wizard instead of an empty library. It has three steps, every one of them can be left as it is, and the whole wizard can be skipped.

## 1. Folders

Media folders found in the usual places (`/media`, `/mnt`, `/srv`, home folders, NAS shares) are listed with a guess at what each holds: films, shows, photos or home videos. In a container, everything mounted under `/media` is listed. Tick them, correct the guesses, or pick other folders.

## 2. Details from the internet

Whether the *Fetch* button can look up posters and descriptions (it needs a free key from The Movie Database), which language titles and descriptions come in, and whether every film is fetched on its own. Nothing is fetched in the wizard itself. See [Posters and descriptions](/guides/details/) for all of it.

## 3. Who may open it

As installed, anyone on the home network can watch and change everything, and nothing from outside gets in. Give yourself an admin account here if you want to tighten that. [Watch away from home](/guides/away/) explains the switches.

## In a terminal

The same wizard runs in a terminal:

```sh
kinoteka setup                              # a system service
docker exec -it kinoteka kinoteka setup     # a container
```

It can be run again any time from **Settings → About**.
