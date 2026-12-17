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

#[cfg(unix)]
#[path = "unix.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

pub use imp::*;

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
