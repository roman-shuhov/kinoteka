//! Turning file and folder names into titles, years, episode numbers and
//! asset roles. Everything here is pure string work so it can be unit-tested.

use crate::util::nfc;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

pub const VIDEO_EXT: &[&str] =
    &["mkv", "mp4", "m4v", "mov", "avi", "wmv", "mpg", "mpeg", "ts", "m2ts", "mts", "webm", "flv", "ogv", "3gp", "divx"];
pub const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif"];
pub const SUBTITLE_EXT: &[&str] = &["srt", "vtt", "ass", "ssa"];
/// Audio that browsers play as it is; used for theme music and soundtracks.
pub const AUDIO_EXT: &[&str] = &["mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav"];

pub fn ext_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
/// A file's name without its extension, as text to read a title from. Not for
/// finding the file again: the letters are brought to their composed form.
pub fn stem_of(path: &Path) -> String {
    path.file_stem().map(|e| nfc(&e.to_string_lossy())).unwrap_or_default()
}
pub fn name_of(path: &Path) -> String {
    path.file_name().map(|e| nfc(&e.to_string_lossy())).unwrap_or_default()
}
pub fn is_video_ext(ext: &str) -> bool {
    VIDEO_EXT.contains(&ext)
}
pub fn is_image_ext(ext: &str) -> bool {
    IMAGE_EXT.contains(&ext)
}
pub fn is_subtitle_ext(ext: &str) -> bool {
    SUBTITLE_EXT.contains(&ext)
}
pub fn is_audio_ext(ext: &str) -> bool {
    AUDIO_EXT.contains(&ext)
}

/// Directories that never contain library content.
pub fn is_junk_dir(name: &str) -> bool {
    let lower = name.to_lowercase();
    name.starts_with('.')
        || matches!(
            lower.as_str(),
            "@eadir"
                | "lost+found"
                | "$recycle.bin"
                | "system volume information"
                | "#recycle"
                | "@recycle"
                // A NAS's snapshots: every older state of the whole share, as folders.
                | "#snapshot"
                | "@snapshot"
                | "bdmv"
                | "video_ts"
                | "certificate"
        )
}

static ID_HINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\[{(](tmdb|tmdbid|imdb|imdbid)[-= ]([a-z0-9]+)[\]})]").unwrap());
static EDITION_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\{edition-([^}]+)\}").unwrap());
// A year, also the way Russian writes it: "1973 г.", "1973г", "1973 год".
static BRACKET_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\s*((?:19|20)\d{2})\s*(?:[гГ]\.?|год)?\s*\]").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}").unwrap());
static PAREN_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\s*((?:19|20)\d{2})\s*(?:[гГ]\.?|год)?\s*\)").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b((?:19|20)\d{2})(?:\s?[гГ](?:од)?\b\.?|\b)").unwrap());
static STRONG_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(2160p|1080[pi]|720p|576p|480p|uhd|blu-?ray|bd-?rip|br-?rip|bd-?remux|remux|web-?dl(?:-?rip)?|web-?rip|hdtv(?:-?rip)?|hd-?rip|dvd-?rip|dvd-?[59]|sat-?rip|tv-?rip|cam-?rip|x26[45]|h ?26[45]|hevc|avc|xvid|divx)\b",
    )
    .unwrap()
});
static EDITION_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(director'?s cut|extended(?: cut| edition)?|unrated|theatrical(?: cut)?|final cut|remastered|special edition|ultimate edition|imax|criterion|режисс[её]рская версия|расширенная версия|театральная версия|полная версия)\b",
    )
    .unwrap()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParsedName {
    pub title: String,
    pub year: Option<i32>,
    pub edition: Option<String>,
    pub tmdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    /// Whatever followed the year, e.g. "1080p" — used to label versions.
    pub rest: String,
    /// The same title in another alphabet, when the name gives both:
    /// `Побег из Шоушенка (The Shawshank Redemption)`.
    pub alt: Option<String>,
}

/// Release-style names use dots or underscores instead of spaces.
fn despace(s: &str) -> String {
    let s = s.replace('_', " ");
    let dots = s.matches('.').count();
    let spaces = s.matches(' ').count();
    if dots > spaces {
        return s.replace('.', " ");
    }
    if dots < 2 {
        return s;
    }
    // A name with spaces may still hold words joined by dots: "Chip.n.Dale 1989 720p". Initials stay as they are
    // ("S.W.A.T. 2017", "L.A. Confidential"), and so does anything with a number in it ("AAC2.0", "5.1").
    let joined = |word: &str| {
        word.trim_matches('.').matches('.').count() >= 2
            && word.split('.').any(|part| part.chars().count() > 1)
            && !word.chars().any(|c| c.is_ascii_digit())
    };
    s.split(' ').map(|word| if joined(word) { word.replace('.', " ") } else { word.to_string() }).collect::<Vec<_>>().join(" ")
}

fn tidy(s: &str) -> String {
    let s = BRACKETS.replace_all(s, " ");
    let s = s.replace("()", " ");
    let s = SPACES.replace_all(&s, " ");
    let loose = |c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.' | ',' | '[' | ']');
    let mut t: &str = &s;
    loop {
        let before = t.len();
        t = t.trim_matches(loose);
        // A bracket stays when its partner is there: "(500) Days of Summer", "Побег (Escape)".
        let (open, close) = (t.matches('(').count(), t.matches(')').count());
        if t.ends_with('(') || (t.ends_with(')') && close > open) {
            t = &t[..t.len() - 1];
        } else if t.starts_with(')') || (t.starts_with('(') && open > close) {
            t = &t[1..];
        }
        if t.len() == before {
            return t.to_string();
        }
    }
}

static ORDER_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d{1,3})\s*(?:[.)]\s*|\s+[-–—]\s+)(\D.*)$").unwrap());

/// A number put in front of a name to keep films in order: `04. Голодные
/// игры`, `2) Brother`, `03 - Title`. Gives the number and the name without
/// it. Whether it really is such a number is for [`numbering`] to say: on its
/// own, "1. Mai" is a film.
pub fn order_prefix(name: &str) -> Option<(u32, &str)> {
    let c = ORDER_PREFIX.captures(name)?;
    let rest = c.get(2)?.as_str();
    if !rest.chars().any(char::is_alphabetic) {
        return None;
    }
    Some((c[1].parse().ok()?, rest))
}

/// The numbers the films of one folder are kept in order with, film by film,
/// if that is what the numbers in front of their names are: at least two
/// films carry one, no two carry the same, and at most half carry none.
pub fn numbering(names: &[&str]) -> Vec<Option<u32>> {
    let found: Vec<Option<u32>> = names.iter().map(|n| order_prefix(n).map(|(n, _)| n)).collect();
    let numbers: Vec<u32> = found.iter().flatten().copied().collect();
    let mut distinct = numbers.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if numbers.len() >= 2 && distinct.len() == numbers.len() && numbers.len() * 2 >= names.len() {
        found
    } else {
        vec![None; names.len()]
    }
}

/// Words that join a series' name to the rest of a title, and so are no part
/// of the name: "Гарри Поттер и…", "The Lord of the Rings: The…". A name
/// that would end in one of them ("Человек из…") is two films that begin
/// alike, not a series.
const JOINING_WORDS: &[&str] = &[
    "и", "and", "the", "a", "an", "of", "в", "во", "на", "или", "or", "из", "с", "со", "к", "о", "об", "от", "для", "по", "за", "под",
    "без", "у", "at", "in", "on", "to", "from", "with", "for", "by",
];
/// Words that count the parts of a series: "Kill Bill: Vol. 1", "Часть 2".
const PART_WORDS: &[&str] = &["часть", "part", "vol", "volume", "глава", "chapter", "эпизод", "episode", "фильм", "film"];

fn bare(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// A word that counts on from a series' name: a number ("2", "II"), "Часть", or nothing but punctuation ("-").
fn counts_on(word: &str) -> bool {
    let b = bare(word);
    b.is_empty() || b.chars().all(|c| c.is_ascii_digit()) || b.chars().all(|c| "ivx".contains(c)) || PART_WORDS.contains(&b.as_str())
}

/// A word that is no part of the name in front of it.
fn ends_a_name(word: &str) -> bool {
    counts_on(word) || JOINING_WORDS.contains(&bare(word).as_str())
}

/// The series the films of one folder make, when they make one: they are
/// numbered to keep their order, or their names all begin the same way
/// (`Брат`, `Брат 2`; `Голодные игры`, `Голодные игры - И вспыхнет пламя`).
/// The series is called what the names share, or else what the folder is called.
pub fn series_name(folder: &str, titles: &[&str], numbered: bool) -> Option<String> {
    if titles.len() < 2 {
        return None;
    }
    let words: Vec<Vec<&str>> = titles.iter().map(|t| t.split_whitespace().collect()).collect();
    let mut shared = 0;
    while words.iter().all(|w| w.len() > shared && !bare(w[shared]).is_empty() && bare(w[shared]) == bare(words[0][shared])) {
        shared += 1;
    }
    // "Гарри Поттер и": what joins the name to the rest is not part of it.
    let mut kept = shared;
    while kept > 0 && ends_a_name(words[0][kept - 1]) {
        kept -= 1;
    }
    let name = words[0][..kept].join(" ").trim_matches(|c: char| !c.is_alphanumeric() && c != ')' && c != '!' && c != '?').to_string();
    let letters = name.chars().filter(|c| c.is_alphabetic()).count();
    // After the one word a title is over, or counts on, or a subtitle begins: "Брат", "Брат 2", "Аватар: Путь воды".
    let parts_at_once = |w: &Vec<&str>| w.len() == 1 || w[0].ends_with(':') || counts_on(w[1]);
    let by_name = match kept {
        0 => false,
        // One shared word is a series only where every name parts ways at once, not "Мой сосед…", "Мой любимый…";
        // or where three films and more share it and one of them is called just that: "Шрек", "Шрек Третий", "Шрек навсегда".
        1 => {
            letters >= 3 && (words.iter().all(parts_at_once) || (words.len() >= 3 && words.iter().any(|w| w.len() == 1 || counts_on(w[1]))))
        }
        _ => letters >= 4,
    };
    if by_name {
        Some(name)
    } else if numbered {
        Some(folder.trim().to_string()).filter(|f| !f.is_empty())
    } else {
        None
    }
}

/// The word TMDB ends (or begins) the name of a set of films with: "The Hunger Games Collection", "Голодные игры (Коллекция)".
const SET_WORDS: &str = "collection|коллекция|колекція|калекцыя|colección|coleção|collezione|kolekcja|kolekce|filmreihe";
static SET_WORD_LAST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)^(.+?)\s*(?:[-–—:,]\s*)?[(\[]?\s*(?:{SET_WORDS})\s*[)\]]?$")).unwrap());
static SET_WORD_FIRST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r#"(?i)^(?:{SET_WORDS})\s*[:—–-]?\s+[«"„“]?(.+?)[»"“”]?$"#)).unwrap());

/// What a set of films is called without the word that says it is a set:
/// a series is shown among films, where "Голодные игры" says it all. A name
/// in a language whose word for it is not known here stays as it is.
pub fn set_plain(name: &str) -> String {
    let name = name.trim();
    let plain = SET_WORD_LAST.captures(name).or_else(|| SET_WORD_FIRST.captures(name)).map(|c| c[1].trim().to_string());
    match plain {
        // "The Collection" is a film, not the set of the films called "The".
        Some(p) if p.chars().filter(|c| c.is_alphanumeric()).count() >= 2 && !["the", "a", "an"].contains(&p.to_lowercase().as_str()) => p,
        _ => name.to_string(),
    }
}

static IN_PARENS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+?)\s*\(([^()]+)\)$").unwrap());
static BETWEEN_TITLES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+[-–—/|]\s+").unwrap());

/// Words in brackets that describe the file, not the film.
const NOT_A_TITLE: &[&str] = &[
    "hd", "uhd", "sd", "hdr", "sdr", "4k", "3d", "dub", "dubbed", "sub", "subs", "subbed", "line", "uncut", "remux", "rus", "eng", "ukr",
    "mvo", "avo", "dvo", "vo", "ts", "tc", "cam", "proper", "repack",
];

fn letters_of(text: &str) -> (usize, usize) {
    let latin = |c: char| (c as u32) < 0x250 || (0x1E00..=0x1EFF).contains(&(c as u32));
    let all = text.chars().filter(|c| c.is_alphabetic());
    (all.clone().filter(|c| latin(*c)).count(), all.filter(|c| !latin(*c)).count())
}

/// Two titles in two alphabets: one all in Latin letters, the other with none.
fn two_alphabets(a: &str, b: &str) -> bool {
    let ((a_latin, a_other), (b_latin, b_other)) = (letters_of(a), letters_of(b));
    let one_way = a_other >= 2 && a_latin == 0 && b_latin >= 2 && b_other == 0;
    let other_way = a_latin >= 2 && a_other == 0 && b_other >= 2 && b_latin == 0;
    (one_way || other_way) && !NOT_A_TITLE.contains(&b.to_lowercase().as_str()) && !NOT_A_TITLE.contains(&a.to_lowercase().as_str())
}

/// Takes apart a name that carries more than the title in its title part:
/// the title again in another alphabet (`Брат (Brother)`, `Брат - Brother`),
/// or the cut in brackets (`Blade Runner (Final Cut)`).
fn split_title(out: &mut ParsedName) {
    if let Some(c) = IN_PARENS.captures(&out.title) {
        let (first, second) = (c[1].trim().to_string(), c[2].trim().to_string());
        if EDITION_WORDS.find(&second).is_some_and(|m| m.start() == 0 && m.end() == second.len()) {
            out.edition.get_or_insert(second);
            out.title = first;
            return;
        }
        if two_alphabets(&first, &second) {
            out.title = first;
            out.alt = Some(second);
            return;
        }
    }
    let title = out.title.clone();
    for sep in BETWEEN_TITLES.find_iter(&title) {
        let (first, second) = (title[..sep.start()].trim(), title[sep.end()..].trim());
        if two_alphabets(first, second) {
            out.title = first.to_string();
            out.alt = Some(second.to_string());
            return;
        }
    }
}

/// Parses a movie (or show) name such as `The.Matrix.1999.1080p.BluRay.x264-GRP`
/// or `Blade Runner 2049 (2017) {tmdb-335984}`.
pub fn parse_movie_name(raw: &str) -> ParsedName {
    let mut out = ParsedName::default();
    for c in ID_HINT.captures_iter(raw) {
        let value = c[2].to_lowercase();
        if c[1].to_lowercase().starts_with("tmdb") {
            out.tmdb_id = value.parse().ok();
        } else if value.starts_with("tt") {
            out.imdb_id = Some(value);
        }
    }
    let s = ID_HINT.replace_all(raw, " ").into_owned();
    if let Some(c) = EDITION_TAG.captures(&s) {
        out.edition = Some(c[1].trim().to_string());
    }
    let s = EDITION_TAG.replace_all(&s, " ").into_owned();
    let s = BRACKET_YEAR.replace_all(&s, "($1)").into_owned();
    let s = BRACKETS.replace_all(&s, " ").into_owned();
    let s = despace(&s);

    let tag_pos = STRONG_TAG.find(&s).map(|m| m.start()).unwrap_or(s.len());

    // A year in parentheses wins; otherwise the last bare year that is not the
    // first token and comes before the release tags ("2012 2009 720p" -> 2009).
    let mut year: Option<(usize, usize, i32)> =
        PAREN_YEAR.captures_iter(&s).last().map(|c| (c.get(0).unwrap().start(), c.get(0).unwrap().end(), c[1].parse().unwrap()));
    if year.is_none() {
        year = YEAR
            .captures_iter(&s)
            .filter(|c| {
                let m = c.get(1).unwrap();
                m.start() > 0 && m.start() < tag_pos.max(1) && !s[..m.start()].trim().is_empty()
            })
            .last()
            .map(|c| (c.get(1).unwrap().start(), c.get(0).unwrap().end(), c[1].parse().unwrap()));
    }

    let (title, rest) = match year {
        Some((start, end, y)) => {
            out.year = Some(y);
            let before = tidy(&s[..start]);
            if before.is_empty() {
                // "(2009) Avatar" — the name follows the year.
                let after = &s[end..];
                let cut = STRONG_TAG.find(after).map(|m| m.start()).unwrap_or(after.len());
                (tidy(&after[..cut]), after[cut..].to_string())
            } else {
                // "Avatar 720p (2009)": release tags written before the year are no part of the name.
                let name = tidy(&s[..start.min(tag_pos)]);
                if name.is_empty() || tag_pos >= start {
                    (before, s[end..].to_string())
                } else {
                    (name, format!("{} {}", &s[tag_pos..start], &s[end..]))
                }
            }
        }
        None => (tidy(&s[..tag_pos]), s[tag_pos..].to_string()),
    };
    out.title = if title.is_empty() { tidy(&s) } else { title };
    if out.title.is_empty() {
        out.title = raw.trim().to_string();
    }
    split_title(&mut out);
    if out.edition.is_none() {
        out.edition = EDITION_WORDS.find(&rest).map(|m| m.as_str().to_string());
    }
    out.rest = tidy(&rest);
    out
}

// The years a show ran: "(1992-1994)", "1993–1998", "(2019-)", "(2019 - н.в.)".
static YEAR_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\(?\b((?:19|20)\d{2})\s*[-–—]\s*(?:(?:19|20)\d{2}\b|н\.?\s?в\.?|present\b|now\b|\.\.\.|…)\s*\)?|\(\s*((?:19|20)\d{2})\s*[-–—]\s*\)",
    )
    .unwrap()
});
// A season named in a show's folder: "S01", "S01-S03", "Season 2", "Сезон 1-3", "3 сезон", "2-й сезон". Not "S01E02".
static SEASON_MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[ ._(\[-])((?:s\d{1,2}(?:[ ._]*-[ ._]*s?\d{1,2})?|seasons?[ ._]*\d{1,2}(?:[ ._]*-[ ._]*\d{1,2})?|сезон[ыа]?[ ._]*\d{1,2}(?:[ ._]*-[ ._]*\d{1,2})?|\d{1,2}(?:-?(?:ый|ой|ий|й))?[ ._]*сезон[а]?))(?:$|[ ._)\],-])",
    )
    .unwrap()
});
// What a folder of several seasons adds after them: "S01-S09 Complete", "Сезон 1-3. Все серии".
static WHOLE_SHOW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:the[ ._]+)?complete(?:[ ._]+(?:series|collection))?\b|\bвсе[ ._]+(?:сезоны|серии)\b|\bполностью\b").unwrap()
});

/// The name of a show's folder. It is read like a film's, but for two things a show's folder has and a film's has
/// not: the years the show ran, of which the first is its year (`Little Mermaid (1992-1994)`), and a season, which
/// is no part of the name (`Darkwing.Duck.S01.WEB-DL…` is "Darkwing Duck").
pub fn parse_show_name(raw: &str) -> ParsedName {
    let s =
        YEAR_SPAN.replace_all(raw, |c: &regex::Captures| format!("({})", c.get(1).or(c.get(2)).map_or("", |m| m.as_str()))).into_owned();
    if let Some(mark) = SEASON_MARK.captures(&s).and_then(|c| c.get(1)) {
        let (mut name, rest) = (&s[..mark.start()], WHOLE_SHOW.replace_all(&s[mark.end()..], " "));
        let mut rest: &str = &rest;
        // A season in brackets leaves none behind: "Шоу (2-й сезон) 2021".
        if let (Some(open), Some(close)) = (name.trim_end().chars().last(), rest.trim_start().chars().next()) {
            if matches!((open, close), ('(', ')') | ('[', ']')) {
                name = &name.trim_end()[..name.trim_end().len() - 1];
                rest = &rest.trim_start()[1..];
            }
        }
        // The name stands before the season; a year or the release's tags may follow it.
        if !tidy(&despace(name)).is_empty() {
            return parse_movie_name(&format!("{name} {rest}"));
        }
    }
    parse_movie_name(&s)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedEpisode {
    pub show: Option<String>,
    pub show_year: Option<i32>,
    pub season: Option<i32>,
    pub episode: i32,
    pub episode_end: Option<i32>,
    pub title: Option<String>,
}

static SXXEYY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])s(\d{1,4})[ ._-]{0,3}e(\d{1,4})(?:[ ._-]{0,2}(?:e|-e?)(\d{1,4}))?").unwrap());
static NXNN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{2,3})(?:[^0-9a-z]|$)").unwrap());
// "2 сезон 5 серия", and the same in Ukrainian ("серія").
static RU_SEASON_EP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\d{1,2})[ ._-]*сезон[ .,_-]*(\d{1,3})(?:-?[яа])?[ ._-]*сер[иі]").unwrap());
// The words first: "Сезон 2. Серия 5".
static RU_SEASON_EP_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-zа-яёіїє0-9])сезон[ ._-]*(\d{1,2})[ .,_-]*(?:сери[яи]|серія|эпизод|епізод|выпуск)[ ._-]*(\d{1,3})").unwrap()
});
static EP_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-zа-яёіїє0-9])(?:episode|эпизод|епізод|серия|серія|выпуск|ep|e)[ ._-]{0,2}(\d{1,4})(?:[^0-9]|$)").unwrap()
});
static RU_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[^0-9])(\d{1,3})(?:-?[яа])?[ ._-]*сер[иі]").unwrap());
static DASH_NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ ._]-[ ._](\d{1,4})(?:[ ._]|$)").unwrap());
static LEADING_NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,3})(?:[ ._-]+|$)").unwrap());

fn episode_title(tail: &str) -> Option<String> {
    let tail = despace(tail);
    let cut = STRONG_TAG.find(&tail).map(|m| m.start()).unwrap_or(tail.len());
    let t = tidy(&tail[..cut]);
    if t.is_empty() || t.chars().all(|c| c.is_ascii_digit()) {
        None
    } else {
        Some(t)
    }
}

fn show_from_prefix(prefix: &str) -> (Option<String>, Option<i32>) {
    let cleaned = tidy(&despace(prefix));
    if cleaned.is_empty() {
        return (None, None);
    }
    let p = parse_movie_name(&cleaned);
    (Some(p.title), p.year)
}

/// Parses an episode file name. `loose` enables the weaker patterns
/// ("Episode 4", "04 - Title") that are only safe inside a show folder.
pub fn parse_episode(stem: &str, loose: bool) -> Option<ParsedEpisode> {
    if let Some(c) = SXXEYY.captures(stem) {
        let season: i32 = c[1].parse().ok()?;
        let episode: i32 = c[2].parse().ok()?;
        let mut end_at = c.get(2).unwrap().end();
        let mut episode_end = None;
        if let Some(m) = c.get(3) {
            let e: i32 = m.as_str().parse().unwrap_or(0);
            // "S01E02-720p" must not be read as episodes 2 to 720.
            if e > episode && e - episode <= 20 {
                episode_end = Some(e);
                end_at = m.end();
            }
        }
        let start = c.get(1).unwrap().start().saturating_sub(1);
        let (show, show_year) = show_from_prefix(&stem[..start.min(stem.len())]);
        return Some(ParsedEpisode { show, show_year, season: Some(season), episode, episode_end, title: episode_title(&stem[end_at..]) });
    }
    if let Some(c) = NXNN.captures(stem) {
        let m1 = c.get(1).unwrap();
        let m2 = c.get(2).unwrap();
        let (show, show_year) = show_from_prefix(&stem[..m1.start()]);
        return Some(ParsedEpisode {
            show,
            show_year,
            season: m1.as_str().parse().ok(),
            episode: m2.as_str().parse().ok()?,
            episode_end: None,
            title: episode_title(&stem[m2.end()..]),
        });
    }
    if let Some(c) = RU_SEASON_EP.captures(stem) {
        let (show, show_year) = show_from_prefix(&stem[..c.get(1).unwrap().start()]);
        return Some(ParsedEpisode {
            show,
            show_year,
            season: c[1].parse().ok(),
            episode: c[2].parse().ok()?,
            episode_end: None,
            title: None,
        });
    }
    if let Some(c) = RU_SEASON_EP_WORDS.captures(stem) {
        let (show, show_year) = show_from_prefix(&stem[..c.get(0).unwrap().start()]);
        return Some(ParsedEpisode {
            show,
            show_year,
            season: c[1].parse().ok(),
            episode: c[2].parse().ok()?,
            episode_end: None,
            title: episode_title(&stem[c.get(2).unwrap().end()..]),
        });
    }
    if !loose {
        return None;
    }
    for (re, has_title) in [(&*EP_WORD, true), (&*RU_EP, false), (&*DASH_NUM, true), (&*LEADING_NUM, true)] {
        if let Some(c) = re.captures(stem) {
            let m = c.get(1).unwrap();
            let episode: i32 = m.as_str().parse().ok()?;
            // A number that reads as a year is an episode's only where a word says so ("Episode 2008"): a short film
            // named "Pixar - Presto - 2008" or "16.Pixar.BURN-E.2008" ends in its year.
            let word = stem[c.get(0).unwrap().start()..m.start()].chars().filter(|ch| ch.is_alphabetic()).count();
            if word < 2 && m.as_str().len() == 4 && (1900..=2099).contains(&episode) {
                continue;
            }
            let title = if has_title { episode_title(&stem[m.end()..]) } else { None };
            return Some(ParsedEpisode { show: None, show_year: None, season: None, episode, episode_end: None, title });
        }
    }
    None
}

static SEASON_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:season|series|сезон|staffel|saison|temporada|stagione|s)[ ._-]*(\d{1,4})\b").unwrap());
static SEASON_DIR_RU: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(\d{1,3})(?:-?(?:ый|ой|ий|й))?[ ._-]*(?:сезон|season)\b").unwrap());

/// `Season 02`, `S2`, `Сезон 1`, `2 сезон`, `3-й сезон`, `Specials` (season 0).
pub fn parse_season_dir(name: &str) -> Option<i32> {
    let n = name.trim();
    if let Some(c) = SEASON_DIR.captures(n).or_else(|| SEASON_DIR_RU.captures(n)) {
        return c[1].parse().ok();
    }
    match n.to_lowercase().as_str() {
        "specials" | "special" | "спешлы" | "спецвыпуски" | "специальные выпуски" | "спецэпизоды" => {
            Some(0)
        }
        _ => None,
    }
}

/// Extras folders as used by Plex, Jellyfin and Kodi.
pub fn extra_type_for_dir(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_lowercase().as_str() {
        "trailers" | "trailer" | "трейлеры" | "трейлер" => "trailer",
        "behind the scenes" | "behindthescenes" | "making of" | "о съёмках" | "о съемках" | "фильм о фильме" | "как снимали" => {
            "behindthescenes"
        }
        "deleted scenes" | "deleted" | "удалённые сцены" | "удаленные сцены" => "deleted",
        "featurettes" | "featurette" => "featurette",
        "interviews" | "interview" | "интервью" => "interview",
        "scenes" | "scene" => "scene",
        "shorts" | "short" => "short",
        "clips" | "clip" => "clip",
        "extras"
        | "extra"
        | "other"
        | "bonus"
        | "bonus features"
        | "бонусы"
        | "бонус"
        | "допы"
        | "доп. материалы"
        | "доп материалы"
        | "дополнительные материалы" => "other",
        _ => return None,
    })
}

/// A folder of subtitle files next to a film: `Subs`, `Субтитры`, `Rus Sub`.
pub fn is_subs_dir(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    matches!(n.as_str(), "subs" | "sub" | "subtitles" | "subtitle" | "субтитры" | "сабы")
        || [" sub", " subs", " subtitles"].iter().any(|end| n.ends_with(end))
}

/// A folder with a short piece of the film, there to show its quality.
pub fn is_sample_dir(name: &str) -> bool {
    matches!(name.trim().to_lowercase().as_str(), "sample" | "samples" | "сэмпл" | "семпл")
}

/// Music folders next to a movie or show: `theme-music` as Jellyfin has it,
/// and the usual names for a soundtrack.
pub fn music_type_for_dir(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_lowercase().as_str() {
        "theme-music" | "theme music" | "themes" => "theme",
        "soundtrack" | "soundtracks" | "ost" | "music" | "score" | "саундтрек" | "музыка" => "soundtrack",
        _ => return None,
    })
}

pub fn is_music_type(kind: &str) -> bool {
    matches!(kind, "theme" | "soundtrack")
}

static TRACK_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\d{1,3}\s*[-._)]*\s+(\S.*)$").unwrap());

/// `03 - Circling Dragons` -> `Circling Dragons`.
pub fn track_title(stem: &str) -> String {
    let cleaned = stem.replace('_', " ");
    TRACK_NUMBER.captures(&cleaned).map(|c| c[1].trim().to_string()).unwrap_or_else(|| cleaned.trim().to_string())
}

const EXTRA_SUFFIXES: &[(&str, &str)] = &[
    ("trailer", "trailer"),
    ("behindthescenes", "behindthescenes"),
    ("deletedscene", "deleted"),
    ("deleted", "deleted"),
    ("featurette", "featurette"),
    ("interview", "interview"),
    ("scene", "scene"),
    ("short", "short"),
    ("clip", "clip"),
    ("other", "other"),
    ("extra", "other"),
];

/// `Movie (2010)-trailer` -> (`Movie (2010)`, `trailer`).
pub fn split_extra_suffix(stem: &str) -> Option<(&str, &'static str)> {
    let lower = stem.to_lowercase();
    for (suffix, kind) in EXTRA_SUFFIXES {
        if !lower.ends_with(suffix) {
            continue;
        }
        let Some(base) = stem.len().checked_sub(suffix.len()).and_then(|n| stem.get(..n)) else { continue };
        let Some(sep) = base.chars().last() else { continue };
        let allowed = if *suffix == "trailer" { "-._ " } else { "-" };
        if allowed.contains(sep) {
            let base = base[..base.len() - sep.len_utf8()].trim_end();
            if !base.is_empty() {
                return Some((base, kind));
            }
        }
    }
    None
}

pub fn is_sample(stem: &str) -> bool {
    let lower = stem.to_lowercase();
    lower == "sample" || lower.ends_with("-sample") || lower.ends_with(".sample") || lower.ends_with(" sample")
}

pub fn extra_type_label(kind: &str) -> &'static str {
    match kind {
        "trailer" => "Trailer",
        "behindthescenes" => "Behind the Scenes",
        "deleted" => "Deleted Scene",
        "featurette" => "Featurette",
        "interview" => "Interview",
        "scene" => "Scene",
        "short" => "Short",
        "clip" => "Clip",
        "theme" => "Theme",
        "soundtrack" => "Soundtrack",
        _ => "Extra",
    }
}

static NUMBERED_ART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(fanart|backdrop|background|art)[-_ ]?\d*$").unwrap());

/// Classifies an artwork file. `video_stem` is the lower-cased stem of the
/// video it may belong to; `folder_names` allows bare names like `poster.jpg`.
pub fn classify_image(stem_lower: &str, video_stem: Option<&str>, folder_names: bool) -> Option<&'static str> {
    if let Some(v) = video_stem {
        if stem_lower == v {
            return Some("poster");
        }
        if let Some(rest) = stem_lower.strip_prefix(v) {
            let rest = rest.trim_start_matches(['-', '.', '_', ' ']);
            if let Some(kind) = art_word(rest) {
                return Some(kind);
            }
        }
    }
    if folder_names {
        return art_word(stem_lower);
    }
    None
}

fn art_word(word: &str) -> Option<&'static str> {
    Some(match word {
        "poster" | "folder" | "cover" | "movie" | "default" | "show" => "poster",
        "logo" | "clearlogo" => "logo",
        "banner" => "banner",
        "thumb" | "landscape" => "thumb",
        w if NUMBERED_ART.is_match(w) => "backdrop",
        _ => return None,
    })
}

static SEASON_ART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^season[ ._-]?(\d{1,3}|specials|all)(?:[ ._-]?(poster|banner|fanart|landscape))?$").unwrap());

/// `season01-poster.jpg` in a show folder -> (season, kind).
pub fn classify_season_art(stem_lower: &str) -> Option<(i32, &'static str)> {
    let c = SEASON_ART.captures(stem_lower)?;
    let season = match &c[1] {
        "specials" => 0,
        "all" => return None,
        n => n.parse().ok()?,
    };
    let kind = match c.get(2).map(|m| m.as_str()) {
        None | Some("poster") => "poster",
        Some("banner") => "banner",
        Some("fanart") => "backdrop",
        _ => "thumb",
    };
    Some((season, kind))
}

pub const LANGS: &[(&str, &[&str], &str)] = &[
    ("en", &["eng", "english"], "English"),
    ("ru", &["rus", "russian", "русский"], "Russian"),
    ("uk", &["ukr", "ukrainian"], "Ukrainian"),
    ("be", &["bel", "belarusian"], "Belarusian"),
    ("de", &["ger", "deu", "german"], "German"),
    ("fr", &["fre", "fra", "french"], "French"),
    ("es", &["spa", "spanish"], "Spanish"),
    ("it", &["ita", "italian"], "Italian"),
    ("pt", &["por", "portuguese"], "Portuguese"),
    ("pl", &["pol", "polish"], "Polish"),
    ("nl", &["dut", "nld", "dutch"], "Dutch"),
    ("sv", &["swe", "swedish"], "Swedish"),
    ("no", &["nor", "nob", "norwegian"], "Norwegian"),
    ("da", &["dan", "danish"], "Danish"),
    ("fi", &["fin", "finnish"], "Finnish"),
    ("cs", &["cze", "ces", "czech"], "Czech"),
    ("hu", &["hun", "hungarian"], "Hungarian"),
    ("ro", &["rum", "ron", "romanian"], "Romanian"),
    ("bg", &["bul", "bulgarian"], "Bulgarian"),
    ("el", &["gre", "ell", "greek"], "Greek"),
    ("tr", &["tur", "turkish"], "Turkish"),
    ("he", &["heb", "hebrew"], "Hebrew"),
    ("ar", &["ara", "arabic"], "Arabic"),
    ("hi", &["hin", "hindi"], "Hindi"),
    ("ja", &["jpn", "japanese"], "Japanese"),
    ("ko", &["kor", "korean"], "Korean"),
    ("zh", &["chi", "zho", "chinese"], "Chinese"),
    ("th", &["tha", "thai"], "Thai"),
    ("vi", &["vie", "vietnamese"], "Vietnamese"),
    ("id", &["ind", "indonesian"], "Indonesian"),
    ("fa", &["per", "fas", "persian"], "Persian"),
    ("sr", &["srp", "serbian"], "Serbian"),
    ("hr", &["hrv", "croatian"], "Croatian"),
    ("sk", &["slo", "slk", "slovak"], "Slovak"),
    ("sl", &["slv", "slovenian"], "Slovenian"),
    ("lt", &["lit", "lithuanian"], "Lithuanian"),
    ("lv", &["lav", "latvian"], "Latvian"),
    ("et", &["est", "estonian"], "Estonian"),
    ("ka", &["geo", "kat", "georgian"], "Georgian"),
    ("hy", &["arm", "hye", "armenian"], "Armenian"),
    ("kk", &["kaz", "kazakh"], "Kazakh"),
    ("la", &["lat", "latin"], "Latin"),
];

/// Normalises a language tag ("rus", "Russian", "ru") to its two-letter code.
pub fn lang_code(tag: &str) -> Option<&'static str> {
    let t = tag.trim().to_lowercase();
    let t = t.split(['-', '_']).next().unwrap_or("");
    LANGS.iter().find(|(code, alts, _)| *code == t || alts.contains(&t)).map(|(code, _, _)| *code)
}

/// Human-readable language name; falls back to the tag itself.
pub fn lang_label(tag: &str) -> String {
    match lang_code(tag) {
        Some(code) => LANGS.iter().find(|(c, _, _)| *c == code).map(|(_, _, n)| n.to_string()).unwrap(),
        None if tag.is_empty() || tag == "und" => "Unknown".to_string(),
        None => tag.to_uppercase(),
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct SidecarTags {
    pub lang: Option<String>,
    pub forced: bool,
    pub sdh: bool,
    pub title: Option<String>,
}

/// Reads the tags between a video's name and the subtitle extension:
/// `Movie.ru.forced.srt` -> Russian, forced. Returns `None` when the subtitle
/// belongs to a different video.
pub fn sidecar_tags(video_stem: &str, sub_stem: &str, accept_any: bool) -> Option<SidecarTags> {
    let v = video_stem.to_lowercase();
    let s = sub_stem.to_lowercase();
    let (rest, prefixed) = match s.strip_prefix(&v) {
        Some(r) if r.is_empty() || r.starts_with(['.', '-', '_', ' ']) => (r.to_string(), true),
        _ if accept_any => (s.clone(), false),
        _ => return None,
    };
    let mut tags = SidecarTags::default();
    let mut extra: Vec<&str> = Vec::new();
    let toks: Vec<&str> = rest.split(['.', '_', '-', ' ', '(', ')', '[', ']']).filter(|t| !t.is_empty()).collect();
    for (i, tok) in toks.iter().enumerate() {
        // In an unrelated name ("2_English") only trust obvious language tokens.
        let lang_position = prefixed || tok.chars().count() >= 3 || i + 1 == toks.len();
        match *tok {
            "forced" => tags.forced = true,
            "sdh" | "cc" => tags.sdh = true,
            "hi" if tags.lang.is_some() => tags.sdh = true,
            "default" => {}
            t => match lang_code(t) {
                Some(code) if tags.lang.is_none() && lang_position => tags.lang = Some(code.to_string()),
                _ => extra.push(t),
            },
        }
    }
    if prefixed && !extra.is_empty() {
        tags.title = Some(extra.join(" "));
    }
    Some(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movie(raw: &str) -> (String, Option<i32>) {
        let p = parse_movie_name(raw);
        (p.title, p.year)
    }

    #[test]
    fn movie_names() {
        assert_eq!(movie("The.Matrix.1999.1080p.BluRay.x264-SPARKS"), ("The Matrix".into(), Some(1999)));
        assert_eq!(movie("Blade Runner 2049 (2017)"), ("Blade Runner 2049".into(), Some(2017)));
        assert_eq!(movie("Blade.Runner.2049.2017.2160p.UHD.BluRay"), ("Blade Runner 2049".into(), Some(2017)));
        assert_eq!(movie("2012.2009.720p.BluRay"), ("2012".into(), Some(2009)));
        assert_eq!(movie("2001.A.Space.Odyssey.1968.2160p"), ("2001 A Space Odyssey".into(), Some(1968)));
        assert_eq!(movie("1917 (2019)"), ("1917".into(), Some(2019)));
        assert_eq!(movie("2012"), ("2012".into(), None));
        assert_eq!(movie("Солярис.1972.BDRip"), ("Солярис".into(), Some(1972)));
        assert_eq!(movie("Аватар 2 Путь воды (2022) BDRip 1080p"), ("Аватар 2 Путь воды".into(), Some(2022)));
        assert_eq!(movie("Mr. Nobody (2009)"), ("Mr. Nobody".into(), Some(2009)));
        assert_eq!(movie("Amelie"), ("Amelie".into(), None));
        assert_eq!(movie("[YTS] Inception (2010) [1080p]"), ("Inception".into(), Some(2010)));
        assert_eq!(movie("Movie.Title.720p.HDTV.x264"), ("Movie Title".into(), None));
        assert_eq!(movie("Charlotte's Web"), ("Charlotte's Web".into(), None));
        assert_eq!(movie("Heat [1995]"), ("Heat".into(), Some(1995)));
        assert_eq!(movie("Se7en_1995_BDRip"), ("Se7en".into(), Some(1995)));
        assert_eq!(movie("(500) Days of Summer (2009)"), ("(500) Days of Summer".into(), Some(2009)));
        assert_eq!(movie("Avatar ("), ("Avatar".into(), None));
    }

    #[test]
    fn movie_names_in_cyrillic() {
        assert_eq!(movie("Головоломка 2_2024_BDRip-AVC"), ("Головоломка 2".into(), Some(2024)));
        assert_eq!(parse_movie_name("Головоломка 2_2024_BDRip-AVC").rest, "BDRip-AVC");
        assert_eq!(movie("Дюна. Часть вторая (2024) WEB-DLRip"), ("Дюна. Часть вторая".into(), Some(2024)));
        assert_eq!(movie("Брат 2 HDRip"), ("Брат 2".into(), None));
        assert_eq!(movie("Ирония судьбы, или С лёгким паром! (1975)"), ("Ирония судьбы, или С лёгким паром!".into(), Some(1975)));
        // The year the way Russian writes it.
        assert_eq!(movie("Иван Васильевич меняет профессию 1973г HDRip"), ("Иван Васильевич меняет профессию".into(), Some(1973)));
        assert_eq!(parse_movie_name("Иван Васильевич меняет профессию 1973г HDRip").rest, "HDRip");
        // Release tags written before the year are no part of the name; a name that is nothing but such a word stays.
        let p = parse_movie_name("Голодные игры - И вспыхнет пламя 720p (2013)");
        assert_eq!((p.title.as_str(), p.year, p.rest.as_str()), ("Голодные игры - И вспыхнет пламя", Some(2013), "720p"));
        let p = parse_movie_name("Avatar.1080p.BluRay (2009) Extended");
        assert_eq!(
            (p.title.as_str(), p.year, p.rest.as_str(), p.edition.as_deref()),
            ("Avatar", Some(2009), "1080p.BluRay Extended", Some("Extended"))
        );
        assert_eq!(parse_movie_name("UHD (2020)").title, "UHD");
        assert_eq!(movie("Зелёная миля (1999 г.)"), ("Зелёная миля".into(), Some(1999)));
        assert_eq!(movie("Операция Ы 1965 г. DVDRip"), ("Операция Ы".into(), Some(1965)));
        assert_eq!(movie("Москва слезам не верит [1979г]"), ("Москва слезам не верит".into(), Some(1979)));
        assert_eq!(movie("Курьер 1986 год"), ("Курьер".into(), Some(1986)));
        // A word that only starts like "год" is the next word of the name.
        assert_eq!(movie("2012 город 2020"), ("2012 город".into(), Some(2020)));
        // Release tags of Russian trackers end the title when there is no year.
        assert_eq!(movie("Брат_WEB-DLRip"), ("Брат".into(), None));
        assert_eq!(movie("Левиафан.HDTVRip-AVC"), ("Левиафан".into(), None));
        assert_eq!(movie("Сталкер DVD9"), ("Сталкер".into(), None));
        // Taken apart the way macOS stores names: the same letters once read.
        let apart = std::path::PathBuf::from("/m/Те\u{0308}мныи\u{0306} рыцарь (2008).mkv");
        assert_eq!(movie(&stem_of(&apart)), ("Тёмный рыцарь".into(), Some(2008)));
        let cut = parse_movie_name("Терминатор 2 Судный день (1991) Режиссёрская версия BDRip");
        assert_eq!((cut.title.as_str(), cut.edition.as_deref()), ("Терминатор 2 Судный день", Some("Режиссёрская версия")));
    }

    #[test]
    fn numbers_that_keep_films_in_order() {
        assert_eq!(
            order_prefix("04. Голодные игры - Сойка-пересмешница. Часть 2(2015) BDRip"),
            Some((4, "Голодные игры - Сойка-пересмешница. Часть 2(2015) BDRip"))
        );
        assert_eq!(order_prefix("2) Brother (2000)"), Some((2, "Brother (2000)")));
        assert_eq!(order_prefix("03 - Return of the King"), Some((3, "Return of the King")));
        assert_eq!(order_prefix("1.Матрица"), Some((1, "Матрица")));
        for not_one in
            ["2001 A Space Odyssey", "12 Angry Men", "300", "9 рота", "8.5 (1963)", "10.000 лет до н.э.", "1917 (2019)", "Se7en", "21"]
        {
            assert_eq!(order_prefix(not_one), None, "{not_one}");
        }
        // Only a run of them in one folder is a numbering.
        let hunger = [
            "01. Голодные игры (2012)",
            "02. Голодные игры - И вспыхнет пламя (2013)",
            "03. Голодные игры - Сойка-пересмешница. Часть 1 (2014)",
        ];
        assert_eq!(numbering(&hunger), vec![Some(1), Some(2), Some(3)]);
        assert_eq!(numbering(&["1. Mai (2008)", "Heat (1995)", "Ronin (1998)"]), vec![None, None, None], "one numbered name is a title");
        assert_eq!(numbering(&["1. A (2001)", "1. B (2002)"]), vec![None, None], "the same number twice is no order");
        assert_eq!(numbering(&["1. A", "2. B", "Bonus film"]), vec![Some(1), Some(2), None]);
        assert_eq!(numbering(&["1. A", "2. B", "C", "D", "E"]), vec![None; 5]);
        assert_eq!(numbering(&[]), Vec::<Option<u32>>::new());
    }

    #[test]
    fn a_set_of_films_by_its_plain_name() {
        for (theirs, plain) in [
            ("The Hunger Games Collection", "The Hunger Games"),
            ("Голодные игры (Коллекция)", "Голодные игры"),
            ("Назад в будущее - Коллекция", "Назад в будущее"),
            ("Брат (коллекция)", "Брат"),
            ("Коллекция «Брат»", "Брат"),
            ("Голодні ігри (Колекція)", "Голодні ігри"),
            ("Colección Los Juegos del Hambre", "Los Juegos del Hambre"),
            ("Die Tribute von Panem Filmreihe", "Die Tribute von Panem"),
            ("It Collection", "It"),
            ("The Twilight Saga Collection", "The Twilight Saga"),
            // Nothing to take away, or nothing left if it were taken.
            ("Hunger Games - Saga", "Hunger Games - Saga"),
            ("Collection", "Collection"),
            ("The Collection", "The Collection"),
            ("Коллекционер", "Коллекционер"),
            ("  Alien Collection  ", "Alien"),
        ] {
            assert_eq!(set_plain(theirs), plain, "{theirs}");
        }
    }

    #[test]
    fn films_that_make_a_series() {
        let s = |folder: &str, titles: &[&str], numbered: bool| series_name(folder, titles, numbered);
        let hunger = [
            "Голодные игры",
            "Голодные игры - И вспыхнет пламя",
            "Голодные игры - Сойка-пересмешница. Часть 1",
            "Голодные игры - Сойка-пересмешница. Часть 2",
        ];
        assert_eq!(s("The Hunger Games", &hunger, true).as_deref(), Some("Голодные игры"));
        assert_eq!(s("The Hunger Games", &hunger, false).as_deref(), Some("Голодные игры"), "named alike is enough");
        assert_eq!(s("x", &["Брат", "Брат 2"], false).as_deref(), Some("Брат"));
        assert_eq!(s("x", &["Оно", "Оно 2"], false).as_deref(), Some("Оно"));
        assert_eq!(s("x", &["Гарри Поттер и философский камень", "Гарри Поттер и Тайная комната"], false).as_deref(), Some("Гарри Поттер"));
        assert_eq!(s("x", &["Kill Bill: Vol. 1", "Kill Bill: Vol. 2"], false).as_deref(), Some("Kill Bill"));
        assert_eq!(
            s("x", &["The Lord of the Rings: The Fellowship of the Ring", "The Lord of the Rings: The Two Towers"], false).as_deref(),
            Some("The Lord of the Rings")
        );
        assert_eq!(s("x", &["Терминатор", "Терминатор 2: Судный день", "Терминатор 3"], false).as_deref(), Some("Терминатор"));
        assert_eq!(s("x", &["Назад в будущее", "Назад в будущее 2", "Назад в будущее III"], false).as_deref(), Some("Назад в будущее"));
        assert_eq!(s("x", &["Mission: Impossible", "Mission: Impossible 2"], false).as_deref(), Some("Mission: Impossible"));
        assert_eq!(s("x", &["Один дома", "Один дома 2"], false).as_deref(), Some("Один дома"));
        assert_eq!(
            s("x", &["Пираты Карибского моря: На краю света", "Пираты Карибского моря: На странных берегах"], false).as_deref(),
            Some("Пираты Карибского моря")
        );
        assert_eq!(
            s("x", &["Star Wars: Episode IV – A New Hope", "Star Wars: Episode V – The Empire Strikes Back"], false).as_deref(),
            Some("Star Wars")
        );
        // The names TMDB gives the same films: the series is named from them just the same.
        let fetched = ["The Hunger Games", "The Hunger Games: Catching Fire", "The Hunger Games: Mockingjay - Part 1"];
        assert_eq!(s("", &fetched, false).as_deref(), Some("The Hunger Games"));
        // Films that only happen to start alike, or do not at all, are no series…
        assert_eq!(s("x", &["Аватар", "Аватар: Путь воды"], false).as_deref(), Some("Аватар"));
        assert_eq!(s("x", &["Шрек", "Шрек 2", "Шрек Третий", "Шрек навсегда"], false).as_deref(), Some("Шрек"));
        assert_eq!(s("x", &["Человек из стали", "Человек из Ла-Манчи"], false), None);
        assert_eq!(s("x", &["Человек из стали", "Человек из Ла-Манчи", "Человек дождя"], false), None);
        assert_eq!(s("x", &["Шрек Третий", "Шрек навсегда"], false), None, "two films, and neither says what the series is");
        assert_eq!(s("x", &["Die Hard", "Die Hard 2", "Die Hard: With a Vengeance", "Live Free or Die Hard"], false), None);
        assert_eq!(s("Ghibli", &["Princess Mononoke", "Porco Rosso"], false), None);
        assert_eq!(s("x", &["Мой сосед Тоторо", "Мой любимый марсианин"], false), None);
        assert_eq!(s("x", &["The Matrix", "The Godfather"], false), None);
        assert_eq!(s("x", &["Heat"], false), None);
        // …unless someone numbered them: then the folder says what they are.
        assert_eq!(s("Советские комедии", &["Бриллиантовая рука", "Кавказская пленница"], true).as_deref(), Some("Советские комедии"));
        assert_eq!(s("Ghibli", &["Princess Mononoke", "Porco Rosso"], true).as_deref(), Some("Ghibli"));
    }

    #[test]
    fn a_title_given_in_two_alphabets() {
        let both = |raw: &str| {
            let p = parse_movie_name(raw);
            (p.title, p.alt, p.year)
        };
        assert_eq!(
            both("Побег из Шоушенка (The Shawshank Redemption) 1994 BDRip"),
            ("Побег из Шоушенка".into(), Some("The Shawshank Redemption".into()), Some(1994))
        );
        assert_eq!(both("Брат - Brother (1997)"), ("Брат".into(), Some("Brother".into()), Some(1997)));
        assert_eq!(both("Человек-паук - Spider-Man (2002)"), ("Человек-паук".into(), Some("Spider-Man".into()), Some(2002)));
        assert_eq!(both("Amélie (Амели) 2001"), ("Amélie".into(), Some("Амели".into()), Some(2001)));
        assert_eq!(both("Оно (It) 2017"), ("Оно".into(), Some("It".into()), Some(2017)));
        assert_eq!(both("千と千尋の神隠し (Spirited Away) (2001)"), ("千と千尋の神隠し".into(), Some("Spirited Away".into()), Some(2001)));
        // One title with a dash or brackets in it, in one alphabet: left whole.
        assert_eq!(both("Миссия невыполнима - Протокол Фантом (2011)"), ("Миссия невыполнима - Протокол Фантом".into(), None, Some(2011)));
        assert_eq!(both("Birdman (or The Unexpected Virtue of Ignorance) 2014").1, None);
        assert_eq!(both("Мстители (Финал) 2019").1, None);
        // Words about the file are not a second title.
        assert_eq!(both("Матрица (HD) 1999"), ("Матрица (HD)".into(), None, Some(1999)));
        // The cut in brackets is the cut.
        let p = parse_movie_name("Blade Runner (Final Cut) 1982");
        assert_eq!((p.title.as_str(), p.edition.as_deref(), p.alt), ("Blade Runner", Some("Final Cut"), None));
        let p = parse_movie_name("Терминатор 2 (Director's Cut) 1991");
        assert_eq!((p.title.as_str(), p.edition.as_deref(), p.alt), ("Терминатор 2", Some("Director's Cut"), None));
    }

    #[test]
    fn movie_hints_and_editions() {
        let p = parse_movie_name("Blade Runner (1982) {tmdb-78} {edition-Final Cut}");
        assert_eq!((p.title.as_str(), p.year, p.tmdb_id), ("Blade Runner", Some(1982), Some(78)));
        assert_eq!(p.edition.as_deref(), Some("Final Cut"));
        let p = parse_movie_name("Alien (1979) [imdbid-tt0078748]");
        assert_eq!(p.imdb_id.as_deref(), Some("tt0078748"));
        let p = parse_movie_name("Wonder.Woman.1984.2020.IMAX.1080p.WEB-DL");
        assert_eq!((p.title.as_str(), p.year), ("Wonder Woman 1984", Some(2020)));
        assert_eq!(p.edition.as_deref(), Some("IMAX"));
        let p = parse_movie_name("Movie (2010) - 1080p");
        assert_eq!(p.rest, "1080p");
    }

    fn ep(stem: &str) -> (Option<String>, Option<i32>, i32, Option<i32>, Option<String>) {
        let p = parse_episode(stem, true).unwrap_or_else(|| panic!("no match for {stem}"));
        (p.show, p.season, p.episode, p.episode_end, p.title)
    }

    /// The season, the number and the title read from a name that says no show.
    fn ep_loose(stem: &str) -> (Option<i32>, i32, Option<String>) {
        let p = parse_episode(stem, true).unwrap_or_else(|| panic!("no match for {stem}"));
        (p.season, p.episode, p.title)
    }

    #[test]
    fn a_shows_folder_is_named_without_its_season_and_by_its_first_year() {
        let show = |raw: &str| {
            let p = parse_show_name(raw);
            (p.title, p.year)
        };
        // Folders as they are on a real disk.
        assert_eq!(show("Chip.n.Dale 1989 720p"), ("Chip n Dale".into(), Some(1989)));
        assert_eq!(show("Darkwing.Duck.S01.WEB-DL.AAC2.0.H.264-CasStudio"), ("Darkwing Duck".into(), None));
        assert_eq!(show("DuckTales.WEB-DL.AAC2.0.H.264-CasStudio"), ("DuckTales".into(), None));
        assert_eq!(show("Little Mermaid (1992-1994)"), ("Little Mermaid".into(), Some(1992)));
        assert_eq!(show("My Little Pony Make Your Mark 1080p"), ("My Little Pony Make Your Mark".into(), None));
        assert_eq!(show("Смешарики. Новый сезон.2020. WEB-DL 1080p"), ("Смешарики. Новый сезон".into(), Some(2020)));
        assert_eq!(show("Pokemon"), ("Pokemon".into(), None));
        // The years a show ran, however they are written.
        assert_eq!(show("Babylon 5 (1993–1998)"), ("Babylon 5".into(), Some(1993)));
        assert_eq!(show("Доктор Хаус 2004-2012 BDRip"), ("Доктор Хаус".into(), Some(2004)));
        assert_eq!(show("Severance (2022-)"), ("Severance".into(), Some(2022)));
        assert_eq!(show("Кухня (2012 - н.в.)"), ("Кухня".into(), Some(2012)));
        // A season, or several, in whichever words.
        assert_eq!(show("Show Season 2 (2019) 1080p"), ("Show".into(), Some(2019)));
        assert_eq!(show("The Office S01-S09 Complete 720p"), ("The Office".into(), None));
        assert_eq!(show("Mr. Robot S02"), ("Mr. Robot".into(), None));
        assert_eq!(show("Шоу 3 сезон"), ("Шоу".into(), None));
        assert_eq!(show("Шоу. Сезон 1-3. Все серии WEB-DL"), ("Шоу".into(), None));
        assert_eq!(show("Шоу (2-й сезон) 2021"), ("Шоу".into(), Some(2021)));
        // What only looks like one stays: an episode's number, a word, a name that is nothing but a season.
        assert_eq!(show("Show.S01E02.720p").0, "Show S01E02");
        assert_eq!(show("Новый сезон"), ("Новый сезон".into(), None));
        assert_eq!(show("Season 1").0, "Season 1");
        // Words joined by dots in a name that has spaces as well; initials are left alone.
        assert_eq!(parse_movie_name("Dr.Seuss.The.Lorax 2012 BDRip 1080p").title, "Dr Seuss The Lorax");
        assert_eq!(parse_movie_name("L.A. Confidential (1997)").title, "L.A. Confidential");
        assert_eq!(parse_movie_name("Mr. Robot and Mrs. Smith (2005)").title, "Mr. Robot and Mrs. Smith");
    }

    #[test]
    fn a_year_at_the_end_of_a_name_is_no_episode_number() {
        // A folder of short films, each ending in its year.
        assert_eq!(parse_episode("Pixar - Presto - 2008", true), None);
        assert_eq!(ep_loose("18. Pixar - Presto - 2008"), (None, 18, Some("Pixar - Presto - 2008".into())));
        // "-E.2008" is no "E2008" either.
        assert_eq!(ep_loose("16.Pixar.BURN-E.2008"), (None, 16, Some("Pixar BURN-E 2008".into())));
        assert_eq!(
            ep_loose("01.Pixar.The.Adventures.of.Andre.and.Wally.B.1984"),
            (None, 1, Some("Pixar The Adventures of Andre and Wally B 1984".into()))
        );
        // A long-running show's numbers are not years.
        assert_eq!(ep_loose("One Piece - 1054 - Title"), (None, 1054, Some("Title".into())));
        assert_eq!(ep_loose("Show - 12 - Title"), (None, 12, Some("Title".into())));
        // Said in words, a number is an episode whatever it looks like.
        assert_eq!(ep_loose("Episode 2008"), (None, 2008, None));
    }

    #[test]
    fn episodes() {
        assert_eq!(
            ep("Breaking.Bad.S01E02.Cat's.in.the.Bag.1080p.BluRay.x264"),
            (Some("Breaking Bad".into()), Some(1), 2, None, Some("Cat's in the Bag".into()))
        );
        assert_eq!(ep("Show Name - S02E05 - The Title"), (Some("Show Name".into()), Some(2), 5, None, Some("The Title".into())));
        assert_eq!(ep("show.s01e01e02.720p"), (Some("show".into()), Some(1), 1, Some(2), None));
        assert_eq!(ep("Show S01E03-E04 Double"), (Some("Show".into()), Some(1), 3, Some(4), Some("Double".into())));
        assert_eq!(ep("Show.S01E02-720p"), (Some("Show".into()), Some(1), 2, None, None));
        assert_eq!(ep("Show 1x07 Name"), (Some("Show".into()), Some(1), 7, None, Some("Name".into())));
        assert_eq!(ep("S03E10"), (None, Some(3), 10, None, None));
        assert_eq!(ep("Сериал 2 сезон 5 серия"), (Some("Сериал".into()), Some(2), 5, None, None));
        assert_eq!(ep("Во все тяжкие - 1 сезон 1 серия"), (Some("Во все тяжкие".into()), Some(1), 1, None, None));
        assert_eq!(ep("Кухня. Сезон 2. Серия 5"), (Some("Кухня".into()), Some(2), 5, None, None));
        assert_eq!(ep("Кухня. Сезон 2. Серия 5. Новый шеф"), (Some("Кухня".into()), Some(2), 5, None, Some("Новый шеф".into())));
        assert_eq!(
            ep("Чернобыль s01e03 Да разверзнется земля"),
            (Some("Чернобыль".into()), Some(1), 3, None, Some("Да разверзнется земля".into()))
        );
        assert_eq!(ep("СЕЗОН 3 СЕРИЯ 12"), (None, Some(3), 12, None, None));
        assert_eq!(ep("Слуга народу 1 сезон 4 серія"), (Some("Слуга народу".into()), Some(1), 4, None, None));
        assert_eq!(ep("3-я серия"), (None, None, 3, None, None));
        assert_eq!(ep("Серия 8"), (None, None, 8, None, None));
        assert_eq!(ep("Выпуск 15"), (None, None, 15, None, None));
        assert_eq!(ep("01. Скамейка"), (None, None, 1, None, Some("Скамейка".into())));
        // Outside a show's folder only a name that gives season and episode counts.
        assert!(parse_episode("Кухня. Сезон 2. Серия 5", false).is_some());
        assert!(parse_episode("Серия 8", false).is_none());
        assert!(parse_episode("Девятый сезон охоты (2020)", true).is_none());
        assert_eq!(ep("Episode 12 - Finale"), (None, None, 12, None, Some("Finale".into())));
        assert_eq!(ep("04 - Pilot"), (None, None, 4, None, Some("Pilot".into())));
        assert_eq!(ep("7 серия"), (None, None, 7, None, None));
        assert_eq!(ep("Anime Show - 012 - Name"), (None, None, 12, None, Some("Name".into())));
        assert!(parse_episode("Some Movie (2019)", true).is_none());
        assert!(parse_episode("Video 1920x1080 sample", false).is_none());
        assert!(parse_episode("04 - Pilot", false).is_none());
    }

    #[test]
    fn seasons_and_extras() {
        assert_eq!(parse_season_dir("Season 02"), Some(2));
        assert_eq!(parse_season_dir("S1"), Some(1));
        assert_eq!(parse_season_dir("Сезон 3"), Some(3));
        assert_eq!(parse_season_dir("2 сезон"), Some(2));
        assert_eq!(parse_season_dir("1-й сезон"), Some(1));
        assert_eq!(parse_season_dir("3ий Сезон"), Some(3));
        assert_eq!(parse_season_dir("Сезон 1 (2008)"), Some(1));
        assert_eq!(parse_season_dir("Спецвыпуски"), Some(0));
        assert_eq!(parse_season_dir("Сезонные работы"), None);
        assert_eq!(parse_season_dir("Specials"), Some(0));
        assert_eq!(parse_season_dir("Scrubs"), None);
        assert_eq!(extra_type_for_dir("Behind The Scenes"), Some("behindthescenes"));
        assert_eq!(extra_type_for_dir("Trailers"), Some("trailer"));
        assert_eq!(extra_type_for_dir("Season 1"), None);
        assert_eq!(extra_type_for_dir("Трейлеры"), Some("trailer"));
        assert_eq!(extra_type_for_dir("Удалённые сцены"), Some("deleted"));
        assert_eq!(extra_type_for_dir("Бонусы"), Some("other"));
        assert_eq!(music_type_for_dir("Саундтрек"), Some("soundtrack"));
        assert!(is_subs_dir("Субтитры") && is_subs_dir("Subs") && is_subs_dir("Rus Sub") && is_subs_dir("ENG Subs"));
        assert!(!is_subs_dir("Submarine") && !is_subs_dir("Das Boot"));
        assert!(is_sample_dir("Sample") && is_sample_dir("сэмпл") && !is_sample_dir("Sample People"));
        assert_eq!(music_type_for_dir("Theme-Music"), Some("theme"));
        assert_eq!(music_type_for_dir("OST"), Some("soundtrack"));
        assert_eq!(music_type_for_dir("Trailers"), None);
        assert_eq!(track_title("01 - Snow Fight"), "Snow Fight");
        assert_eq!(track_title("02. Circling_Dragons"), "Circling Dragons");
        assert_eq!(track_title("3) Finale"), "Finale");
        assert_eq!(track_title("1984"), "1984");
        assert_eq!(track_title("Main Theme"), "Main Theme");
        assert_eq!(split_extra_suffix("Movie (2010)-trailer"), Some(("Movie (2010)", "trailer")));
        assert_eq!(split_extra_suffix("Movie.trailer"), Some(("Movie", "trailer")));
        assert_eq!(split_extra_suffix("Making of-featurette"), Some(("Making of", "featurette")));
        assert_eq!(split_extra_suffix("The Short"), None);
        assert_eq!(split_extra_suffix("trailer"), None);
        assert!(is_sample("movie-sample"));
        assert!(!is_sample("Sample People (2000)"));
    }

    #[test]
    fn artwork() {
        assert_eq!(classify_image("poster", None, true), Some("poster"));
        assert_eq!(classify_image("fanart", None, true), Some("backdrop"));
        assert_eq!(classify_image("backdrop2", None, true), Some("backdrop"));
        assert_eq!(classify_image("clearlogo", None, true), Some("logo"));
        assert_eq!(classify_image("the matrix (1999)-fanart", Some("the matrix (1999)"), false), Some("backdrop"));
        assert_eq!(classify_image("the matrix (1999)", Some("the matrix (1999)"), false), Some("poster"));
        assert_eq!(classify_image("poster", Some("other"), false), None);
        assert_eq!(classify_image("holiday", None, true), None);
        assert_eq!(classify_season_art("season01-poster"), Some((1, "poster")));
        assert_eq!(classify_season_art("season-specials-poster"), Some((0, "poster")));
        assert_eq!(classify_season_art("season2"), Some((2, "poster")));
    }

    #[test]
    fn subtitles_and_languages() {
        assert_eq!(lang_code("rus"), Some("ru"));
        assert_eq!(lang_code("English"), Some("en"));
        assert_eq!(lang_code("pt-BR"), Some("pt"));
        assert_eq!(lang_label("ger"), "German");
        assert_eq!(lang_label("xx"), "XX");
        let t = sidecar_tags("Movie (2010)", "Movie (2010).ru.forced", false).unwrap();
        assert_eq!((t.lang.as_deref(), t.forced), (Some("ru"), true));
        let t = sidecar_tags("Movie", "Movie.en.hi", false).unwrap();
        assert_eq!((t.lang.as_deref(), t.sdh), (Some("en"), true));
        let t = sidecar_tags("Movie", "Movie", false).unwrap();
        assert_eq!(t, SidecarTags::default());
        assert!(sidecar_tags("Movie", "Other.en", false).is_none());
        assert!(sidecar_tags("Movie", "Movie2.en", false).is_none());
        assert!(sidecar_tags("Movie", "Other.en", true).is_some());
    }
}
