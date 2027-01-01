//! Runtime configuration, resolved once at start-up from flags and environment.

use std::net::SocketAddr;
use std::path::PathBuf;

pub const APP_NAME: &str = "Kinoteka";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// When this build was made, in seconds since 1970, and the commit it was made from where that was known ("" otherwise).
pub const BUILT: &str = env!("KINOTEKA_BUILT");
pub const COMMIT: &str = env!("KINOTEKA_COMMIT");

/// GitHub repository (`owner/name`) that releases are pulled from. Baked in at
/// build time with `KINOTEKA_UPDATE_REPO=owner/name cargo build`; can also be
/// set at runtime in Settings. Empty means "update checks are not configured".
/// A TMDB key put into official builds through the `KINOTEKA_BUILD_TMDB_KEY`
/// build variable. It is never part of the source tree. The name differs from
/// the run-time variable (`KINOTEKA_TMDB_KEY`) on purpose, so that a key set
/// for a running server cannot slip into a binary by accident.
pub const BUILTIN_TMDB_KEY: Option<&str> = option_env!("KINOTEKA_BUILD_TMDB_KEY");

/// The key of Kinoteka's own app at Dropbox, put into official builds through the `KINOTEKA_BUILD_DROPBOX_KEY` build
/// variable, once there is such an app. It is no secret (the sign-in proves itself without one), and it is not part
/// of the source tree. Without it, whoever connects a Dropbox types the key of an app of their own.
pub const BUILTIN_DROPBOX_KEY: Option<&str> = option_env!("KINOTEKA_BUILD_DROPBOX_KEY");

pub const DEFAULT_UPDATE_REPO: &str = match option_env!("KINOTEKA_UPDATE_REPO") {
    Some(r) => r,
    None => "",
};

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub bind: SocketAddr,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// The downloader used to pull trailers and theme music (optional).
    pub ytdlp: PathBuf,
    /// A TMDB key that came with this copy; the key saved in Settings wins over it.
    pub tmdb_key: Option<String>,
    /// Extra options for the downloader, e.g. `--js-runtimes node` or a proxy.
    pub ytdlp_args: Vec<String>,
    /// Hard kill-switch: when set, the server refuses every outbound internet
    /// request (metadata fetch and update checks) regardless of settings.
    pub offline: bool,
    /// Whether the binary may replace itself when an update is applied.
    pub self_update: bool,
    /// Extra host names accepted in the `Host` header (DNS-rebinding guard).
    pub allowed_hosts: Vec<String>,
    pub tmdb_api: String,
    pub tmdb_img: String,
    pub github_api: String,
    /// Where Dropbox is asked: its calls, its files, and the page a sign-in opens. Its own, unless a test says otherwise.
    pub dropbox_api: String,
    pub dropbox_content: String,
    pub dropbox_site: String,
    /// The key of a Dropbox app that came with this copy; one typed into Settings wins over it.
    pub dropbox_key: Option<String>,
    /// Where the open theme-song database (ThemerrDB) is read from, in order of preference.
    pub themes_api: Vec<String>,
    /// Where the home's public address is looked up when the owner allows it, in order of preference.
    pub ip_lookup: Vec<String>,
    /// A public demo of one folder's library: everyone watches, nobody changes anything (`--demo`).
    pub demo: Option<crate::demo::Demo>,
}

impl Config {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("kinoteka.db")
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }
    /// Artwork the server owns: uploads and fetched images.
    pub fn meta_dir(&self) -> PathBuf {
        self.data_dir.join("metadata")
    }
    pub fn plugins_dir(&self) -> PathBuf {
        self.data_dir.join("plugins")
    }
    pub fn transcode_dir(&self) -> PathBuf {
        self.cache_dir().join("transcode")
    }
    /// Base URL plugins can use to call back into the local API.
    pub fn local_url(&self) -> String {
        let host = if self.bind.ip().is_unspecified() {
            "127.0.0.1".to_string()
        } else if self.bind.is_ipv6() {
            format!("[{}]", self.bind.ip())
        } else {
            self.bind.ip().to_string()
        };
        format!("http://{host}:{}", self.bind.port())
    }
}
