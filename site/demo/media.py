"""The films kinotk.com's media host keeps (https://media.kinotk.com, Cloudflare R2): what the demo plays for real.

Every one is free to show anywhere, and is fetched from Wikimedia Commons, which keeps only what is: in the public
domain in the United States and in the country the film comes from, or under a free licence, soundtrack included.
Beyond that rule, the films here are ones whose makers died more than seventy years ago, or open films under a
Creative Commons Attribution licence (Blender Foundation), so that they are free in every country that counts a
film's term from its makers' lives. Films of the demo that are public domain in the United States only (Chaplin's,
Keaton's, Lloyd's, Lang's, Dreyer's, Eisenstein's, Protazanov's) play their stand-in reel.

Each entry: `key`, the film's name on the host and in the catalog (catalog.py's `media`); `commons`, its file on
Commons, or else `search`, the words it is looked for by, and `title`, the film's name (or names), which a file found
must have in its name word for word, with every word of `also`; `minutes`, how long it is, which a file found must be
within a sixth of; `height`, the picture's height on the host at most; `crf` and `preset`, x264's quality and speed for it;
`audio`, False to leave the sound out; `credit`, the line its licence asks for, shown with the film.

Everything the host keeps must fit in BUDGET, so that it stays within R2's free 10 GB: every film gets a share of it by
its length and kind (`share`), and its picture's bitrate is held down so that the file cannot be larger (`ceilings`).
"""

import re
import unicodedata

BLENDER = "Blender Foundation | studio.blender.org"

# Bytes the host may keep: R2's free 10 GB, less a gigabyte for a film kept twice while it is being replaced.
BUDGET = 9_000_000_000


def rates(entry):
    """The most a film's picture and sound may take, in kbit/s: Blender's films in 1080p, the old ones in 720p."""
    video = 3200 if entry["height"] >= 1080 else 820
    sound = 0 if entry.get("audio", True) is False else (128 if entry["height"] >= 1080 else 96)
    return video, sound


def share(entry):
    """The bytes of BUDGET this film may take: shared out by length and bitrate, so that all of them fit together."""
    weight = lambda e: e["minutes"] * sum(rates(e))  # noqa: E731
    return BUDGET * weight(entry) / sum(weight(e) for e in MEDIA)


def ceilings(entry, seconds):
    """The picture's and the sound's bitrate for a film this many seconds long, in kbit/s, such that the file stays
    within its share: the picture is held under its ceiling with a buffer of two seconds of it, and 2% is left for
    the container."""
    video, sound = rates(entry)
    room = share(entry) / 1.02 - sound * 125 * seconds
    return max(0, min(video, int(room / (125 * (seconds + 2))))), sound


def plain(text):
    """Lower case, without accents and punctuation: for telling whether a file's name has a film's words."""
    text = unicodedata.normalize("NFKD", text)
    return re.sub(r"[^a-z0-9]+", " ", "".join(c for c in text if not unicodedata.combining(c)).lower()).strip()


def fits(entry, source):
    """Whether the file on Commons named `source` may be this film: the very file its entry names, or for a film found
    by search, one named as the film is: one of its titles, word for word and in order, and every other word it must
    have (the shorts' "blender", an episode's own title). The runners pick files by it, and the site's build and
    media.json leave out a film the host still keeps from a file that is not it."""
    if entry.get("commons"):
        return source == entry["commons"]
    name = f" {plain(source)} "
    titles = entry["title"] if isinstance(entry["title"], list) else [entry["title"]]
    return any(f" {plain(t)} " in name for t in titles) and all(f" {plain(w)} " in name for w in entry.get("also", []))

# Les Vampires' episodes that Commons' search does not find by their titles, named by their files.
VAMPIRES_FILES = {9: "File:Les Vampires - L'Homme des poisons (1916).webm"}

MEDIA = [
    # ── Blender's open films (CC BY), in the order they came out ──
    dict(key="films/elephants-dream.mp4", commons="File:Elephants Dream (2006).webm", minutes=11, height=1080, crf=21,
         credit="(c) copyright 2006, Blender Foundation / Netherlands Media Art Institute / www.elephantsdream.org", license="CC BY 2.5"),
    dict(key="films/big-buck-bunny.mp4", commons="File:Big Buck Bunny 4K.webm", minutes=10, height=1080, crf=20,
         credit="(c) copyright 2008, Blender Foundation | www.bigbuckbunny.org", license="CC BY 3.0"),
    dict(key="films/sintel.mp4", commons="File:Sintel movie 4K.webm", minutes=15, height=1080, crf=21,
         credit="(c) copyright Blender Foundation | durian.blender.org", license="CC BY 3.0"),
    dict(key="films/tears-of-steel.mp4", search="Tears of Steel Blender", title="Tears of Steel", minutes=12, height=1080, crf=22,
         credit="(CC) Blender Foundation | mango.blender.org", license="CC BY 3.0"),
    dict(key="shows/caminandes-1.mp4", search="Caminandes Llama Drama", title="Caminandes", also=["Llama Drama"], minutes=1.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="shows/caminandes-2.mp4", search="Caminandes Gran Dillama", title="Caminandes", also=["Gran Dillama"], minutes=2.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="shows/caminandes-3.mp4", search="Caminandes Llamigos", title="Caminandes", also=["Llamigos"], minutes=2.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="films/spring.mp4", search="Spring Blender open movie", title="Spring", also=["Blender"], minutes=7.7, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/sprite-fright.mp4", commons="File:Sprite Fright - Open Movie by Blender Studio.webm", minutes=10.5, height=1080, crf=21,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/charge.mp4", search="Charge Blender open movie", title="Charge", also=["Blender"], minutes=4, height=1080, crf=21,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/wing-it.mp4", search="Wing It Blender open movie", title="Wing It", also=["Blender"], minutes=4, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),

    # ── Films whose makers died more than seventy years ago ──
    dict(key="films/trip-to-the-moon.mp4", search="Le Voyage dans la Lune 1902 Méliès", title=["Voyage dans la Lune", "Trip to the Moon"], minutes=13, height=720, crf=23,
         credit="Georges Méliès, 1902. Public domain.", license="Public domain"),
    # From a recent restoration: its new score is left out, and the film plays silent, as it was made.
    dict(key="films/caligari.mp4", commons="File:Das Cabinet des Dr. Caligari.webm", minutes=75, height=720, crf=24,
         audio=False, credit="Robert Wiene, 1920. Public domain.", license="Public domain"),
    dict(key="films/nosferatu.mp4", search="Nosferatu 1922 Murnau", title="Nosferatu", minutes=90, height=720, crf=24,
         credit="F. W. Murnau, 1922. Public domain.", license="Public domain"),
    dict(key="films/sunrise.mp4", search="Sunrise A Song of Two Humans 1927", title="Sunrise", minutes=94, height=720, crf=24,
         credit="F. W. Murnau, 1927. Public domain.", license="Public domain"),
    dict(key="films/movie-camera.mp4", commons="File:Man with a Movie Camera (1929) by Dziga Vertov.webm", title=["Man with a Movie Camera", "Chelovek s kino-apparatom", "Chelovek s kinoapparatom"], minutes=68, height=720, crf=24,
         credit="Dziga Vertov, 1929. Public domain.", license="Public domain"),
    dict(key="films/fantomas-1.mp4", search="Fantômas 1913 Feuillade À l'ombre de la guillotine", title="Fantômas", also=["guillotine"], minutes=54, height=720, crf=24,
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
    dict(key="films/fantomas-2.mp4", search="Juve contre Fantômas 1913 Feuillade", title=["Juve contre Fantômas", "Juve Against Fantômas"], minutes=61, height=720, crf=24,
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
    dict(key="films/fantomas-3.mp4", search="Le Mort qui tue 1913 Feuillade Fantômas", title=["Le Mort qui tue", "The Murderous Corpse", "The Dead Man Who Killed"], minutes=90, height=720, crf=24,
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
] + [
    dict(key=f"shows/les-vampires-{n}.mp4", **({"commons": VAMPIRES_FILES[n]} if n in VAMPIRES_FILES else {"search": f"Les Vampires {title}"}),
         title="Les Vampires", also=[title], minutes=minutes, height=720, crf=24,
         credit="Louis Feuillade, 1915–1916. Public domain.", license="Public domain")
    for n, (title, minutes) in enumerate([
        ("La Tête coupée", 32), ("La Bague qui tue", 16), ("Le Cryptogramme rouge", 40), ("Le Spectre", 31),
        ("L'Évasion du mort", 37), ("Les Yeux qui fascinent", 54), ("Satanas", 45), ("Le Maître de la foudre", 52),
        ("L'Homme des poisons", 49), ("Les Noces sanglantes", 58),
    ], 1)
]
