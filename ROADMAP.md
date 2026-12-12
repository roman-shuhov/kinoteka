# Roadmap

What exists today is in the README. This is what is planned next, roughly in order.

## Apps

- **Android and Android TV** app (Kotlin, Media3/ExoPlayer) against the existing API: direct play of far more formats than a browser, surround passthrough.
- **iOS and tvOS** app (SwiftUI, AVPlayer).
- **Discovery** of the server on the local network (mDNS/DNS-SD), so apps need no address typed in. Where that finds nothing (another VLAN), a short code of lowercase letters that is the address itself, and a QR code, both shown in Settings.
- Sign-in in the apps, with the bearer tokens the API already hands out.
- Subtitle and audio renditions inside the HLS playlists, for the native players' own menus.

## Playback

- **Chromecast from any browser**: the server finds the devices on the home network and tells one what to play, and the page is only the remote control. (Safari can already send a film to an AirPlay device, and Chrome or Edge on a computer to a Chromecast.)
- **Stream copy**: when only the container or the audio is the problem (H.264 in MKV with DTS), remux instead of re-encoding the video.
- HEVC output (fMP4 HLS) for devices that decode it, to keep 4K HDR as it is.
- Burn-in of image-based subtitles (PGS, VobSub).
- Optional pre-conversion of a library in the background, for weak servers.
- Hardware decoding and scaling on VAAPI, and other encoders (NVENC, QSV, VideoToolbox).

## Library

- Watch history per account (sign-in exists; progress is still shared by everyone).
- Limiting an account to some libraries.
- A choice of quality for pulled extras, and a limit on how much disk they may take.
- Deleting a title's files from disk, behind a switch.
- A series' own poster and description from TMDB, and series sorted by their own name.
- Multi-part movies (`cd1`/`cd2`), disc folders, date-based episodes.
- Music libraries (albums and artists; theme music and soundtracks of films are already there).
- Saving fetched artwork, pulled extras and NFO files next to the media, to keep libraries portable.
- Photo maps from GPS data (offline tiles), faces and search by date.

## Server

- Container images for ARM (Raspberry Pi, ARM NAS boxes) beside the x86-64 one.
- Packages (`.deb`, `.rpm`) around the systemd install.
- Built-in HTTPS (your own certificate), so outside access needs no reverse proxy.
- Two-step sign-in (TOTP) for admin accounts.
- Listening on IPv6 by default.
- Russian (and other) translations of the web client.
- DLNA for televisions without a usable browser.
- Windows and macOS builds.
