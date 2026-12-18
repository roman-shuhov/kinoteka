//! Signed self-updates.
//!
//! A release is one `kinoteka-<os>-<arch>.tar.gz` holding three entries:
//! `manifest.json`, `manifest.sig` and the `kinoteka` binary. The signature is
//! Ed25519 over `"kinoteka-update/v1\n" + manifest bytes`; the manifest pins
//! the binary's SHA-256, its version and its target. The same file is used for
//! both paths: downloaded from GitHub Releases, or uploaded by hand on a
//! machine that has no internet at all.
//!
//! Nothing from the network is trusted before the signature checks out, so
//! GitHub (or whoever sits in between) cannot ship code the key holder did
//! not sign.

use crate::config::{Config, DEFAULT_UPDATE_REPO, VERSION};
use crate::db::Db;
use crate::util::{now, sha256_hex, version_cmp};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FORMAT: &str = "kinoteka-update/v1";
const DOMAIN: &[u8] = b"kinoteka-update/v1\n";
const MAX_BINARY: u64 = 400 * 1024 * 1024;

/// Public keys compiled into this build (`keys/release.pub`).
const BUILTIN_KEYS: &str = include_str!("../keys/release.pub");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub format: String,
    pub product: String,
    pub version: String,
    /// `<os>-<arch>` as reported by Rust, e.g. `linux-x86_64`.
    pub target: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub built_at: Option<i64>,
}

pub fn current_target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn parse_keys(text: &str) -> Vec<VerifyingKey> {
    text.lines()
        .filter_map(|l| l.split('#').next().map(str::trim).filter(|l| !l.is_empty()))
        .flat_map(|l| l.split(',').map(str::trim).map(str::to_string).collect::<Vec<_>>())
        .filter_map(|k| {
            let bytes: [u8; 32] = B64.decode(k).ok()?.try_into().ok()?;
            VerifyingKey::from_bytes(&bytes).ok()
        })
        .collect()
}

/// Keys this process accepts update signatures from. `KINOTEKA_UPDATE_PUBKEY`
/// adds keys at runtime for people who build and sign their own releases.
pub fn trusted_keys() -> Vec<VerifyingKey> {
    let mut keys = parse_keys(BUILTIN_KEYS);
    if let Ok(extra) = std::env::var("KINOTEKA_UPDATE_PUBKEY") {
        keys.extend(parse_keys(&extra));
    }
    keys
}

/// Returns (private seed, public key), both base64.
pub fn keygen() -> Result<(String, String)> {
    let seed: [u8; 32] = crate::util::random_bytes().context("reading random bytes")?;
    let key = SigningKey::from_bytes(&seed);
    Ok((B64.encode(seed), B64.encode(key.verifying_key().to_bytes())))
}

fn signing_key(private_b64: &str) -> Result<SigningKey> {
    let seed: [u8; 32] = B64
        .decode(private_b64.trim())
        .context("the signing key is not valid base64")?
        .try_into()
        .map_err(|_| anyhow!("the signing key must be 32 bytes"))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Builds a signed update bundle from a compiled binary.
pub fn pack(binary: &Path, version: &str, target: &str, private_b64: &str, notes: Option<String>, out: &Path) -> Result<Manifest> {
    let key = signing_key(private_b64)?;
    let bytes = std::fs::read(binary).with_context(|| format!("reading {}", binary.display()))?;
    let manifest = Manifest {
        format: FORMAT.into(),
        product: "kinoteka".into(),
        version: version.trim_start_matches('v').to_string(),
        target: target.to_string(),
        sha256: sha256_hex(&bytes),
        size: bytes.len() as u64,
        notes,
        built_at: Some(now()),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    let sig = key.sign(&[DOMAIN, &manifest_bytes].concat());
    let sig_text = format!("{}\n", B64.encode(sig.to_bytes()));

    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::default()));
    let mut add = |name: &str, data: &[u8], mode: u32| -> Result<()> {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_mtime(now() as u64);
        h.set_cksum();
        tar.append_data(&mut h, name, data)?;
        Ok(())
    };
    add("manifest.json", &manifest_bytes, 0o644)?;
    add("manifest.sig", sig_text.as_bytes(), 0o644)?;
    add("kinoteka", &bytes, 0o755)?;
    tar.into_inner()?.finish()?.flush()?;
    Ok(manifest)
}

#[derive(Debug)]
pub struct Bundle {
    pub manifest: Manifest,
    pub binary: Vec<u8>,
}

fn read_capped(r: &mut impl Read, cap: u64, what: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.take(cap + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        bail!("{what} is larger than allowed");
    }
    Ok(buf)
}

/// Opens an update bundle and verifies it. The order matters: the manifest is
/// not even parsed until a trusted key has signed its exact bytes.
pub fn open_bundle(bytes: &[u8], keys: &[VerifyingKey]) -> Result<Bundle> {
    if keys.is_empty() {
        bail!("this build has no release key, so it cannot verify updates");
    }
    let gz = flate2::read::GzDecoder::new(bytes).take(MAX_BINARY + 16 * 1024 * 1024);
    let mut archive = tar::Archive::new(gz);
    let (mut manifest_bytes, mut sig_text, mut binary) = (None, None, None);
    for entry in archive.entries().context("this is not an update bundle")? {
        let mut entry = entry.context("the update bundle is damaged")?;
        let name = entry.path()?.to_string_lossy().trim_start_matches("./").to_string();
        match name.as_str() {
            "manifest.json" if manifest_bytes.is_none() => manifest_bytes = Some(read_capped(&mut entry, 256 * 1024, "manifest")?),
            "manifest.sig" if sig_text.is_none() => sig_text = Some(read_capped(&mut entry, 16 * 1024, "signature")?),
            "kinoteka" if binary.is_none() => binary = Some(read_capped(&mut entry, MAX_BINARY, "binary")?),
            other => bail!("unexpected entry \"{other}\" in the update bundle"),
        }
    }
    let manifest_bytes = manifest_bytes.ok_or_else(|| anyhow!("the bundle has no manifest"))?;
    let sig_text = sig_text.ok_or_else(|| anyhow!("the bundle is not signed"))?;
    let binary = binary.ok_or_else(|| anyhow!("the bundle has no binary"))?;

    let message = [DOMAIN, &manifest_bytes].concat();
    let signed = String::from_utf8_lossy(&sig_text).lines().any(|line| {
        let Ok(raw) = B64.decode(line.trim()) else { return false };
        let Ok(sig) = Signature::from_slice(&raw) else { return false };
        keys.iter().any(|k| k.verify_strict(&message, &sig).is_ok())
    });
    if !signed {
        bail!("the update's signature does not match any trusted release key");
    }

    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).context("the signed manifest is malformed")?;
    if manifest.format != FORMAT || manifest.product != "kinoteka" {
        bail!("this bundle is for a different product or format");
    }
    if manifest.size != binary.len() as u64 || !manifest.sha256.eq_ignore_ascii_case(&sha256_hex(&binary)) {
        bail!("the binary does not match its signed manifest");
    }
    Ok(Bundle { manifest, binary })
}

/// Refuses bundles for another platform and anything that is not newer.
pub fn check_applicable(manifest: &Manifest, current: &str) -> Result<()> {
    if manifest.target != current_target() {
        bail!("this update is for {}, but the server runs on {}", manifest.target, current_target());
    }
    if version_cmp(&manifest.version, current) != std::cmp::Ordering::Greater {
        bail!("version {} is not newer than the installed {current}", manifest.version);
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateState {
    pub checked_at: Option<i64>,
    pub latest: Option<String>,
    pub available: bool,
    pub notes: Option<String>,
    pub page: Option<String>,
    #[serde(skip)]
    pub asset_url: Option<String>,
    pub error: Option<String>,
    /// Version that was installed and is waiting for (or doing) the restart.
    pub installed: Option<String>,
}

/// What GitHub says the newest release is.
struct Latest {
    version: String,
    notes: Option<String>,
    page: Option<String>,
    asset_url: Option<String>,
}

pub struct Updater {
    cfg: Config,
    db: Arc<Db>,
    /// Captured at start: after the swap `/proc/self/exe` no longer names it.
    pub exe: PathBuf,
    state: Mutex<UpdateState>,
}

impl Updater {
    pub fn new(cfg: Config, db: Arc<Db>) -> Updater {
        let exe = std::env::current_exe().and_then(|exe| crate::os::real_path(&exe)).unwrap_or_else(|_| PathBuf::from("kinoteka"));
        Updater { cfg, db, exe, state: Mutex::new(UpdateState::default()) }
    }

    pub fn repo(&self) -> String {
        self.db.setting_or("update.repo", DEFAULT_UPDATE_REPO)
    }

    /// Why this installation cannot replace its own binary, if it cannot.
    pub fn self_update_blocker(&self) -> Option<String> {
        if !self.cfg.self_update {
            return Some("self-update is turned off for this installation (container or package-managed)".into());
        }
        if trusted_keys().is_empty() {
            return Some("this build carries no release key".into());
        }
        let dir = self.exe.parent()?;
        let probe = dir.join(format!(".kinoteka-write-test-{}", std::process::id()));
        match std::fs::write(&probe, b"") {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                None
            }
            Err(_) => Some(format!("the server may not write to {}", dir.display())),
        }
    }

    pub fn status(&self) -> Value {
        let state = self.state.lock().unwrap().clone();
        let blocker = self.self_update_blocker();
        json!({
            "current": VERSION,
            "target": current_target(),
            "repo": self.repo(),
            "offline": self.cfg.offline,
            "trusted_keys": trusted_keys().len(),
            "can_self_update": blocker.is_none(),
            "blocker": blocker,
            "auto_check": self.db.setting_bool("update.auto_check", false),
            "state": state,
        })
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(600)).build()
    }

    /// Asks GitHub for the latest release. This (and the download that may
    /// follow) is the only place the server contacts GitHub.
    pub fn check(&self) -> Result<UpdateState> {
        let result = self.check_inner();
        let mut state = self.state.lock().unwrap();
        state.checked_at = Some(now());
        match result {
            Ok(latest) => {
                state.available = version_cmp(&latest.version, VERSION) == std::cmp::Ordering::Greater;
                state.latest = Some(latest.version);
                state.notes = latest.notes;
                state.page = latest.page;
                state.asset_url = latest.asset_url;
                state.error = None;
            }
            Err(e) => state.error = Some(format!("{e:#}")),
        }
        Ok(state.clone())
    }

    fn check_inner(&self) -> Result<Latest> {
        if self.cfg.offline {
            bail!("the server runs in offline mode; upload an update file instead");
        }
        let repo = self.repo();
        if repo.is_empty() || !repo.contains('/') || repo.contains(|c: char| c.is_whitespace() || c == '?' || c == '#') {
            bail!("no GitHub repository is configured for updates");
        }
        let url = format!("{}/repos/{repo}/releases/latest", self.cfg.github_api.trim_end_matches('/'));
        let res =
            self.agent().get(&url).set("User-Agent", &format!("kinoteka/{VERSION}")).set("Accept", "application/vnd.github+json").call();
        let release: Value = match res {
            Ok(r) => r.into_json().context("GitHub sent an unreadable answer")?,
            Err(ureq::Error::Status(404, _)) => bail!("{repo} has no published release yet"),
            Err(e) => bail!("could not reach GitHub: {e}"),
        };
        let tag = release["tag_name"].as_str().ok_or_else(|| anyhow!("the release has no tag"))?;
        let wanted = format!("kinoteka-{}.tar.gz", current_target());
        let asset_url = release["assets"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(wanted.as_str())))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(str::to_string);
        Ok(Latest {
            version: tag.trim_start_matches('v').to_string(),
            notes: release["body"].as_str().map(str::to_string).filter(|s| !s.trim().is_empty()),
            page: release["html_url"].as_str().map(str::to_string),
            asset_url,
        })
    }

    /// Downloads the bundle found by the last check and installs it.
    pub fn apply_latest(&self) -> Result<Manifest> {
        if self.cfg.offline {
            bail!("the server runs in offline mode; upload an update file instead");
        }
        let url = match self.state.lock().unwrap().asset_url.clone() {
            Some(u) => u,
            None => self.check()?.asset_url.ok_or_else(|| anyhow!("the latest release has no build for {}", current_target()))?,
        };
        let res =
            self.agent().get(&url).set("User-Agent", &format!("kinoteka/{VERSION}")).call().map_err(|e| anyhow!("download failed: {e}"))?;
        let bytes = read_capped(&mut res.into_reader(), MAX_BINARY, "the download")?;
        self.apply_bundle(&bytes)
    }

    /// Verifies and installs a bundle; the caller restarts the process.
    pub fn apply_bundle(&self, bytes: &[u8]) -> Result<Manifest> {
        let bundle = open_bundle(bytes, &trusted_keys())?;
        check_applicable(&bundle.manifest, VERSION)?;
        if let Some(why) = self.self_update_blocker() {
            bail!("the update is genuine, but cannot be installed here: {why}");
        }
        install(&self.exe, &bundle)?;
        self.state.lock().unwrap().installed = Some(bundle.manifest.version.clone());
        tracing::info!("installed version {}; restarting", bundle.manifest.version);
        Ok(bundle.manifest)
    }
}

/// The two names beside the program that an update uses: the new program's while it is tried, and the one the
/// old program is kept under. On Windows both end as a program's name must, to be one.
fn beside(exe: &Path) -> Result<(PathBuf, PathBuf)> {
    let dir = exe.parent().ok_or_else(|| anyhow!("cannot locate the installed binary"))?;
    let name = exe.file_name().ok_or_else(|| anyhow!("cannot locate the installed binary"))?.to_string_lossy().into_owned();
    let lower = name.to_ascii_lowercase();
    Ok(match lower.strip_suffix(".exe") {
        Some(_) if cfg!(windows) => {
            let stem = &name[..name.len() - 4];
            (dir.join(format!("{stem}.new.exe")), dir.join(format!("{stem}.old.exe")))
        }
        _ => (dir.join(format!(".{name}.new")), dir.join(format!("{name}.old"))),
    })
}

/// Puts the new program where the running one is, and keeps that one as `backup`.
fn swap(exe: &Path, staged: &Path, backup: &Path) -> Result<()> {
    let _ = std::fs::remove_file(backup);
    #[cfg(unix)]
    {
        if std::fs::hard_link(exe, backup).is_err() {
            let _ = std::fs::copy(exe, backup);
        }
        std::fs::rename(staged, exe).context("replacing the binary")?;
    }
    // Windows lets nobody write over a program that is running, or take it away. It does let it be given another
    // name: the running one steps aside under the name it is kept by, and the new one takes its place.
    #[cfg(windows)]
    {
        std::fs::rename(exe, backup).context("moving the running program aside")?;
        if let Err(e) = std::fs::rename(staged, exe) {
            // Back where it was: the server must find itself at its next start.
            let _ = std::fs::rename(backup, exe);
            return Err(e).context("putting the new program in its place");
        }
    }
    Ok(())
}

/// Swaps the running binary for the verified one, keeping the old as `.old`.
pub fn install(exe: &Path, bundle: &Bundle) -> Result<()> {
    let dir = exe.parent().ok_or_else(|| anyhow!("cannot locate the installed binary"))?;
    let (staged, backup) = beside(exe)?;
    {
        let mut f = std::fs::File::create(&staged).with_context(|| format!("writing to {}", dir.display()))?;
        f.write_all(&bundle.binary)?;
        crate::os::make_runnable(&f)?;
        f.sync_all()?;
    }
    // The bytes are signed, so running them is safe; make sure they also work
    // on this machine before giving up the binary that does.
    let smoke = crate::scan::probe::run_with_timeout(std::process::Command::new(&staged).arg("--version"), Duration::from_secs(15));
    let works =
        matches!(&smoke, Ok(out) if out.status.success() && String::from_utf8_lossy(&out.stdout).contains(&bundle.manifest.version));
    if !works {
        let _ = std::fs::remove_file(&staged);
        bail!("the new version does not start on this machine; keeping the current one");
    }
    swap(exe, &staged, &backup)?;
    // The copy that Windows starts at sign-in, where the server was installed: the new program, marked as that one is.
    #[cfg(windows)]
    crate::install::renew_starter(dir, &bundle.binary);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys_of(public_b64: &str) -> Vec<VerifyingKey> {
        parse_keys(public_b64)
    }

    #[test]
    fn pack_and_verify_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("kinoteka");
        std::fs::write(&bin, b"#!/bin/sh\necho kinoteka 9.9.9\n").unwrap();
        let (private, public) = keygen().unwrap();
        let out = tmp.path().join("bundle.tar.gz");
        let manifest = pack(&bin, "v9.9.9", &current_target(), &private, Some("notes".into()), &out).unwrap();
        assert_eq!(manifest.version, "9.9.9");

        let bytes = std::fs::read(&out).unwrap();
        let bundle = open_bundle(&bytes, &keys_of(&public)).unwrap();
        assert_eq!(bundle.manifest, manifest);
        assert_eq!(bundle.binary, std::fs::read(&bin).unwrap());
        check_applicable(&bundle.manifest, "0.1.0").unwrap();
        assert!(check_applicable(&bundle.manifest, "9.9.9").is_err(), "same version must be refused");
        assert!(check_applicable(&bundle.manifest, "10.0.0").is_err(), "downgrades must be refused");

        // A different key must not verify it, and neither must no key at all.
        let (_, other_public) = keygen().unwrap();
        assert!(open_bundle(&bytes, &keys_of(&other_public)).is_err());
        assert!(open_bundle(&bytes, &[]).is_err());
    }

    /// Rebuilds a bundle with one entry replaced, keeping the old signature.
    fn tamper(bytes: &[u8], replace: &str, with: &[u8]) -> Vec<u8> {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
        let mut out = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            if name == replace {
                data = with.to_vec();
            }
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            out.append_data(&mut h, &name, &data[..]).unwrap();
        }
        out.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn tampering_is_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("kinoteka");
        std::fs::write(&bin, b"original binary").unwrap();
        let (private, public) = keygen().unwrap();
        let out = tmp.path().join("bundle.tar.gz");
        let manifest = pack(&bin, "1.2.3", &current_target(), &private, None, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let keys = keys_of(&public);

        // Swapped binary under the genuine manifest and signature.
        let evil = tamper(&bytes, "kinoteka", b"malicious binary");
        assert!(open_bundle(&evil, &keys).unwrap_err().to_string().contains("does not match"));

        // Edited manifest (claims a higher version) under the genuine signature.
        let mut forged = manifest.clone();
        forged.version = "99.0.0".into();
        let evil = tamper(&bytes, "manifest.json", &serde_json::to_vec_pretty(&forged).unwrap());
        assert!(open_bundle(&evil, &keys).unwrap_err().to_string().contains("signature"));

        // Garbage and truncation.
        assert!(open_bundle(b"not a tarball", &keys).is_err());
        assert!(open_bundle(&bytes[..bytes.len() / 2], &keys).is_err());
    }

    #[test]
    fn the_names_an_update_uses_beside_the_program() {
        let names = |exe: &str| {
            let (staged, backup) = beside(Path::new(exe)).unwrap();
            (staged.file_name().unwrap().to_string_lossy().into_owned(), backup.file_name().unwrap().to_string_lossy().into_owned())
        };
        #[cfg(unix)]
        assert_eq!(names("/opt/kinoteka/kinoteka"), (".kinoteka.new".to_string(), "kinoteka.old".to_string()));
        // On Windows each is a program by its name, as the one it stands beside.
        #[cfg(windows)]
        {
            assert_eq!(names(r"C:\Programs\Kinoteka\kinoteka.exe"), ("kinoteka.new.exe".to_string(), "kinoteka.old.exe".to_string()));
            assert_eq!(names(r"C:\Programs\Kinoteka\Kinoteka.EXE"), ("Kinoteka.new.exe".to_string(), "Kinoteka.old.exe".to_string()));
        }
        assert!(beside(Path::new("")).is_err());
    }

    #[test]
    fn the_new_program_takes_the_place_of_the_old_which_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join(if cfg!(windows) { "kinoteka.exe" } else { "kinoteka" });
        let (staged, backup) = beside(&exe).unwrap();
        std::fs::write(&exe, b"the old program").unwrap();
        std::fs::write(&staged, b"the new program").unwrap();
        swap(&exe, &staged, &backup).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"the new program");
        assert_eq!(std::fs::read(&backup).unwrap(), b"the old program");
        assert!(!staged.exists());
        // The next update keeps the one before it, and that one only.
        std::fs::write(&staged, b"a newer one still").unwrap();
        swap(&exe, &staged, &backup).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"a newer one still");
        assert_eq!(std::fs::read(&backup).unwrap(), b"the new program");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    /// On Windows the program an update replaces is running, and Windows lets nobody write over such a file. A
    /// copy of a program of Windows' own stands in for the server here: it is swapped for another while it runs.
    #[cfg(windows)]
    #[test]
    fn a_running_program_is_moved_aside_for_the_new_one() {
        use std::process::{Command, Stdio};
        let tmp = tempfile::tempdir().unwrap();
        let cmd = PathBuf::from(std::env::var("SystemRoot").expect("where Windows is")).join("System32").join("cmd.exe");
        let exe = tmp.path().join("kinoteka.exe");
        std::fs::copy(&cmd, &exe).unwrap();
        let mut running = Command::new(&exe)
            .args(["/c", "for /L %i in (1,1,2000000000) do @rem"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the copy starts");
        std::thread::sleep(Duration::from_millis(500));
        assert!(running.try_wait().unwrap().is_none(), "the stand-in ended by itself");
        let (staged, backup) = beside(&exe).unwrap();
        std::fs::write(&staged, b"the new program").unwrap();
        swap(&exe, &staged, &backup).expect("the swap, while the old program runs");
        assert_eq!(std::fs::read(&exe).unwrap(), b"the new program");
        assert_eq!(std::fs::read(&backup).unwrap(), std::fs::read(&cmd).unwrap());
        assert!(!staged.exists());
        assert!(running.try_wait().unwrap().is_none(), "the old program did not run on");
        let _ = running.kill();
        let _ = running.wait();
    }

    #[test]
    fn key_file_format() {
        let (_, public) = keygen().unwrap();
        let text = format!("# release keys\n\n{public}   # main key\nnot-base64!!\n");
        assert_eq!(parse_keys(&text).len(), 1);
        assert!(parse_keys("# nothing here\n").is_empty());
    }
}
