# StinkerFin

A fast, native [Jellyfin](https://jellyfin.org) client for Windows 11, written in Rust.

- **Plays the original file.** Video goes through libmpv with FFmpeg, so HEVC, AV1, VP9, H.264, MPEG-2, VC-1, Dolby and DTS audio, and ASS, PGS and SRT subtitles play without the server converting them. If a file won't open, the app asks the server to convert it.
- **Hardware decoding, HDR and Dolby Vision** through mpv's Direct3D 11 output.
- **NVIDIA RTX.** The quality menu in the player has switches for RTX upscaling, which sharpens video smaller than the window, and RTX HDR, which turns normal video into HDR when HDR is on in Windows. They need an RTX card, and may have to be turned on in the NVIDIA app too, under System > Video. Video that is HDR already stays as it is.
- **Light on resources.** The interface is drawn by the graphics card, only redraws when something changes, and lays out only what is on screen.
- Continue watching, next up, resume, favorites, search, filters, seasons and episodes, collections, music albums, seek previews, chapters, audio and subtitle choice before playing, skip intro and credits, automatic next episode, Discord status, requests through Seerr with a page that shows how far downloads are, casting to other devices, SyncPlay, a home page you can arrange and color, actor pages, IMDb and Rotten Tomatoes scores, Quick Connect, and server discovery.

Not supported yet: live TV, photos, books, and downloads for offline use.

## Keyboard

| Key | Action |
|---|---|
| Space, K | Pause or play |
| ← → / J L | Skip 10 s / 30 s |
| ↑ ↓, M | Volume, mute |
| F, F11 | Full screen |
| P | Mini player that stays above other windows |
| A, C, Q | Audio, subtitle and quality menus. ↑ ↓ and Enter pick from an open menu |
| S, N | Skip intro, next episode |
| Z, X | Show subtitles earlier or later |
| I | Playback details |
| Esc | Close menu, leave full screen, stop |
| Ctrl+F, F5 | Search, reload (while browsing) |

## Home page

"Customize" at the top right of the home page changes what is at the top (a suggestion, what you were watching, or nothing), which rows are shown and in what order, the poster size, and the app's colors. Suggestions are titles you haven't watched, from your own library except for the last row:

- At the top, 16 of them to click through with the arrows, the dots, or the left and right arrow keys, starting with the genres you watch most.
- "Because you watched ...": titles similar to the last ones you watched.
- "More ...": your favorite genres.
- "Top rated, not seen yet".
- "Not in your library yet", with Seerr: titles to request that go with what you watched.

The rows stay the same until you finish watching something else.

## Requests with Seerr

1. In Seerr, copy the API key from Settings > General.
2. In StinkerFin, enter the server address and that key in Settings > Seerr, and press Connect.

"Requests" then appears in the sidebar, and searches also list titles that aren't in your library. When you request something, you can pick one of the quality profiles that Radarr or Sonarr offers through Seerr. "Default" leaves the choice to Seerr. 4K servers set up in Seerr are listed too. Seerr lets only administrators and users with its "Advanced Requests" permission choose a profile, and 4K needs its own permission. Everyone else sees just what they may use.

Requests are made as the Seerr user linked to your Jellyfin account, so your limits and approvals apply. If there is no such user, they are made as the owner of the key. The key gives full control of Seerr. It is encrypted for your Windows account. Posters on these pages come from image.tmdb.org.

"Downloads" in the sidebar shows how far requested titles are, with the size and the time left. The numbers come from the download queues of Radarr and Sonarr, which Seerr reads once a minute if "Enable Scan" is on for that server in Seerr's settings. You see your own requests, or everyone's if Seerr lets you view them.

## Cast to device

"Cast to device" in the sidebar lists Chromecasts in your network and other Jellyfin apps where you are signed in, such as Jellyfin on a TV. Pick one, and what you play starts there, with controls at the bottom of the window. The cast button in the player moves what you are watching to a device, and "Continue on this computer" brings it back.

- The device gets the video straight from your server, so it must be able to reach the server's address. A Chromecast can't use names that only your home network knows, so the app gives it the server's IP address instead where the connection isn't encrypted.
- A Chromecast gets your access token, as with Jellyfin's own web app, because its Jellyfin app needs that to play. Chromecasts have no certificate that could be checked, so only use this in a network you trust.

## SyncPlay

"SyncPlay" in the sidebar starts a group or joins one. Whatever someone in the group plays, pauses or skips to happens for everyone, also for members who use other Jellyfin apps. If a connection is slow, the others wait. Closing the player keeps you in the group without holding up the others, and "Watch with the group" takes you back in. The server's administrator decides who may use SyncPlay.

## Discord status

1. Create an application named StinkerFin at <https://discord.com/developers/applications>. Friends see "Watching" and this name.
2. Copy its Application ID into Settings > Discord and switch on "Show what I'm watching".
3. Keep the Discord desktop app running, with activity sharing on in its Activity Privacy settings.

Only the title, episode and time are shared. Posters are left out, because showing them would reveal your server's address.

## Scores and biographies

- **IMDb** scores come from the [file IMDb publishes for personal use](https://datasets.imdbws.com/), about 8 MB. The app downloads it when you first open a title and renews it weekly, so IMDb doesn't learn what you look at.
- **Rotten Tomatoes** scores come from your server when it has them. For the rest, get a free key at <https://www.omdbapi.com/apikey.aspx> and paste it into Settings > Scores. OMDb is then asked about each title you open.
- **Biographies** come from your server. If it has none, the app asks Wikipedia for the person's name.

Scores need the title to have an IMDb number on your server.

On the pages of titles to request, Seerr looks up the scores: IMDb and Rotten Tomatoes for movies, Rotten Tomatoes for shows. No OMDb key is needed there. What Seerr doesn't find comes from the sources above.

## Updates

StinkerFin looks for a newer release of this repository when it starts, and offers it in the sidebar. It downloads the installer, compares its checksum with the one GitHub lists, installs it and opens again.

To publish a version, raise it in `Cargo.toml`, push, and run Actions > Release > Run workflow on GitHub. While the repository is private, the app needs a token to see the releases: create a [fine-grained token](https://github.com/settings/personal-access-tokens/new) that has only this repository and only "Contents: Read-only", and paste it in Settings > Updates.

## Building

The installer is built on Linux (or WSL):

```sh
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64 nsis p7zip-full curl
packaging/build.sh      # writes dist/StinkerFin-Setup-<version>.exe
```

`cargo test` runs the unit tests. On Linux, `cargo run` works for development when `libmpv2` is installed.

## Code map

| File | What it does |
|---|---|
| `src/api.rs` | Jellyfin HTTP client, data model, device profile |
| `src/mpv.rs` | libmpv bindings and event thread |
| `src/player.rs` | Playback session, controls, progress reports |
| `src/ass.rs` | Draws the controls as vector shapes inside mpv |
| `src/discord.rs` | Discord status over the local pipe |
| `src/seerr.rs` | Seerr HTTP client for requests |
| `src/cast/` | Playing on other Jellyfin apps and Chromecasts |
| `src/syncplay/` | Watching together: the group's websocket, clock and timing |
| `src/web.rs` | Scores and biographies from public websites |
| `src/images.rs` | Artwork loading, disk cache, texture budget |
| `src/app.rs`, `src/ui/` | Navigation and pages |

mpv renders into a child window of the app and also draws the controls. That keeps Direct3D 11, HDR and zero-copy decoding available, which mpv's embedding API for other renderers does not offer.

## Troubleshooting

- `STINKERFIN_RENDERER=opengl` draws the interface with OpenGL instead of Direct3D 12. The app also switches by itself when Direct3D 12 isn't available.
- `STINKERFIN_MPV_LOG=<file>` writes a player log. **It contains your access token**, so remove that before sharing it.
- `STINKERFIN_MPV_OPTIONS="hwdec=no;vo=gpu"` overrides mpv options.

Settings are in `%LOCALAPPDATA%\StinkerFin`. The access token and keys are encrypted for your Windows account.

## License

GPL-3.0-or-later. See [THIRD-PARTY.md](THIRD-PARTY.md) for bundled components.
