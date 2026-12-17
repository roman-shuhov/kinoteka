//! `kinoteka install`: sets the server up as a systemd service.
//!
//! One command, run as root, does what the unit file's comments used to ask
//! for by hand: a user of its own, the binary in a folder that user may
//! update, a unit, a small settings file — then starts the service and waits
//! until it answers. The data folder (`/var/lib/kinoteka`) is created by
//! systemd itself through `StateDirectory=`.

#[cfg(unix)]
use anyhow::Context;
use anyhow::{bail, Result};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

pub const UNIT_PATH: &str = "/etc/systemd/system/kinoteka.service";
pub const ENV_PATH: &str = "/etc/kinoteka/kinoteka.env";
/// So that `kinoteka setup` and `kinoteka user …` can be typed anywhere afterwards.
#[cfg_attr(not(unix), allow(dead_code))]
pub const LINK_PATH: &str = "/usr/local/bin/kinoteka";

/// `NAME=value` lines of a systemd environment file. Quotes around a value are dropped.
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(v);
            (k.trim().to_string(), v.to_string())
        })
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

/// The installed service's settings, for the commands that act on "the server
/// on this machine" from a shell. Empty when there is no service (a settings
/// file left behind by an uninstall does not count), or when its file is not
/// readable by this user.
pub fn service_env() -> Vec<(String, String)> {
    if !Path::new(UNIT_PATH).exists() {
        return Vec::new();
    }
    std::fs::read_to_string(ENV_PATH).map(|t| parse_env(&t)).unwrap_or_default()
}

#[cfg_attr(not(unix), allow(dead_code))]
pub struct Options {
    /// The account the service runs as; created when missing.
    pub user: String,
    /// Where the binary is installed.
    pub prefix: PathBuf,
    pub bind: SocketAddr,
    /// Only when the data should not live in /var/lib/kinoteka.
    pub data: Option<PathBuf>,
    /// Say what would be done, and do nothing.
    pub dry_run: bool,
    pub start: bool,
}

/// The unit, written out in full so that it can be read and changed.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn unit_text(o: &Options, groups: &[&str]) -> String {
    let mut writable = vec![o.prefix.display().to_string()];
    if let Some(data) = &o.data {
        writable.push(data.display().to_string());
    }
    let mut unit = String::new();
    unit.push_str("# Written by `kinoteka install`. Settings live in ");
    unit.push_str(ENV_PATH);
    unit.push_str(";\n# after changing either file: systemctl daemon-reload && systemctl restart kinoteka\n");
    unit.push_str(
        "[Unit]\nDescription=Kinoteka media server\nAfter=network-online.target remote-fs.target\nWants=network-online.target\n\n",
    );
    // No Group= line: systemd then uses the user's own main group, whatever it is called.
    unit.push_str(&format!("[Service]\nUser={}\n", o.user));
    if !groups.is_empty() {
        unit.push_str(&format!("# Access to the graphics card for hardware encoding.\nSupplementaryGroups={}\n", groups.join(" ")));
    }
    if o.data.is_none() {
        unit.push_str(
            "# /var/lib/kinoteka: created by systemd, owned by the service user, and used as the data folder.\nStateDirectory=kinoteka\n",
        );
    }
    unit.push_str(&format!(
        "EnvironmentFile=-{ENV_PATH}\nExecStart={}\nRestart=on-failure\nRestartSec=3\n\n",
        o.prefix.join("kinoteka").display()
    ));
    unit.push_str("# Hardening: media stays read-only; only the data folder and the install folder (for signed updates) are writable.\n");
    unit.push_str("NoNewPrivileges=true\nProtectSystem=strict\nProtectHome=read-only\n");
    unit.push_str(&format!("ReadWritePaths={}\n", writable.join(" ")));
    unit.push_str("PrivateTmp=true\nProtectKernelTunables=true\nProtectControlGroups=true\nRestrictSUIDSGID=true\n\n[Install]\nWantedBy=multi-user.target\n");
    unit
}

#[cfg_attr(not(unix), allow(dead_code))]
pub fn env_text(o: &Options) -> String {
    let mut env =
        String::from("# Settings for the Kinoteka service, one NAME=value per line.\n# After a change: systemctl restart kinoteka\n");
    env.push_str(&format!("KINOTEKA_BIND={}\n", o.bind));
    if let Some(data) = &o.data {
        env.push_str(&format!("KINOTEKA_DATA={}\n", data.display()));
    }
    // systemd reads a "#" only at the start of a line, so every note gets a line of its own.
    env.push_str("\n# Only this range (and the machine itself) counts as the home network:\n#KINOTEKA_HOME_NETS=192.168.2.0/24\n");
    env.push_str("\n# A reverse proxy on this machine that adds HTTPS:\n#KINOTEKA_TRUSTED_PROXIES=127.0.0.1\n");
    env.push_str("\n# A TMDB key for the whole server, instead of one typed into Settings:\n#KINOTEKA_TMDB_KEY=\n");
    env.push_str("\n# Never contact the internet:\n#KINOTEKA_OFFLINE=1\n");
    env
}

/// Whether a folder may be made the service user's: it is not there yet, is
/// empty, or already holds what `expected` names. Anything else is somebody
/// else's folder, and handing it over would take it away from them.
#[cfg(unix)]
fn ours_to_give(dir: &Path, expected: &[&str]) -> bool {
    match std::fs::read_dir(dir) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(entries) => {
            let names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.is_empty() || expected.iter().any(|x| names.iter().any(|n| n == x))
        }
    }
}

#[cfg(unix)]
fn group_exists(name: &str) -> bool {
    std::fs::read_to_string("/etc/group").is_ok_and(|g| g.lines().any(|l| l.split(':').next() == Some(name)))
}

#[cfg(unix)]
fn user_ids(name: &str) -> Option<(u32, u32)> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    let line = passwd.lines().find(|l| l.split(':').next() == Some(name))?;
    let f: Vec<&str> = line.split(':').collect();
    Some((f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?))
}

#[cfg(unix)]
struct Steps {
    dry_run: bool,
}

#[cfg(unix)]
impl Steps {
    fn note(&self, text: &str) {
        println!("{} {text}", if self.dry_run { "would:" } else { "  ✓" });
    }
    fn run(&self, what: &str, program: &str, args: &[&str]) -> Result<()> {
        if self.dry_run {
            println!("would: {what}  ({program} {})", args.join(" "));
            return Ok(());
        }
        let out = Command::new(program).args(args).output().with_context(|| format!("{program} could not be started"))?;
        if !out.status.success() {
            bail!("{what} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        println!("  ✓ {what}");
        Ok(())
    }
}

/// What `install` and `uninstall` answer where there is no systemd to set the server up with.
#[cfg(not(unix))]
const NOT_HERE: &str = "`kinoteka install` sets the server up as a systemd service, which this system does not have. \
                        On Windows the installer (install.ps1) makes it start with Windows; started by hand, kinoteka.exe runs until its window is closed";

#[cfg(not(unix))]
pub fn install(_o: &Options) -> Result<()> {
    bail!(NOT_HERE)
}

#[cfg(not(unix))]
pub fn uninstall(_prefix: &Path, _dry_run: bool) -> Result<()> {
    bail!(NOT_HERE)
}

#[cfg(unix)]
pub fn install(o: &Options) -> Result<()> {
    let root = crate::os::is_root();
    if !o.dry_run {
        if !root {
            bail!("installing a service needs root: run it with sudo");
        }
        if !Path::new("/run/systemd/system").exists() {
            bail!("this machine is not run by systemd. Start the server yourself (kinoteka --data …) or use the container");
        }
    }
    if !o.user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') || o.user.is_empty() || o.user == "root" {
        bail!("\"{}\" is not a usable name for the service's own user", o.user);
    }
    // Both folders become the service user's, so they must be Kinoteka's alone.
    for (flag, dir, expected) in [("--prefix", Some(&o.prefix), "kinoteka"), ("--data", o.data.as_ref(), "kinoteka.db")] {
        let Some(dir) = dir else { continue };
        if !dir.is_absolute() {
            bail!("{flag} takes a full path (starting with /), got \"{}\"", dir.display());
        }
        if !ours_to_give(dir, &[expected]) {
            bail!("{} holds other things; {flag} must be a folder for Kinoteka alone (it is handed to the service's user)", dir.display());
        }
    }
    let steps = Steps { dry_run: o.dry_run };
    let exe = std::env::current_exe().context("finding this program")?;
    let target = o.prefix.join("kinoteka");
    println!("Installing Kinoteka as a service{}", if o.dry_run { " — dry run, nothing is changed" } else { "" });

    // 1. A user of its own, with no password and no shell.
    if user_ids(&o.user).is_none() {
        let home = o.data.clone().unwrap_or_else(|| PathBuf::from("/var/lib/kinoteka"));
        steps.run(
            &format!("create the user \"{}\"", o.user),
            "useradd",
            &[
                "--system",
                "--user-group",
                "--home-dir",
                &home.to_string_lossy(),
                "--no-create-home",
                "--shell",
                "/usr/sbin/nologin",
                &o.user,
            ],
        )?;
    } else {
        steps.note(&format!("the user \"{}\" exists already", o.user));
    }

    // 2. The binary, owned by that user so signed updates can replace it.
    if o.dry_run {
        steps.note(&format!("copy {} to {}", exe.display(), target.display()));
    } else {
        let (uid, gid) = user_ids(&o.user).context("the service user is missing right after it was created")?;
        std::fs::create_dir_all(&o.prefix).with_context(|| format!("creating {}", o.prefix.display()))?;
        if std::fs::canonicalize(&exe).ok() != std::fs::canonicalize(&target).ok() {
            let fresh = o.prefix.join(".kinoteka.new");
            std::fs::copy(&exe, &fresh).with_context(|| format!("copying the program to {}", o.prefix.display()))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&fresh, &target)?;
        }
        for path in [&o.prefix, &target] {
            std::os::unix::fs::chown(path, Some(uid), Some(gid)).with_context(|| format!("changing the owner of {}", path.display()))?;
        }
        if let Some(data) = &o.data {
            std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
            std::os::unix::fs::chown(data, Some(uid), Some(gid))?;
        }
        steps.note(&format!("the program is at {}", target.display()));
    }

    // 3. The unit, and a settings file that is kept if it exists.
    let groups: Vec<&str> = ["render", "video"].into_iter().filter(|g| group_exists(g)).collect();
    let unit = unit_text(o, &groups);
    if o.dry_run {
        steps.note(&format!("write {UNIT_PATH}:\n\n{unit}"));
        steps.note(&format!("write {ENV_PATH} unless it exists:\n\n{}", env_text(o)));
    } else {
        std::fs::write(UNIT_PATH, unit).with_context(|| format!("writing {UNIT_PATH}"))?;
        steps.note(&format!("wrote {UNIT_PATH}"));
        if Path::new(ENV_PATH).exists() {
            steps.note(&format!("kept your settings in {ENV_PATH}"));
        } else {
            let dir = Path::new(ENV_PATH).parent().expect("has a parent");
            std::fs::create_dir_all(dir)?;
            std::fs::write(ENV_PATH, env_text(o))?;
            // It may come to hold an API key: readable by root and the service only.
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(ENV_PATH, std::fs::Permissions::from_mode(0o640))?;
            if let Some((_, gid)) = user_ids(&o.user) {
                std::os::unix::fs::chown(ENV_PATH, Some(0), Some(gid))?;
            }
            steps.note(&format!("wrote {ENV_PATH}"));
        }
    }

    // 4. A link on the PATH, unless something else already has that name.
    let link = Path::new(LINK_PATH);
    let ours = std::fs::read_link(link).is_ok_and(|to| to == target);
    if o.dry_run {
        steps.note(&format!("link {LINK_PATH} to {}", target.display()));
    } else if ours {
        // Already there from an earlier install.
    } else if std::fs::symlink_metadata(link).is_ok() {
        println!("  ! {LINK_PATH} exists and is something else; left as it is. The installed program is {}", target.display());
    } else if link.parent().is_some_and(Path::is_dir) && std::os::unix::fs::symlink(&target, link).is_ok() {
        steps.note(&format!("linked {LINK_PATH}, so `kinoteka` can be typed anywhere"));
    }

    // 5. Start it, now and at every boot.
    steps.run("reload systemd", "systemctl", &["daemon-reload"])?;
    steps.run("start it at every boot", "systemctl", &["enable", "kinoteka.service"])?;
    if o.start {
        steps.run("start the service", "systemctl", &["restart", "kinoteka.service"])?;
    }
    for tool in ["ffmpeg", "ffprobe"] {
        if Command::new(tool).arg("-version").output().is_err() {
            println!("  ! {tool} was not found. Install it (for example: apt install ffmpeg); playback needs it.");
        }
    }
    if o.dry_run || !o.start {
        return Ok(());
    }

    // 6. Wait for it, then hand over to setup. A settings file kept from an
    // earlier install decides where the service listens, not this command.
    let mut bind = o.bind;
    if let Some(kept) = service_env().into_iter().find(|(k, _)| k == "KINOTEKA_BIND").and_then(|(_, v)| v.parse::<SocketAddr>().ok()) {
        if kept != bind {
            println!("  ! {ENV_PATH} sets the address to {kept}, and the service uses that. Change it there for another.");
        }
        bind = kept;
    }
    let mut api = crate::setup::Local::new(bind);
    if !api.wait(20) {
        bail!("the service was started but does not answer on port {}. See: journalctl -u kinoteka -e", bind.port());
    }
    let address = crate::setup::reachable_url(bind);
    println!("\nKinoteka is running: {address}");
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let needs_setup = api.call("GET", "/setup", None).is_ok_and(|s| s["needed"] == true);
    if !needs_setup {
        return Ok(());
    }
    if !stdin.is_terminal() {
        println!("Finish setting it up there, or run: kinoteka setup");
        return Ok(());
    }
    println!("Finish setting it up in a browser at that address — or right here.");
    let mut input = stdin.lock();
    let mut line = String::new();
    print!("Set it up here now? [Y/n] ");
    use std::io::{BufRead, Write};
    std::io::stdout().flush()?;
    input.read_line(&mut line)?;
    if matches!(line.trim().to_lowercase().as_str(), "" | "y" | "yes") {
        crate::setup::console(&mut api, &mut input, &mut std::io::stdout(), true)?;
    }
    Ok(())
}

/// Stops and removes the service. The library's data and settings are kept.
#[cfg(unix)]
pub fn uninstall(prefix: &Path, dry_run: bool) -> Result<()> {
    if !dry_run && !crate::os::is_root() {
        bail!("removing a service needs root: run it with sudo");
    }
    let steps = Steps { dry_run };
    // Not being enabled or running is fine; carry on either way.
    let _ = steps.run("stop the service and no longer start it at boot", "systemctl", &["disable", "--now", "kinoteka.service"]);
    if dry_run {
        steps.note(&format!("remove {UNIT_PATH} and {}", prefix.display()));
    } else {
        let _ = std::fs::remove_file(UNIT_PATH);
        if std::fs::read_link(LINK_PATH).is_ok_and(|to| to == prefix.join("kinoteka")) {
            let _ = std::fs::remove_file(LINK_PATH);
        }
        let _ = std::fs::remove_file(prefix.join("kinoteka"));
        let _ = std::fs::remove_file(prefix.join("kinoteka.old"));
        let _ = std::fs::remove_dir(prefix);
        steps.note(&format!("removed {UNIT_PATH} and {}", prefix.display()));
    }
    let _ = steps.run("reload systemd", "systemctl", &["daemon-reload"]);
    println!("\nKept: your library's data in /var/lib/kinoteka, the settings in {ENV_PATH}, and the service user.");
    println!("To remove those too: rm -r /var/lib/kinoteka /etc/kinoteka && userdel kinoteka");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(data: Option<&str>) -> Options {
        Options {
            user: "kinoteka".into(),
            prefix: "/opt/kinoteka".into(),
            bind: "0.0.0.0:8321".parse().unwrap(),
            data: data.map(PathBuf::from),
            dry_run: true,
            start: true,
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_unit() {
        let unit = unit_text(&options(None), &["render", "video"]);
        for line in [
            "User=kinoteka",
            "SupplementaryGroups=render video",
            "StateDirectory=kinoteka",
            "EnvironmentFile=-/etc/kinoteka/kinoteka.env",
            "ExecStart=/opt/kinoteka/kinoteka",
            "ReadWritePaths=/opt/kinoteka",
            "ProtectSystem=strict",
            "WantedBy=multi-user.target",
        ] {
            assert!(unit.lines().any(|l| l == line), "missing: {line}\n{unit}");
        }
        // Every line is a comment, a section, blank, or Name=value.
        for l in unit.lines() {
            assert!(
                l.is_empty()
                    || l.starts_with('#')
                    || l.starts_with('[')
                    || l.split_once('=').is_some_and(|(k, _)| k.chars().all(char::is_alphanumeric)),
                "{l}"
            );
        }
        // No graphics groups on this machine: the line is left out, or the unit would not start.
        assert!(!unit_text(&options(None), &[]).contains("SupplementaryGroups"));
        // A data folder of one's own replaces the state directory and is made writable.
        let own = unit_text(&options(Some("/srv/kinoteka")), &[]);
        assert!(!own.contains("StateDirectory") && own.contains("ReadWritePaths=/opt/kinoteka /srv/kinoteka"));
        assert!(env_text(&options(Some("/srv/kinoteka"))).contains("KINOTEKA_DATA=/srv/kinoteka\n"));
        let env = env_text(&options(None));
        assert!(env.contains("KINOTEKA_BIND=0.0.0.0:8321\n"));
        // systemd would take a trailing "# note" as part of the value.
        assert!(env.lines().all(|l| l.starts_with('#') || !l.contains('#')), "{env}");
        // The group is left to systemd: the user's own, whatever its name.
        assert!(!unit.contains("Group=kinoteka"));
    }

    /// packaging/kinoteka.service is the unit `kinoteka install` writes, kept
    /// in the repository for people who package the server themselves.
    /// Refresh it with: KINOTEKA_WRITE_PACKAGING=1 cargo test the_packaged_unit
    #[cfg(unix)]
    #[test]
    fn the_packaged_unit() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/packaging/kinoteka.service");
        let header = "# The unit that `sudo kinoteka install` writes to /etc/systemd/system/kinoteka.service,\n\
                      # kept here for reading and for packaging by hand. That command also creates the\n\
                      # service user, puts the program into /opt/kinoteka and writes the settings file.\n#\n";
        let wanted = format!("{header}{}", unit_text(&options(None), &["render", "video"]));
        if std::env::var_os("KINOTEKA_WRITE_PACKAGING").is_some() {
            std::fs::write(path, &wanted).unwrap();
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), wanted, "packaging/kinoteka.service is out of date");
    }

    #[cfg(unix)]
    #[test]
    fn only_its_own_folders_are_handed_over() {
        let tmp = tempfile::tempdir().unwrap();
        // Not there yet, or empty: fine.
        assert!(ours_to_give(&tmp.path().join("new"), &["kinoteka"]));
        assert!(ours_to_give(tmp.path(), &["kinoteka"]));
        // Somebody's folder with other things in it: hands off.
        std::fs::write(tmp.path().join("notes.txt"), b"x").unwrap();
        assert!(!ours_to_give(tmp.path(), &["kinoteka"]));
        assert!(!ours_to_give(Path::new("/usr/bin"), &["kinoteka"]));
        // An earlier install, with whatever else has gathered beside the program.
        std::fs::write(tmp.path().join("kinoteka"), b"x").unwrap();
        assert!(ours_to_give(tmp.path(), &["kinoteka"]));
    }

    #[test]
    fn reading_the_settings_file_back() {
        let o = options(Some("/srv/kinoteka"));
        let mut text = env_text(&o);
        text.push_str("KINOTEKA_TMDB_KEY=\"abc def\"\n; a note\nnot a setting\nBAD NAME=1\nKINOTEKA_HOME_NETS='192.168.2.0/24'\n");
        let got = parse_env(&text);
        let get = |k: &str| got.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        assert_eq!(get("KINOTEKA_BIND"), Some("0.0.0.0:8321"));
        assert_eq!(get("KINOTEKA_DATA"), Some("/srv/kinoteka"));
        assert_eq!(get("KINOTEKA_TMDB_KEY"), Some("abc def"));
        assert_eq!(get("KINOTEKA_HOME_NETS"), Some("192.168.2.0/24"));
        // The commented examples stay out, and so does anything that is not NAME=value.
        assert_eq!(got.len(), 4, "{got:?}");
    }
}
