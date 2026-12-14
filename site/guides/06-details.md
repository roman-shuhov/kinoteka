title: Posters and descriptions
summary: Fetch details from The Movie Database for one film, or for the whole library, in the language you choose.
---
A library that only has file names looks plain. Kinoteka can fill in the description, cast, posters and backgrounds of every film and show from [The Movie Database](https://www.themoviedb.org/) (TMDB). It does so only when you ask, and keeps everything on your server, so it all works offline afterwards.

## 1. Get a key

The key is free. Make an account on themoviedb.org, then open your account's **Settings → API** and request one. Either of the two it gives you works: the short *API Key* or the long *API Read Access Token*. Paste it into **Settings → Fetching details** (or into the setup wizard).

## 2. Fetch

- **One film:** the small button on its card, or **More → Fetch details** on its page. If it is not plain which film it is, a window lets you pick.
- **Everything:** **Fetch all** on the home page fetches every film and show that has no details yet.
- **From now on:** *Fetch every film and show on its own* (Settings) does it after every scan. It is off as installed.

A title is fetched on its own only when it is plain which one it is: the same name and year. Anything else is listed for you with the reason, and **Find it** opens the window to pick.

## Languages

With the language on *Automatic*, each title comes in the language its file is named in: `Головоломка 2_2024.mkv` gets its Russian title, description and poster, and `Inside.Out.2.2024.mkv` the English ones. Choose one language instead to have everything in it, whatever the files are called.

## Trailers, extras and theme music

Tick them under **Settings → Fetching details → A fetch also gets**, or pick them for one title with **More → Pull extras and music**. They come from YouTube through `yt-dlp`, which the container image already has.

## What is sent

Only each title's name and year, to `api.themoviedb.org`, when a fetch runs. Kinoteka contacts nothing on its own; start it with `--offline` and it never contacts anything at all.
