#!/usr/bin/env python3
"""Adds three dozen short films under real titles to the test library, for a grid a television page can scroll.

    python3 scripts/more-test-films.py /tmp/kinoteka-media      # the folder scripts/make-test-library.sh filled

Each is a test pattern with a tone, a drawn poster and an NFO file (rating, genres, studio, director, cast, series).
Needs ffmpeg and Pillow. scripts/tv-walkthrough.py expects them."""
import os, subprocess, sys, colorsys
from PIL import Image, ImageDraw, ImageFont
DEST = sys.argv[1]
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
def font(size):
    """The poster's lettering: DejaVu where it is installed (it has Cyrillic), else whatever Pillow carries."""
    try:
        return ImageFont.truetype(FONT, size)
    except OSError:
        return ImageFont.load_default()
FILMS = [
 # title, year, rating, genres, studio, directors, actors, set, long
 ("The Godfather", 1972, 9.2, ["Crime","Drama"], "Paramount Pictures", ["Francis Ford Coppola"], ["Marlon Brando","Al Pacino","James Caan"], "The Godfather Collection", 0),
 ("The Godfather Part II", 1974, 9.0, ["Crime","Drama"], "Paramount Pictures", ["Francis Ford Coppola"], ["Al Pacino","Robert De Niro","Robert Duvall"], "The Godfather Collection", 0),
 ("Alien", 1979, 8.5, ["Horror","Science Fiction"], "20th Century Fox", ["Ridley Scott"], ["Sigourney Weaver","Tom Skerritt","John Hurt"], "Alien Collection", 0),
 ("Aliens", 1986, 8.4, ["Action","Science Fiction"], "20th Century Fox", ["James Cameron"], ["Sigourney Weaver","Michael Biehn","Bill Paxton"], "Alien Collection", 0),
 ("Back to the Future", 1985, 8.5, ["Adventure","Comedy"], "Universal Pictures", ["Robert Zemeckis"], ["Michael J. Fox","Christopher Lloyd","Lea Thompson"], "Back to the Future Collection", 0),
 ("Back to the Future Part II", 1989, 7.8, ["Adventure","Comedy"], "Universal Pictures", ["Robert Zemeckis"], ["Michael J. Fox","Christopher Lloyd","Lea Thompson"], "Back to the Future Collection", 0),
 ("Back to the Future Part III", 1990, 7.4, ["Adventure","Comedy"], "Universal Pictures", ["Robert Zemeckis"], ["Michael J. Fox","Christopher Lloyd","Mary Steenburgen"], "Back to the Future Collection", 0),
 ("Spirited Away", 2001, 8.6, ["Animation","Fantasy"], "Studio Ghibli", ["Hayao Miyazaki"], ["Rumi Hiiragi","Miyu Irino"], None, 0),
 ("My Neighbor Totoro", 1988, 8.1, ["Animation","Family"], "Studio Ghibli", ["Hayao Miyazaki"], ["Noriko Hidaka","Chika Sakamoto"], None, 0),
 ("Princess Mononoke", 1997, 8.3, ["Animation","Adventure"], "Studio Ghibli", ["Hayao Miyazaki"], ["Yoji Matsuda","Yuriko Ishida"], None, 0),
 ("Брат", 1997, 7.9, ["Криминал","Драма"], "СТВ", ["Алексей Балабанов"], ["Сергей Бодров мл.","Виктор Сухоруков"], "Брат", 0),
 ("Брат 2", 2000, 7.7, ["Криминал","Боевик"], "СТВ", ["Алексей Балабанов"], ["Сергей Бодров мл.","Виктор Сухоруков"], "Брат", 1),
 ("Иван Васильевич меняет профессию", 1973, 8.8, ["Комедия","Фантастика"], "Мосфильм", ["Леонид Гайдай"], ["Юрий Яковлев","Леонид Куравлёв","Александр Демьяненко"], None, 0),
 ("Бриллиантовая рука", 1969, 8.5, ["Комедия","Криминал"], "Мосфильм", ["Леонид Гайдай"], ["Юрий Никулин","Андрей Миронов","Анатолий Папанов"], None, 0),
 ("Операция «Ы» и другие приключения Шурика", 1965, 8.7, ["Комедия"], "Мосфильм", ["Леонид Гайдай"], ["Александр Демьяненко","Юрий Никулин"], None, 0),
 ("Сталкер", 1979, 8.1, ["Фантастика","Драма"], "Мосфильм", ["Андрей Тарковский"], ["Александр Кайдановский","Анатолий Солоницын"], None, 0),
 ("Inception", 2010, 8.8, ["Action","Science Fiction"], "Warner Bros. Pictures", ["Christopher Nolan"], ["Leonardo DiCaprio","Joseph Gordon-Levitt","Elliot Page"], None, 0),
 ("Interstellar", 2014, 8.7, ["Adventure","Science Fiction"], "Paramount Pictures", ["Christopher Nolan"], ["Matthew McConaughey","Anne Hathaway","Jessica Chastain"], None, 1),
 ("The Dark Knight", 2008, 9.0, ["Action","Crime"], "Warner Bros. Pictures", ["Christopher Nolan"], ["Christian Bale","Heath Ledger","Aaron Eckhart"], None, 0),
 ("The Prestige", 2006, 8.5, ["Drama","Mystery"], "Warner Bros. Pictures", ["Christopher Nolan"], ["Christian Bale","Hugh Jackman","Scarlett Johansson"], None, 0),
 ("Pulp Fiction", 1994, 8.9, ["Crime","Thriller"], "Miramax", ["Quentin Tarantino"], ["John Travolta","Uma Thurman","Samuel L. Jackson"], None, 0),
 ("Kill Bill: Vol. 1", 2003, 8.2, ["Action","Crime"], "Miramax", ["Quentin Tarantino"], ["Uma Thurman","Lucy Liu","David Carradine"], "Kill Bill Collection", 0),
 ("Kill Bill: Vol. 2", 2004, 8.0, ["Action","Crime"], "Miramax", ["Quentin Tarantino"], ["Uma Thurman","David Carradine","Michael Madsen"], "Kill Bill Collection", 0),
 ("Toy Story", 1995, 8.3, ["Animation","Family"], "Pixar", ["John Lasseter"], ["Tom Hanks","Tim Allen"], "Toy Story Collection", 0),
 ("Toy Story 2", 1999, 7.9, ["Animation","Family"], "Pixar", ["John Lasseter"], ["Tom Hanks","Tim Allen"], "Toy Story Collection", 0),
 ("WALL·E", 2008, 8.4, ["Animation","Science Fiction"], "Pixar", ["Andrew Stanton"], ["Ben Burtt","Elissa Knight"], None, 0),
 ("Up", 2009, 8.3, ["Animation","Adventure"], "Pixar", ["Pete Docter"], ["Ed Asner","Jordan Nagai"], None, 0),
 ("Blade Runner", 1982, 8.1, ["Science Fiction","Thriller"], "Warner Bros. Pictures", ["Ridley Scott"], ["Harrison Ford","Rutger Hauer","Sean Young"], "Blade Runner Collection", 0),
 ("Blade Runner 2049", 2017, 8.0, ["Science Fiction","Drama"], "Warner Bros. Pictures", ["Denis Villeneuve"], ["Ryan Gosling","Harrison Ford","Ana de Armas"], "Blade Runner Collection", 0),
 ("Amélie", 2001, 8.3, ["Comedy","Romance"], "UGC", ["Jean-Pierre Jeunet"], ["Audrey Tautou","Mathieu Kassovitz"], None, 0),
 ("Parasite", 2019, 8.5, ["Thriller","Drama"], "Barunson E&A", ["Bong Joon-ho"], ["Song Kang-ho","Lee Sun-kyun"], None, 0),
 ("The Grand Budapest Hotel", 2014, 8.1, ["Comedy","Drama"], "Fox Searchlight Pictures", ["Wes Anderson"], ["Ralph Fiennes","Tony Revolori"], None, 0),
 ("Mad Max: Fury Road", 2015, 8.1, ["Action","Adventure"], "Warner Bros. Pictures", ["George Miller"], ["Tom Hardy","Charlize Theron"], None, 0),
 ("Dune", 2021, 8.0, ["Science Fiction","Adventure"], "Legendary Pictures", ["Denis Villeneuve"], ["Timothée Chalamet","Rebecca Ferguson","Oscar Isaac"], "Dune Collection", 0),
 ("Dune: Part Two", 2024, 8.5, ["Science Fiction","Adventure"], "Legendary Pictures", ["Denis Villeneuve"], ["Timothée Chalamet","Zendaya","Rebecca Ferguson"], "Dune Collection", 0),
]
PLOT = "A stand-in description for testing the screens: long enough to wrap over a few lines on a television and to show how the page copes with a real paragraph of text about the film."
PLOT_RU = "Описание для проверки экранов: достаточно длинное, чтобы занять несколько строк на телевизоре и показать, как страница справляется с настоящим абзацем текста о фильме."
def esc(s): return s.replace("&","&amp;").replace("<","&lt;")
def wrap(draw, text, font, width):
    words, lines, cur = text.split(), [], ""
    for w in words:
        t = (cur + " " + w).strip()
        if draw.textlength(t, font=font) <= width: cur = t
        else:
            if cur: lines.append(cur)
            cur = w
    if cur: lines.append(cur)
    return lines
def poster(path, title, year, i, n):
    h = i / n
    top = tuple(int(c*255) for c in colorsys.hsv_to_rgb(h, 0.55, 0.42))
    bot = tuple(int(c*255) for c in colorsys.hsv_to_rgb((h+0.08)%1, 0.75, 0.14))
    im = Image.new("RGB", (600, 900)); px = im.load()
    for y in range(900):
        t = y/899
        row = tuple(int(top[k]*(1-t)+bot[k]*t) for k in range(3))
        for x in range(600): px[x,y] = row
    d = ImageDraw.Draw(im)
    d.ellipse((180,150,420,390), outline=(235,225,200), width=10)
    f = font(58); y = 520
    for line in wrap(d, title, f, 520)[:4]:
        d.text((40,y), line, font=f, fill=(245,238,220)); y += 70
    d.text((40,820), str(year), font=font(40), fill=(215,180,105))
    im.save(path, quality=85)
    im.resize((1920,1080)).filter(__import__("PIL.ImageFilter", fromlist=["x"]).GaussianBlur(30)).save(os.path.join(os.path.dirname(path), "fanart.jpg"), quality=80)
FF = ["ffmpeg","-nostdin","-hide_banner","-loglevel","error","-y"]
n = len(FILMS)
for i,(title,year,rating,genres,studio,directors,actors,aset,long) in enumerate(FILMS):
    safe = title.replace(":", " -").replace("/", "-")
    d = os.path.join(DEST, "movies", f"{safe} ({year})"); os.makedirs(d, exist_ok=True)
    video = os.path.join(d, f"{safe} ({year}).mp4")
    if not os.path.exists(video):
        hue = int(360*i/n)
        if long:
            src = ["-f","lavfi","-t","1500","-i",f"testsrc2=size=320x180:rate=5,hue=h={hue}","-f","lavfi","-t","1500","-i","sine=frequency=330:sample_rate=44100"]
            enc = ["-c:v","libx264","-preset","ultrafast","-pix_fmt","yuv420p","-g","25","-c:a","aac","-b:a","32k","-movflags","+faststart"]
        else:
            src = ["-f","lavfi","-t","20","-i",f"testsrc2=size=640x360:rate=24,hue=h={hue}","-f","lavfi","-t","20","-i","sine=frequency=440:sample_rate=44100"]
            enc = ["-c:v","libx264","-preset","ultrafast","-pix_fmt","yuv420p","-c:a","aac","-b:a","64k","-movflags","+faststart"]
        subprocess.run(FF+src+enc+[video], check=True)
    ru = any("а" <= ch.lower() <= "я" for ch in title)
    nfo = ["<movie>", f"<title>{esc(title)}</title>", f"<year>{year}</year>", f"<plot>{PLOT_RU if ru else PLOT}</plot>", f"<rating>{rating}</rating>"]
    nfo += [f"<genre>{esc(g)}</genre>" for g in genres] + [f"<studio>{esc(studio)}</studio>"] + [f"<director>{esc(x)}</director>" for x in directors]
    nfo += [f"<actor><name>{esc(a)}</name><role>Role {k+1}</role></actor>" for k,a in enumerate(actors)]
    if aset: nfo.append(f"<set><name>{esc(aset)}</name></set>")
    nfo.append("</movie>")
    open(os.path.join(d,"movie.nfo"),"w").write("\n".join(nfo)+"\n")
    poster(os.path.join(d,"poster.jpg"), title, year, i, n)
print(n, "films")
