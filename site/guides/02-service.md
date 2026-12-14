title: Install as a system service
summary: One binary that installs itself as a systemd service, with its own user and the wizard in the terminal.
---
Kinoteka is a single program with the web client built in. It can install itself as a systemd service on any Linux computer with an x86-64 processor.

## Get the program

Download `kinoteka-linux-x86_64.tar.gz` from the [releases page](https://github.com/roman-shuhov/kinoteka/releases) once a release is out, and unpack it:

```sh
tar -xzf kinoteka-linux-x86_64.tar.gz
```

Until then, build it from the source (this needs Rust's `cargo`), or let the install script do both steps for you:

```sh
git clone https://github.com/roman-shuhov/kinoteka && cd kinoteka
scripts/install.sh systemd
```

## Install

```sh
sudo ./kinoteka install
```

That one command creates a `kinoteka` user, puts the program in `/opt/kinoteka`, writes the service and a settings file, starts it now and at every boot, and offers the setup wizard right in the terminal. `sudo ./kinoteka install --dry-run` shows everything it would do and changes nothing.

| | |
|---|---|
| Program | `/opt/kinoteka/kinoteka`, linked as `/usr/local/bin/kinoteka` |
| Data | `/var/lib/kinoteka` |
| Settings | `/etc/kinoteka/kinoteka.env`. After a change: `sudo systemctl restart kinoteka` |
| Logs | `journalctl -u kinoteka` |
| Remove | `sudo kinoteka uninstall` stops and removes the service and keeps your data |

## Two things to check

- **ffmpeg** has to be installed for converting and for pictures from films: `sudo apt install ffmpeg`, or your system's equivalent. The installer tells you if it is missing.
- **The service's user must be able to read your media.** If a folder is closed to it, the wizard says which one and how to open it:

```sh
sudo setfacl -R -m u:kinoteka:rX /path/to/films
```

Or run the service as yourself instead: `sudo ./kinoteka install --service-user "$USER"`.

## Just trying it

To try Kinoteka without installing anything, run the program in a terminal. It listens on port 8321 and keeps its data in `~/.local/share/kinoteka`:

```sh
./kinoteka
```
