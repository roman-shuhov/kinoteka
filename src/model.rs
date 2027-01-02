//! Item queries shared by the API handlers, and their JSON shape.

use crate::scan::names::{extra_type_label, lang_label};
use crate::scan::probe::Probe;
use crate::scan::walk::Sidecar;
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Among pictures of the same standing, one fetched in the language the title's details are in comes first: a
/// poster fetched in Russian goes with Russian details. `m` is the image; its title's or, for a season or an
/// episode, its show's language counts.
macro_rules! in_its_language {
    () => {
        "(m.lang IS NOT NULL AND m.lang IS NOT (SELECT COALESCE(o.meta_lang, r.meta_lang)
           FROM items o LEFT JOIN items r ON r.id=o.root_id WHERE o.id=m.item_id))"
    };
}
pub const IN_ITS_LANGUAGE: &str = in_its_language!();

const BEST_IMAGE: &str = concat!("ORDER BY m.selected DESC, m.prio, ", in_its_language!(), ", m.ord, m.id LIMIT 1");

/// Column list for item summaries; pair with [`ITEM_FROM`]. A series counts the films of each film's own library.
pub fn item_cols() -> String {
    item_cols_in(SeriesScope::Library)
}

/// The best picture of a kind a title has, as `id?v=version` (see [`image_url`]).
pub fn best_image(owner: &str, kind: &str) -> String {
    format!("(SELECT m.id || '?v=' || m.mtime FROM images m WHERE m.item_id={owner} AND m.kind='{kind}' {BEST_IMAGE})")
}

/// Column list for item summaries, a series counting its films where `scope` says.
pub fn item_cols_in(scope: SeriesScope) -> String {
    let img = |owner: &str, kind: &str, alias: &str| format!("{} AS {alias}", best_image(owner, kind));
    format!(
        "i.id, i.library_id, i.parent_id, i.root_id, i.kind, i.title, i.original_title, i.year, i.overview, i.tagline,
         i.rating, i.content_rating, i.edition, i.index_number, i.index_end, i.season_number, i.taken_at, i.width,
         i.height, i.duration, i.added_at, (i.meta_lang IS NOT NULL) AS fetched,
         pin_locked(i.content_rating, i.pin, r.content_rating, r.pin) AS locked, i.wanted, i.release_date,
         {}, {}, {}, {}, {}, {},
         p.position, p.duration AS pdur, p.played, p.updated_at AS played_at, p.aside,
         (SELECT COUNT(*) FROM items c WHERE c.parent_id=i.id) AS children,
         CASE i.kind
           WHEN 'show' THEN (SELECT COUNT(*) FROM items e LEFT JOIN playstate ep ON ep.item_id=e.id
                             WHERE e.root_id=i.id AND e.kind='episode' AND COALESCE(ep.played,0)=0)
           WHEN 'season' THEN (SELECT COUNT(*) FROM items e LEFT JOIN playstate ep ON ep.item_id=e.id
                               WHERE e.parent_id=i.id AND COALESCE(ep.played,0)=0)
         END AS unplayed,
         r.title AS root_title,
         sc.id AS series_id, sc.name AS series_name,
         CASE WHEN sc.id IS NULL THEN 0 ELSE (SELECT COUNT(*) FROM {series_films}) END AS series_count,
         (SELECT group_concat(json_extract(a.value, '$.language')) FROM files f,
                 json_each(CASE WHEN json_valid(f.probe) THEN f.probe ELSE '{{}}' END, '$.audio') a
          WHERE f.item_id=i.id AND f.role='main') AS audio_langs,
         CASE WHEN NOT EXISTS (SELECT 1 FROM cloud_files) THEN NULL
              ELSE CASE i.kind WHEN 'show' THEN {of_show} WHEN 'season' THEN {of_season} ELSE {of_film} END END AS source",
        img("i.id", "poster", "poster"),
        img("i.id", "backdrop", "backdrop"),
        img("i.id", "thumb", "thumb"),
        img("i.id", "logo", "logo"),
        img("i.root_id", "poster", "root_poster"),
        img("i.root_id", "backdrop", "root_backdrop"),
        series_films = series_films_in(scope),
        // The storage service a title's films are kept with: a show's and a season's by their episodes. A server
        // with nothing at a service (most of them) is asked once a list, not once a title.
        of_show = crate::cloud::service_sql("f.item_id IN (SELECT e.id FROM items e WHERE e.root_id=i.id)"),
        of_season = crate::cloud::service_sql("f.item_id IN (SELECT e.id FROM items e WHERE e.parent_id=i.id)"),
        of_film = crate::cloud::service_sql("f.item_id=i.id"),
    )
}

/// `sc` is the series a film belongs to: a collection a scan or a fetch put
/// it in (never one it was added to by hand), the one from its folder first.
pub const ITEM_FROM: &str = "FROM items i LEFT JOIN playstate p ON p.item_id=i.id LEFT JOIN items r ON r.id=i.root_id
     LEFT JOIN collections sc ON i.kind='movie' AND sc.id=(
       SELECT ci.collection_id FROM collection_items ci
       WHERE ci.item_id=i.id AND ci.source IN ('folder', 'nfo', 'tmdb')
       ORDER BY (ci.source='folder') DESC, (ci.source='nfo') DESC, ci.collection_id LIMIT 1)";

/// True for every title nobody hid: not hidden itself, nor its show, nor the season or album it is in. Pair with
/// [`ITEM_FROM`]. A hidden title is left out of every list, row and search, and its page still opens.
pub const SHOWN: &str =
    "(i.hidden=0 AND COALESCE(r.hidden,0)=0 AND NOT EXISTS (SELECT 1 FROM items h WHERE h.id=i.parent_id AND h.hidden=1))";

/// How much of a film there is on disk: the size of its largest file.
fn film_size(alias: &str) -> String {
    format!("COALESCE((SELECT MAX(f.size) FROM files f WHERE f.item_id={alias}.id AND f.role='main'), 0)")
}

/// What makes film `o` a copy of film `{alias}`: TMDB knows the two as one film; or neither is fetched yet, and
/// they have the same name and the same year.
fn same_film(alias: &str) -> String {
    format!(
        "(o.tmdb_id={a}.tmdb_id OR ({a}.tmdb_id IS NULL AND o.tmdb_id IS NULL AND {a}.year IS NOT NULL
           AND o.year={a}.year AND o.sort_title={a}.sort_title))",
        a = alias
    )
}

/// The same test, written so that SQLite finds the other copies through an index (by TMDB's id, or by name and year
/// among films not fetched yet) instead of looking at every film of the library for each one: with an OR between the
/// two ways a film can be a copy, it went through the whole library for every film it listed, and a home page of a
/// library of 2,000 films took minutes on one core.
fn copy_filter(alias: &str, scope: &str) -> String {
    let (mine, theirs) = (film_size(alias), film_size("o"));
    let larger = format!("({theirs} > {mine} OR ({theirs} = {mine} AND o.id < {alias}.id))");
    format!(
        "NOT ({a}.kind='movie' AND (
           ({a}.tmdb_id IS NOT NULL AND EXISTS (
              SELECT 1 FROM items o WHERE o.tmdb_id={a}.tmdb_id AND o.kind='movie' AND o.id<>{a}.id {scope} AND {larger}))
           OR ({a}.tmdb_id IS NULL AND {a}.year IS NOT NULL AND EXISTS (
              SELECT 1 FROM items o WHERE o.kind='movie' AND o.tmdb_id IS NULL AND o.sort_title={a}.sort_title
                AND o.year={a}.year AND o.id<>{a}.id {scope} AND {larger}))))",
        a = alias
    )
}

/// True for every title but the second copies of a film. Two films are two copies of one when TMDB knows them as
/// one film, or, before either is fetched, when they have the same name and year; in one library or in two. The
/// one with the largest file is shown (the earlier one where they are as large), and the others are reached from
/// its page, as versions of it.
pub fn not_a_copy(alias: &str) -> String {
    copy_filter(alias, "")
}

/// The same within one library: the list of a library shows its own copy of a film that another library has too.
pub fn not_a_copy_in_library(alias: &str) -> String {
    copy_filter(alias, &format!("AND o.library_id={alias}.library_id"))
}

/// The other copies of a film, in any library.
pub fn copies_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT o.id FROM items i JOIN items o ON o.kind='movie' AND o.id<>i.id AND {}
         WHERE i.id=?1 AND i.kind='movie' ORDER BY o.id",
        same_film("i")
    ))?;
    let rows = stmt.query_map([item], |r| r.get(0))?;
    rows.collect()
}

/// Where the films of a series are counted: in the library of the film that stands for it (a library's own list), or
/// in every library (a list across them, where a series may stand in two).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesScope {
    Library,
    All,
}

/// The films of the series `sc` that stand in the same library as film `i` (or in any, as `scope` says), each film
/// once.
fn series_films_in(scope: SeriesScope) -> String {
    match scope {
        // CROSS JOIN keeps SQLite starting from the series' own few films, not from every film of the library.
        SeriesScope::Library => format!(
            "collection_items x CROSS JOIN items xi ON xi.id=x.item_id
             WHERE x.collection_id=sc.id AND xi.library_id=i.library_id AND xi.kind='movie' AND xi.hidden=0 AND {}",
            not_a_copy_in_library("xi")
        ),
        SeriesScope::All => format!(
            "collection_items x CROSS JOIN items xi ON xi.id=x.item_id
             WHERE x.collection_id=sc.id AND xi.kind='movie' AND xi.hidden=0 AND {}",
            not_a_copy("xi")
        ),
    }
}

/// True for every film that is no part of a series, and for the first film
/// of each series: a list filtered by this shows a series once.
pub fn one_per_series() -> String {
    one_per_series_in(SeriesScope::Library)
}

/// The same, the films of a series counted where `scope` says.
pub fn one_per_series_in(scope: SeriesScope) -> String {
    let series_films = series_films_in(scope);
    format!(
        "(sc.id IS NULL OR (SELECT COUNT(*) FROM {series_films}) < 2
          OR i.id=(SELECT xi.id FROM {series_films} ORDER BY x.ord, xi.year IS NULL, xi.year, xi.sort_title, xi.id LIMIT 1))"
    )
}

/// When the series film `i` stands for last gained a film; for any other
/// film, when it was added. A series comes forward among the recently added
/// when a new part of it arrives.
pub fn newest_in_series() -> String {
    newest_in_series_in(SeriesScope::Library)
}

pub fn newest_in_series_in(scope: SeriesScope) -> String {
    format!(
        "CASE WHEN sc.id IS NULL THEN i.added_at ELSE COALESCE((SELECT MAX(xi.added_at) FROM {}), i.added_at) END",
        series_films_in(scope)
    )
}

/// A series of films, as the card of its first film carries it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Series {
    /// The collection's id: `/collections/{id}` lists the films in order.
    pub id: i64,
    pub name: String,
    /// How many of its films this library has.
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Images {
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub thumb: Option<String>,
    pub logo: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayState {
    pub position: f64,
    pub duration: f64,
    pub played: bool,
    pub updated_at: i64,
    /// Taken out of "Continue watching" (see [`set_aside`]): said only where it is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub aside: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemSummary {
    pub id: i64,
    pub library_id: i64,
    pub parent_id: Option<i64>,
    pub root_id: Option<i64>,
    pub kind: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub rating: Option<f64>,
    pub content_rating: Option<String>,
    pub edition: Option<String>,
    pub index: Option<i32>,
    pub index_end: Option<i32>,
    pub season: Option<i32>,
    pub taken_at: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<f64>,
    pub added_at: i64,
    pub images: Images,
    pub state: Option<PlayState>,
    pub children: i64,
    pub unplayed: Option<i64>,
    pub root_title: Option<String>,
    /// The series a film is part of, when the library has two or more of its films.
    pub series: Option<Series>,
    /// The languages of a film's audio tracks, as two-letter codes where known: `["ru", "en"]`.
    pub languages: Vec<String>,
    /// Its details were fetched from TMDB. A film or show without this is one a fetch has yet to do.
    pub fetched: bool,
    /// It asks for the adult PIN before it plays (see `pin`). Left out while it does not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// A film pinned from the release calendar: its details, trailers and extras, and no film yet (see `wanted`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub wanted: bool,
    /// The day it came out or comes out, where known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    /// The storage service its film is kept with (`dropbox`), of a title none of which is on the server's own
    /// disks: what a small mark on its poster says. A show's is its episodes'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// "rus,eng,rus" as the file names its tracks, to `["ru", "en"]`.
fn language_codes(tracks: Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tracks.as_deref().unwrap_or("").split(',').map(str::trim).filter(|t| !t.is_empty() && *t != "und") {
        let code = crate::scan::names::lang_code(tag).map(str::to_string).unwrap_or_else(|| tag.to_lowercase());
        if !out.contains(&code) {
            out.push(code);
        }
    }
    out
}

/// A picture's address: its number and, after `?v=`, when it was made. SQLite gives the number of a picture deleted
/// last to the next one, so the version keeps a client's cache from showing the old picture under the new one.
pub fn image_url(id_and_version: Option<String>) -> Option<String> {
    id_and_version.map(|v| format!("/api/v1/images/{v}"))
}

/// A title's own pictures and its show's, as addresses (see [`image_url`]).
pub struct Art {
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub thumb: Option<String>,
    pub logo: Option<String>,
    pub root_poster: Option<String>,
    pub root_backdrop: Option<String>,
}

/// The pictures a card or a page shows for a title of this kind, from its own art and its show's.
pub fn pictures_of(id: i64, kind: &str, added: Option<i64>, art: Art) -> Images {
    // What stands for a title at `/items/{id}/thumb`, when there is something to stand for it. A photo is its own
    // picture, a home video and an episode a frame of themselves where they have no artwork, an album its cover. A
    // film, a show or a season is shown by its artwork alone: nothing is cut out of a film, so one without artwork
    // has no picture, and a client writes its name on an empty card.
    let pictured = match kind {
        "movie" => art.thumb.is_some() || art.backdrop.is_some(),
        "show" | "season" => art.thumb.is_some() || art.backdrop.is_some() || art.poster.is_some(),
        _ => true,
    };
    // Versioned by when the title was added: a title deleted last may hand its number on to the next.
    let stands = pictured.then(|| format!("/api/v1/items/{id}/thumb?v={}", added.unwrap_or(0)));
    Images {
        poster: art.poster.or_else(|| if matches!(kind, "season" | "episode") { art.root_poster.clone() } else { None }),
        backdrop: art.backdrop.or(art.root_backdrop).or_else(|| if kind == "video" { stands.clone() } else { None }),
        thumb: stands,
        logo: art.logo,
    }
}

pub fn summary_from_row(r: &Row) -> rusqlite::Result<ItemSummary> {
    let id: i64 = r.get("id")?;
    let kind: String = r.get("kind")?;
    let own = |name: &str| -> rusqlite::Result<Option<String>> { Ok(image_url(r.get::<_, Option<String>>(name)?)) };
    let art = Art {
        poster: own("poster")?,
        backdrop: own("backdrop")?,
        thumb: own("thumb")?,
        logo: own("logo")?,
        root_poster: own("root_poster")?,
        root_backdrop: own("root_backdrop")?,
    };
    let images = pictures_of(id, &kind, r.get("added_at").ok(), art);
    let state = match r.get::<_, Option<f64>>("position")? {
        Some(position) => Some(PlayState {
            position,
            duration: r.get::<_, Option<f64>>("pdur")?.unwrap_or(0.0),
            played: r.get::<_, Option<i64>>("played")?.unwrap_or(0) != 0,
            updated_at: r.get::<_, Option<i64>>("played_at")?.unwrap_or(0),
            aside: r.get::<_, Option<i64>>("aside")?.unwrap_or(0) != 0,
        }),
        None => None,
    };
    Ok(ItemSummary {
        id,
        library_id: r.get("library_id")?,
        parent_id: r.get("parent_id")?,
        root_id: r.get("root_id")?,
        kind,
        title: r.get("title")?,
        original_title: r.get("original_title")?,
        year: r.get("year")?,
        overview: r.get("overview")?,
        tagline: r.get("tagline")?,
        rating: r.get("rating")?,
        content_rating: r.get("content_rating")?,
        edition: r.get("edition")?,
        index: r.get("index_number")?,
        index_end: r.get("index_end")?,
        season: r.get("season_number")?,
        taken_at: r.get("taken_at")?,
        width: r.get("width")?,
        height: r.get("height")?,
        duration: r.get("duration")?,
        added_at: r.get("added_at")?,
        images,
        state,
        children: r.get("children")?,
        unplayed: r.get("unplayed")?,
        root_title: r.get("root_title")?,
        series: match (r.get::<_, Option<i64>>("series_id")?, r.get::<_, i64>("series_count")?) {
            (Some(id), count) if count >= 2 => Some(Series { id, name: r.get("series_name")?, count }),
            _ => None,
        },
        languages: language_codes(r.get("audio_langs")?),
        fetched: r.get("fetched")?,
        locked: r.get::<_, Option<i64>>("locked")?.unwrap_or(0) != 0,
        wanted: r.get::<_, Option<i64>>("wanted")?.unwrap_or(0) != 0,
        release_date: r.get("release_date")?,
        source: r.get("source")?,
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct ItemQuery {
    pub library: Option<i64>,
    /// Comma-separated kinds, e.g. `movie` or `photo,video`.
    pub kind: Option<String>,
    pub parent: Option<i64>,
    pub root: Option<i64>,
    pub collection: Option<i64>,
    pub person: Option<i64>,
    /// A genre by its name, or several with `|` between them: the titles that are of any of them.
    pub genre: Option<String>,
    pub q: Option<String>,
    pub year: Option<i32>,
    pub unplayed: Option<bool>,
    pub sort: Option<String>,
    pub order: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// `series`: a series of films is listed once, by its first film. Only for
    /// a plain list of a library; a search or a filter lists every film.
    pub group: Option<String>,
    /// `true` lists the second copies of a film as well; they are left out otherwise.
    pub copies: Option<bool>,
    /// For an app: nothing from a library of photos. Set by the server, never by the query string.
    #[serde(skip)]
    pub media_only: bool,
    /// `true` lists the hidden titles instead of the shown ones. Only for the owner: the server drops it for anyone else.
    pub hidden: Option<bool>,
}

#[derive(Serialize)]
pub struct ItemPage {
    pub items: Vec<ItemSummary>,
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
    /// Each series of films is in the list once: the item that carries `series` stands for all of them.
    pub grouped: bool,
}

/// The genres a list is asked for: one name, or several with `|` between them, each once.
pub fn genres_asked(text: Option<&str>) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for name in text.unwrap_or("").split('|').map(str::trim).filter(|g| !g.is_empty()) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The WHERE clause a query asks for, its values, and whether a series of films is to be listed once.
fn item_filter(q: &ItemQuery) -> (String, Vec<Value>, bool) {
    let mut wh: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if q.media_only {
        wh.push("i.library_id NOT IN (SELECT id FROM libraries WHERE kind='photos')".into());
    }
    if let Some(v) = q.library {
        wh.push("i.library_id=?".into());
        args.push(v.into());
    }
    if let Some(kinds) = q.kind.as_deref().filter(|k| !k.is_empty()) {
        let list: Vec<&str> = kinds.split(',').map(str::trim).filter(|k| !k.is_empty()).collect();
        wh.push(format!("i.kind IN ({})", crate::db::placeholders(list.len())));
        args.extend(list.into_iter().map(|k| Value::from(k.to_string())));
    }
    if let Some(v) = q.parent {
        wh.push("i.parent_id=?".into());
        args.push(v.into());
    }
    if let Some(v) = q.root {
        wh.push("i.root_id=?".into());
        args.push(v.into());
    }
    if let Some(v) = q.collection {
        wh.push("i.id IN (SELECT item_id FROM collection_items WHERE collection_id=?)".into());
        args.push(v.into());
    }
    if let Some(v) = q.person {
        wh.push("i.id IN (SELECT item_id FROM credits WHERE person_id=?)".into());
        args.push(v.into());
    }
    let genres = genres_asked(q.genre.as_deref());
    if !genres.is_empty() {
        wh.push(format!("i.id IN (SELECT item_id FROM genres WHERE name IN ({}))", crate::db::placeholders(genres.len())));
        args.extend(genres.iter().map(|g| Value::from(g.to_string())));
    }
    if let Some(v) = q.year {
        wh.push("i.year=?".into());
        args.push(v.into());
    }
    if let Some(text) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        // One box for everything: plain words anywhere about a title, `field:value` in one place.
        let (conditions, values) = crate::search::conditions(&crate::search::parse(text));
        wh.extend(conditions);
        args.extend(values);
    }
    if q.hidden == Some(true) {
        wh.push("i.hidden=1".into());
    } else if q.parent.is_some() || q.root.is_some() {
        // Inside a show or an album someone opened: what it holds, but for what was hidden on its own.
        wh.push("i.hidden=0".into());
    } else {
        wh.push(SHOWN.into());
    }
    match q.unplayed {
        Some(true) => wh.push("COALESCE(p.played,0)=0".into()),
        Some(false) => wh.push("p.played=1".into()),
        None => {}
    }
    if q.copies != Some(true) {
        // One library's list shows its own copy of a film; a list across the libraries shows the film once.
        wh.push(if q.library.is_some() { not_a_copy_in_library("i") } else { not_a_copy("i") });
    }
    let narrowed = q.parent.is_some()
        || q.root.is_some()
        || q.collection.is_some()
        || q.person.is_some()
        || q.year.is_some()
        || q.unplayed.is_some()
        || !genres.is_empty()
        || q.q.as_deref().is_some_and(|t| !t.trim().is_empty());
    let grouped = q.group.as_deref() == Some("series") && !narrowed;
    if grouped {
        wh.push(one_per_series_in(series_scope(q)));
    }
    if q.sort.as_deref() == Some("random") {
        // A pick at random starts at once ("I'm lucky"): never a title that would ask for the adult PIN first, nor a
        // film pinned from the calendar, which has nothing to play but its trailers.
        wh.push("pin_locked(i.content_rating, i.pin, r.content_rating, r.pin)=0 AND i.wanted=0".into());
    }
    let where_sql = if wh.is_empty() { String::new() } else { format!("WHERE {}", wh.join(" AND ")) };
    (where_sql, args, grouped)
}

/// `SELECT i.id AS id …` for the titles a query matches, and its values: to join other tables to.
pub fn id_subquery(q: &ItemQuery) -> (String, Vec<Value>) {
    let (where_sql, args, _) = item_filter(q);
    (format!("SELECT i.id AS id {ITEM_FROM} {where_sql}"), args)
}

/// Every title a query matches, by id, oldest first: what a collection that keeps to a search holds.
pub fn matching_ids(conn: &Connection, q: &ItemQuery) -> rusqlite::Result<Vec<i64>> {
    let (where_sql, args, _) = item_filter(q);
    let mut stmt = conn.prepare(&format!("SELECT i.id {ITEM_FROM} {where_sql} ORDER BY i.year IS NULL, i.year, i.sort_title, i.id"))?;
    let rows = stmt.query_map(params_from_iter(args.iter()), |r| r.get(0))?;
    rows.collect()
}

/// A library's list counts a series in that library; a list across the libraries counts it in all of them, so that a
/// series with films in two shows once there.
fn series_scope(q: &ItemQuery) -> SeriesScope {
    if q.library.is_some() {
        SeriesScope::Library
    } else {
        SeriesScope::All
    }
}

pub fn query_items(conn: &Connection, q: &ItemQuery) -> rusqlite::Result<ItemPage> {
    let (where_sql, args, grouped) = item_filter(q);
    let desc = q.order.as_deref() == Some("desc");
    let dir = if desc { "DESC" } else { "ASC" };
    let order = match q.sort.as_deref().unwrap_or("title") {
        "added" if grouped => format!("{} {dir}, i.id {dir}", newest_in_series_in(series_scope(q))),
        "added" => format!("i.added_at {dir}, i.id {dir}"),
        "year" => format!("i.year IS NULL, i.year {dir}, i.sort_title"),
        "rating" => format!("i.rating IS NULL, i.rating {dir}, i.sort_title"),
        "taken" => format!("i.taken_at IS NULL, i.taken_at {dir}, i.id {dir}"),
        "index" => format!("i.season_number {dir}, i.index_number {dir}, i.sort_title"),
        "played" => format!("p.updated_at IS NULL, p.updated_at {dir}"),
        "duration" => format!("i.duration IS NULL, i.duration {dir}"),
        "random" => "RANDOM()".to_string(),
        _ => format!("i.sort_title {dir}, i.year"),
    };
    let limit = q.limit.unwrap_or(60).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let total: i64 = conn.query_row(&format!("SELECT COUNT(*) {ITEM_FROM} {where_sql}"), params_from_iter(args.iter()), |r| r.get(0))?;
    let sql = format!("SELECT {} {ITEM_FROM} {where_sql} ORDER BY {order} LIMIT {limit} OFFSET {offset}", item_cols_in(series_scope(q)));
    let mut stmt = conn.prepare(&sql)?;
    let items = stmt.query_map(params_from_iter(args.iter()), summary_from_row)?.collect::<rusqlite::Result<_>>()?;
    Ok(ItemPage { items, total, offset, limit, grouped })
}

/// Runs an arbitrary summary query (`tail` is everything after the FROM clause).
pub fn select_items(conn: &Connection, tail: &str, args: &[Value]) -> rusqlite::Result<Vec<ItemSummary>> {
    let sql = format!("SELECT {} {ITEM_FROM} {tail}", item_cols());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), summary_from_row)?;
    rows.collect()
}

pub fn get_summary(conn: &Connection, id: i64) -> rusqlite::Result<Option<ItemSummary>> {
    Ok(select_items(conn, "WHERE i.id=?", &[id.into()])?.into_iter().next())
}

#[derive(Debug, Clone, Default)]
pub struct FileRow {
    pub id: i64,
    pub item_id: i64,
    pub path: String,
    pub size: i64,
    pub role: String,
    pub extra_type: Option<String>,
    pub label: Option<String>,
    pub probe: Option<Probe>,
    pub sidecars: Vec<Sidecar>,
    /// Where a pulled file came from, e.g. `youtube:<id>`; `None` for files found by a scan.
    pub origin: Option<String>,
}

const FILE_COLS: &str = "id, item_id, path, size, role, extra_type, label, probe, sidecars, origin";
/// The feature first, then extras, then music (the theme before the soundtrack).
const FILE_ORDER: &str = "ORDER BY CASE role WHEN 'main' THEN 0 WHEN 'extra' THEN 1 ELSE 2 END, (extra_type='soundtrack'), id";

fn file_from_row(r: &Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        item_id: r.get(1)?,
        path: r.get(2)?,
        size: r.get(3)?,
        role: r.get(4)?,
        extra_type: r.get(5)?,
        label: r.get(6)?,
        probe: r.get::<_, Option<String>>(7)?.and_then(|p| serde_json::from_str(&p).ok()),
        sidecars: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
        origin: r.get(9)?,
    })
}

pub fn get_file(conn: &Connection, id: i64) -> rusqlite::Result<Option<FileRow>> {
    conn.query_row(&format!("SELECT {FILE_COLS} FROM files WHERE id=?1"), [id], file_from_row).optional()
}

pub fn files_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<FileRow>> {
    let mut stmt = conn.prepare(&format!("SELECT {FILE_COLS} FROM files WHERE item_id=?1 {FILE_ORDER}"))?;
    let rows = stmt.query_map([item], file_from_row)?;
    rows.collect()
}

/// The file to play or grab a frame from: the first main file of the item.
pub fn main_file(conn: &Connection, item: i64) -> rusqlite::Result<Option<FileRow>> {
    conn.query_row(&format!("SELECT {FILE_COLS} FROM files WHERE item_id=?1 AND role='main' ORDER BY id LIMIT 1"), [item], file_from_row)
        .optional()
}

fn track_label(lang: Option<&str>, title: Option<&str>, detail: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(l) = lang.filter(|l| !l.is_empty()) {
        parts.push(lang_label(l));
    }
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        parts.push(t.to_string());
    }
    let head = parts.join(" — ");
    match (head.is_empty(), detail.is_empty()) {
        (true, true) => "Unknown".to_string(),
        (true, false) => detail.to_string(),
        (false, true) => head,
        (false, false) => format!("{head} ({detail})"),
    }
}

fn channels_label(ch: u32) -> String {
    match ch {
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} ch"),
    }
}

/// Subtitle choices for a file: sidecar files first, then embedded tracks.
pub fn subtitle_list(f: &FileRow) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for (n, s) in f.sidecars.iter().enumerate() {
        let mut detail = Vec::new();
        if s.forced {
            detail.push("forced");
        }
        if s.sdh {
            detail.push("SDH");
        }
        out.push(json!({
            "id": format!("s{n}"),
            "label": track_label(s.lang.as_deref(), s.title.as_deref(), &detail.join(", ")),
            "language": s.lang,
            "forced": s.forced,
            "default": false,
            "external": true,
            "supported": true,
            "url": format!("/api/v1/files/{}/subtitles/s{n}.vtt", f.id),
        }));
    }
    for t in f.probe.iter().flat_map(|p| p.subs.iter()) {
        let mut detail = Vec::new();
        if t.forced {
            detail.push("forced");
        }
        if t.sdh {
            detail.push("SDH");
        }
        if !t.text {
            detail.push("image-based, not supported yet");
        }
        out.push(json!({
            "id": format!("e{}", t.index),
            "label": track_label(t.language.as_deref(), t.title.as_deref(), &detail.join(", ")),
            "language": t.language.as_deref().and_then(crate::scan::names::lang_code),
            "forced": t.forced,
            "default": t.default,
            "external": false,
            "supported": t.text,
            "url": if t.text { Some(format!("/api/v1/files/{}/subtitles/e{}.vtt", f.id, t.index)) } else { None },
        }));
    }
    out
}

pub fn audio_list(f: &FileRow) -> Vec<serde_json::Value> {
    f.probe
        .iter()
        .flat_map(|p| p.audio.iter())
        .map(|a| {
            let detail = format!("{} {}", a.codec.to_uppercase(), channels_label(a.channels));
            json!({
                "ord": a.ord,
                "label": track_label(a.language.as_deref(), a.title.as_deref(), &detail),
                "language": a.language.as_deref().and_then(crate::scan::names::lang_code),
                "codec": a.codec,
                "channels": a.channels,
                "default": a.default,
            })
        })
        .collect()
}

pub fn file_json(f: &FileRow) -> serde_json::Value {
    let p = f.probe.as_ref();
    // What can be asked for instead of the file as it is, and what each sends in a second at most: a page offers
    // them before anything plays, for watching here, on a television, or for keeping.
    let qualities = p.and_then(|p| p.video.as_ref()).map(|v| crate::media::decide::quality_options(v.height)).unwrap_or_default();
    json!({
        "id": f.id,
        "role": f.role,
        "extra_type": f.extra_type,
        "extra_label": f.extra_type.as_deref().map(extra_type_label),
        "label": f.label,
        // Pulled from the internet by the Fetch button; such files can be removed again from the web client.
        "pulled": f.origin.is_some(),
        "origin": f.origin,
        "path": f.path,
        "size": f.size,
        "container": p.map(|p| p.container.clone()),
        "duration": p.map(|p| p.duration),
        "bitrate": p.map(|p| p.bitrate),
        "video": p.and_then(|p| p.video.clone()),
        "quality_kbps": crate::media::decide::quality_rates(&qualities),
        "qualities": qualities,
        "audio": audio_list(f),
        "subtitles": subtitle_list(f),
        "chapters": p.map(|p| p.chapters.clone()).unwrap_or_default(),
        // An extra's card shows a still of it, cut once and kept. A film's own files have none: nothing is cut out
        // of a film.
        "thumb": (f.role == "extra").then(|| format!("/api/v1/files/{}/frame", f.id)),
    })
}

pub fn genres_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare_cached("SELECT name FROM genres WHERE item_id=?1 ORDER BY name")?;
    let rows = stmt.query_map([item], |r| r.get(0))?;
    rows.collect()
}

pub fn credits_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<serde_json::Value>> {
    let mut stmt = conn.prepare_cached(
        "SELECT p.id, p.name, c.role, c.character, p.image FROM credits c JOIN people p ON p.id=c.person_id
         WHERE c.item_id=?1 ORDER BY CASE c.role WHEN 'director' THEN 0 WHEN 'writer' THEN 1 ELSE 2 END, c.ord",
    )?;
    let rows = stmt.query_map([item], |r| {
        let id: i64 = r.get(0)?;
        let image: Option<String> = r.get(4)?;
        Ok(json!({
            "person_id": id,
            "name": r.get::<_, String>(1)?,
            "role": r.get::<_, String>(2)?,
            "character": r.get::<_, Option<String>>(3)?,
            "image": image.map(|_| format!("/api/v1/people/{id}/image")),
        }))
    })?;
    rows.collect()
}

pub fn collections_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<serde_json::Value>> {
    let mut stmt = conn.prepare_cached(
        "SELECT c.id, c.name, c.kind, (SELECT COUNT(*) FROM collection_items n JOIN items ni ON ni.id=n.item_id
                                        WHERE n.collection_id=c.id AND ni.hidden=0) AS count
         FROM collections c JOIN collection_items ci ON ci.collection_id=c.id
         WHERE ci.item_id=?1 AND (c.auto=0 OR count >= 2)
         ORDER BY CASE c.kind WHEN 'series' THEN 0 WHEN 'studio' THEN 1 WHEN 'director' THEN 2 ELSE 3 END, c.name",
    )?;
    let rows = stmt.query_map([item], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?, "count": r.get::<_, i64>(3)? }))
    })?;
    rows.collect()
}

pub fn images_of(conn: &Connection, item: i64) -> rusqlite::Result<Vec<serde_json::Value>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, kind, source, selected, mtime FROM images m WHERE item_id=?1 ORDER BY kind, selected DESC, prio, ord, id",
    )?;
    let rows = stmt.query_map([item], |r| {
        let id: i64 = r.get(0)?;
        Ok(json!({
            "id": id,
            "kind": r.get::<_, String>(1)?,
            "source": r.get::<_, String>(2)?,
            "selected": r.get::<_, i64>(3)? != 0,
            "url": format!("/api/v1/images/{id}?v={}", r.get::<_, i64>(4)?),
        }))
    })?;
    rows.collect()
}

/// Records playback progress; returns true when this call marked the item played.
pub fn save_progress(conn: &Connection, item: i64, position: f64, duration: f64, finished: bool) -> rusqlite::Result<bool> {
    Ok(save_progress_at(conn, item, position, duration, finished, None)? == Some(true))
}

/// Records playback progress that happened at `at` (now, when none is given): a film watched with no way to the
/// server is told of afterwards. Nothing when the title has been watched or marked since then: what is newer
/// stands. Otherwise whether this call marked the item played. A title taken out of "Continue watching" is back in
/// it by this, unless what is told of happened before it was taken out (the same second counts as after).
pub fn save_progress_at(
    conn: &Connection,
    item: i64,
    position: f64,
    duration: f64,
    finished: bool,
    at: Option<i64>,
) -> rusqlite::Result<Option<bool>> {
    let now = at.map_or_else(crate::util::now, |at| at.min(crate::util::now()));
    let before: Option<(i64, i64)> =
        conn.query_row("SELECT played, updated_at FROM playstate WHERE item_id=?1", [item], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if at.is_some() && before.is_some_and(|(_, updated)| updated > now) {
        return Ok(None);
    }
    let was_played = before.is_some_and(|(played, _)| played != 0);
    let done =
        finished || (duration > 60.0 && position >= duration * 0.92) || (duration > 0.0 && duration <= 60.0 && position >= duration - 3.0);
    if done {
        conn.execute(
            "INSERT INTO playstate(item_id, position, duration, played, play_count, updated_at) VALUES(?1, 0, ?2, 1, 1, ?3)
             ON CONFLICT(item_id) DO UPDATE SET position=0, duration=excluded.duration, played=1,
               play_count=play_count + (CASE WHEN played=1 THEN 0 ELSE 1 END), updated_at=excluded.updated_at,
               aside=CASE WHEN excluded.updated_at >= aside THEN 0 ELSE aside END",
            params![item, duration, now],
        )?;
    } else {
        conn.execute(
            "INSERT INTO playstate(item_id, position, duration, played, play_count, updated_at) VALUES(?1, ?2, ?3, 0, 0, ?4)
             ON CONFLICT(item_id) DO UPDATE SET position=excluded.position, duration=excluded.duration, updated_at=excluded.updated_at,
               aside=CASE WHEN excluded.updated_at >= aside THEN 0 ELSE aside END",
            params![item, position, duration, now],
        )?;
    }
    Ok(Some(done && !was_played))
}

/// Takes a title out of "Continue watching" (`aside`), or puts it back. Its place in the film stays as it is: the
/// title's own page still offers to go on from there, and watching it again brings it back into the row by itself.
/// False when nothing of it is being watched, which leaves nothing to take out.
pub fn set_aside(conn: &Connection, item: i64, aside: bool) -> rusqlite::Result<bool> {
    let when = if aside { crate::util::now() } else { 0 };
    Ok(conn.execute("UPDATE playstate SET aside=?2 WHERE item_id=?1", params![item, when])? > 0)
}

/// Marks an item (and everything below it) as played or not.
pub fn set_played(conn: &Connection, item: i64, played: bool) -> rusqlite::Result<()> {
    let now = crate::util::now();
    let targets = "SELECT id FROM items WHERE (id=?1 OR parent_id=?1 OR root_id=?1) AND kind IN ('movie','episode','video')";
    if played {
        conn.execute(
            &format!(
                "INSERT INTO playstate(item_id, position, duration, played, play_count, updated_at)
                 SELECT id, 0, 0, 1, 1, ?2 FROM ({targets}) WHERE true
                 ON CONFLICT(item_id) DO UPDATE SET position=0, played=1, updated_at=excluded.updated_at"
            ),
            params![item, now],
        )?;
    } else {
        conn.execute(&format!("DELETE FROM playstate WHERE item_id IN ({targets})"), [item])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn film(c: &Connection, title: &str, year: i64, overview: &str) -> i64 {
        c.execute(
            "INSERT INTO items(library_id, kind, path, title, sort_title, search, year, overview, added_at, updated_at)
             VALUES(1, 'movie', ?1, ?1, ?2, ?3, ?4, ?5, 0, 0)",
            params![title, crate::util::sort_key(title), crate::util::search_key(&[Some(title)]), year, overview],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn titles(c: &Connection, text: &str) -> Vec<String> {
        let q = ItemQuery { kind: Some("movie".into()), q: Some(text.into()), ..Default::default() };
        query_items(c, &q).unwrap().items.into_iter().map(|i| i.title).collect()
    }

    #[test]
    fn a_title_taken_out_of_continue_watching_keeps_its_place_and_is_back_once_watched_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Movies', 'movies', 0)", []).unwrap();
        let id = film(&c, "Heat", 1995, "");
        let state = |c: &Connection| -> (f64, bool) {
            c.query_row("SELECT position, aside != 0 FROM playstate WHERE item_id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        // Nothing of it is being watched: there is nothing to take out.
        assert!(!set_aside(&c, id, true).unwrap());
        let now = crate::util::now();
        // Begun two hours ago.
        assert_eq!(save_progress_at(&c, id, 1500.0, 6000.0, false, Some(now - 7200)).unwrap(), Some(false));
        assert_eq!(state(&c), (1500.0, false));
        // Taken out: the place stays, and the title says so.
        assert!(set_aside(&c, id, true).unwrap());
        assert_eq!(state(&c), (1500.0, true));
        let q = ItemQuery { kind: Some("movie".into()), ..Default::default() };
        let told = serde_json::to_value(&query_items(&c, &q).unwrap().items[0]).unwrap();
        assert_eq!(told["state"]["aside"], true);
        assert_eq!(told["state"]["position"], 1500.0);
        // What a phone tells afterwards of an hour ago, before it was taken out, moves the place and leaves it out.
        assert_eq!(save_progress_at(&c, id, 1800.0, 6000.0, false, Some(now - 3600)).unwrap(), Some(false));
        assert_eq!(state(&c), (1800.0, true));
        // Watched again at once, in the very second it was taken out: that is not before, and it is back.
        assert!(!save_progress(&c, id, 1900.0, 6000.0, false).unwrap());
        assert_eq!(state(&c), (1900.0, false));
        assert!(set_aside(&c, id, true).unwrap());
        // Put back by hand.
        assert!(set_aside(&c, id, false).unwrap());
        assert_eq!(state(&c), (1900.0, false));
        let told = serde_json::to_value(&query_items(&c, &q).unwrap().items[0]).unwrap();
        assert!(told["state"].get("aside").is_none(), "said only where it is so");
        // Taken out a while ago, and watched since: back by itself.
        c.execute("UPDATE playstate SET aside=?2 WHERE item_id=?1", params![id, now - 600]).unwrap();
        assert!(!save_progress(&c, id, 2100.0, 6000.0, false).unwrap());
        assert_eq!(state(&c), (2100.0, false));
        // Marked not watched, nothing of it is left.
        assert!(set_aside(&c, id, true).unwrap());
        set_played(&c, id, false).unwrap();
        assert!(!set_aside(&c, id, true).unwrap());
    }

    #[test]
    fn what_was_watched_away_from_the_server_is_told_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Movies', 'movies', 0)", []).unwrap();
        let id = film(&c, "Heat", 1995, "");
        let place = |c: &Connection| -> (f64, i64) {
            c.query_row("SELECT position, updated_at FROM playstate WHERE item_id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        let now = crate::util::now();
        // An hour ago, on a plane: nothing newer is known, so it stands, with when it happened.
        assert_eq!(save_progress_at(&c, id, 600.0, 6000.0, false, Some(now - 3600)).unwrap(), Some(false));
        assert_eq!(place(&c), (600.0, now - 3600));
        // Watched further at home since: what the phone tells of an earlier evening is left aside.
        assert!(!save_progress(&c, id, 900.0, 6000.0, false).unwrap());
        assert_eq!(save_progress_at(&c, id, 700.0, 6000.0, false, Some(now - 1800)).unwrap(), None);
        assert_eq!(place(&c).0, 900.0);
        // A clock that runs ahead is no way to win: its time counts as now.
        assert_eq!(save_progress_at(&c, id, 5900.0, 6000.0, false, Some(now + 86_400)).unwrap(), Some(true));
        assert!(place(&c).1 <= crate::util::now());
    }

    #[test]
    fn a_series_with_films_in_two_libraries_is_one_card_on_a_list_across_them() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute(
            "INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Фильмы', 'movies', 0), (2, 'Мультфильмы', 'movies', 0)",
            [],
        )
        .unwrap();
        let first = film(&c, "Головоломка", 2015, "");
        let second = film(&c, "Головоломка 2", 2024, "");
        let alone = film(&c, "Солярис", 1972, "");
        c.execute("UPDATE items SET library_id=2 WHERE id=?1", [second]).unwrap();
        c.execute("INSERT INTO collections(id, name, auto, created_at, kind) VALUES(1, 'Головоломка', 1, 0, 'series')", []).unwrap();
        for (n, id) in [first, second].iter().enumerate() {
            c.execute("INSERT INTO collection_items(collection_id, item_id, source, ord) VALUES(1, ?1, 'tmdb', ?2)", params![id, n as i64])
                .unwrap();
        }
        let list = |library: Option<i64>| {
            let q = ItemQuery { kind: Some("movie".into()), library, group: Some("series".into()), ..Default::default() };
            query_items(&c, &q).unwrap().items.into_iter().map(|i| (i.title, i.series.map(|s| s.count))).collect::<Vec<_>>()
        };
        assert_eq!(list(None), vec![("Головоломка".to_string(), Some(2)), ("Солярис".to_string(), None)], "{alone}");
        assert_eq!(list(Some(2)), vec![("Головоломка 2".to_string(), None)], "a library alone has one film of it");
    }

    #[test]
    fn one_box_finds_a_film_by_anything_about_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Фильмы', 'movies', 0)", []).unwrap();
        let t2 = film(
            &c,
            "Терминатор 2: Судный день",
            1991,
            "Прошло более десяти лет с тех пор, как киборг пытался уничтожить Сару Коннор. Её сын поведёт людей.",
        );
        let matrix = film(&c, "Матрица", 1999, "Жизнь Томаса Андерсона разделена на две части.");
        c.execute("INSERT INTO people(id, name) VALUES(1, 'Arnold Schwarzenegger'), (2, 'Кивз Киану')", []).unwrap();
        c.execute("INSERT INTO credits(item_id, person_id, role) VALUES(?1, 1, 'actor'), (?2, 2, 'actor')", params![t2, matrix]).unwrap();
        c.execute("INSERT INTO genres(item_id, name) VALUES(?1, 'Боевик'), (?2, 'Фантастика')", params![t2, matrix]).unwrap();
        c.execute("INSERT INTO collections(id, name, auto, created_at) VALUES(1, 'Терминатор: Коллекция', 1, 0)", []).unwrap();
        c.execute("INSERT INTO collection_items(collection_id, item_id) VALUES(1, ?1)", [t2]).unwrap();

        // Title, year, person, a word of the description in another case, genre, collection.
        assert_eq!(titles(&c, "судный"), ["Терминатор 2: Судный день"]);
        assert_eq!(titles(&c, "1999"), ["Матрица"]);
        assert_eq!(titles(&c, "schwarz"), ["Терминатор 2: Судный день"]);
        assert_eq!(titles(&c, "КИАНУ"), ["Матрица"]);
        assert_eq!(titles(&c, "сару"), ["Терминатор 2: Судный день"]);
        assert_eq!(titles(&c, "фантастика"), ["Матрица"]);
        assert_eq!(titles(&c, "коллекция"), ["Терминатор 2: Судный день"]);
        // A list by genre: one of them, or any of several.
        let of = |genre: &str| {
            let q = ItemQuery { kind: Some("movie".into()), genre: Some(genre.into()), sort: Some("year".into()), ..Default::default() };
            query_items(&c, &q).unwrap().items.into_iter().map(|i| i.title).collect::<Vec<_>>()
        };
        assert_eq!(of("Боевик"), ["Терминатор 2: Судный день"]);
        assert_eq!(of("Боевик|Фантастика"), ["Терминатор 2: Судный день", "Матрица"]);
        assert_eq!(of(" Фантастика | Комедия |Фантастика"), ["Матрица"]);
        assert!(of("Комедия").is_empty());
        assert_eq!(genres_asked(Some("|")), Vec::<&str>::new());
        // Every word must turn up, each anywhere.
        assert_eq!(titles(&c, "андерсона 1999"), ["Матрица"]);
        assert!(titles(&c, "андерсона 1991").is_empty());
        // "ё" is found as "е", and a stray % is only a character.
        assert_eq!(titles(&c, "ПОВЕДЕТ"), ["Терминатор 2: Судный день"]);
        assert!(titles(&c, "100%").is_empty());
    }
}
