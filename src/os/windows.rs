//! The Windows half of `os`.

use super::Local;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NOT_SAME_DEVICE, FILETIME, HANDLE};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, TerminateProcess, CREATE_BREAKAWAY_FROM_JOB, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE,
};

// Windows has halted and let go whole programs with these two since XP; they are in no header, and in every ntdll.
#[link(name = "ntdll")]
extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Opens a program by its id for one thing, does it, and closes the handle again. `None`: there is no such
/// program any more, or it is not ours to touch.
fn with_program<T>(pid: u32, access: u32, f: impl FnOnce(HANDLE) -> T) -> Option<T> {
    // SAFETY: OpenProcess takes plain values and answers null when it fails.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let out = f(handle);
    // SAFETY: the handle was opened above and is closed once, here.
    unsafe { CloseHandle(handle) };
    Some(out)
}

/// Nothing here depends on being the administrator.
pub fn is_root() -> bool {
    false
}

/// The name of the user the server runs as, for messages.
pub fn user() -> String {
    std::env::var("USERNAME").ok().filter(|name| !name.is_empty()).unwrap_or_else(|| "the server's user".into())
}

/// Stops a program at once.
pub fn kill(pid: u32) {
    // SAFETY: a handle opened for exactly this.
    with_program(pid, PROCESS_TERMINATE, |handle| unsafe { TerminateProcess(handle, 1) });
}

/// Windows has no way to ask a program without a window to stop: it is stopped. What ffmpeg records it writes
/// as it goes (MPEG-TS), so what is on the disk by then plays.
pub fn ask_to_stop(pid: u32) {
    kill(pid);
}

/// Halts a program where it is, until `resume`.
pub fn pause(pid: u32) {
    // SAFETY: a handle opened for exactly this.
    with_program(pid, PROCESS_SUSPEND_RESUME, |handle| unsafe { NtSuspendProcess(handle) });
}

pub fn resume(pid: u32) {
    // SAFETY: a handle opened for exactly this.
    with_program(pid, PROCESS_SUSPEND_RESUME, |handle| unsafe { NtResumeProcess(handle) });
}

fn cpu_of(handle: HANDLE) -> Option<f64> {
    let none = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut ended, mut kernel, mut user) = (none, none, none, none);
    // SAFETY: four FILETIMEs of ours for the call to fill in.
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut ended, &mut kernel, &mut user) } != 0;
    // Both in tenths of a microsecond.
    let ticks = |t: FILETIME| (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) as f64;
    ok.then(|| (ticks(kernel) + ticks(user)) / 1e7)
}

/// Seconds of CPU a program has used so far, all its threads together.
pub fn cpu_seconds(pid: u32) -> Option<f64> {
    with_program(pid, PROCESS_QUERY_LIMITED_INFORMATION, cpu_of).flatten()
}

/// Waits for a program to end and tells the seconds of CPU it used in all, if it ended well.
pub fn wait_for_cpu(mut child: std::process::Child) -> Option<f64> {
    let status = child.wait().ok()?;
    // The handle stays the program's until `child` is dropped, so its times can still be asked for.
    let cpu = cpu_of(child.as_raw_handle() as HANDLE)?;
    status.success().then_some(cpu)
}

/// The size of the disk that holds `path`, and the bytes this server can still write on it.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    // The call wants a folder: a file's disk is its folder's.
    let dir = if path.is_dir() { path } else { path.parent()? };
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: a wide string that ends in a zero, and two numbers of ours for the call to fill in.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } != 0;
    ok.then_some((total, free))
}

/// Which disk a folder is on, so that folders on one disk are told together: its drive, or its share.
pub fn disk_of(path: &Path) -> Option<String> {
    match std::fs::canonicalize(path).ok()?.components().next()? {
        std::path::Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().to_uppercase()),
        _ => None,
    }
}

/// The machine's memory in megabytes.
pub fn memory_mb() -> Option<u64> {
    // SAFETY: an all-zero MEMORYSTATUSEX with its length set is what the call asks for.
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut status) != 0).then(|| status.ullTotalPhys / (1024 * 1024))
    }
}

/// Bytes of memory the server itself holds.
pub fn own_memory() -> Option<u64> {
    // SAFETY: an all-zero PROCESS_MEMORY_COUNTERS of the size the call is told, and the handle that always means
    // this program.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        (K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) != 0).then_some(counters.WorkingSetSize as u64)
    }
}

/// Windows keeps no such averages.
pub fn load() -> Option<Vec<f64>> {
    None
}

/// This machine's name, as the system has it.
pub fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// The CPU, by name.
pub fn cpu_name() -> String {
    std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()
}

/// A moment by the machine's own clock.
pub fn local_time(at: i64) -> Option<Local> {
    // SAFETY: localtime_s writes only to the struct it is handed, and reads nothing of ours.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let secs = at as libc::time_t;
        if libc::localtime_s(&mut tm, &secs) != 0 {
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

/// Runs `read` with what is typed at the console not shown.
pub fn without_echo<T>(read: impl FnOnce() -> T) -> T {
    let mut mode = 0;
    // SAFETY: the console's own calls on our standard input; where that is no console, the first fails and
    // nothing is changed.
    let (input, have) = unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        (input, GetConsoleMode(input, &mut mode) != 0)
    };
    if have {
        // SAFETY: as above.
        unsafe { SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) };
    }
    let out = read();
    if have {
        // SAFETY: as above; the console gets back the mode it had.
        unsafe { SetConsoleMode(input, mode) };
    }
    out
}

/// A file here is as private as its folder: Windows hands a new file its folder's list of who may open it, and the
/// data folder under the user's own profile is that user's.
pub fn keep_private(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// A file is run by its name here, not by a mark on it.
pub fn make_runnable(_file: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

/// Whether a file may be run as a program as it is: by its name.
pub fn is_runnable(path: &Path) -> bool {
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(kind.as_str(), "exe" | "bat" | "cmd" | "com") && path.is_file()
}

/// Whether the server may take files out of this folder, and if not, why: by writing a file there and taking it
/// away again, which is what Windows' own lists of rights come down to.
pub fn may_change(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".kinoteka-{}.tmp", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err("the server's user has no right to change it".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether a rename failed because the two places are on different disks.
pub fn other_disk(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE as i32)
}

/// Sees that the programs the server starts end when it does: the server joins a job of its own, which every
/// program it starts is then part of, and which Windows ends when its last handle closes, as the server ends.
pub fn end_with_us() {
    // SAFETY: plain calls, with an all-zero structure of the size the call is told. The job's handle is kept open
    // on purpose for as long as the server lives; it is closed here only where the server did not join the job.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        // A server that starts its own successor lets that one out of the job (`become_program`).
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let joined = SetInformationJobObject(job, JobObjectExtendedLimitInformation, std::ptr::addr_of!(limits).cast(), size) != 0
            && AssignProcessToJobObject(job, GetCurrentProcess()) != 0;
        if !joined {
            CloseHandle(job);
        }
    }
}

/// Nothing to do: a pipe whose reader went away is an error here, not a signal.
pub fn quiet_pipes() {}

/// Becomes another program, with the arguments this one was given: Windows cannot replace a running program, so
/// the other is started and this one ends. Returns only if that failed.
pub fn become_program(exe: &Path) -> std::io::Error {
    use std::os::windows::process::CommandExt;
    let start = |flags: u32| std::process::Command::new(exe).args(std::env::args_os().skip(1)).creation_flags(flags).spawn();
    // Out of the job that ends this server's programs with it; where no job of ours lets it out, as it comes.
    match start(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(0)) {
        Ok(_) => std::process::exit(0),
        Err(e) => e,
    }
}

/// Returns when the system asks the server to stop: its console window is closed, or Windows shuts down.
pub async fn told_to_stop() {
    use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
    let (Ok(mut close), Ok(mut shutdown), Ok(mut brk)) = (ctrl_close(), ctrl_shutdown(), ctrl_break()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
        _ = brk.recv() => {}
    }
}
