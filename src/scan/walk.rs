//! Walks library folders and decides what each file is: a movie, a version of
//! it, an extra, artwork, a subtitle… Nothing here touches the database.

use super::names::*;
use crate::util::{mtime_of, norm_title, path_str};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sidecar {
    pub path: String,
    pub lang: Option<String>,
    pub format: String,
    #[serde(default)]
    pub forced: bool,
    #[serde(default)]
    pub sdh: bool,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FoundFile {
    pub path: PathBuf,
    pub size: u64,
    pub mtime: i64,
    /// `None` for the main feature, otherwise the kind of extra.
    pub extra_type: Option<&'static str>,
    pub label: Option<String>,
    pub sidecars: Vec<Sidecar>,
}

#[derive(Debug, Clone)]
pub struct FoundImage {
    pub kind: &'static str,
    pub path: PathBuf,
    pub mtime: i64,
}

#[derive(Debug, Clone, Default)]
pub struct FoundItem {
    pub kind: &'static str,
    /// Stable identity inside the library (a folder, a file, or `show#S1E2`).
    pub key: String,
    pub name: ParsedName,
    pub alt_title: Option<String>,
    pub index: Option<i32>,
    pub index_end: Option<i32>,
    pub season: Option<i32>,
    pub nfo: Option<(PathBuf, i64)>,
    pub files: Vec<FoundFile>,
    pub images: Vec<FoundImage>,
    pub children: Vec<FoundItem>,
    /// The film series this film is part of, going by the folder it is kept
    /// in with the others, and its place in it (0 when the names give none).
    pub series: Option<(String, i32)>,
}

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    stem: String,
    ext: String,
    size: u64,
    mtime: i64,
}

impl Entry {
    fn file(&self, extra_type: Option<&'static str>, label: Option<String>) -> FoundFile {
        FoundFile { path: self.path.clone(), size: self.size, mtime: self.mtime, extra_type, label, sidecars: Vec::new() }
    }
    fn image(&self, kind: &'static str) -> FoundImage {
        FoundImage { kind, path: self.path.clone(), mtime: self.mtime }
    }
    fn is_video(&self) -> bool {
        is_video_ext(&self.ext) && !is_sample(&self.stem)
    }
}

#[derive(Default)]
struct Listing {
    dirs: Vec<(PathBuf, String)>,
    files: Vec<Entry>,
}

/// What a walk could not read: how many places, and the first of them.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReadErrors {
    pub count: usize,
    pub first: Option<(PathBuf, String)>,
    /// Files and folders left out because their names are not UTF-8 text, and
    /// the first of them. They are there and readable; it is the library that
    /// cannot keep such a name and find the file by it again.
    pub odd_names: usize,
    pub first_odd_name: Option<PathBuf>,
}

thread_local! {
    // A walk runs on one thread; its caller collects this afterwards.
    static READ_ERRORS: std::cell::RefCell<ReadErrors> = std::cell::RefCell::new(ReadErrors::default());
    // The folders of storage services this thread's walk may enter, as the services listed them for it.
    static STORED: std::cell::RefCell<Option<std::sync::Arc<crate::cloud::Tree>>> = const { std::cell::RefCell::new(None) };
}

/// Gives this thread's walks the folders kept with storage services, as just listed (`cloud:3/Films`, see
/// `cloud`), or takes them away again. Without them such a folder is an empty one.
pub fn walk_stored(tree: Option<std::sync::Arc<crate::cloud::Tree>>) {
    STORED.with(|s| *s.borrow_mut() = tree);
}

/// A small file beside a film, whole: from the disk, or from the storage service this thread's walk was given.
/// Nothing where it is not there, cannot be read, or is larger than `most`.
pub fn small_file(path: &Path, most: u64) -> Option<Vec<u8>> {
    if crate::cloud::is_cloud(path) {
        return STORED.with(|s| s.borrow().as_ref().and_then(|tree| tree.bytes(path, most)));
    }
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > most {
        return None;
    }
    std::fs::read(path).ok()
}

/// A folder kept with a storage service, out of what the service listed: sorted and sifted as a folder on a disk.
fn list_stored(dir: &Path) -> Listing {
    let mut l = Listing::default();
    STORED.with(|s| {
        let tree = s.borrow();
        let Some(found) = tree.as_ref().and_then(|tree| tree.dir(dir)) else { return };
        for (path, name) in &found.dirs {
            if !is_junk_dir(name) {
                l.dirs.push((path.clone(), crate::util::nfc(name)));
            }
        }
        for (path, size, mtime) in &found.files {
            if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                continue;
            }
            l.files.push(Entry { stem: stem_of(path), ext: ext_of(path), size: *size, mtime: *mtime, path: path.clone() });
        }
    });
    l.dirs.sort_by_key(|a| a.1.to_lowercase());
    l.files.sort_by(|a, b| a.path.cmp(&b.path));
    l
}

/// The read errors since the last call, on this thread. A folder that could
/// not be read is not an empty folder: the caller must not conclude that
/// what used to be in it is gone. Network shares fail this way when the
/// server sleeps, restarts or drops off the network in the middle of a scan.
pub fn take_read_errors() -> ReadErrors {
    READ_ERRORS.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

fn note_read_error(path: &Path, error: &std::io::Error) {
    // Something that is simply not there (deleted meanwhile, a dangling link)
    // or a link that points at itself says nothing about the storage.
    const ELOOP: i32 = 40;
    if error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(ELOOP) {
        return;
    }
    READ_ERRORS.with(|e| {
        let mut e = e.borrow_mut();
        e.count += 1;
        if e.first.is_none() {
            e.first = Some((path.to_path_buf(), error.to_string()));
        }
    });
}

/// A name in an encoding from before UTF-8 (Windows-1251, KOI8-R: bytes an old
/// FTP or Windows client wrote as they were) cannot be stored as text and
/// found again. Such a file is left out and counted, not shown as "������".
fn name_as_text(path: &Path, name: &std::ffi::OsStr) -> Option<String> {
    match name.to_str() {
        Some(text) => Some(text.to_string()),
        None => {
            READ_ERRORS.with(|e| {
                let mut e = e.borrow_mut();
                e.odd_names += 1;
                if e.first_odd_name.is_none() {
                    e.first_odd_name = Some(path.to_path_buf());
                }
            });
            None
        }
    }
}

fn list_dir(dir: &Path) -> Listing {
    if crate::cloud::is_cloud(dir) {
        return list_stored(dir);
    }
    let mut l = Listing::default();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            note_read_error(dir, &e);
            return l;
        }
    };
    for e in rd {
        let e = match e {
            Ok(e) => e,
            Err(error) => {
                note_read_error(dir, &error);
                continue;
            }
        };
        let path = e.path();
        let Some(name) = name_as_text(&path, &e.file_name()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        // Follows symlinks.
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                note_read_error(&path, &error);
                continue;
            }
        };
        if meta.is_dir() {
            if !is_junk_dir(&name) {
                l.dirs.push((path, crate::util::nfc(&name)));
            }
        } else if meta.is_file() {
            l.files.push(Entry { stem: stem_of(&path), ext: ext_of(&path), size: meta.len(), mtime: mtime_of(&meta), path });
        }
    }
    l.dirs.sort_by_key(|a| a.1.to_lowercase());
    l.files.sort_by(|a, b| a.path.cmp(&b.path));
    l
}

fn pretty(stem: &str) -> String {
    let p = parse_movie_name(stem);
    if p.title.is_empty() {
        stem.to_string()
    } else {
        p.title
    }
}

fn sidecars_for(video_stem: &str, subs: &[&Entry], accept_any: bool) -> Vec<Sidecar> {
    subs.iter()
        .filter_map(|s| {
            let tags = sidecar_tags(video_stem, &s.stem, accept_any)?;
            // "Film.srt" says nothing about its language; the text inside often does.
            let lang = tags.lang.or_else(|| crate::media::subs::guess_language(&s.path).map(str::to_string));
            Some(Sidecar { path: path_str(&s.path), lang, format: s.ext.clone(), forced: tags.forced, sdh: tags.sdh, title: tags.title })
        })
        .collect()
}

/// Every video below `dir` becomes an extra of the given kind.
fn collect_extras(dir: &Path, kind: &'static str, depth: usize, out: &mut Vec<FoundFile>) {
    let l = list_dir(dir);
    for f in l.files.iter().filter(|f| f.is_video()) {
        let base = split_extra_suffix(&f.stem).map(|(b, _)| b.to_string()).unwrap_or_else(|| f.stem.clone());
        out.push(f.file(Some(kind), Some(pretty(&base))));
    }
    if depth < 2 {
        for (sub, _) in &l.dirs {
            collect_extras(sub, kind, depth + 1, out);
        }
    }
}

/// Every audio file below `dir` becomes a piece of music of the given kind.
fn collect_music(dir: &Path, kind: &'static str, depth: usize, out: &mut Vec<FoundFile>) {
    let l = list_dir(dir);
    for f in l.files.iter().filter(|f| is_audio_ext(&f.ext)) {
        out.push(f.file(Some(kind), Some(track_title(&f.stem))));
    }
    if depth < 2 {
        for (sub, _) in &l.dirs {
            collect_music(sub, kind, depth + 1, out);
        }
    }
}

/// `theme.mp3` next to a movie or in a show's folder, as Plex, Jellyfin and Kodi use it.
fn theme_files(files: &[Entry], out: &mut Vec<FoundFile>) {
    for f in files.iter().filter(|f| is_audio_ext(&f.ext) && f.stem.eq_ignore_ascii_case("theme")) {
        out.push(f.file(Some("theme"), Some("Theme".to_string())));
    }
}

fn find_nfo(files: &[Entry], names: &[String]) -> Option<(PathBuf, i64)> {
    let nfos: Vec<&Entry> = files.iter().filter(|f| f.ext == "nfo").collect();
    for want in names {
        if let Some(f) = nfos.iter().find(|f| f.stem.to_lowercase() == *want) {
            return Some((f.path.clone(), f.mtime));
        }
    }
    None
}

// ───────────────────────────── movies ─────────────────────────────

pub fn walk_movies(root: &Path, out: &mut Vec<FoundItem>) {
    visit_movie_dir(root, true, false, 0, out);
}

/// The films of a folder that a library of shows has been given as well: what is a show's there, a show's folder
/// or an episode lying loose, is left to that library.
pub fn walk_movies_beside_shows(root: &Path, out: &mut Vec<FoundItem>) {
    visit_movie_dir(root, true, true, 0, out);
}

/// Whether a folder holds one TV show: it has a season's folder with a video in it, or two or more videos of its
/// own that are numbered as episodes of a season ("S01E02", "1x05", "2 сезон 5 серия"), and those are most of its
/// videos. A film's folder is none: a film has no seasons, and one file numbered so beside the film is a part of it
/// or an extra. Only names are looked at.
pub fn is_show_dir(dir: &Path) -> bool {
    let l = list_dir(dir);
    let has_video = |sub: &Path| list_dir(sub).files.iter().any(Entry::is_video);
    if l.dirs.iter().any(|(sub, name)| parse_season_dir(name).is_some_and(|n| n > 0) && has_video(sub)) {
        return true;
    }
    let videos = l.files.iter().filter(|f| f.is_video()).count();
    let episodes = l.files.iter().filter(|f| f.is_video() && parse_episode(&f.stem, false).is_some()).count();
    episodes >= 2 && episodes * 2 > videos
}

/// Whether a video lying loose in a library's folder is an episode the shows walk takes: numbered as one, and named
/// for its show ("The.Expanse.S01E02.mkv").
fn is_loose_episode(f: &Entry) -> bool {
    f.is_video() && parse_episode(&f.stem, false).is_some_and(|ep| ep.show.is_some())
}

/// What a folder inside a folder of media looks like, going by the names in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Looks {
    /// One TV show, for certain: see [`is_show_dir`].
    Show,
    /// Videos numbered one after another: a show kept without seasons ("01 - Pilot.mkv"), or a series of films.
    Numbered,
    /// A film, or films.
    Films,
    /// No video in it.
    Nothing,
}

pub fn looks_like(dir: &Path) -> Looks {
    if is_show_dir(dir) {
        return Looks::Show;
    }
    let l = list_dir(dir);
    let videos: Vec<&Entry> = l.files.iter().filter(|f| f.is_video()).collect();
    let numbered = videos.iter().filter(|f| parse_episode(&f.stem, true).is_some()).count();
    if videos.len() >= 3 && numbered * 3 >= videos.len() * 2 {
        Looks::Numbered
    } else if !videos.is_empty() || l.dirs.iter().any(|(sub, _)| list_dir(sub).files.iter().any(Entry::is_video)) {
        Looks::Films
    } else {
        Looks::Nothing
    }
}

/// How many episodes lie loose in a folder, named for their shows.
pub fn loose_episodes(dir: &Path) -> usize {
    list_dir(dir).files.iter().filter(|f| is_loose_episode(f)).count()
}

fn visit_movie_dir(dir: &Path, is_root: bool, beside_shows: bool, depth: usize, out: &mut Vec<FoundItem>) {
    if depth > 12 {
        return;
    }
    let mut l = list_dir(dir);
    if is_root && beside_shows {
        l.dirs.retain(|(sub, _)| !is_show_dir(sub));
        l.files.retain(|f| !is_loose_episode(f));
    }
    let mut mains: Vec<&Entry> = Vec::new();
    let mut tagged: Vec<(&Entry, String, &'static str)> = Vec::new();
    for f in l.files.iter().filter(|f| f.is_video()) {
        match split_extra_suffix(&f.stem) {
            Some((base, kind)) => tagged.push((f, base.to_lowercase(), kind)),
            None => mains.push(f),
        }
    }
    if mains.is_empty() && !tagged.is_empty() {
        // "Holiday trailer.mkv" with no feature next to it is just a video.
        mains = tagged.drain(..).map(|t| t.0).collect();
    }
    if mains.is_empty() {
        // Perhaps a series kept one film to a folder: "The Hunger Games/01. Голодные игры (2012)/…".
        let mut films: Vec<usize> = Vec::new();
        for (sub, _) in &l.dirs {
            let before = out.len();
            visit_movie_dir(sub, false, false, depth + 1, out);
            if out.len() == before + 1 && out[before].kind == "movie" && out[before].key == path_str(sub) {
                films.push(before);
            }
        }
        let titles: Vec<String> = films.iter().map(|i| out[*i].name.title.clone()).collect();
        let numbers = numbering(&titles.iter().map(String::as_str).collect::<Vec<_>>());
        for (n, i) in films.iter().enumerate() {
            if let (Some(_), Some((_, rest))) = (numbers[n], order_prefix(&titles[n])) {
                out[*i].name.title = rest.trim().to_string();
            }
        }
        if !is_root {
            let clean: Vec<String> = films.iter().map(|i| out[*i].name.title.clone()).collect();
            let folder = parse_movie_name(&name_of(dir)).title;
            if let Some(series) =
                series_name(&folder, &clean.iter().map(String::as_str).collect::<Vec<_>>(), numbers.iter().any(Option::is_some))
            {
                for (n, i) in films.iter().enumerate() {
                    out[*i].series = Some((series.clone(), numbers[n].map(|n| n as i32).unwrap_or(0)));
                }
            }
        }
        return;
    }

    // "01. Голодные игры (2012)", "02. …": numbers that keep a series in order are not part of the names.
    let numbers = numbering(&mains.iter().map(|f| f.stem.as_str()).collect::<Vec<_>>());
    let parsed: Vec<ParsedName> = mains
        .iter()
        .zip(&numbers)
        .map(|(f, number)| match (number, order_prefix(&f.stem)) {
            (Some(_), Some((_, rest))) => parse_movie_name(rest),
            _ => parse_movie_name(&f.stem),
        })
        .collect();
    let same_movie = parsed.iter().all(|p| norm_title(&p.title) == norm_title(&parsed[0].title) && p.year == parsed[0].year);
    let subs: Vec<&Entry> = l.files.iter().filter(|f| is_subtitle_ext(&f.ext)).collect();
    let images: Vec<&Entry> = l.files.iter().filter(|f| is_image_ext(&f.ext)).collect();

    if !is_root && same_movie {
        // One movie per folder; several files are versions of it.
        let folder = parse_movie_name(&name_of(dir));
        let mut name = if folder.year.is_some() || parsed[0].year.is_none() { folder.clone() } else { parsed[0].clone() };
        name.tmdb_id = name.tmdb_id.or(folder.tmdb_id).or(parsed[0].tmdb_id);
        name.imdb_id = name.imdb_id.clone().or(folder.imdb_id.clone()).or(parsed[0].imdb_id.clone());
        if mains.len() == 1 {
            name.edition = name.edition.clone().or(parsed[0].edition.clone());
        }
        let alt_title = name.alt.clone();
        let mut item = FoundItem { kind: "movie", key: path_str(dir), name, alt_title, ..Default::default() };

        let mut extra_subs: Vec<Entry> = Vec::new();
        for (sub, sub_name) in &l.dirs {
            let lower = sub_name.to_lowercase();
            if is_sample_dir(sub_name) {
                continue;
            } else if let Some(kind) = extra_type_for_dir(sub_name) {
                collect_extras(sub, kind, 0, &mut item.files);
            } else if let Some(kind) = music_type_for_dir(sub_name) {
                collect_music(sub, kind, 0, &mut item.files);
            } else if matches!(lower.as_str(), "backdrops" | "backgrounds" | "extrafanart" | "fanart") {
                for f in list_dir(sub).files.iter().filter(|f| is_image_ext(&f.ext)) {
                    item.images.push(f.image("backdrop"));
                }
            } else if is_subs_dir(sub_name) {
                extra_subs.extend(list_dir(sub).files.into_iter().filter(|f| is_subtitle_ext(&f.ext)));
            } else {
                visit_movie_dir(sub, false, false, depth + 1, out);
            }
        }

        let mut main_files = Vec::new();
        for (i, f) in mains.iter().enumerate() {
            let label = if mains.len() > 1 {
                parsed[i].edition.clone().or_else(|| Some(parsed[i].rest.clone()).filter(|r| !r.is_empty()))
            } else {
                None
            };
            let mut file = f.file(None, label);
            file.sidecars = sidecars_for(&f.stem, &subs, mains.len() == 1);
            if i == 0 {
                let from_dir: Vec<&Entry> = extra_subs.iter().collect();
                file.sidecars.extend(sidecars_for(&f.stem, &from_dir, true));
            }
            main_files.push(file);
        }
        for (f, _, kind) in &tagged {
            item.files.push(f.file(Some(*kind), Some(extra_type_label(kind).to_string())));
        }
        theme_files(&l.files, &mut item.files);
        main_files.append(&mut item.files);
        item.files = main_files;

        let stems: Vec<String> = mains.iter().map(|f| f.stem.to_lowercase()).collect();
        let mut wanted = vec!["movie".to_string()];
        wanted.extend(stems.iter().cloned());
        item.nfo = find_nfo(&l.files, &wanted).or_else(|| {
            let nfos: Vec<&Entry> = l.files.iter().filter(|f| f.ext == "nfo").collect();
            (nfos.len() == 1).then(|| (nfos[0].path.clone(), nfos[0].mtime))
        });
        for img in &images {
            let stem = img.stem.to_lowercase();
            let kind = stems.iter().find_map(|v| classify_image(&stem, Some(v), false)).or_else(|| classify_image(&stem, None, true));
            if let Some(kind) = kind {
                item.images.push(img.image(kind));
            }
        }
        out.push(item);
    } else {
        // A folder of loose movies: every file stands on its own. Kept in a folder
        // of their own and numbered or named alike, they are a series.
        let titles: Vec<&str> = parsed.iter().map(|p| p.title.as_str()).collect();
        let series =
            if is_root { None } else { series_name(&parse_movie_name(&name_of(dir)).title, &titles, numbers.iter().any(Option::is_some)) };
        for (i, f) in mains.iter().enumerate() {
            let stem = f.stem.to_lowercase();
            let alt_title = parsed[i].alt.clone();
            let series = series.clone().map(|name| (name, numbers[i].map(|n| n as i32).unwrap_or(0)));
            let mut item =
                FoundItem { kind: "movie", key: path_str(&f.path), name: parsed[i].clone(), alt_title, series, ..Default::default() };
            let mut file = f.file(None, None);
            file.sidecars = sidecars_for(&f.stem, &subs, false);
            item.files.push(file);
            for (t, base, kind) in &tagged {
                if *base == stem {
                    item.files.push(t.file(Some(*kind), Some(extra_type_label(kind).to_string())));
                }
            }
            item.nfo = find_nfo(&l.files, std::slice::from_ref(&stem));
            for img in &images {
                if let Some(kind) = classify_image(&img.stem.to_lowercase(), Some(&stem), false) {
                    item.images.push(img.image(kind));
                }
            }
            out.push(item);
        }
        for (sub, sub_name) in &l.dirs {
            let skip = extra_type_for_dir(sub_name).is_some() || music_type_for_dir(sub_name).is_some();
            if !skip && !is_sample_dir(sub_name) && !is_subs_dir(sub_name) {
                visit_movie_dir(sub, false, false, depth + 1, out);
            }
        }
    }
}

// ───────────────────────────── shows ─────────────────────────────

struct ShowBuilder {
    key: String,
    seasons: BTreeMap<i32, FoundItem>,
    extras: Vec<FoundFile>,
    images: Vec<FoundImage>,
    nfo: Option<(PathBuf, i64)>,
}

impl ShowBuilder {
    fn new(key: String) -> Self {
        ShowBuilder { key, seasons: BTreeMap::new(), extras: Vec::new(), images: Vec::new(), nfo: None }
    }

    fn season(&mut self, n: i32) -> &mut FoundItem {
        let key = format!("{}#S{n}", self.key);
        self.seasons.entry(n).or_insert_with(|| FoundItem { kind: "season", key, index: Some(n), ..Default::default() })
    }

    fn add_episode(&mut self, season: i32, ep: &ParsedEpisode, file: FoundFile, images: Vec<FoundImage>, nfo: Option<(PathBuf, i64)>) {
        let key = format!("{}#S{season}E{}", self.key, ep.episode);
        let s = self.season(season);
        if let Some(existing) = s.children.iter_mut().find(|c| c.key == key) {
            existing.files.push(file); // another version of the same episode
            return;
        }
        let name = ParsedName { title: ep.title.clone().unwrap_or_default(), ..Default::default() };
        s.children.push(FoundItem {
            kind: "episode",
            key,
            name,
            index: Some(ep.episode),
            index_end: ep.episode_end,
            season: Some(season),
            nfo,
            files: vec![file],
            images,
            ..Default::default()
        });
    }

    fn visit(&mut self, dir: &Path, season: Option<i32>, extra: Option<&'static str>, depth: usize) {
        if depth > 5 {
            return;
        }
        let l = list_dir(dir);
        let subs: Vec<&Entry> = l.files.iter().filter(|f| is_subtitle_ext(&f.ext)).collect();
        let images: Vec<&Entry> = l.files.iter().filter(|f| is_image_ext(&f.ext)).collect();
        let mut episode_stems: Vec<String> = Vec::new();

        for f in l.files.iter().filter(|f| f.is_video()) {
            if let Some(kind) = extra {
                self.extras.push(f.file(Some(kind), Some(pretty(&f.stem))));
                continue;
            }
            let parsed = parse_episode(&f.stem, true);
            match (parsed, split_extra_suffix(&f.stem)) {
                (None, Some((base, kind))) => self.extras.push(f.file(Some(kind), Some(pretty(base)))),
                (None, None) => self.extras.push(f.file(Some("other"), Some(pretty(&f.stem)))),
                (Some(ep), _) => {
                    let n = ep.season.or(season).unwrap_or(1);
                    let stem = f.stem.to_lowercase();
                    let mut file = f.file(None, None);
                    file.sidecars = sidecars_for(&f.stem, &subs, false);
                    let thumbs = images
                        .iter()
                        .filter_map(|img| {
                            let kind = classify_image(&img.stem.to_lowercase(), Some(&stem), false)?;
                            Some(img.image(if kind == "poster" { "thumb" } else { kind }))
                        })
                        .collect();
                    let nfo = find_nfo(&l.files, std::slice::from_ref(&stem));
                    episode_stems.push(stem);
                    self.add_episode(n, &ep, file, thumbs, nfo);
                }
            }
        }

        for img in &images {
            let stem = img.stem.to_lowercase();
            if episode_stems.iter().any(|e| stem.starts_with(e.as_str())) {
                continue;
            }
            if depth == 0 {
                if let Some((n, kind)) = classify_season_art(&stem) {
                    self.season(n).images.push(img.image(kind));
                } else if let Some(kind) = classify_image(&stem, None, true) {
                    self.images.push(img.image(kind));
                }
            } else if let (Some(n), Some(kind)) = (season, classify_image(&stem, None, true)) {
                if extra.is_none() {
                    self.season(n).images.push(img.image(kind));
                }
            }
        }
        if depth == 0 {
            self.nfo = find_nfo(&l.files, &["tvshow".to_string()]);
            theme_files(&l.files, &mut self.extras);
        }

        for (sub, name) in &l.dirs {
            if is_sample_dir(name) || is_subs_dir(name) {
                continue;
            }
            if let Some(n) = parse_season_dir(name) {
                self.visit(sub, Some(n), extra, depth + 1);
            } else if let Some(kind) = music_type_for_dir(name) {
                collect_music(sub, kind, 0, &mut self.extras);
            } else if let Some(kind) = extra_type_for_dir(name) {
                self.visit(sub, season, Some(kind), depth + 1);
            } else {
                self.visit(sub, season, extra, depth + 1);
            }
        }
    }

    fn build(mut self, name: ParsedName) -> Option<FoundItem> {
        // A season only exists while it has episodes.
        self.seasons.retain(|_, s| !s.children.is_empty());
        if self.seasons.is_empty() {
            return None;
        }
        for s in self.seasons.values_mut() {
            s.children.sort_by_key(|c| c.index);
        }
        Some(FoundItem {
            kind: "show",
            key: self.key,
            alt_title: name.alt.clone(),
            name,
            nfo: self.nfo,
            files: self.extras,
            images: self.images,
            children: self.seasons.into_values().collect(),
            ..Default::default()
        })
    }
}

pub fn walk_shows(root: &Path, out: &mut Vec<FoundItem>) {
    visit_shows_dir(root, false, out);
}

/// The shows of a folder that a library of films has been given as well: only what is a show's there is taken, a
/// show's folder or an episode lying loose. The films are that library's.
pub fn walk_shows_beside_movies(root: &Path, out: &mut Vec<FoundItem>) {
    visit_shows_dir(root, true, out);
}

fn visit_shows_dir(root: &Path, beside_movies: bool, out: &mut Vec<FoundItem>) {
    let l = list_dir(root);
    let mut shows: Vec<(String, ParsedName, ShowBuilder)> = Vec::new();
    for (dir, dir_name) in &l.dirs {
        if beside_movies && !is_show_dir(dir) {
            continue;
        }
        let name = parse_show_name(dir_name);
        let mut b = ShowBuilder::new(path_str(dir));
        b.visit(dir, None, None, 0);
        shows.push((norm_title(&name.title), name, b));
    }
    // Episodes dropped straight into the library root are grouped by show name.
    let subs: Vec<&Entry> = l.files.iter().filter(|f| is_subtitle_ext(&f.ext)).collect();
    for f in l.files.iter().filter(|f| f.is_video()) {
        let Some(ep) = parse_episode(&f.stem, false) else { continue };
        let Some(show) = ep.show.clone() else { continue };
        let norm = norm_title(&show);
        let pos = shows
            .iter()
            .position(|(n, name, _)| *n == norm && (ep.show_year.is_none() || name.year.is_none() || name.year == ep.show_year));
        let pos = pos.unwrap_or_else(|| {
            let name = ParsedName { title: show.clone(), year: ep.show_year, ..Default::default() };
            shows.push((norm.clone(), name, ShowBuilder::new(path_str(&root.join(&show)))));
            shows.len() - 1
        });
        let mut file = f.file(None, None);
        file.sidecars = sidecars_for(&f.stem, &subs, false);
        let nfo = find_nfo(&l.files, &[f.stem.to_lowercase()]);
        shows[pos].2.add_episode(ep.season.unwrap_or(1), &ep, file, Vec::new(), nfo);
    }
    out.extend(shows.into_iter().filter_map(|(_, name, b)| b.build(name)));
}

// ─────────────────────── photos and home videos ───────────────────────

pub fn walk_personal(root: &Path, photos: bool, out: &mut Vec<FoundItem>) {
    let mut albums: BTreeMap<PathBuf, Vec<FoundItem>> = BTreeMap::new();
    let walker = walkdir::WalkDir::new(root).follow_links(true).max_depth(24).into_iter().filter_entry(|e| {
        e.depth() == 0
            || name_as_text(e.path(), e.file_name())
                .is_some_and(|name| !(e.file_type().is_dir() && is_junk_dir(&name)) && !name.starts_with('.'))
    });
    for e in walker {
        let e = match e {
            Ok(e) => e,
            Err(error) => {
                if let Some(io) = error.io_error() {
                    note_read_error(error.path().unwrap_or(root), io);
                }
                continue;
            }
        };
        if !e.file_type().is_file() {
            continue;
        }
        let path = e.path();
        let ext = ext_of(path);
        let kind = if is_video_ext(&ext) {
            "video"
        } else if photos && is_image_ext(&ext) {
            "photo"
        } else {
            continue;
        };
        let Ok(meta) = e.metadata() else { continue };
        let stem = stem_of(path);
        if kind == "video" && is_sample(&stem) {
            continue;
        }
        let file = FoundFile { path: path.to_path_buf(), size: meta.len(), mtime: mtime_of(&meta), ..Default::default() };
        let item = FoundItem {
            kind,
            key: path_str(path),
            name: ParsedName { title: stem, ..Default::default() },
            files: vec![file],
            ..Default::default()
        };
        albums.entry(path.parent().unwrap_or(root).to_path_buf()).or_default().push(item);
    }
    for (dir, mut children) in albums {
        children.sort_by(|a, b| a.key.cmp(&b.key));
        let rel = dir.strip_prefix(root).ok().map(|r| crate::util::nfc(&path_str(r))).filter(|r| !r.is_empty());
        out.push(FoundItem {
            kind: "album",
            key: path_str(&dir),
            name: ParsedName { title: name_of(&dir), ..Default::default() },
            alt_title: rel,
            children,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Links that lead nowhere and folders locked by their mode: Unix's.
    #[cfg(unix)]
    #[test]
    fn what_cannot_be_read_is_reported_not_passed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let film = tmp.path().join("Film (2000)");
        std::fs::create_dir_all(&film).unwrap();
        std::fs::write(film.join("Film (2000).mkv"), b"x").unwrap();
        // Links that lead nowhere or to themselves say nothing about the storage.
        std::os::unix::fs::symlink("nowhere", tmp.path().join("gone")).unwrap();
        std::os::unix::fs::symlink("loop", tmp.path().join("loop")).unwrap();
        take_read_errors();
        let mut out = Vec::new();
        walk_movies(tmp.path(), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(take_read_errors(), ReadErrors::default());
        let mut personal = Vec::new();
        walk_personal(tmp.path(), false, &mut personal);
        assert_eq!(take_read_errors(), ReadErrors::default());

        // SAFETY: no arguments, no failure mode.
        if unsafe { libc::geteuid() } == 0 {
            return; // root reads everything; the rest needs an ordinary user
        }
        let locked = tmp.path().join("Locked (2001)");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("Locked (2001).mkv"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let mut out = Vec::new();
        walk_movies(tmp.path(), &mut out);
        let errors = take_read_errors();
        let mut personal = Vec::new();
        walk_personal(tmp.path(), false, &mut personal);
        let personal_errors = take_read_errors();
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(out.len(), 1, "the readable film is still found");
        assert_eq!((errors.count, errors.first.as_ref().map(|(p, _)| p.clone())), (1, Some(locked.clone())));
        assert_eq!(personal_errors.count, 1);
        // Asking again starts from nothing.
        assert_eq!(take_read_errors(), ReadErrors::default());
    }
    use std::fs;

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    /// Every video a walk took, in whatever title, season or episode it stands.
    fn videos_of(items: &[FoundItem]) -> Vec<String> {
        let mut out = Vec::new();
        for i in items {
            out.extend(i.files.iter().map(|f| path_str(&f.path)));
            out.extend(videos_of(&i.children));
        }
        out
    }

    #[test]
    fn films_and_shows_in_one_folder_are_each_taken_by_their_own_library() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let all = [
            "Heat (1995)/Heat (1995).mkv",
            "Kill Bill/Kill Bill Vol. 1 (2003).mkv",
            "Kill Bill/Kill Bill Vol. 2 (2004).mkv",
            "Alien.1979.1080p.mkv",
            // One file named like an episode beside a film makes no show of the folder: both stay with the films.
            "Odd (2001)/Odd (2001).mkv",
            "Odd (2001)/Odd.S01E01.mkv",
            // Shows: with seasons' folders and plain numbers, with episodes named for the season, and loose.
            "Breaking Bad/Season 01/01 - Pilot.mkv",
            "Breaking Bad/Season 01/02 - Cat's in the Bag.mkv",
            "The Wire/The.Wire.S01E01.mkv",
            "The Wire/The.Wire.S01E02.mkv",
            "The Wire/The.Wire.S01E03.mkv",
            "The.Expanse.S01E01.Dulcinea.mkv",
            "The.Expanse.S01E02.The.Big.Empty.mkv",
        ];
        for f in all {
            touch(r, f);
        }
        assert!(is_show_dir(&r.join("Breaking Bad")) && is_show_dir(&r.join("The Wire")));
        assert!(!is_show_dir(&r.join("Heat (1995)")) && !is_show_dir(&r.join("Kill Bill")) && !is_show_dir(&r.join("Odd (2001)")));
        // A folder of specials alone, or a season's folder with nothing in it, makes no show.
        touch(r, "Extras/Specials/Making of.mkv");
        fs::create_dir_all(r.join("Empty/Season 1")).unwrap();
        assert!(!is_show_dir(&r.join("Extras")) && !is_show_dir(&r.join("Empty")));
        fs::remove_dir_all(r.join("Extras")).unwrap();
        fs::remove_dir_all(r.join("Empty")).unwrap();

        let (mut films, mut shows) = (Vec::new(), Vec::new());
        walk_movies_beside_shows(r, &mut films);
        walk_shows_beside_movies(r, &mut shows);
        let mut film_titles: Vec<&str> = films.iter().map(|f| f.name.title.as_str()).collect();
        film_titles.sort();
        assert_eq!(film_titles, ["Alien", "Heat", "Kill Bill Vol. 1", "Kill Bill Vol. 2", "Odd", "Odd S01E01"]);
        assert!(films.iter().all(|f| f.kind == "movie"));
        let mut show_titles: Vec<&str> = shows.iter().map(|s| s.name.title.as_str()).collect();
        show_titles.sort();
        assert_eq!(show_titles, ["Breaking Bad", "The Expanse", "The Wire"]);
        assert!(shows.iter().all(|s| s.kind == "show"));

        // Between them they take every video, and none twice.
        let mut taken = videos_of(&films);
        taken.extend(videos_of(&shows));
        taken.sort();
        let mut there: Vec<String> = all.iter().map(|f| path_str(&r.join(f))).collect();
        there.sort();
        assert_eq!(taken, there);

        // Alone in the folder, a library of films takes all of it, as it always did.
        let mut films = Vec::new();
        walk_movies(r, &mut films);
        let mut taken = videos_of(&films);
        taken.sort();
        assert_eq!(taken, there);
    }

    #[test]
    fn what_a_folder_of_media_looks_like() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "Show/Season 2/a.mkv",
            "Numbered/01 - Pilot.mkv",
            "Numbered/02 - Second.mkv",
            "Numbered/03 - Third.mkv",
            "Film (2000)/Film (2000).mkv",
            "Saga/One (2001)/One (2001).mkv",
            "Two/01 - a.mkv",
            "Two/02 - b.mkv",
            "Art/poster.jpg",
            "Loose.Show.S01E01.mkv",
            "Loose.Show.S01E02.mkv",
            "S01E03.mkv",
            "Film.mkv",
        ] {
            touch(r, f);
        }
        let looks = |name: &str| looks_like(&r.join(name));
        assert_eq!(looks("Show"), Looks::Show);
        assert_eq!(looks("Numbered"), Looks::Numbered);
        // Two numbered videos are as likely a film in two parts.
        assert_eq!((looks("Film (2000)"), looks("Saga"), looks("Two")), (Looks::Films, Looks::Films, Looks::Films));
        assert_eq!(looks("Art"), Looks::Nothing);
        // Loose episodes are those that name their show: the shows walk can place no others.
        assert_eq!(loose_episodes(r), 2);
    }

    #[test]
    fn names_in_cyrillic() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "Головоломка 2_2024_BDRip-AVC.mkv",
            "Побег из Шоушенка (The Shawshank Redemption) 1994 BDRip.mkv",
            // The way macOS stores "Тёмный рыцарь": letters and their marks apart.
            "Те\u{0308}мныи\u{0306} рыцарь (2008).mkv",
            "Те\u{0308}мныи\u{0306} рыцарь (2008).en.srt",
            "Брат 2 (2000)/Брат 2.mkv",
            "Брат 2 (2000)/Субтитры/Брат 2.eng.srt",
            "Брат 2 (2000)/Трейлеры/Трейлер.mp4",
            "Брат 2 (2000)/Сэмпл/sample.mkv",
            "Сериалы/Во все тяжкие (2008)/Сезон 1/Во все тяжкие - 1 сезон 1 серия.mkv",
            "Сериалы/Во все тяжкие (2008)/Сезон 1/02 серия.mkv",
            "Сериалы/Во все тяжкие (2008)/2-й сезон/3-я серия.mkv",
            "Сериалы/Чернобыль. Сезон 1. Серия 2.mkv",
            "Сериалы/Чернобыль s01e01.mkv",
        ] {
            touch(r, f);
        }
        // A subtitle file that does not name its language, in Windows-1251 as most older ones are.
        let speech = "1\n00:00:01,000 --> 00:00:04,000\nВы гангстеры? Нет, мы русские.\n\n2\n00:00:05,000 --> 00:00:08,000\n\
                      В чём сила, брат? Сила в правде, у кого правда, тот и сильней.\n";
        fs::write(r.join("Брат 2 (2000)/Брат 2.srt"), encoding_rs::WINDOWS_1251.encode(speech).0).unwrap();

        let mut out = Vec::new();
        walk_movies(r, &mut out);
        out.retain(|i| !i.key.contains("Сериалы"));
        out.sort_by(|a, b| a.name.title.cmp(&b.name.title));
        let titles: Vec<_> = out.iter().map(|i| (i.name.title.as_str(), i.name.year, i.alt_title.as_deref())).collect();
        assert_eq!(
            titles,
            vec![
                ("Брат 2", Some(2000), None),
                ("Головоломка 2", Some(2024), None),
                ("Побег из Шоушенка", Some(1994), Some("The Shawshank Redemption")),
                ("Тёмный рыцарь", Some(2008), None),
            ]
        );
        let brat = &out[0];
        let subs: Vec<_> = brat.files[0].sidecars.iter().map(|s| s.lang.as_deref()).collect();
        assert_eq!(subs, vec![Some("ru"), Some("en")], "one told by its text, one by its name in the Субтитры folder");
        let extras: Vec<_> = brat.files.iter().filter_map(|f| f.extra_type).collect();
        assert_eq!(extras, vec!["trailer"], "the trailer is an extra, the sample is nothing");
        // The subtitle next to the film stored the macOS way is found whatever form its own name is in.
        assert_eq!(out[3].files[0].sidecars.len(), 1);

        let mut shows = Vec::new();
        walk_shows(&r.join("Сериалы"), &mut shows);
        shows.sort_by(|a, b| a.name.title.cmp(&b.name.title));
        let episodes = |show: &FoundItem| -> Vec<(i32, i32)> {
            show.children.iter().flat_map(|s| s.children.iter().map(|e| (e.season.unwrap(), e.index.unwrap()))).collect()
        };
        assert_eq!(
            (shows[0].name.title.as_str(), shows[0].name.year, episodes(&shows[0])),
            ("Во все тяжкие", Some(2008), vec![(1, 1), (1, 2), (2, 3)])
        );
        assert_eq!((shows[1].name.title.as_str(), episodes(&shows[1])), ("Чернобыль", vec![(1, 1), (1, 2)]));
    }

    #[test]
    fn films_kept_together_are_a_series_without_their_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            // Loose in one folder, numbered: the layout of the library this was written for.
            "The Hunger Games/01. Голодные игры (2012) BDRip 1080p [HEVC] 10 bit.mkv",
            "The Hunger Games/02. Голодные игры - И вспыхнет пламя (2013) BDRip 1080p [HEVC] 10 bit.mkv",
            "The Hunger Games/03. Голодные игры - Сойка-пересмешница. Часть 1(2014) BDRip 1080p [HEVC] 10 bit.mkv",
            "The Hunger Games/04. Голодные игры - Сойка-пересмешница. Часть 2(2015) BDRip 1080p [HEVC] 10 bit.mkv",
            "The Hunger Games/04. Голодные игры - Сойка-пересмешница. Часть 2(2015) BDRip 1080p [HEVC] 10 bit.ru.srt",
            // One film to a folder, numbered.
            "Брат/1. Брат (1997)/Брат.mkv",
            "Брат/2. Брат 2 (2000)/Брат 2.mkv",
            // Named alike, no numbers.
            "Назад в будущее/Назад в будущее (1985).mkv",
            "Назад в будущее/Назад в будущее 2 (1989).mkv",
            "Назад в будущее/Назад в будущее 3 (1990).mkv",
            // Films that only share a folder.
            "Ghibli/Princess Mononoke (1997).mkv",
            "Ghibli/Porco Rosso (1992).mkv",
            // Numbered, but not a series by name: the folder says what they are.
            "Советские комедии/1. Бриллиантовая рука (1968).mkv",
            "Советские комедии/2. Кавказская пленница (1966).mkv",
            // One numbered name among others is a title.
            "Разное/1. Mai (2008).mkv",
            "Разное/Heat (1995).mkv",
            // In the library's own folder numbers go, and nothing is a series.
            "001. Сталкер (1979).mkv",
            "002. Солярис (1972).mkv",
        ] {
            touch(r, f);
        }
        let mut out = Vec::new();
        walk_movies(r, &mut out);
        // A film as the walk found it: its title, its year, and the series it is in with its place there.
        type Seen = (String, Option<i32>, Option<(String, i32)>);
        let mut seen: Vec<Seen> = out.iter().map(|i| (i.name.title.clone(), i.name.year, i.series.clone())).collect();
        seen.sort();
        let series = |name: &str, place: i32| Some((name.to_string(), place));
        let film = |title: &str, year: i32, series: Option<(String, i32)>| -> Seen { (title.to_string(), Some(year), series) };
        let mut expect: Vec<Seen> = vec![
            film("1. Mai", 2008, None),
            film("Heat", 1995, None),
            film("Porco Rosso", 1992, None),
            film("Princess Mononoke", 1997, None),
            film("Бриллиантовая рука", 1968, series("Советские комедии", 1)),
            film("Брат", 1997, series("Брат", 1)),
            film("Брат 2", 2000, series("Брат", 2)),
            film("Голодные игры", 2012, series("Голодные игры", 1)),
            film("Голодные игры - И вспыхнет пламя", 2013, series("Голодные игры", 2)),
            film("Голодные игры - Сойка-пересмешница. Часть 1", 2014, series("Голодные игры", 3)),
            film("Голодные игры - Сойка-пересмешница. Часть 2", 2015, series("Голодные игры", 4)),
            film("Кавказская пленница", 1966, series("Советские комедии", 2)),
            film("Назад в будущее", 1985, series("Назад в будущее", 0)),
            film("Назад в будущее 2", 1989, series("Назад в будущее", 0)),
            film("Назад в будущее 3", 1990, series("Назад в будущее", 0)),
            film("Солярис", 1972, None),
            film("Сталкер", 1979, None),
        ];
        expect.sort();
        assert_eq!(seen, expect);
        // The subtitle next to a numbered film is still found by the file's whole name.
        let part2 = out.iter().find(|i| i.name.title.ends_with("Часть 2")).unwrap();
        assert_eq!(part2.files[0].sidecars.len(), 1);
    }

    // A name of bytes that are no text: Windows keeps names as text, so only a Unix disk can hold one.
    #[cfg(unix)]
    #[test]
    fn names_that_are_not_text_are_left_out_and_counted() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        touch(r, "Сталкер (1979).mkv");
        // "Старый фильм (1985).mkv" and a folder "Кино", as bytes of Windows-1251: what an old FTP client left behind.
        let odd_file = r.join(std::ffi::OsStr::from_bytes(b"\xd1\xf2\xe0\xf0\xfb\xe9 \xf4\xe8\xeb\xfc\xec (1985).mkv"));
        let odd_dir = r.join(std::ffi::OsStr::from_bytes(b"\xca\xe8\xed\xee"));
        if fs::write(&odd_file, b"x").is_err() || fs::create_dir(&odd_dir).is_err() {
            return; // this file system only takes UTF-8 names, so there is nothing to meet
        }
        fs::write(odd_dir.join("Inside (2000).mkv"), b"x").unwrap();
        take_read_errors();
        let mut out = Vec::new();
        walk_movies(r, &mut out);
        let errors = take_read_errors();
        assert_eq!(out.iter().map(|i| i.name.title.as_str()).collect::<Vec<_>>(), vec!["Сталкер"]);
        assert_eq!((errors.count, errors.odd_names), (0, 2), "left out, and not taken for storage that cannot be read");
        assert!(errors.first_odd_name.is_some_and(|p| p == odd_file || p == odd_dir));

        let mut personal = Vec::new();
        walk_personal(r, false, &mut personal);
        let errors = take_read_errors();
        assert_eq!(personal.iter().map(|a| a.children.len()).sum::<usize>(), 1);
        assert_eq!((errors.count, errors.odd_names), (0, 2));
    }

    #[test]
    fn theme_music_and_soundtracks() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "Sintel (2010)/Sintel (2010).mkv",
            "Sintel (2010)/theme.mp3",
            "Sintel (2010)/notes.mp3",
            "Sintel (2010)/Soundtrack/01 - Snow Fight.flac",
            "Sintel (2010)/Soundtrack/Disc 2/02. Circling Dragons.mp3",
            "Sintel (2010)/Soundtrack/cover.jpg",
            "Sintel (2010)/theme-music/Main Theme.m4a",
            "Loose.Film.2001.mkv",
            "music/Not A Movie.mp3",
            "Shows/Dark (2017)/Season 01/Dark - S01E01.mkv",
            "Shows/Dark (2017)/theme.ogg",
            "Shows/Dark (2017)/Soundtrack/Intro.opus",
        ] {
            touch(r, f);
        }
        let mut out = Vec::new();
        walk_movies(r, &mut out);
        let sintel = out.iter().find(|i| i.name.title == "Sintel").unwrap();
        let mut music: Vec<_> =
            sintel.files.iter().filter_map(|f| f.extra_type.filter(|k| is_music_type(k)).map(|k| (k, f.label.clone().unwrap()))).collect();
        music.sort();
        assert_eq!(
            music,
            vec![
                ("soundtrack", "Circling Dragons".to_string()),
                ("soundtrack", "Snow Fight".to_string()),
                ("theme", "Main Theme".to_string()),
                ("theme", "Theme".to_string()),
            ]
        );
        // The feature is still the first file, and stray audio is not mistaken for anything.
        assert!(sintel.files[0].extra_type.is_none());
        assert_eq!(sintel.files.len(), 5);
        // A music folder beside loose films does not become a film.
        assert!(out.iter().all(|i| i.name.title != "Not A Movie"));

        let mut shows = Vec::new();
        walk_shows(&r.join("Shows"), &mut shows);
        let mut kinds: Vec<_> = shows[0].files.iter().filter_map(|f| f.extra_type).collect();
        kinds.sort();
        assert_eq!(kinds, vec!["soundtrack", "theme"]);
        assert_eq!(shows[0].children.len(), 1);
    }

    #[test]
    fn movie_folder_with_assets_and_extras() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "The Matrix (1999)/The Matrix (1999).mkv",
            "The Matrix (1999)/The Matrix (1999).ru.srt",
            "The Matrix (1999)/The Matrix (1999)-trailer.mp4",
            "The Matrix (1999)/poster.jpg",
            "The Matrix (1999)/fanart.jpg",
            "The Matrix (1999)/movie.nfo",
            "The Matrix (1999)/Behind The Scenes/Making Of.mkv",
            "The Matrix (1999)/Trailers/Teaser.mp4",
            "The Matrix (1999)/backdrops/one.jpg",
            "The Matrix (1999)/Sample/sample.mkv",
            "Collection/Alien (1979)/Alien.1979.1080p.mkv",
            "Collection/Alien (1979)/Alien.1979.2160p.mkv",
            "Heat.1995.BluRay.mkv",
            "Heat.1995.BluRay-poster.jpg",
            "Ronin (1998).avi",
            "Ronin (1998).en.srt",
            ".hidden/Secret (2000).mkv",
        ] {
            touch(r, f);
        }
        let mut out = Vec::new();
        walk_movies(r, &mut out);
        out.sort_by(|a, b| a.name.title.cmp(&b.name.title));
        let titles: Vec<_> = out.iter().map(|i| (i.name.title.as_str(), i.name.year)).collect();
        assert_eq!(titles, vec![("Alien", Some(1979)), ("Heat", Some(1995)), ("Ronin", Some(1998)), ("The Matrix", Some(1999))]);

        let alien = &out[0];
        assert_eq!(alien.files.len(), 2);
        assert_eq!(alien.files[0].label.as_deref(), Some("1080p"));

        let heat = &out[1];
        assert_eq!(heat.images.len(), 1);
        assert_eq!(heat.images[0].kind, "poster");
        assert_eq!(out[2].files[0].sidecars.len(), 1);

        let matrix = &out[3];
        let mains: Vec<_> = matrix.files.iter().filter(|f| f.extra_type.is_none()).collect();
        assert_eq!(mains.len(), 1);
        assert_eq!(mains[0].sidecars[0].lang.as_deref(), Some("ru"));
        let mut extras: Vec<_> = matrix.files.iter().filter_map(|f| f.extra_type).collect();
        extras.sort();
        assert_eq!(extras, vec!["behindthescenes", "trailer", "trailer"]);
        let mut kinds: Vec<_> = matrix.images.iter().map(|i| i.kind).collect();
        kinds.sort();
        assert_eq!(kinds, vec!["backdrop", "backdrop", "poster"]);
        assert!(matrix.nfo.is_some());
    }

    #[test]
    fn show_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "Breaking Bad (2008)/Season 01/Breaking.Bad.S01E01.Pilot.mkv",
            "Breaking Bad (2008)/Season 01/Breaking.Bad.S01E01.Pilot.en.srt",
            "Breaking Bad (2008)/Season 01/Breaking.Bad.S01E02.mkv",
            "Breaking Bad (2008)/Season 02/01 - Seven Thirty-Seven.mkv",
            "Breaking Bad (2008)/Specials/S00E01 - Good Cop Bad Cop.mkv",
            "Breaking Bad (2008)/Extras/Interview.mkv",
            "Breaking Bad (2008)/poster.jpg",
            "Breaking Bad (2008)/season01-poster.jpg",
            "Breaking Bad (2008)/tvshow.nfo",
            "Loose.Show.S02E03.720p.mkv",
            "Loose.Show.S02E04.720p.mkv",
            "Empty Show/readme.txt",
        ] {
            touch(r, f);
        }
        let mut out = Vec::new();
        walk_shows(r, &mut out);
        out.sort_by(|a, b| a.name.title.cmp(&b.name.title));
        assert_eq!(out.len(), 2);
        let bb = &out[0];
        assert_eq!((bb.name.title.as_str(), bb.name.year), ("Breaking Bad", Some(2008)));
        let seasons: Vec<_> = bb.children.iter().map(|s| (s.index.unwrap(), s.children.len())).collect();
        assert_eq!(seasons, vec![(0, 1), (1, 2), (2, 1)]);
        let s1 = &bb.children[1];
        assert_eq!(s1.images.len(), 1);
        assert_eq!(s1.children[0].name.title, "Pilot");
        assert_eq!(s1.children[0].files[0].sidecars.len(), 1);
        assert_eq!(bb.children[2].children[0].name.title, "Seven Thirty-Seven");
        assert_eq!(bb.files.len(), 1);
        assert_eq!(bb.images.len(), 1);
        assert!(bb.nfo.is_some());
        let loose = &out[1];
        assert_eq!(loose.name.title, "Loose Show");
        assert_eq!(loose.children[0].children.len(), 2);
    }

    #[test]
    fn personal_albums() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for f in [
            "2024/Hawaii/IMG_0001.jpg",
            "2024/Hawaii/IMG_0002.HEIC",
            "2024/Hawaii/clip.mov",
            "2024/notes.txt",
            "top.png",
            "@eaDir/thumb.jpg",
        ] {
            touch(r, f);
        }
        let mut out = Vec::new();
        walk_personal(r, true, &mut out);
        assert_eq!(out.len(), 2);
        let hawaii = out.iter().find(|a| a.name.title == "Hawaii").unwrap();
        assert_eq!(hawaii.children.len(), 3);
        assert_eq!(hawaii.alt_title.as_deref(), Some("2024/Hawaii"));
        let mut videos = Vec::new();
        walk_personal(r, false, &mut videos);
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].children.len(), 1);
    }
}
