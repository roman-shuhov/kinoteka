//! What the server asks of the system it runs on, said once for Unix and once for Windows: stopping and pausing the
//! programs it starts, what they cost in CPU, and the machine's disks, memory, names and clock. The rest of the
//! server calls these and does not ask which system answers; both halves offer the same functions.
//!
//! | | Unix | Windows |
//! |---|---|---|
//! | `start`, `start_std` | `spawn` | the same, in a job of its own, which whatever it starts joins |
//! | `kill` | SIGKILL | the program's job is ended (TerminateJobObject), or the program (TerminateProcess) |
//! | `ask_to_stop` | SIGTERM: the program ends in its own time | the same as `kill`: a program without a window has no gentler way |
//! | `pause`, `resume` | SIGSTOP, SIGCONT | NtSuspendProcess, NtResumeProcess, for every program in the job |
//! | `cpu_seconds`, `wait_for_cpu` | the program's own time | what the job has counted, its ended programs too |
//! | `end_with_us` | nothing: each program asks the kernel itself (PR_SET_PDEATHSIG) | one job object for the server and all it starts |
//! | `random` | `/dev/urandom` | BCryptGenRandom, the system's own generator |
//! | `real_path` | `realpath` | the same, without the `\\?\` Windows puts in front (`C:\Films`, `\\nas\video`) |
//! | `drives` | none: everything hangs under `/` | the letters there are (`C:`, `D:`) |
//! | `routes` | not asked: `access` reads `/proc/net` itself | GetAdaptersAddresses: the gateways and the networks an adapter is on |
//! | `print_into` | `dup2` onto what the program prints to | SetStdHandle, for both |
//! | `be_a_server`, `told_to_stop` | nothing; SIGTERM | an event named for the server is made; it, a closed console or a shutdown is waited for |
//! | `servers`, `stop_server` | not asked: systemd knows its service | the programs that run from a file and have such an event; the event is set, and the program waited for |
//! | `start_apart` | not asked | CreateProcessW with no console window and nothing handed on: how the server is started at sign-in |
//! | `at_sign_in`, `set_at_sign_in` | not asked: a unit says so | the user's `Run` key in the registry |
//!
//! **A program is started through `start`** (or `start_std`), never `spawn`, when it runs for long or is stopped,
//! paused or measured: on Windows a program is often a small starter in front of the real one (Chocolatey's and
//! Scoop's in front of ffmpeg, pip's in front of yt-dlp, `cmd` in front of a `.cmd` file), and only a program that
//! has its own job is one thing with what it started. A child that tokio holds is stopped with `stop`; one that is
//! run to its end under a time limit is run with `output`; and the folder a stopped program wrote into is taken
//! away with `remove_folder`, which allows for Windows holding a file a moment after its program has gone.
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

/// Stops a program that was started with `start`, and on Windows all it started. Not waited for here.
pub fn stop(child: &mut tokio::process::Child) {
    // While it has an id it has not been waited for, so the id is still its own.
    if let Some(pid) = child.id() {
        kill(pid);
    }
    let _ = child.start_kill();
}

/// Runs a program to its end and takes what it wrote, as `Command::output` does, but started through `start`: given
/// up before its end (a time limit passed, a request dropped) with `kill_on_drop` set, it ends with all it started.
/// What is to be read of it must be piped by the caller.
pub async fn output(cmd: &mut tokio::process::Command) -> std::io::Result<std::process::Output> {
    start(cmd)?.wait_with_output().await
}

/// Takes a folder away, with all in it, after the program that wrote there was stopped. Windows lets a folder go
/// only when nothing holds a file in it, and a program that has just ended, or one that looks at every new file,
/// may hold one a moment longer: tried again, for a second at the most.
pub async fn remove_folder(dir: &std::path::Path) {
    for _ in 0..10 {
        if tokio::fs::remove_dir_all(dir).await.is_ok() || !dir.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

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

/// One word of a command line as the programs of Windows take a line apart: in quotes where it holds a space or
/// is empty, a quote inside it marked with a backslash, and the backslashes that stand before a quote doubled.
#[cfg_attr(not(windows), allow(dead_code))]
fn quoted(word: &str) -> String {
    if !word.is_empty() && !word.contains([' ', '\t', '\n', '"']) {
        return word.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in word.chars() {
        if c == '\\' {
            backslashes += 1;
        } else {
            if c == '"' {
                // Those before it once more, and one for the quote itself.
                out.push_str(&"\\".repeat(backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    // Those at the end stand before the closing quote.
    out.push_str(&"\\".repeat(backslashes));
    out.push('"');
    out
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
    fn a_word_of_a_windows_command_line_is_quoted_as_its_programs_read_it() {
        for (word, written) in [
            ("--bind", "--bind"),
            (r"C:\Users\roma\kinoteka.exe", r"C:\Users\roma\kinoteka.exe"),
            ("", r#""""#),
            (r"C:\Program Files\Kinoteka\kinoteka.exe", r#""C:\Program Files\Kinoteka\kinoteka.exe""#),
            // A folder's last backslash would otherwise swallow the closing quote.
            (r"D:\My Films\", r#""D:\My Films\\""#),
            (r#"say "hello""#, r#""say \"hello\"""#),
            (r#"a\"b"#, r#""a\\\"b""#),
        ] {
            assert_eq!(quoted(word), written, "{word}");
        }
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
        // Under Wine a program's time is this one's own, however long that has run: how much is looked at on
        // Windows itself and on Linux.
        let little = |s: f64| s >= 0.0 && (s < 5.0 || std::env::var_os("WINEPREFIX").is_some());
        let cost = wait_for_cpu(well);
        assert!(cost.is_some_and(little), "{cost:?}");
        assert_eq!(wait_for_cpu(badly), None);
        // The same for programs started the way the server starts those it stops, pauses or measures.
        #[cfg(unix)]
        let (mut well, mut badly) = (std::process::Command::new("true"), std::process::Command::new("false"));
        #[cfg(windows)]
        let (mut well, mut badly) = (std::process::Command::new("cmd"), std::process::Command::new("cmd"));
        #[cfg(windows)]
        {
            well.args(["/C", "exit 0"]);
            badly.args(["/C", "exit 3"]);
        }
        let cost = wait_for_cpu(start_std(&mut well).unwrap());
        assert!(cost.is_some_and(little), "{cost:?}");
        assert_eq!(wait_for_cpu(start_std(&mut badly).unwrap()), None);
    }

    /// A program the server holds through tokio is stopped with `stop`, and waited for after.
    #[tokio::test]
    async fn a_program_started_is_stopped() {
        #[cfg(unix)]
        let mut cmd = tokio::process::Command::new("sleep");
        #[cfg(unix)]
        cmd.arg("60");
        #[cfg(windows)]
        let mut cmd = tokio::process::Command::new("ping");
        #[cfg(windows)]
        cmd.args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null());
        let mut child = start(&mut cmd).expect("it starts");
        // It runs: started halted on Windows, it was let go once it had its job.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(child.try_wait().unwrap().is_none(), "it ended by itself");
        let began = std::time::Instant::now();
        stop(&mut child);
        let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await.expect("it ends when stopped").unwrap();
        assert!(!status.success() && began.elapsed() < std::time::Duration::from_secs(10));
        assert!(start(&mut tokio::process::Command::new("no such program of kinoteka's")).is_err());
    }

    /// On Windows a program and what it starts are one thing. Here a `cmd` that starts another `cmd`, which counts:
    /// the first is the small starter that stands in front of ffmpeg on many machines, the second ffmpeg.
    #[cfg(windows)]
    #[test]
    fn what_a_program_starts_is_stopped_paused_and_measured_with_it() {
        use std::process::{Command, Stdio};
        use std::time::Duration;
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "cmd", "/c", "for /L %i in (1,1,2000000000) do @rem"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = start_std(&mut cmd).expect("cmd starts");
        let pid = child.id();
        // The second is there once the first has started it.
        let mut all = Vec::new();
        for _ in 0..100 {
            all = started_by(pid);
            if all.len() >= 2 {
                break;
            }
            wait(50);
        }
        assert!(all.len() >= 2 && all.contains(&pid), "the starter {pid} and what it started: {all:?}");
        // Held on to while they are there: once a program has gone, Windows gives its id to another.
        let watched = watch(&all);
        assert!(watched.ids().len() >= 2 && watched.ids().contains(&pid), "{:?} of {all:?}", watched.ids());
        // Until something holds, for a few seconds: a busy machine takes its time.
        let until = |holds: &dyn Fn() -> bool| {
            for _ in 0..100 {
                if holds() {
                    return true;
                }
                wait(50);
            }
            false
        };
        // Wine counts no time for a job or for another program: the counting is looked at on Windows itself.
        let counts = std::env::var_os("WINEPREFIX").is_none();
        let time = || cpu_seconds(pid).expect("its time");
        assert!(!counts || until(&|| time() > 0.2), "the counting of what it started is its time too: {}", time());
        pause(pid);
        wait(200);
        let halted = time();
        wait(700);
        let still = time();
        assert!(!counts || still - halted < 0.1, "halted, it went from {halted} to {still}");
        resume(pid);
        assert!(!counts || until(&|| time() - still > 0.2), "let go, it went from {still} to {}", time());
        kill(pid);
        let _ = child.wait();
        // Gone, all of them, within a moment of being stopped.
        assert!(
            until(&|| watched.running().is_empty()),
            "still running after the starter {pid} was stopped: {:?} of {all:?}",
            watched.running()
        );
    }

    /// What closing a film does while it is converted through a starter: the conversion is stopped, starter and
    /// all, and its folder, in which the real program held a file open, is taken away.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_folder_of_a_stopped_program_is_taken_away() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::process::Stdio;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("session");
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = {
            // A file of the folder that whoever has it open lets nobody take away (shared for reading and writing
            // only: 3), as ffmpeg holds what it writes. Both programs have it, as their output.
            let held =
                std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(3).open(dir.join("held.txt")).unwrap();
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.args(["/c", "cmd", "/c", "for /L %i in (1,1,2000000000) do @rem"])
                .stdin(Stdio::null())
                .stdout(Stdio::from(held))
                .stderr(Stdio::null())
                .kill_on_drop(true);
            // The command, and with it this test's own hold on the file, goes at the end of this block.
            start(&mut cmd).expect("cmd starts")
        };
        let pid = child.id().expect("its id");
        for _ in 0..100 {
            if started_by(pid).len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(started_by(pid).len() >= 2, "the starter started nothing: {:?}", started_by(pid));
        assert!(std::fs::remove_dir_all(&dir).is_err() && dir.join("held.txt").exists(), "held, the file was taken away all the same");
        stop(&mut child);
        let _ = child.wait().await;
        remove_folder(&dir).await;
        assert!(!dir.exists(), "the folder is still there, with {:?} in it", std::fs::read_dir(&dir).map(|d| d.count()).ok());
        // A folder that is not there is no trouble.
        let began = std::time::Instant::now();
        remove_folder(&dir).await;
        assert!(began.elapsed() < std::time::Duration::from_millis(500));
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
