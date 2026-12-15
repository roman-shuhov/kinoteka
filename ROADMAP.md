# Roadmap

What exists today is in the README. This is what is planned next, roughly in order.

## Apps

- **Android and Android TV** app (Kotlin, Media3/ExoPlayer) against the existing API: direct play of far more formats than a browser, surround passthrough.
- **iOS and tvOS** app (SwiftUI, AVPlayer).
- Sign-in in the apps, with the bearer tokens the API already hands out.
- Subtitle and audio renditions inside the HLS playlists, for the native players' own menus.

## Playback

- Passing the picture on untouched for more films: H.264 in MP4 whose sound a device cannot play, and HEVC (fMP4 HLS) for devices that decode it, to keep 4K HDR as it is. H.264 in Matroska is passed on today. And for films kept on a device: today a kept film is the file as it is or a conversion, where a film no larger than a conversion could be kept as its own picture, once the apps take pieces of uneven length.
- A limit on what goes out to a device away from home, and versions made ahead for it, so that a film's full bitrate never has to fit through the home's upload.
- Burn-in of image-based subtitles (PGS, VobSub).
- Optional pre-conversion of a library in the background, for weak servers.
- Hardware decoding and scaling on VAAPI, and other encoders (NVENC, QSV, VideoToolbox).

## Live television

- On the television pages (`/tv/`) and in the apps: the channels, a channel's schedule, watching with a remote's channel keys, and recording.
- A channel's archive, where the provider keeps one (`tvg-rec`, `catchup-days`): last week's programmes played from the schedule.
- Xtream Codes logins (a server, a name and a password) beside playlist links, and tuners such as HDHomeRun found on the network.
- Choosing a channel's sound track, and its subtitles where it carries them.
- One connection to the provider for a channel watched and recorded at the same time, and a limit on how many a subscription allows at once.
- A series recorded every time it is on.
- The provider's library of films and series (Edem's VPortal, say): done in the server and the web client, as the Online tab. Still to do: meet a real portal (it is tested against a stand-in), its films on the television pages and in the apps, and a film of it kept on a device or played on a television.

## Library

- Watch history per account (sign-in exists; progress is still shared by everyone).
- Limiting an account to some libraries.
- A choice of quality for pulled extras, and a limit on how much disk they may take.
- A series' own poster and description from TMDB, and series sorted by their own name.
- Multi-part movies (`cd1`/`cd2`), disc folders, date-based episodes.
- Music libraries (albums and artists; theme music and soundtracks of films are already there).
- Saving fetched artwork, pulled extras and NFO files next to the media, to keep libraries portable.
- Photo maps from GPS data (offline tiles), faces and search by date.

## Server

- Container images for ARM (Raspberry Pi, ARM NAS boxes) beside the x86-64 one.
- Packages (`.deb`, `.rpm`) around the systemd install.
- HTTPS a browser trusts as well (apps already have the server's own TLS), so signing in from a browser outside needs no reverse proxy.
- Two-step sign-in (TOTP) for admin accounts.
- Listening on IPv6 by default.
- More languages for the web client and the apps, beside English and Russian.
- DLNA for televisions without a usable browser.
- Windows and macOS builds.
