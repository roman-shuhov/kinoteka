# The server on Windows

Being made; no release carries a Windows program yet. This page says what works, the two habits that keep it
working, how to check it without a Windows machine, and what is still missing.

## What works

The server builds for Windows, its unit tests pass there, and it starts, serves the web client, takes a folder of
films typed the Windows way (`D:\Films`, `\\nas\video\Films`), scans it and plays a film as it is. The `Windows`
workflow does all of that on a Windows machine at every push that changes the server:
`cargo build`, `cargo test`, then `python scripts/windows-check.py --binary target/debug/kinoteka.exe`.

- **Data** is kept in `%LOCALAPPDATA%\Kinoteka` (or a `./data` left by an earlier run, or `--data`).
- **The folder picker** starts at the computer: `/` lists the drives (`C:`, `D:`), a drive opens as `C:/`, and
  above a drive or a share is `/` again. A share is typed (`\\nas\video`): Windows has no list of them to walk.
- **The set-up wizard** looks for films in the user's own folder and the public one (Videos and Pictures are in
  both), and at the top of every drive but the one Windows is on.
- **Home and outside** are told as on Linux: the gateways and the public IPv6 networks come from Windows
  (`GetAdaptersAddresses`) instead of `/proc/net`.
- **What it starts** (ffmpeg, yt-dlp) ends with it: the server and its programs are one job object.

## Two habits

1. **Ask the system through `crate::os` only** (`src/os`: `mod.rs` says what there is, `unix.rs` and `windows.rs`
   each answer). No `libc` call, `/proc` file or `std::os::unix` anywhere else, unless the code around it is
   `#[cfg(unix)]` as a whole (the systemd install is).
2. **A path becomes text only through `util::path_str`, and a real path is asked for only through
   `os::real_path`.** Text has `/` between its parts on both systems: `C:/Films/Heat (1995)/Heat (1995).mkv`,
   `//nas/video/Heat.mkv`. Windows and ffmpeg take a path so, and the library keeps, compares and cuts paths as
   text at `/`. Never `to_string_lossy()` on a whole path that is kept, compared, shown or handed to ffmpeg (a
   file's name alone is fine), and never `std::fs::canonicalize`: on Windows it answers `\\?\C:\Films`, in which
   `/` divides nothing and which few programs take.

A test that makes its own folders builds what it expects the same way (`path_str(&real_path(dir)?)`), and a test
that is about Linux itself (the systemd unit, `chmod`) is `#[cfg(unix)]`.

## Checking it without a Windows machine

On Linux, with `pip install ziglang cargo-zigbuild` and Wine:

```sh
# Compile, lint and build for Windows (add the target first: rustup target add x86_64-pc-windows-gnu).
cargo zigbuild --target x86_64-pc-windows-gnu
cargo zigbuild --target x86_64-pc-windows-gnu --tests            # then: wine target/…/deps/kinoteka-<hash>.exe
cargo-zigbuild clippy --all-targets --target x86_64-pc-windows-gnu -- -D warnings

# Start it under Wine, give it films, ask for them.
python3 scripts/windows-check.py --binary target/x86_64-pc-windows-gnu/debug/kinoteka.exe --wine wine
```

Wine wants a UTF-8 locale (`LC_ALL=C.UTF-8`), or it cannot make a file whose name is not ASCII; Wine 9.0 stops at
once when `TMPDIR` is set. Where the Windows target cannot be downloaded, the standard library can be built with the
rest: `RUSTC_BOOTSTRAP=1 cargo zigbuild -Z build-std=std,panic_abort --target x86_64-pc-windows-gnu`, with the
compiler's own `library/` folder (rust-lang/rust at the compiler's tag) in
`$(rustc --print sysroot)/lib/rustlib/src/rust/`.

Wine is not Windows: the workflow's run on a Windows machine is what counts.

## Still missing

- **Converting, pictures and subtitles**: everything that runs ffmpeg is untried on Windows. Paths go to ffmpeg
  with `/`, but a filter that takes a file's name (burnt-in subtitles) needs the drive's `:` escaped, and a program
  started by a server without a window opens one of its own unless it is told not to (`CREATE_NO_WINDOW`).
- **The end-to-end test** (`scripts/smoke-test.py`) does not run on Windows: it makes its library with a shell
  script and tests permissions with `chmod`. `scripts/windows-check.py` covers the start, the folder picker, a
  library and a film played as it is.
- **Starting with Windows, and installing**: there is no `kinoteka install` (it writes a systemd unit). To come: one
  line of PowerShell that takes the program from the release and makes it start at sign-in, in the user's own
  account, so that network shares open as they do for the user.
- **Updates**: the server replaces itself with a new program and starts again; Windows does not let a running
  program's file be replaced, so the old one has to be moved aside first. Untried.
- **Names Windows keeps for itself**: a file called `CON`, `NUL`, `COM1` and the like, or ending in a dot or a
  space, cannot be opened by its plain path. Rare in a library, and what the server reads from a request is checked
  against patterns that leave them out, but nothing looks for them by name yet.
- **Plugins** written in Python are started as `python3`, which Windows' Python is not called.
- **Hardware converting** (Quick Sync, NVENC, AMF): none; the detection looks for VAAPI.
- **Releases**: no Windows program is built or published, and the site and README say Linux.
