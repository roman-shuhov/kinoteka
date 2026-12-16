title: Install as a system service
summary: One binary that installs itself as a systemd service, with its own user and the wizard in the terminal.
---
Kinoteka is a single program with the web client built in. It can install itself as a systemd service on any Linux computer: a PC on x86-64, or an ARM board such as a Raspberry Pi, under a 64-bit or a 32-bit system.

## In one line

```sh
git clone https://github.com/roman-shuhov/kinoteka && kinoteka/scripts/install.sh systemd
```

The script fetches the program for this computer's processor from the latest release on GitHub, checks it against the release's checksums, and installs it as below; sudo asks for your password for that part. Where there is no release for the processor, it offers to build the program from the source instead (that needs Rust's `cargo`).

## Or by hand

Download the archive for the computer from the [releases page](https://github.com/roman-shuhov/kinoteka/releases): `kinoteka-linux-x86_64.tar.gz` for a PC, `kinoteka-linux-aarch64.tar.gz` for 64-bit ARM (a Raspberry Pi 3, 4, 5 or Zero 2 W under a 64-bit system), `kinoteka-linux-arm.tar.gz` for 32-bit ARM (any Raspberry Pi under a 32-bit system). Unpack it and install:

```sh
tar -xzf kinoteka-linux-x86_64.tar.gz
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
