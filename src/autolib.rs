//! TV shows the server comes upon are added by themselves.
//!
//! Someone who set the server up with their films, and later starts keeping
//! shows, should not have to say so. After a scan the server looks in two
//! places:
//!
//! - beside the libraries: a folder next to a library's folder that holds
//!   shows (`/video/Movies` is a library, and `/video/TV Shows` turns up)
//!   becomes a library of shows;
//! - among the films: when shows' folders stand in a films library's folder,
//!   a library of shows is made of that same folder. From then on each of
//!   the two takes what is its own there (see `scan::walk`), so a show kept
//!   among the films is a show, and not a handful of films.
//!
//! Shows that are found join the library of shows there is, as one more of
//! its folders: there is one Shows tab, however many places the shows are kept
//! in. Without one, they become one.
//!
//! Only shows are added so: films, photos and home videos stay what the owner
//! chose. A folder of shows the owner takes away again, with its library or
//! out of it, is not added again, and the setting [`SETTING`] turns the whole
//! of it off.

use crate::db::Db;
use crate::error::Result;
use crate::scan::walk::{self, Looks};
use rusqlite::params;
use std::path::{Path, PathBuf};

/// "0" turns it off. On unless someone does.
pub const SETTING: &str = "libraries.find_shows";
/// The folders a library of shows was removed from, as a JSON list: they are left alone from then on.
const LEFT_ALONE: &str = "libraries.left_alone";

/// The folders a library of shows was made of because shows stood among a films library's films there, as a JSON
/// list. Such a library takes only what is a show's in its folder, whether or not the films library is still there:
/// the rest of the folder is films, and would make poor shows.
const AMONG_FILMS: &str = "libraries.shows_among_films";

/// The libraries this module made and the owner has not touched since, as a JSON list of ids.
const MADE_HERE: &str = "libraries.found";

/// How many folders one look may list. Media is often on a network share, and a look follows every scan.
const BUDGET: usize = 600;
/// How many of a folder's folders say what it holds.
const SAMPLE: usize = 40;

pub fn enabled(db: &Db) -> bool {
    db.setting_bool(SETTING, true)
}

/// A library as this module needs it.
#[derive(Debug, Clone)]
pub struct Library {
    pub id: i64,
    pub kind: String,
    pub paths: Vec<String>,
}

/// A folder of shows the libraries do not have yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: String,
    /// The library of films that was given this very folder, when the shows stand among its films.
    pub among: Option<i64>,
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Whether a folder beside a library holds TV shows: its name may say so, and otherwise its folders must, at least
/// one of them for certain and most of them by their looks.
fn holds_shows(dir: &Path, budget: &mut usize) -> bool {
    let named = dir.file_name().and_then(|n| n.to_str()).and_then(crate::setup::kind_for_name);
    if named.is_some_and(|kind| kind != "shows") {
        // "Movies", "Photos": it says itself what it is.
        return false;
    }
    let (mut sure, mut shows, mut films) = (0usize, 0usize, 0usize);
    for sub in crate::setup::subfolders(dir).into_iter().take(SAMPLE) {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        match walk::looks_like(&sub) {
            Looks::Show => {
                sure += 1;
                shows += 1;
            }
            Looks::Numbered => shows += 1,
            Looks::Films => films += 1,
            Looks::Nothing => {}
        }
    }
    if walk::loose_episodes(dir) >= 2 {
        sure += 1;
        shows += 1;
    }
    if named == Some("shows") {
        shows > 0
    } else {
        sure > 0 && shows > films
    }
}

/// Whether shows' folders stand among a films library's films in `root`. The library's own files say where to
/// look, so that a folder of two thousand films is not listed once more after every scan: a show taken for films
/// left files numbered as episodes, or files under a season's folder.
fn shows_among(root: &Path, files: &[String], budget: &mut usize) -> bool {
    let mut suspects: Vec<PathBuf> = Vec::new();
    let mut loose = 0usize;
    for file in files {
        let Ok(rest) = Path::new(file).strip_prefix(root) else { continue };
        let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let stem = Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let episode = crate::scan::names::parse_episode(&stem, false);
        match parts.len() {
            0 => {}
            1 => loose += usize::from(episode.is_some_and(|e| e.show.is_some())),
            _ => {
                let in_season =
                    parts.get(1).is_some_and(|p| parts.len() > 2 && crate::scan::names::parse_season_dir(p).is_some_and(|n| n > 0));
                let top = root.join(&parts[0]);
                if (episode.is_some() || in_season) && !suspects.contains(&top) {
                    suspects.push(top);
                }
            }
        }
    }
    if loose >= 2 {
        return true;
    }
    suspects.into_iter().any(|dir| {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        walk::is_show_dir(&dir)
    })
}

/// Looks for shows the libraries do not have: beside every library's folders, and among the films of the library
/// just scanned (`scanned`, with its files). `left_alone` are folders a library of shows was removed from.
pub fn look(libraries: &[Library], scanned: Option<(i64, &[String])>, left_alone: &[String]) -> Vec<Found> {
    let mut budget = BUDGET;
    let mut found: Vec<Found> = Vec::new();
    let taken: Vec<PathBuf> = libraries.iter().flat_map(|l| l.paths.iter().map(PathBuf::from)).collect();
    let shows: Vec<&String> = libraries.iter().filter(|l| l.kind == "shows").flat_map(|l| l.paths.iter()).collect();
    let left = |path: &str| left_alone.iter().any(|p| p == path);

    // Among the films.
    if let Some((id, files)) = scanned {
        if let Some(films) = libraries.iter().find(|l| l.id == id && l.kind == "movies") {
            for root in &films.paths {
                if shows.contains(&root) || left(root) || !Path::new(root).is_dir() {
                    continue;
                }
                if shows_among(Path::new(root), files, &mut budget) {
                    found.push(Found { path: root.clone(), among: Some(id) });
                }
            }
        }
    }

    // Beside the libraries.
    let mut parents: Vec<PathBuf> = Vec::new();
    for path in &taken {
        // A library that is a whole disk or share has no folder it stands in: nothing is looked for in `/`.
        let Some(parent) = path.parent().filter(|p| p.parent().is_some()) else { continue };
        if !parents.iter().any(|p| p == parent) {
            parents.push(parent.to_path_buf());
        }
    }
    for parent in parents {
        for dir in crate::setup::subfolders(&parent) {
            let Ok(real) = std::fs::canonicalize(&dir) else { continue };
            let path = real.to_string_lossy().into_owned();
            if taken.iter().any(|t| overlaps(&real, t)) || left(&path) || found.iter().any(|f| overlaps(&real, Path::new(&f.path))) {
                continue;
            }
            if budget == 0 {
                return found;
            }
            budget -= 1;
            if holds_shows(&real, &mut budget) {
                found.push(Found { path, among: None });
            }
        }
    }
    found
}

/// The folders in which a library of shows takes only the shows, because it was made of a folder of films.
pub fn among_films(db: &Db) -> Vec<String> {
    db.setting(AMONG_FILMS).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

fn made_here(db: &Db) -> Vec<i64> {
    db.setting(MADE_HERE).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

/// A library this module made is the owner's from now on (they named it, or removed it): its id means nothing here
/// any more, and may be given to another library later.
pub fn forget(db: &Db, id: i64) -> Result<()> {
    let all = made_here(db);
    if all.contains(&id) {
        let kept: Vec<i64> = all.into_iter().filter(|i| *i != id).collect();
        db.set_setting(MADE_HERE, &serde_json::to_string(&kept)?)?;
    }
    Ok(())
}

/// A library of shows this module made that has one of `paths` among its folders, with those folders. Someone
/// adding their shows by hand a moment after the server came upon them (the setup wizard does, one library after
/// another) means that library, and gets it under their own name instead of a second one over the same folder.
pub fn made_of(db: &Db, conn: &rusqlite::Connection, paths: &[String]) -> rusqlite::Result<Option<(i64, Vec<String>)>> {
    for id in made_here(db) {
        let theirs: Option<String> =
            rusqlite::OptionalExtension::optional(
                conn.query_row("SELECT paths FROM libraries WHERE id=?1 AND kind='shows'", [id], |r| r.get(0)),
            )?;
        let theirs: Vec<String> = theirs.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default();
        if theirs.iter().any(|p| paths.contains(p)) {
            return Ok(Some((id, theirs)));
        }
    }
    Ok(None)
}

fn left_alone(db: &Db) -> Vec<String> {
    db.setting(LEFT_ALONE).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

/// The owner removed a library of shows: its folders are not made a library again by this module.
pub fn leave_alone(db: &Db, paths: &[String]) -> Result<()> {
    let mut all = left_alone(db);
    for p in paths {
        if !all.contains(p) {
            all.push(p.clone());
        }
    }
    db.set_setting(LEFT_ALONE, &serde_json::to_string(&all)?)?;
    Ok(())
}

/// The owner made a library of these folders themselves: whatever was said about them before no longer holds.
pub fn taken_up(db: &Db, paths: &[String]) -> Result<()> {
    let all = left_alone(db);
    let kept: Vec<&String> = all.iter().filter(|p| !paths.contains(p)).collect();
    if kept.len() != all.len() {
        db.set_setting(LEFT_ALONE, &serde_json::to_string(&kept)?)?;
    }
    Ok(())
}

/// A name for a library of shows that no library has yet: "TV shows", in the language of the menus where one is
/// set, else the folder's own name, else that with a number.
fn name_for(taken: &[String], folder: &str, russian: bool) -> String {
    let free = |name: &str| !taken.iter().any(|t| t.to_lowercase() == name.to_lowercase());
    let usual = if russian { "Сериалы" } else { "TV shows" };
    if free(usual) {
        return usual.to_string();
    }
    if !folder.is_empty() && free(folder) {
        return folder.to_string();
    }
    (2..).map(|n| format!("{usual} {n}")).find(|name| free(name)).unwrap_or_else(|| usual.to_string())
}

/// A folder of shows that was given to a library.
#[derive(Debug, Clone, PartialEq)]
pub struct Added {
    /// The library of shows it is in now, and that library's name.
    pub id: i64,
    pub name: String,
    pub found: Found,
    /// It joined a library that was there; otherwise the library was made for it.
    pub joined: bool,
}

/// Looks, after a scan of `scanned`, and gives each folder of shows found to the library of shows: the first there
/// is, or one made for them. The caller has that library scanned, and the films library the shows were found among
/// scanned again, so that it lets go of them.
pub fn add_found(db: &Db, scanned: i64) -> Result<Vec<Added>> {
    if !enabled(db) {
        return Ok(Vec::new());
    }
    let (libraries, files) = {
        let c = db.get()?;
        let mut stmt = c.prepare("SELECT id, kind, paths FROM libraries ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut libraries = Vec::new();
        for row in rows {
            let (id, kind, paths) = row?;
            libraries.push(Library { id, kind, paths: serde_json::from_str(&paths).unwrap_or_default() });
        }
        // A pinned film's files are its trailers, in the data folder: no part of the library's folders.
        let mut stmt =
            c.prepare("SELECT f.path FROM files f JOIN items i ON i.id=f.item_id WHERE i.library_id=?1 AND i.kind='movie' AND i.wanted=0")?;
        let files: Vec<String> = stmt.query_map([scanned], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        (libraries, files)
    };
    let found = look(&libraries, Some((scanned, &files)), &left_alone(db));
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let c = db.get()?;
    // The library the shows go to: its id, its name and its folders.
    let mut home: Option<(i64, String, Vec<String>)> = match libraries.iter().find(|l| l.kind == "shows") {
        Some(l) => Some((l.id, c.query_row("SELECT name FROM libraries WHERE id=?1", [l.id], |r| r.get(0))?, l.paths.clone())),
        None => None,
    };
    let mut made = None;
    let mut added = Vec::new();
    for f in found {
        let joined = home.is_some();
        let (id, name, paths) = match home.as_mut() {
            Some(home) => home,
            None => {
                let names: Vec<String> = {
                    let mut stmt = c.prepare("SELECT name FROM libraries")?;
                    let rows = stmt.query_map([], |r| r.get(0))?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                let folder = Path::new(&f.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let name = name_for(&names, &folder, crate::api::system::ui_language(db) == "ru");
                c.execute(
                    "INSERT INTO libraries(name, kind, paths, created_at) VALUES(?1, 'shows', '[]', ?2)",
                    params![name, crate::util::now()],
                )?;
                made = Some(c.last_insert_rowid());
                home.insert((c.last_insert_rowid(), name, Vec::new()))
            }
        };
        paths.push(f.path.clone());
        c.execute("UPDATE libraries SET paths=?1 WHERE id=?2", params![serde_json::to_string(&paths)?, *id])?;
        added.push(Added { id: *id, name: name.clone(), found: f, joined });
    }
    if let Some(id) = made {
        let mut all = made_here(db);
        all.push(id);
        db.set_setting(MADE_HERE, &serde_json::to_string(&all)?)?;
    }
    let mut among = among_films(db);
    let before = among.len();
    for a in added.iter().filter(|a| a.found.among.is_some()) {
        if !among.contains(&a.found.path) {
            among.push(a.found.path.clone());
        }
    }
    if among.len() != before {
        db.set_setting(AMONG_FILMS, &serde_json::to_string(&among)?)?;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(root: &Path, files: &[&str]) {
        for f in files {
            let path = root.join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
    }

    fn lib(id: i64, kind: &str, path: &Path) -> Library {
        Library { id, kind: kind.into(), paths: vec![fs::canonicalize(path).unwrap().to_string_lossy().into_owned()] }
    }

    fn paths(found: &[Found], root: &Path) -> Vec<(String, Option<i64>)> {
        let root = fs::canonicalize(root).unwrap();
        found.iter().map(|f| (Path::new(&f.path).strip_prefix(&root).unwrap().to_string_lossy().into_owned(), f.among)).collect()
    }

    #[test]
    fn shows_beside_a_library_are_found_by_what_their_folders_look_like() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path().join("video");
        touch(
            &r,
            &[
                "Movies/Heat (1995)/Heat (1995).mkv",
                "Movies/Alien (1979)/Alien (1979).mkv",
                // Misspelt, so its name says nothing: its folders do. One is a show for certain, two are numbered.
                "TW Shows/Darkwing Duck S01/Darkwing.Duck.S01E01.avi",
                "TW Shows/Darkwing Duck S01/Darkwing.Duck.S01E02.avi",
                "TW Shows/Chip.n.Dale 1989 720p/01. Piratsy Under the Seas.mkv",
                "TW Shows/Chip.n.Dale 1989 720p/02. Catteries Not Included.mkv",
                "TW Shows/Chip.n.Dale 1989 720p/03. Dale Beside Himself.mkv",
                "TW Shows/Shorts/16.Pixar.BURN-E.2008.mkv",
                // Named for what it is: enough, with one show in it kept any way at all.
                "Сериалы/Кухня/01 серия.mkv",
                "Сериалы/Кухня/02 серия.mkv",
                "Сериалы/Кухня/03 серия.mkv",
                // More films, a folder of mostly films with one show, a series of numbered films, photos: none is a
                // folder of shows.
                "Kids/Up (2009)/Up (2009).mkv",
                "Kids/Cars (2006)/Cars (2006).mkv",
                "Kids/Peppa Pig/Season 1/Peppa.Pig.S01E01.mkv",
                "Sagas/Hunger Games/01. The Hunger Games (2012).mkv",
                "Sagas/Hunger Games/02. Catching Fire (2013).mkv",
                "Sagas/Hunger Games/03. Mockingjay (2014).mkv",
                "Photos/2023/IMG_0001.jpg",
                "Films/Shows that are films/Twin.Peaks.S01E01.mkv",
                "Films/Shows that are films/Twin.Peaks.S01E02.mkv",
                "#recycle/Lost/Lost.S01E01.mkv",
                "#recycle/Lost/Lost.S01E02.mkv",
            ],
        );
        let libraries = [lib(1, "movies", &r.join("Movies"))];
        let found = look(&libraries, None, &[]);
        assert_eq!(paths(&found, &r), [("TW Shows".to_string(), None), ("Сериалы".to_string(), None)]);

        // Once they are libraries, nothing more is found; nor is a folder the owner took a library away from.
        let with = [libraries[0].clone(), lib(2, "shows", &r.join("TW Shows")), lib(3, "shows", &r.join("Сериалы"))];
        assert_eq!(look(&with, None, &[]), []);
        let left = vec![fs::canonicalize(r.join("TW Shows")).unwrap().to_string_lossy().into_owned()];
        assert_eq!(paths(&look(&libraries, None, &left), &r), [("Сериалы".to_string(), None)]);
        // A library that is a whole disk has nothing beside it to look at.
        assert_eq!(look(&[Library { id: 1, kind: "movies".into(), paths: vec!["/".into()] }], None, &[]), []);
    }

    #[test]
    fn shows_among_the_films_are_found_from_what_the_scan_took_for_films() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path().join("Movies");
        let files = [
            "Heat (1995)/Heat (1995).mkv",
            "Breaking Bad/Season 01/01 - Pilot.mkv",
            "Breaking Bad/Season 01/02 - Cat's in the Bag.mkv",
            "The Wire/The.Wire.S01E01.mkv",
            "The Wire/The.Wire.S01E02.mkv",
        ];
        touch(&r, &files);
        let films = lib(1, "movies", &r);
        let root = PathBuf::from(&films.paths[0]);
        let known: Vec<String> = files.iter().map(|f| root.join(f).to_string_lossy().into_owned()).collect();
        let found = look(std::slice::from_ref(&films), Some((1, &known)), &[]);
        assert_eq!(found, [Found { path: films.paths[0].clone(), among: Some(1) }]);
        // A scan of another library is no time to look among these films; and with a library of shows on the
        // folder, or one taken away from it, there is nothing to find.
        assert_eq!(look(std::slice::from_ref(&films), Some((7, &known)), &[]), []);
        assert_eq!(look(std::slice::from_ref(&films), None, &[]), []);
        assert_eq!(look(&[films.clone(), lib(2, "shows", &r)], Some((1, &known)), &[]), []);
        assert_eq!(look(std::slice::from_ref(&films), Some((1, &known)), std::slice::from_ref(&films.paths[0])), []);

        // Films alone: a film in two parts, and one whose name has a season's look, are no show.
        let plain = tmp.path().join("Plain");
        let files =
            ["Kill Bill/Kill Bill Vol. 1 (2003).mkv", "Kill Bill/Kill Bill Vol. 2 (2004).mkv", "Odd/Film.S01E01.mkv", "Odd/Film.mkv"];
        touch(&plain, &files);
        let films = lib(1, "movies", &plain);
        let known: Vec<String> = files.iter().map(|f| Path::new(&films.paths[0]).join(f).to_string_lossy().into_owned()).collect();
        assert_eq!(look(std::slice::from_ref(&films), Some((1, &known)), &[]), []);
    }

    #[test]
    fn a_found_library_takes_a_name_no_library_has() {
        let taken = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(name_for(&taken(&["Movies"]), "TW Shows", false), "TV shows");
        assert_eq!(name_for(&taken(&["Movies"]), "TW Shows", true), "Сериалы");
        assert_eq!(name_for(&taken(&["Movies", "tv shows"]), "Anime", false), "Anime");
        assert_eq!(name_for(&taken(&["TV shows", "Anime"]), "Anime", false), "TV shows 2");
        assert_eq!(name_for(&taken(&["TV shows", "TV shows 2"]), "", false), "TV shows 3");
    }

    #[test]
    fn found_shows_become_a_library_or_join_the_one_there_is_and_what_is_removed_stays_away() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path().join("video");
        touch(
            &r,
            &["Movies/Heat (1995)/Heat (1995).mkv", "TV/Lost/Season 1/Lost.S01E01.mkv", "Anime/Akira Show/Season 1/Akira.S01E01.mkv"],
        );
        let db = Db::open(&tmp.path().join("k.db")).unwrap();
        let films = lib(1, "movies", &r.join("Movies"));
        db.get()
            .unwrap()
            .execute(
                "INSERT INTO libraries(id, name, kind, paths, created_at) VALUES(1, 'Movies', 'movies', ?1, 0)",
                [serde_json::to_string(&films.paths).unwrap()],
            )
            .unwrap();
        let real = |name: &str| fs::canonicalize(r.join(name)).unwrap().to_string_lossy().into_owned();
        let (tv, anime) = (real("TV"), real("Anime"));
        let stored = |id: i64| -> (String, String, Vec<String>) {
            let (kind, name, paths): (String, String, String) = db
                .get()
                .unwrap()
                .query_row("SELECT kind, name, paths FROM libraries WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap();
            (kind, name, serde_json::from_str(&paths).unwrap())
        };

        db.set_setting(SETTING, "0").unwrap();
        assert_eq!(add_found(&db, 1).unwrap(), [], "switched off, nothing is added");
        db.set_setting(SETTING, "1").unwrap();
        // No library of shows yet: one is made for the first folder found, and the second joins it.
        let added = add_found(&db, 1).unwrap();
        assert_eq!(
            added.iter().map(|a| (a.found.path.as_str(), a.joined)).collect::<Vec<_>>(),
            [(anime.as_str(), false), (tv.as_str(), true)]
        );
        let id = added[0].id;
        assert!(added.iter().all(|a| a.id == id && a.name == "TV shows"));
        assert_eq!(stored(id), ("shows".to_string(), "TV shows".to_string(), vec![anime.clone(), tv.clone()]));
        assert_eq!(add_found(&db, 1).unwrap(), [], "what is in a library already is not found again");

        // Someone who adds these shows by hand means the library just made; of other folders, or once it is theirs, none.
        let c = db.get().unwrap();
        assert_eq!(made_of(&db, &c, std::slice::from_ref(&tv)).unwrap(), Some((id, vec![anime.clone(), tv.clone()])));
        assert_eq!(made_of(&db, &c, &["/elsewhere".to_string()]).unwrap(), None);
        forget(&db, id).unwrap();
        assert_eq!(made_of(&db, &c, std::slice::from_ref(&tv)).unwrap(), None);
        drop(c);

        // The owner takes one folder out of the library: it stays out. What they take up again themselves and then
        // drop with the whole library stays away as well.
        db.get()
            .unwrap()
            .execute("UPDATE libraries SET paths=?1 WHERE id=?2", params![serde_json::to_string(&[&tv]).unwrap(), id])
            .unwrap();
        leave_alone(&db, std::slice::from_ref(&anime)).unwrap();
        assert_eq!(add_found(&db, 1).unwrap(), []);
        taken_up(&db, std::slice::from_ref(&anime)).unwrap();
        let again = add_found(&db, 1).unwrap();
        assert_eq!(again.iter().map(|a| (a.id, a.found.path.as_str(), a.joined)).collect::<Vec<_>>(), [(id, anime.as_str(), true)]);
        assert_eq!(stored(id).2, [tv.clone(), anime.clone()]);
        db.get().unwrap().execute("DELETE FROM libraries WHERE id=?1", [id]).unwrap();
        leave_alone(&db, &[tv, anime]).unwrap();
        assert_eq!(add_found(&db, 1).unwrap(), []);
    }
}
