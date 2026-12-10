//! Turning file and folder names into titles, years, episode numbers and
//! asset roles. Everything here is pure string work so it can be unit-tested.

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
pub fn stem_of(path: &Path) -> String {
    path.file_stem().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()
}
pub fn name_of(path: &Path) -> String {
    path.file_name().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()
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
static BRACKET_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\s*((?:19|20)\d{2})\s*\]").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}").unwrap());
static PAREN_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(\s*((?:19|20)\d{2})\s*\)").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b((?:19|20)\d{2})\b").unwrap());
static STRONG_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(2160p|1080[pi]|720p|576p|480p|uhd|blu-?ray|bdrip|brrip|bdremux|remux|web-?dl|webrip|hdtv|hdrip|dvdrip|x26[45]|h ?26[45]|hevc|xvid|divx)\b",
    )
    .unwrap()
});
static EDITION_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(director'?s cut|extended(?: cut| edition)?|unrated|theatrical(?: cut)?|final cut|remastered|special edition|ultimate edition|imax|criterion)\b",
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
}

/// Release-style names use dots or underscores instead of spaces.
fn despace(s: &str) -> String {
    let s = s.replace('_', " ");
    let dots = s.matches('.').count();
    let spaces = s.matches(' ').count();
    if dots > spaces {
        s.replace('.', " ")
    } else {
        s
    }
}

fn tidy(s: &str) -> String {
    let s = BRACKETS.replace_all(s, " ");
    let s = s.replace("()", " ");
    let s = SPACES.replace_all(&s, " ");
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.' | '(' | ')' | ',' | '[')).to_string()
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
            .map(|c| (c.get(1).unwrap().start(), c.get(1).unwrap().end(), c[1].parse().unwrap()));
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
                (before, s[end..].to_string())
            }
        }
        None => (tidy(&s[..tag_pos]), s[tag_pos..].to_string()),
    };
    out.title = if title.is_empty() { tidy(&s) } else { title };
    if out.title.is_empty() {
        out.title = raw.trim().to_string();
    }
    if out.edition.is_none() {
        out.edition = EDITION_WORDS.find(&rest).map(|m| m.as_str().to_string());
    }
    out.rest = tidy(&rest);
    out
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
static RU_SEASON_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d{1,2})[ ._-]*сезон[ ._-]*(\d{1,3})[ ._-]*сери").unwrap());
static EP_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-zа-я0-9])(?:episode|эпизод|серия|ep|e)[ ._-]{0,2}(\d{1,4})(?:[^0-9]|$)").unwrap());
static RU_EP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[^0-9])(\d{1,3})[ ._-]*сери").unwrap());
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
    if !loose {
        return None;
    }
    for (re, has_title) in [(&*EP_WORD, true), (&*RU_EP, false), (&*DASH_NUM, true), (&*LEADING_NUM, true)] {
        if let Some(c) = re.captures(stem) {
            let m = c.get(1).unwrap();
            let episode: i32 = m.as_str().parse().ok()?;
            let title = if has_title { episode_title(&stem[m.end()..]) } else { None };
            return Some(ParsedEpisode { show: None, show_year: None, season: None, episode, episode_end: None, title });
        }
    }
    None
}

static SEASON_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:season|series|сезон|staffel|saison|temporada|stagione|s)[ ._-]*(\d{1,4})\b").unwrap());
static SEASON_DIR_RU: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(\d{1,3})[ ._-]*(?:сезон|season)\b").unwrap());

/// `Season 02`, `S2`, `Сезон 1`, `2 сезон`, `Specials` (season 0).
pub fn parse_season_dir(name: &str) -> Option<i32> {
    let n = name.trim();
    if let Some(c) = SEASON_DIR.captures(n).or_else(|| SEASON_DIR_RU.captures(n)) {
        return c[1].parse().ok();
    }
    match n.to_lowercase().as_str() {
        "specials" | "special" | "спешлы" | "спецвыпуски" => Some(0),
        _ => None,
    }
}

/// Extras folders as used by Plex, Jellyfin and Kodi.
pub fn extra_type_for_dir(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_lowercase().as_str() {
        "trailers" | "trailer" => "trailer",
        "behind the scenes" | "behindthescenes" | "making of" => "behindthescenes",
        "deleted scenes" | "deleted" => "deleted",
        "featurettes" | "featurette" => "featurette",
        "interviews" | "interview" => "interview",
        "scenes" | "scene" => "scene",
        "shorts" | "short" => "short",
        "clips" | "clip" => "clip",
        "extras" | "extra" | "other" | "bonus" | "bonus features" => "other",
        _ => return None,
    })
}

/// Music folders next to a movie or show: `theme-music` as Jellyfin has it,
/// and the usual names for a soundtrack.
pub fn music_type_for_dir(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_lowercase().as_str() {
        "theme-music" | "theme music" | "themes" => "theme",
        "soundtrack" | "soundtracks" | "ost" | "music" | "score" => "soundtrack",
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

const LANGS: &[(&str, &[&str], &str)] = &[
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
        assert_eq!(parse_season_dir("Specials"), Some(0));
        assert_eq!(parse_season_dir("Scrubs"), None);
        assert_eq!(extra_type_for_dir("Behind The Scenes"), Some("behindthescenes"));
        assert_eq!(extra_type_for_dir("Trailers"), Some("trailer"));
        assert_eq!(extra_type_for_dir("Season 1"), None);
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
