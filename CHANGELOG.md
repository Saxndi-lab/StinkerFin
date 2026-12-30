# Changelog

What changed for people who use the app, newest version first. The section of a version is
the text of its release page. Headings, where there is something to say: Added, Changed, Fixed,
Removed, and Known limits. The release pages of versions before 0.5.0 were added afterwards.

## 0.5.7 (2026-12-30)

This version has no new features. The code of the whole app was gone over for faults.

### Fixed
- Jellyswarrm: the home page failed with "The server took too long to answer". To list what you started, and for the suggestions, Jellyswarrm 1.0 reads every title of all your servers. The app recognizes Jellyswarrm now and asks for shorter lists, so the page is there within seconds. A title that several of your servers have shows once under "Continue watching".
- Large libraries: the app waits up to two minutes for a library or a search instead of 30 seconds, because Jellyswarrm needs that long when many titles come from servers far away.
- Playback: when the connection to your server broke in the middle of a film, the app could take it for the end, mark the film as watched and go on with the next episode. It now keeps your place, tries again for a minute and a half, for example while the server restarts, and goes on where you were.
- Playback: the audio and subtitles you choose in the player also count for the next episodes, and your server remembers them for the title.
- Playback: changing the quality or the audio right after a jump went back to where you were before the jump. A title started from the beginning could go on at the old position when the server had to convert it.
- Playback: skipping while a title was still loading could take you to its beginning.
- Playback: holding a key such as Space or F no longer pauses or switches full screen over and over.
- Playback: closing the player just after a preview picture was shown at the seek bar could crash the app.
- Home page: one row that couldn't be loaded replaced the whole page with an error. The rest is there now.
- Libraries: sorted by "Random", some titles came twice and others were missing.
- Libraries: a part of a library that couldn't be loaded stayed empty. It is tried again after a few seconds.
- A power cut right after changing a setting could lose all settings and the sign-in.
- F5 also reloads the lists under "Requests", the scores and the video quality, and connects to Seerr again if that failed at the start.
- The notification that a request is ready got lost if Seerr didn't answer at that moment.
- Scores: a passing fault at OMDb was kept for two weeks as "no score". In lists, titles that IMDb doesn't know could hold up the scores of the others.
- SyncPlay: if the server's proxy doesn't allow live connections, joining went on forever. The app now says why it doesn't work.
- Quick Connect no longer gives up when the connection fails for a moment.
- Libraries: "Random" was hidden at the end of the list of orders, and an empty "Favorites" page spoke of filters that weren't set.
- Change artwork: the message after saving could name the wrong kind of picture.
- Downloads: removing a title just as its download failed could leave files behind.

### Changed
- Less work for the graphics card on the "Change artwork" page, and less for the processor in long lists with scores.

## 0.5.6 (2026-12-29)

### Added
- "Trailer" on the pages of movies, shows and episodes, on titles to request, and on the suggestions of the home page. A trailer that is a file on your server plays in the app. Others open at YouTube in your browser. If none is known, the button searches YouTube for it.
- Pages of titles to request show the cast and crew, the platform they were released on, the release country, and where they are streaming now.
- Windows tells you when something you requested can be watched. A click on the notification opens the title. This works while the app is open, or the next time it opens. Settings > Seerr has a switch for it, and a button that shows an example.
- Change the artwork of a title in your library: right-click it, or its poster or banner on its page, and choose "Change artwork". The page lists every picture that your server's metadata services have for it, by kind (title card, banner, wide card, logo and more) and by language. The change is made on your server, so all your devices and everyone who uses it see it, and it takes an administrator's account.
- The List layout shows the video quality and the scores from IMDb and Rotten Tomatoes in the line with the year, the length and the genres. For a show, the quality is that of its newest episode. Titles to request have the scores there too.
- Choose how much the List layout shows, under "Titles" in "Customize": 1 to 6 rows for each heading on the home page and "Discover", and up to 4 titles side by side, there and in libraries.
- "Patch notes" in Settings shows what is new in this version, and in all versions before it.

### Changed
- "Customize" moved from the home page to the sidebar, so it is there on every page. It opens next to the page you are on, and the page moves aside, so you see what changes.
- The subtitles are chosen below the audio on a title's page, instead of next to it.
- Scores from OMDb are kept for two weeks, because a free key is only good for 1,000 questions a day. The app says so when they are used up.

### Fixed
- In a narrow window, the filters under "Discover" covered "Your requests", and the switches in Settings were outside the window.
- In the List layout, "Because you watched" on the home page had no descriptions.
- In a narrow window, the filters of a library covered its name.
- In a low window, "Couch mode" and "Settings" were missing at the bottom of the sidebar. It scrolls now.

## 0.5.5 (2026-12-29)

### Added
- Layouts, under "Titles" in the "Customize" menu. Libraries, your requests and the lists behind "See all" can be a grid, a grid of wide pictures, posters only, a list with descriptions, or a carousel. The rows of the home page and "Discover" can scroll sideways as before, also with wide pictures, or be a grid or a list.
- Filters for release date, rating and run time, on "Discover", in the lists behind "See all", and in your libraries. They work together with the genre and the order in a library. "Trending" can't be filtered by run time, because Seerr doesn't say how long those titles are.

### Changed
- The "Customize" menu has three tabs: "Home page", "Titles" and "Colors".
- The preview of a title to request shows after 1 second instead of 2.

## 0.5.4 (2026-12-29)

### Added
- Right-click a title in "Next up" and choose "Remove from Next up". The show comes back once you watch on, and Settings > Browsing has a button that brings all of them back. Jellyfin has no such function of its own, so this applies to the app on this PC, not to your other devices.
- The suggestions at the top of the home page change by themselves, every 10 seconds with a slow blend. They wait while the mouse is on the text or the buttons. "Customize" has a switch for it.
- "See all" next to Trending, Popular movies and Popular shows on the Requests page opens a grid that goes on as you scroll.
- "Popular anime" under "Discover", with shows and movies.
- Rest the mouse on a title to request for 2 seconds to see what it is about, with its scores from IMDb and Rotten Tomatoes. A click still opens its page. "Customize" on the home page has a switch for it.

### Changed
- The pages of movies and shows have a larger banner with the whole picture, like the home page. So do the pages of titles to request.
- "Discover" comes first on the Requests page, before "Your requests".

## 0.5.3 (2026-12-29)

### Added
- "Scroll speed" in Settings > Browsing, up to 8 times as fast, for large libraries.
- Rows of the home page can be dragged into order in the "Customize" menu. The arrows are still there.

### Changed
- The banner on the home page is larger and shows the whole picture. Before, the top and bottom were cut off, and often a head with them.
- The pages of movies and shows keep the top of the picture in view too.
- The "Customize" menu has a new look: small previews for the banner, the poster size and the background, and two tabs, "Layout" and "Colors". "Deep black for OLED screens" is now the background "OLED black".
- The Requests page has two tabs. "Your requests" shows up to 30 of them instead of 12, and "Discover" has Trending, Popular movies and Popular shows.
- NVIDIA's frame generation needs a smaller download: 187 MB instead of 236 MB. RTX 20 and 30 cards don't need one any more. What the app no longer uses is deleted.

### Removed
- Upscaling, on all cards, with the noise removal and sharpening that belonged to it. The player still fits every video to the window. Frame generation, RTX HDR and HDR from normal video stay.

## 0.5.2 (2026-12-29)

### Changed
- A new icon: the fish, also in the sidebar and on the sign-in page.
- Updates only happen when you start them. The app tells you about a new version, "Download" fetches it, and "Install" installs it when it suits you. Before, one click did all of it and restarted the app as soon as the download was done.
- A downloaded update stays ready to install, even after the app was closed.
- Uninstalling removes everything: settings, sign-ins, downloads, the profile in NVIDIA's driver, a pin on the taskbar, and the entries that Windows keeps in the registry about the app and its setup. Only downloads in a folder that you chose yourself stay.
- If the app can't start or crashes, it says so and why, and keeps the details in crash.txt in its data folder. After a failed start, the next one leaves out what is most likely to cause trouble, such as DirectX 12.
- If the app stops while it makes extra frames, frame generation is off at the next start, so the same video doesn't stop it again.

### Fixed
- Frame generation could crash the app on AMD cards when "Method" was set to "AMD". That method is gone, because the part of the video player behind it has a flaw that isn't being fixed. AMD cards use RIFE now, which does 2×, 4× and 6×.
- The app closed again right after starting on Windows, in the first downloads of 0.5.0 and 0.5.1. A fault in a new version of the Rust compiler damaged them while they were built on GitHub. The build now stays on a version that works, and stops if a program has this damage.

## 0.5.1 (2026-12-29)

The first downloads of this version closed again right after starting on Windows. They were replaced with a working build on 2026-12-29. If yours doesn't open, download it again and install it over the old one.

### Added
- Upscaling, frame generation and HDR from normal video on AMD cards, and mostly on Intel and older NVIDIA cards too. The "AI" button in the player opens the menu. Upscaling uses AMD's FSR or the open AI model ArtCNN, frame generation uses RIFE or AMD's own.
- Several accounts and servers. Add them in Settings > Accounts and switch between them without signing in again. Each server keeps its own Seerr settings.
- "Deep black for OLED screens" under Customize > Background. Pages, panels, menus and the title bar are fully black with it.

### Changed
- The Discord status works without an Application ID of your own. Switch on "Show what I'm watching" in Settings > Discord, and that's it.

### Removed
- The field for the Application ID in the settings.

### Known limits
- The features for AMD cards haven't been tried on a real AMD card yet. Please report how they run on yours.
- AMD's own frame generation always doubles. For 4x and 6x the app uses RIFE, which is heavier.

## 0.5.0 (2026-12-28)

The first downloads of this version closed again right after starting on Windows. They were replaced with a working build on 2026-12-29. If yours doesn't open, download it again and install it over the old one.

### Added
- Frame generation for RTX 20 and 30 cards. NVIDIA's own only runs on RTX 40 and later, so older cards use the open model RIFE, which comes with the app.
- "Method" in the frame generation menu lets RTX 40 and 50 cards use RIFE as well.
- Releases on GitHub have this changelog, and a ZIP next to the installer.

### Changed
- The RTX menu detects the graphics card and only offers what it can do.
- RTX 20 and 30 cards download about 50 MB from NVIDIA instead of 236 MB.

### Known limits
- RIFE is heavier than NVIDIA's frame generation and has not been tested on a real RTX 20 or 30 card yet. Start with 2×, and set "Quality" to "Fast" if the frame rate overlay says that it is too much for the card.

## 0.4.2 (2026-12-27)

### Added
- A switch in Settings > Video for the fix below.

### Fixed
- NVIDIA's RTX HDR for games could change the colors of the library when it was on for all programs. StinkerFin now switches it off for its own window.

## 0.4.1 (2026-12-27)

### Changed
- The app starts faster, and the home page, posters and videos load sooner.
- Downloaded movies and shows play with less memory.
- Posters that are out of sight take less graphics memory during a video.

### Fixed
- NVIDIA's effects kept running in the background after they were switched off, until the video ended.
- Looking for servers on the network slowed down the start, even when already signed in.

## 0.4.0 (2026-12-27)

### Added
- Downloads to this PC, with playback and progress without the server.
- An RTX menu of its own in the player, with named upscaling levels.
- NVIDIA frame generation at 2×, 4× and 6×, and an overlay with the original and the generated frame rate.
- Couch mode: a large full screen view for a gamepad, a remote control or the arrow keys, with an on-screen keyboard.

### Fixed
- Settings that can't be read no longer cost the sign-in.

## 0.3.2 (2026-12-27)

### Added
- Subtitle timing, and a search for more subtitles through the server's plugins.
- NVIDIA RTX upscaling and RTX HDR in the player.
- A mini player that stays above other windows.
- Suggestions on the home page for titles that can be requested.
- Updates from the releases on GitHub.

### Changed
- Tidefin is now called StinkerFin. The installer replaces Tidefin and keeps its settings and sign-in.

## 0.3.1 (2026-12-27)

### Added
- Arrows and dots to click through up to 16 suggestions at the top of the home page.
- More suggestion rows: because you watched, favorite genres, and top rated.

## 0.3.0 (2026-12-27)

### Added
- A downloads page with the progress of requested titles from Radarr and Sonarr.
- Casting to other Jellyfin apps and to Chromecasts.
- SyncPlay, to watch together with others.

## 0.2.5 (2026-12-27)

### Added
- IMDb and Rotten Tomatoes scores on titles that can be requested.

## 0.2.4 (2026-12-27)

### Added
- A choice of quality for requests, from the profiles in Seerr.

## 0.2.3 (2026-12-26)

### Added
- Requests for movies and shows through Seerr.
- A customizable home page, with a suggestion at the top.

## 0.2.2 (2026-12-26)

### Added
- Actor pages with a biography and their titles in the library.
- IMDb and Rotten Tomatoes scores, languages, file size and bitrate on the detail page.

## 0.2.1 (2026-12-26)

### Changed
- The streaming quality is now chosen in the player instead of the settings, and keeps the position, audio track and subtitles.

### Fixed
- Converted video played nothing when it was started partway through.

## 0.2.0 (2026-12-26)

### Added
- What you are watching as a status on Discord.
- Drop-downs for audio track and subtitles on the detail page.

## 0.1.0 (2026-12-26)

### Added
- The first version: sign-in with a password or Quick Connect, home page, libraries, search, detail pages and settings.
- A player with track menus, seek previews, intro skipping and progress sync.
