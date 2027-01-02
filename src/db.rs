//! SQLite access: a tiny connection pool, the schema and settings helpers.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const SCHEMA_VERSION: i64 = 22;

const SCHEMA: &str = r#"
CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE libraries(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,                 -- movies | shows | photos | homevideos
  paths TEXT NOT NULL DEFAULT '[]',   -- JSON array of folders
  created_at INTEGER NOT NULL,
  scanned_at INTEGER,
  scan_gen INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE items(
  id INTEGER PRIMARY KEY,
  library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
  parent_id INTEGER REFERENCES items(id) ON DELETE CASCADE,
  root_id INTEGER REFERENCES items(id) ON DELETE CASCADE,   -- the show, for seasons and episodes
  kind TEXT NOT NULL,                 -- movie | show | season | episode | album | photo | video
  path TEXT NOT NULL,                 -- stable identity inside the library
  title TEXT NOT NULL,
  sort_title TEXT NOT NULL,
  search TEXT NOT NULL,
  original_title TEXT,
  year INTEGER,
  overview TEXT,
  tagline TEXT,
  rating REAL,
  content_rating TEXT,
  studio TEXT,
  release_date TEXT,
  edition TEXT,
  index_number INTEGER,               -- season or episode number
  index_end INTEGER,                  -- last episode of a multi-episode file
  season_number INTEGER,
  taken_at INTEGER,                   -- capture time for photos and home videos
  width INTEGER,
  height INTEGER,
  duration REAL,
  tmdb_id INTEGER,
  imdb_id TEXT,
  locks TEXT NOT NULL DEFAULT '{}',   -- {"field": "manual" | "tmdb"}: fields the scanner must not overwrite
  meta_sig TEXT,
  added_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  scan_gen INTEGER NOT NULL DEFAULT 0,
  UNIQUE(library_id, path)
);
CREATE INDEX items_parent ON items(parent_id);
CREATE INDEX items_root ON items(root_id);
CREATE INDEX items_lib_kind ON items(library_id, kind, sort_title);
CREATE INDEX items_taken ON items(library_id, kind, taken_at);
CREATE INDEX items_added ON items(added_at);

CREATE TABLE files(
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  path TEXT NOT NULL UNIQUE,
  size INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  role TEXT NOT NULL DEFAULT 'main',  -- main | extra | music
  extra_type TEXT,
  label TEXT,
  probed INTEGER NOT NULL DEFAULT 0,
  probe TEXT,                         -- JSON, see scan::probe::Probe
  sidecars TEXT NOT NULL DEFAULT '[]',
  scan_gen INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX files_item ON files(item_id);

CREATE TABLE images(
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,                 -- poster | backdrop | logo | banner | thumb
  source TEXT NOT NULL,               -- upload | local | tmdb | plugin
  prio INTEGER NOT NULL DEFAULT 1,
  path TEXT NOT NULL,
  mtime INTEGER NOT NULL DEFAULT 0,
  selected INTEGER NOT NULL DEFAULT 0,
  ord INTEGER NOT NULL DEFAULT 0,
  UNIQUE(item_id, kind, path)
);
CREATE INDEX images_item ON images(item_id, kind);

CREATE TABLE people(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  image TEXT,
  tmdb_id INTEGER
);
CREATE TABLE credits(
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  person_id INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
  role TEXT NOT NULL,                 -- actor | director | writer
  character TEXT,
  ord INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX credits_item ON credits(item_id);
CREATE INDEX credits_person ON credits(person_id);

CREATE TABLE genres(
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  PRIMARY KEY(item_id, name)
);

CREATE TABLE collections(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  overview TEXT,
  auto INTEGER NOT NULL DEFAULT 0,    -- created by the scanner or a fetch; removed again when it empties
  created_at INTEGER NOT NULL
);
CREATE TABLE collection_items(
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  source TEXT NOT NULL DEFAULT 'manual',   -- manual | nfo | tmdb
  ord INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(collection_id, item_id)
);

CREATE TABLE playstate(
  item_id INTEGER PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
  position REAL NOT NULL DEFAULT 0,
  duration REAL NOT NULL DEFAULT 0,
  played INTEGER NOT NULL DEFAULT 0,
  play_count INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);
"#;

/// Version 2: sign-in accounts, their sessions, and where a pulled file came from.
const SCHEMA_V2: &str = r#"
CREATE TABLE users(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  password TEXT NOT NULL,             -- Argon2id hash (PHC string); the password itself is never stored
  role TEXT NOT NULL DEFAULT 'viewer',  -- admin | viewer
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE auth_sessions(
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  token_hash TEXT NOT NULL UNIQUE,    -- SHA-256 of the session token; the token itself is never stored
  label TEXT,
  address TEXT,
  created_at INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX auth_sessions_user ON auth_sessions(user_id);
ALTER TABLE files ADD COLUMN origin TEXT;   -- e.g. youtube:<id> for a pulled trailer
"#;

/// Version 4: what the automatic fetch needs to remember about a title, what
/// a series of films needs to keep its name in step with them, and a quicker
/// way from a film to the series it is in.
const SCHEMA_V4: &str = r#"
ALTER TABLE items ADD COLUMN meta_lang TEXT;        -- the language its fetched details are in, as TMDB's tag (ru-RU)
ALTER TABLE items ADD COLUMN meta_lang_chosen INTEGER NOT NULL DEFAULT 0;  -- 1: someone chose that language for this title by hand
ALTER TABLE items ADD COLUMN fetch_tried INTEGER;   -- when it was last looked up or fetched
ALTER TABLE items ADD COLUMN fetch_note TEXT;       -- why the automatic fetch left it alone; NULL once details are fetched
ALTER TABLE items ADD COLUMN set_tmdb INTEGER;      -- the set of films TMDB puts a fetched film in, by TMDB's id
ALTER TABLE items ADD COLUMN set_name TEXT;         -- and what TMDB calls that set, in the language of the fetch
ALTER TABLE collections ADD COLUMN scan_name TEXT;  -- what a scan calls a series it made from a folder; `name` may change, this finds it again
CREATE INDEX idx_collection_items_item ON collection_items(item_id);
"#;

/// Version 5: which kinds of media (trailer, extras, theme) have been looked
/// for and downloaded for a title by a fetch that also gets media.
const SCHEMA_V5: &str = r#"
ALTER TABLE items ADD COLUMN media_kinds TEXT;      -- "trailer,theme": the kinds a run has been through for this title; NULL: none yet
"#;

/// Version 6: two copies of one film are found by the film TMDB knows them as.
const SCHEMA_V6: &str = r#"
CREATE INDEX items_tmdb ON items(tmdb_id) WHERE tmdb_id IS NOT NULL;
"#;

/// Version 7: phones and televisions paired at home, and what each of them played.
const SCHEMA_V7: &str = r#"
CREATE TABLE devices(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  platform TEXT NOT NULL DEFAULT '',     -- ios, android, tvos, roku… as the app says
  token_hash TEXT NOT NULL UNIQUE,       -- SHA-256 of the device's token; the token itself is never stored
  user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,  -- the account it was paired under; NULL: the household's
  outside INTEGER NOT NULL DEFAULT 0,    -- 1: may connect from outside the home network
  created_at INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  address TEXT NOT NULL DEFAULT '',      -- where it was last seen from
  outside_seen INTEGER                   -- when it last connected from outside
);
CREATE TABLE device_log(
  id INTEGER PRIMARY KEY,
  device_id INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  at INTEGER NOT NULL,
  what TEXT NOT NULL,                    -- play | television
  item_id INTEGER,
  file_id INTEGER,
  title TEXT NOT NULL DEFAULT '',
  address TEXT NOT NULL DEFAULT '',
  outside INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX device_log_device ON device_log(device_id, at);
"#;

/// Version 8: what a fetch found is kept for each language it was fetched in, so that a change of language
/// puts back the texts fetched in it before instead of asking TMDB again; posters and logos say which
/// language they were fetched for. What earlier fetches left is kept in the language it is in.
const SCHEMA_V8: &str = r#"
CREATE TABLE texts(
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  lang TEXT NOT NULL,                    -- TMDB's tag (ru-RU)
  title TEXT,
  overview TEXT,
  tagline TEXT,
  genres TEXT,                           -- JSON array of names
  set_name TEXT,                         -- what TMDB calls the set a film is in, in this language
  saved_at INTEGER NOT NULL,
  PRIMARY KEY(item_id, lang)
);
ALTER TABLE images ADD COLUMN lang TEXT;  -- the language a fetched poster or logo is for; NULL: any
UPDATE images SET lang=(SELECT COALESCE(i.meta_lang, r.meta_lang) FROM items i LEFT JOIN items r ON r.id=i.root_id WHERE i.id=images.item_id)
  WHERE source='tmdb' AND kind IN ('poster', 'logo');
INSERT OR IGNORE INTO texts(item_id, lang, title, overview, tagline, genres, set_name, saved_at)
  SELECT i.id, i.meta_lang, i.title, i.overview, i.tagline,
         (SELECT json_group_array(g.name) FROM genres g WHERE g.item_id=i.id), i.set_name, COALESCE(i.fetch_tried, 0)
  FROM items i WHERE i.meta_lang IS NOT NULL;
INSERT OR IGNORE INTO texts(item_id, lang, title, overview, saved_at)
  SELECT i.id, r.meta_lang, i.title, i.overview, COALESCE(r.fetch_tried, 0)
  FROM items i JOIN items r ON r.id=i.root_id WHERE i.kind IN ('season', 'episode') AND r.meta_lang IS NOT NULL;
"#;

/// Version 10: films not fetched yet are found as copies of one another by their name and year, wherever they are.
const SCHEMA_V10: &str = r#"
CREATE INDEX items_unfetched_film ON items(sort_title, year) WHERE kind='movie' AND tmdb_id IS NULL;
"#;

/// Version 12: a studio's, director's or actor's collection someone made by hand for whoever TMDB knows, before the
/// library has a film of theirs: TMDB's id of them, so their page is theirs and not a namesake's.
const SCHEMA_V12: &str = r#"
ALTER TABLE collections ADD COLUMN tmdb_id INTEGER;   -- TMDB's id of the studio or person someone chose for the collection
"#;

/// Version 13: the names of a title's cast and crew are kept for each language beside its texts, and a title says
/// which language the names it shows were fetched in: choosing a language again puts its names back too, and a
/// title whose names are in another language than its texts is fetched again.
const SCHEMA_V13: &str = r#"
ALTER TABLE texts ADD COLUMN credits TEXT;          -- JSON: [{"name", "role", "character", "tmdb", "popularity"}], in order
ALTER TABLE items ADD COLUMN credits_lang TEXT;     -- the language its cast's and crew's names were fetched in; NULL: not known yet
"#;

/// What every channel shows when: the television guide. It is kept in a file of its own beside the database
/// (`guide.db`), because it is nothing like the rest: hundreds of megabytes for a large playlist, read again from
/// the provider twice a day, and of no worth once it is a week old. The database itself stays what it was, small
/// and worth a backup; the guide can be deleted at any time and is simply read again.
const GUIDE_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS guide.programmes(
  source_id INTEGER NOT NULL,            -- the playlist (live_sources) whose guide this is
  channel TEXT NOT NULL,                 -- the guide's id of the channel
  start INTEGER NOT NULL,                -- by the guide's own clock; a channel's shift is added when it is told
  stop INTEGER NOT NULL,
  title TEXT NOT NULL,
  subtitle TEXT,
  description TEXT,
  category TEXT,
  icon TEXT,
  search TEXT,                           -- its title and subtitle as they are searched: lower case, "ё" as "е"
  PRIMARY KEY(source_id, channel, start)
) WITHOUT ROWID;
"#;

/// Version 17: films of the provider's library saved into a library of films, and which films TMDB knows the
/// provider's library has (what the release calendar opens online).
const SCHEMA_V17: &str = r#"
CREATE TABLE portal_saves(
  id INTEGER PRIMARY KEY,
  ref INTEGER REFERENCES portal_refs(id) ON DELETE SET NULL,  -- the film in the provider's library
  title TEXT NOT NULL,
  year INTEGER,
  version TEXT,                          -- the version asked for (HD, SD…), when the library gives several
  library_id INTEGER REFERENCES libraries(id) ON DELETE SET NULL,
  state TEXT NOT NULL,                   -- waiting | saving | placed | done | failed | cancelled
  progress REAL,                         -- how far, 0 to 1, while it is being saved
  bytes INTEGER,
  path TEXT,                             -- the file it was saved as
  item_id INTEGER,                       -- the title it became in the library
  error TEXT,
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  finished_at INTEGER
);
CREATE INDEX portal_saves_state ON portal_saves(state, id);
CREATE TABLE portal_matches(
  tmdb INTEGER PRIMARY KEY,              -- a film TMDB knows
  ref INTEGER REFERENCES portal_refs(id) ON DELETE CASCADE,  -- the provider's film it is; NULL: the provider has none
  checked_at INTEGER NOT NULL
);
"#;

/// Version 18: a film pinned from the release calendar before the library has it: its details, trailers and extras,
/// and no film (see `wanted`).
/// Version 19: guest passes (see `passes`). A pass is a one-time key that pairs somebody else's phone as a guest, for a
/// while or until it is taken back; a device the owner lets share may hand passes out.
/// Version 20: a series recorded every week from the television guide. Each rule names a channel and a programme;
/// the server finds each airing of it in the guide, around the day and time it is usually on, and records it.
/// Version 22: a title taken out of "Continue watching". `aside` is when it was (0: it was not): the place in the
/// film stays, and the title is back in the row once it is watched again, which is any watching later than that.
const SCHEMA_V22: &str = r#"
ALTER TABLE playstate ADD COLUMN aside INTEGER NOT NULL DEFAULT 0;
ALTER TABLE portal_progress ADD COLUMN aside INTEGER NOT NULL DEFAULT 0;
"#;

/// Version 21: accounts at storage services (Dropbox) whose folders a library scans. `cloud_files` says what each
/// file found there is read by; it is written anew with every listing of its folder.
const SCHEMA_V21: &str = r#"
CREATE TABLE cloud_sources(
  id INTEGER PRIMARY KEY,
  service TEXT NOT NULL,                 -- dropbox
  name TEXT NOT NULL,                    -- whose account, as the service names them
  account TEXT,                          -- the account itself (its address), to know it again
  auth TEXT NOT NULL,                    -- JSON: what reading it takes; never sent to a client
  state TEXT NOT NULL DEFAULT 'ok',      -- ok | refused (the owner connects it again)
  note TEXT,                             -- why it is refused
  created_at INTEGER NOT NULL,
  listed_at INTEGER                      -- when a folder of it was last listed
);
CREATE TABLE cloud_files(
  path TEXT PRIMARY KEY,                 -- as the library knows it: cloud:<source>/<folder>/<file>
  source_id INTEGER NOT NULL REFERENCES cloud_sources(id) ON DELETE CASCADE,
  remote TEXT NOT NULL,                  -- the service's own name for the file
  size INTEGER NOT NULL,
  mtime INTEGER NOT NULL
);
CREATE INDEX cloud_files_source ON cloud_files(source_id);
CREATE TABLE cloud_folders(
  path TEXT PRIMARY KEY,                 -- a library's folder at a service: cloud:<source>/<folder>
  source_id INTEGER NOT NULL,
  cursor TEXT,                           -- where the service is asked from for what changed since
  listed_at INTEGER NOT NULL
);
"#;

const SCHEMA_V20: &str = r#"
CREATE TABLE live_series(
  id INTEGER PRIMARY KEY,
  channel_id INTEGER REFERENCES live_channels(id) ON DELETE SET NULL,  -- a rule outlives its channel, and says so
  channel_name TEXT NOT NULL,
  title TEXT NOT NULL,                   -- the programme's name, without the guide's marks and numbers
  match_key TEXT NOT NULL,               -- that name, letters and digits only, lower-cased: what an airing is known by
  weekdays TEXT NOT NULL DEFAULT '',     -- the days it is usually on, by the server's clock: "6" or "1,3" (0 is Sunday); '' any day
  minute INTEGER,                        -- the minute of the day it usually starts at; NULL any time
  slack INTEGER NOT NULL DEFAULT 180,    -- how many minutes either side of that an airing may start and still be it
  file_into INTEGER,                     -- the library of shows its recordings are filed into; NULL the first there is
  file INTEGER NOT NULL DEFAULT 1,       -- 0: its recordings stay in Recorded only
  show_item_id INTEGER,                  -- the show its filed recordings became in that library
  created_at INTEGER NOT NULL,
  found_at INTEGER,                      -- the last time an airing of it was found and written down
  warned_for INTEGER                     -- the airing it was missing from the guide for, once that was said
);
CREATE TABLE live_series_skips(
  series_id INTEGER NOT NULL REFERENCES live_series(id) ON DELETE CASCADE,
  start INTEGER NOT NULL,                -- an airing taken off by hand: not written down again
  PRIMARY KEY(series_id, start)
);
ALTER TABLE live_recordings ADD COLUMN series_id INTEGER REFERENCES live_series(id) ON DELETE SET NULL;
"#;

const SCHEMA_V19: &str = r#"
ALTER TABLE devices ADD COLUMN guest INTEGER NOT NULL DEFAULT 0;   -- 1: paired by a guest pass
ALTER TABLE devices ADD COLUMN ends_at INTEGER;                    -- a guest's: when its pass ends (NULL: when it is taken back)
ALTER TABLE devices ADD COLUMN share INTEGER NOT NULL DEFAULT 0;   -- 1: may hand out guest passes
CREATE TABLE guest_passes(
  id INTEGER PRIMARY KEY,
  key_hash TEXT NOT NULL UNIQUE,          -- SHA-256 of the pass's key; the key itself is never stored
  label TEXT NOT NULL DEFAULT '',         -- whom it is for, as its maker wrote it
  lasts TEXT NOT NULL,                    -- hour, day, week or always
  made_at INTEGER NOT NULL,
  made_by TEXT NOT NULL DEFAULT '',       -- an account's or a device's name
  ends_at INTEGER,                        -- when the access it gives ends (NULL: when it is taken back)
  redeem_by INTEGER NOT NULL,             -- when its key stops pairing anybody
  made_by_device INTEGER REFERENCES devices(id) ON DELETE SET NULL,  -- the device that made it, if one did
  device_id INTEGER REFERENCES devices(id) ON DELETE SET NULL,  -- the phone it paired
  redeemed_at INTEGER
);
"#;

const SCHEMA_V18: &str = r#"
ALTER TABLE items ADD COLUMN wanted INTEGER NOT NULL DEFAULT 0;   -- 1: pinned, no film yet: only its details, trailers and extras
"#;

/// Version 16: a title can be marked to ask for the adult PIN, whatever its rating (see `pin`).
const SCHEMA_V16: &str = r#"
ALTER TABLE items ADD COLUMN pin INTEGER NOT NULL DEFAULT 0;   -- 1: asks for the PIN before it plays, whatever its rating
"#;

/// Version 14: live television. The playlists the owner added, their channels, and the programmes that are to be
/// recorded or were. What each channel shows when is kept apart: see `GUIDE_SCHEMA`.
const SCHEMA_V14: &str = r#"
CREATE TABLE live_sources(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  url TEXT NOT NULL,                     -- the playlist's link, or '' for one given as a file. It holds the subscription's key: told to nobody
  guide_url TEXT,                        -- a guide given by hand; NULL: the one the playlist names
  guides TEXT NOT NULL DEFAULT '[]',     -- JSON: the guides the playlist names for itself
  created_at INTEGER NOT NULL,
  loaded_at INTEGER,                     -- when the playlist was last read
  tried_at INTEGER,                      -- when it was last asked for
  error TEXT,                            -- why the last reading failed; NULL once one works
  left_out TEXT NOT NULL DEFAULT '{}',   -- JSON {"on_demand": n, "refused": n}: entries of the playlist that are no channels
  guide_at INTEGER,                      -- when the guide was last read
  guide_tried_at INTEGER,
  guide_error TEXT
);
CREATE TABLE live_channels(
  id INTEGER PRIMARY KEY,
  source_id INTEGER NOT NULL REFERENCES live_sources(id) ON DELETE CASCADE,
  key TEXT NOT NULL,                     -- finds the channel again when the playlist is read anew: its id in the guide, else its name
  name TEXT NOT NULL,
  search TEXT NOT NULL,
  number INTEGER,
  grp TEXT,                              -- the group the playlist puts it in
  logo TEXT,                             -- its picture as the playlist names it
  guide_id TEXT,                         -- what the playlist says the guide calls it (tvg-id)
  guide_name TEXT,                       -- its name as the guide spells it (tvg-name)
  shift INTEGER NOT NULL DEFAULT 0,      -- minutes the guide's times are off by for this channel
  radio INTEGER NOT NULL DEFAULT 0,
  archive INTEGER NOT NULL DEFAULT 0,    -- days back the provider keeps what it showed; 0: none
  url TEXT NOT NULL,                     -- where its stream is fetched from: told to nobody
  user_agent TEXT,
  referrer TEXT,
  ord INTEGER NOT NULL,                  -- its place in the playlist
  hidden INTEGER NOT NULL DEFAULT 0,
  favorite INTEGER NOT NULL DEFAULT 0,
  guide_channel TEXT,                    -- the guide's own id of it, once a guide was found to have it
  guide_logo TEXT,                       -- the guide's picture of it
  probe TEXT,                            -- JSON (scan::probe::Probe): what its stream was made of, the last time it was looked at
  UNIQUE(source_id, key)
);
CREATE INDEX live_channels_listed ON live_channels(source_id, ord);
CREATE TABLE live_recordings(
  id INTEGER PRIMARY KEY,
  channel_id INTEGER REFERENCES live_channels(id) ON DELETE SET NULL,  -- a recording outlives its channel
  channel_name TEXT NOT NULL,
  title TEXT NOT NULL,
  subtitle TEXT,
  description TEXT,
  category TEXT,
  start INTEGER NOT NULL,                -- when the programme starts and ends; recording begins a little before and ends a little after
  stop INTEGER NOT NULL,
  state TEXT NOT NULL,                   -- scheduled | recording | saving | recorded | failed
  note TEXT,                             -- why it failed, or what of it is missing
  path TEXT,                             -- the file, once there is one
  size INTEGER,
  duration REAL,
  item_id INTEGER,                       -- the title it became in the library, once a scan has seen the file
  parts INTEGER NOT NULL DEFAULT 0,      -- the pieces it was recorded in: one, unless the channel or the server dropped out
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  finished_at INTEGER
);
CREATE UNIQUE INDEX live_recordings_once ON live_recordings(channel_id, start) WHERE channel_id IS NOT NULL AND state IN ('scheduled', 'recording', 'saving');
CREATE INDEX live_recordings_state ON live_recordings(state, start);
"#;

/// Version 15: a provider's library of films and series (a "portal", such as Edem's VPortal). What the portal lists
/// is kept for a client to be given numbers instead: the requests that open its folders, films and series, the
/// addresses of its streams and pictures. With them, what is known of each thing it listed, and where each was
/// left off.
const SCHEMA_V15: &str = r#"
CREATE TABLE portal_refs(
  id INTEGER PRIMARY KEY,
  hash TEXT NOT NULL UNIQUE,             -- of the body: the same request is the same number, every time it is listed
  body TEXT NOT NULL,                    -- {"r": the request that opens it, "u": its stream's address} or {"i": a picture's address}
  seen_at INTEGER NOT NULL
);
CREATE TABLE portal_items(
  ref INTEGER PRIMARY KEY REFERENCES portal_refs(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,                    -- folder | film | series
  title TEXT NOT NULL,
  year INTEGER,
  description TEXT,
  duration INTEGER,                      -- minutes, as the portal says
  age INTEGER,
  adult INTEGER NOT NULL DEFAULT 0,
  poster INTEGER,                        -- portal_refs of its pictures
  wide INTEGER,
  series INTEGER,                        -- for an episode: the series it was listed in…
  season INTEGER,                        -- …and the season, where the series has seasons
  seen_at INTEGER NOT NULL
);
CREATE TABLE portal_progress(
  ref INTEGER PRIMARY KEY REFERENCES portal_refs(id) ON DELETE CASCADE,
  position REAL NOT NULL,
  duration REAL NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX portal_progress_recent ON portal_progress(updated_at);
"#;

/// Version 11: studios, directors and actors as subjects of collections of their own: what TMDB tells about each (a
/// studio's history, a person's life, every film of theirs), and their pictures, theme and videos, kept in the data
/// folder. TMDB's ids of studios, and how well known a person is, come with every fetch of a title.
const SCHEMA_V11: &str = r#"
ALTER TABLE companies ADD COLUMN tmdb_id INTEGER;   -- TMDB's id of the studio, from a fetch
ALTER TABLE people ADD COLUMN popularity REAL;      -- how much TMDB's visitors look the person up: part of who gets a collection
CREATE TABLE subjects(
  kind TEXT NOT NULL,                    -- company | person
  tmdb_id INTEGER NOT NULL,
  lang TEXT NOT NULL,                    -- TMDB's tag (ru-RU) of the text
  name TEXT,
  overview TEXT,                         -- a studio's history, a person's life
  facts TEXT NOT NULL DEFAULT '{}',      -- JSON: born, died, birthplace, known for; headquarters, country, homepage, parent
  works TEXT NOT NULL DEFAULT '[]',      -- JSON: their films as TMDB lists them, those the library lacks too
  image TEXT,                            -- the portrait or the logo, a file in the data folder
  popularity REAL,
  fetched_at INTEGER NOT NULL,
  PRIMARY KEY(kind, tmdb_id, lang)
);
CREATE TABLE subject_media(
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,                    -- company | person
  tmdb_id INTEGER NOT NULL,
  what TEXT NOT NULL,                    -- photo | logo | wallpaper | theme | trailer | interview | documentary
  label TEXT,
  path TEXT NOT NULL UNIQUE,             -- a file in the data folder
  origin TEXT,                           -- youtube:<id>, or the path of a TMDB picture
  film INTEGER,                          -- the film a trailer is of, by TMDB's id
  duration REAL,
  ord INTEGER NOT NULL DEFAULT 0,
  added_at INTEGER NOT NULL
);
CREATE INDEX subject_media_of ON subject_media(kind, tmdb_id, what);
CREATE TABLE subject_looks(
  kind TEXT NOT NULL,
  tmdb_id INTEGER NOT NULL,
  what TEXT NOT NULL,                    -- theme | trailer | interview | documentary
  checked_at INTEGER NOT NULL,
  refused TEXT NOT NULL DEFAULT '[]',    -- JSON: youtube:<id> of videos someone removed, never taken again
  PRIMARY KEY(kind, tmdb_id, what)
);
"#;

/// Version 9: a title can be hidden from every list; a collection says what kind of group it is, and can be a search
/// that keeps itself up to date; every studio a fetch names for a title; what TMDB tells about a set of films, and the
/// set's theme music.
const SCHEMA_V9: &str = r#"
ALTER TABLE items ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;   -- 1: left out of every list, row and search; its page still opens
ALTER TABLE collections ADD COLUMN kind TEXT NOT NULL DEFAULT 'series';  -- series | studio | director | custom
ALTER TABLE collections ADD COLUMN rule TEXT;   -- JSON {"q": "studio:\"Studio Ghibli\"", "kind": "movie"}: the search it keeps to
CREATE TABLE companies(
  item_id INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  ord INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(item_id, name)
);
CREATE INDEX companies_name ON companies(name);
INSERT OR IGNORE INTO companies(item_id, name) SELECT id, TRIM(studio) FROM items WHERE studio IS NOT NULL AND TRIM(studio)<>'';
CREATE TABLE sets(
  tmdb_id INTEGER NOT NULL,
  lang TEXT NOT NULL,                    -- TMDB's tag (ru-RU)
  name TEXT,
  overview TEXT,
  parts TEXT NOT NULL DEFAULT '[]',      -- JSON: every film TMDB puts in the set, those the library lacks too
  poster TEXT,                           -- files in the data folder
  backdrop TEXT,
  fetched_at INTEGER NOT NULL,
  PRIMARY KEY(tmdb_id, lang)
);
CREATE TABLE set_themes(
  tmdb_id INTEGER PRIMARY KEY,
  path TEXT,                             -- the downloaded theme; NULL: none yet
  origin TEXT,                           -- youtube:<id>
  checked_at INTEGER NOT NULL
);
UPDATE collections SET kind='custom' WHERE auto=0 AND scan_name IS NULL
  AND NOT EXISTS (SELECT 1 FROM collection_items ci WHERE ci.collection_id=collections.id AND ci.source IN ('folder', 'nfo', 'tmdb'));
"#;

/// Version 3 adds no tables. Titles are found and put in order by keys kept
/// next to them, and the way those keys are made changed: accents and "ё" no
/// longer stand in the way, and names a Mac stored letter-by-part are whole.
/// Every key is made again, once.
fn rekey_titles(tx: &Connection) -> rusqlite::Result<()> {
    let rows: Vec<(i64, String, Option<String>, String)> = {
        let mut stmt = tx.prepare("SELECT id, title, original_title, sort_title FROM items")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut update = tx.prepare("UPDATE items SET search=?1, sort_title=?2 WHERE id=?3")?;
    for (id, title, original, sort) in rows {
        let search = crate::util::search_key(&[Some(&title), original.as_deref()]);
        update.execute(params![search, crate::util::sort_key_again(&sort), id])?;
    }
    Ok(())
}

/// `kt_fold(text)` gives text the shape search keys have — lower case, "ё" as "е", no accents — so a search finds a
/// word in a description or a name whatever its case. SQLite's own `lower()` and `LIKE` only know the Latin letters.
pub fn add_functions(c: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    c.create_scalar_function("kt_fold", 1, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
        let text: Option<String> = ctx.get(0)?;
        Ok(text.map(|t| crate::util::search_key(&[Some(&t)])))
    })?;
    crate::pin::add_function(c)
}

pub struct Db {
    path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

/// A pooled connection; returns itself to the pool when dropped.
pub struct Conn<'a> {
    db: &'a Db,
    conn: Option<Connection>,
}

impl Deref for Conn<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("connection present")
    }
}
impl DerefMut for Conn<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("connection present")
    }
}
impl Drop for Conn<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            let mut idle = self.db.idle.lock().unwrap();
            if idle.len() < 8 {
                idle.push(c);
            }
        }
    }
}

impl Db {
    pub fn open(path: &Path) -> Result<Arc<Db>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let db = Arc::new(Db { path: path.to_path_buf(), idle: Mutex::new(Vec::new()) });
        {
            let mut c = db.get()?;
            let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if version > SCHEMA_VERSION {
                anyhow::bail!("database {} was created by a newer version (schema {version}); refusing to open it", path.display());
            }
            if version == 0 {
                // A new database is empty. One that already has tables was made by
                // something else: the earlier Python Kinoteka kept a file with this
                // very name. Mixing this server's tables into it helps nobody.
                let tables: i64 =
                    c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'", [], |r| r.get(0))?;
                if tables > 0 {
                    anyhow::bail!(
                        "{} is the database of another program (an earlier, different Kinoteka perhaps), not of this server. \
                         Give this server a data folder of its own with --data, or move that folder's old contents away",
                        path.display()
                    );
                }
            }
            if version < SCHEMA_VERSION {
                // Each step runs once; a database from any older release is brought forward in order.
                let tx = c.transaction()?;
                for (step, sql) in [SCHEMA, SCHEMA_V2].iter().enumerate() {
                    if version <= step as i64 {
                        tx.execute_batch(sql)?;
                    }
                }
                if (1..3).contains(&version) {
                    rekey_titles(&tx)?;
                }
                if version < 4 {
                    tx.execute_batch(SCHEMA_V4)?;
                }
                if version < 5 {
                    tx.execute_batch(SCHEMA_V5)?;
                }
                if version < 6 {
                    tx.execute_batch(SCHEMA_V6)?;
                }
                if version < 7 {
                    tx.execute_batch(SCHEMA_V7)?;
                }
                if version < 8 {
                    tx.execute_batch(SCHEMA_V8)?;
                }
                if version < 9 {
                    tx.execute_batch(SCHEMA_V9)?;
                }
                if version < 10 {
                    tx.execute_batch(SCHEMA_V10)?;
                }
                if version < 11 {
                    tx.execute_batch(SCHEMA_V11)?;
                }
                if version < 12 {
                    tx.execute_batch(SCHEMA_V12)?;
                }
                if version < 13 {
                    tx.execute_batch(SCHEMA_V13)?;
                }
                if version < 14 {
                    tx.execute_batch(SCHEMA_V14)?;
                }
                if version < 15 {
                    tx.execute_batch(SCHEMA_V15)?;
                }
                if version < 16 {
                    tx.execute_batch(SCHEMA_V16)?;
                }
                if version < 17 {
                    tx.execute_batch(SCHEMA_V17)?;
                }
                if version < 18 {
                    tx.execute_batch(SCHEMA_V18)?;
                }
                if version < 19 {
                    tx.execute_batch(SCHEMA_V19)?;
                }
                if version < 20 {
                    tx.execute_batch(SCHEMA_V20)?;
                }
                if version < 21 {
                    tx.execute_batch(SCHEMA_V21)?;
                }
                if version < 22 {
                    tx.execute_batch(SCHEMA_V22)?;
                }
                tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
                tx.commit()?;
            }
        }
        Ok(db)
    }

    fn connect(&self) -> rusqlite::Result<Connection> {
        let c = Connection::open(&self.path)?;
        c.busy_timeout(std::time::Duration::from_secs(10))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;")?;
        // The television guide, in its own file beside this one. A guide read anew writes a great deal at once: the
        // log that takes it is cut back afterwards, where it would otherwise stay as large as it once got.
        c.execute("ATTACH DATABASE ?1 AS guide", [self.path.with_file_name("guide.db").to_string_lossy()])?;
        // (Room that deleted programmes leave is given back to the disk when asked: said before the file has anything in it.)
        c.execute_batch(
            "PRAGMA guide.auto_vacuum=INCREMENTAL; PRAGMA guide.journal_mode=WAL; PRAGMA guide.synchronous=NORMAL;
             PRAGMA guide.journal_size_limit=33554432;",
        )?;
        c.execute_batch(GUIDE_SCHEMA)?;
        // A guide written before programmes were searched has no words to search them by: they are written as the
        // guide is next read, and worked out meanwhile (see `live::find_programmes`).
        let searchable: bool =
            c.query_row("SELECT COUNT(*) FROM pragma_table_info('programmes', 'guide') WHERE name='search'", [], |r| r.get::<_, i64>(0))?
                > 0;
        if !searchable {
            c.execute_batch("ALTER TABLE guide.programmes ADD COLUMN search TEXT;")?;
        }
        add_functions(&c)?;
        // A transaction takes the write lock when it begins. One that read first and wrote later could not take it
        // once another connection had written meanwhile ("database is locked" at once, waiting would not help);
        // taken at the start, it waits its turn instead.
        let mut c = c;
        c.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        Ok(c)
    }

    pub fn get(&self) -> rusqlite::Result<Conn<'_>> {
        let existing = self.idle.lock().unwrap().pop();
        let conn = match existing {
            Some(c) => c,
            None => self.connect()?,
        };
        Ok(Conn { db: self, conn: Some(conn) })
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        let c = self.get().ok()?;
        c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get::<_, String>(0)).optional().ok().flatten()
    }

    pub fn setting_or(&self, key: &str, default: &str) -> String {
        self.setting(key).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
    }

    pub fn setting_bool(&self, key: &str, default: bool) -> bool {
        match self.setting(key).as_deref() {
            Some("1") | Some("true") => true,
            Some("0") | Some("false") => false,
            _ => default,
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let c = self.get()?;
        c.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

/// `?,?,?` placeholder list for IN clauses.
pub fn placeholders(n: usize) -> String {
    let mut s = String::with_capacity(n * 2);
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push('?');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_database_is_created_and_reopened() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kinoteka.db");
        let db = Db::open(&path).unwrap();
        db.set_setting("server.name", "Living room").unwrap();
        drop(db);
        assert_eq!(Db::open(&path).unwrap().setting("server.name").as_deref(), Some("Living room"));
    }

    #[test]
    fn the_television_guide_is_kept_in_a_file_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kinoteka.db");
        let db = Db::open(&path).unwrap();
        {
            let c = db.get().unwrap();
            c.execute("INSERT INTO live_sources(id, name, url, created_at) VALUES(1, 'Test', '', 0)", []).unwrap();
            c.execute("INSERT INTO guide.programmes(source_id, channel, start, stop, title) VALUES(1, 'first', 100, 200, 'News')", [])
                .unwrap();
            // Every connection sees it, the second one too.
            let other = db.get().unwrap();
            assert_eq!(other.query_row("SELECT title FROM guide.programmes", [], |r| r.get::<_, String>(0)).unwrap(), "News");
            let main: i64 = c.query_row("SELECT COUNT(*) FROM main.sqlite_master WHERE name='programmes'", [], |r| r.get(0)).unwrap();
            assert_eq!(main, 0, "the guide is no table of the database itself");
        }
        drop(db);
        assert!(tmp.path().join("guide.db").is_file());
        // Deleted, it is simply made again, empty; the database is none the worse.
        for file in ["guide.db", "guide.db-wal", "guide.db-shm"] {
            let _ = std::fs::remove_file(tmp.path().join(file));
        }
        let db = Db::open(&path).unwrap();
        let c = db.get().unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM guide.programmes", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(c.query_row("SELECT name FROM live_sources", [], |r| r.get::<_, String>(0)).unwrap(), "Test");
    }

    #[test]
    fn an_older_database_gets_its_title_keys_made_again() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kinoteka.db");
        // A database as version 2 left it, with keys made the old way.
        let old = rusqlite::Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch(SCHEMA_V2).unwrap();
        old.execute_batch("PRAGMA user_version = 2").unwrap();
        old.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Movies', 'movies', 0)", []).unwrap();
        let apart = "Те\u{0308}мныи\u{0306} рыцарь";
        for (n, (title, original, sort, search)) in [
            ("Ёлки", None, "ёлки", "елки"),
            (apart, Some("The Dark Knight"), "те\u{0308}мныи\u{0306} рыцарь", "те\u{0308}мныи\u{0306} рыцарь the dark knight"),
            ("An Education", None, "education", "an education"),
            ("Amélie", None, "amélie", "amélie"),
        ]
        .iter()
        .enumerate()
        {
            old.execute(
                "INSERT INTO items(library_id, kind, path, title, original_title, sort_title, search, added_at, updated_at)
                 VALUES(1, 'movie', ?1, ?2, ?3, ?4, ?5, 0, 0)",
                params![format!("/m/{n}"), title, original, sort, search],
            )
            .unwrap();
        }
        drop(old);
        let db = Db::open(&path).unwrap();
        let c = db.get().unwrap();
        let keys: Vec<(String, String)> = c
            .prepare("SELECT sort_title, search FROM items ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        let expect =
            [("елки", "елки"), ("темный рыцарь", "темный рыцарь the dark knight"), ("education", "an education"), ("amelie", "amelie")];
        assert_eq!(keys, expect.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
        // Opened again, nothing is done twice.
        drop(c);
        drop(db);
        assert!(Db::open(&path).is_ok());
    }

    #[test]
    fn another_programs_database_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("kinoteka.db");
        // What the earlier Python Kinoteka might have left under the same name.
        let other = rusqlite::Connection::open(&path).unwrap();
        other
            .execute_batch("CREATE TABLE movies(id INTEGER PRIMARY KEY, title TEXT); INSERT INTO movies(title) VALUES ('Stalker');")
            .unwrap();
        drop(other);
        let refused = Db::open(&path).err().expect("must not be opened").to_string();
        assert!(refused.contains("database of another program") && refused.contains("--data"), "{refused}");
        // Nothing was added to it.
        let other = rusqlite::Connection::open(&path).unwrap();
        let tables: Vec<String> = other
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(tables, vec!["movies".to_string()]);
    }
}
