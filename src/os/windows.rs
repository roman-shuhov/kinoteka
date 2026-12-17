//! The Windows half of `os`.

use super::Local;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_BUFFER_OVERFLOW, ERROR_NOT_SAME_DEVICE, FILETIME, HANDLE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS};
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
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

/// The real path of what `path` names: links and mapped drives followed, nothing relative left, and written as
/// every program writes it (`C:\Films`, `\\nas\video`): Windows answers with `\\?\` in front, where "/" divides
/// nothing and which few other programs take.
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(match real.to_str().and_then(super::windows_plain) {
        Some(plain) => PathBuf::from(plain),
        None => real,
    })
}

/// The drives there are to look into, by their letters: `C:`, `D:`.
pub fn drives() -> Vec<String> {
    // SAFETY: no arguments; a bit for each letter there is.
    let letters = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| letters & (1 << i) != 0).map(|i| format!("{}:", (b'A' + i) as char)).collect()
}

/// The address in one of Windows' socket addresses, if it is an IP address.
fn ip_of(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    if address.lpSockaddr.is_null() {
        return None;
    }
    // SAFETY: Windows gave the pointer with the list it is read from, which is still held; the family says which
    // of the two shapes it has, and each is read only when the address is as long as that shape.
    unsafe {
        match (*address.lpSockaddr).sa_family {
            AF_INET if address.iSockaddrLength as usize >= std::mem::size_of::<SOCKADDR_IN>() => {
                let v4 = &*(address.lpSockaddr as *const SOCKADDR_IN);
                Some(IpAddr::V4(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes())))
            }
            AF_INET6 if address.iSockaddrLength as usize >= std::mem::size_of::<SOCKADDR_IN6>() => {
                let v6 = &*(address.lpSockaddr as *const SOCKADDR_IN6);
                Some(IpAddr::V6(Ipv6Addr::from(v6.sin6_addr.u.Byte)))
            }
            _ => None,
        }
    }
}

/// The gateways this machine sends through to reach other networks, and the IPv6 networks its adapters are on
/// (address and length), for telling home from outside. Empty where Windows does not say.
pub fn routes() -> (Vec<IpAddr>, Vec<(Ipv6Addr, u8)>) {
    let (mut gateways, mut networks) = (Vec::new(), Vec::new());
    let flags =
        GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    for _ in 0..4 {
        // Whole u64s, so that what Windows writes there lies as its structures need.
        let mut list = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is ours and `size` bytes long; Windows writes the list into it, or says how long it must be.
        let status = unsafe {
            GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), list.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size)
        };
        if status == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if status != 0 {
            break;
        }
        let mut adapter = list.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !adapter.is_null() {
            // SAFETY: each pointer in the list points into `list`, which lives until the end of this block.
            let a = unsafe { &*adapter };
            if a.OperStatus == IfOperStatusUp && a.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
                let mut next = a.FirstGatewayAddress;
                while !next.is_null() {
                    // SAFETY: as above.
                    let gateway = unsafe { &*next };
                    if let Some(ip) = ip_of(&gateway.Address).filter(|ip| !ip.is_unspecified() && !gateways.contains(ip)) {
                        gateways.push(ip);
                    }
                    next = gateway.Next;
                }
                let mut next = a.FirstPrefix;
                while !next.is_null() {
                    // SAFETY: as above.
                    let prefix = unsafe { &*next };
                    if let (Some(IpAddr::V6(net)), Ok(length)) = (ip_of(&prefix.Address), u8::try_from(prefix.PrefixLength)) {
                        if !networks.contains(&(net, length)) {
                            networks.push((net, length));
                        }
                    }
                    next = prefix.Next;
                }
            }
            adapter = a.Next;
        }
        break;
    }
    (gateways, networks)
}

/// Fills `buf` with random bytes from the system.
pub fn random(buf: &mut [u8]) -> std::io::Result<()> {
    for part in buf.chunks_mut(u32::MAX as usize) {
        // SAFETY: the buffer is ours and as long as said; no algorithm handle goes with the system's own generator.
        let status =
            unsafe { BCryptGenRandom(std::ptr::null_mut(), part.as_mut_ptr(), part.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status != 0 {
            return Err(std::io::Error::other(format!("Windows gave no random bytes (status {status:#x})")));
        }
    }
    Ok(())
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
        (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullTotalPhys / (1024 * 1024))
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
