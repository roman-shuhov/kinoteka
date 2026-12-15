"""The films kinotk.com's media host keeps (https://media.kinotk.com, Cloudflare R2): what the demo plays for real.

Every one is free to show anywhere, and is fetched from Wikimedia Commons, which keeps only what is: in the public
domain in the United States and in the country the film comes from, or under a free licence, soundtrack included.
Beyond that rule, the films here are ones whose makers died more than seventy years ago, or open films under a
Creative Commons Attribution licence (Blender Foundation), so that they are free in every country that counts a
film's term from its makers' lives. Films of the demo that are public domain in the United States only (Chaplin's,
Keaton's, Lloyd's, Lang's, Dreyer's, Eisenstein's, Protazanov's) play their stand-in reel.

Each entry: `key`, the film's name on the host and in the catalog (catalog.py's `media`); `search`, words its file on
Commons is found by, unless `commons` names the file; `minutes`, how long it is, which a file found by search must be
within a sixth of; `height`, the picture's height on the host at most; `crf` and `preset`, x264's quality and speed for it;
`credit`, the line its licence asks for, shown with the film.
"""

BLENDER = "Blender Foundation | studio.blender.org"

MEDIA = [
    # ── Blender's open films (CC BY), in the order they came out ──
    dict(key="films/elephants-dream.mp4", commons="File:Elephants Dream (2006).webm", minutes=11, height=1080, crf=21,
         credit="(c) copyright 2006, Blender Foundation / Netherlands Media Art Institute / www.elephantsdream.org", license="CC BY 2.5"),
    dict(key="films/big-buck-bunny.mp4", commons="File:Big Buck Bunny 4K.webm", minutes=10, height=1080, crf=20,
         credit="(c) copyright 2008, Blender Foundation | www.bigbuckbunny.org", license="CC BY 3.0"),
    dict(key="films/sintel.mp4", commons="File:Sintel movie 4K.webm", minutes=15, height=1080, crf=21,
         credit="(c) copyright Blender Foundation | durian.blender.org", license="CC BY 3.0"),
    dict(key="films/tears-of-steel.mp4", search="Tears of Steel Blender", minutes=12, height=1080, crf=22,
         credit="(CC) Blender Foundation | mango.blender.org", license="CC BY 3.0"),
    dict(key="shows/caminandes-1.mp4", search="Caminandes Llama Drama", minutes=1.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="shows/caminandes-2.mp4", search="Caminandes Gran Dillama", minutes=2.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="shows/caminandes-3.mp4", search="Caminandes Llamigos", minutes=2.5, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 3.0"),
    dict(key="films/cosmos-laundromat.mp4", search="Cosmos Laundromat First Cycle", minutes=12, height=1080, crf=21,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/spring.mp4", search="Spring Blender open movie", minutes=7.7, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/sprite-fright.mp4", commons="File:Sprite Fright - Open Movie by Blender Studio.webm", minutes=10.5, height=1080, crf=21,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/charge.mp4", search="Charge Blender open movie", minutes=4, height=1080, crf=21,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),
    dict(key="films/wing-it.mp4", search="Wing It Blender open movie", minutes=4, height=1080, crf=20,
         credit=f"(CC) {BLENDER}", license="CC BY 4.0"),

    # ── Films whose makers died more than seventy years ago ──
    dict(key="films/trip-to-the-moon.mp4", search="Le Voyage dans la Lune 1902 Méliès", minutes=13, height=720, crf=23, preset="faster",
         credit="Georges Méliès, 1902. Public domain.", license="Public domain"),
    dict(key="films/caligari.mp4", search="Das Cabinet des Dr. Caligari 1920", minutes=72, height=720, crf=24, preset="faster",
         credit="Robert Wiene, 1920. Public domain.", license="Public domain"),
    dict(key="films/nosferatu.mp4", search="Nosferatu 1922 Murnau", minutes=90, height=720, crf=24, preset="faster",
         credit="F. W. Murnau, 1922. Public domain.", license="Public domain"),
    dict(key="films/sunrise.mp4", search="Sunrise A Song of Two Humans 1927", minutes=94, height=720, crf=24, preset="faster",
         credit="F. W. Murnau, 1927. Public domain.", license="Public domain"),
    dict(key="films/movie-camera.mp4", search="Man with a Movie Camera 1929 Vertov", minutes=68, height=720, crf=24, preset="faster",
         credit="Dziga Vertov, 1929. Public domain.", license="Public domain"),
    dict(key="films/fantomas-1.mp4", search="Fantômas 1913 Feuillade À l'ombre de la guillotine", minutes=54, height=720, crf=24, preset="faster",
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
    dict(key="films/fantomas-2.mp4", search="Juve contre Fantômas 1913 Feuillade", minutes=61, height=720, crf=24, preset="faster",
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
    dict(key="films/fantomas-3.mp4", search="Le Mort qui tue 1913 Feuillade Fantômas", minutes=90, height=720, crf=24, preset="faster",
         credit="Louis Feuillade, 1913. Public domain.", license="Public domain"),
] + [
    dict(key=f"shows/les-vampires-{n}.mp4", search=f"Les Vampires Feuillade {title}", minutes=minutes, height=720, crf=24, preset="faster",
         credit="Louis Feuillade, 1915–1916. Public domain.", license="Public domain")
    for n, (title, minutes) in enumerate([
        ("La Tête coupée", 32), ("La Bague qui tue", 16), ("Le Cryptogramme rouge", 40), ("Le Spectre", 31),
        ("L'Évasion du mort", 37), ("Les Yeux qui fascinent", 54), ("Satanas", 45), ("Le Maître de la foudre", 52),
        ("L'Homme des poisons", 49), ("Les Noces sanglantes", 58),
    ], 1)
]
