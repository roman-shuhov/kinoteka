title: Keep it up to date
summary: Signed updates from GitHub, a new image for the container, or a file for a computer with no internet.
---
## In a container

```sh
docker compose pull && docker compose up -d
```

With an image you built yourself: `git pull && docker compose up -d --build`. The server tells you when a newer release exists, but never replaces itself inside a container.

## As a system service

**Settings → About → Check now**, then **Install**, or switch on the daily check. An update is one signed file from the GitHub releases. The server installs it only if its signature matches a key built into the server, it is made for this kind of computer, and it is newer. It then tries the new program, keeps the old one as `kinoteka.old`, and restarts in place.

## With no internet

Download the same file on another computer and use **Settings → About → Install from a file**. It is checked the same way.
