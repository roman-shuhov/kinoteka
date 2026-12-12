//! Which language a title's details are fetched in.
//!
//! Settings hold either one language for everything, or "auto": each title
//! then gets the language it is named in, as far as the letters of the name
//! can tell. A film whose file is called "Головоломка 2" gets its Russian
//! title, description and poster; one called "Inside Out 2" its English ones.

use crate::scan::names::{is_video_ext, lang_label, parse_movie_name, ParsedName, LANGS};

/// The setting that lets each title decide.
pub const AUTO: &str = "auto";
/// What "auto" falls back on when a name is in Latin letters, which say nothing.
pub const FALLBACK: &str = "en-US";

/// Languages that are not written in Latin letters, among those TMDB has.
const NOT_LATIN: &[&str] = &[
    "ru", "uk", "be", "bg", "sr", "mk", "kk", "ky", "mn", "tg", "el", "hy", "he", "ar", "fa", "ur", "hi", "bn", "ta", "te", "th", "ka",
    "ko", "ja", "zh", "cn",
];

/// Whether `text` could be in the language `tag` names, going by its
/// letters alone: Latin letters for a language written in them, other letters
/// for one that is not. TMDB answers in English where nobody has translated
/// a name; this tells such a name from a translated one.
pub fn written_like(tag: &str, text: &str) -> bool {
    let code = tag.split(['-', '_']).next().unwrap_or(tag).to_lowercase();
    of_script(text).is_some() == NOT_LATIN.contains(&code.as_str())
}

/// The language a piece of text is written in, as far as its letters tell:
/// "ru" for Cyrillic (unless letters that only Ukrainian, Belarusian, Serbian,
/// Macedonian or Kazakh have say otherwise), "ja" for kana, and so on. Latin
/// letters could be any of a hundred languages, so they give `None`.
pub fn of_script(text: &str) -> Option<&'static str> {
    #[derive(Clone, Copy, PartialEq)]
    enum Script {
        Cyrillic,
        Greek,
        Armenian,
        Hebrew,
        Arabic,
        Devanagari,
        Thai,
        Georgian,
        Hangul,
        Kana,
        Han,
    }
    use Script::*;
    let script = |c: char| -> Option<Script> {
        Some(match c as u32 {
            0x0400..=0x052F => Cyrillic,
            0x0370..=0x03FF | 0x1F00..=0x1FFF => Greek,
            0x0531..=0x058F => Armenian,
            0x05D0..=0x05EA => Hebrew,
            0x0620..=0x064A | 0x066E..=0x06D3 | 0x0750..=0x077F => Arabic,
            0x0904..=0x0939 | 0x0958..=0x0961 => Devanagari,
            0x0E01..=0x0E2E => Thai,
            0x10A0..=0x10FF => Georgian,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Hangul,
            0x3041..=0x3096 | 0x30A1..=0x30FA => Kana,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF => Han,
            _ => return None,
        })
    };
    let mut counts: Vec<(Script, usize)> = Vec::new();
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        if let Some(s) = script(c) {
            match counts.iter_mut().find(|(k, _)| *k == s) {
                Some((_, n)) => *n += 1,
                None => counts.push((s, 1)),
            }
        }
    }
    let count = |s: Script| counts.iter().find(|(k, _)| *k == s).map(|(_, n)| *n).unwrap_or(0);
    // One stray letter is a typing accident (a Cyrillic "С" in "Сasablanca"), not a language.
    let (most, n) = counts.iter().copied().max_by_key(|(_, n)| *n)?;
    if n < 2 {
        return None;
    }
    let lower = text.to_lowercase();
    let has = |letters: &str| lower.chars().any(|c| letters.contains(c));
    Some(match most {
        Cyrillic => {
            if has("ѓќѕ") {
                "mk"
            } else if has("ђћљњџј") {
                "sr"
            } else if has("әғқұһ") {
                "kk"
            } else if has("ў") {
                "be"
            } else if has("ґєї") {
                "uk"
            } else if has("і") {
                // Ukrainian and Belarusian both write "і". Ukrainian also writes "и", which
                // Belarusian never does; Belarusian writes "ы", "э", "ё", and "дз" and "ць" all the time.
                if !has("и") && (has("ыэё") || lower.contains("дз") || lower.contains("ць")) {
                    "be"
                } else {
                    "uk"
                }
            } else {
                "ru"
            }
        }
        Greek => "el",
        Armenian => "hy",
        Hebrew => "he",
        Arabic => {
            if has("پچژگ") {
                "fa"
            } else {
                "ar"
            }
        }
        Devanagari => "hi",
        Thai => "th",
        Georgian => "ka",
        Hangul => "ko",
        // Japanese is written with Chinese characters too; its own syllables give it away.
        Kana => "ja",
        Han if count(Kana) > 0 => "ja",
        Han => "zh",
    })
}

/// The tag TMDB knows a language by: "ru" becomes "ru-RU". A full tag is kept as it is.
pub fn tmdb_tag(language: &str) -> String {
    let language = language.trim();
    if let Some((code, region)) = language.split_once(['-', '_']) {
        return format!("{}-{}", code.to_lowercase(), region.to_uppercase());
    }
    let code = language.to_lowercase();
    let region = match code.as_str() {
        "en" => "US",
        "uk" => "UA",
        "be" => "BY",
        "cs" => "CZ",
        "da" => "DK",
        "el" => "GR",
        "he" => "IL",
        "ja" => "JP",
        "ko" => "KR",
        "zh" => "CN",
        "sv" => "SE",
        "et" => "EE",
        "sl" => "SI",
        "sr" => "RS",
        "hi" => "IN",
        "fa" => "IR",
        "ar" => "SA",
        "ka" => "GE",
        "hy" => "AM",
        "kk" => "KZ",
        "vi" => "VN",
        "pt" => "PT",
        _ => return format!("{code}-{}", code.to_uppercase()),
    };
    format!("{code}-{region}")
}

/// "ru-RU" as people call it: "Russian". Two kinds of one language are told apart: "Portuguese (Brazil)".
pub fn name(tag: &str) -> String {
    let (code, region) = tag.split_once('-').unwrap_or((tag, ""));
    let label = lang_label(code);
    match (code, region) {
        ("pt", "BR") => format!("{label} (Brazil)"),
        ("zh", "TW") => format!("{label} (Taiwan)"),
        ("zh", "HK") => format!("{label} (Hong Kong)"),
        ("es", "MX") => format!("{label} (Mexico)"),
        ("fr", "CA") => format!("{label} (Canada)"),
        ("en", "GB") => format!("{label} (United Kingdom)"),
        _ => label,
    }
}

/// The languages Settings offers, by name. Any other tag can still be set through the API.
pub fn choices() -> Vec<(String, String)> {
    let mut list: Vec<(String, String)> =
        LANGS.iter().filter(|(code, _, _)| *code != "la").map(|(code, _, _)| tmdb_tag(code)).map(|t| (name(&t), t)).collect();
    for extra in ["pt-BR", "zh-TW", "es-MX", "fr-CA", "en-GB"] {
        list.push((name(extra), extra.to_string()));
    }
    list.sort();
    list.into_iter().map(|(name, tag)| (tag, name)).collect()
}

/// What the language setting may hold: "auto", or a tag such as "ru" or "ru-RU".
/// Returns it the way it is stored.
pub fn setting(value: &str) -> Option<String> {
    let v = value.trim();
    if v.is_empty() || v.eq_ignore_ascii_case(AUTO) {
        return Some(AUTO.to_string());
    }
    let (code, region) = v.split_once(['-', '_']).unwrap_or((v, ""));
    let letters = |s: &str, n: std::ops::RangeInclusive<usize>| n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic());
    (letters(code, 2..=3) && (region.is_empty() || letters(region, 2..=2))).then(|| tmdb_tag(v))
}

/// What Settings hold for the language, read back the way it is stored: "auto" or a tag.
pub fn stored(db: &crate::db::Db) -> String {
    setting(&db.setting_or("tmdb.language", AUTO)).unwrap_or_else(|| AUTO.to_string())
}

/// The choices for a client to offer: `[{"tag": "ru-RU", "name": "Russian"}, …]`, with `also` among them.
pub fn choices_json(also: &str) -> Vec<serde_json::Value> {
    let mut list = choices();
    if also != AUTO && !list.iter().any(|(tag, _)| tag == also) {
        list.push((also.to_string(), name(also)));
    }
    list.iter().map(|(tag, name)| serde_json::json!({ "tag": tag, "name": name })).collect()
}

/// The language chosen for one title, and whether its name decided it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub tag: String,
    pub auto: bool,
}

impl Pick {
    /// The two-letter code: "ru".
    pub fn code(&self) -> &str {
        self.tag.split('-').next().unwrap_or("en")
    }
}

/// The name a title has on disk, read the way the scanner reads it: the
/// folder or file its library entry stands for, without what follows the year.
pub fn parsed_name_on_disk(path: &str) -> ParsedName {
    // An episode or season is `…/Show#S1E2`; the show's folder is what is named.
    let path = path.split('#').next().unwrap_or(path);
    let last = crate::util::nfc(path.trim_end_matches('/').rsplit('/').next().unwrap_or(""));
    let stem = match last.rsplit_once('.') {
        Some((stem, ext)) if is_video_ext(&ext.to_lowercase()) => stem,
        _ => last.as_str(),
    };
    parse_movie_name(stem)
}

fn name_on_disk(path: &str) -> String {
    let parsed = parsed_name_on_disk(path);
    format!("{} {}", parsed.title, parsed.alt.unwrap_or_default())
}

/// The language for one title's details. `setting` is what Settings hold;
/// with "auto" the name on disk decides, then the title the library shows
/// (which a person may have typed in another language), then English.
pub fn for_title(setting: &str, path: &str, title: &str) -> Pick {
    match self::setting(setting) {
        Some(tag) if tag != AUTO => Pick { tag, auto: false },
        _ => {
            let code = of_script(&name_on_disk(path)).or_else(|| of_script(title));
            Pick { tag: code.map(tmdb_tag).unwrap_or_else(|| FALLBACK.to_string()), auto: true }
        }
    }
}

/// A language asked for by hand for one fetch ("ru", "ru-RU"); never "auto".
pub fn asked(value: &str) -> Option<Pick> {
    setting(value).filter(|t| t != AUTO).map(|tag| Pick { tag, auto: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_tell_the_language() {
        assert_eq!(of_script("Головоломка 2"), Some("ru"));
        assert_eq!(of_script("Брат"), Some("ru"));
        assert_eq!(of_script("Тіні забутих предків"), Some("uk"));
        assert_eq!(of_script("Їжак"), Some("uk"));
        assert_eq!(of_script("Вій"), Some("uk"));
        assert_eq!(of_script("Кіборги"), Some("uk"));
        assert_eq!(of_script("Людзі на балоце"), Some("be"));
        assert_eq!(of_script("Дзікае паляванне караля Стаха"), Some("be"));
        assert_eq!(of_script("Белыя росы"), Some("ru"), "nothing in it that Russian does not write as well");
        assert_eq!(of_script("У тумане ў лесе"), Some("be"));
        assert_eq!(of_script("Лепа села лепо горе"), Some("ru"), "Serbian without its own letters cannot be told apart");
        assert_eq!(of_script("Ко то тамо пева њ"), Some("sr"));
        assert_eq!(of_script("Қыз Жібек"), Some("kk"));
        assert_eq!(of_script("千と千尋の神隠し"), Some("ja"));
        assert_eq!(of_script("霸王别姬"), Some("zh"));
        assert_eq!(of_script("기생충"), Some("ko"));
        assert_eq!(of_script("Η Στρέλλα"), Some("el"));
        assert_eq!(of_script("جدایی نادر از سیمین"), Some("ar"));
        assert_eq!(of_script("گاو و چریکه"), Some("fa"));
        assert_eq!(of_script("Inside Out 2"), None);
        assert_eq!(of_script("Amélie"), None);
        assert_eq!(of_script("2001"), None);
        assert_eq!(of_script(""), None);
        // A film named in both: the letters that are not Latin are the ones that tell.
        assert_eq!(of_script("Побег из Шоушенка The Shawshank Redemption"), Some("ru"));
        // One look-alike letter typed by accident is not a language.
        assert_eq!(of_script("Сasablanca"), None);
    }

    #[test]
    fn tags_and_names() {
        assert_eq!(tmdb_tag("ru"), "ru-RU");
        assert_eq!(tmdb_tag("uk"), "uk-UA");
        assert_eq!(tmdb_tag("be"), "be-BY");
        assert_eq!(tmdb_tag("en"), "en-US");
        assert_eq!(tmdb_tag("pt-br"), "pt-BR");
        assert_eq!(tmdb_tag("de"), "de-DE");
        assert_eq!(name("ru-RU"), "Russian");
        assert_eq!(name("pt-BR"), "Portuguese (Brazil)");
        assert_eq!(name("xx-XX"), "XX");
        let all = choices();
        assert!(all.contains(&("ru-RU".to_string(), "Russian".to_string())) && all.contains(&("en-US".to_string(), "English".to_string())));
        assert!(all.windows(2).all(|w| w[0].1 <= w[1].1), "in the order of their names");
        assert!(all.iter().all(|(tag, _)| setting(tag).as_deref() == Some(tag.as_str())), "every choice can be saved as it is");
    }

    #[test]
    fn what_the_setting_may_hold() {
        assert_eq!(setting("auto").as_deref(), Some("auto"));
        assert_eq!(setting("").as_deref(), Some("auto"));
        assert_eq!(setting(" Auto ").as_deref(), Some("auto"));
        assert_eq!(setting("ru").as_deref(), Some("ru-RU"));
        assert_eq!(setting("ru-RU").as_deref(), Some("ru-RU"));
        assert_eq!(setting("pt_br").as_deref(), Some("pt-BR"));
        assert_eq!(setting("russian"), None);
        assert_eq!(setting("ru-RUS"), None);
        assert_eq!(setting("r"), None);
        assert_eq!(setting("ru&region=x"), None);
        assert_eq!(asked("auto"), None);
        assert_eq!(asked("en"), Some(Pick { tag: "en-US".into(), auto: false }));
    }

    #[test]
    fn each_title_gets_the_language_of_its_name() {
        let ru = Pick { tag: "ru-RU".into(), auto: true };
        let en = Pick { tag: "en-US".into(), auto: true };
        assert_eq!(for_title("auto", "/media/video/Головоломка 2_2024_BDRip-AVC.mkv", "Головоломка 2"), ru);
        // The name on disk still decides after an earlier fetch gave the title in English.
        assert_eq!(for_title("auto", "/media/video/Головоломка 2_2024_BDRip-AVC.mkv", "Inside Out 2"), ru);
        // Tags in another language are not the name: this file is named in English.
        assert_eq!(for_title("auto", "/media/video/Inside.Out.2.2024.BDRip.Дубляж.mkv", "Inside Out 2"), en);
        // …unless someone gave it a title in their own language by hand.
        assert_eq!(for_title("auto", "/media/video/Inside.Out.2.2024.BDRip.mkv", "Головоломка 2"), ru);
        assert_eq!(for_title("auto", "/media/video/Побег из Шоушенка (The Shawshank Redemption) 1994/film.mkv", "x"), en);
        assert_eq!(for_title("auto", "/media/video/Побег из Шоушенка (The Shawshank Redemption) 1994", "x"), ru);
        assert_eq!(for_title("auto", "/media/shows/Во все тяжкие", "Во все тяжкие"), ru);
        assert_eq!(for_title("", "/media/shows/Breaking Bad", "Breaking Bad"), en);
        assert_eq!(for_title("auto", "/media/shows/Тіні забутих предків (1964)", ""), Pick { tag: "uk-UA".into(), auto: true });
        // One language for everything, when Settings say so.
        assert_eq!(for_title("ru-RU", "/media/video/Heat (1995).mkv", "Heat"), Pick { tag: "ru-RU".into(), auto: false });
        assert_eq!(for_title("en-US", "/media/video/Брат (1997).mkv", "Брат"), Pick { tag: "en-US".into(), auto: false });
        assert_eq!(ru.code(), "ru");
    }
}
