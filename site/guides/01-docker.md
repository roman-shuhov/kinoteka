title: Install with Docker
summary: The quickest way. One script asks for your media folders, starts the container and opens the setup wizard.
---
Kinoteka runs on a Linux computer at home: a mini PC, a NAS that runs containers, or the PC under the TV. This guide puts it in a container with Docker. If you would rather not use Docker, see [Install as a system service](/guides/service/).

## What you need

- A computer with an x86-64 processor running Linux. The container image is built for x86-64 for now; on a Raspberry Pi or another ARM board, [install Kinoteka as a service](/guides/service/), which needs no Docker.
- Docker Engine with the Compose plugin. Docker's own [install guide](https://docs.docker.com/engine/install/) covers every common Linux.
- Your films and shows in folders this computer can read. On a NAS? Mount it first: see [Keep your films on a NAS](/guides/nas/).

## Install

In one line, from the published image, with your films' folder in place of `/srv/films` (add more `-v` folders the same way, each under `/media`):

```sh
docker run -d --name kinoteka --network host --restart unless-stopped -v kinoteka:/data -v /srv/films:/media/films:ro ghcr.io/roman-shuhov/kinoteka
```

Or with the install script, which asks for your folders and writes them into a Compose file you can edit later:

```sh
git clone https://github.com/roman-shuhov/kinoteka && kinoteka/scripts/install.sh container
```

The script asks for your media folders, writes them into `docker-compose.override.yml` (mounted read-only under `/media` in the container), fetches the image, starts it and hands over to the setup wizard. You can answer its questions ahead of time:

```sh
kinoteka/scripts/install.sh container --media /srv/films --media /srv/shows --yes
```

Then open `http://<this computer's address>:8321` on a phone or laptop at home, and go on with [the setup wizard](/guides/first-start/).

## Doing it by hand

It is the same thing as the script does: add your folders to `docker-compose.yml` under `volumes`, then

```sh
docker compose pull && docker compose up -d
```

## Good to know

- **The image** is `ghcr.io/roman-shuhov/kinoteka:latest`. If it cannot be fetched, the script builds the image from your checkout instead; `--build` makes it do that anyway.
- **Host networking.** The container uses the host's network so the server sees where each connection really comes from (that is how it tells home from outside) and can find televisions on the network.
- **No user ids to match.** The container starts as root just long enough to make its data folder writable, then runs as that folder's owner for good.
- **Something already on port 8321?** The script stops and says so rather than touch it. Run a second copy with `--name kinoteka2 --port 8322`.
- **Media stays read-only.** Kinoteka never renames, moves or deletes your files unless you switch on deleting in Settings and mount the folder read-write.
