//! What televisions see of the library: each library of films, shows or home
//! videos as a folder (shows open into seasons and those into episodes), the
//! collections, and the newest titles; never anything of a library of photos,
//! and no title someone hid.
//!
//! Folders and films have short ids: `0` the top, `L3` a library, `F12` a
//! show, season or folder, `I45` something that plays, `C` the collections,
//! `K7` one collection and `R` the newest.

use super::upnp::esc;
use crate::model::{self, FileRow};
use crate::scan::probe::Probe;
use rusqlite::{params, Connection, OptionalExtension};

/// The kinds of item that play.
const PLAYABLE: [&str; 3] = ["movie", "episode", "video"];
/// What a television is shown at all: nothing hidden, no photos, and something that plays only when its
/// file is there.
/// A title that asks for the adult PIN is left out too: a television without the app has nowhere to enter it.
const VISIBLE: &str = "i.hidden=0 AND i.kind<>'photo'
    AND (i.kind NOT IN ('movie','episode','video') OR EXISTS(SELECT 1 FROM files f WHERE f.item_id=i.id AND f.role='main'))
    AND pin_locked(i.content_rating, i.pin, (SELECT o.content_rating FROM items o WHERE o.id=i.root_id),
                   (SELECT o.pin FROM items o WHERE o.id=i.root_id))=0";
/// How many of the newest titles the newest folder holds.
const NEWEST: i64 = 60;

/// One of the server's folders or titles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Id {
    Root,
    Library(i64),
    Folder(i64),
    Item(i64),
    Collections,
    Collection(i64),
    Newest,
}

impl Id {
    pub fn parse(text: &str) -> Option<Id> {
        let text = text.trim();
        let num = |rest: &str| rest.parse::<i64>().ok().filter(|n| *n > 0);
        Some(match text {
            "0" => Id::Root,
            "C" => Id::Collections,
            "R" => Id::Newest,
            _ => {
                let (head, rest) = text.split_at(text.char_indices().nth(1).map(|(i, _)| i).unwrap_or(text.len()));
                match head {
                    "L" => Id::Library(num(rest)?),
                    "F" => Id::Folder(num(rest)?),
                    "I" => Id::Item(num(rest)?),
                    "K" => Id::Collection(num(rest)?),
                    _ => return None,
                }
            }
        })
    }

    pub fn text(&self) -> String {
        match self {
            Id::Root => "0".into(),
            Id::Library(n) => format!("L{n}"),
            Id::Folder(n) => format!("F{n}"),
            Id::Item(n) => format!("I{n}"),
            Id::Collections => "C".into(),
            Id::Collection(n) => format!("K{n}"),
            Id::Newest => "R".into(),
        }
    }
}

/// What the answers need from outside the database.
pub struct Ctx<'a> {
    /// Where the server's addresses start, as the television reached it: `http://192.168.2.10:8321`.
    pub base: &'a str,
    /// The server's name, for the top folder.
    pub name: &'a str,
    /// Whether ffmpeg can make the stream every television plays.
    pub convert: bool,
    /// The language subtitles are preferred in: `ru`, or empty.
    pub language: &'a str,
    /// The names of the folders the server makes itself.
    pub words: Words,
}

/// The names of the server's own folders, in the language of the server's titles.
#[derive(Clone, Copy, Debug)]
pub struct Words {
    pub collections: &'static str,
    pub newest: &'static str,
}

impl Words {
    pub fn for_language(tag: &str) -> Words {
        if tag.starts_with("ru") {
            Words { collections: "Коллекции", newest: "Новое" }
        } else {
            Words { collections: "Collections", newest: "Recently added" }
        }
    }
}

/// Why a browse cannot be answered.
#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    /// No such folder or title: UPnP's 701.
    NoSuchObject,
    /// The database failed.
    Failed(String),
}

impl From<rusqlite::Error> for Missing {
    fn from(e: rusqlite::Error) -> Missing {
        Missing::Failed(e.to_string())
    }
}

/// A page of an answer: the DIDL-Lite, how many it holds and how many there are in all.
#[derive(Debug)]
pub struct Page {
    pub didl: String,
    pub returned: usize,
    pub total: usize,
}

#[derive(Clone, Debug)]
struct Row {
    id: i64,
    library: i64,
    parent: Option<i64>,
    kind: String,
    title: String,
    year: Option<i64>,
    release: Option<String>,
    overview: Option<String>,
    index: Option<i64>,
    index_end: Option<i64>,
}

const ROW_COLS: &str = "i.id, i.library_id, i.parent_id, i.kind, i.title, i.year, i.release_date, i.overview, i.index_number, i.index_end";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        library: r.get(1)?,
        parent: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        year: r.get(5)?,
        release: r.get(6)?,
        overview: r.get(7)?,
        index: r.get(8)?,
        index_end: r.get(9)?,
    })
}

/// A folder as a television lists it.
#[derive(Debug)]
struct Folder {
    id: String,
    parent: String,
    title: String,
    count: i64,
    art: Option<i64>,
}

enum Object {
    Folder(Folder),
    Title { row: Row, parent: String },
}

/// SQLite's LIMIT and OFFSET for a page; a count of 0 asks for everything.
fn window(start: usize, count: usize) -> (i64, i64) {
    (if count == 0 { -1 } else { count as i64 }, start as i64)
}

fn libraries(c: &Connection) -> rusqlite::Result<Vec<Folder>> {
    let mut stmt = c.prepare(&format!(
        "SELECT l.id, l.name, (SELECT COUNT(*) FROM items i WHERE i.library_id=l.id AND i.parent_id IS NULL AND {VISIBLE})
         FROM libraries l WHERE l.kind<>'photos' ORDER BY l.name COLLATE NOCASE, l.id"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(Folder { id: format!("L{}", r.get::<_, i64>(0)?), parent: "0".into(), title: r.get(1)?, count: r.get(2)?, art: None })
    })?;
    rows.collect()
}

fn collection_count(c: &Connection) -> rusqlite::Result<i64> {
    c.query_row(
        &format!(
            "SELECT COUNT(DISTINCT ci.collection_id) FROM collection_items ci JOIN items i ON i.id=ci.item_id
             JOIN libraries l ON l.id=i.library_id WHERE l.kind<>'photos' AND {VISIBLE}"
        ),
        [],
        |r| r.get(0),
    )
}

fn newest_count(c: &Connection) -> rusqlite::Result<i64> {
    let n: i64 = c.query_row(
        &format!("SELECT COUNT(*) FROM items i JOIN libraries l ON l.id=i.library_id WHERE l.kind<>'photos' AND i.kind IN ('movie','episode','video') AND {VISIBLE}"),
        [],
        |r| r.get(0),
    )?;
    Ok(n.min(NEWEST))
}

/// The folders at the top: the libraries, then the collections and the newest when there are any.
fn top(c: &Connection, ctx: &Ctx) -> rusqlite::Result<Vec<Folder>> {
    let mut out = libraries(c)?;
    let collections = collection_count(c)?;
    if collections > 0 {
        out.push(Folder { id: "C".into(), parent: "0".into(), title: ctx.words.collections.into(), count: collections, art: None });
    }
    let newest = newest_count(c)?;
    if newest > 0 {
        out.push(Folder { id: "R".into(), parent: "0".into(), title: ctx.words.newest.into(), count: newest, art: None });
    }
    Ok(out)
}

/// How many folders and titles a folder-like title (a show, a season) holds.
fn child_count(c: &Connection, id: i64) -> rusqlite::Result<i64> {
    c.query_row(&format!("SELECT COUNT(*) FROM items i WHERE i.parent_id=?1 AND {VISIBLE}"), [id], |r| r.get(0))
}

fn object(row: Row, parent: String, c: &Connection) -> rusqlite::Result<Object> {
    if PLAYABLE.contains(&row.kind.as_str()) {
        return Ok(Object::Title { row, parent });
    }
    let count = child_count(c, row.id)?;
    Ok(Object::Folder(Folder { id: format!("F{}", row.id), parent, title: row.title.clone(), count, art: Some(row.id) }))
}

/// Where a title sits when nothing else says: in its parent folder, or at the top of its library.
fn home_of(row: &Row) -> String {
    match row.parent {
        Some(p) => format!("F{p}"),
        None => format!("L{}", row.library),
    }
}

/// Whether a television may see a title or folder at all.
pub fn shown(c: &Connection, id: i64) -> bool {
    visible_row(c, id).ok().flatten().is_some()
}

fn visible_row(c: &Connection, id: i64) -> rusqlite::Result<Option<Row>> {
    c.query_row(
        &format!("SELECT {ROW_COLS} FROM items i JOIN libraries l ON l.id=i.library_id WHERE i.id=?1 AND l.kind<>'photos' AND {VISIBLE}"),
        [id],
        row,
    )
    .optional()
}

fn rows(c: &Connection, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = c.prepare(sql)?;
    let out = stmt.query_map(args, row)?.collect();
    out
}

/// A folder or title by itself, for BrowseMetadata.
fn metadata(c: &Connection, ctx: &Ctx, id: &Id) -> Result<Object, Missing> {
    let folder = |id: &str, parent: &str, title: &str, count: i64| {
        Object::Folder(Folder { id: id.into(), parent: parent.into(), title: title.into(), count, art: None })
    };
    Ok(match id {
        Id::Root => folder("0", "-1", ctx.name, top(c, ctx)?.len() as i64),
        Id::Library(_) => libraries(c)?.into_iter().find(|f| f.id == id.text()).map(Object::Folder).ok_or(Missing::NoSuchObject)?,
        Id::Collections => folder("C", "0", ctx.words.collections, collection_count(c)?),
        Id::Newest => folder("R", "0", ctx.words.newest, newest_count(c)?),
        Id::Collection(n) => {
            let (name, count) = collection_head(c, *n)?.ok_or(Missing::NoSuchObject)?;
            folder(&id.text(), "C", &name, count)
        }
        Id::Folder(n) | Id::Item(n) => {
            let row = visible_row(c, *n)?.ok_or(Missing::NoSuchObject)?;
            let playable = PLAYABLE.contains(&row.kind.as_str());
            if playable != matches!(id, Id::Item(_)) {
                return Err(Missing::NoSuchObject);
            }
            let parent = home_of(&row);
            object(row, parent, c)?
        }
    })
}

fn collection_head(c: &Connection, id: i64) -> rusqlite::Result<Option<(String, i64)>> {
    c.query_row(
        &format!(
            "SELECT co.name, (SELECT COUNT(*) FROM collection_items ci JOIN items i ON i.id=ci.item_id JOIN libraries l ON l.id=i.library_id
                              WHERE ci.collection_id=co.id AND l.kind<>'photos' AND {VISIBLE})
             FROM collections co WHERE co.id=?1"
        ),
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map(|found| found.filter(|(_, n)| *n > 0))
}

/// What a folder holds, a page of it, and how much it holds in all.
fn children(c: &Connection, ctx: &Ctx, id: &Id, start: usize, count: usize) -> Result<(Vec<Object>, usize), Missing> {
    let (limit, offset) = window(start, count);
    let page = |all: Vec<Object>| -> (Vec<Object>, usize) {
        let total = all.len();
        let end = if count == 0 { total } else { (start + count).min(total) };
        (all.into_iter().skip(start).take(end.saturating_sub(start)).collect(), total)
    };
    Ok(match id {
        Id::Root => page(top(c, ctx)?.into_iter().map(Object::Folder).collect()),
        Id::Library(n) => {
            if !libraries(c)?.iter().any(|f| f.id == id.text()) {
                return Err(Missing::NoSuchObject);
            }
            let total: i64 = c.query_row(
                &format!("SELECT COUNT(*) FROM items i WHERE i.library_id=?1 AND i.parent_id IS NULL AND {VISIBLE}"),
                [n],
                |r| r.get(0),
            )?;
            let list = rows(
                c,
                &format!(
                    "SELECT {ROW_COLS} FROM items i WHERE i.library_id=?1 AND i.parent_id IS NULL AND {VISIBLE}
                     ORDER BY i.sort_title, i.id LIMIT ?2 OFFSET ?3"
                ),
                params![n, limit, offset],
            )?;
            let objects = list.into_iter().map(|r| object(r, id.text(), c)).collect::<rusqlite::Result<_>>()?;
            (objects, total as usize)
        }
        Id::Folder(n) => {
            let Some(me) = visible_row(c, *n)? else { return Err(Missing::NoSuchObject) };
            if PLAYABLE.contains(&me.kind.as_str()) {
                return Err(Missing::NoSuchObject);
            }
            let total = child_count(c, *n)?;
            let list = rows(
                c,
                &format!(
                    "SELECT {ROW_COLS} FROM items i WHERE i.parent_id=?1 AND {VISIBLE}
                     ORDER BY COALESCE(i.index_number, 0), COALESCE(i.taken_at, 0), i.sort_title, i.id LIMIT ?2 OFFSET ?3"
                ),
                params![n, limit, offset],
            )?;
            let objects = list.into_iter().map(|r| object(r, id.text(), c)).collect::<rusqlite::Result<_>>()?;
            (objects, total as usize)
        }
        Id::Collections => {
            let mut stmt = c.prepare(&format!(
                "SELECT co.id, co.name, COUNT(*) FROM collections co JOIN collection_items ci ON ci.collection_id=co.id
                 JOIN items i ON i.id=ci.item_id JOIN libraries l ON l.id=i.library_id
                 WHERE l.kind<>'photos' AND {VISIBLE} GROUP BY co.id
                 ORDER BY CASE co.kind WHEN 'series' THEN 0 WHEN 'custom' THEN 1 WHEN 'studio' THEN 2 WHEN 'director' THEN 3 ELSE 4 END,
                          co.name COLLATE NOCASE, co.id"
            ))?;
            let all = stmt
                .query_map([], |r| {
                    Ok(Object::Folder(Folder {
                        id: format!("K{}", r.get::<_, i64>(0)?),
                        parent: "C".into(),
                        title: r.get(1)?,
                        count: r.get(2)?,
                        art: None,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            page(all)
        }
        Id::Collection(n) => {
            let Some((_, total)) = collection_head(c, *n)? else { return Err(Missing::NoSuchObject) };
            let list = rows(
                c,
                &format!(
                    "SELECT {ROW_COLS} FROM collection_items ci JOIN items i ON i.id=ci.item_id JOIN libraries l ON l.id=i.library_id
                     WHERE ci.collection_id=?1 AND l.kind<>'photos' AND {VISIBLE}
                     ORDER BY COALESCE(i.release_date, i.year || '-12-31', '9999'), i.sort_title, i.id LIMIT ?2 OFFSET ?3"
                ),
                params![n, limit, offset],
            )?;
            let objects = list.into_iter().map(|r| object(r, id.text(), c)).collect::<rusqlite::Result<_>>()?;
            (objects, total as usize)
        }
        Id::Newest => {
            let list = rows(
                c,
                &format!(
                    "SELECT {ROW_COLS} FROM items i JOIN libraries l ON l.id=i.library_id
                     WHERE l.kind<>'photos' AND i.kind IN ('movie','episode','video') AND {VISIBLE}
                     ORDER BY i.added_at DESC, i.id DESC LIMIT ?1"
                ),
                [NEWEST],
            )?;
            page(list.into_iter().map(|r| Object::Title { row: r, parent: "R".into() }).collect())
        }
        Id::Item(_) => return Err(Missing::NoSuchObject),
    })
}

/// Answers a Browse: the object itself (`children == false`), or a page of what it holds.
pub fn browse(c: &Connection, ctx: &Ctx, object: &str, children_wanted: bool, start: usize, count: usize) -> Result<Page, Missing> {
    let id = Id::parse(object).ok_or(Missing::NoSuchObject)?;
    let (objects, total) = if children_wanted { children(c, ctx, &id, start, count)? } else { (vec![metadata(c, ctx, &id)?], 1) };
    let mut didl = String::from(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" xmlns:dlna=\"urn:schemas-dlna-org:metadata-1-0/\" xmlns:sec=\"http://www.sec.co.kr/\">",
    );
    let mut returned = 0;
    for o in &objects {
        match o {
            Object::Folder(f) => {
                didl.push_str(&folder_xml(f, ctx));
                returned += 1;
            }
            Object::Title { row, parent } => {
                // A title whose file went away since the list was read is left out.
                if let Some(file) = model::main_file(c, row.id)? {
                    let genres = genres(c, row.id)?;
                    didl.push_str(&title_xml(row, parent, &file, &genres, ctx));
                    returned += 1;
                }
            }
        }
    }
    didl.push_str("</DIDL-Lite>");
    Ok(Page { didl, returned, total })
}

fn genres(c: &Connection, item: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = c.prepare_cached("SELECT name FROM genres WHERE item_id=?1 ORDER BY name LIMIT 3")?;
    let out = stmt.query_map([item], |r| r.get(0))?.collect();
    out
}

fn folder_xml(f: &Folder, ctx: &Ctx) -> String {
    let art = f
        .art
        .map(|item| format!("<upnp:albumArtURI dlna:profileID=\"JPEG_TN\">{}/dlna/art/{item}/poster.jpg</upnp:albumArtURI>", ctx.base))
        .unwrap_or_default();
    format!(
        "<container id=\"{}\" parentID=\"{}\" restricted=\"1\" searchable=\"0\" childCount=\"{}\"><dc:title>{}</dc:title>\
         <upnp:class>object.container.storageFolder</upnp:class>{art}</container>",
        esc(&f.id),
        esc(&f.parent),
        f.count,
        esc(&f.title)
    )
}

/// How long a film runs, as DIDL-Lite writes it: `2:05:31.000`.
pub fn clock(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// The type a file is offered as, by its extension: the names televisions know.
pub fn mime_of(path: &str) -> &'static str {
    match crate::scan::names::ext_of(std::path::Path::new(path)).as_str() {
        "mkv" | "mk3d" => "video/x-matroska",
        "mp4" | "m4v" | "mov" => "video/mp4",
        "ts" | "mts" | "tp" | "trp" => "video/mpeg",
        "m2ts" => "video/vnd.dlna.mpeg-tts",
        "avi" | "divx" | "xvid" => "video/x-msvideo",
        "webm" => "video/webm",
        "wmv" | "asf" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "3gp" => "video/3gpp",
        "ogv" => "video/ogg",
        _ => "video/mpeg",
    }
}

/// DLNA's terms for a file sent as it is: byte ranges asked for are answered, so a television can jump.
pub const AS_IT_IS: &str = "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";
/// DLNA's terms for the converted stream: a television jumps by time, and the server starts converting there.
pub const CONVERTED: &str = "DLNA.ORG_OP=10;DLNA.ORG_CI=1;DLNA.ORG_FLAGS=01700000000000000000000000000000";

/// Whether televisions in general play a file as it is: H.264 (8-bit), HEVC, MPEG-2 or MPEG-4 video at
/// most 4K, with sound in a format they decode. Anything else is offered converted first.
pub fn plays_as_it_is(probe: &Probe) -> bool {
    let Some(v) = &probe.video else { return false };
    let video = match v.codec.as_str() {
        "h264" => v.bit_depth <= 8,
        "hevc" | "mpeg2video" | "mpeg4" | "msmpeg4v3" | "vc1" | "mpeg1video" => true,
        _ => false,
    };
    let sound = probe.audio.iter().find(|a| a.default).or(probe.audio.first()).is_none_or(|a| {
        matches!(a.codec.as_str(), "aac" | "ac3" | "eac3" | "mp3" | "mp2" | "flac" | "wmav2" | "alac") || a.codec.starts_with("pcm_")
    });
    video && sound && v.width <= 4096 && v.height <= 2304
}

fn title_xml(row: &Row, parent: &str, file: &FileRow, genres: &[String], ctx: &Ctx) -> String {
    let base = ctx.base;
    let title = match (row.kind.as_str(), row.index, row.index_end) {
        ("episode", Some(a), Some(b)) if b > a => format!("{a}–{b}. {}", row.title),
        ("episode", Some(a), _) => format!("{a}. {}", row.title),
        _ => row.title.clone(),
    };
    let class = if row.kind == "movie" { "object.item.videoItem.movie" } else { "object.item.videoItem" };
    let mut out = format!(
        "<item id=\"I{}\" parentID=\"{}\" restricted=\"1\"><dc:title>{}</dc:title><upnp:class>{class}</upnp:class>",
        row.id,
        esc(parent),
        esc(&title)
    );
    let date = row.release.clone().filter(|d| d.len() >= 10).or_else(|| row.year.map(|y| format!("{y:04}-01-01")));
    if let Some(d) = date {
        out.push_str(&format!("<dc:date>{}</dc:date>", esc(&d[..10])));
    }
    for g in genres {
        out.push_str(&format!("<upnp:genre>{}</upnp:genre>", esc(g)));
    }
    if let Some(text) = row.overview.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        // Televisions show a few lines: a long story is cut at a word.
        let mut short: String = text.chars().take(400).collect();
        if short.len() < text.len() {
            if let Some(cut) = short.rfind(' ') {
                short.truncate(cut);
            }
            short.push('…');
        }
        out.push_str(&format!("<dc:description>{}</dc:description>", esc(&short)));
    }
    out.push_str(&format!("<upnp:albumArtURI dlna:profileID=\"JPEG_TN\">{base}/dlna/art/{}/poster.jpg</upnp:albumArtURI>", row.id));

    let probe = file.probe.clone().unwrap_or_default();
    let mut attrs = String::new();
    if probe.duration > 0.0 {
        attrs.push_str(&format!(" duration=\"{}\"", clock(probe.duration)));
    }
    if let Some(v) = &probe.video {
        attrs.push_str(&format!(" resolution=\"{}x{}\"", v.width, v.height));
    }
    if let Some(a) = probe.audio.iter().find(|a| a.default).or(probe.audio.first()) {
        attrs.push_str(&format!(" nrAudioChannels=\"{}\"", a.channels));
    }
    let direct = format!(
        "<res protocolInfo=\"http-get:*:{}:{AS_IT_IS}\" size=\"{}\"{attrs}{}>{base}/dlna/media/{}/film.{}</res>",
        mime_of(&file.path),
        file.size.max(0),
        if probe.bitrate > 0 { format!(" bitrate=\"{}\"", probe.bitrate / 8) } else { String::new() },
        file.id,
        esc(&crate::scan::names::ext_of(std::path::Path::new(&file.path))).chars().filter(char::is_ascii_alphanumeric).collect::<String>(),
    );
    let converted = ctx.convert.then(|| {
        let duration = if probe.duration > 0.0 { format!(" duration=\"{}\"", clock(probe.duration)) } else { String::new() };
        format!("<res protocolInfo=\"http-get:*:video/mpeg:{CONVERTED}\"{duration}>{base}/dlna/media/{}/tv.ts</res>", file.id)
    });
    match converted {
        // A television takes the first it can play: a file it most likely cannot play is offered converted first.
        Some(conv) if !plays_as_it_is(&probe) => {
            out.push_str(&conv);
            out.push_str(&direct);
        }
        Some(conv) => {
            out.push_str(&direct);
            out.push_str(&conv);
        }
        None => out.push_str(&direct),
    }
    if let Some(n) = subtitles_for(file, ctx.language) {
        let url = format!("{base}/dlna/subs/{}/{n}.srt", file.id);
        out.push_str(&format!(
            "<res protocolInfo=\"http-get:*:text/srt:*\">{url}</res><sec:CaptionInfoEx sec:type=\"srt\">{url}</sec:CaptionInfoEx>"
        ));
    }
    out.push_str("</item>");
    out
}

/// The subtitles beside a film that a television is told about: SubRip ones, in the preferred language when
/// there are such, never ones that only translate signs.
pub fn subtitles_for(file: &FileRow, language: &str) -> Option<usize> {
    let srt: Vec<(usize, &crate::scan::walk::Sidecar)> =
        file.sidecars.iter().enumerate().filter(|(_, s)| s.format.eq_ignore_ascii_case("srt") && !s.forced).collect();
    let same = |s: &crate::scan::walk::Sidecar| {
        !language.is_empty()
            && s.lang.as_deref().is_some_and(|l| l.get(..2).is_some_and(|l| l.eq_ignore_ascii_case(&language[..2.min(language.len())])))
    };
    srt.iter().find(|(_, s)| same(s)).or(srt.first()).map(|(n, _)| *n)
}

/// A number that changes whenever the library does, so televisions know to read it again.
pub fn update_id(c: &Connection) -> u32 {
    c.query_row("SELECT COALESCE(MAX(updated_at), 0) + COUNT(*) FROM items", [], |r| r.get::<_, i64>(0))
        .map(|n| (n.rem_euclid(1 << 32)) as u32)
        .unwrap_or(0)
}

/// The id of the poster or picture that stands for a title, a show or a season, if it has one of its own.
pub fn poster_of(c: &Connection, item: i64) -> rusqlite::Result<Option<String>> {
    c.query_row(
        &format!(
            "SELECT path FROM images m WHERE item_id=?1 AND kind IN ('poster','thumb')
             ORDER BY (kind='poster') DESC, selected DESC, prio, {}, ord, id LIMIT 1",
            crate::model::IN_ITS_LANGUAGE
        ),
        [item],
        |r| r.get(0),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, std::sync::Arc<crate::db::Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("k.db")).unwrap();
        db.get()
            .unwrap()
            .execute_batch(
                "INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Films', 'movies', 0), (2, 'Photos', 'photos', 0), (3, 'Shows', 'shows', 0);
                 INSERT INTO items(id, library_id, kind, path, title, sort_title, search, year, overview, added_at, updated_at) VALUES
                   (10, 1, 'movie', 'a', 'Stalker & Co', 'stalker', '', 1979, 'A guide leads two men into the Zone.', 1, 1),
                   (11, 1, 'movie', 'b', 'Hidden', 'hidden', '', 2000, NULL, 2, 2),
                   (12, 1, 'movie', 'c', 'No file', 'no file', '', 2001, NULL, 3, 3),
                   (13, 1, 'movie', 'd', 'Andrei Rublev', 'andrei rublev', '', 1966, NULL, 9, 9),
                   (20, 2, 'photo', 'p', 'Photo', 'photo', '', NULL, NULL, 4, 4),
                   (30, 3, 'show', 's', 'Twin Peaks', 'twin peaks', '', 1990, NULL, 5, 5);
                 INSERT INTO items(id, library_id, parent_id, root_id, kind, path, title, sort_title, search, index_number, added_at, updated_at) VALUES
                   (31, 3, 30, 30, 'season', 's/1', 'Season 1', 'season 1', '', 1, 6, 6),
                   (32, 3, 31, 30, 'episode', 's/1/1', 'Pilot', 'pilot', '', 1, 7, 7);
                 UPDATE items SET hidden=1 WHERE id=11;
                 INSERT INTO files(id, item_id, path, size, mtime, role, probe) VALUES
                   (100, 10, '/m/Stalker.mkv', 1000, 0, 'main',
                    '{\"container\":\"matroska\",\"duration\":9720.5,\"bitrate\":8000000,\"video\":{\"index\":0,\"codec\":\"hevc\",\"width\":1920,\"height\":1080,\"bit_depth\":10,\"fps\":24.0,\"hdr\":false,\"interlaced\":false,\"rotation\":0},\"audio\":[{\"index\":1,\"ord\":0,\"codec\":\"dts\",\"channels\":6,\"default\":true}],\"subs\":[],\"chapters\":[]}'),
                   (101, 11, '/m/Hidden.mp4', 10, 0, 'main', NULL),
                   (102, 20, '/p/1.jpg', 5, 0, 'main', NULL),
                   (103, 32, '/s/pilot.mp4', 50, 0, 'main', NULL),
                   (104, 13, '/m/Rublev.mp4', 70, 0, 'main', NULL);
                 INSERT INTO collections(id, name, created_at, kind) VALUES(7, 'Tarkovsky', 0, 'director'), (8, 'Only hidden', 0, 'custom');
                 INSERT INTO collection_items(collection_id, item_id) VALUES(7, 10), (7, 11), (7, 13), (8, 11);",
            )
            .unwrap();
        (dir, db)
    }

    fn ctx(convert: bool) -> Ctx<'static> {
        Ctx { base: "http://192.168.2.10:8321", name: "Kinoteka", convert, language: "", words: Words::for_language("") }
    }

    fn well_formed(didl: &str) {
        let mut reader = quick_xml::Reader::from_str(didl);
        while reader.read_event().unwrap_or_else(|e| panic!("{e}: {didl}")) != quick_xml::events::Event::Eof {}
    }

    #[test]
    fn televisions_see_films_and_shows_and_nothing_hidden_or_of_photos() {
        let (_dir, db) = library();
        let c = db.get().unwrap();
        let top = browse(&c, &ctx(true), "0", true, 0, 0).unwrap();
        well_formed(&top.didl);
        assert_eq!(top.total, 4, "two libraries, the collections and the newest: {}", top.didl);
        assert!(top.didl.contains("id=\"L1\"") && top.didl.contains("id=\"L3\"") && !top.didl.contains("Photos"));
        assert!(top.didl.contains("<container id=\"C\" parentID=\"0\" restricted=\"1\" searchable=\"0\" childCount=\"1\">"));
        assert!(
            top.didl.contains("<container id=\"L1\" parentID=\"0\" restricted=\"1\" searchable=\"0\" childCount=\"2\">"),
            "{}",
            top.didl
        );

        let films = browse(&c, &ctx(true), "L1", true, 0, 0).unwrap();
        well_formed(&films.didl);
        assert_eq!((films.returned, films.total), (2, 2), "neither the hidden film nor the one without a file");
        let (rublev, stalker) = (films.didl.find("Andrei Rublev").unwrap(), films.didl.find("Stalker &amp; Co").unwrap());
        assert!(rublev < stalker, "by title");
        assert!(films.didl.contains("<upnp:class>object.item.videoItem.movie</upnp:class>"));
        assert!(films.didl.contains("<dc:date>1979-01-01</dc:date>"));
        // HEVC with DTS: the converted stream first, the file as it is after it.
        let (ts, mkv) = (films.didl.find("/dlna/media/100/tv.ts").unwrap(), films.didl.find("/dlna/media/100/film.mkv").unwrap());
        assert!(ts < mkv);
        assert!(films.didl.contains("protocolInfo=\"http-get:*:video/x-matroska:DLNA.ORG_OP=01;"));
        assert!(films
            .didl
            .contains("size=\"1000\" duration=\"2:42:00.500\" resolution=\"1920x1080\" nrAudioChannels=\"6\" bitrate=\"1000000\""));
        let page = browse(&c, &ctx(false), "L1", true, 1, 5).unwrap();
        assert_eq!((page.returned, page.total), (1, 2));
        assert!(!page.didl.contains("tv.ts"), "nothing converted where ffmpeg cannot");

        let show = browse(&c, &ctx(true), "L3", true, 0, 0).unwrap();
        assert!(show.didl.contains(
            "<container id=\"F30\" parentID=\"L3\" restricted=\"1\" searchable=\"0\" childCount=\"1\"><dc:title>Twin Peaks</dc:title>"
        ));
        let season = browse(&c, &ctx(true), "F31", true, 0, 0).unwrap();
        assert!(season.didl.contains("<item id=\"I32\" parentID=\"F31\" restricted=\"1\"><dc:title>1. Pilot</dc:title>"));

        let tarkovsky = browse(&c, &ctx(true), "K7", true, 0, 0).unwrap();
        assert_eq!(tarkovsky.total, 2);
        assert!(tarkovsky.didl.find("Andrei Rublev").unwrap() < tarkovsky.didl.find("Stalker").unwrap(), "by year");
        assert_eq!(browse(&c, &ctx(true), "K8", true, 0, 0).unwrap_err(), Missing::NoSuchObject, "a collection of hidden titles is none");
        let newest = browse(&c, &ctx(true), "R", true, 0, 0).unwrap();
        assert!(newest.didl.find("Andrei Rublev").unwrap() < newest.didl.find("Pilot").unwrap(), "newest first");
    }

    #[test]
    fn each_object_answers_for_itself_and_what_is_not_shown_is_not_there() {
        let (_dir, db) = library();
        let c = db.get().unwrap();
        let me = browse(&c, &ctx(true), "I10", false, 0, 0).unwrap();
        assert_eq!((me.returned, me.total), (1, 1));
        assert!(me.didl.contains("<item id=\"I10\" parentID=\"L1\""));
        let root = browse(&c, &ctx(true), "0", false, 0, 0).unwrap();
        assert!(root.didl.contains(
            "<container id=\"0\" parentID=\"-1\" restricted=\"1\" searchable=\"0\" childCount=\"4\"><dc:title>Kinoteka</dc:title>"
        ));
        let pilot = browse(&c, &ctx(true), "I32", false, 0, 0).unwrap();
        assert!(pilot.didl.contains("parentID=\"F31\""));
        for gone in ["I11", "I12", "I20", "F20", "L2", "F10", "I30", "K99", "nonsense"] {
            assert_eq!(browse(&c, &ctx(true), gone, false, 0, 0).unwrap_err(), Missing::NoSuchObject, "{gone}");
        }
        assert_eq!(browse(&c, &ctx(true), "I10", true, 0, 0).unwrap_err(), Missing::NoSuchObject, "a film holds nothing");
        assert!(shown(&c, 10) && shown(&c, 30) && !shown(&c, 11) && !shown(&c, 20));
        assert!(update_id(&c) > 0);
    }

    #[test]
    fn ids_read_and_write_the_same() {
        for (text, id) in [
            ("0", Id::Root),
            ("L3", Id::Library(3)),
            ("F12", Id::Folder(12)),
            ("I45", Id::Item(45)),
            ("C", Id::Collections),
            ("K7", Id::Collection(7)),
            ("R", Id::Newest),
        ] {
            assert_eq!(Id::parse(text), Some(id.clone()), "{text}");
            assert_eq!(id.text(), text);
        }
        for bad in ["", "L", "L0", "Lx", "X3", "I-2", "Ж5", "00"] {
            assert_eq!(Id::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn running_times_and_types_are_written_as_televisions_read_them() {
        assert_eq!(clock(7531.25), "2:05:31.250");
        assert_eq!(clock(59.9994), "0:00:59.999");
        assert_eq!(clock(-1.0), "0:00:00.000");
        assert_eq!(mime_of("/m/Stalker (1979).mkv"), "video/x-matroska");
        assert_eq!(mime_of("/m/a.M4V"), "video/mp4");
        assert_eq!(mime_of("/m/a.m2ts"), "video/vnd.dlna.mpeg-tts");
        assert_eq!(mime_of("/m/a.avi"), "video/x-msvideo");
    }

    #[test]
    fn what_plays_as_it_is_and_what_is_converted_first() {
        use crate::scan::probe::{AudioTrack, VideoInfo};
        let film = |codec: &str, depth: u8, sound: &str| Probe {
            video: Some(VideoInfo { codec: codec.into(), bit_depth: depth, width: 1920, height: 1080, ..Default::default() }),
            audio: vec![AudioTrack { codec: sound.into(), default: true, channels: 6, ..Default::default() }],
            ..Default::default()
        };
        assert!(plays_as_it_is(&film("h264", 8, "ac3")));
        assert!(plays_as_it_is(&film("hevc", 10, "eac3")));
        assert!(!plays_as_it_is(&film("h264", 10, "aac")), "Hi10P anime");
        assert!(!plays_as_it_is(&film("hevc", 10, "dts")), "most televisions sold today have no DTS");
        assert!(!plays_as_it_is(&film("av1", 10, "opus")));
        assert!(!plays_as_it_is(&Probe::default()), "no picture");
    }

    fn sidecar(lang: &str, format: &str, forced: bool) -> crate::scan::walk::Sidecar {
        crate::scan::walk::Sidecar {
            path: format!("/m/a.{lang}.{format}"),
            lang: Some(lang.into()),
            format: format.into(),
            forced,
            sdh: false,
            title: None,
        }
    }

    #[test]
    fn subtitles_in_the_preferred_language_are_offered() {
        let file = FileRow {
            sidecars: vec![
                sidecar("en", "srt", false),
                sidecar("ru", "srt", true),
                sidecar("ru", "ass", false),
                sidecar("ru", "srt", false),
            ],
            ..Default::default()
        };
        assert_eq!(subtitles_for(&file, "ru"), Some(3));
        assert_eq!(subtitles_for(&file, "de"), Some(0));
        assert_eq!(subtitles_for(&file, ""), Some(0));
        assert_eq!(subtitles_for(&FileRow::default(), "ru"), None);
    }
}
