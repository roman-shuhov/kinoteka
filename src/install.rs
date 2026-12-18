//! `kinoteka install`: sets the server up to run by itself.
//!
//! **On Linux, as a systemd service.** One command, run as root, does what the unit file's comments used to ask
//! for by hand: a user of its own, the binary in a folder that user may
//! update, a unit, a small settings file — then starts the service and waits
//! until it answers. The data folder (`/var/lib/kinoteka`) is created by
//! systemd itself through `StateDirectory=`.
//!
//! **On Windows, for the user who runs it**, with no administrator's rights: the program in a folder of that
//! user's (`%LOCALAPPDATA%\Programs\Kinoteka`), a small settings file beside it, and beside both a second copy of
//! the program, `kinotekaw.exe`, marked as one that wants no console. Windows starts that copy at every sign-in;
//! all it does is start the server with no window and end (`start_hidden`). The server runs in the user's own
//! account, so the network shares that user can open, it can open. `kinoteka stop` and `kinoteka start` are
//! what `systemctl stop` and `start` are on Linux.

use anyhow::{bail, Context, Result};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
pub const UNIT_PATH: &str = "/etc/systemd/system/kinoteka.service";
#[cfg(unix)]
pub const ENV_PATH: &str = "/etc/kinoteka/kinoteka.env";
/// So that `kinoteka setup` and `kinoteka user …` can be typed anywhere afterwards.
#[cfg(unix)]
pub const LINK_PATH: &str = "/usr/local/bin/kinoteka";

/// The server itself, as it is installed on Windows.
#[cfg(windows)]
pub const PROGRAM: &str = "kinoteka.exe";
/// The copy of it that Windows starts at sign-in: marked as a program without a console, it starts the server
/// with no window and ends.
#[cfg(windows)]
pub const STARTER: &str = "kinotekaw.exe";
/// The settings beside the two, read by the starter as systemd reads a service's.
#[cfg(windows)]
pub const SETTINGS: &str = "kinoteka.env";
/// The name under which Windows keeps what it starts at sign-in.
#[cfg(windows)]
pub const AT_SIGN_IN: &str = "Kinoteka";

/// Where `install` puts the program when it is not told where.
pub fn default_prefix() -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from("/opt/kinoteka");
    // Where Windows itself has programs put that are one user's: no administrator is needed to write there.
    #[cfg(windows)]
    return windows_prefix(&|key| std::env::var(key).ok());
}

#[cfg(windows)]
fn windows_prefix(env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let set = |key: &str| env(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let local =
        set("LOCALAPPDATA").map(PathBuf::from).or_else(|| set("USERPROFILE").map(|home| Path::new(&home).join("AppData").join("Local")));
    local.unwrap_or_else(|| PathBuf::from(".")).join("Programs").join("Kinoteka")
}

/// Where in a Windows program's first bytes it says which kind it is: 3, one that wants a console; 2, one with
/// windows of its own, or none. `None` for what is no such program, or is cut off before that place.
fn kind_at(exe: &[u8]) -> Option<usize> {
    if exe.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32::from_le_bytes(exe.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if exe.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    // After the four letters and a header of twenty bytes comes the one that begins with which of the two
    // shapes it has (32 or 64 bits); the kind is 68 bytes into either.
    let optional = pe + 24;
    let shape = u16::from_le_bytes(exe.get(optional..optional + 2)?.try_into().ok()?);
    let at = optional + 68;
    (matches!(shape, 0x10b | 0x20b) && exe.len() >= at + 2).then_some(at)
}

/// Whether these first bytes of a Windows program say that it wants no console.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_windowless(exe: &[u8]) -> bool {
    kind_at(exe).is_some_and(|at| exe[at..at + 2] == [2, 0])
}

/// The same Windows program, marked as one that wants no console: Windows then opens no window for it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windowless(exe: &[u8]) -> Result<Vec<u8>> {
    let at = kind_at(exe).context("this is not a program for Windows")?;
    if exe[at..at + 2] != [3, 0] && exe[at..at + 2] != [2, 0] {
        bail!("this program is neither one for a console nor one with windows (kind {})", u16::from_le_bytes([exe[at], exe[at + 1]]));
    }
    let mut marked = exe.to_vec();
    marked[at] = 2;
    Ok(marked)
}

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
#[cfg(unix)]
pub fn service_env() -> Vec<(String, String)> {
    if !Path::new(UNIT_PATH).exists() {
        return Vec::new();
    }
    std::fs::read_to_string(ENV_PATH).map(|t| parse_env(&t)).unwrap_or_default()
}

/// The same on Windows: the settings beside the program that Windows starts at sign-in. Empty when it starts none.
#[cfg(windows)]
pub fn service_env() -> Vec<(String, String)> {
    installed_dir().map(|dir| settings_in(&dir)).unwrap_or_default()
}

pub struct Options {
    /// The account the service runs as; created when missing. On Windows the server runs as whoever installs it.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub user: String,
    /// Where the binary is installed.
    pub prefix: PathBuf,
    pub bind: SocketAddr,
    /// Only when the data should not live in /var/lib/kinoteka (on Windows, in `%LOCALAPPDATA%\Kinoteka`).
    pub data: Option<PathBuf>,
    /// Say what would be done, and do nothing.
    pub dry_run: bool,
    pub start: bool,
}

/// The unit, written out in full so that it can be read and changed.
#[cfg(unix)]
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

#[cfg(unix)]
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

struct Steps {
    dry_run: bool,
}

impl Steps {
    fn note(&self, text: &str) {
        // A console on Windows may have no tick among its letters.
        let done = if cfg!(windows) { "  ok " } else { "  ✓" };
        println!("{} {text}", if self.dry_run { "would:" } else { done });
    }
    #[cfg(unix)]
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

// ───────────────────────────────────── Windows ─────────────────────────────────────

/// The folder the installed program is in: that of what Windows starts for this user at sign-in.
#[cfg(windows)]
pub fn installed_dir() -> Option<PathBuf> {
    starter_in(&crate::os::at_sign_in(AT_SIGN_IN)?)?.parent().map(Path::to_path_buf)
}

/// The program a command line begins with, as `install` writes one: in quotes, or up to the first space.
#[cfg(windows)]
fn starter_in(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(' ').next()?,
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// The settings kept in a folder the program is installed in.
#[cfg(windows)]
fn settings_in(dir: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(dir.join(SETTINGS)).map(|t| parse_env(&t)).unwrap_or_default()
}

/// The settings file `install` writes on Windows.
#[cfg(windows)]
pub fn settings_text(o: &Options) -> String {
    let mut text = String::from(
        "# Settings for Kinoteka, one NAME=value per line. They are read when Windows starts it at sign-in, and by\n\
         # `kinoteka start`. After a change: kinoteka stop, then kinoteka start\n",
    );
    text.push_str(&format!("KINOTEKA_BIND={}\n", o.bind));
    if let Some(data) = &o.data {
        text.push_str(&format!("KINOTEKA_DATA={}\n", data.display()));
    }
    text.push_str(
        "\n# ffmpeg and ffprobe, where they are neither on the PATH nor beside the program:\n\
         #KINOTEKA_FFMPEG=C:\\ffmpeg\\bin\\ffmpeg.exe\n#KINOTEKA_FFPROBE=C:\\ffmpeg\\bin\\ffprobe.exe\n",
    );
    text.push_str("\n# Only this range (and the machine itself) counts as the home network:\n#KINOTEKA_HOME_NETS=192.168.2.0/24\n");
    text.push_str("\n# A TMDB key for the whole server, instead of one typed into Settings:\n#KINOTEKA_TMDB_KEY=\n");
    text.push_str("\n# Never contact the internet:\n#KINOTEKA_OFFLINE=1\n");
    text
}

/// Where a server with these settings keeps its data: where they say, or where a server of this user's does.
#[cfg(windows)]
fn data_with(settings: &[(String, String)]) -> PathBuf {
    match settings.iter().find(|(key, value)| key == "KINOTEKA_DATA" && !value.trim().is_empty()) {
        Some((_, data)) => PathBuf::from(data.trim()),
        None => crate::datadir::default_dir(&|key| std::env::var(key).ok(), false, false),
    }
}

/// What a server that was started with no window says: a file in its data folder, with the one before it beside it.
#[cfg(windows)]
pub fn log_in(data: &Path) -> PathBuf {
    data.join("kinoteka.log")
}

/// Whether this program is the copy that Windows starts at sign-in: the one marked as wanting no console.
#[cfg(windows)]
pub fn is_starter() -> bool {
    use std::io::Read;
    let Ok(file) = std::env::current_exe().and_then(std::fs::File::open) else { return false };
    // The mark is in a program's first few hundred bytes.
    let mut head = Vec::new();
    file.take(4096).read_to_end(&mut head).is_ok() && is_windowless(&head)
}

/// What the starter does first, as systemd does for a service: the settings beside the program become this
/// program's own, where the same thing was not set for it already.
#[cfg(windows)]
pub fn apply_settings() {
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) else { return };
    for (key, value) in settings_in(&dir) {
        if key.starts_with("KINOTEKA_") && std::env::var_os(&key).is_none() {
            std::env::set_var(&key, value);
        }
    }
}

/// The starter's whole work: starts the server that lies beside it, with the arguments this one was given and
/// no window, keeping its data in `data` and writing what it has to say into a file there. Nothing is started
/// beside a server that runs already.
#[cfg(windows)]
pub fn start_hidden(data: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("finding this program")?;
    let program = exe.with_file_name(PROGRAM);
    if !program.is_file() {
        bail!("{PROGRAM} is not beside {}: there is nothing to start", exe.display());
    }
    if !crate::os::servers(&program).is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
    // Said outright, so that the server keeps its data where this one found it, wherever it is started from.
    std::env::set_var("KINOTEKA_DATA", data);
    if std::env::var_os("KINOTEKA_LOG").is_none() {
        std::env::set_var("KINOTEKA_LOG", log_in(data));
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    crate::os::start_apart(&program, &args, data).with_context(|| format!("starting {}", program.display()))?;
    Ok(())
}

/// Writes down why the starter could not start the server, where the server itself would have written:
/// nobody sees what a program without a window prints.
#[cfg(windows)]
pub fn note_failure(data: &Path, why: &anyhow::Error) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(data);
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(log_in(data)) {
        let _ = writeln!(log, "{STARTER}: the server was not started: {why:#}");
    }
}

/// Stops the servers that run from this file, each as it stops at Ctrl-C, and says how many there were. A command
/// that somebody typed, which runs from the same file, is let be.
#[cfg(windows)]
fn stop_running(program: &Path) -> usize {
    let servers = crate::os::servers(program);
    for id in &servers {
        crate::os::stop_server(*id, std::time::Duration::from_secs(15));
    }
    servers.len()
}

/// Puts a program's bytes at this path, whole or not at all.
#[cfg(windows)]
fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    let fresh = path.with_extension("new.exe");
    std::fs::write(&fresh, bytes).with_context(|| format!("writing {}", fresh.display()))?;
    if let Err(e) = std::fs::rename(&fresh, path) {
        let _ = std::fs::remove_file(&fresh);
        return Err(e).with_context(|| format!("putting {} in its place (is it running? stop it first: kinoteka stop)", path.display()));
    }
    Ok(())
}

/// After an update: the copy that Windows starts at sign-in is made anew from the new program, where there is one.
/// It starts the server whether it is old or new, so that nothing is lost where this does not work.
#[cfg(windows)]
pub fn renew_starter(dir: &Path, program: &[u8]) {
    let starter = dir.join(STARTER);
    if starter.is_file() {
        if let Ok(marked) = windowless(program) {
            let _ = put(&starter, &marked);
        }
    }
}

/// Starts the installed server the way Windows does at sign-in, and waits for the starter to have done it.
#[cfg(windows)]
fn start_installed(dir: &Path) -> Result<()> {
    use std::process::Stdio;
    let starter = dir.join(STARTER);
    // Nothing of this program's goes with it: the server it starts stays, and would keep it all open.
    let done = std::process::Command::new(&starter)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .with_context(|| format!("starting {}", starter.display()))?;
    if !done.success() {
        let log = log_in(&data_with(&settings_in(dir)));
        bail!("{STARTER} could not start the server; why is at the end of {}", log.display());
    }
    Ok(())
}

/// Where the installed server listens: where its settings say, or where a server does when it is told nothing.
#[cfg(windows)]
fn bind_with(settings: &[(String, String)], otherwise: SocketAddr) -> SocketAddr {
    settings.iter().find(|(key, _)| key == "KINOTEKA_BIND").and_then(|(_, value)| value.trim().parse().ok()).unwrap_or(otherwise)
}

/// The end of the log, for when the server that was started does not answer.
#[cfg(windows)]
fn say_end_of(log: &Path) {
    let Ok(text) = std::fs::read_to_string(log) else { return };
    let lines: Vec<&str> = text.lines().collect();
    println!("\nThe end of {}:", log.display());
    for line in &lines[lines.len().saturating_sub(12)..] {
        println!("  {line}");
    }
}

#[cfg(windows)]
pub fn install(o: &Options) -> Result<()> {
    if !o.prefix.is_absolute() {
        bail!("--prefix takes a full path (C:\\…), got \"{}\"", o.prefix.display());
    }
    let steps = Steps { dry_run: o.dry_run };
    let exe = std::env::current_exe().context("finding this program")?;
    let (program, starter, settings) = (o.prefix.join(PROGRAM), o.prefix.join(STARTER), o.prefix.join(SETTINGS));
    let at_sign_in = format!("\"{}\"", starter.display());
    println!("Installing Kinoteka for {}{}", crate::os::user(), if o.dry_run { " — dry run, nothing is changed" } else { "" });
    if o.dry_run {
        steps.note(&format!("stop the server, if one runs from {}", o.prefix.display()));
        steps.note(&format!("copy {} to {}", exe.display(), program.display()));
        steps.note(&format!("write {STARTER} beside it: the same program, marked to start with no window"));
        steps.note(&format!("write {} unless it exists:\n\n{}", settings.display(), settings_text(o)));
        steps.note(&format!("have Windows start {at_sign_in} whenever you sign in"));
        if o.start {
            steps.note("start it now");
        }
        return Ok(());
    }

    // 1. A server from an earlier install lets go of its file.
    if stop_running(&program) > 0 {
        steps.note("stopped the server that was running");
    }

    // 2. The program, in a folder of this user's own.
    std::fs::create_dir_all(&o.prefix).with_context(|| format!("creating {}", o.prefix.display()))?;
    let bytes = std::fs::read(&exe).with_context(|| format!("reading {}", exe.display()))?;
    if !crate::os::same_file(&exe, &program) {
        put(&program, &bytes)?;
    }
    steps.note(&format!("the program is at {}", program.display()));

    // 3. Beside it, the copy that Windows starts.
    let marked = windowless(&bytes)?;
    if std::fs::read(&starter).ok().as_deref() != Some(&marked[..]) {
        put(&starter, &marked)?;
    }
    steps.note(&format!("{STARTER} beside it starts it with no window"));

    // 4. A settings file, kept if there is one.
    if settings.exists() {
        steps.note(&format!("kept your settings in {}", settings.display()));
    } else {
        std::fs::write(&settings, settings_text(o)).with_context(|| format!("writing {}", settings.display()))?;
        steps.note(&format!("wrote {}", settings.display()));
    }

    // 5. At every sign-in.
    crate::os::set_at_sign_in(AT_SIGN_IN, Some(&at_sign_in)).context("telling Windows to start it at sign-in")?;
    steps.note("Windows starts it whenever you sign in");

    let missing: Vec<&str> = ["ffmpeg", "ffprobe"]
        .into_iter()
        .filter(|tool| {
            !o.prefix.join(format!("{tool}.exe")).is_file() && std::process::Command::new(tool).arg("-version").output().is_err()
        })
        .collect();
    if !missing.is_empty() {
        println!(
            "  ! {} not found, and playback needs {}. Install ffmpeg (for example: winget install -e --id Gyan.FFmpeg) and sign in \
             again, or put ffmpeg.exe and ffprobe.exe beside the program.",
            if missing.len() == 2 {
                "ffmpeg and ffprobe were"
            } else if missing[0] == "ffmpeg" {
                "ffmpeg was"
            } else {
                "ffprobe was"
            },
            if missing.len() == 2 { "both" } else { "it" }
        );
    }
    if !o.start {
        return Ok(());
    }

    // 6. Start it as Windows will, wait for it, then hand over to setup. Settings kept from an earlier install
    // decide where it listens, not this command.
    let kept = settings_in(&o.prefix);
    let bind = bind_with(&kept, o.bind);
    if bind != o.bind {
        println!("  ! {} sets the address to {bind}, and the server uses that. Change it there for another.", settings.display());
    }
    start_installed(&o.prefix)?;
    let log = log_in(&data_with(&kept));
    greet(bind, &log.display().to_string()).inspect_err(|_| say_end_of(&log))
}

/// `kinoteka start`: starts the installed server as Windows does at sign-in.
#[cfg(windows)]
pub fn start(bind: SocketAddr) -> Result<()> {
    let dir = installed_dir().context("Kinoteka is not installed for this user. To install it: kinoteka install")?;
    if !crate::os::servers(&dir.join(PROGRAM)).is_empty() {
        println!("Kinoteka is running already.");
        return Ok(());
    }
    let settings = settings_in(&dir);
    start_installed(&dir)?;
    let log = log_in(&data_with(&settings));
    greet(bind_with(&settings, bind), &log.display().to_string()).inspect_err(|_| say_end_of(&log))
}

/// `kinoteka stop`: stops the installed server until the next sign-in, or the next `kinoteka start`.
#[cfg(windows)]
pub fn stop() -> Result<()> {
    let dir = installed_dir().context("Kinoteka is not installed for this user: there is nothing of its own to stop")?;
    match stop_running(&dir.join(PROGRAM)) {
        0 => println!("Kinoteka was not running."),
        _ => println!("Kinoteka has stopped. Windows starts it again when you sign in; to start it now: kinoteka start"),
    }
    Ok(())
}

/// Stops the server and takes away what `install` set up. The library's data and the settings are kept.
#[cfg(windows)]
pub fn uninstall(prefix: &Path, dry_run: bool) -> Result<()> {
    let steps = Steps { dry_run };
    let (program, starter, settings) = (prefix.join(PROGRAM), prefix.join(STARTER), prefix.join(SETTINGS));
    let kept = settings_in(prefix);
    // Only what Windows starts from this very folder is taken off its list.
    let ours =
        crate::os::at_sign_in(AT_SIGN_IN).and_then(|command| starter_in(&command)).is_some_and(|s| crate::os::same_file(&s, &starter));
    if dry_run {
        steps.note(&format!("stop the server, if one runs from {}", prefix.display()));
        if ours {
            steps.note("no longer have Windows start it at sign-in");
        }
        steps.note(&format!("remove {PROGRAM} and {STARTER} from {}", prefix.display()));
        return Ok(());
    }
    if !program.exists() && !starter.exists() && !ours {
        println!("Kinoteka is not installed in {}: there is nothing to take away.", prefix.display());
        return Ok(());
    }
    if stop_running(&program) > 0 {
        steps.note("stopped the server");
    }
    if ours {
        crate::os::set_at_sign_in(AT_SIGN_IN, None).context("taking it off what Windows starts at sign-in")?;
        steps.note("Windows no longer starts it at sign-in");
    }
    for leftover in [starter.clone(), prefix.join("kinoteka.old.exe"), prefix.join("kinoteka.new.exe"), prefix.join("kinotekaw.new.exe")] {
        let _ = std::fs::remove_file(leftover);
    }
    let me = std::env::current_exe().ok();
    if me.as_deref().is_some_and(|me| crate::os::same_file(me, &program)) {
        // Windows takes away no program that is running, and this is the one. It lets it be moved, though: out
        // of the folder it goes, to where files are put that are of no more use.
        let aside = std::env::temp_dir().join(format!("kinoteka-removed-{}.exe", std::process::id()));
        match std::fs::rename(&program, &aside) {
            Ok(()) => steps.note(&format!(
                "removed the program from {}; the copy that is doing this was moved to {}, where Windows clears it away",
                prefix.display(),
                aside.display()
            )),
            Err(_) => println!(
                "  ! {} is the program that is doing this, and Windows removes no program while it runs: delete it yourself.",
                program.display()
            ),
        }
    } else {
        match std::fs::remove_file(&program) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                println!("  ! {} could not be removed ({e}): delete it yourself.", program.display())
            }
            _ => steps.note(&format!("removed the program from {}", prefix.display())),
        }
    }
    // Gone only if nothing else is in it: the settings stay, and so does anything that is not Kinoteka's.
    let _ = std::fs::remove_dir(prefix);
    let data = data_with(&kept);
    match settings.exists() {
        true => println!("\nKept: your library's data in {}, and the settings in {}.", data.display(), settings.display()),
        false => println!("\nKept: your library's data in {}.", data.display()),
    }
    println!("To remove those too, delete them.");
    Ok(())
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
    greet(bind, "journalctl -u kinoteka -e")
}

/// The end of an install: waits for the server that was just started, says where it is, and offers to set it up
/// right here. `log` is where the server says why, if it does not answer.
fn greet(bind: SocketAddr, log: &str) -> Result<()> {
    let mut api = crate::setup::Local::new(bind);
    if !api.wait(20) {
        bail!("the server was started but does not answer on port {}. See: {log}", bind.port());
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

    /// The beginning of a program for Windows, as short as one can be: "MZ" and where the rest begins; there "PE",
    /// a header of twenty bytes, and the header that says which shape it has and which kind of program it is.
    fn tiny_program(shape: u16, kind: u16) -> Vec<u8> {
        let mut exe = vec![0u8; 0x80];
        exe[..2].copy_from_slice(b"MZ");
        exe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        exe.extend_from_slice(b"PE\0\0");
        exe.extend_from_slice(&[0u8; 20]);
        let mut optional = vec![0u8; 112];
        optional[..2].copy_from_slice(&shape.to_le_bytes());
        optional[68..70].copy_from_slice(&kind.to_le_bytes());
        exe.extend_from_slice(&optional);
        exe
    }

    #[test]
    fn a_program_is_marked_as_one_that_wants_no_console() {
        for shape in [0x10b, 0x20b] {
            let console = tiny_program(shape, 3);
            assert!(!is_windowless(&console));
            let marked = windowless(&console).unwrap();
            assert!(is_windowless(&marked));
            // One byte differs, and nothing else.
            assert_eq!(marked.len(), console.len());
            assert_eq!(marked.iter().zip(&console).filter(|(a, b)| a != b).count(), 1);
            // Marked already, it stays as it is.
            assert_eq!(windowless(&marked).unwrap(), marked);
            // The first 4096 bytes are enough to tell.
            let mut long = console.clone();
            long.resize(100_000, 7);
            assert!(!is_windowless(&long[..4096]) && is_windowless(&windowless(&long).unwrap()[..4096]));
        }
        // What is no program for Windows is refused, and so is one cut off before the place.
        let cut = tiny_program(0x20b, 3);
        for not_one in [&b""[..], b"MZ", b"#!/bin/sh\necho kinoteka\n", &cut[..0x90], &[0u8; 4096][..]] {
            assert!(windowless(not_one).is_err() && !is_windowless(not_one), "{:?}", &not_one[..not_one.len().min(8)]);
        }
        // One of a kind that is neither (a driver is 1), and one of no known shape.
        assert!(windowless(&tiny_program(0x20b, 1)).is_err());
        assert!(windowless(&tiny_program(0x777, 3)).is_err());
        // Where the rest is said to begin lies past the end: nothing is read there.
        let mut far = tiny_program(0x20b, 3);
        far[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(windowless(&far).is_err() && !is_windowless(&far));
    }

    /// The same on the real thing: this very program, which runs these tests in a console.
    #[cfg(windows)]
    #[test]
    fn this_program_can_be_marked_and_is_no_starter_itself() {
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(!is_windowless(&me) && !is_starter());
        let marked = windowless(&me).unwrap();
        assert!(is_windowless(&marked[..4096]));
        assert_eq!(marked.iter().zip(&me).filter(|(a, b)| a != b).count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn where_the_program_goes_on_windows_and_where_it_is_found_again() {
        let only = |name: &'static str, value: &'static str| move |key: &str| (key == name).then(|| value.to_string());
        let there = PathBuf::from(r"C:\Users\roma\AppData\Local\Programs\Kinoteka");
        assert_eq!(windows_prefix(&only("LOCALAPPDATA", r"C:\Users\roma\AppData\Local")), there);
        assert_eq!(windows_prefix(&only("USERPROFILE", r"C:\Users\roma")), there);
        // What Windows starts at sign-in says where that is.
        let starter = PathBuf::from(r"C:\Users\Roma S\AppData\Local\Programs\Kinoteka\kinotekaw.exe");
        assert_eq!(starter_in(r#""C:\Users\Roma S\AppData\Local\Programs\Kinoteka\kinotekaw.exe""#), Some(starter.clone()));
        assert_eq!(starter_in(r#"  "C:\Users\Roma S\AppData\Local\Programs\Kinoteka\kinotekaw.exe" --offline"#), Some(starter));
        assert_eq!(starter_in(r"C:\K\kinotekaw.exe --offline"), Some(PathBuf::from(r"C:\K\kinotekaw.exe")));
        assert_eq!(starter_in("  "), None);
        assert_eq!(starter_in("\"\""), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_settings_written_on_windows_say_where_it_listens_and_keeps_its_data() {
        let text = settings_text(&options(Some(r"D:\Kinoteka data")));
        let read = parse_env(&text);
        assert_eq!(
            read,
            vec![("KINOTEKA_BIND".to_string(), "0.0.0.0:8321".to_string()), ("KINOTEKA_DATA".to_string(), r"D:\Kinoteka data".to_string())]
        );
        assert_eq!(data_with(&read), PathBuf::from(r"D:\Kinoteka data"));
        assert_eq!(log_in(&data_with(&read)), PathBuf::from(r"D:\Kinoteka data\kinoteka.log"));
        let other: SocketAddr = "127.0.0.1:1".parse().unwrap();
        assert_eq!(bind_with(&read, other), "0.0.0.0:8321".parse().unwrap());
        // Told nothing, it is where a server is when it is told nothing.
        assert_eq!(bind_with(&[], other), other);
        assert!(data_with(&[]).ends_with("Kinoteka") || data_with(&[]).ends_with("data"));
        // Every line is a note, blank, or NAME=value.
        assert!(
            text.lines().all(|l| l.is_empty() || l.starts_with('#') || l.split_once('=').is_some_and(|(k, _)| k.starts_with("KINOTEKA_"))),
            "{text}"
        );
    }

    #[test]
    fn reading_the_settings_file_back() {
        let o = options(Some("/srv/kinoteka"));
        #[cfg(unix)]
        let mut text = env_text(&o);
        #[cfg(windows)]
        let mut text = settings_text(&o);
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
