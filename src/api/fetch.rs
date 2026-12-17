//! The opt-in "Fetch" button: search TMDB for an item and store what it has.

use super::items::{add_image, item_event};
use super::AppState;
use crate::error::{AppError, Result};
use crate::lang;
use crate::scan::sync::{person_id, place_in_set, set_genres};
use crate::tmdb::{self, movie_certification, tv_certification, valid_image_path, Kind, Tmdb};
use crate::util::{now, search_key, sort_key};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum::Json;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) struct ItemInfo {
    pub kind: Kind,
    pub title: String,
    pub original_title: Option<String>,
    /// Where the title is in its library: the folder or file it was read from.
    pub path: String,
    pub year: Option<i32>,
    pub tmdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    /// What the series is called that the film's folder puts it in: as the scan named it, and as it is named now.
    pub series: Vec<String>,
}

pub(crate) fn item_info(conn: &Connection, id: i64) -> Result<ItemInfo> {
    type Row = (String, String, Option<String>, String, Option<i32>, Option<i64>, Option<String>);
    let (kind, title, original_title, path, year, tmdb_id, imdb_id): Row = conn
        .query_row("SELECT kind, title, original_title, path, year, tmdb_id, imdb_id FROM items WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })
        .optional()?
        .ok_or_else(|| AppError::not_found("item not found"))?;
    let kind = match kind.as_str() {
        "movie" => Kind::Movie,
        "show" => Kind::Tv,
        _ => return Err(AppError::bad("only movies and shows can be fetched")),
    };
    let mut series: Vec<String> = Vec::new();
    let mut stmt = conn.prepare_cached(
        "SELECT c.scan_name, c.name FROM collection_items ci JOIN collections c ON c.id=ci.collection_id WHERE ci.item_id=?1 AND ci.source='folder'",
    )?;
    for row in stmt.query_map([id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))? {
        let (scan_name, name) = row?;
        for name in [scan_name, Some(name)].into_iter().flatten() {
            push_new(&mut series, &name);
        }
    }
    Ok(ItemInfo { kind, title, original_title, path, year, tmdb_id, imdb_id, series })
}

/// The language this title's details come in: one asked for by hand for this
/// fetch, or else what Settings say — one language for everything, or each
/// title in the language it is named in.
fn language_for(app: &AppState, info: &ItemInfo, asked: Option<&str>) -> Result<lang::Pick> {
    match asked.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => lang::asked(a).ok_or_else(|| AppError::bad("the language must be a tag such as \"ru\" or \"ru-RU\"")),
        None => Ok(lang::for_title(&lang::stored(&app.db), &info.path, &info.title)),
    }
}

/// The names a title goes by here.
pub(crate) struct Names {
    /// Its names in full: the title it has, its original title, and what its
    /// file is called (a title someone changed by hand may no longer be what
    /// TMDB knows); then the same without what is no part of a name, a
    /// number put in front ("02. Голодные игры - И вспыхнет пламя") or words
    /// in brackets behind ("Матрица (HD)").
    pub own: Vec<String>,
    /// The part of each in front of a dash or a colon ("Голодные игры"):
    /// most often a series' name. Something to search under, when TMDB
    /// spells the rest of the title another way; not a name of the title.
    pub fronts: Vec<String>,
    /// The series the film's folder puts it in. A TMDB title that begins
    /// with it, of the film's year, is a part of that series.
    pub series: Vec<String>,
    /// Its names in Latin letters that may be Russian spelled out, each with
    /// the same written back in Cyrillic: "Tainaya zhizn` domashnih
    /// zhyvotnyh", "Тайная жизнь домашних животных". Looked for in Russian
    /// when nothing was found under the names as they are.
    pub russian: Vec<(String, String)>,
}

impl Names {
    /// What to search TMDB under, best first. TMDB finds nothing under a
    /// name with one word too many, so the plainer forms come after the full.
    pub fn to_search(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for name in self.own.iter().chain(&self.series).chain(&self.fronts) {
            push_new(&mut out, name);
        }
        out.truncate(6);
        out
    }
}

fn push_new(list: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if !name.is_empty() && !list.iter().any(|o| o.to_lowercase() == name.to_lowercase()) {
        list.push(name.to_string());
    }
}

/// One name without a number put in front of it to keep a series in order,
/// and without what follows it in brackets.
fn plainer(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let unnumbered = crate::scan::names::order_prefix(name.trim()).map(|(_, rest)| rest).unwrap_or(name.trim());
    push_new(&mut out, unnumbered);
    if let Some((front, _)) = unnumbered.split_once(['(', '[']) {
        if front.chars().filter(|c| c.is_alphabetic()).count() >= 2 {
            push_new(&mut out, front);
        }
    }
    out.retain(|o| o.to_lowercase() != name.trim().to_lowercase());
    out
}

/// The part of a name in front of what divides a title from its subtitle.
fn front_of(name: &str) -> Option<String> {
    let at = [" - ", " – ", " — ", ": ", ". "].iter().filter_map(|sep| name.find(sep)).min()?;
    let front = name[..at].trim();
    (front.chars().filter(|c| c.is_alphabetic()).count() >= 4).then(|| front.to_string())
}

pub(crate) fn names_of(info: &ItemInfo) -> Names {
    let on_disk = lang::parsed_name_on_disk(&info.path);
    let mut own: Vec<String> = Vec::new();
    push_new(&mut own, &info.title);
    if let Some(original) = &info.original_title {
        push_new(&mut own, original);
    }
    for name in [Some(on_disk.title), on_disk.alt].into_iter().flatten() {
        // What a scan already took a number off is searched without it only: under "04. …" TMDB finds nothing.
        let numbered_form_of_title = crate::scan::names::order_prefix(name.trim())
            .is_some_and(|(_, rest)| rest.trim().to_lowercase() == info.title.trim().to_lowercase());
        if !numbered_form_of_title {
            push_new(&mut own, &name);
        }
    }
    for name in own.clone() {
        for plain in plainer(&name) {
            push_new(&mut own, &plain);
        }
    }
    let mut fronts: Vec<String> = Vec::new();
    for name in &own {
        if let Some(front) = front_of(name) {
            if !own.iter().any(|o| o.to_lowercase() == front.to_lowercase()) {
                push_new(&mut fronts, &front);
            }
        }
    }
    let russian = spelled_russian(&own);
    Names { own, fronts, series: info.series.clone(), russian }
}

/// The names of `own` that may be Russian in Latin letters, at most two, with each written back in Cyrillic.
pub(crate) fn spelled_russian(own: &[String]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for name in own.iter().filter(|n| crate::translit::may_be_russian(n)) {
        let cyrillic = crate::translit::to_cyrillic(name);
        if !out.iter().any(|(_, c)| c.to_lowercase() == cyrillic.to_lowercase()) {
            out.push((name.clone(), cyrillic));
        }
    }
    out.truncate(2);
    out
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string)
}

fn candidate(kind: Kind, r: &Value, exact: bool) -> Value {
    let (title, original, date) = match kind {
        Kind::Movie => (&r["title"], &r["original_title"], &r["release_date"]),
        Kind::Tv => (&r["name"], &r["original_name"], &r["first_air_date"]),
    };
    json!({
        "tmdb_id": r["id"],
        "title": title,
        "original_title": original,
        "year": date.as_str().and_then(|d| d.get(0..4)).and_then(|y| y.parse::<i32>().ok()),
        "overview": r["overview"],
        "rating": r["vote_average"],
        "poster": s(&r["poster_path"]).map(|p| format!("/api/v1/tmdb/image?size=w185&path={p}")),
        "exact": exact,
    })
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: Option<String>,
    /// Kept as text so an empty `year=` from a form is simply "no year".
    year: Option<String>,
    /// A language for this fetch only (`ru`, `ru-RU`); without it Settings decide.
    language: Option<String>,
}

pub async fn search(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<SearchQuery>) -> Result<Json<Value>> {
    let out = tokio::task::spawn_blocking(move || -> Result<Value> {
        let info = item_info(&*app.db.get()?, id)?;
        let pick = language_for(&app, &info, q.language.as_deref())?;
        let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(&pick.tag);
        let custom = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let asked_year: Option<i32> = q.year.as_deref().and_then(|y| y.trim().parse().ok());
        let year = if custom.is_some() { asked_year } else { asked_year.or(info.year) };
        // TMDB finds a title by its name in any language; the language asked
        // for only decides which language the answers are written in.
        let (first, tries, year) = match custom {
            // What was typed, and then the same made plainer: a pasted file
            // name ("02. Голодные игры - И вспыхнет пламя (2013) BDRip") finds its film too.
            Some(text) => {
                let parsed = crate::scan::names::parse_movie_name(text);
                let mut tries: Vec<String> = Vec::new();
                push_new(&mut tries, text);
                for name in [Some(parsed.title), parsed.alt].into_iter().flatten() {
                    push_new(&mut tries, &name);
                }
                for name in tries.clone() {
                    for plain in plainer(&name) {
                        push_new(&mut tries, &plain);
                    }
                }
                for name in tries.clone() {
                    if let Some(front) = front_of(&name) {
                        push_new(&mut tries, &front);
                    }
                }
                tries.truncate(6);
                (text.to_string(), tries, year.or(parsed.year))
            }
            None => (info.title.clone(), names_of(&info).to_search(), year),
        };
        let mut tried = (first, Vec::new());
        for (n, name) in tries.iter().enumerate() {
            // A year read out of what was typed belongs to the cleaned-up forms, not to the text as typed.
            let with_year = if custom.is_some() && n == 0 { asked_year } else { year };
            let found = tmdb.search(info.kind, name, with_year)?;
            if !found.is_empty() {
                tried = (name.clone(), found);
                break;
            }
        }
        let (mut query, mut found) = tried;
        let mut shown_in = pick.tag.clone();
        if found.is_empty() {
            let spelled = match custom {
                Some(text) => spelled_russian(&[text.to_string()]),
                None => names_of(&info).russian,
            };
            // In Russian, unless a language was chosen for this search: the answers are then named as the file means.
            let (ru, ru_tag) = if pick.auto {
                let tag = lang::tmdb_tag("ru");
                (Tmdb::from_settings(&app.cfg, &app.db)?.in_language(&tag), tag)
            } else {
                (tmdb.clone(), pick.tag.clone())
            };
            'spelled: for (_, cyrillic) in &spelled {
                for q in crate::translit::queries(cyrillic) {
                    let answers = ru.search(info.kind, &q, year)?;
                    if !answers.is_empty() {
                        (query, found, shown_in) = (q, answers, ru_tag);
                        break 'spelled;
                    }
                }
            }
        }
        let mut list: Vec<Value> = found.iter().map(|r| candidate(info.kind, r, false)).collect();

        // Ids from an NFO file or a `{tmdb-123}` folder tag beat any search.
        if custom.is_none() {
            let exact = match (info.tmdb_id, &info.imdb_id) {
                (Some(t), _) => Some(t),
                (None, Some(imdb)) => tmdb.find_by_imdb(info.kind, imdb).unwrap_or(None),
                _ => None,
            };
            if let Some(exact_id) = exact {
                list.retain(|c| c["tmdb_id"].as_i64() != Some(exact_id));
                if let Ok(d) = tmdb.details(info.kind, exact_id) {
                    list.insert(0, candidate(info.kind, &d, true));
                }
            }
        }
        list.truncate(12);
        Ok(json!({
            "query": query,
            "year": year,
            "language": shown_in,
            "language_name": lang::name(&shown_in),
            // Whether the title's own name decided the language (Settings on "auto", none asked for here).
            "language_auto": pick.auto,
            "languages": lang::choices_json(&shown_in),
            "results": list,
        }))
    })
    .await??;
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct ImageProxy {
    path: String,
    size: Option<String>,
}

/// Search results show posters through the server, so the browser itself
/// never talks to anyone but Kinoteka.
pub async fn proxy_image(State(app): State<AppState>, Query(q): Query<ImageProxy>) -> Result<Response> {
    let size = q.size.unwrap_or_else(|| "w185".into());
    if !valid_image_path(&q.path) || !matches!(size.as_str(), "w92" | "w154" | "w185" | "w342") {
        return Err(AppError::bad("invalid image reference"));
    }
    let cache = app.cfg.cache_dir().join("tmdb").join(&size).join(&q.path[1..]);
    let bytes = match tokio::fs::read(&cache).await {
        Ok(b) => b,
        Err(_) => {
            let (app2, path, size2) = (app.clone(), q.path.clone(), size.clone());
            let bytes = tokio::task::spawn_blocking(move || Tmdb::from_settings(&app2.cfg, &app2.db)?.image(&path, &size2)).await??;
            if let Some(parent) = cache.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            let _ = tokio::fs::write(&cache, &bytes).await;
            bytes
        }
    };
    let mime = if q.path.ends_with(".png") { "image/png" } else { "image/jpeg" };
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(res)
}

/// Where fetching on its own stands: the switch, a run in progress or the
/// last one, and the titles a run left for a person to place.
pub async fn auto_status(State(app): State<AppState>) -> Result<Json<Value>> {
    let run = app.autofetch.status();
    let out = tokio::task::spawn_blocking(move || -> Result<Value> {
        let c = app.db.get()?;
        let waiting = crate::autofetch::waiting(&c, &lang::stored(&app.db))?;
        let kinds = crate::pull::media_setting(&app.db);
        // What is being downloaded right now for the title a run is on.
        let downloading = app
            .pull
            .jobs(None)
            .into_iter()
            .find(|j| j.auto && j.state == "running")
            .map(|j| json!({ "title": j.item_title, "name": j.name, "percent": j.percent }));
        Ok(json!({
            "auto": app.db.setting_bool("fetch.auto", false),
            // Whether a run could start at all: not offline, and a TMDB key is there.
            "possible": crate::autofetch::possible(&app),
            "run": run,
            // Films and shows without details that no run has looked up yet…
            "waiting": waiting.0,
            // …and those whose details are in another language than is wanted now.
            "other_language": waiting.1,
            "needs_a_look": crate::autofetch::needs_a_look(&c)?,
            "media": {
                // The media a fetch also gets, …
                "kinds": kinds,
                // …whether the program that downloads it is there (as last looked: this is asked for often), …
                "downloader": app.tools.read().unwrap().ytdlp.is_some(),
                // …how many gigabytes a run over the library leaves free on the disk, …
                "keep_free_gb": crate::pull::keep_free_gb(&app.db),
                // …how many titles a run still has to go through for it, and what is coming down now.
                "waiting": crate::autofetch::titles_wanting_media(&c, &kinds, false)?.len(),
                "downloading": downloading,
            },
        }))
    })
    .await??;
    Ok(Json(out))
}

/// Whether a run is going right now and how far it is, for the line the
/// library pages show meanwhile. Open to whoever may watch; it names no title.
pub async fn auto_progress(State(app): State<AppState>) -> Json<Value> {
    let run = app.autofetch.status();
    // Titles are counted while their details or their media come; the rest of a run counts nothing.
    let (done, total) = run.counted();
    Json(json!({ "running": run.running, "phase": run.phase, "done": done, "total": total }))
}

#[derive(Deserialize, Default)]
pub struct RunBody {
    /// Also take the titles an earlier run could not place.
    #[serde(default)]
    again: bool,
    /// Also go through the media of titles a run has been through: downloads that failed are tried once more.
    #[serde(default)]
    media_again: bool,
}

/// "Fetch all": one run over every film and show, whatever the switch says.
pub async fn auto_run(State(app): State<AppState>, body: Option<Json<RunBody>>) -> Result<Json<Value>> {
    // Says why not, when it cannot: offline, or no key.
    super::blocking(|| Tmdb::from_settings(&app.cfg, &app.db).map(|_| ()))?;
    let body = body.map(|b| b.0).unwrap_or_default();
    let started = app.autofetch.start(&app, crate::autofetch::Scope { unplaced: body.again, media: body.media_again });
    Ok(Json(json!({ "ok": true, "started": started })))
}

pub async fn auto_stop(State(app): State<AppState>) -> Json<Value> {
    app.autofetch.stop();
    Json(json!({ "ok": true }))
}

/// One title at one click: its details, if it is plain which title it is,
/// and the media a fetch also gets. `fetched: false` comes with `why`; the
/// Fetch window is then the place to say which title it is.
pub async fn auto_one(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let app2 = app.clone();
    let (why, queued) = tokio::task::spawn_blocking(move || app2.autofetch.fetch_one(&app2, id)).await??;
    let summary = super::blocking(|| app.db.get().ok().and_then(|c| crate::model::get_summary(&c, id).ok().flatten()));
    Ok(Json(json!({ "ok": true, "fetched": why.is_none(), "why": why, "media_queued": queued, "item": summary })))
}

#[derive(Deserialize)]
pub struct ApplyBody {
    tmdb_id: i64,
    /// A language for this fetch only; the one the search was shown in.
    language: Option<String>,
}

pub async fn apply(State(app): State<AppState>, Path(id): Path<i64>, Json(b): Json<ApplyBody>) -> Result<Json<Value>> {
    let app2 = app.clone();
    let mut report = tokio::task::spawn_blocking(move || {
        let mut report = fetch_into(&app2, id, b.tmdb_id, b.language.as_deref(), true)?;
        // The media a fetch also gets, if any was chosen in Settings.
        report["media_queued"] = json!(crate::autofetch::media_after_fetch(&app2, id));
        // A film pinned from the calendar that this one is: what was fetched for the pin comes to it.
        if let Err(e) = crate::wanted::fold(&app2) {
            tracing::warn!("pinned films could not be matched with the film fetched: {}", e.message());
        }
        Ok::<Value, AppError>(report)
    })
    .await??;
    report["ok"] = json!(true);
    let payload = super::blocking(|| app.db.get().map(|c| item_event(&c, id)).unwrap_or(Value::Null));
    app.events.emit("item.updated", payload);
    Ok(Json(report))
}

/// Applies `fields` to an item unless a field was edited by hand, and marks
/// what was written as coming from TMDB so scans keep it.
fn write_fields(tx: &Connection, id: i64, fields: Vec<(&'static str, Sql)>) -> Result<()> {
    let locks: String = tx.query_row("SELECT locks FROM items WHERE id=?1", [id], |r| r.get(0))?;
    let mut locks: HashMap<String, String> = serde_json::from_str(&locks).unwrap_or_default();
    let mut sets: Vec<(&str, Sql)> = Vec::new();
    for (name, value) in fields {
        if locks.get(name).map(String::as_str) == Some("manual") || value == Sql::Null {
            continue;
        }
        // Ids identify the item; they are not something a scan would overwrite.
        if !matches!(name, "tmdb_id" | "imdb_id") {
            locks.insert(name.to_string(), "tmdb".into());
        }
        sets.push((name, value));
    }
    if let Some((_, Sql::Text(title))) = sets.iter().find(|(k, _)| *k == "title").cloned() {
        let original = match sets.iter().find(|(k, _)| *k == "original_title") {
            Some((_, Sql::Text(t))) => Some(t.clone()),
            _ => tx.query_row("SELECT original_title FROM items WHERE id=?1", [id], |r| r.get::<_, Option<String>>(0))?,
        };
        sets.push(("sort_title", sort_key(&title).into()));
        sets.push(("search", search_key(&[Some(&title), original.as_deref()]).into()));
    }
    sets.push(("locks", serde_json::to_string(&locks)?.into()));
    sets.push(("updated_at", now().into()));
    let sql = format!("UPDATE items SET {} WHERE id=?", sets.iter().map(|(k, _)| format!("{k}=?")).collect::<Vec<_>>().join(", "));
    let mut values: Vec<Sql> = sets.into_iter().map(|(_, v)| v).collect();
    values.push(id.into());
    tx.execute(&sql, params_from_iter(values))?;
    Ok(())
}

fn manual_lock(tx: &Connection, id: i64, field: &str) -> bool {
    tx.query_row("SELECT locks FROM items WHERE id=?1", [id], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|l| serde_json::from_str::<HashMap<String, String>>(&l).ok())
        .is_some_and(|l| l.get(field).map(String::as_str) == Some("manual"))
}

fn year_of(date: &Option<String>) -> Option<i64> {
    date.as_deref().and_then(|d| d.get(0..4)).and_then(|y| y.parse().ok())
}

/// A genre as a heading: TMDB writes some languages' genres in small letters ("боевик").
fn capitalised(name: String) -> String {
    let mut rest = name.chars();
    match rest.next() {
        Some(first) => first.to_uppercase().chain(rest).collect(),
        None => name,
    }
}

/// What a fetch in one language found for a title, kept so that choosing that language again needs no fetch.
#[derive(Default)]
struct Texts<'a> {
    title: Option<&'a str>,
    overview: Option<&'a str>,
    tagline: Option<&'a str>,
    genres: Option<&'a [String]>,
    set_name: Option<&'a str>,
    /// The cast and crew as that language names them.
    credits: Option<&'a [KeptCredit]>,
}

/// Someone a title credits, as a fetch in one language names them: kept with that language's texts, so that
/// choosing the language again puts the names back as well.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct KeptCredit {
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub character: Option<String>,
    #[serde(default)]
    pub tmdb: Option<i64>,
    #[serde(default)]
    pub popularity: Option<f64>,
}

fn keep_texts(tx: &Connection, id: i64, language: &str, t: Texts) -> Result<()> {
    let genres = t.genres.map(serde_json::to_string).transpose()?;
    let credits = t.credits.filter(|c| !c.is_empty()).map(serde_json::to_string).transpose()?;
    tx.execute(
        "INSERT INTO texts(item_id, lang, title, overview, tagline, genres, set_name, saved_at, credits) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(item_id, lang) DO UPDATE SET title=excluded.title, overview=excluded.overview, tagline=excluded.tagline,
           genres=excluded.genres, set_name=excluded.set_name, saved_at=excluded.saved_at, credits=COALESCE(excluded.credits, texts.credits)",
        params![id, language, t.title, t.overview, t.tagline, genres, t.set_name, now(), credits],
    )?;
    Ok(())
}

/// Writes a title's cast and crew, in order, in place of what it had. One person is one row for each way their
/// name is written; a row made for another spelling takes the photo the person already has here. Gives the row
/// of each credit.
fn set_credits(tx: &Connection, id: i64, credits: &[KeptCredit]) -> Result<Vec<i64>> {
    tx.execute("DELETE FROM credits WHERE item_id=?1", [id])?;
    let mut rows = Vec::with_capacity(credits.len());
    for (ord, cr) in credits.iter().enumerate() {
        let pid = person_id(tx, &cr.name)?;
        tx.execute(
            "UPDATE people SET tmdb_id=COALESCE(?1, tmdb_id), popularity=COALESCE(?2, popularity) WHERE id=?3",
            params![cr.tmdb, cr.popularity, pid],
        )?;
        if cr.tmdb.is_some() {
            tx.execute(
                "UPDATE people SET image=(SELECT o.image FROM people o WHERE o.tmdb_id=?1 AND o.image IS NOT NULL ORDER BY o.id LIMIT 1)
                 WHERE id=?2 AND image IS NULL",
                params![cr.tmdb, pid],
            )?;
        }
        tx.execute(
            "INSERT INTO credits(item_id, person_id, role, character, ord) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![id, pid, cr.role, cr.character, ord as i64],
        )?;
        rows.push(pid);
    }
    Ok(rows)
}

/// Takes away the pictures an earlier fetch left that a fetch in `language` replaces: its posters and logos in
/// that language (or in none), and the backdrops, which seldom carry words. Gives the files to delete.
fn replace_fetched_art(tx: &Connection, id: i64, language: &str) -> Result<Vec<String>> {
    const WHICH: &str = "item_id=?1 AND source='tmdb' AND (kind NOT IN ('poster', 'logo') OR lang IS NULL OR lang=?2)";
    let files = {
        let mut stmt = tx.prepare(&format!("SELECT path FROM images WHERE {WHICH}"))?;
        let rows = stmt.query_map(params![id, language], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.execute(&format!("DELETE FROM images WHERE {WHICH}"), params![id, language])?;
    Ok(files)
}

/// A fetched poster or logo is for the language it was fetched in; a backdrop is for any.
fn mark_language(tx: &Connection, image: i64, kind: &str, language: &str) -> Result<()> {
    if matches!(kind, "poster" | "logo") {
        tx.execute("UPDATE images SET lang=?1 WHERE id=?2", params![language, image])?;
    }
    Ok(())
}

/// Puts back what a fetch in `language` found for a title — its name, description, tagline and genres, its cast
/// and crew as that language names them, the name of the set it is in, and the names and descriptions of its
/// seasons and episodes — without asking TMDB.
/// Its posters and logos in that language come first again by themselves. Fields edited by hand stay as they
/// are. False when the title was never fetched in that language.
pub(crate) fn use_kept(tx: &Connection, id: i64, language: &str) -> Result<bool> {
    type Kept = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>);
    let kept: Option<(Kept, Option<String>)> = tx
        .query_row(
            "SELECT title, overview, tagline, genres, set_name, credits FROM texts WHERE item_id=?1 AND lang=?2",
            params![id, language],
            |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?), r.get(5)?)),
        )
        .optional()?;
    let Some(((title, overview, tagline, genres, set_name), credits)) = kept else { return Ok(false) };
    // The cast and crew as this language names them. A fetch from before names were kept left none: the names
    // stay as they are then, in the language they were last fetched in, until the title is fetched again.
    let credits: Vec<KeptCredit> = credits.and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default();
    if !credits.is_empty() && !manual_lock(tx, id, "credits") {
        set_credits(tx, id, &credits)?;
        tx.execute("UPDATE items SET credits_lang=?2 WHERE id=?1", params![id, language])?;
    }
    let no_tagline = tagline.is_none();
    write_fields(tx, id, vec![("title", title.into()), ("overview", overview.into()), ("tagline", tagline.into())])?;
    if no_tagline && !manual_lock(tx, id, "tagline") {
        tx.execute("UPDATE items SET tagline=NULL WHERE id=?1", [id])?;
    }
    let genres: Vec<String> = genres.and_then(|g| serde_json::from_str(&g).ok()).unwrap_or_default();
    if !genres.is_empty() && !manual_lock(tx, id, "genres") {
        set_genres(tx, id, &genres)?;
    }
    let parts: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT t.item_id, t.title, t.overview FROM texts t JOIN items c ON c.id=t.item_id WHERE c.root_id=?1 AND t.lang=?2",
        )?;
        let rows = stmt.query_map(params![id, language], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (part, title, overview) in parts {
        write_fields(tx, part, vec![("title", title.into()), ("overview", overview.into())])?;
    }
    tx.execute("UPDATE items SET meta_lang=?2 WHERE id=?1", params![id, language])?;
    let (kind, set): (String, Option<i64>) =
        tx.query_row("SELECT kind, set_tmdb FROM items WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if kind == "movie" {
        place_in_set(tx, id, set, set_name.as_deref())?;
    }
    Ok(true)
}

/// Fetches a title's details from TMDB and writes them. `asked_language` is a language for this one fetch, where
/// Settings would say another; `by_hand` says a person asked for it, so that it stays when everything else changes
/// language (a language the automatic look-up found for a title is no such choice).
pub(crate) fn fetch_into(app: &AppState, id: i64, tmdb_id: i64, asked_language: Option<&str>, by_hand: bool) -> Result<Value> {
    let info = item_info(&*app.db.get()?, id)?;
    let pick = language_for(app, &info, asked_language)?;
    let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(&pick.tag);
    let d = tmdb.details(info.kind, tmdb_id)?;
    let movie = info.kind == Kind::Movie;
    // TMDB leaves empty what nobody has written in the language asked for. A
    // description in English is worth more than none.
    let mut from_english = 0;
    let overview = s(&d["overview"]).or_else(|| {
        let en = tmdb::english(&d).and_then(|e| s(&e["overview"]));
        from_english += usize::from(en.is_some());
        en
    });

    let title = s(if movie { &d["title"] } else { &d["name"] });
    let tagline = s(&d["tagline"]);
    let original = s(if movie { &d["original_title"] } else { &d["original_name"] }).filter(|o| Some(o) != title.as_ref());
    let date = s(if movie { &d["release_date"] } else { &d["first_air_date"] });
    let studio = s(if movie { &d["production_companies"][0]["name"] } else { &d["networks"][0]["name"] });
    // Every studio, for a search by studio and the studios' collections, with TMDB's id for the studio's own page: a
    // show's networks first.
    let companies: Vec<(String, Option<i64>)> = {
        let mut names: Vec<(String, Option<i64>)> = Vec::new();
        let lists = if movie { vec![&d["production_companies"]] } else { vec![&d["networks"], &d["production_companies"]] };
        for c in lists.into_iter().filter_map(|l| l.as_array()).flatten() {
            if let Some(name) = s(&c["name"]).filter(|n| !names.iter().any(|(m, _)| m == n)) {
                // A show's network is no studio: its id stands for something else at TMDB.
                let id = if movie { c["id"].as_i64() } else { None };
                names.push((name, id));
            }
        }
        names
    };
    let rating = d["vote_average"].as_f64().filter(|r| *r > 0.0);
    let certification = if movie { movie_certification(&d) } else { tv_certification(&d) };
    let imdb = s(&d["imdb_id"]).or_else(|| s(&d["external_ids"]["imdb_id"]));

    // Download artwork before opening a transaction: the network is slow.
    let mut warnings: Vec<String> = Vec::new();
    let mut art: Vec<(&'static str, Vec<u8>)> = Vec::new();
    let mut grab = |kind: &'static str, path: Option<String>, size: &str, art: &mut Vec<(&'static str, Vec<u8>)>| {
        let Some(path) = path else { return };
        match tmdb.image(&path, size) {
            Ok(bytes) => art.push((kind, bytes)),
            Err(e) => warnings.push(format!("{kind}: {}", e.message())),
        }
    };
    let poster = s(&d["poster_path"]);
    let backdrop = s(&d["backdrop_path"]);
    grab("poster", poster, "w780", &mut art);
    grab("backdrop", backdrop.clone(), "w1280", &mut art);
    let more: Vec<String> = d["images"]["backdrops"]
        .as_array()
        .map(|a| a.iter().filter_map(|b| s(&b["file_path"])).filter(|p| Some(p) != backdrop.as_ref()).take(3).collect())
        .unwrap_or_default();
    for p in more {
        grab("backdrop", Some(p), "w1280", &mut art);
    }
    let short = pick.code().to_string();
    let logos = d["images"]["logos"].as_array().cloned().unwrap_or_default();
    let logo = [Some(short.as_str()), Some("en"), None].iter().find_map(|want| {
        logos
            .iter()
            .find(|l| want.is_none() || l["iso_639_1"].as_str() == *want)
            .and_then(|l| s(&l["file_path"]))
            .filter(|p| !p.ends_with(".svg"))
    });
    grab("logo", logo, "w500", &mut art);

    // People: the first twenty cast members, directors and writers.
    struct Credit {
        name: String,
        role: &'static str,
        character: Option<String>,
        tmdb_id: Option<i64>,
        /// How much TMDB's visitors look the person up: part of who gets a collection of their own.
        popularity: Option<f64>,
        photo: Option<Vec<u8>>,
    }
    let mut credits: Vec<Credit> = Vec::new();
    for (n, c) in d["credits"]["cast"].as_array().into_iter().flatten().take(20).enumerate() {
        let Some(name) = s(&c["name"]) else { continue };
        let photo = if n < 12 { s(&c["profile_path"]).and_then(|p| tmdb.image(&p, "w185").ok()) } else { None };
        credits.push(Credit {
            name,
            role: "actor",
            character: s(&c["character"]),
            tmdb_id: c["id"].as_i64(),
            popularity: c["popularity"].as_f64(),
            photo,
        });
    }
    for c in d["credits"]["crew"].as_array().into_iter().flatten() {
        let role = match c["job"].as_str().unwrap_or("") {
            "Director" => "director",
            "Writer" | "Screenplay" | "Story" | "Novel" => "writer",
            _ => continue,
        };
        if let Some(name) = s(&c["name"]) {
            if !credits.iter().any(|x| x.name == name && x.role == role) {
                credits.push(Credit {
                    name,
                    role,
                    character: None,
                    tmdb_id: c["id"].as_i64(),
                    popularity: c["popularity"].as_f64(),
                    photo: None,
                });
            }
        }
    }
    for c in d["created_by"].as_array().into_iter().flatten() {
        if let Some(name) = s(&c["name"]) {
            credits.push(Credit {
                name,
                role: "creator",
                character: None,
                tmdb_id: c["id"].as_i64(),
                popularity: c["popularity"].as_f64(),
                photo: None,
            });
        }
    }
    let genres: Vec<String> = d["genres"].as_array().into_iter().flatten().filter_map(|g| s(&g["name"])).map(capitalised).collect();

    // Seasons and episodes of a show.
    let mut seasons: Vec<(i64, i32, Value, Option<Vec<u8>>)> = Vec::new();
    if !movie {
        let local: Vec<(i64, i32)> = {
            let c = app.db.get()?;
            let mut stmt = c.prepare("SELECT id, index_number FROM items WHERE parent_id=?1 AND kind='season' ORDER BY index_number")?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let english = (pick.code() != "en").then(|| tmdb.clone().in_language(lang::FALLBACK));
        for (season_id, number) in local {
            match tmdb.season(tmdb_id, number) {
                Ok(mut sd) => {
                    // One more request for a season, and only when its episodes lack a name or a description.
                    if let Some(english) = english.as_ref().filter(|_| tmdb::season_has_gaps(&sd)) {
                        match english.season(tmdb_id, number) {
                            Ok(en) => from_english += tmdb::fill_season_gaps(&mut sd, &en),
                            Err(e) => warnings.push(format!("season {number} in English: {}", e.message())),
                        }
                    }
                    let poster = s(&sd["poster_path"]).and_then(|p| tmdb.image(&p, "w500").ok());
                    seasons.push((season_id, number, sd, poster));
                }
                Err(e) => warnings.push(format!("season {number}: {}", e.message())),
            }
        }
    }

    let people_dir = app.cfg.meta_dir().join("people");
    std::fs::create_dir_all(&people_dir)?;
    let mut stale_files: Vec<String> = Vec::new();
    let mut c = app.db.get()?;
    let tx = c.transaction()?;
    write_fields(
        &tx,
        id,
        vec![
            ("title", title.clone().into()),
            ("original_title", original.into()),
            ("overview", overview.clone().into()),
            ("tagline", tagline.clone().into()),
            ("release_date", date.clone().into()),
            ("year", year_of(&date).into()),
            ("rating", rating.into()),
            ("studio", studio.into()),
            ("content_rating", certification.into()),
            ("tmdb_id", tmdb_id.into()),
            ("imdb_id", imdb.into()),
        ],
    )?;
    // A tagline from another language is not left standing where this one has none.
    if tagline.is_none() && !manual_lock(&tx, id, "tagline") {
        tx.execute("UPDATE items SET tagline=NULL WHERE id=?1", [id])?;
    }
    if !genres.is_empty() && !manual_lock(&tx, id, "genres") {
        set_genres(&tx, id, &genres)?;
        tx.execute("UPDATE items SET locks=json_set(locks, '$.genres', 'tmdb') WHERE id=?1", [id])?;
    }
    if !companies.is_empty() && !manual_lock(&tx, id, "studio") {
        tx.execute("DELETE FROM companies WHERE item_id=?1", [id])?;
        for (n, (name, tmdb)) in companies.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO companies(item_id, name, ord, tmdb_id) VALUES(?1, ?2, ?3, ?4)",
                params![id, name, n as i64, tmdb],
            )?;
        }
    }
    let set_name = if movie { s(&d["belongs_to_collection"]["name"]) } else { None };
    let named: Vec<KeptCredit> = credits
        .iter()
        .map(|cr| KeptCredit {
            name: cr.name.clone(),
            role: cr.role.to_string(),
            character: cr.character.clone(),
            tmdb: cr.tmdb_id,
            popularity: cr.popularity,
        })
        .collect();
    keep_texts(
        &tx,
        id,
        &pick.tag,
        Texts {
            title: title.as_deref(),
            overview: overview.as_deref(),
            tagline: tagline.as_deref(),
            genres: Some(&genres),
            set_name: set_name.as_deref(),
            credits: Some(&named),
        },
    )?;
    if !credits.is_empty() && !manual_lock(&tx, id, "credits") {
        let rows = set_credits(&tx, id, &named)?;
        for (cr, pid) in credits.iter().zip(rows) {
            if let Some(bytes) = &cr.photo {
                let path = people_dir.join(format!("{pid}.jpg"));
                if std::fs::write(&path, bytes).is_ok() {
                    tx.execute("UPDATE people SET image=?1 WHERE id=?2", params![crate::util::path_str(&path), pid])?;
                }
            }
        }
        tx.execute("UPDATE items SET locks=json_set(locks, '$.credits', 'tmdb') WHERE id=?1", [id])?;
    }
    // Replace artwork from an earlier fetch in this language; uploads and local files stay, and so do the
    // posters and logos fetched for another language, for when that one is chosen again.
    if !art.is_empty() {
        stale_files.extend(replace_fetched_art(&tx, id, &pick.tag)?);
        for (kind, bytes) in &art {
            match add_image(app, &tx, id, kind, "tmdb", bytes, false) {
                Ok(image) => mark_language(&tx, image, kind, &pick.tag)?,
                Err(e) => warnings.push(format!("{kind}: {e:?}")),
            }
        }
    }
    let mut episodes_updated = 0;
    for (season_id, number, sd, poster) in &seasons {
        let name = s(&sd["name"]).filter(|_| *number != 0);
        let about = s(&sd["overview"]);
        write_fields(
            &tx,
            *season_id,
            vec![("title", name.clone().into()), ("overview", about.clone().into()), ("release_date", s(&sd["air_date"]).into())],
        )?;
        keep_texts(&tx, *season_id, &pick.tag, Texts { title: name.as_deref(), overview: about.as_deref(), ..Texts::default() })?;
        if let Some(bytes) = poster {
            stale_files.extend(replace_fetched_art(&tx, *season_id, &pick.tag)?);
            if let Ok(image) = add_image(app, &tx, *season_id, "poster", "tmdb", bytes, false) {
                mark_language(&tx, image, "poster", &pick.tag)?;
            }
        }
        for e in sd["episodes"].as_array().into_iter().flatten() {
            let Some(ep_number) = e["episode_number"].as_i64() else { continue };
            let ep_id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM items WHERE parent_id=?1 AND kind='episode' AND index_number=?2",
                    params![season_id, ep_number],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(ep_id) = ep_id {
                let air = s(&e["air_date"]);
                let (name, about) = (s(&e["name"]), s(&e["overview"]));
                keep_texts(&tx, ep_id, &pick.tag, Texts { title: name.as_deref(), overview: about.as_deref(), ..Texts::default() })?;
                write_fields(
                    &tx,
                    ep_id,
                    vec![
                        ("title", name.into()),
                        ("overview", about.into()),
                        ("year", year_of(&air).into()),
                        ("release_date", air.into()),
                        ("rating", e["vote_average"].as_f64().filter(|r| *r > 0.0).into()),
                    ],
                )?;
                episodes_updated += 1;
            }
        }
    }
    crate::scan::sync::prune_collections(&tx)?;
    // Which language the details are in now, and the names with them. One asked for by hand for this
    // title is marked, so that a later automatic run does not fetch it again
    // in the language everything else has.
    let by_hand = by_hand && asked_language.map(str::trim).is_some_and(|a| !a.is_empty());
    tx.execute(
        "UPDATE items SET meta_lang=?2, fetch_tried=?3, fetch_note=NULL, meta_lang_chosen=?4, credits_lang=?2 WHERE id=?1",
        params![id, pick.tag, now(), by_hand],
    )?;
    if movie {
        // The set TMDB puts the film in is shown as a series among films: the film joins it, and
        // a series the film's folder makes is called what its films are now called.
        let set = &d["belongs_to_collection"];
        place_in_set(&tx, id, set["id"].as_i64(), s(&set["name"]).as_deref())?;
    }
    tx.commit()?;
    for f in stale_files {
        if std::path::Path::new(&f).starts_with(app.cfg.meta_dir()) {
            let _ = std::fs::remove_file(f);
        }
    }
    // The set the film is in, for its collection's page; and the studios' and directors' collections.
    if let Some(set) = d["belongs_to_collection"]["id"].as_i64().filter(|_| movie) {
        crate::sets::after_film(app, set, &pick.tag);
    }
    app.smart.touch();
    Ok(json!({
        "ok": true,
        "title": title,
        "language": pick.tag,
        "language_name": lang::name(&pick.tag),
        // How many pieces of text TMDB did not have in that language and were taken in English.
        "from_english": from_english,
        "images": art.len(),
        "people": credits.len(),
        "episodes": episodes_updated,
        "warnings": warnings,
    }))
}

// ───────────────────────── extras and theme music ─────────────────────────

#[derive(Deserialize)]
pub struct PullQuery {
    /// `1` or `true`: ask TMDB and the theme database again instead of using the remembered answer.
    refresh: Option<String>,
}

/// What can be pulled for a title, and what it already has.
pub async fn pull_list(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<PullQuery>) -> Result<Json<Value>> {
    let out = tokio::task::spawn_blocking(move || -> Result<Value> {
        let listing = app.pull.listing(id, matches!(q.refresh.as_deref(), Some("1" | "true")))?;
        let have = app.pull.have(id)?;
        // The first trailer is the one most people want; the rest is a choice.
        let videos: Vec<Value> = listing
            .videos
            .iter()
            .enumerate()
            .map(|(n, v)| {
                let mut j = json!(v);
                j["have"] = json!(have.contains(&v.key));
                j["suggested"] = json!(n == 0 && v.extra_type == "trailer");
                j
            })
            .collect();
        let ytdlp = crate::media::tools::ytdlp_version(&app.cfg.ytdlp);
        app.tools.write().unwrap().ytdlp = ytdlp.clone();
        Ok(json!({
            "videos": videos,
            "theme": listing.theme.as_ref().map(|key| json!({ "key": key, "have": have.contains(key) })),
            "notes": listing.notes,
            "downloader": ytdlp,
            "jobs": app.pull.jobs(Some(id)),
        }))
    })
    .await??;
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct PullBody {
    #[serde(default)]
    videos: Vec<String>,
    #[serde(default)]
    theme: bool,
}

pub async fn pull_start(State(app): State<AppState>, Path(id): Path<i64>, Json(b): Json<PullBody>) -> Result<Json<Value>> {
    let jobs = tokio::task::spawn_blocking(move || -> Result<Vec<crate::pull::Job>> {
        // Names and kinds come from the server's own lookup, never from the request.
        let listing = app.pull.listing(id, false)?;
        let mut wanted = Vec::new();
        for key in &b.videos {
            let v = listing
                .videos
                .iter()
                .find(|v| v.key == *key)
                .ok_or_else(|| AppError::bad("that video is not in the list for this title"))?;
            wanted.push(crate::pull::Wanted {
                what: "video",
                key: v.key.clone(),
                name: v.name.clone(),
                extra_type: v.extra_type.to_string(),
            });
        }
        if b.theme {
            let key = listing.theme.clone().ok_or_else(|| AppError::bad("the theme database has no music for this title"))?;
            wanted.push(crate::pull::Wanted { what: "theme", key, name: "Theme music".into(), extra_type: "theme".into() });
        }
        if wanted.is_empty() {
            return Err(AppError::bad("choose something to pull"));
        }
        if crate::media::tools::ytdlp_version(&app.cfg.ytdlp).is_none() {
            return Err(AppError::unavailable("yt-dlp is not installed on the server; it is needed to download trailers and music"));
        }
        app.pull.enqueue(id, wanted)
    })
    .await??;
    Ok(Json(json!({ "ok": true, "queued": jobs })))
}

#[derive(Deserialize)]
pub struct JobsQuery {
    item: Option<i64>,
}

pub async fn pull_jobs(State(app): State<AppState>, Query(q): Query<JobsQuery>) -> Json<Value> {
    Json(json!({ "jobs": app.pull.jobs(q.item) }))
}

/// Removes an extra or theme the server pulled. Files from your library are never touched.
pub async fn pull_remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let item = super::blocking(|| app.pull.remove(id))?;
    let payload = super::blocking(|| app.db.get().map(|c| item_event(&c, item)).unwrap_or(Value::Null));
    app.events.emit("item.updated", payload);
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn a_language_fetched_before_comes_back_without_tmdb() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let mut c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Movies', 'movies', 0)", []).unwrap();
        c.execute(
            "INSERT INTO items(id, library_id, kind, path, title, sort_title, search, tagline, meta_lang, set_tmdb, added_at, updated_at)
             VALUES(7, 1, 'movie', 'Terminator 2.mkv', 'Терминатор 2', 'терминатор 2', 'терминатор 2', 'Та же марка.', 'ru-RU', 8945, 0, 0)",
            [],
        )
        .unwrap();
        let tx = c.transaction().unwrap();
        let credit = |name: &str, role: &str, tmdb: i64| KeptCredit {
            name: name.into(),
            role: role.into(),
            character: (role == "actor").then(|| "T-800".to_string()),
            tmdb: Some(tmdb),
            popularity: Some(30.0),
        };
        let russian_names = vec![credit("Арнольд Шварценеггер", "actor", 1100), credit("Джеймс Кэмерон", "director", 2710)];
        let english_names = vec![credit("Arnold Schwarzenegger", "actor", 1100), credit("James Cameron", "director", 2710)];
        for (language, title, tagline, genres, set, names) in [
            (
                "ru-RU",
                "Терминатор 2: Судный день",
                Some("Та же марка."),
                vec!["Боевик".to_string()],
                "Терминатор (Коллекция)",
                &russian_names,
            ),
            ("en-US", "Terminator 2: Judgment Day", None, vec!["Action".to_string()], "The Terminator Collection", &english_names),
        ] {
            keep_texts(
                &tx,
                7,
                language,
                Texts {
                    title: Some(title),
                    overview: Some("…"),
                    tagline,
                    genres: Some(&genres),
                    set_name: Some(set),
                    credits: Some(names),
                },
            )
            .unwrap();
        }
        // As the Russian fetch left it: the cast named in Russian, with a photo.
        set_credits(&tx, 7, &russian_names).unwrap();
        tx.execute("UPDATE people SET image='/people/arnold.jpg' WHERE tmdb_id=1100", []).unwrap();
        tx.execute("UPDATE items SET credits_lang='ru-RU' WHERE id=7", []).unwrap();
        let cast = |tx: &Connection| -> Vec<(String, String, Option<String>, Option<String>)> {
            let mut stmt = tx
                .prepare("SELECT pe.name, cr.role, cr.character, pe.image FROM credits cr JOIN people pe ON pe.id=cr.person_id WHERE cr.item_id=7 ORDER BY cr.ord")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
        };
        // Posters fetched for both languages: the one in the title's language is shown.
        for (n, language) in [(1, "ru-RU"), (2, "en-US")] {
            tx.execute(
                "INSERT INTO images(id, item_id, kind, source, prio, path, lang) VALUES(?1, 7, 'poster', 'tmdb', 2, ?2, ?3)",
                params![n, format!("/p{n}.jpg"), language],
            )
            .unwrap();
        }
        let poster = |tx: &Connection| -> i64 {
            tx.query_row(
                &format!("SELECT m.id FROM images m WHERE m.item_id=7 AND m.kind='poster' ORDER BY m.selected DESC, m.prio, {}, m.ord, m.id LIMIT 1", crate::model::IN_ITS_LANGUAGE),
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(poster(&tx), 1);

        assert!(use_kept(&tx, 7, "en-US").unwrap());
        let (title, tagline, language): (String, Option<String>, String) =
            tx.query_row("SELECT title, tagline, meta_lang FROM items WHERE id=7", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(title, "Terminator 2: Judgment Day");
        assert_eq!(tagline, None, "the Russian tagline does not stay under an English title");
        assert_eq!(language, "en-US");
        let genre: String = tx.query_row("SELECT name FROM genres WHERE item_id=7", [], |r| r.get(0)).unwrap();
        assert_eq!(genre, "Action");
        let set: String = tx
            .query_row("SELECT c.name FROM collections c JOIN collection_items ci ON ci.collection_id=c.id WHERE ci.item_id=7", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(set, "The Terminator");
        assert_eq!(poster(&tx), 2);
        // The cast is named in English with the title, each keeping their part and the photo they had.
        assert_eq!(
            cast(&tx),
            vec![
                ("Arnold Schwarzenegger".into(), "actor".into(), Some("T-800".into()), Some("/people/arnold.jpg".into())),
                ("James Cameron".into(), "director".into(), None, None),
            ]
        );
        let names_in: String = tx.query_row("SELECT credits_lang FROM items WHERE id=7", [], |r| r.get(0)).unwrap();
        assert_eq!(names_in, "en-US");

        // And back, still without asking anyone; a language never fetched is not there to take.
        assert!(use_kept(&tx, 7, "ru-RU").unwrap());
        let title: String = tx.query_row("SELECT title FROM items WHERE id=7", [], |r| r.get(0)).unwrap();
        assert_eq!(title, "Терминатор 2: Судный день");
        assert_eq!(poster(&tx), 1);
        assert_eq!(cast(&tx)[0].0, "Арнольд Шварценеггер");
        assert!(!use_kept(&tx, 7, "de-DE").unwrap());

        // Texts kept by an earlier version have no names with them: the names stay, and the title says they are
        // in another language than its texts, which is what gets it fetched again.
        tx.execute("UPDATE texts SET credits=NULL WHERE item_id=7 AND lang='en-US'", []).unwrap();
        assert!(use_kept(&tx, 7, "en-US").unwrap());
        assert_eq!(cast(&tx)[0].0, "Арнольд Шварценеггер");
        let (texts_in, names_in): (String, String) =
            tx.query_row("SELECT meta_lang, credits_lang FROM items WHERE id=7", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((texts_in.as_str(), names_in.as_str()), ("en-US", "ru-RU"));
        // Names someone typed are theirs: no language puts others in their place.
        tx.execute("UPDATE items SET locks=json_set(locks, '$.credits', 'manual') WHERE id=7", []).unwrap();
        assert!(use_kept(&tx, 7, "ru-RU").unwrap());
        assert!(use_kept(&tx, 7, "en-US").unwrap());
        assert_eq!(cast(&tx)[0].0, "Арнольд Шварценеггер");
    }
}
