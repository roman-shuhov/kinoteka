# The server on Windows

Being made; no release carries a Windows program yet. This page says what works, the three habits that keep it
working, how to check it without a Windows machine, and what is still missing.

## What works

The server builds for Windows, its unit tests pass there, and it starts, serves the web client, takes a folder of
films typed the Windows way (`D:\Films`, `\\nas\video\Films`), scans it and plays a film as it is. With ffmpeg and
ffprobe installed it analyses the films, serves their subtitles (beside the film and inside it) as WebVTT, takes a
frame for a picture, and converts as a film plays: the picture passed on untouched where the player takes it, or
encoded anew, from wherever the player asks, with nothing left running or lying about when the player closes it.
It installs itself for the user who runs it, starts with no window whenever that user signs in, and is stopped,
started and uninstalled with a command (see [Installing](#installing)). An update moves the running program
aside for the new one.

The `Windows` workflow does all of that on a Windows machine at every push that changes the server:
`cargo build`, `cargo test`, then `python scripts/windows-check.py --binary target/debug/kinoteka.exe --ffmpeg`,
twice: once with ffmpeg itself on the `PATH` (and with `--install`), once through the small starter Chocolatey
puts in front of it. Last, a release's installer (`scripts/release-install.ps1`) installs that build from files
served on the machine, in the PowerShell that comes with Windows.

- **Data** is kept in `%LOCALAPPDATA%\Kinoteka` (or a `./data` left by an earlier run, or `--data`).
- **The folder picker** starts at the computer: `/` lists the drives (`C:`, `D:`), a drive opens as `C:/`, and
  above a drive or a share is `/` again. A share is typed (`\\nas\video`): Windows has no list of them to walk.
- **The set-up wizard** looks for films in the user's own folder and the public one (Videos and Pictures are in
  both), and at the top of every drive but the one Windows is on.
- **Home and outside** are told as on Linux: the gateways and the public IPv6 networks come from Windows
  (`GetAdaptersAddresses`) instead of `/proc/net`.
- **What it starts** (ffmpeg, yt-dlp) ends with it: the server and its programs are one job object.
- **A program and what it starts are one thing.** On Windows the `ffmpeg.exe` that is found first is often not
  ffmpeg but a small starter that runs the real one and waits (Chocolatey's and Scoop's shims; pip's launcher in
  front of yt-dlp; `cmd` in front of a `.cmd` file). Stopping the starter left ffmpeg converting, with its files
  held so that the session's folder could not be taken away; halting it halted nothing; its CPU time was nobody's.
  So every program the server stops, halts or measures gets a job object of its own as it starts (it is started
  halted, put in the job, then let go), and the server acts on the job: `TerminateJobObject`, every program in it
  halted or let go, the job's own count of CPU time. A program that asks to be let out of its job is let out, as
  before.

## Installing

`kinoteka install` sets the server up for whoever runs it, with no administrator's rights:

| | |
|---|---|
| Program | `%LOCALAPPDATA%\Programs\Kinoteka\kinoteka.exe` (`--prefix` names another folder) |
| What Windows starts | `kinotekaw.exe` beside it, at every sign-in (the user's `Run` key, under the name Kinoteka) |
| Settings | `kinoteka.env` beside it: the port, the data folder if not the usual one, where ffmpeg is. After a change: `kinoteka stop`, then `kinoteka start` |
| Data | `%LOCALAPPDATA%\Kinoteka` |
| What it says | `kinoteka.log` in the data folder (the one before it: `kinoteka.log.old`) |
| Stop, start | `kinoteka stop`, `kinoteka start` |
| Remove | `kinoteka uninstall`: stops it, takes it off what Windows starts, removes the program; data and settings are kept |

It runs as the user, not as a service: the films are often on a network share, which that user can open and a
service's account cannot. So it runs while that user is signed in.

**No window.** A program for the console gets a console window when Windows starts it, and one for the server
would sit on the screen for as long as it runs. So `install` writes a second copy of the program,
`kinotekaw.exe`, in which one byte says that it wants no console (`install::windowless`); it is the same program,
and seeing that mark on itself it does one thing: it reads `kinoteka.env`, starts `kinoteka.exe` with a console
nobody sees (`CREATE_NO_WINDOW`) and ends (`install::start_hidden`, `os::start_apart`). ffmpeg and whatever else
the server starts share that unseen console, so none of them opens a window either. Nothing of the starter's is
handed on to the server but its environment: a server that inherited what its starter prints to would keep that
open for good, and whoever waited for the installer's output would wait as long.

**Servers and commands.** `kinoteka stop`, or a second `kinoteka start`, runs from the same file as the server.
A server makes itself known as one as it starts (`os::be_a_server`: an event named for it), and starting,
stopping and installing act on those only (`os::servers`). Setting that event asks the server to stop as it does
at Ctrl-C; one that has not stopped after 15 seconds is ended.

**From a release** (none carries a Windows program yet): `scripts/release-install.ps1`, published as `install.ps1`,
fetches `kinoteka-windows-x86_64.tar.gz`, checks it against `SHA256SUMS`, asks winget for ffmpeg where it is
missing, and runs `kinoteka install`:

```powershell
irm https://github.com/roman-shuhov/kinoteka/releases/latest/download/install.ps1 | iex
```

**To try it before a release has it.** Every run of the `Windows` workflow that passed keeps the program with it,
built as a release builds it and checked once more as that: on the run's page (Actions → Windows → a green run),
under Artifacts, `kinoteka-windows-x86_64` holds `kinoteka.exe` and a page on trying it
(`scripts/windows-try.txt`). GitHub hands an artifact to whoever is signed in, and clears it away after 90 days.
It is not signed, as no build for Windows is yet: Windows may ask before it runs it.

**Updates.** Windows lets nobody write over a program that is running. It does let it be renamed: an update moves
the running `kinoteka.exe` aside as `kinoteka.old.exe`, puts the new one in its place (`update::swap`), makes
`kinotekaw.exe` anew from it, and the server starts its successor and ends.

Windows asks once whether Kinoteka may be reached from the network, the first time it listens: allow it for
private networks, or other devices at home will not find it. Nothing here can answer that for the user.

## Three habits

1. **Ask the system through `crate::os` only** (`src/os`: `mod.rs` says what there is, `unix.rs` and `windows.rs`
   each answer). No `libc` call, `/proc` file or `std::os::unix` anywhere else, unless the code around it is
   `#[cfg(unix)]` as a whole (the systemd install is).
2. **A path becomes text only through `util::path_str`, and a real path is asked for only through
   `os::real_path`.** Text has `/` between its parts on both systems: `C:/Films/Heat (1995)/Heat (1995).mkv`,
   `//nas/video/Heat.mkv`. Windows and ffmpeg take a path so, and the library keeps, compares and cuts paths as
   text at `/`. Never `to_string_lossy()` on a whole path that is kept, compared, shown or handed to ffmpeg (a
   file's name alone is fine), and never `std::fs::canonicalize`: on Windows it answers `\\?\C:\Films`, in which
   `/` divides nothing and which few programs take.

3. **A program that runs for long, or is stopped, halted or measured, is started through `os::start`** (a child
   tokio holds) or `os::start_std` (one waited for on a thread), never `spawn`. A tokio child is stopped with
   `os::stop(&mut child)` and then waited for; a program run to its end under a time limit is run with
   `os::output(&mut cmd)` instead of `cmd.output()`; and the folder a stopped program wrote into is taken away with
   `os::remove_folder`, which tries again for a second: Windows lets a folder go only when nothing holds a file in
   it. On Linux all four are what they replace (`spawn`, a SIGKILL, `output`, `remove_dir_all`).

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

Wine is not Windows: the workflow's run on a Windows machine is what counts. Two things only it shows: Wine counts
no CPU time for a job or for another program (the test of a program and what it starts skips its counting where
`WINEPREFIX` is set), and the checks that need ffmpeg (`--ffmpeg`) have only been run on Windows itself.

## Still missing

- **What has not been tried on Windows at all**: live television and recording, sending to a television (DLNA,
  casting), trailers and extras (yt-dlp), plugins, the provider's library, and a conversion halted because it is
  far ahead of its player (the halting itself is tested, with `cmd` standing in for ffmpeg and its starter).
- **The end-to-end test** (`scripts/smoke-test.py`) does not run on Windows: it makes its library with a shell
  script and tests permissions with `chmod`. `scripts/windows-check.py` covers the start, the folder picker, a
  library, a film played as it is and, with `--ffmpeg`, analysis, subtitles, a picture and both ways of converting.
- **An update from start to end**: moving the running program aside is tested on Windows; a whole update (a signed
  bundle fetched, tried, swapped in, the successor started) has not been run there.
- **A server already running from another copy**: `install` stops the server of the installed program only. One
  started by hand from another file (the download, double-clicked) keeps the port, the installed one cannot
  listen and ends, and `install` still says that Kinoteka is running, because that other one answers. Neither
  `install` nor `start` looks at who it is that answers yet. (So the code reads; it has not been seen to happen.)
- **A real PC**: all of this was run on GitHub's Windows machines (a server's Windows, signed in as an
  administrator). What a laptop adds has not been seen: SmartScreen and Smart App Control on a program that is
  not signed, the firewall's question, a sign-in that really starts it, a network share as a library's folder.
- **Something to see and press**: an installed server has no window and no icon. Whether it runs is seen in the
  browser, and it is stopped with `kinoteka stop`. An icon by the clock (Open, Stop) is the usual thing on Windows.
- **The program has no name or icon of its own** in Windows' lists (Task Manager's startup apps show
  `kinotekaw.exe`), and it is not signed.
- **Names Windows keeps for itself**: a file called `CON`, `NUL`, `COM1` and the like, or ending in a dot or a
  space, cannot be opened by its plain path. Rare in a library, and what the server reads from a request is checked
  against patterns that leave them out, but nothing looks for them by name yet.
- **Plugins** written in Python are started as `python3`, which Windows' Python is not called.
- **Hardware converting** (Quick Sync, NVENC, AMF): none; the detection looks for VAAPI.
- **Releases**: no Windows program is built or published, and the site and README say Linux. A release needs
  `kinoteka-windows-x86_64.tar.gz` (made with `kinoteka pack --target windows-x86_64`, so that servers can update
  from it), its line in `SHA256SUMS`, and `scripts/release-install.ps1` as `install.ps1`.
