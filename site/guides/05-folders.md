title: Name your folders
summary: Kinoteka follows the conventions of Kodi, Jellyfin and Plex, so an existing library usually just works.
---
Kinoteka builds the library from what is in your folders. Names, posters, NFO files and subtitles next to a film are read as they are, and nothing in the folders is ever changed.

## Films and shows

```
Movies/
  The Matrix (1999)/
    The Matrix (1999).mkv
    The Matrix (1999).ru.srt      subtitles: the language and "forced" are read from the name
    movie.nfo                     title, plot, cast, genres, the series it belongs to
    poster.jpg  fanart.jpg  logo.png
    Trailers/  Extras/  Behind The Scenes/
    theme.mp3                     theme music
  Alien (1979)/
    Alien (1979) - 1080p.mkv      several files of one film are offered as versions
    Alien (1979) - 4K.mkv
  Heat.1995.1080p.BluRay.x264.mkv loose files work too

Shows/
  Breaking Bad (2008)/
    tvshow.nfo  poster.jpg  season01-poster.jpg
    Season 01/
      Breaking Bad - S01E01 - Pilot.mkv
```

You do not have to tell Kinoteka about your shows. A folder of shows that turns up next to a library's folder joins your TV shows library at the next scan, or becomes one, and so do shows kept in your films folder: the films stay films. A folder you take out of the TV shows library is not added again, and Settings → Libraries has a switch for it.

Names like `Blade.Runner.2049.2017.2160p.UHD.BluRay.x265-GRP` and `1x07` are understood. A film with no artwork is shown by its title on an empty card, until its details are fetched or you put a picture next to it; an episode without a thumbnail of its own is shown by a frame of it.

## Film series

Films kept together in a folder are one series when they are numbered or named alike. The library shows the series as one card that opens to its films in order.

```
Movies/
  The Hunger Games/
    01. The Hunger Games (2012).mkv
    02. The Hunger Games - Catching Fire (2013).mkv
  Back to the Future/
    Back to the Future (1985).mkv
    Back to the Future 2 (1989).mkv
```

Films that merely sit in one folder ("Cartoons") are no series. An NFO file's `<set>` makes a series too, and so do the sets The Movie Database knows once films are fetched.

## Names in any alphabet

```
Головоломка 2_2024_BDRip-AVC.mkv                          Головоломка 2, 2024
Иван Васильевич меняет профессию 1973г HDRip.avi          the year as "1973г" or "(1973 год)"
Побег из Шоушенка (The Shawshank Redemption) 1994.mkv     both titles are found by the search
Кухня/Сезон 2/Кухня. Сезон 2. Серия 5.mkv                 seasons and episodes in Russian
```

Search does not care about case, about "ё" and "е", or about accents. A Russian name written in Latin letters, such as *Tainaya zhizn domashnih zhyvotnyh*, is looked up under its real name, «Тайная жизнь домашних животных», when details are fetched. Subtitles in any common encoding, Windows-1251 included, are converted for the player.
