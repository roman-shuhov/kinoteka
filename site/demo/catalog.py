"""The demo's library: films in the public domain in the United States (published before 1931), and the Blender
Foundation's open films (CC BY). The descriptions are written for the demo; the facts are the films' own.

A film with `media` is played for real from kinotk.com's media host (media.py says where it comes from); the others
play a stand-in reel.

Each entry becomes a folder of the demo library, laid out as a real one is: the film, a `movie.nfo`, `poster.jpg`,
`fanart.jpg`, subtitles and extras. `make-library.py` builds it; the server reads it like any other library.
"""

FILMS = [
    dict(
        slug="trip-to-the-moon", media="films/trip-to-the-moon.mp4", title="A Trip to the Moon", original="Le Voyage dans la Lune", year=1902,
        premiered="1902-09-01", minutes=13, rating=8.1, studio="Star Film",
        genres=["Science Fiction", "Adventure", "Fantasy"],
        directors=["Georges Méliès"], writers=["Georges Méliès"],
        actors=[("Georges Méliès", "Professor Barbenfouillis"), ("Bleuette Bernon", "Phoebe")],
        tagline="Six astronomers, one cannon, and the Moon in the eye.",
        plot="A congress of astronomers fires itself at the Moon in a shell from a giant cannon, lands in its eye, "
             "sleeps under the stars, and meets the Moon's people before tumbling back to Earth. Fourteen minutes of "
             "painted sets and stage magic that started science fiction on film.",
    ),
    dict(
        slug="caligari", media="films/caligari.mp4", title="The Cabinet of Dr. Caligari", original="Das Cabinet des Dr. Caligari", year=1920,
        premiered="1920-02-26", minutes=76, rating=8.0, studio="Decla-Bioscop",
        genres=["Horror", "Mystery"],
        directors=["Robert Wiene"], writers=["Carl Mayer", "Hans Janowitz"],
        actors=[("Werner Krauss", "Dr. Caligari"), ("Conrad Veidt", "Cesare"), ("Friedrich Fehér", "Francis"),
                ("Lil Dagover", "Jane")],
        tagline="A sleepwalker, a showman, and a town drawn at an angle.",
        plot="At a fair in a crooked little town, Dr. Caligari shows off Cesare, a sleepwalker who can tell the "
             "future. Then the murders begin. The painted streets lean, the shadows are drawn on the walls, and the "
             "story turns on itself at the end.",
    ),
    dict(
        slug="the-kid", title="The Kid", year=1921, premiered="1921-01-21", minutes=68, rating=8.2,
        studio="Charles Chaplin Productions", genres=["Comedy", "Drama", "Family"],
        directors=["Charlie Chaplin"], writers=["Charlie Chaplin"],
        actors=[("Charlie Chaplin", "The Tramp"), ("Jackie Coogan", "The Kid"), ("Edna Purviance", "The Woman")],
        tagline="A picture with a smile, and perhaps a tear.",
        plot="The Tramp finds an abandoned baby in an alley and, after trying everything else, raises him. Five years "
             "on the two run a small trade in broken windows, until the authorities come for the boy.",
    ),
    dict(
        slug="nosferatu", media="films/nosferatu.mp4", title="Nosferatu", original="Nosferatu, eine Symphonie des Grauens", year=1922,
        premiered="1922-03-04", minutes=94, rating=7.9, studio="Prana Film", genres=["Horror", "Fantasy"],
        directors=["F. W. Murnau"], writers=["Henrik Galeen"],
        actors=[("Max Schreck", "Count Orlok"), ("Gustav von Wangenheim", "Thomas Hutter"),
                ("Greta Schröder", "Ellen Hutter"), ("Alexander Granach", "Knock")],
        tagline="A symphony of horror.",
        plot="An estate agent travels to the Carpathians to sell a house to Count Orlok, who has seen a portrait of "
             "the agent's wife. The count follows him home by ship, and the plague comes with him.",
        watched=True,
    ),
    dict(
        slug="mabuse-1", title="Dr. Mabuse the Gambler, Part I: The Great Gambler",
        original="Dr. Mabuse, der Spieler – Der große Spieler", year=1922, premiered="1922-04-27", minutes=155,
        rating=7.8, studio="Uco-Film", genres=["Crime", "Thriller"], set="Dr. Mabuse",
        directors=["Fritz Lang"], writers=["Thea von Harbou", "Fritz Lang"],
        actors=[("Rudolf Klein-Rogge", "Dr. Mabuse"), ("Aud Egede-Nissen", "Cara Carozza"),
                ("Bernhard Goetzke", "Prosecutor von Wenk"), ("Alfred Abel", "Count Told"),
                ("Gertrude Welcker", "Countess Told")],
        tagline="A picture of the times.",
        plot="Berlin after the war: a man of a hundred faces rigs the stock market, hypnotises card players into "
             "losing, and runs a gang of counterfeiters. A prosecutor sets out to find who he is.",
    ),
    dict(
        slug="mabuse-2", title="Dr. Mabuse the Gambler, Part II: Inferno",
        original="Dr. Mabuse, der Spieler – Inferno", year=1922, premiered="1922-05-26", minutes=116, rating=7.7,
        studio="Uco-Film", genres=["Crime", "Thriller"], set="Dr. Mabuse",
        directors=["Fritz Lang"], writers=["Thea von Harbou", "Fritz Lang"],
        actors=[("Rudolf Klein-Rogge", "Dr. Mabuse"), ("Bernhard Goetzke", "Prosecutor von Wenk"),
                ("Gertrude Welcker", "Countess Told"), ("Aud Egede-Nissen", "Cara Carozza")],
        tagline="A play of people of our time.",
        plot="The hunt closes in. Mabuse holds the countess captive, turns his gaze on the prosecutor himself, and "
             "makes his last stand in a cellar full of forged money.",
    ),
    dict(
        slug="safety-last", title="Safety Last!", year=1923, premiered="1923-04-01", minutes=70, rating=8.1,
        studio="Hal Roach Studios", genres=["Comedy", "Romance"],
        directors=["Fred C. Newmeyer", "Sam Taylor"], writers=["Hal Roach", "Sam Taylor", "Tim Whelan"],
        actors=[("Harold Lloyd", "The Boy"), ("Mildred Davis", "The Girl"), ("Bill Strother", "The Pal"),
                ("Noah Young", "The Law")],
        tagline="Twelve storeys and one clock.",
        plot="A shop clerk who has told his sweetheart he runs the store promises a stunt to bring in customers: a "
             "climb up the outside of a twelve-storey building. When his friend cannot do it, he has to climb it "
             "himself.",
    ),
    dict(
        slug="sherlock-jr", title="Sherlock Jr.", year=1924, premiered="1924-04-21", minutes=45, rating=8.2,
        studio="Buster Keaton Productions", genres=["Comedy", "Mystery", "Romance"],
        directors=["Buster Keaton"], writers=["Clyde Bruckman", "Jean Havez", "Joseph A. Mitchell"],
        actors=[("Buster Keaton", "Projectionist"), ("Kathryn McGuire", "The Girl"),
                ("Joe Keaton", "The Girl's Father"), ("Ward Crane", "The Local Sheik")],
        tagline="He studied to be a detective. He works the projector.",
        plot="A cinema projectionist who would rather be a detective is framed for a theft he did not commit. He "
             "falls asleep at work, walks into the film on the screen, and solves the case there.",
    ),
    dict(
        slug="aelita", title="Aelita: Queen of Mars", original="Аэлита", year=1924, premiered="1924-09-25",
        minutes=113, rating=6.5, studio="Mezhrabpom-Rus", genres=["Science Fiction", "Drama"],
        directors=["Yakov Protazanov"], writers=["Fyodor Otsep", "Aleksei Fajko"],
        actors=[("Yuliya Solntseva", "Aelita"), ("Igor Ilyinsky", "Kravtsov"), ("Nikolai Tsereteli", "Los"),
                ("Nikolai Batalov", "Gusev")],
        tagline="Moscow calling Mars.",
        plot="In Moscow after the revolution an engineer picks up a strange radio message and builds a rocket to "
             "Mars, where Queen Aelita watches Earth through a telescope. The costumes were made by the "
             "constructivists, and nothing on Mars is quite what it seems.",
    ),
    dict(
        slug="gold-rush", title="The Gold Rush", year=1925, premiered="1925-06-26", minutes=95, rating=8.1,
        studio="Charles Chaplin Productions", genres=["Comedy", "Adventure", "Drama"],
        directors=["Charlie Chaplin"], writers=["Charlie Chaplin"],
        actors=[("Charlie Chaplin", "The Lone Prospector"), ("Georgia Hale", "Georgia"),
                ("Mack Swain", "Big Jim McKay"), ("Tom Murray", "Black Larsen")],
        tagline="Snow, gold, and a boot for dinner.",
        plot="A lone prospector heads for the Klondike, sits out a blizzard in a cabin with a hungry giant, cooks his "
             "boot for Thanksgiving, and falls for a dance-hall girl in the gold town.",
    ),
    dict(
        slug="seven-chances", title="Seven Chances", year=1925, premiered="1925-03-15", minutes=56, rating=7.8,
        studio="Buster Keaton Productions", genres=["Comedy", "Romance"],
        directors=["Buster Keaton"], writers=["Jean Havez", "Clyde Bruckman", "Joseph A. Mitchell"],
        actors=[("Buster Keaton", "Jimmie Shannon"), ("T. Roy Barnes", "His Partner"),
                ("Snitz Edwards", "The Lawyer"), ("Ruth Dwyer", "The Girl")],
        tagline="Seven million dollars, if he is married by seven.",
        plot="A broker learns he will inherit seven million dollars if he is married by seven o'clock tonight. A "
             "newspaper prints the story, and every hopeful bride in town comes running after him.",
    ),
    dict(
        slug="potemkin", title="Battleship Potemkin", original="Броненосец «Потёмкин»", year=1925,
        premiered="1925-12-21", minutes=75, rating=7.9, studio="Goskino", genres=["Drama", "History"],
        directors=["Sergei Eisenstein"], writers=["Nina Agadzhanova", "Sergei Eisenstein"],
        actors=[("Aleksandr Antonov", "Vakulinchuk"), ("Vladimir Barsky", "Commander Golikov"),
                ("Grigori Aleksandrov", "Chief Officer Giliarovsky")],
        tagline="Five acts of 1905.",
        plot="Sailors on the battleship Potemkin refuse the maggoty meat they are given, and the mutiny that follows "
             "reaches the city of Odessa and its harbour steps. Told in five acts, and cut like nothing before it.",
    ),
    dict(
        slug="the-general", title="The General", year=1926, premiered="1926-12-31", minutes=78, rating=8.1,
        studio="Buster Keaton Productions", genres=["Comedy", "Adventure", "War"],
        directors=["Buster Keaton", "Clyde Bruckman"], writers=["Al Boasberg", "Charles Henry Smith"],
        actors=[("Buster Keaton", "Johnnie Gray"), ("Marion Mack", "Annabelle Lee"),
                ("Glen Cavender", "Captain Anderson")],
        tagline="He loved two things: his engine and his girl.",
        plot="A railway engineer who was turned down by the army goes after the spies who stole his locomotive, the "
             "General, with his sweetheart on board. A whole war is crossed twice, by train, at full speed.",
        watched=True,
    ),
    dict(
        slug="faust", title="Faust", original="Faust – Eine deutsche Volkssage", year=1926, premiered="1926-10-14",
        minutes=106, rating=8.1, studio="UFA", genres=["Fantasy", "Horror", "Drama"],
        directors=["F. W. Murnau"], writers=["Hans Kyser"],
        actors=[("Gösta Ekman", "Faust"), ("Emil Jannings", "Mephisto"), ("Camilla Horn", "Gretchen")],
        tagline="A wager for a soul.",
        plot="The devil bets an archangel that he can corrupt a good man's soul. He picks the old scholar Faust, "
             "brings plague to his town, and offers him his youth back for a day.",
    ),
    dict(
        slug="metropolis", title="Metropolis", year=1927, premiered="1927-01-10", minutes=153, rating=8.3,
        studio="UFA", genres=["Science Fiction", "Drama"],
        directors=["Fritz Lang"], writers=["Thea von Harbou"],
        actors=[("Brigitte Helm", "Maria"), ("Gustav Fröhlich", "Freder"), ("Alfred Abel", "Joh Fredersen"),
                ("Rudolf Klein-Rogge", "Rotwang")],
        tagline="The mediator between head and hands must be the heart.",
        plot="In a city of towers the planners live above and the workers tend the machines below. The master's son "
             "goes down and falls for Maria, who preaches patience to the workers, until an inventor gives her face "
             "to a machine.",
        versions=["Restored", "1927 release"], trailer=True, subtitles=["en", "ru"],
        progress=0.31,
    ),
    dict(
        slug="sunrise", media="films/sunrise.mp4", title="Sunrise: A Song of Two Humans", year=1927, premiered="1927-09-23", minutes=94,
        rating=8.1, studio="Fox Film Corporation", genres=["Drama", "Romance"],
        directors=["F. W. Murnau"], writers=["Carl Mayer"],
        actors=[("George O'Brien", "The Man"), ("Janet Gaynor", "The Wife"),
                ("Margaret Livingston", "The Woman from the City")],
        tagline="This song of the Man and his Wife is of no place and every place.",
        plot="A farmer, led on by a woman from the city, plans to drown his wife on a trip across the lake. He cannot "
             "do it, and the two spend a day in the city finding each other again.",
    ),
    dict(
        slug="the-circus", title="The Circus", year=1928, premiered="1928-01-06", minutes=72, rating=8.1,
        studio="Charles Chaplin Productions", genres=["Comedy", "Romance"],
        directors=["Charlie Chaplin"], writers=["Charlie Chaplin"],
        actors=[("Charlie Chaplin", "The Tramp"), ("Merna Kennedy", "The Equestrienne"),
                ("Al Ernest Garcia", "The Ringmaster"), ("Harry Crocker", "Rex")],
        tagline="He did not mean to be funny.",
        plot="Running from the police, the Tramp bolts into the ring of a failing circus and brings the house down. "
             "The ringmaster hires him, as long as he does not find out he is the star.",
    ),
    dict(
        slug="joan-of-arc", title="The Passion of Joan of Arc", original="La Passion de Jeanne d'Arc", year=1928,
        premiered="1928-04-21", minutes=82, rating=8.1, studio="Société générale des films",
        genres=["Drama", "History"], directors=["Carl Theodor Dreyer"],
        writers=["Joseph Delteil", "Carl Theodor Dreyer"],
        actors=[("Renée Jeanne Falconetti", "Jeanne d'Arc"), ("Eugène Silvain", "Bishop Cauchon"),
                ("Antonin Artaud", "Jean Massieu")],
        tagline="Faces, and a trial.",
        plot="The trial of Joan of Arc, taken from its records and told almost entirely in close-ups: her judges "
             "question her, trick her and threaten her, and she holds to what she has seen.",
    ),
    dict(
        slug="movie-camera", media="films/movie-camera.mp4", title="Man with a Movie Camera", original="Человек с киноаппаратом", year=1929,
        premiered="1929-01-08", minutes=68, rating=8.3, studio="VUFKU", genres=["Documentary"],
        directors=["Dziga Vertov"], writers=["Dziga Vertov"],
        actors=[("Mikhail Kaufman", "The Cameraman")],
        tagline="A film without intertitles, without a script, without actors.",
        plot="One day in Soviet cities from dawn to night, and the cameraman who films it: trams, factories, "
             "beaches, a wedding and a birth, and an audience watching the film we are watching.",
        progress=0.62,
    ),
    dict(
        slug="woman-in-the-moon", title="Woman in the Moon", original="Frau im Mond", year=1929,
        premiered="1929-10-15", minutes=169, rating=7.2, studio="UFA",
        genres=["Science Fiction", "Adventure", "Drama"],
        directors=["Fritz Lang"], writers=["Thea von Harbou", "Fritz Lang"],
        actors=[("Gerda Maurus", "Friede Velten"), ("Willy Fritsch", "Wolf Helius"),
                ("Klaus Pohl", "Professor Manfeldt"), ("Gustl Gstettenbaur", "Gustav")],
        tagline="Ten, nine, eight…",
        plot="A rocket sets out for the far side of the Moon, where an old professor believes there is gold. On board "
             "are a man who loves the woman going too, her fiancé, a spy, and a boy who stowed away. The countdown was "
             "invented for it.",
    ),
    dict(
        slug="fantomas-1", media="films/fantomas-1.mp4", title="Fantômas: In the Shadow of the Guillotine",
        original="Fantômas – À l'ombre de la guillotine", year=1913, premiered="1913-05-09", minutes=54, rating=6.9,
        studio="Gaumont", genres=["Crime", "Thriller"], set="Fantômas",
        directors=["Louis Feuillade"], writers=["Louis Feuillade"],
        actors=[("René Navarre", "Fantômas"), ("Edmund Bréon", "Inspector Juve"), ("Georges Melchior", "Fandor"),
                ("Renée Carl", "Lady Beltham")],
        tagline="Master of everything. Master of terror.",
        plot="Inspector Juve finally catches Fantômas, the gentleman thief with a hundred names, and sends him to the "
             "guillotine. Lady Beltham, who loves him, has other plans for the morning of the execution.",
    ),
    dict(
        slug="fantomas-2", media="films/fantomas-2.mp4", title="Juve Against Fantômas", original="Juve contre Fantômas", year=1913,
        premiered="1913-09-12", minutes=61, rating=7.0, studio="Gaumont", genres=["Crime", "Thriller"],
        set="Fantômas", directors=["Louis Feuillade"], writers=["Louis Feuillade"],
        actors=[("René Navarre", "Fantômas"), ("Edmund Bréon", "Inspector Juve"), ("Georges Melchior", "Fandor"),
                ("Renée Carl", "Lady Beltham")],
        tagline="A train, a villa and a python.",
        plot="Juve and the reporter Fandor pick up the trail again: a derailed train, a dead man in a villa, a gang in "
             "black hoods, and a night spent waiting for a snake.",
    ),
    dict(
        slug="fantomas-3", media="films/fantomas-3.mp4", title="The Murderous Corpse", original="Le Mort qui tue", year=1913,
        premiered="1913-11-14", minutes=90, rating=7.0, studio="Gaumont", genres=["Crime", "Thriller"],
        set="Fantômas", directors=["Louis Feuillade"], writers=["Louis Feuillade"],
        actors=[("René Navarre", "Fantômas"), ("Georges Melchior", "Fandor"), ("Renée Carl", "Lady Beltham")],
        tagline="The fingerprints of a dead man.",
        plot="With Juve missing, Fandor works alone. Murders all over Paris carry the fingerprints of a man who is "
             "already dead, and a painter's model knows more than she says.",
    ),
    dict(
        slug="big-buck-bunny", title="Big Buck Bunny", year=2008, premiered="2008-05-30", minutes=10, rating=6.5,
        studio="Blender Foundation", genres=["Animation", "Comedy"],
        directors=["Sacha Goedegebure"], writers=["Sacha Goedegebure"], actors=[],
        tagline="A big rabbit, three small bullies, and one perfect morning.",
        plot="A large and gentle rabbit wakes to a fine spring day, until three forest rodents spoil it. He decides "
             "to teach them a lesson. One of the Blender Foundation's open films, made with free software and "
             "released for anyone to share.",
        clip="bbb", progress=0.05, media="films/big-buck-bunny.mp4",
    ),
    dict(
        slug="elephants-dream", title="Elephants Dream", year=2006, premiered="2006-03-24", minutes=11,
        studio="Blender Foundation", genres=["Animation", "Science Fiction", "Fantasy"], media="films/elephants-dream.mp4",
        directors=["Bassam Kurdali"], writers=["Pepijn Zwanenberg"],
        actors=[("Tygo Gernandt", "Proog"), ("Cas Jansen", "Emo")],
        tagline="A machine as big as a world, and two who see it differently.",
        plot="Old Proog leads young Emo through an endless machine of cables, doors and switches that he believes he "
             "understands, and Emo begins to doubt him. The very first of Blender's open films, made with free "
             "software and shared with everything it was made from.",
    ),
    dict(
        slug="sintel", title="Sintel", year=2010, premiered="2010-09-30", minutes=15,
        studio="Blender Foundation", genres=["Animation", "Fantasy", "Adventure"], media="films/sintel.mp4",
        directors=["Colin Levy"], writers=["Esther Wouda"],
        actors=[("Halina Reijn", "Sintel"), ("Thom Hoffman", "Shaman")],
        tagline="She raised a dragon. Now she has to find it.",
        plot="A lone young woman crosses snow, deserts and cities in search of the baby dragon she once nursed and "
             "then lost, and the search costs more than she knows.",
    ),
    dict(
        slug="tears-of-steel", title="Tears of Steel", year=2012, premiered="2012-09-26", minutes=12,
        studio="Blender Foundation", genres=["Science Fiction", "Action"], media="films/tears-of-steel.mp4",
        directors=["Ian Hubert"], writers=["Ian Hubert"],
        actors=[("Derek de Lint", "Old Thom"), ("Sergio Hasselbaink", "Barley"), ("Rogier Schippers", "Captain"),
                ("Vanja Rukavina", "Celia"), ("Denise Rebergen", "Young Celia"), ("Jody Bhe", "Young Thom")],
        tagline="One last try to put a broken heart, and the world, right.",
        plot="In an Amsterdam overrun by robots, a band of scientists makes a last attempt to save the world by "
             "replaying the day a young man's love story went wrong. Live actors and computer graphics, filmed in "
             "the city itself.",
    ),
    dict(
        slug="spring", title="Spring", year=2019, premiered="2019-04-04", minutes=8,
        studio="Blender Foundation", genres=["Animation", "Fantasy"], media="films/spring.mp4",
        directors=["Andy Goralczyk"], writers=["Andy Goralczyk"], actors=[],
        tagline="Winter will not let go of the mountain.",
        plot="High in the mountains, a shepherd girl and her dog meet the ancient spirits of the place, and help "
             "the long winter give way to spring. No words, only pictures and music.",
    ),
    dict(
        slug="sprite-fright", title="Sprite Fright", year=2021, premiered="2021-10-29", minutes=11,
        studio="Blender Foundation", genres=["Animation", "Comedy", "Horror"], media="films/sprite-fright.mp4",
        directors=["Matthew Luhn", "Hjalti Hjálmarsson"], writers=["Matthew Luhn"], actors=[],
        tagline="Mind your manners in the woods.",
        plot="Five rowdy teenagers spend a day in a quiet British forest, where tiny mushroom folk live, who are "
             "sweet and kind until someone treads on them. A horror comedy in the manner of the eighties.",
    ),
    dict(
        slug="charge", title="Charge", year=2022, premiered="2022-12-15", minutes=4,
        studio="Blender Foundation", genres=["Animation", "Science Fiction", "Action"], media="films/charge.mp4",
        directors=["Hjalti Hjálmarsson"], writers=["Hjalti Hjálmarsson"], actors=[],
        tagline="Every last drop of power.",
        plot="Power has grown scarce, and an old man with nothing left breaks into a factory full of batteries. "
             "The droid that guards it lets nobody out.",
    ),
    dict(
        slug="wing-it", title="Wing It!", year=2023, minutes=4,
        studio="Blender Foundation", genres=["Animation", "Comedy", "Family"], media="films/wing-it.mp4",
        directors=["Rik Schutte"], writers=["Rik Schutte"], actors=[],
        tagline="Measure twice, launch once.",
        plot="A careful engineer and an eager would-be pilot, a cat and a dog, end up side by side in a shuttle "
             "that has left the ground far sooner than planned.",
    ),
]

SHOWS = [
    dict(
        slug="les-vampires", media=[f"shows/les-vampires-{n}.mp4" for n in range(1, 11)], title="Les Vampires", year=1915, premiered="1915-11-13", rating=7.4, studio="Gaumont",
        genres=["Crime", "Thriller", "Mystery"], directors=["Louis Feuillade"],
        actors=[("Musidora", "Irma Vep"), ("Édouard Mathé", "Philippe Guérande"),
                ("Marcel Lévesque", "Mazamette"), ("Jean Aymé", "The Grand Vampire")],
        plot="A reporter hunts the Vampires, a gang that rules Paris by night: they poison, they kidnap, they climb "
             "across the rooftops, and Irma Vep, in her black bodysuit, is never where you expect her. Ten episodes, "
             "seven hours, and the first of the great crime serials.",
        watched_through=2,
        episodes=[
            ("The Severed Head", "La Tête coupée", 32, "1915-11-13",
             "Philippe Guérande, a reporter, sets out after the Vampires. A trip to the Auvergne ends with a "
             "headless body and a missing head."),
            ("The Ring That Kills", "La Bague qui tue", 16, "1915-11-13",
             "A ballerina wears a ring she was given at a party, and does not finish her dance."),
            ("The Red Codebook", "Le Cryptogramme rouge", 40, "1915-12-04",
             "Philippe finds the gang's red notebook of codes, and everyone wants it back, Irma Vep first."),
            ("The Spectre", "Le Spectre", 31, "1916-01-08",
             "Irma Vep takes a job in a bank, and a dead man walks through the offices at night."),
            ("The Dead Man's Escape", "L'Évasion du mort", 37, "1916-01-21",
             "A Vampire is caught, and his friends will not let him stand trial."),
            ("Hypnotic Eyes", "Les Yeux qui fascinent", 54, "1916-02-25",
             "A bank messenger vanishes with a fortune, and Irma Vep falls under the gaze of a new master."),
            ("Satanas", "Satanas", 45, "1916-03-24",
             "A rival gang leader takes over the Vampires, and his weapon is a cannon hidden in a chimney."),
            ("The Thunder Master", "Le Maître de la foudre", 52, "1916-04-28",
             "Satanas is gone, and a new Grand Vampire calls himself the master of lightning."),
            ("The Poisoner", "L'Homme des poisons", 49, "1916-06-01",
             "A chemist joins the gang, and a dinner party is poisoned in the dark."),
            ("The Terrible Wedding", "Les Noces sanglantes", 58, "1916-06-30",
             "The Vampires celebrate a wedding, and the police are on their way to it."),
        ],
    ),
    dict(
        slug="caminandes", media=["shows/caminandes-1.mp4", "shows/caminandes-2.mp4", "shows/caminandes-3.mp4"], title="Caminandes", year=2013, premiered="2013-01-01", rating=7.6,
        studio="Blender Animation Studio", genres=["Animation", "Comedy", "Family"],
        directors=["Pablo Vazquez"], actors=[],
        plot="Koro the llama lives in Patagonia, and something is always in his way: a fence, a road, a penguin. "
             "Three short films from the Blender Animation Studio.",
        episodes=[
            ("Llama Drama", None, 2, "2013-01-01", "Koro wants the grass on the other side of the road."),
            ("Gran Dillama", None, 3, "2013-11-22", "Koro wants the grass on the other side of an electric fence."),
            ("Llamigos", None, 3, "2016-04-08", "In the snow, Koro meets Oti, a penguin who wants his berries."),
        ],
    ),
]

# The parts of a series the library lacks, as TMDB would list them; the demo shows them on the series' page.
MISSING_PARTS = {
    "Fantômas": [
        dict(title="Fantômas Against Fantômas", year=1914, date="1914-02-13", minutes=59, motif="fantomas", n=4,
             overview="Paris believes Juve is Fantômas himself. The inspector goes to prison, and the real one walks "
                      "free."),
        dict(title="The False Magistrate", year=1914, date="1914-05-08", minutes=70, motif="fantomas", n=5,
             overview="Fantômas takes the place of a judge, and from the bench he hands out his own verdicts."),
    ],
}

# Collections someone made by hand, or that keep to a search.
CUSTOM = [
    dict(name="Science fiction before talkies", rule="genre:\"Science Fiction\"",
         overview="Rockets, robots and the Moon, before films could talk."),
    dict(name="Start here", items=["metropolis", "the-general", "nosferatu", "big-buck-bunny", "sunrise"],
         overview="Five films for anyone new to the library."),
    dict(name="Open films from Blender", items=["elephants-dream", "big-buck-bunny", "sintel", "tears-of-steel",
                                                "spring", "sprite-fright", "charge", "wing-it"],
         overview="Made with free software and free to share, from the first in 2006 to the latest."),
]
