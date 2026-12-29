<img src="assets/icon-large.png" width="112" alt="">

# StinkerFin

A fast, native [Jellyfin](https://jellyfin.org) client for Windows 11, written in Rust.

- **Plays the original file.** Video goes through libmpv with FFmpeg, so HEVC, AV1, VP9, H.264, MPEG-2, VC-1, Dolby and DTS audio, and ASS, PGS and SRT subtitles play without the server converting them. If a file won't open, the app asks the server to convert it.
- **Hardware decoding, HDR and Dolby Vision** through mpv's Direct3D 11 output.
- **NVIDIA RTX.** Frame generation up to 6x and RTX HDR, in the player's own RTX menu. See [NVIDIA RTX](#nvidia-rtx).
- **The same kind of features on AMD and other cards**, with the open model RIFE. See [AMD and other cards](#amd-and-other-cards).
- **Couch mode** for a TV and a gamepad. See [Couch mode](#couch-mode).
- **Downloads for offline use**, with progress that goes back to the server later.
- **Light on resources.** The interface is drawn by the graphics card, only redraws when something changes, and lays out only what is on screen.
- Continue watching, next up, resume, favorites, search, filters, seasons and episodes, collections, music albums, seek previews, chapters, audio and subtitle choice before playing, skip intro and credits, automatic next episode, Discord status, requests through Seerr with a page that shows how far downloads are, casting to other devices, SyncPlay, a home page you can arrange and color, actor pages, IMDb and Rotten Tomatoes scores, a page to pick other artwork for a title, Quick Connect, and server discovery.

Not supported yet: live TV, photos, and books.

## Keyboard

| Key | Action |
|---|---|
| Space, K | Pause or play |
| ← → / J L | Skip 10 s / 30 s |
| ↑ ↓, M | Volume, mute |
| F, F11 | Full screen |
| P | Mini player that stays above other windows |
| A, C, Q, R | Audio, subtitle, quality and RTX menus. ↑ ↓ and Enter pick from an open menu |
| O | A menu that leads to all the others |
| S, N | Skip intro, next episode |
| Z, X | Show subtitles earlier or later |
| I | Playback details |
| Esc | Close menu, leave full screen, stop |
| Ctrl+F, F5 | Search, reload (while browsing) |
| F10 | Couch mode (while browsing) |

## Couch mode

F10, "Couch mode" in the sidebar, or Start on a gamepad makes everything larger and fills the screen. Settings can start the app this way. Everything works with a gamepad, or with the arrow keys, Enter and Esc of a keyboard or remote control. The gamepad also works outside of couch mode.

| Gamepad | While browsing | In the player |
|---|---|---|
| D-pad, left stick | Move around | Skip 10 s, volume, move in menus |
| A | Open | Pause or play, choose |
| B | Back | Close the menu, stop |
| X | More for a title: play, watched, favorite, download | Subtitles |
| Y | Search | Skip intro or go to the next episode when offered, else audio |
| LB, RB | Three lines up or down | Skip 30 s |
| Start | Couch mode on or off | Menu with everything else |
| Select | | RTX menu |

A on a text field opens a keyboard on the screen.

## NVIDIA RTX

"RTX" in the player (or R) opens a menu with:

- **Frame generation** at 2x, 4x or 6x. RTX 40 and 50 cards use NVIDIA's, which older cards can't run. RTX 20 and 30 cards use the open model RIFE instead, which comes with the app. It is heavier, so start with 2x, and choose "Fast" under "Quality" if the frame rates say that it is too much for the card. "Method" switches newer cards to RIFE as well. 24 frames a second become 48, 96 or 144. Frames beyond what the screen shows in a second are lost, and the menu says so.
- **RTX HDR**, which turns normal video into HDR while HDR is on in Windows.
- **Show frame rates**, a small display with the original frame rate and the measured new one.

NVIDIA's frame generation needs a part of NVIDIA's Video Effects SDK (187 MB) and driver 570.65 or later. RTX 20 and 30 cards don't need it. The app downloads it from NVIDIA once you accept NVIDIA's license in the menu, checks it, and keeps it in `%LOCALAPPDATA%\StinkerFin\nvidia`. If something doesn't work on your card, the menu says why, and the rest goes on.

## AMD and other cards

NVIDIA's libraries only run on RTX cards. On all others, the button is called "AI" and opens "Enhance video", where other methods do the same jobs. All of it comes with the app.

- **Frame generation** at 2x, 4x or 6x with RIFE, on any card with Vulkan.
- **Normal video to HDR**, while HDR is on in Windows. The player does this with a fixed formula, not with AI as RTX HDR does.

## Offline use

The download button on a page, or in the menu of a title, keeps the original file on this PC. "On this PC" in the sidebar lists what is there, and plays it without the server. What you watch is reported once the server can be reached again.

## Home page

"Customize" in the sidebar opens next to whichever page you are on. It changes what is at the top (a suggestion, what you were watching, or nothing), which rows are shown and in what order (drag them, or use the arrows), the poster size, and the app's colors. Suggestions are titles you haven't watched, from your own library except for the last row:

- At the top, 16 of them to click through with the arrows, the dots, or the left and right arrow keys, starting with the genres you watch most. The next one comes by itself every 10 seconds, unless you switch that off in "Customize".
- "Because you watched ...": titles similar to the last ones you watched.
- "More ...": your favorite genres.
- "Top rated, not seen yet".
- "Not in your library yet", with Seerr: titles to request that go with what you watched.

The rows stay the same until you finish watching something else.

A right-click on a title in "Next up" can remove it from there. Jellyfin has no such function, so the app remembers it on this PC only. The show comes back once you watch on, or with the button in Settings > Browsing.

Under "Titles", the same menu changes how titles are laid out: as a grid, wide pictures, posters only, a list with descriptions, or a carousel, which the mouse wheel and the arrow keys turn. The rows of the home page can be a grid or a list too.

Libraries can be filtered by genre, release date, rating and run time, and so can the lists to request from.

In a large library, "Scroll speed" in Settings > Browsing makes the mouse wheel and touchpad go up to 8 times as far.

## Requests with Seerr

1. In Seerr, copy the API key from Settings > General.
2. In StinkerFin, enter the server address and that key in Settings > Seerr, and press Connect.

"Requests" then appears in the sidebar, with what is trending and popular, anime included, under "Discover", and with your own requests. "See all" opens a whole list, and resting the mouse on a title for a second shows its description and scores, unless you switch that off in "Customize". Searches also list titles that aren't in your library. When you request something, you can pick one of the quality profiles that Radarr or Sonarr offers through Seerr. "Default" leaves the choice to Seerr. 4K servers set up in Seerr are listed too. Seerr lets only administrators and users with its "Advanced Requests" permission choose a profile, and 4K needs its own permission. Everyone else sees just what they may use.

Requests are made as the Seerr user linked to your Jellyfin account, so your limits and approvals apply. If there is no such user, they are made as the owner of the key. The key gives full control of Seerr. It is encrypted for your Windows account. Posters on these pages come from image.tmdb.org.

The page of a title to request also has its trailer, the cast and crew, the platform it was released on, and the release country.

Windows tells you when something you requested can be watched, while the app is open or the next time it opens. The switch for it is in Settings > Seerr.

"Downloads" in the sidebar shows how far requested titles are, with the size and the time left. The numbers come from the download queues of Radarr and Sonarr, which Seerr reads once a minute if "Enable Scan" is on for that server in Seerr's settings. You see your own requests, or everyone's if Seerr lets you view them.

## Cast to device

"Cast to device" in the sidebar lists Chromecasts in your network and other Jellyfin apps where you are signed in, such as Jellyfin on a TV. Pick one, and what you play starts there, with controls at the bottom of the window. The cast button in the player moves what you are watching to a device, and "Continue on this computer" brings it back.

- The device gets the video straight from your server, so it must be able to reach the server's address. A Chromecast can't use names that only your home network knows, so the app gives it the server's IP address instead where the connection isn't encrypted.
- A Chromecast gets your access token, as with Jellyfin's own web app, because its Jellyfin app needs that to play. Chromecasts have no certificate that could be checked, so only use this in a network you trust.

## SyncPlay

"SyncPlay" in the sidebar starts a group or joins one. Whatever someone in the group plays, pauses or skips to happens for everyone, also for members who use other Jellyfin apps. If a connection is slow, the others wait. Closing the player keeps you in the group without holding up the others, and "Watch with the group" takes you back in. The server's administrator decides who may use SyncPlay.

## Discord status

Switch on "Show what I'm watching" in Settings > Discord. The Discord desktop app has to be running, with activity sharing on in its Activity Privacy settings.

Only the title, episode and time are shared. Posters are left out, because showing them would reveal your server's address.

## Trailers

"Trailer" first looks for a trailer on your server and plays it in the app. Otherwise it opens the one that Jellyfin or Seerr knows, which is nearly always at YouTube, in your browser. If there is none, it opens a search at YouTube.

## Scores and biographies

- **IMDb** scores come from the [file IMDb publishes for personal use](https://datasets.imdbws.com/), about 8 MB. The app downloads it when you first open a title or a list and renews it weekly, so IMDb doesn't learn what you look at.
- **Rotten Tomatoes** scores come from your server when it has them. For the rest, get a free key at <https://www.omdbapi.com/apikey.aspx> and paste it into Settings > Scores. OMDb is then asked about each title you open or see in a list, and its answers are kept for two weeks.
- **Biographies** come from your server. If it has none, the app asks Wikipedia for the person's name.

Scores need the title to have an IMDb number on your server.

On the pages of titles to request, Seerr looks up the scores: IMDb and Rotten Tomatoes for movies, Rotten Tomatoes for shows. No OMDb key is needed there. What Seerr doesn't find comes from the sources above.

## Updates

StinkerFin looks for a newer release of this repository when it starts and twice a day, and only says so in the sidebar and in Settings > Updates. "Download" there fetches the installer and compares its checksum with the one GitHub lists. "Install" then closes the app, installs the new version and opens it again. Neither happens by itself. "Patch notes" at the top of the settings lists what each version changed. "Tell me about updates" in the settings stops the app from looking.

To publish a version, raise it in `Cargo.toml`, describe it in `CHANGELOG.md`, and push to `main`, in a commit that doesn't change `.github/workflows`, because GitHub refuses to publish such a commit. GitHub then tests and builds it, starts it on a Windows machine, and publishes a release with that text and the installer as an `.exe` and a `.zip`. Actions > Release > Run workflow does the same by hand. While the repository is private, the app needs a token to see the releases: create a [fine-grained token](https://github.com/settings/personal-access-tokens/new) that has only this repository and only "Contents: Read-only", and paste it in Settings > Updates.

## Building

The installer is built on Linux (or WSL), with [rustup](https://rustup.rs) for the version of Rust that `rust-toolchain.toml` names:

```sh
sudo apt install mingw-w64 nsis p7zip-full curl cmake ninja-build
packaging/build.sh      # writes dist/StinkerFin-Setup-<version>.exe
```

`cargo test` runs the unit tests, and `packaging/try.ps1 <installer>` tries an installer on Windows. It uninstalls StinkerFin at the end, with its settings. On Linux, `cargo run` works for development when `libmpv2` is installed.

## Code map

| File | What it does |
|---|---|
| `src/api.rs` | Jellyfin HTTP client, data model, device profile |
| `src/mpv.rs` | libmpv bindings and event thread |
| `src/player.rs` | Playback session, controls, progress reports |
| `src/rtx/` | Frame generation: a filter in mpv that runs NVIDIA's libraries or RIFE |
| `rife/` | `rife.dll`: frame generation for older cards, with ncnn and Vulkan |
| `src/couch.rs`, `src/pad.rs` | Couch mode, on-screen keyboard, gamepads |
| `src/offline.rs` | Videos on this PC, and progress for the server |
| `src/ass.rs` | Draws the controls as vector shapes inside mpv |
| `src/discord.rs` | Discord status over the local pipe |
| `src/seerr.rs` | Seerr HTTP client for requests |
| `src/cast/` | Playing on other Jellyfin apps and Chromecasts |
| `src/syncplay/` | Watching together: the group's websocket, clock and timing |
| `src/web.rs` | Scores and biographies from public websites |
| `src/images.rs` | Artwork loading, disk cache, texture budget |
| `src/app.rs`, `src/ui/` | Navigation and pages |
| `tools/nvidia-standin.c` | Stands in for NVIDIA's libraries, for testing without a card |

mpv renders into a child window of the app and also draws the controls. That keeps Direct3D 11, HDR and zero-copy decoding available, which mpv's embedding API for other renderers does not offer.

mpv has a filter for VapourSynth scripts. The app exports the few functions that filter needs and poses as VapourSynth, so frames pass through `src/rtx/` without VapourSynth or Python being installed.

## Troubleshooting

- `STINKERFIN_RENDERER=opengl` draws the interface with OpenGL instead of Direct3D 12. The app also switches by itself when Direct3D 12 isn't available.
- `STINKERFIN_MPV_LOG=<file>` writes a player log. **It contains your access token**, so remove that before sharing it.
- `STINKERFIN_MPV_OPTIONS="hwdec=no;vo=gpu"` overrides mpv options.
- `STINKERFIN_NVIDIA=<folder>` loads NVIDIA's libraries, or the stand-in, from there.
- `STINKERFIN_CARD=7.5` pretends that there is an RTX 20. 8.6 is an RTX 30, 8.9 an RTX 40 and 12.0 an RTX 50. `amd` is a card from AMD and `other` one from anybody else.
- `STINKERFIN_HDR=1` pretends that HDR is on in Windows, in debug builds.
- `STINKERFIN_RIFE=<folder>` loads `rife.dll` and its model from there, and `STINKERFIN_RIFE_CPU=1` lets it run without a graphics card, very slowly.
- `STINKERFIN_PAD=<file>` reads gamepad buttons from words added to a file, such as `Down A`.

Settings are in `%LOCALAPPDATA%\StinkerFin`. Access tokens and the Seerr key are encrypted for your Windows account, the OMDb key isn't.

## Privacy and terms

StinkerFin sends nothing to its makers. The [privacy policy](PRIVACY.md) lists what it stores and which services it contacts, and the [terms of service](TERMS.md) apply when you use it.

## License

GPL-3.0-or-later. See [THIRD-PARTY.md](THIRD-PARTY.md) for bundled components.
