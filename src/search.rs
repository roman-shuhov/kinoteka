//! What the search box understands. Plain words are looked for everywhere about a title: its names, the year, the
//! people in it, the description, a genre, a studio, a collection. A word with a field in front of it looks in one
//! place only: `director:nolan`, `actor:"Tom Hanks"`, `genre:animation`, `year:1990s`, `rating:8+`. The field may be
//! written in English or Russian (`режиссёр:`), and may start with `@`, as the box's picker puts it.

use rusqlite::types::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Director,
    Actor,
    Writer,
    Person,
    Genre,
    Studio,
    Year,
    Collection,
    Rating,
    Title,
    Is,
}

impl Field {
    /// The fields the picker offers, in its order.
    pub const OFFERED: [Field; 9] = [
        Field::Director,
        Field::Actor,
        Field::Genre,
        Field::Studio,
        Field::Year,
        Field::Collection,
        Field::Writer,
        Field::Rating,
        Field::Is,
    ];

    /// The name a search is written with.
    pub fn key(self) -> &'static str {
        match self {
            Field::Director => "director",
            Field::Actor => "actor",
            Field::Writer => "writer",
            Field::Person => "person",
            Field::Genre => "genre",
            Field::Studio => "studio",
            Field::Year => "year",
            Field::Collection => "collection",
            Field::Rating => "rating",
            Field::Title => "title",
            Field::Is => "is",
        }
    }

    /// A field by any of its names, in English or Russian; `None` for anything else ("http", "10").
    pub fn named(name: &str) -> Option<Field> {
        let name = crate::util::search_key(&[Some(name.trim().trim_start_matches('@'))]);
        NAMES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }
}

const NAMES: &[(&str, Field)] = &[
    ("director", Field::Director),
    ("directors", Field::Director),
    ("directed", Field::Director),
    ("dir", Field::Director),
    ("режиссер", Field::Director),
    ("режиссеры", Field::Director),
    ("реж", Field::Director),
    ("actor", Field::Actor),
    ("actors", Field::Actor),
    ("actress", Field::Actor),
    ("cast", Field::Actor),
    ("star", Field::Actor),
    ("stars", Field::Actor),
    ("актер", Field::Actor),
    ("актеры", Field::Actor),
    ("актриса", Field::Actor),
    ("роль", Field::Actor),
    ("writer", Field::Writer),
    ("writers", Field::Writer),
    ("written", Field::Writer),
    ("сценарист", Field::Writer),
    ("сценаристы", Field::Writer),
    ("сценарий", Field::Writer),
    ("person", Field::Person),
    ("people", Field::Person),
    ("кто", Field::Person),
    ("genre", Field::Genre),
    ("genres", Field::Genre),
    ("жанр", Field::Genre),
    ("жанры", Field::Genre),
    ("studio", Field::Studio),
    ("studios", Field::Studio),
    ("company", Field::Studio),
    ("network", Field::Studio),
    ("студия", Field::Studio),
    ("компания", Field::Studio),
    ("канал", Field::Studio),
    ("year", Field::Year),
    ("years", Field::Year),
    ("decade", Field::Year),
    ("год", Field::Year),
    ("годы", Field::Year),
    ("collection", Field::Collection),
    ("series", Field::Collection),
    ("set", Field::Collection),
    ("franchise", Field::Collection),
    ("коллекция", Field::Collection),
    ("серия", Field::Collection),
    ("цикл", Field::Collection),
    ("франшиза", Field::Collection),
    ("rating", Field::Rating),
    ("rated", Field::Rating),
    ("score", Field::Rating),
    ("рейтинг", Field::Rating),
    ("оценка", Field::Rating),
    ("title", Field::Title),
    ("name", Field::Title),
    ("название", Field::Title),
    ("is", Field::Is),
    ("status", Field::Is),
    ("статус", Field::Is),
];

/// A search taken apart: words to find anywhere, and values to find in one field each. Words and values are in the
/// shape search keys have (lower case, no accents, "ё" as "е"); a quoted phrase is one word.
#[derive(Debug, Default, PartialEq)]
pub struct Search {
    pub words: Vec<String>,
    pub fields: Vec<(Field, String)>,
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '«' | '»' | '“' | '”' | '„')
}

/// Splits the text at spaces outside quotes. Each piece comes with the place its first quote stood, if it had one.
fn pieces(text: &str) -> Vec<(String, Option<usize>)> {
    let mut out = Vec::new();
    let (mut piece, mut quoted_at, mut quoting) = (String::new(), None, false);
    for c in text.chars() {
        if is_quote(c) {
            quoting = !quoting;
            quoted_at.get_or_insert(piece.len());
        } else if c.is_whitespace() && !quoting {
            if !piece.is_empty() || quoted_at.is_some() {
                out.push((std::mem::take(&mut piece), quoted_at.take()));
            }
        } else {
            piece.push(c);
        }
    }
    if !piece.is_empty() || quoted_at.is_some() {
        out.push((piece, quoted_at));
    }
    out
}

fn fold(text: &str) -> String {
    crate::util::search_key(&[Some(text.trim())]).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse(text: &str) -> Search {
    let mut out = Search::default();
    // A field whose value is the next piece: "director: nolan", "@director nolan".
    let mut waiting: Option<Field> = None;
    for (piece, quoted_at) in pieces(text) {
        // "field:value": the colon has to come before any quote, so a colon inside a quoted phrase is just a colon.
        let colon = piece.find(':').filter(|&n| quoted_at.is_none_or(|q| n < q));
        let named = match colon {
            Some(n) => Field::named(&piece[..n]).map(|f| (f, piece[n + 1..].to_string())),
            None if piece.starts_with('@') && quoted_at.is_none() => Field::named(&piece).map(|f| (f, String::new())),
            None => None,
        };
        match named {
            Some((field, value)) => {
                let value = fold(&value);
                if value.is_empty() {
                    waiting = Some(field);
                } else {
                    out.fields.push((field, value));
                    waiting = None;
                }
            }
            None => {
                // "@" begins a field; one that is not a field is the word after it.
                let value = fold(piece.strip_prefix('@').filter(|_| quoted_at.is_none()).unwrap_or(&piece));
                if value.is_empty() {
                    continue;
                }
                match waiting.take() {
                    Some(field) => out.fields.push((field, value)),
                    // A quoted phrase is found as it stands; other words each on their own.
                    None if quoted_at.is_some() => out.words.push(value),
                    None => out.words.extend(value.split_whitespace().map(str::to_string)),
                }
            }
        }
    }
    out
}

fn like(value: &str) -> Value {
    Value::from(format!("%{}%", value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
}

/// The first and last year a value like `1994`, `1990s`, `90-е`, `1990-1999`, `2000+`, `>2000` or `<1990` stands for.
pub fn years(value: &str) -> Option<(Option<i64>, Option<i64>)> {
    let v: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let number = |s: &str| -> Option<i64> { (s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten() };
    if let Some(y) = number(&v) {
        return Some((Some(y), Some(y)));
    }
    for sep in ["..", "-", "–", "—"] {
        if let Some((a, b)) = v.split_once(sep) {
            if let (Some(a), Some(b)) = (number(a), number(b)) {
                return Some((Some(a.min(b)), Some(a.max(b))));
            }
        }
    }
    if let Some(rest) = v.strip_prefix(">=").or_else(|| v.strip_prefix('≥')).or_else(|| v.strip_prefix('>')) {
        let y = number(rest)?;
        return Some((Some(if v.starts_with(">=") || v.starts_with('≥') { y } else { y + 1 }), None));
    }
    if let Some(y) = v.strip_suffix('+').and_then(number) {
        return Some((Some(y), None));
    }
    if let Some(rest) = v.strip_prefix("<=").or_else(|| v.strip_prefix('≤')).or_else(|| v.strip_prefix('<')) {
        let y = number(rest)?;
        return Some((None, Some(if v.starts_with("<=") || v.starts_with('≤') { y } else { y - 1 })));
    }
    // A decade: 1990s, 1990-е, 90s, 90-е, 90е.
    let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
    let tail = &v[digits.len()..];
    if !digits.is_empty() && matches!(tail, "s" | "'s" | "-e" | "-е" | "е" | "e" | "x" | "-x" | "х" | "-х" | "-ые" | "ые" | "-ых" | "ых")
    {
        let start = match digits.len() {
            4 => digits.parse::<i64>().ok()?,
            2 => {
                let d: i64 = digits.parse().ok()?;
                let this_year = 1970 + crate::util::now() / 31_557_600;
                if 2000 + d <= this_year {
                    2000 + d
                } else {
                    1900 + d
                }
            }
            _ => return None,
        };
        let start = start - start % 10;
        return Some((Some(start), Some(start + 9)));
    }
    None
}

/// The least (and most) rating a value like `7`, `7+`, `>=7.5` or `<5` asks for.
pub fn ratings(value: &str) -> Option<(Option<f64>, Option<f64>)> {
    let v: String = value.chars().filter(|c| !c.is_whitespace()).collect::<String>().replace(',', ".");
    let number = |s: &str| s.parse::<f64>().ok().filter(|n| (0.0..=10.0).contains(n));
    if let Some(rest) = v.strip_prefix("<=").or_else(|| v.strip_prefix('≤')).or_else(|| v.strip_prefix('<')) {
        return Some((None, Some(number(rest)?)));
    }
    let rest = v.strip_prefix(">=").or_else(|| v.strip_prefix('≥')).or_else(|| v.strip_prefix('>')).unwrap_or(&v);
    Some((Some(number(rest.strip_suffix('+').unwrap_or(rest))?), None))
}

/// What `is:` asks for: `unwatched`, `watched` or `started`.
pub fn state(value: &str) -> Option<&'static str> {
    let v = value.replace([' ', '-', '_'], "");
    match v.as_str() {
        "unwatched"
        | "unplayed"
        | "new"
        | "unseen"
        | "notwatched"
        | "непросмотрено"
        | "непросмотренные"
        | "непросмотренный"
        | "несмотрел"
        | "новое"
        | "новые" => Some("unwatched"),
        "watched" | "played" | "seen" | "просмотрено" | "просмотренные" | "просмотренный" | "смотрел" => {
            Some("watched")
        }
        "started" | "inprogress" | "progress" | "resume" | "начато" | "начатые" | "начатый" | "недосмотрено" => {
            Some("started")
        }
        _ => None,
    }
}

/// The conditions a search puts on titles: `i` is the title, `p` its play state, as in `model::ITEM_FROM`. Every word
/// and every field has to match. A field value that cannot mean anything (`year:soon`) matches nothing.
pub fn conditions(search: &Search) -> (Vec<String>, Vec<Value>) {
    let mut wh: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    let person = |role: Option<&str>| match role {
        Some(role) => format!(
            "i.id IN (SELECT cr.item_id FROM credits cr JOIN people pe ON pe.id=cr.person_id
               WHERE cr.role='{role}' AND kt_fold(pe.name) LIKE ? ESCAPE '\\')"
        ),
        None => {
            "i.id IN (SELECT cr.item_id FROM credits cr JOIN people pe ON pe.id=cr.person_id WHERE kt_fold(pe.name) LIKE ? ESCAPE '\\')"
                .to_string()
        }
    };
    let studio =
        "(kt_fold(i.studio) LIKE ? ESCAPE '\\' OR i.id IN (SELECT co.item_id FROM companies co WHERE kt_fold(co.name) LIKE ? ESCAPE '\\'))";
    let genre = "i.id IN (SELECT g.item_id FROM genres g WHERE kt_fold(g.name) LIKE ? ESCAPE '\\')";
    let collection = "i.id IN (SELECT ci.item_id FROM collection_items ci JOIN collections co ON co.id=ci.collection_id
                        WHERE kt_fold(co.name) LIKE ? ESCAPE '\\')";
    for word in &search.words {
        // One box for everything: each word has to turn up somewhere about the title.
        let mut anywhere = vec![
            "i.search LIKE ? ESCAPE '\\'".to_string(),
            "kt_fold(i.overview) LIKE ? ESCAPE '\\'".to_string(),
            "kt_fold(i.tagline) LIKE ? ESCAPE '\\'".to_string(),
            person(None),
            genre.to_string(),
            collection.to_string(),
        ];
        args.extend(std::iter::repeat_n(like(word), anywhere.len()));
        anywhere.push(studio.to_string());
        args.extend([like(word), like(word)]);
        if word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit()) {
            anywhere.push("i.year=?".to_string());
            args.push(word.parse::<i64>().unwrap_or_default().into());
        }
        wh.push(format!("({})", anywhere.join(" OR ")));
    }
    for (field, value) in &search.fields {
        match field {
            Field::Director | Field::Actor | Field::Writer | Field::Person => {
                let role = match field {
                    Field::Director => Some("director"),
                    Field::Actor => Some("actor"),
                    Field::Writer => Some("writer"),
                    _ => None,
                };
                wh.push(person(role));
                args.push(like(value));
            }
            Field::Genre => {
                wh.push(genre.to_string());
                args.push(like(value));
            }
            Field::Studio => {
                wh.push(studio.to_string());
                args.extend([like(value), like(value)]);
            }
            Field::Collection => {
                wh.push(collection.to_string());
                args.push(like(value));
            }
            Field::Title => {
                wh.push("i.search LIKE ? ESCAPE '\\'".into());
                args.push(like(value));
            }
            Field::Year => match years(value) {
                Some((from, to)) => {
                    if let Some(from) = from {
                        wh.push("i.year >= ?".into());
                        args.push(from.into());
                    }
                    if let Some(to) = to {
                        wh.push("i.year <= ?".into());
                        args.push(to.into());
                    }
                }
                None => wh.push("0".into()),
            },
            Field::Rating => match ratings(value) {
                Some((least, most)) => {
                    if let Some(least) = least {
                        wh.push("i.rating >= ?".into());
                        args.push(least.into());
                    }
                    if let Some(most) = most {
                        wh.push("i.rating < ?".into());
                        args.push(most.into());
                    }
                }
                None => wh.push("0".into()),
            },
            Field::Is => wh.push(
                match state(value) {
                    Some("unwatched") => "COALESCE(p.played,0)=0",
                    Some("watched") => "p.played=1",
                    Some("started") => "(COALESCE(p.played,0)=0 AND COALESCE(p.position,0) > 20)",
                    _ => "0",
                }
                .into(),
            ),
        }
    }
    (wh, args)
}

/// Puts a value in a search, in quotes when it has a space or a quote in it: `director:"Hayao Miyazaki"`.
pub fn term(field: Field, value: &str) -> String {
    let value = value.replace('"', "");
    if value.chars().any(char::is_whitespace) || value.is_empty() {
        format!("{}:\"{value}\"", field.key())
    } else {
        format!("{}:{value}", field.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_fields_are_taken_apart() {
        let s = parse(r#"director:"Hayao Miyazaki" ghost  year:1990s"#);
        assert_eq!(s.words, vec!["ghost"]);
        assert_eq!(s.fields, vec![(Field::Director, "hayao miyazaki".into()), (Field::Year, "1990s".into())]);
        // The picker's way of writing it, a space after the colon, and Russian names of fields.
        let s = parse("@actor: Tom режиссёр:Тарковский жанр: драма");
        assert_eq!(s.fields, vec![(Field::Actor, "tom".into()), (Field::Director, "тарковский".into()), (Field::Genre, "драма".into())]);
        // What only looks like a field stays a word, and a colon inside quotes is part of the phrase.
        let s = parse(r#"http:example "Star Wars: Episode IV""#);
        assert_eq!(s.words, vec!["http:example", "star wars: episode iv"]);
        assert!(s.fields.is_empty());
        assert_eq!(parse("  "), Search::default());
        assert_eq!(parse("@director").fields, vec![]);
        assert_eq!(parse("@ @matrix").words, vec!["matrix"]);
        assert_eq!(term(Field::Director, "Hayao Miyazaki"), r#"director:"Hayao Miyazaki""#);
        assert_eq!(term(Field::Genre, "Drama"), "genre:Drama");
    }

    #[test]
    fn years_and_ratings_read_like_people_write_them() {
        assert_eq!(years("1994"), Some((Some(1994), Some(1994))));
        assert_eq!(years("1990s"), Some((Some(1990), Some(1999))));
        assert_eq!(years("90-е"), Some((Some(1990), Some(1999))));
        assert_eq!(years("10s"), Some((Some(2010), Some(2019))));
        assert_eq!(years("1980 - 1989"), Some((Some(1980), Some(1989))));
        assert_eq!(years("2000+"), Some((Some(2000), None)));
        assert_eq!(years(">2000"), Some((Some(2001), None)));
        assert_eq!(years("<1990"), Some((None, Some(1989))));
        assert_eq!(years("soon"), None);
        assert_eq!(ratings("8+"), Some((Some(8.0), None)));
        assert_eq!(ratings(">=7,5"), Some((Some(7.5), None)));
        assert_eq!(ratings("<5"), Some((None, Some(5.0))));
        assert_eq!(ratings("high"), None);
        assert_eq!(state("unwatched"), Some("unwatched"));
        assert_eq!(state("непросмотренные"), Some("unwatched"));
    }
}
