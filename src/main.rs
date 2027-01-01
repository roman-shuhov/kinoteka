//! Kinoteka — an offline-first home media server.
//!
//! One binary serves the JSON API, the web client, direct streams and
//! on-demand HLS transcodes. It never contacts the internet on its own; see
//! the "Network behaviour" section of the README for the opt-in paths, and
//! "Access" for how connections from outside the home network are handled.

mod access;
mod api;
mod auth;
mod autofetch;
mod autolib;
mod cast;
mod cloud;
mod config;
mod datadir;
mod db;
mod demo;
mod devices;
mod discover;
mod dlna;
mod error;
mod flow;
mod images;
mod install;
mod lang;
mod live;
mod media;
mod model;
mod ops;
mod os;
mod outside;
mod passes;
mod pin;
mod plugins;
mod portal;
mod pull;
mod scan;
mod search;
mod sets;
mod settings_pin;
mod setup;
mod smart;
mod subjects;
mod tls;
mod tmdb;
mod translit;
mod update;
mod util;
mod wanted;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use config::{Config, APP_NAME, VERSION};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

#[derive(Parser)]
#[command(name = "kinoteka", version, about = "Offline-first home media server for movies, shows, photos and home videos")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    serve: ServeArgs,
}

#[derive(Args, Clone)]
struct ServeArgs {
    /// Where the database, artwork, cache and plugins live. Created if missing. Without this:
    /// the service's state directory, else ./data if one exists from before,
    /// else ~/.local/share/kinoteka (/var/lib/kinoteka for root)
    #[arg(long, env = "KINOTEKA_DATA", global = true)]
    data: Option<PathBuf>,
    /// Address and port to listen on
    #[arg(long, env = "KINOTEKA_BIND", default_value = "0.0.0.0:8321", global = true)]
    bind: SocketAddr,
    #[arg(long, env = "KINOTEKA_FFMPEG", default_value = "ffmpeg", global = true)]
    ffmpeg: PathBuf,
    #[arg(long, env = "KINOTEKA_FFPROBE", default_value = "ffprobe", global = true)]
    ffprobe: PathBuf,
    /// Downloader for trailers and theme music; only used when you pull them for a title
    #[arg(long = "yt-dlp", env = "KINOTEKA_YTDLP", default_value = "yt-dlp", global = true)]
    ytdlp: PathBuf,
    /// Extra options passed to yt-dlp, separated by spaces, e.g. `--js-runtimes node`
    #[arg(long = "yt-dlp-args", env = "KINOTEKA_YTDLP_ARGS", default_value = "", global = true, allow_hyphen_values = true)]
    ytdlp_args: String,
    /// Write what the server says into this file instead of printing it. A file that has grown past 5 MB is put
    /// aside at the next start, as FILE.old. A server that Windows starts at sign-in, which has no window to print
    /// in, writes to kinoteka.log in its data folder
    #[arg(long, env = "KINOTEKA_LOG", global = true, value_name = "FILE")]
    log: Option<PathBuf>,
    /// Never contact the internet: disables fetching details, pulling extras and music, and update checks
    #[arg(long, env = "KINOTEKA_OFFLINE", global = true, action = clap::ArgAction::SetTrue, value_parser = clap::builder::BoolishValueParser::new())]
    offline: bool,
    /// Report available updates but never replace the binary (containers, packages)
    #[arg(long, env = "KINOTEKA_NO_SELF_UPDATE", global = true, action = clap::ArgAction::SetTrue, value_parser = clap::builder::BoolishValueParser::new())]
    no_self_update: bool,
    /// Extra host names that count as home-network names (comma separated, `*` for any)
    #[arg(long, env = "KINOTEKA_ALLOWED_HOSTS", value_delimiter = ',', global = true)]
    allowed_hosts: Vec<String>,
    /// Address ranges that count as the home network, e.g. `192.168.2.0/24`. Replaces the
    /// built-in list (private and link-local ranges); start with `+` to add to it instead
    #[arg(long, env = "KINOTEKA_HOME_NETS", value_delimiter = ',', global = true)]
    home_nets: Vec<String>,
    /// Reverse proxies whose `X-Forwarded-For` is believed, e.g. `127.0.0.1`. Without this,
    /// anything that arrives through a proxy is treated as coming from outside
    #[arg(long, env = "KINOTEKA_TRUSTED_PROXIES", value_delimiter = ',', global = true)]
    trusted_proxies: Vec<String>,
    /// Run as a public demo of the library in this folder, as its demo.json describes: everyone may look and
    /// watch from anywhere without signing in, nothing can be changed, and nothing is fetched from the internet
    #[arg(long, env = "KINOTEKA_DEMO", global = true)]
    demo: Option<PathBuf>,
    /// Where a demo's players fetch the films its demo.json says are kept there, e.g. https://media.example.com
    #[arg(long = "demo-media", env = "KINOTEKA_DEMO_MEDIA", global = true)]
    demo_media: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (the default)
    Serve,
    /// Create an Ed25519 key pair for signing releases
    Keygen {
        /// File to write the private key to
        #[arg(long, default_value = "release.key")]
        out: PathBuf,
    },
    /// Build a signed update bundle from a compiled binary
    Pack {
        #[arg(long)]
        binary: PathBuf,
        /// Version of that binary, e.g. 0.2.0
        #[arg(long)]
        version: String,
        /// `<os>-<arch>` of that binary; defaults to this machine's
        #[arg(long)]
        target: Option<String>,
        /// Private key file from `keygen` (or set KINOTEKA_SIGNING_KEY)
        #[arg(long)]
        key: Option<PathBuf>,
        #[arg(long)]
        notes: Option<String>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Check an update bundle against the trusted release keys
    Verify { file: PathBuf },
    /// Manage sign-in accounts (works while the server is running)
    User {
        #[command(subcommand)]
        action: UserCommand,
    },
    /// Install as a systemd service: a user of its own, the program in /opt/kinoteka, a unit — then start it
    #[cfg(unix)]
    Install {
        /// The account the service runs as; created if it does not exist
        #[arg(long, default_value = "kinoteka")]
        service_user: String,
        /// Where the program is installed [default: /opt/kinoteka]
        #[arg(long)]
        prefix: Option<PathBuf>,
        /// Show what would be done without changing anything
        #[arg(long)]
        dry_run: bool,
        /// Write everything, but do not start the service yet
        #[arg(long)]
        no_start: bool,
    },
    /// Install for you, with no administrator's rights: the program in a folder of yours, started with no window
    /// whenever you sign in to Windows — then start it
    #[cfg(windows)]
    Install {
        /// Where the program is installed [default: %LOCALAPPDATA%\Programs\Kinoteka]
        #[arg(long)]
        prefix: Option<PathBuf>,
        /// Show what would be done without changing anything
        #[arg(long)]
        dry_run: bool,
        /// Write everything, but do not start the server yet
        #[arg(long)]
        no_start: bool,
    },
    /// Stop and remove the systemd service; the library's data and settings are kept
    #[cfg(unix)]
    Uninstall {
        /// Where the program was installed [default: /opt/kinoteka]
        #[arg(long)]
        prefix: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Stop the server, no longer start it at sign-in, and remove the program; the library's data and settings are kept
    #[cfg(windows)]
    Uninstall {
        /// Where the program was installed [default: where Windows starts it from, else %LOCALAPPDATA%\Programs\Kinoteka]
        #[arg(long)]
        prefix: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Start the installed server now, as Windows does when you sign in
    #[cfg(windows)]
    Start,
    /// Stop the installed server, until you sign in again or start it
    #[cfg(windows)]
    Stop,
    /// Set up a running server from the console: folders, the TMDB key, an account
    Setup,
    /// Show or change who may connect
    Access {
        /// Connections from outside the home network: `off` refuses them, `devices` lets in only phones and televisions
        /// paired at home, `signin` lets those in and makes everyone else sign in
        #[arg(long)]
        outside: Option<String>,
        /// The home network: `open` (no sign-in), `watch` (sign in only to manage) or `signin`
        #[arg(long)]
        home: Option<String>,
    },
    /// Show whether the adult PIN is set, or take it off when it is forgotten (works while the server is running)
    Pin {
        /// Take the PIN off: every title plays without it until a new one is set in Settings
        #[arg(long)]
        off: bool,
    },
    /// Show whether the settings PIN is set, or take it off when it is forgotten (works while the server is running)
    SettingsPin {
        /// Take the PIN off: at home, with the home network open, everyone manages again until a new one is set
        #[arg(long)]
        off: bool,
    },
}

#[derive(Subcommand)]
enum UserCommand {
    /// Add an account; the password is asked for, or read from standard input
    Add {
        name: String,
        /// May only watch, not manage the server
        #[arg(long)]
        viewer: bool,
    },
    /// Set a new password and sign the account out everywhere
    Passwd { name: String },
    /// Remove an account
    Remove { name: String },
    /// List accounts
    List,
}

/// Reads a password without showing it. From a pipe, takes the first line.
fn read_password(prompt: &str) -> Result<String> {
    use std::io::{BufRead, IsTerminal, Write};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }
    let read_hidden = |prompt: &str| -> Result<String> {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let mut line = String::new();
        let read = os::without_echo(|| std::io::stdin().lock().read_line(&mut line));
        eprintln!();
        read?;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let first = read_hidden(prompt)?;
    if read_hidden("Once more: ")? != first {
        anyhow::bail!("the two entries differ; nothing was changed");
    }
    Ok(first)
}

/// The data folder: the one that was asked for, or the default for this user.
fn data_dir(args: &ServeArgs) -> PathBuf {
    args.data.clone().unwrap_or_else(|| {
        datadir::default_dir(&|key| std::env::var(key).ok(), std::path::Path::new("data/kinoteka.db").exists(), os::is_root())
    })
}

fn open_db(args: &ServeArgs) -> Result<Arc<db::Db>> {
    let dir = data_dir(args);
    // Run from a root shell (docker exec), these commands still act as the folder's owner.
    datadir::enter(&dir, false)?;
    let path = dir.join("kinoteka.db");
    if !path.exists() {
        anyhow::bail!("no database at {} — pass --data, or start the server once first", path.display());
    }
    db::Db::open(&path)
}

/// Unwraps the message of an API-style error for the terminal.
fn plain<T>(r: error::Result<T>) -> Result<T> {
    r.map_err(|e| match e {
        error::AppError::Internal(e) => e,
        error::AppError::NotFound(m)
        | error::AppError::BadRequest(m)
        | error::AppError::Forbidden(m)
        | error::AppError::Unauthorized(m)
        | error::AppError::TooMany(m)
        | error::AppError::Unavailable(m)
        | error::AppError::Conflict(m, _)
        | error::AppError::Pin(m, _) => anyhow::anyhow!(m),
    })
}

fn user_command(args: &ServeArgs, action: UserCommand) -> Result<()> {
    let db = open_db(args)?;
    let c = db.get()?;
    match action {
        UserCommand::Add { name, viewer } => {
            let role = if viewer && auth::count_users(&c).0 > 0 { auth::Role::Viewer } else { auth::Role::Admin };
            let password = read_password(&format!("Password for {name}: "))?;
            plain(auth::user_add(&c, &name, &password, role))?;
            println!("Added {} account \"{}\".", role.as_str(), name.trim());
        }
        UserCommand::Passwd { name } => {
            let user = plain(auth::user_find(&c, &name))?.with_context(|| format!("no account called \"{name}\""))?;
            let password = read_password(&format!("New password for {}: ", user.name))?;
            plain(auth::user_set_password(&c, user.id, &password, None))?;
            println!("Password changed; {} is signed out everywhere.", user.name);
        }
        UserCommand::Remove { name } => {
            let user = plain(auth::user_find(&c, &name))?.with_context(|| format!("no account called \"{name}\""))?;
            let tx = c.unchecked_transaction()?;
            tx.execute("DELETE FROM users WHERE id=?1", [user.id])?;
            if auth::check_modes(&tx, auth::Modes::load(&db)).is_err() {
                anyhow::bail!("this account is still needed for sign-in; change `kinoteka access` or add another account first");
            }
            tx.commit()?;
            println!("Removed \"{}\".", user.name);
        }
        UserCommand::List => {
            let mut stmt = c.prepare("SELECT name, role FROM users ORDER BY role, name COLLATE NOCASE")?;
            let rows: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            if rows.is_empty() {
                println!("No accounts yet. Add one with: kinoteka user add NAME");
            }
            for (name, role) in rows {
                println!("{role:<7} {name}");
            }
        }
    }
    Ok(())
}

fn access_command(args: &ServeArgs, outside: Option<String>, home: Option<String>) -> Result<()> {
    let db = open_db(args)?;
    let mut modes = auth::Modes::load(&db);
    let changed = outside.is_some() || home.is_some();
    if let Some(o) = outside {
        modes.outside = auth::Modes::parse_outside(&o).context("--outside is `off`, `devices` or `signin`")?;
    }
    if let Some(h) = home {
        modes.home = auth::Modes::parse_home(&h).context("--home is `open`, `watch` or `signin`")?;
    }
    if changed {
        plain(auth::check_modes(&*db.get()?, modes))?;
        db.set_setting("access.outside", modes.outside_str())?;
        db.set_setting("access.home", modes.home_str())?;
    }
    let (users, admins) = auth::count_users(&*db.get()?);
    println!(
        "Outside connections: {}",
        match modes.outside {
            auth::Outside::Off => "refused",
            auth::Outside::Devices => "paired phones and televisions only",
            auth::Outside::SignIn => "paired devices, or sign in",
        }
    );
    println!(
        "Home network:        {}",
        match modes.home {
            auth::Home::Open => "open, no sign-in",
            auth::Home::Watch => "watch without sign-in; sign in to manage",
            auth::Home::SignIn => "must sign in",
        }
    );
    println!("Accounts:            {users} ({admins} admin)");
    if changed {
        println!("A running server picks this up within a few seconds.");
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

/// What `kinotekaw.exe` does, the copy of this program that Windows starts at sign-in: it starts the server
/// beside it with no window, and ends. Nobody sees what it prints, so why it failed goes where the server writes.
#[cfg(windows)]
fn starter() -> Result<()> {
    install::apply_settings();
    // Where a server of this user's keeps its data, whatever folder this was started in.
    let usual = || datadir::default_dir(&|key| std::env::var(key).ok(), false, false);
    let started = Cli::try_parse().map_err(anyhow::Error::from).and_then(|cli| {
        if !matches!(cli.command, None | Some(Command::Serve)) {
            anyhow::bail!("{} only starts the server; its commands are {}'s", install::STARTER, install::PROGRAM);
        }
        let data = cli.serve.data.clone().unwrap_or_else(usual);
        install::start_hidden(&data).inspect_err(|e| install::note_failure(&data, e))
    });
    if let Err(e) = &started {
        if std::env::var_os("KINOTEKA_DATA").is_none() {
            install::note_failure(&usual(), e);
        }
    }
    started
}

fn real_main() -> Result<()> {
    #[cfg(windows)]
    if install::is_starter() {
        return starter();
    }
    let mut cli = Cli::parse();
    // `kinoteka setup`, `user` and `access` typed in a shell mean the server
    // installed on this machine: use its port and data folder unless told
    // otherwise. (The service itself gets these from systemd; on Windows, from the starter.)
    #[cfg(unix)]
    let of_the_installed = matches!(cli.command, Some(Command::Setup | Command::User { .. } | Command::Access { .. }));
    #[cfg(windows)]
    let of_the_installed = matches!(cli.command, Some(Command::Setup | Command::User { .. } | Command::Access { .. } | Command::Start));
    if of_the_installed {
        let mut found = false;
        for (key, value) in install::service_env() {
            if key.starts_with("KINOTEKA_") && std::env::var_os(&key).is_none() {
                std::env::set_var(&key, value);
                found = true;
            }
        }
        if found {
            cli = Cli::parse();
        }
    }
    if !matches!(cli.command, None | Some(Command::Serve)) {
        // One-shot commands print to a terminal or a pipe: end quietly when
        // the reader goes away (`kinoteka user list | head`) instead of failing loudly.
        os::quiet_pipes();
    }
    match cli.command {
        None | Some(Command::Serve) => serve(cli.serve),
        Some(Command::Keygen { out }) => {
            let (private, public) = update::keygen()?;
            std::fs::write(&out, format!("{private}\n")).with_context(|| format!("writing {}", out.display()))?;
            os::keep_private(&out)?;
            println!("Private key written to {} — keep it secret and offline.", out.display());
            println!("Public key (add this line to keys/release.pub before building):\n{public}");
            Ok(())
        }
        Some(Command::Pack { binary, version, target, key, notes, out }) => {
            let private = match key {
                Some(path) => std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?,
                None => std::env::var("KINOTEKA_SIGNING_KEY").context("pass --key or set KINOTEKA_SIGNING_KEY")?,
            };
            let target = target.unwrap_or_else(update::current_target);
            let m = update::pack(&binary, &version, &target, &private, notes, &out)?;
            println!("{} — version {} for {} ({} bytes, sha256 {})", out.display(), m.version, m.target, m.size, m.sha256);
            Ok(())
        }
        Some(Command::Verify { file }) => {
            let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            let bundle = update::open_bundle(&bytes, &update::trusted_keys())?;
            println!("Signature OK — version {} for {} ({} bytes)", bundle.manifest.version, bundle.manifest.target, bundle.manifest.size);
            Ok(())
        }
        #[cfg(unix)]
        Some(Command::Install { service_user, prefix, dry_run, no_start }) => install::install(&install::Options {
            user: service_user,
            prefix: prefix.unwrap_or_else(install::default_prefix),
            bind: cli.serve.bind,
            data: cli.serve.data.clone(),
            dry_run,
            start: !no_start,
        }),
        #[cfg(windows)]
        Some(Command::Install { prefix, dry_run, no_start }) => install::install(&install::Options {
            user: os::user(),
            prefix: prefix.unwrap_or_else(install::default_prefix),
            bind: cli.serve.bind,
            data: cli.serve.data.clone(),
            dry_run,
            start: !no_start,
        }),
        #[cfg(unix)]
        Some(Command::Uninstall { prefix, dry_run }) => install::uninstall(&prefix.unwrap_or_else(install::default_prefix), dry_run),
        // Without a folder named: the one Windows starts it from, which is where it was installed.
        #[cfg(windows)]
        Some(Command::Uninstall { prefix, dry_run }) => {
            install::uninstall(&prefix.or_else(install::installed_dir).unwrap_or_else(install::default_prefix), dry_run)
        }
        #[cfg(windows)]
        Some(Command::Start) => install::start(cli.serve.bind),
        #[cfg(windows)]
        Some(Command::Stop) => install::stop(),
        Some(Command::Setup) => setup::run(cli.serve.bind),
        Some(Command::User { action }) => user_command(&cli.serve, action),
        Some(Command::Access { outside, home }) => access_command(&cli.serve, outside, home),
        Some(Command::Pin { off }) => pin_command(&cli.serve, off),
        Some(Command::SettingsPin { off }) => settings_pin_command(&cli.serve, off),
    }
}

/// `kinoteka pin`: whether the adult PIN is set; with `--off`, takes it off, for a PIN nobody remembers.
fn pin_command(args: &ServeArgs, off: bool) -> Result<()> {
    let db = open_db(args)?;
    let set = db.setting("pin.hash").is_some_and(|h| !h.is_empty());
    if off && set {
        db.set_setting("pin.hash", "")?;
        println!("The adult PIN is off: every title plays without it. A running server picks this up within a few seconds.");
        println!("A new PIN is set in Settings → Adult PIN.");
    } else if set {
        let age = db.setting("pin.age").unwrap_or_else(|| pin::DEFAULT_AGE.to_string());
        println!("The adult PIN is on: titles rated for anyone older than {age}, and those marked, ask for it.");
        println!("To take it off without it: kinoteka pin --off");
    } else {
        println!("There is no adult PIN. It is set in Settings → Adult PIN.");
    }
    Ok(())
}

/// `kinoteka settings-pin`: whether the settings PIN is set; with `--off`, takes it off, for a PIN nobody remembers.
fn settings_pin_command(args: &ServeArgs, off: bool) -> Result<()> {
    let db = open_db(args)?;
    let set = db.setting(settings_pin::SETTING).is_some_and(|h| !h.is_empty());
    if off && set {
        db.set_setting(settings_pin::SETTING, "")?;
        println!("The settings PIN is off: at home, with the home network open, everyone manages the server again.");
        println!("A running server picks this up within a few seconds. A new PIN is set in Settings → Access.");
    } else if set {
        println!("The settings PIN is on: at home, managing the server asks for it.");
        println!("To take it off without it: kinoteka settings-pin --off");
    } else {
        println!("There is no settings PIN. It is set in Settings → Access.");
    }
    Ok(())
}

/// Has all the server says from here on go into this file. One that has grown large is put aside first, in place
/// of the one put aside before it.
fn log_into(path: &std::path::Path) -> Result<()> {
    const MOST: u64 = 5 * 1024 * 1024;
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MOST) {
        let mut aside = path.as_os_str().to_owned();
        aside.push(".old");
        let _ = std::fs::rename(path, &aside);
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path).with_context(|| format!("opening {}", path.display()))?;
    os::print_into(file).with_context(|| format!("writing to {}", path.display()))
}

fn serve(args: ServeArgs) -> Result<()> {
    // Before anything that takes time: whoever looks for a running server (`kinoteka start`, an install) finds this one.
    os::be_a_server();
    match &args.log {
        Some(path) => {
            log_into(path)?;
            // A file takes no colours.
            tracing_subscriber::fmt().with_target(false).with_ansi(false).init();
        }
        None => tracing_subscriber::fmt().with_target(false).init(),
    }
    // First of all, before any thread exists: make the data folder and, if
    // started as root, stop being root.
    let chosen = data_dir(&args);
    if let Some(note) = datadir::enter(&chosen, true)? {
        tracing::info!("{note}");
    }
    let data_dir = os::real_path(&chosen).with_context(|| format!("the data folder {} cannot be opened", chosen.display()))?;
    let net_policy = access::NetPolicy::from_args(&args.home_nets, &args.trusted_proxies)?;
    let env_or = |key: &str, default: &str| std::env::var(key).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string());
    let demo = args.demo.as_deref().map(|folder| demo::Demo::load(folder, args.demo_media.clone())).transpose()?;
    let cfg = Config {
        data_dir,
        bind: args.bind,
        ffmpeg: args.ffmpeg,
        ffprobe: args.ffprobe,
        ytdlp: args.ytdlp,
        // A key that came with this copy: set for this server, or put into an official build.
        tmdb_key: std::env::var("KINOTEKA_TMDB_KEY")
            .ok()
            .or_else(|| config::BUILTIN_TMDB_KEY.map(str::to_string))
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty()),
        ytdlp_args: args.ytdlp_args.split_whitespace().map(str::to_string).collect(),
        // A demo is open to everyone, and nobody may make it reach out or replace itself.
        offline: args.offline || demo.is_some(),
        self_update: !args.no_self_update && demo.is_none(),
        allowed_hosts: args.allowed_hosts.iter().map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect(),
        // Overridable so the test-suite can point at local stand-ins.
        tmdb_api: env_or("KINOTEKA_TMDB_API", "https://api.themoviedb.org/3"),
        tmdb_img: env_or("KINOTEKA_TMDB_IMG", "https://image.tmdb.org/t/p"),
        github_api: env_or("KINOTEKA_GITHUB_API", "https://api.github.com"),
        dropbox_api: env_or("KINOTEKA_DROPBOX_API", "https://api.dropboxapi.com"),
        dropbox_content: env_or("KINOTEKA_DROPBOX_CONTENT", "https://content.dropboxapi.com"),
        dropbox_site: env_or("KINOTEKA_DROPBOX_SITE", "https://www.dropbox.com"),
        dropbox_key: std::env::var("KINOTEKA_DROPBOX_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .or_else(|| config::BUILTIN_DROPBOX_KEY.map(str::to_string)),
        // The database lives on GitHub; the project's own site is the second choice.
        themes_api: env_or(
            "KINOTEKA_THEMES_API",
            "https://raw.githubusercontent.com/Themerr/ThemerrDB/gh-pages,https://themerr.lizardbyte.dev/ThemerrDB",
        )
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect(),
        // Cloudflare by its IPv4 address, which answers with the IPv4 address it saw; ipify's IPv4-only name next.
        ip_lookup: env_or("KINOTEKA_IP_LOOKUP", "https://1.1.1.1/cdn-cgi/trace,https://api.ipify.org")
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        demo,
    };
    for dir in [cfg.cache_dir(), cfg.meta_dir(), cfg.plugins_dir()] {
        std::fs::create_dir_all(&dir)?;
    }
    let db = db::Db::open(&cfg.db_path())?;
    if db.setting("server.id").is_none() {
        db.set_setting("server.id", &util::random_hex(8))?;
    }
    if let Some(demo) = &cfg.demo {
        // The same name and id at every start, so that an app finds the demo again after it was set up anew.
        db.set_setting("server.id", &demo.plan.id)?;
        db.set_setting("server.name", &demo.plan.name)?;
    }

    // Whatever the server starts from here on (ffmpeg, yt-dlp) ends when it does.
    os::end_with_us();
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let restart = runtime.block_on(run(cfg, db, net_policy))?;
    // Give streaming connections a moment, then drop everything.
    runtime.shutdown_timeout(Duration::from_secs(2));
    if let Some(exe) = restart {
        let err = os::become_program(&exe);
        anyhow::bail!("could not restart into {}: {err}", exe.display());
    }
    Ok(())
}

/// Runs the server until it is told to stop. Returns the binary to restart
/// into when the stop was caused by an update.
async fn run(cfg: Config, db: Arc<db::Db>, net_policy: access::NetPolicy) -> Result<Option<PathBuf>> {
    let plugin_token = auth::new_token()?;
    let demo_token = plugin_token.clone();
    let (events, plugin_host) = plugins::start(cfg.clone(), db.clone(), plugin_token.clone());
    let cloud = cloud::Cloud::new(db.clone(), cfg.clone());
    let scanner = scan::Scanner::start(db.clone(), cfg.clone(), events.clone(), cloud.clone());
    let hls = media::hls::HlsManager::new(cfg.transcode_dir(), cfg.ffmpeg.clone());
    // Kept, so that an app's own page goes on showing pictures through a restart of the server.
    let pass = match db.setting("app.pass").filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => {
            let p = util::random_hex(16);
            db.set_setting("app.pass", &p)?;
            p
        }
    };
    let app: api::AppState = Arc::new(api::App {
        pass,
        images: images::Images::new(cfg.clone()),
        updater: update::Updater::new(cfg.clone(), db.clone()),
        pull: pull::PullManager::start(cfg.clone(), db.clone(), events.clone()),
        smart: smart::Smart::start(db.clone()),
        autofetch: autofetch::AutoFetch::default(),
        tools: RwLock::new(media::tools::Tools::default()),
        tools_probed: std::sync::atomic::AtomicBool::new(false),
        access: access::Access::new(net_policy),
        cast: Arc::new(cast::Cast::default()),
        plays: flow::Plays::default(),
        ops: Arc::new(ops::Ops::default()),
        pins: pin::Pins::default(),
        settings_pin: settings_pin::SettingsPin::default(),
        dlna: dlna::Dlna::default(),
        live: Arc::new(live::Live::new(&cfg)),
        portal: Arc::new(portal::Portal::default()),
        auth: auth::Auth::new(db.clone(), plugin_token)?,
        devices: devices::Devices::new(db.clone()),
        tls: Arc::new(tls::Tls::load_or_create(&cfg.data_dir)?),
        outside: outside::Outside::default(),
        outside_changed: tokio::sync::Notify::new(),
        restart: tokio::sync::Notify::new(),
        started_at: util::now(),
        cfg: cfg.clone(),
        db: db.clone(),
        scanner: scanner.clone(),
        cloud: cloud.clone(),
        events: events.clone(),
        plugins: plugin_host,
        hls: hls.clone(),
    });

    // Titles a run left unplaced under older rules count as never looked up again.
    match autofetch::look_again_after_new_rules(&db) {
        Ok(0) => {}
        Ok(n) => tracing::info!("{n} titles an earlier run could not place will be looked up again: the rules have changed"),
        Err(e) => tracing::warn!("could not mark unplaced titles for another look: {}", e.message()),
    }

    // What an earlier version wrote down about fetched titles is put in line with how it is kept now.
    match autofetch::put_right_after_update(&db) {
        Ok(0) => {}
        Ok(n) => tracing::info!("{n} titles have details or names in another language than is chosen: the next fetch run gets them again"),
        Err(e) => tracing::warn!("could not look over the titles fetched by an earlier version: {}", e.message()),
    }

    // With "fetch on its own" switched on, every scan is followed by a look for titles without details.
    {
        let app = Arc::downgrade(&app);
        // The scanner works on a thread of its own: what follows a scan in the background is handed to the runtime.
        let rt = tokio::runtime::Handle::current();
        scanner.after_each_scan(move |library| {
            if let Some(app) = app.upgrade() {
                // A film saved from the provider's library that is a title now gets its details, trailer and extras.
                portal::save::after_scan(&app, &rt);
                // A recording moved into a library of films or shows that is a title now gets its details.
                live::moves::after_scan(&app, &rt);
                // Shows the scan came upon, beside the libraries or among the films, become a library by themselves.
                match autolib::add_found(&app.db, library) {
                    Ok(added) => {
                        if !added.is_empty() {
                            app.scanner.rewatch();
                        }
                        for a in added {
                            let how = if a.joined { "they join the library" } else { "they are the library" };
                            match a.found.among {
                                Some(films) => {
                                    tracing::info!("found TV shows among the films in {}: {how} \"{}\" now", a.found.path, a.name);
                                    // The films library lets go of what it took for films.
                                    app.scanner.request(films);
                                }
                                None => tracing::info!("found TV shows in {}: {how} \"{}\" now", a.found.path, a.name),
                            }
                            app.scanner.request(a.id);
                        }
                    }
                    Err(e) => tracing::warn!("could not look for TV shows beside the libraries: {}", e.message()),
                }
                // A film or a show pinned from the calendar that the scan found for real: what was fetched for the pin goes to it.
                if let Err(e) = wanted::fold(&app) {
                    tracing::warn!("pinned titles could not be matched with those found: {}", e.message());
                }
                app.smart.touch();
                if app.db.setting_bool("fetch.auto", false) && autofetch::possible(&app) {
                    app.autofetch.start(&app, autofetch::Scope::default());
                }
            }
        });
    }

    // Probe ffmpeg in the background; the server is usable meanwhile.
    {
        let app = app.clone();
        tokio::task::spawn_blocking(move || {
            let tools = media::tools::detect(&app.cfg.ffmpeg, &app.cfg.ffprobe, &app.cfg.ytdlp, &app.cfg.transcode_dir());
            match &tools.ffmpeg {
                Some(v) => tracing::info!(
                    "ffmpeg {v}: software H.264 {}, hardware (VAAPI) {}, HDR tone mapping {}, pictures passed on untouched {}",
                    if tools.libx264 { "yes" } else { "no" },
                    tools.vaapi_device.as_deref().unwrap_or("no"),
                    if tools.tonemap { "yes" } else { "no" },
                    if tools.remux { "yes" } else { "no" }
                ),
                None => tracing::warn!("ffmpeg was not found: scanning works, but nothing can be transcoded or thumbnailed"),
            }
            if !tools.ffprobe {
                tracing::warn!("ffprobe was not found: videos cannot be analysed");
            }
            *app.tools.write().unwrap() = tools;
            app.apply_converts();
            app.tools_probed.store(true, std::sync::atomic::Ordering::Release);
        });
    }

    // Optional daily update check — off unless enabled in Settings.
    {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
                let wanted = api::blocking(|| !app.cfg.offline && app.db.setting_bool("update.auto_check", false));
                if wanted {
                    let app2 = app.clone();
                    if let Ok(Ok(state)) = tokio::task::spawn_blocking(move || app2.updater.check()).await {
                        if state.available {
                            app.events.emit("update.available", serde_json::json!({ "current": VERSION, "latest": state.latest }));
                        }
                    }
                }
            }
        });
    }

    // Phones that drive a television away from home and then fall silent have their films taken back.
    tokio::spawn(cast::sweep_away_forever(app.clone()));

    // The adult PIN and the settings PIN: read now, and every few seconds after, so that one taken off on the command
    // line goes at once.
    pin::reload(&app.db);
    app.settings_pin.reload(&app.db);
    {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let app = app.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    pin::reload(&app.db);
                    app.settings_pin.reload(&app.db);
                })
                .await;
            }
        });
    }

    // Live television: playlists and guides are kept up to date, channels nobody watches are let go, and what is
    // to be recorded is recorded. With no playlist added, none of the three does anything.
    tokio::spawn(live::keep_fresh(app.clone()));
    tokio::spawn(app.live.streams.clone().keep());
    tokio::spawn(live::dvr::keep(app.clone()));
    tokio::spawn(live::series::keep(app.clone()));
    // A recording the server stopped moving in the middle is to be moved again: its file is still where it was.
    live::moves::recover(&app);
    tokio::spawn(portal::keep_tidy(app.clone()));
    tokio::spawn(portal::save::keep_saving(app.clone()));
    // What changes in a library's folder at a storage service is found by asking now and then.
    tokio::spawn(api::cloud::keep_asking(app.clone()));

    scanner.request_all();
    let listener = tokio::net::TcpListener::bind(cfg.bind).await.with_context(|| format!("cannot listen on {}", cfg.bind))?;
    tracing::info!("{APP_NAME} {VERSION} is listening on http://{}", cfg.bind);
    tracing::info!("data folder: {}", cfg.data_dir.display());
    if setup::needed(&app.db) {
        tracing::info!("first start: open {} on a device at home to set up the library", setup::reachable_url(cfg.bind));
        tracing::info!("(or set it up from this console with: kinoteka setup)");
    }
    if cfg.offline {
        tracing::info!("offline mode: fetching, pulling, live television and update checks are disabled");
    }
    if let Some(demo) = &cfg.demo {
        tracing::info!(
            "a public demo of {}: everyone may look and watch, nothing can be changed; films {}",
            demo.folder.display(),
            match &demo.media {
                Some(m) => format!("named in {} are fetched from {m}", demo::PLAN),
                None => "are sent by this server".into(),
            }
        );
    }
    // Apps at home find the server by its announcement; one that listens only on this machine has nothing to announce.
    // A demo is found by its address.
    if !cfg.bind.ip().is_loopback() && cfg.demo.is_none() {
        let (name, id) = (app.db.setting_or("server.name", APP_NAME), app.db.setting("server.id").unwrap_or_default());
        let (bind, lan) = (cfg.bind, setup::reachable_ip(cfg.bind));
        let (name2, id2) = (name.clone(), id.clone());
        std::thread::spawn(move || discover::announce(&name, &id, bind, lan));
        std::thread::spawn(move || discover::answer_broadcasts(&name2, &id2, bind, lan));
    }
    // Televisions find the library by DLNA, when the owner has switched that on.
    {
        let app = app.clone();
        tokio::task::spawn_blocking(move || app.dlna.apply(&app));
    }
    // Apps away from home find the server where the router says, or where the owner typed.
    outside::start(app.clone());
    {
        let modes = app.auth.modes();
        tracing::info!(
            "access: outside connections {}; home network {} ({})",
            match modes.outside {
                auth::Outside::Off => "are refused",
                auth::Outside::Devices => "come from paired devices only",
                auth::Outside::SignIn => "come from paired devices or sign in",
            },
            match modes.home {
                auth::Home::Open => "is open, no sign-in",
                auth::Home::Watch => "watches without sign-in",
                auth::Home::SignIn => "must sign in",
            },
            app.access.home_ranges().join(", ")
        );
        if !app.access.policy.trusted_proxies.is_empty() {
            let list: Vec<String> = app.access.policy.trusted_proxies.iter().map(|n| n.to_string()).collect();
            tracing::info!("trusting X-Forwarded-For from {}", list.join(", "));
        }
    }
    events.emit("server.started", serde_json::json!({ "version": VERSION }));

    let restarting = Arc::new(AtomicBool::new(false));
    let shutdown = {
        let (app, restarting) = (app.clone(), restarting.clone());
        async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => tracing::info!("stopping"),
                _ = os::told_to_stop() => tracing::info!("stopping"),
                _ = app.restart.notified() => restarting.store(true, Ordering::SeqCst),
            }
        }
    };
    let router = api::router(app.clone());
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(tls::serve(listener, router, app.tls.clone(), async {
        let _ = stop_rx.await;
    }));
    if cfg.demo.is_some() {
        let app = app.clone();
        tokio::task::spawn_blocking(move || demo::prepare(app, demo_token));
    }
    shutdown.await;
    // Recordings let their channels go first: they are taken up again by whatever starts next.
    app.live.dvr.close().await;
    let _ = stop_tx.send(());
    // Open video streams would keep a graceful shutdown waiting forever.
    let _ = tokio::time::timeout(Duration::from_secs(3), server).await;
    hls.close_all().await;
    app.live.streams.close_all().await;
    Ok(restarting.load(Ordering::SeqCst).then(|| app.updater.exe.clone()))
}
