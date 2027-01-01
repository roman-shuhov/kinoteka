//! Library scanning: a single worker thread processes queued libraries, a
//! file watcher and a timer queue rescans.

pub mod names;
pub mod nfo;
pub mod probe;
pub mod sync;
pub mod walk;

use crate::config::Config;
use crate::db::Db;
use crate::plugins::Events;
use crate::util::now;
use anyhow::Result;
use notify::Watcher;
use rayon::prelude::*;
use rusqlite::params;
use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use sync::ProbeJob;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanStatus {
    pub library_id: i64,
    pub running: bool,
    pub queued: bool,
    pub phase: String,
    pub total: usize,
    pub done: usize,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub added: usize,
    pub removed: usize,
    pub updated: usize,
    pub error: Option<String>,
}

pub struct Scanner {
    db: Arc<Db>,
    cfg: Config,
    events: Events,
    status: Mutex<HashMap<i64, ScanStatus>>,
    queue: Mutex<VecDeque<i64>>,
    wake: Condvar,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    /// Libraries with recent file-system activity, waiting to settle.
    pending: Mutex<HashMap<i64, Instant>>,
    watched: Mutex<Vec<(PathBuf, i64)>>,
    pool: rayon::ThreadPool,
    /// Called with the library's id when a scan of it has ended well.
    after_scan: Mutex<Option<AfterScan>>,
    /// The storage accounts a library's folders may be at.
    cloud: Arc<crate::cloud::Cloud>,
}

/// What is run when a scan ends: it is handed the library's id.
type AfterScan = Box<dyn Fn(i64) + Send + Sync>;

enum Probed {
    Video(Result<Box<probe::Probe>>),
    Photo(probe::PhotoInfo),
}

impl Scanner {
    pub fn start(db: Arc<Db>, cfg: Config, events: Events, cloud: Arc<crate::cloud::Cloud>) -> Arc<Scanner> {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 8);
        let scanner = Arc::new(Scanner {
            db,
            cfg,
            events,
            status: Mutex::new(HashMap::new()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            watcher: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            watched: Mutex::new(Vec::new()),
            after_scan: Mutex::new(None),
            cloud,
            pool: rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("probe-{i}")).build().expect("probe pool"),
        });

        let worker = scanner.clone();
        std::thread::Builder::new()
            .name("scanner".into())
            .spawn(move || loop {
                let id = {
                    let mut q = worker.queue.lock().unwrap();
                    loop {
                        if let Some(id) = q.pop_front() {
                            break id;
                        }
                        q = worker.wake.wait(q).unwrap();
                    }
                };
                let scanned = worker.scan_library(id);
                if scanned.is_ok() {
                    if let Some(then) = worker.after_scan.lock().unwrap().as_ref() {
                        then(id);
                    }
                }
                if let Err(e) = scanned {
                    tracing::error!("scan of library {id} failed: {e:#}");
                    worker.update(id, |s| {
                        s.running = false;
                        s.finished_at = Some(now());
                        s.error = Some(format!("{e:#}"));
                    });
                }
            })
            .expect("scanner thread");

        // Debounce file-system events and run the periodic rescan.
        let ticker = scanner.clone();
        std::thread::Builder::new()
            .name("scan-timer".into())
            .spawn(move || {
                let mut last_full = Instant::now();
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let due: Vec<i64> = {
                        let mut pending = ticker.pending.lock().unwrap();
                        let due: Vec<i64> =
                            pending.iter().filter(|(_, t)| t.elapsed() > Duration::from_secs(8)).map(|(id, _)| *id).collect();
                        for id in &due {
                            pending.remove(id);
                        }
                        due
                    };
                    for id in due {
                        ticker.request(id);
                    }
                    let hours: u64 = ticker.db.setting("scan.interval_hours").and_then(|v| v.parse().ok()).unwrap_or(12);
                    if hours > 0 && last_full.elapsed() > Duration::from_secs(hours * 3600) {
                        last_full = Instant::now();
                        ticker.request_all();
                    }
                }
            })
            .expect("scan timer thread");

        scanner.rewatch();
        scanner
    }

    fn update(&self, id: i64, f: impl FnOnce(&mut ScanStatus)) {
        let mut all = self.status.lock().unwrap();
        let s = all.entry(id).or_insert_with(|| ScanStatus { library_id: id, ..Default::default() });
        f(s);
    }

    pub fn status(&self) -> Vec<ScanStatus> {
        let mut v: Vec<ScanStatus> = self.status.lock().unwrap().values().cloned().collect();
        v.sort_by_key(|s| s.library_id);
        v
    }

    pub fn forget(&self, id: i64) {
        self.status.lock().unwrap().remove(&id);
    }

    /// Queues a scan unless that library is already waiting.
    pub fn request(&self, id: i64) {
        {
            let mut q = self.queue.lock().unwrap();
            if q.contains(&id) {
                return;
            }
            q.push_back(id);
        }
        self.update(id, |s| s.queued = true);
        self.wake.notify_one();
    }

    /// What to do each time a library has been scanned (the automatic fetch hangs on here).
    pub fn after_each_scan(&self, then: impl Fn(i64) + Send + Sync + 'static) {
        *self.after_scan.lock().unwrap() = Some(Box::new(then));
    }

    pub fn request_all(&self) {
        let ids: Vec<i64> = self
            .db
            .get()
            .ok()
            .and_then(|c| {
                let mut stmt = c.prepare("SELECT id FROM libraries ORDER BY id").ok()?;
                let ids = stmt.query_map([], |r| r.get(0)).ok()?.flatten().collect();
                Some(ids)
            })
            .unwrap_or_default();
        for id in ids {
            self.request(id);
        }
    }

    /// (Re)registers file-system watches for every library folder.
    pub fn rewatch(self: &Arc<Self>) {
        let libs: Vec<(i64, Vec<String>)> = self
            .db
            .get()
            .ok()
            .and_then(|c| {
                let mut stmt = c.prepare("SELECT id, paths FROM libraries").ok()?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                    .ok()?
                    .flatten()
                    .map(|(id, p)| (id, serde_json::from_str(&p).unwrap_or_default()))
                    .collect();
                Some(rows)
            })
            .unwrap_or_default();
        let mut roots: Vec<(PathBuf, i64)> = Vec::new();
        for (id, paths) in libs {
            for p in paths {
                roots.push((PathBuf::from(p), id));
            }
        }
        *self.watched.lock().unwrap() = roots.clone();

        let me = Arc::downgrade(self);
        let handler = move |res: notify::Result<notify::Event>| {
            let (Ok(event), Some(me)) = (res, me.upgrade()) else { return };
            if matches!(event.kind, notify::EventKind::Access(_)) {
                return;
            }
            let watched = me.watched.lock().unwrap();
            let mut pending = me.pending.lock().unwrap();
            for path in &event.paths {
                for (root, id) in watched.iter() {
                    if path.starts_with(root) {
                        pending.insert(*id, Instant::now());
                    }
                }
            }
        };
        let mut slot = self.watcher.lock().unwrap();
        *slot = None;
        match notify::recommended_watcher(handler) {
            Ok(mut w) => {
                for (root, _) in &roots {
                    if root.is_dir() {
                        if let Err(e) = w.watch(root, notify::RecursiveMode::Recursive) {
                            tracing::warn!("cannot watch {} for changes ({e}); relying on periodic scans", root.display());
                        }
                    }
                }
                *slot = Some(w);
            }
            Err(e) => tracing::warn!("file watching unavailable: {e}"),
        }
    }

    fn probe_one(&self, job: &ProbeJob) -> Probed {
        if job.item_kind == "photo" {
            Probed::Photo(probe::photo_info(&job.path))
        } else {
            Probed::Video(probe::probe_file(&self.cfg.ffprobe, &job.path).map(Box::new))
        }
    }

    fn store_probes(&self, jobs: &[ProbeJob], results: Vec<Probed>) -> Result<()> {
        let mut conn = self.db.get()?;
        let tx = conn.transaction()?;
        for (job, result) in jobs.iter().zip(results) {
            match result {
                Probed::Photo(info) => {
                    tx.execute("UPDATE files SET probed=1 WHERE id=?1", [job.file_id])?;
                    tx.execute(
                        "UPDATE items SET width=?1, height=?2, taken_at=?3 WHERE id=?4",
                        params![info.width, info.height, info.taken_at.unwrap_or(job.mtime), job.item_id],
                    )?;
                }
                Probed::Video(Ok(p)) => {
                    tx.execute("UPDATE files SET probed=1, probe=?1 WHERE id=?2", params![serde_json::to_string(&p)?, job.file_id])?;
                    if job.main {
                        let (w, h) = p.video.as_ref().map(|v| (Some(v.width), Some(v.height))).unwrap_or((None, None));
                        tx.execute(
                            "UPDATE items SET duration=?1, width=?2, height=?3 WHERE id=?4",
                            params![p.duration, w, h, job.item_id],
                        )?;
                        if job.item_kind == "video" {
                            tx.execute("UPDATE items SET taken_at=?1 WHERE id=?2", params![p.created.unwrap_or(job.mtime), job.item_id])?;
                        }
                    }
                }
                Probed::Video(Err(e)) => {
                    tracing::warn!("{}: {e:#}", job.path.display());
                    // ffprobe itself could not be started (not installed yet): leave the
                    // file unanalysed so the next scan tries again. A file ffprobe ran on
                    // and could not read is not retried until it changes.
                    let tool_missing = e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some());
                    if !tool_missing {
                        tx.execute("UPDATE files SET probed=1, probe=NULL WHERE id=?1", [job.file_id])?;
                    }
                    if job.main && job.item_kind == "video" {
                        tx.execute("UPDATE items SET taken_at=COALESCE(taken_at, ?1) WHERE id=?2", params![job.mtime, job.item_id])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn scan_library(&self, id: i64) -> Result<()> {
        let Some(lib) = sync::load_library(&*self.db.get()?, id)? else {
            self.forget(id);
            return Ok(());
        };
        let started = Instant::now();
        self.update(id, |s| {
            *s = ScanStatus { library_id: id, running: true, phase: "Looking for files".into(), started_at: now(), ..Default::default() }
        });
        self.events.emit("library.scan.started", json!({ "library": lib }));

        // A folder that cannot be looked at properly is not a folder whose
        // contents are gone. Only under `roots_ok` may this scan remove
        // anything; under the others everything known stays, and the library
        // says why. A disk that is unplugged or a network share that is
        // offline shows up as one of the three.
        // A folder given to a library of films and to one of shows is shared between them: each takes what is its
        // own there, so that a show kept among the films is a show and not a handful of films.
        let shared: Vec<String> = match lib.kind.as_str() {
            "movies" => sync::folders_of_kind(&*self.db.get()?, "shows")?,
            // A library of shows found among films keeps to the shows there even when the films library is gone.
            "shows" => {
                let mut folders = sync::folders_of_kind(&*self.db.get()?, "movies")?;
                folders.extend(crate::autolib::among_films(&self.db));
                folders
            }
            _ => Vec::new(),
        };
        let mut found = Vec::new();
        let mut roots_ok = Vec::new();
        let mut missing = Vec::new();
        let mut empty = Vec::new();
        let mut unreadable = Vec::new();
        let mut odd_names: Vec<(String, usize, String)> = Vec::new();
        // What a storage service lists for this library's folders there, walked like folders on a disk.
        let mut stored = crate::cloud::Tree::default();
        let mut stored_counts: HashMap<String, usize> = HashMap::new();
        for p in lib.paths.iter().filter(|p| crate::cloud::is_cloud_str(p)) {
            match self.cloud.list(p) {
                Ok((tree, left_out)) => {
                    stored_counts.insert(p.clone(), tree.count());
                    stored.join(tree);
                    if left_out > 0 {
                        odd_names.push((p.clone(), left_out, "a name with \"/\" or \"\\\" in it".to_string()));
                    }
                }
                // A service that does not answer is not a folder whose films are gone.
                Err(e) => unreadable.push(format!("{p} ({})", e.message())),
            }
        }
        walk::walk_stored(Some(Arc::new(stored)));
        for p in &lib.paths {
            let path = Path::new(p);
            let at_service = crate::cloud::is_cloud_str(p);
            if at_service && !stored_counts.contains_key(p) {
                continue;
            }
            if !at_service && !path.is_dir() {
                missing.push(p.clone());
                continue;
            }
            let before = found.len();
            walk::take_read_errors();
            match (lib.kind.as_str(), shared.contains(p)) {
                ("movies", false) => walk::walk_movies(path, &mut found),
                ("movies", true) => walk::walk_movies_beside_shows(path, &mut found),
                ("shows", false) => walk::walk_shows(path, &mut found),
                ("shows", true) => walk::walk_shows_beside_movies(path, &mut found),
                ("photos", _) => walk::walk_personal(path, true, &mut found),
                _ => walk::walk_personal(path, false, &mut found),
            }
            let errors = walk::take_read_errors();
            if let Some(first) = &errors.first_odd_name {
                odd_names.push((p.clone(), errors.odd_names, crate::util::path_str(first)));
            }
            if let Some((place, why)) = &errors.first {
                let more = if errors.count > 1 { format!(", and {} more", errors.count - 1) } else { String::new() };
                unreadable.push(format!("{p} ({} could not be read: {why}{more})", place.display()));
            } else if found.len() == before
                && match stored_counts.get(p) {
                    Some(files) => *files == 0,
                    None => std::fs::read_dir(path).map(|mut d| d.next().is_none()).unwrap_or(true),
                }
            {
                // Nothing at all inside: what an unmounted share looks like.
                empty.push(p.clone());
            } else {
                roots_ok.push(p.clone());
            }
        }
        // An empty folder is only worth a word when the library knows files from it.
        let kept_in_empty: Vec<(String, i64)> = {
            let conn = self.db.get()?;
            let mut kept = Vec::new();
            for p in &empty {
                let prefix = format!("{}/", p.trim_end_matches('/'));
                let known: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM files f JOIN items i ON i.id=f.item_id WHERE i.library_id=?1 AND substr(f.path, 1, ?2)=?3",
                    params![id, prefix.chars().count() as i64, prefix],
                    |r| r.get(0),
                )?;
                if known > 0 {
                    kept.push((p.clone(), known));
                }
            }
            kept
        };

        self.update(id, |s| s.phase = "Updating library".into());
        let first_scan = lib.scanned_at.is_none();
        let res = {
            let mut conn = self.db.get()?;
            let applied = sync::apply(&mut conn, &lib, &roots_ok, &found);
            // What was listed is let go of, whether or not the library took it.
            walk::walk_stored(None);
            applied?
        };
        drop(found);

        let total = res.probe.len();
        self.update(id, |s| {
            s.phase = "Reading media details".into();
            s.total = total;
            s.added = res.added.len();
            s.removed = res.removed.len();
            s.updated = res.updated;
        });
        let done = AtomicUsize::new(0);
        self.pool.install(|| {
            res.probe.par_chunks(24).for_each(|chunk| {
                let results: Vec<Probed> = chunk.iter().map(|j| self.probe_one(j)).collect();
                if let Err(e) = self.store_probes(chunk, results) {
                    tracing::error!("storing media details failed: {e:#}");
                }
                let n = done.fetch_add(chunk.len(), Ordering::Relaxed) + chunk.len();
                self.update(id, |s| s.done = n);
            });
        });

        self.db.get()?.execute("UPDATE libraries SET scanned_at=?1 WHERE id=?2", params![now(), id])?;
        for removed in &res.removed_ids {
            let _ = std::fs::remove_dir_all(self.cfg.meta_dir().join("items").join(removed.to_string()));
        }
        let mut notes = Vec::new();
        if !missing.is_empty() {
            notes.push(format!("Folder not found: {}.", missing.join(", ")));
        }
        for (p, known) in &kept_in_empty {
            notes.push(format!(
                "{p} is empty, so its {known} {} kept. If a disk or a network share is not connected, connect it and scan again; \
                 to drop them, take the folder out of this library.",
                if *known == 1 { "file is" } else { "files are" }
            ));
        }
        for u in &unreadable {
            notes.push(format!("Not everything could be read in {u}. Nothing from that folder was removed this time."));
        }
        for (p, n, first) in &odd_names {
            let (what, it) = if *n == 1 { ("file or folder was", "it") } else { ("files or folders were", "them") };
            if crate::cloud::is_cloud_str(p) {
                notes.push(format!("{n} {what} left out of {p}: {first} cannot be kept and found again. Rename {it} and scan again."));
                continue;
            }
            // Names in an encoding from before UTF-8 (Windows-1251, KOI8-R), as old FTP and Windows clients wrote them.
            notes.push(format!(
                "{n} {what} left out of {p}: a name that is not written in UTF-8, as all the others are, cannot be kept and \
                 found again (the first is {first}). Rename {it} and scan again."
            ));
        }
        if !missing.is_empty() || !kept_in_empty.is_empty() || !unreadable.is_empty() || !odd_names.is_empty() {
            tracing::warn!("scan of \"{}\": {}", lib.name, notes.join(" "));
        }
        let error = (!notes.is_empty()).then(|| notes.join(" "));
        self.update(id, |s| {
            s.running = false;
            s.phase = "Done".into();
            s.finished_at = Some(now());
            s.error = error.clone();
        });
        tracing::info!(
            "scanned \"{}\": {} items, +{} -{} ~{}, {} files analysed in {:.1}s",
            lib.name,
            res.seen,
            res.added.len(),
            res.removed.len(),
            res.updated,
            total,
            started.elapsed().as_secs_f64()
        );

        // The very first scan of a library would flood plugins with one event
        // per item; they get the summary instead.
        if !first_scan {
            for item in &res.added {
                self.events.emit("item.added", json!({ "item": item, "library": lib }));
            }
            for item in &res.removed {
                self.events.emit("item.removed", json!({ "item": item, "library": lib }));
            }
        }
        self.events.emit(
            "library.scan.finished",
            json!({
                "library": lib, "first_scan": first_scan, "added": res.added.len(), "removed": res.removed.len(),
                "updated": res.updated, "missing_folders": missing,
                "empty_folders": kept_in_empty.iter().map(|(p, _)| p).collect::<Vec<_>>(), "unreadable_folders": unreadable.len(),
                "odd_names": odd_names.iter().map(|(_, n, _)| n).sum::<usize>(),
            }),
        );
        Ok(())
    }
}
