//! Small helpers shared across modules.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Random bytes from the OS, hex encoded. Used for session ids.
pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).is_err() {
        // Extremely unlikely; fall back to something unique enough for an id.
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        return sha256_hex(format!("{t}-{}", std::process::id()).as_bytes())[..n * 2].to_string();
    }
    hex(&buf)
}

pub fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut buf = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf)
}

/// Text in Unicode's composed form (NFC). Names made on a Mac arrive taken
/// apart: "й" as "и" and a separate breve, "ё" as "е" and two dots. Left like
/// that, typing "й" would not find them, and neither would TMDB.
pub fn nfc(text: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned()
}

/// Lower-case text as searching and ordering see it: "ё" is "е", and Latin
/// letters lose their accents ("Amélie" is found by "amelie" and stands with
/// the other titles in A, not after Z). `for_order` also puts the Cyrillic
/// letters Unicode keeps apart from the rest ("і", "ї", "є", "ґ", "ў") where
/// their alphabets have them, near enough.
fn fold(lower: &str, for_order: bool) -> String {
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        match c {
            'ё' => out.push('е'),
            'є' if for_order => out.push('е'),
            'і' | 'ї' if for_order => out.push('и'),
            'ґ' if for_order => out.push('г'),
            'ў' if for_order => out.push('у'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ø' => out.push('o'),
            'ł' => out.push('l'),
            'đ' | 'ð' => out.push('d'),
            'ı' => out.push('i'),
            // What is left of a letter that lower-casing took apart.
            '\u{0300}'..='\u{036F}' => {}
            '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}' => {
                let apart = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
                out.extend(apart.normalize(c.encode_utf8(&mut [0; 4])).chars().filter(|m| !('\u{0300}'..='\u{036F}').contains(m)));
            }
            _ => out.push(c),
        }
    }
    out
}

/// Lower-cased title with a leading article removed, for alphabetical order.
pub fn sort_key(title: &str) -> String {
    let lower = nfc(title.trim()).to_lowercase();
    let trimmed = lower.trim_start_matches(|c: char| !c.is_alphanumeric());
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = trimmed.strip_prefix(article) {
            if !rest.trim().is_empty() {
                return fold(rest.trim(), true);
            }
        }
    }
    fold(trimmed, true)
}

/// A sort key made by an earlier version, brought to today's rules. The
/// article is already gone from it, and must not be looked for again.
pub fn sort_key_again(key: &str) -> String {
    fold(&nfc(key).to_lowercase(), true)
}

/// Case-folded text used for substring search (SQLite only folds ASCII).
pub fn search_key(parts: &[Option<&str>]) -> String {
    parts.iter().flatten().map(|p| fold(&nfc(p).to_lowercase(), false)).collect::<Vec<_>>().join(" ")
}

/// Letters and digits only, lower-cased; used to compare titles loosely.
pub fn norm_title(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Today's date in UTC as `YYYY-MM-DD`, the way TMDB writes release dates.
pub fn today() -> String {
    day_of(now())
}

/// The date `days` days before today, as [`today`] writes it.
pub fn today_minus_days(days: i64) -> String {
    day_of(now() - days * 86_400)
}

/// The UTC date of a moment (epoch seconds) as `YYYY-MM-DD`.
pub fn day_of(secs: i64) -> String {
    let days = secs.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A moment as HTTP and SSDP write it: `Mon, 14 Dec 2026 10:00:00 GMT`.
pub fn http_date(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let day = day_of(secs);
    let (y, m, d) = (&day[..4], day[5..7].parse::<usize>().unwrap_or(1), &day[8..10]);
    // The first of January 1970 was a Thursday.
    let weekday = DAYS[(secs.div_euclid(86_400) + 4).rem_euclid(7) as usize];
    let t = secs.rem_euclid(86_400);
    format!("{weekday}, {d} {} {y} {:02}:{:02}:{:02} GMT", MONTHS[(m - 1).min(11)], t / 3600, t / 60 % 60, t % 60)
}

/// Parses `YYYY:MM:DD HH:MM:SS` (EXIF) and ISO 8601 timestamps into epoch
/// seconds. Timestamps without a zone are taken as written (wall-clock time).
pub fn parse_datetime(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    let b = s.as_bytes();
    if b.len() < 10 {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> { s.get(from..to)?.parse::<i64>().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || y < 1900 {
        return None;
    }
    let mut secs = days_from_civil(y, mo, d) * 86400;
    if b.len() >= 19 {
        if let (Some(h), Some(mi), Some(se)) = (num(11, 13), num(14, 16), num(17, 19)) {
            secs += h * 3600 + mi * 60 + se;
        }
        // Optional zone offset such as +03:00 after the time (and fraction).
        let rest = &s[19..];
        if let Some(pos) = rest.rfind(['+', '-']) {
            let z = &rest[pos..];
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 4 {
                if let (Ok(h), Ok(m)) = (digits[0..2].parse::<i64>(), digits[2..4].parse::<i64>()) {
                    secs -= sign * (h * 3600 + m * 60);
                }
            }
        }
    }
    Some(secs)
}

/// Compares dotted numeric versions ("0.10.2" > "0.9"). A leading `v` is ignored.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parse =
        |v: &str| -> Vec<u64> { v.trim().trim_start_matches('v').split(['.', '-', '+']).map(|p| p.parse::<u64>().unwrap_or(0)).collect() };
    let (mut x, mut y) = (parse(a), parse(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x.cmp(&y)
}

/// Why an outgoing request failed — without its URL, which may carry an API key.
pub fn net_reason(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("the other side answered with status {code}"),
        ureq::Error::Transport(t) => match t.message() {
            Some(m) => format!("{}: {m}", t.kind()),
            None => t.kind().to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keys_drop_articles() {
        assert_eq!(sort_key("The Matrix"), "matrix");
        assert_eq!(sort_key("A Quiet Place"), "quiet place");
        assert_eq!(sort_key("An Education"), "education");
        assert_eq!(sort_key("Amélie"), "amelie");
        assert_eq!(sort_key("Брат 2"), "брат 2");
        assert_eq!(sort_key("The"), "the");
    }

    #[test]
    fn keys_for_names_that_are_not_english() {
        // "Ё" stands with "Е", not after "Я" where Unicode has it; the same for the letters of Ukrainian and Belarusian.
        let mut titles = vec!["Яма", "Ёлки", "Жара", "Елена", "Їжак", "Іван Васильевич", "Йога", "Ґудзик", "Гараж"];
        titles.sort_by_key(|t| sort_key(t));
        assert_eq!(titles, vec!["Гараж", "Ґудзик", "Елена", "Ёлки", "Жара", "Іван Васильевич", "Їжак", "Йога", "Яма"]);
        let mut latin = vec!["Zebra", "Élan", "Über", "Amélie", "Øresund", "Łódź"];
        latin.sort_by_key(|t| sort_key(t));
        assert_eq!(latin, vec!["Amélie", "Élan", "Łódź", "Øresund", "Über", "Zebra"]);
        assert_eq!(sort_key_again("ёлки"), "елки");
        assert_eq!(sort_key_again("an education"), "an education");

        // A name taken apart the way macOS stores it is the same name.
        let apart = "Те\u{0308}мныи\u{0306} рыцарь";
        assert_ne!(apart, "Тёмный рыцарь");
        assert_eq!(nfc(apart), "Тёмный рыцарь");
        assert_eq!(search_key(&[Some(apart)]), "темный рыцарь");
        assert_eq!(search_key(&[Some("ТЁМНЫЙ рыцарь"), Some("The Dark Knight")]), "темный рыцарь the dark knight");
        assert_eq!(search_key(&[Some("Amélie"), None]), "amelie");
        assert_eq!(search_key(&[Some("Straße İstanbul")]), "strasse istanbul");
        // "й" is a letter of its own and stays one.
        assert_eq!(search_key(&[Some("Зелёный Йод")]), "зеленый йод");
    }

    #[test]
    fn datetimes() {
        assert_eq!(parse_datetime("1970:01:01 00:00:00"), Some(0));
        assert_eq!(parse_datetime("2024:05:17 14:03:22"), Some(1715954602));
        assert_eq!(parse_datetime("2024-05-17T14:03:22.000000Z"), Some(1715954602));
        assert_eq!(parse_datetime("2024-05-17T14:03:22+03:00"), Some(1715954602 - 3 * 3600));
        assert_eq!(parse_datetime("2024-05-17"), Some(1715904000));
        assert_eq!(parse_datetime("garbage"), None);
    }

    #[test]
    fn versions() {
        use std::cmp::Ordering::*;
        assert_eq!(version_cmp("0.10.2", "0.9"), Greater);
        assert_eq!(version_cmp("v1.0.0", "1.0"), Equal);
        assert_eq!(version_cmp("0.1.0", "0.1.1"), Less);
    }
}

/// Percent-encodes a value for a query string.
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The name of the user the server runs as, for messages ("kinoteka", or "user 1000" when it has no name here).
pub fn whoami() -> String {
    // SAFETY: no arguments, no failure mode.
    let uid = unsafe { libc::geteuid() };
    user_name(uid, &std::fs::read_to_string("/etc/passwd").unwrap_or_default())
}

pub fn user_name(uid: u32, passwd: &str) -> String {
    passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.len() > 2 && f[2].parse() == Ok(uid))
        .map(|f| f[0].to_string())
        .unwrap_or_else(|| format!("user {uid}"))
}

/// Docker and Podman both leave a marker; a container only sees what was mounted into it.
/// The size of the disk that holds `path`, and the bytes this server can still write on it, where the system tells.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a C string that outlives the call, and `stat` is a statvfs the call may write to.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        stat
    };
    let block = stat.f_frsize as u64;
    Some(((stat.f_blocks as u64).saturating_mul(block), (stat.f_bavail as u64).saturating_mul(block)))
}

/// Bytes this server can still write on the disk that holds `path`, where the system tells.
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a C string that outlives the call, and `stat` is a statvfs the call may write to.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        stat
    };
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

pub fn in_container() -> bool {
    Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() || std::env::var_os("container").is_some()
}

/// A value quoted for a shell command that someone will copy.
pub fn sh_quote(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-')) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Why a folder cannot be used as a library folder, with what to do about it.
/// `None` when the server can list it.
pub fn folder_problem(path: &Path) -> Option<String> {
    use std::io::ErrorKind;
    let shown = path.display();
    let e = match std::fs::read_dir(path) {
        Ok(_) => return None,
        Err(e) => e,
    };
    let container = if in_container() { " The server runs in a container and only sees folders that were mounted into it." } else { "" };
    Some(match e.kind() {
        ErrorKind::NotFound => format!("\"{shown}\" does not exist on the server.{container}"),
        ErrorKind::PermissionDenied => {
            let who = whoami();
            let named = who.trim_start_matches("user ");
            // The folder that stops us: the deepest one we can still look at.
            let wall = path.ancestors().find(|a| std::fs::metadata(a).is_ok()).unwrap_or(Path::new("/"));
            let (wall_q, path_q) = (sh_quote(&wall.to_string_lossy()), sh_quote(&path.to_string_lossy()));
            let how = if wall == path {
                format!("sudo setfacl -R -m u:{named}:rX {path_q}")
            } else {
                // Passing through a folder needs no more than "x" on it; only the media itself is opened up for reading.
                format!("sudo setfacl -m u:{named}:x {wall_q} && sudo setfacl -R -m u:{named}:rX {path_q}")
            };
            format!("The server runs as {who}, who is not allowed into \"{}\". To let it in: {how}", wall.display())
        }
        _ if path.is_file() => format!("\"{shown}\" is a file, not a folder."),
        _ => format!("\"{shown}\" cannot be opened ({e}).{container}"),
    })
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn http_dates() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(1_797_243_600), "Mon, 14 Dec 2026 10:20:00 GMT");
        assert_eq!(http_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    }

    #[test]
    fn shell_values() {
        assert_eq!(sh_quote("/srv/media/Movies"), "/srv/media/Movies");
        assert_eq!(sh_quote("/srv/Home videos"), "'/srv/Home videos'");
        assert_eq!(sh_quote("/srv/it's $HOME"), "'/srv/it'\\''s $HOME'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn query_values() {
        assert_eq!(url_encode("/srv/media/Home videos"), "/srv/media/Home%20videos");
        assert_eq!(url_encode("/mnt/фото & co?"), "/mnt/%D1%84%D0%BE%D1%82%D0%BE%20%26%20co%3F");
    }

    #[test]
    fn names_for_user_ids() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\nkinoteka:x:996:995::/var/lib/kinoteka:/usr/sbin/nologin\n";
        assert_eq!(user_name(996, passwd), "kinoteka");
        assert_eq!(user_name(1000, passwd), "user 1000");
        assert_eq!(user_name(1000, ""), "user 1000");
    }

    #[test]
    fn why_a_folder_cannot_be_used() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(folder_problem(tmp.path()), None);
        assert!(folder_problem(&tmp.path().join("missing")).unwrap().contains("does not exist"));
        let file = tmp.path().join("film.mkv");
        std::fs::write(&file, b"x").unwrap();
        assert!(folder_problem(&file).unwrap().contains("is a file"), "{:?}", folder_problem(&file));
    }
}

/// The computer's memory in megabytes, or as much of it as this process is allowed (a container's limit), where
/// Linux says; `None` elsewhere.
pub fn memory_mb() -> Option<u64> {
    let total = std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb / 1024)?;
    // cgroup v2, then v1: "max" (or a huge number) where there is no limit.
    let limit = ["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok())
        .map(|bytes| bytes / (1024 * 1024));
    Some(limit.map_or(total, |l| l.min(total)))
}

/// How many pictures may be decoded at once, each in its own ffmpeg or in memory here, on a computer with this much
/// memory and these cores: a small board would run out of memory before it ran out of cores.
pub fn decoders_at_once(memory_mb: Option<u64>, cores: usize) -> usize {
    match memory_mb {
        Some(mb) if mb < 1024 => 1,
        Some(mb) if mb < 2048 => 2.min(cores.max(1)),
        _ => cores.clamp(2, 6),
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn a_small_board_decodes_one_picture_at_a_time() {
        assert_eq!(decoders_at_once(Some(416), 4), 1); // a Raspberry Pi Zero 2 W, what the system leaves of 512 MB
        assert_eq!(decoders_at_once(Some(1800), 4), 2);
        assert_eq!(decoders_at_once(Some(16000), 8), 6);
        assert_eq!(decoders_at_once(None, 1), 2);
        assert!(memory_mb().is_some_and(|mb| mb > 0));
    }
}
