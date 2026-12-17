//! What the server asks of the system it runs on, said once for Unix and once for Windows: stopping and pausing the
//! programs it starts, what they cost in CPU, and the machine's disks, memory, names and clock. The rest of the
//! server calls these and does not ask which system answers; both halves offer the same functions.
//!
//! | | Unix | Windows |
//! |---|---|---|
//! | `kill` | SIGKILL | TerminateProcess |
//! | `ask_to_stop` | SIGTERM: the program ends in its own time | the same as `kill`: a program without a window has no gentler way |
//! | `pause`, `resume` | SIGSTOP, SIGCONT | NtSuspendProcess, NtResumeProcess |
//! | `end_with_us` | nothing: each program asks the kernel itself (PR_SET_PDEATHSIG) | one job object for the server and all it starts |
//! | `random` | `/dev/urandom` | BCryptGenRandom, the system's own generator |
//! | `real_path` | `realpath` | the same, without the `\\?\` Windows puts in front (`C:\Films`, `\\nas\video`) |
//! | `drives` | none: everything hangs under `/` | the letters there are (`C:`, `D:`) |
//! | `routes` | not asked: `access` reads `/proc/net` itself | GetAdaptersAddresses: the gateways and the networks an adapter is on |
//!
//! **A path as text** (`path_text`, which `util::path_str` is) has "/" between its parts on both systems:
//! `C:/Films/Alien (1979)/Alien.mkv`, `//nas/video/Alien.mkv`. Windows and every program it runs take a path so, and
//! the library keeps, compares and shows paths as text, cutting them at "/". So: a path becomes text only through
//! `path_text`, and a real path is asked for only through `real_path` (never `std::fs::canonicalize`, whose
//! `\\?\C:\…` on Windows takes no "/" and is taken by few programs).

#[cfg(unix)]
#[path = "unix.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

pub use imp::*;

/// A path as text, the one way it is kept, compared and shown: with "/" between its parts, on Windows too.
pub fn path_text(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        windows_text(&text)
    } else {
        text.into_owned()
    }
}

/// A Windows path as every program writes it: `C:\Films` for `\\?\C:\Films`, `\\nas\video` for
/// `\\?\UNC\nas\video`. `None` for what stays as it is: a path without `\\?\`, or one that only `\\?\` can say
/// (a volume without a letter).
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_plain(text: &str) -> Option<String> {
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{share}"));
    }
    let rest = text.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| rest.to_string())
}

/// `path_text` for a Windows path: plain, and "/" for every "\".
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_text(text: &str) -> String {
    match windows_plain(text) {
        Some(plain) => plain.replace('\\', "/"),
        // What only `\\?\` can say is left alone: with "/" in it, it would name nothing.
        None if text.starts_with(r"\\?\") => text.to_string(),
        None => text.replace('\\', "/"),
    }
}

/// A moment by the machine's own clock: year, month, day, hour and minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_tells_of_itself() {
        // A day into 1970 is 1970 or 1969 on every clock there is.
        let then = local_time(86_400).expect("the local clock");
        assert!((1969..=1970).contains(&then.year) && (1..=12).contains(&then.month) && then.hour < 24 && then.minute < 60, "{then:?}");
        assert!(!user().is_empty());
        let here = std::env::current_dir().unwrap();
        let (total, free) = disk_space(&here).expect("the disk this is on");
        assert!(total > 0 && free <= total);
        assert_eq!(disk_of(&here), disk_of(&here.join(".")));
        assert_eq!(disk_space(std::path::Path::new("no/such/folder/anywhere")), None);
        assert!(memory_mb().is_some_and(|mb| mb > 16));
        assert!(own_memory().is_some_and(|bytes| bytes > 100_000));
        // The ways out of this network, where Windows is asked for them: each is an address of its own.
        #[cfg(windows)]
        {
            let (gateways, networks) = routes();
            assert!(gateways.iter().all(|g| !g.is_unspecified() && !g.is_loopback()), "{gateways:?}");
            assert!(networks.iter().all(|(_, length)| *length <= 128), "{networks:?}");
        }
    }

    #[test]
    fn a_windows_path_as_text_has_slashes_and_no_question_mark() {
        for (path, text) in [
            (r"C:\Films\Alien (1979)\Alien.mkv", "C:/Films/Alien (1979)/Alien.mkv"),
            (r"\\?\C:\Films\Alien.mkv", "C:/Films/Alien.mkv"),
            (r"\\?\UNC\nas\video\Alien.mkv", "//nas/video/Alien.mkv"),
            (r"\\nas\video", "//nas/video"),
            // What a folder from the library and a name joined to it make on Windows.
            (r"C:/Films\Alien\Alien.mkv", "C:/Films/Alien/Alien.mkv"),
            (r"C:\", "C:/"),
            (r"\\?\Volume{4c1b02c1-d990-11dc-99ae-806e6f6e6963}\Films", r"\\?\Volume{4c1b02c1-d990-11dc-99ae-806e6f6e6963}\Films"),
        ] {
            assert_eq!(windows_text(path), text, "{path}");
        }
        assert_eq!(windows_plain(r"\\?\C:\Films").as_deref(), Some(r"C:\Films"));
        assert_eq!(windows_plain(r"\\?\UNC\nas\video").as_deref(), Some(r"\\nas\video"));
        assert_eq!(windows_plain(r"C:\Films"), None);
    }

    #[test]
    fn a_real_path_is_one_the_library_can_keep() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("Films/Alien (1979)")).unwrap();
        std::fs::write(tmp.path().join("Films/Alien (1979)/Alien.mkv"), b"x").unwrap();
        let root = real_path(&tmp.path().join("Films")).unwrap();
        let text = path_text(&root);
        assert!(root.is_absolute() && !text.contains('\\') && !text.contains('?'), "{text}");
        // The same folder asked for in another way is the same text; a file under it is that text and its own parts.
        assert_eq!(path_text(&real_path(&tmp.path().join("Films/Alien (1979)/..")).unwrap()), text);
        let file = real_path(&root.join("Alien (1979)").join("Alien.mkv")).unwrap();
        assert_eq!(path_text(&file), format!("{text}/Alien (1979)/Alien.mkv"));
        // And the text opens the file again.
        assert_eq!(std::fs::read(format!("{text}/Alien (1979)/Alien.mkv")).unwrap(), b"x");
        assert!(real_path(&tmp.path().join("no such folder")).is_err());
        #[cfg(windows)]
        assert!(drives().iter().any(|d| text.starts_with(d.as_str())), "{text} is on none of {:?}", drives());
        #[cfg(unix)]
        assert!(drives().is_empty());
    }

    #[test]
    fn random_bytes_are_given_and_differ() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        random(&mut a).expect("random bytes");
        random(&mut b).expect("random bytes");
        assert!(a != b && a != [0u8; 32]);
        random(&mut []).expect("none asked for, none refused");
    }

    #[test]
    fn a_program_is_paused_measured_and_stopped() {
        let me = std::process::id();
        assert!(cpu_seconds(me).is_some_and(|s| s >= 0.0));
        // A program that would run for a minute: paused it gains no CPU, and killed it is gone at once.
        #[cfg(unix)]
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        #[cfg(windows)]
        let mut child =
            std::process::Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        pause(pid);
        resume(pid);
        assert!(cpu_seconds(pid).is_some());
        let started = std::time::Instant::now();
        kill(pid);
        let status = child.wait().unwrap();
        assert!(!status.success() && started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn what_a_program_cost_is_told_when_it_ends() {
        #[cfg(unix)]
        let (well, badly) = (std::process::Command::new("true").spawn().unwrap(), std::process::Command::new("false").spawn().unwrap());
        #[cfg(windows)]
        let (well, badly) = (
            std::process::Command::new("cmd").args(["/C", "exit 0"]).spawn().unwrap(),
            std::process::Command::new("cmd").args(["/C", "exit 3"]).spawn().unwrap(),
        );
        assert!(wait_for_cpu(well).is_some_and(|s| (0.0..5.0).contains(&s)));
        assert_eq!(wait_for_cpu(badly), None);
    }

    #[test]
    fn files_kept_private_and_made_runnable() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, b"secret").unwrap();
        keep_private(&key).unwrap();
        assert_eq!(std::fs::read(&key).unwrap(), b"secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
            assert!(!is_runnable(&key));
            make_runnable(&std::fs::File::open(&key).unwrap()).unwrap();
            assert!(is_runnable(&key));
        }
        assert_eq!(may_change(dir.path()), Ok(()));
        assert!(may_change(&dir.path().join("missing")).is_err());
    }
}
