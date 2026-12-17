//! Where the server keeps its own files, and which user it runs as.
//!
//! Nobody should have to prepare a folder before the first start:
//!
//! * Without `--data`, a folder is chosen and created: the state directory a
//!   service manager hands over, else a `./data` folder from an earlier run
//!   if there is one, else the per-user data folder
//!   (`~/.local/share/kinoteka`), or `/var/lib/kinoteka` for root.
//! * Started as root — the usual case in a container — the server does not
//!   stay root. It runs as whoever owns the data folder. A folder that is new,
//!   or still belongs to root, is first handed to the user named in
//!   `KINOTEKA_RUN_AS` (the Docker image sets `1000:1000`).
//!
//! So a bind-mounted `./data` that Docker created as root just works, and a
//! folder you made yourself keeps belonging to you.

use anyhow::{bail, Context, Result};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The folder used when neither `--data` nor `KINOTEKA_DATA` says otherwise.
#[cfg(unix)]
pub fn default_dir(env: &dyn Fn(&str) -> Option<String>, existing_local: bool, root: bool) -> PathBuf {
    let set = |key: &str| env(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    // systemd's StateDirectory=, possibly several separated by colons. A
    // service manager that hands over a folder means that folder.
    if let Some(dir) = set("STATE_DIRECTORY").and_then(|v| v.split(':').next().map(str::to_string)).filter(|d| d.starts_with('/')) {
        return PathBuf::from(dir);
    }
    if existing_local {
        // How earlier versions worked; a library is never silently left behind.
        return PathBuf::from("./data");
    }
    if let Some(base) = set("XDG_DATA_HOME").filter(|d| d.starts_with('/')) {
        return Path::new(&base).join("kinoteka");
    }
    if root {
        return PathBuf::from("/var/lib/kinoteka");
    }
    match set("HOME").filter(|d| d.starts_with('/') && d != "/") {
        Some(home) => Path::new(&home).join(".local/share/kinoteka"),
        None => PathBuf::from("./data"),
    }
}

/// On Windows: a `./data` folder from an earlier run if there is one, else `Kinoteka` under the user's own
/// application data (`%LOCALAPPDATA%`), which only that user may open.
#[cfg(windows)]
pub fn default_dir(env: &dyn Fn(&str) -> Option<String>, existing_local: bool, _root: bool) -> PathBuf {
    let set = |key: &str| env(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match set("LOCALAPPDATA").filter(|_| !existing_local) {
        Some(base) => Path::new(&base).join("Kinoteka"),
        None => PathBuf::from("./data"),
    }
}

/// `1000` or `1000:1000`. Root (`0`) means "stay as started".
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_run_as(text: &str) -> Result<Option<(u32, u32)>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (uid, gid) = text.split_once(':').unwrap_or((text, text));
    let parse = |s: &str| {
        s.trim()
            .parse::<u32>()
            .ok()
            .with_context(|| format!("KINOTEKA_RUN_AS is a numeric user id, optionally with :group id — got \"{text}\""))
    };
    let (uid, gid) = (parse(uid)?, parse(gid)?);
    Ok((uid != 0).then_some((uid, gid)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum Plan {
    /// Keep running as the user the server was started as.
    Stay,
    /// Give up root and continue as this user; `hand_over` first makes the
    /// data folder theirs.
    RunAs { uid: u32, gid: u32, hand_over: bool },
}

/// Decides who the server runs as. `owner` is the data folder's owner, or
/// `None` when it does not exist yet.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn plan(euid: u32, owner: Option<(u32, u32)>, run_as: Option<(u32, u32)>, user_namespace: bool) -> Plan {
    if euid != 0 {
        return Plan::Stay;
    }
    match (owner, run_as) {
        // Somebody's folder: be that somebody. Their folder may carry root's
        // group (a volume's first owner often does); do not take that along.
        (Some((uid, gid)), _) if uid != 0 => {
            let gid = if gid != 0 { gid } else { run_as.map(|r| r.1).filter(|g| *g != 0).unwrap_or(uid) };
            Plan::RunAs { uid, gid, hand_over: false }
        }
        // New, or root's. In a user namespace (rootless containers) "root" is
        // already an ordinary user outside, and handing files to another id
        // would only take them away from that user.
        (_, Some((uid, gid))) if !user_namespace => Plan::RunAs { uid, gid, hand_over: true },
        _ => Plan::Stay,
    }
}

#[cfg(unix)]
fn in_user_namespace() -> bool {
    match std::fs::read_to_string("/proc/self/uid_map") {
        Ok(map) => {
            let fields: Vec<&str> = map.split_whitespace().collect();
            fields != ["0", "0", "4294967295"]
        }
        Err(_) => false,
    }
}

/// Folders that are never given away, whatever `--data` says.
#[cfg(unix)]
const NOT_OURS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/media", "/mnt", "/opt", "/proc", "/root", "/run", "/sbin", "/srv", "/sys",
    "/tmp", "/usr", "/var",
];

/// A hand-over that must not happen, as opposed to one the storage cannot do.
#[cfg(unix)]
#[derive(Debug)]
struct Refused(String);
#[cfg(unix)]
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
#[cfg(unix)]
impl std::error::Error for Refused {}

/// Gives the data folder to a user. This runs as root, so it is careful:
/// system folders are refused, links are changed themselves and never
/// followed, and the contents are only touched when the folder is ours
/// (it holds our database) — a folder with other things in it keeps them as
/// they are.
#[cfg(unix)]
fn hand_over(dir: &Path, uid: u32, gid: u32) -> Result<()> {
    let dir = std::fs::canonicalize(dir).with_context(|| format!("resolving {}", dir.display()))?;
    if NOT_OURS.iter().any(|p| dir == Path::new(p)) {
        return Err(Refused(format!("{} is a system folder; choose a folder of its own for the data with --data", dir.display())).into());
    }
    let lchown = |path: &Path| {
        std::os::unix::fs::lchown(path, Some(uid), Some(gid)).with_context(|| format!("changing the owner of {}", path.display()))
    };
    if !dir.join("kinoteka.db").exists() {
        return lchown(&dir);
    }
    for entry in walkdir::WalkDir::new(&dir).follow_links(false) {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        lchown(entry.path())?;
    }
    Ok(())
}

/// Gives up root for good.
#[cfg(unix)]
fn become_user(uid: u32, gid: u32, home: &Path) -> Result<()> {
    // SAFETY: plain libc calls on our own process, made before any thread is started.
    unsafe {
        // Keep extra groups the container was given (the render group for
        // hardware encoding), but not root's own.
        let count = libc::getgroups(0, std::ptr::null_mut());
        let mut groups = vec![0 as libc::gid_t; count.max(0) as usize];
        let count = libc::getgroups(groups.len() as libc::c_int, groups.as_mut_ptr());
        groups.truncate(count.max(0) as usize);
        groups.retain(|g| *g != 0);
        if libc::setgroups(groups.len(), groups.as_ptr()) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 {
            bail!("could not switch to user {uid}:{gid}: {}", std::io::Error::last_os_error());
        }
        if libc::setuid(0) == 0 || libc::geteuid() != uid || libc::getegid() != gid {
            bail!("giving up root did not take effect; refusing to continue");
        }
        // Nothing started from here on may gain privileges again either.
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
    }
    // Helpers (yt-dlp, its JavaScript runtime) keep their caches under HOME.
    std::env::set_var("HOME", home);
    std::env::remove_var("USER");
    std::env::remove_var("LOGNAME");
    Ok(())
}

/// Makes the data folder ready and settles who the server runs as. With
/// `create` off (the account commands) nothing is created. Returns a line
/// for the log when the user changed.
#[cfg(not(unix))]
pub fn enter(dir: &Path, create: bool) -> Result<Option<String>> {
    // The server runs as whoever started it, here: there is nobody to become and nothing to hand over.
    if create {
        std::fs::create_dir_all(dir).with_context(|| format!("could not create the data folder {}", dir.display()))?;
        // Find out now, with a useful message, not later with a database error.
        let probe = dir.join(format!(".kinoteka-write-test-{}", std::process::id()));
        if let Err(e) = std::fs::write(&probe, b"") {
            bail!(
                "the data folder {} cannot be written to ({e}). Start the server as someone who may write there, or choose another folder with --data",
                dir.display()
            );
        }
        let _ = std::fs::remove_file(&probe);
    }
    Ok(None)
}

/// Makes the data folder ready and settles who the server runs as. With
/// `create` off (the account commands) nothing is created. Returns a line
/// for the log when the user changed.
#[cfg(unix)]
pub fn enter(dir: &Path, create: bool) -> Result<Option<String>> {
    // SAFETY: no arguments, no failure mode.
    let euid = unsafe { libc::geteuid() };
    let owner = std::fs::metadata(dir).ok().map(|m| (m.uid(), m.gid()));
    if owner.is_none() && !create {
        return Ok(None);
    }
    let run_as = parse_run_as(&std::env::var("KINOTEKA_RUN_AS").unwrap_or_default())?;
    let mut note = None;
    match plan(euid, owner, run_as, in_user_namespace()) {
        Plan::Stay => {
            if create {
                std::fs::create_dir_all(dir).with_context(|| format!("could not create the data folder {}", dir.display()))?;
            }
        }
        Plan::RunAs { uid, gid, hand_over: give } => {
            if give && create {
                std::fs::create_dir_all(dir).with_context(|| format!("could not create the data folder {}", dir.display()))?;
            }
            match if give { hand_over(dir, uid, gid) } else { Ok(()) } {
                Ok(()) => {
                    let home = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                    become_user(uid, gid, &home)?;
                    note = Some(if give {
                        format!("started as root: gave {} to user {uid} and now run as that user", dir.display())
                    } else {
                        format!("started as root: now running as user {uid}, who owns {}", dir.display())
                    });
                }
                // Some storage (network shares, FAT) has no owners to change. Root can
                // still write there, so carry on as root and say so.
                Err(e) if e.downcast_ref::<Refused>().is_none() => {
                    note = Some(format!(
                        "started as root and staying root: {} could not be given to user {uid} ({e:#}). \
                         To run without root, start the server as the user that may write there",
                        dir.display()
                    ));
                }
                Err(e) => return Err(e),
            }
        }
    }
    if create {
        // Find out now, with a useful message, not later with a database error.
        let probe = dir.join(format!(".kinoteka-write-test-{}", std::process::id()));
        if let Err(e) = std::fs::write(&probe, b"") {
            // SAFETY: as above.
            let me = unsafe { libc::geteuid() };
            let theirs = match std::fs::metadata(dir) {
                Ok(m) => Some(m.uid()),
                // Not even visible: the way to it is closed, whoever owns it.
                Err(seen) if seen.kind() == std::io::ErrorKind::PermissionDenied => {
                    let wall = dir.ancestors().skip(1).find(|a| std::fs::metadata(a).is_ok()).unwrap_or(Path::new("/"));
                    bail!(
                        "the data folder {} cannot be reached: the server runs as user {me}, who is not allowed into {}. \
                         Let that user pass (chmod o+x {}), start the server as someone who may enter it, or choose another folder with --data",
                        dir.display(),
                        wall.display(),
                        wall.display()
                    );
                }
                Err(_) => None,
            };
            if me == 0 || theirs == Some(me) {
                // Nobody stands in the way; the storage itself says no.
                bail!(
                    "the data folder {} cannot be written to ({e}), although it is the server's own. The folder or its disk does not \
                     accept writes (read-only, locked or full). Choose another folder with --data",
                    dir.display()
                );
            }
            let theirs = theirs.map(|u| u.to_string()).unwrap_or_else(|| "?".into());
            bail!(
                "the data folder {} cannot be written to ({e}). The server runs as user {me}; the folder belongs to user {theirs}. \
                 Give the folder to user {me} (chown -R {me} {}), start the server as its owner, or choose another folder with --data",
                dir.display(),
                dir.display()
            );
        }
        let _ = std::fs::remove_file(&probe);
    }
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
    }

    #[cfg(windows)]
    #[test]
    fn where_the_data_goes_by_default_on_windows() {
        let local = env_of(&[("LOCALAPPDATA", r"C:\Users\roma\AppData\Local")]);
        assert_eq!(default_dir(&local, false, false), PathBuf::from(r"C:\Users\roma\AppData\Local\Kinoteka"));
        // A library is never silently left behind: a ./data from an earlier run is used again.
        assert_eq!(default_dir(&local, true, false), PathBuf::from("./data"));
        assert_eq!(default_dir(&env_of(&[]), false, false), PathBuf::from("./data"));
    }

    #[cfg(unix)]
    #[test]
    fn where_the_data_goes_by_default() {
        let home = env_of(&[("HOME", "/home/roma")]);
        assert_eq!(default_dir(&home, false, false), PathBuf::from("/home/roma/.local/share/kinoteka"));
        // An existing ./data from an earlier version is never abandoned.
        assert_eq!(default_dir(&home, true, false), PathBuf::from("./data"));
        assert_eq!(default_dir(&env_of(&[("HOME", "/root")]), false, true), PathBuf::from("/var/lib/kinoteka"));
        let xdg = env_of(&[("HOME", "/home/roma"), ("XDG_DATA_HOME", "/srv/share")]);
        assert_eq!(default_dir(&xdg, false, false), PathBuf::from("/srv/share/kinoteka"));
        assert_eq!(default_dir(&xdg, false, true), PathBuf::from("/srv/share/kinoteka"));
        // Under systemd with StateDirectory=kinoteka.
        let unit = env_of(&[("HOME", "/"), ("STATE_DIRECTORY", "/var/lib/kinoteka:/var/lib/other")]);
        assert_eq!(default_dir(&unit, false, false), PathBuf::from("/var/lib/kinoteka"));
        assert_eq!(default_dir(&unit, true, false), PathBuf::from("/var/lib/kinoteka"));
        // Nothing to go by: next to where it was started, as before.
        assert_eq!(default_dir(&env_of(&[]), false, false), PathBuf::from("./data"));
        assert_eq!(default_dir(&env_of(&[("HOME", "/"), ("XDG_DATA_HOME", "relative")]), false, false), PathBuf::from("./data"));
    }

    #[test]
    fn who_the_server_runs_as() {
        let image = Some((1000, 1000));
        // Not root: nothing to decide.
        assert_eq!(plan(1000, None, image, false), Plan::Stay);
        assert_eq!(plan(1000, Some((0, 0)), image, false), Plan::Stay);
        // Root with somebody's folder: become that somebody, whatever the image suggests.
        assert_eq!(plan(0, Some((1001, 100)), image, false), Plan::RunAs { uid: 1001, gid: 100, hand_over: false });
        assert_eq!(plan(0, Some((1001, 100)), None, false), Plan::RunAs { uid: 1001, gid: 100, hand_over: false });
        // …but never with root's group, even if the folder carries it.
        assert_eq!(plan(0, Some((1000, 0)), image, false), Plan::RunAs { uid: 1000, gid: 1000, hand_over: false });
        assert_eq!(plan(0, Some((1001, 0)), None, false), Plan::RunAs { uid: 1001, gid: 1001, hand_over: false });
        // Root with a new folder, or one Docker created as root: hand it over.
        assert_eq!(plan(0, None, image, false), Plan::RunAs { uid: 1000, gid: 1000, hand_over: true });
        assert_eq!(plan(0, Some((0, 0)), image, false), Plan::RunAs { uid: 1000, gid: 1000, hand_over: true });
        // Root on a plain machine with no instruction stays root, as before.
        assert_eq!(plan(0, None, None, false), Plan::Stay);
        assert_eq!(plan(0, Some((0, 0)), None, false), Plan::Stay);
        // Rootless containers: "root" inside is the person outside; leave their files theirs.
        assert_eq!(plan(0, Some((0, 0)), image, true), Plan::Stay);
        assert_eq!(plan(0, None, image, true), Plan::Stay);
    }

    #[test]
    fn run_as_values() {
        assert_eq!(parse_run_as("").unwrap(), None);
        assert_eq!(parse_run_as("1000").unwrap(), Some((1000, 1000)));
        assert_eq!(parse_run_as(" 1000:100 ").unwrap(), Some((1000, 100)));
        assert_eq!(parse_run_as("0").unwrap(), None);
        assert_eq!(parse_run_as("0:0").unwrap(), None);
        for bad in ["kinoteka", "1000:", "-1", "1000:users", "1e3"] {
            assert!(parse_run_as(bad).is_err(), "{bad}");
        }
    }
}
