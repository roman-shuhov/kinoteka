//! The Unix half of `os`: Linux first, and whatever else is a Unix where `/proc` is missing answers "not known".

use super::Local;
use std::path::{Path, PathBuf};

/// Whether the server runs as root.
pub fn is_root() -> bool {
    // SAFETY: no arguments, no failure mode.
    unsafe { libc::geteuid() == 0 }
}

/// The name of the user the server runs as, for messages ("kinoteka", or "user 1000" when it has no name here).
pub fn user() -> String {
    // SAFETY: no arguments, no failure mode.
    let uid = unsafe { libc::geteuid() };
    crate::util::user_name(uid, &std::fs::read_to_string("/etc/passwd").unwrap_or_default())
}

fn signal(pid: u32, signal: libc::c_int) {
    // SAFETY: plain kill(2). The callers name programs the server started and has not waited for yet.
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
}

/// The real path of what `path` names: links followed, nothing relative left.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

/// The drives there are to look into, by their letters. None here: every disk hangs somewhere under `/`.
pub fn drives() -> Vec<String> {
    Vec::new()
}

/// Fills `buf` with random bytes from the system.
pub fn random(buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(buf)
}

/// Starts a program. (Windows makes it one thing with whatever it starts in turn; here a program is itself.)
pub fn start(cmd: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    cmd.spawn()
}

/// `start`, for a program that is waited for on a thread of its own.
pub fn start_std(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    cmd.spawn()
}

/// Stops a program at once.
pub fn kill(pid: u32) {
    signal(pid, libc::SIGKILL);
}

/// Asks a program to stop: it ends in its own time, and ffmpeg writes out what it still holds.
pub fn ask_to_stop(pid: u32) {
    signal(pid, libc::SIGTERM);
}

/// Halts a program where it is, until `resume`.
pub fn pause(pid: u32) {
    signal(pid, libc::SIGSTOP);
}

pub fn resume(pid: u32) {
    signal(pid, libc::SIGCONT);
}

/// Seconds of CPU a program has used so far, all its threads together, as Linux counts them.
pub fn cpu_seconds(pid: u32) -> Option<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the program's name, in parentheses that may hold anything: utime and stime, the 12th and 13th fields.
    let fields: Vec<&str> = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().collect();
    let ticks = fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?;
    // SAFETY: no arguments, no failure mode beyond -1, which is caught below.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    (per_second > 0.0).then_some(ticks / per_second)
}

/// Waits for a program to end and tells the seconds of CPU it used in all, if it ended well.
pub fn wait_for_cpu(child: std::process::Child) -> Option<f64> {
    let pid = child.id() as libc::pid_t;
    let mut status = 0;
    // SAFETY: an all-zero rusage is a valid value for wait4 to fill in.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: waiting for our own child, with pointers to the two locals above.
    let waited = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
    // Reaped above: dropping the handle closes it and waits for nothing.
    drop(child);
    if waited != pid || !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != 0 {
        return None;
    }
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    Some(seconds(usage.ru_utime) + seconds(usage.ru_stime))
}

fn statvfs(path: &Path) -> Option<libc::statvfs> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a C string that outlives the call, and `stat` is a statvfs the call may write to.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then_some(stat)
    }
}

/// The size of the disk that holds `path`, and the bytes this server can still write on it, where the system tells.
// The counts are 32 bits wide on a 32-bit machine.
#[allow(clippy::unnecessary_cast)]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let stat = statvfs(path)?;
    let block = stat.f_frsize as u64;
    Some(((stat.f_blocks as u64).saturating_mul(block), (stat.f_bavail as u64).saturating_mul(block)))
}

/// Which disk a folder is on, so that folders on one disk are told together.
pub fn disk_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| m.dev().to_string())
}

/// The machine's memory in megabytes, where Linux says.
pub fn memory_mb() -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb / 1024)
}

/// Bytes of memory the server itself holds.
pub fn own_memory() -> Option<u64> {
    // SAFETY: no arguments but a constant, no failure mode but a negative answer.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|pages| pages.parse::<u64>().ok()))
        .filter(|_| page > 0)
        .map(|pages| pages * page as u64)
}

/// How busy the machine has been over one, five and fifteen minutes.
pub fn load() -> Option<Vec<f64>> {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|s| s.split_whitespace().take(3).filter_map(|n| n.parse().ok()).collect())
        .filter(|l: &Vec<f64>| l.len() == 3)
}

/// This machine's name, as the system has it.
pub fn host_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length, and gethostname writes no more than that.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) } == 0;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    if ok {
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        String::new()
    }
}

/// The CPU, by name: Linux says it differently on Intel, AMD and ARM machines.
pub fn cpu_name() -> String {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut names: Vec<&str> = info
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| matches!(k.trim(), "model name" | "Model" | "Hardware" | "CPU part" | "cpu model"))
        .map(|(_, v)| v.trim())
        .collect();
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

/// A moment by the machine's own clock.
pub fn local_time(at: i64) -> Option<Local> {
    // SAFETY: localtime_r writes only to the struct it is handed, and reads nothing of ours.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let secs = at as libc::time_t;
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some(Local {
        year: tm.tm_year + 1900,
        month: tm.tm_mon as u32 + 1,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
    })
}

/// Runs `read` with what is typed at the terminal not shown.
pub fn without_echo<T>(read: impl FnOnce() -> T) -> T {
    // SAFETY: plain termios calls on our own standard input.
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let have = unsafe { libc::tcgetattr(0, &mut term) } == 0;
    if have {
        let mut quiet = term;
        quiet.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
    }
    let out = read();
    if have {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
    }
    out
}

/// Leaves a file to the server's own user alone.
pub fn keep_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// Lets a file be run as a program.
pub fn make_runnable(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(0o755))
}

/// Whether a file may be run as a program as it is.
pub fn is_runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// Whether the server may take files out of this folder, and if not, why.
pub fn may_change(dir: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return Err("its name cannot be used".into()) };
    // SAFETY: `c` is a C string that outlives the call.
    if unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    Err(match e.raw_os_error() {
        Some(libc::EROFS) => "it is on a disk that is mounted read-only".into(),
        Some(libc::EACCES) | Some(libc::EPERM) => "the server's user has no right to change it".into(),
        _ => e.to_string(),
    })
}

/// Whether a rename failed because the two places are on different disks.
pub fn other_disk(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(libc::EXDEV)
}

/// Sees that the programs the server starts end when it does. On Linux each asks the kernel itself as it starts.
pub fn end_with_us() {}

/// One-shot commands print to a terminal or a pipe: they end quietly when the reader goes away
/// (`kinoteka user list | head`) instead of failing loudly. Call before any thread exists.
pub fn quiet_pipes() {
    // SAFETY: restores the default action for one signal, before any thread exists.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
}

/// Makes this program known as a server. Nothing to do here: whatever started it (systemd, Docker, a shell)
/// knows it by itself, and stops it with a signal.
pub fn be_a_server() {}

/// Has all that this program prints from now on go into this file, for good.
pub fn print_into(file: std::fs::File) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    for out in [1, 2] {
        // SAFETY: both numbers are open for the whole life of a program, and the file is open here.
        if unsafe { libc::dup2(file.as_raw_fd(), out) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Becomes another program, with the arguments this one was given. Returns only if that failed.
pub fn become_program(exe: &Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe).args(std::env::args_os().skip(1)).exec()
}

/// Returns when the system asks the server to stop (SIGTERM, as `systemctl stop` and `docker stop` send).
pub async fn told_to_stop() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
    term.recv().await;
}
