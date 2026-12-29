# Privacy policy

Effective December 29, 2026. It covers StinkerFin, the app for Windows that is published in this repository.

**In short:** the makers of StinkerFin receive no data from the app. There is no StinkerFin account or server, no advertising, no analytics, and no crash reports are sent. What the app knows stays on your PC, apart from what it exchanges with your own servers and the services listed below.

"We" are the maintainers of StinkerFin at <https://github.com/Saxndi-lab/StinkerFin>.

## What stays on your PC

StinkerFin keeps its data in `%LOCALAPPDATA%\StinkerFin`:

- The addresses and names of your Jellyfin servers, your user names, and an access token for each sign-in. Your password is sent to your server when you sign in and is never saved.
- Which titles you removed from "Next up", and the numbers of your requests in Seerr that aren't ready yet.
- Your settings, including the address and key of Seerr, a GitHub token, and an OMDb key, if you entered any.
- A random number that tells your server which device is signed in.
- Copies of artwork, so that pages open faster.
- Videos and subtitles that you download, and how far you watched them, until your server knows. You can choose another folder for the videos.
- IMDb's list of scores, OMDb's answers of the last two weeks, NVIDIA's libraries if you asked for them, an update that is about to be installed, and prepared graphics programs (shaders).
- From version 0.5.2 on, a short log of the last start, and of the last crash with the error behind it. They aren't sent anywhere.

The access tokens, the Seerr key and the GitHub token are encrypted for your Windows account. Everything else there isn't, including the OMDb key, so anyone who can open your Windows account's files can read it.

StinkerFin also saves its installation and its name for notifications in the Windows registry and, with an NVIDIA card, a profile for itself in NVIDIA's driver, which keeps RTX HDR for games off the app.

## What is sent, and to whom

Whoever you connect to sees your IP address, as with any connection on the internet. Beyond that:

| Who | When | What they receive |
|---|---|---|
| **Your Jellyfin server** | Whenever you use the app | Your sign-in, the name of your PC, the random device number, the app's version, and what you do there: what you open, search, play, rate or mark, and how far you watched |
| **Your Seerr server** | Only if you connect it in the settings | Your key, your searches and requests, and which Seerr user they are for |
| **TMDB** (image.tmdb.org) | On pages with titles to request through Seerr | Which posters and pictures of the cast are loaded, and so which titles you look at there |
| **Metadata services of your server**, such as TMDB, fanart.tv or TheTVDB | On the page to change a title's artwork | Which pictures are loaded, and so for which title |
| **IMDb** (datasets.imdbws.com) | When you open a title that has an IMDb number, or see it in the List layout, at most about once a week | Nothing about the title. The app fetches the list of all scores |
| **OMDb** (omdbapi.com) | Only if you enter an OMDb key, when you open a title or see it in the List layout | Your key and the title's IMDb number |
| **Wikipedia** (en.wikipedia.org) | When you open a person your server has no biography for | The person's name |
| **GitHub** (api.github.com) | At the start and twice a day, unless you switch off update checks, and when you download an update | The app's name, and your token if you entered one |
| **NVIDIA** (pypi.nvidia.com) | Only if you ask for NVIDIA's libraries in the player's RTX menu | The app's name, and which file is fetched |
| **Discord**, through its app on your PC | Only if you switch on "Show what I'm watching" | The title, the episode, and the time. Discord shows it to others according to your settings there |
| **A device you cast to** | Only when you choose it | What to play, your server's address, and for a Chromecast also your access token, because its Jellyfin app needs it. The Chromecast loads that app from the internet |
| **Others in a SyncPlay group** | Only while you are in one | Through your server: your user name, and what you play, pause or skip |

To find devices, the app asks your local network for Jellyfin servers on the sign-in page and for Chromecasts on the cast page.

Links to websites, such as IMDb, Rotten Tomatoes or a trailer at YouTube, open in your browser, where those sites' own rules apply.

Your Jellyfin and Seerr servers are run by you or by someone you know, and that person decides what is kept there. Ask them about it. For the other services, see the policies of [TMDB](https://www.themoviedb.org/privacy-policy), [IMDb](https://www.imdb.com/privacy), [OMDb](https://www.omdbapi.com/legal.htm), [Wikipedia](https://foundation.wikimedia.org/wiki/Policy:Privacy_policy), [GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement), [NVIDIA](https://www.nvidia.com/en-us/privacy-policy/), [Discord](https://discord.com/privacy) and [Google](https://policies.google.com/privacy).

## Your choices

- **Update checks, Discord, Seerr and OMDb** can be switched off or emptied in the settings.
- **Signing out** removes the saved sign-in from your PC and tells your server to end it. Downloads, artwork and the other settings stay.
- **Downloads** can be deleted in the app, under "On this PC".
- **Uninstalling** removes the app's settings, sign-ins and stored files. Version 0.5.1 and earlier leave IMDb's list of scores, prepared shaders, the driver profile and entries that Windows made about the app. From 0.5.2 on, those are removed as well. Videos in a folder that you chose yourself stay until you delete them.

We hold no data about you from the app, so there is nothing we could look up, correct, hand over or delete. For what your server or another service holds, contact whoever runs it.

## When you visit this repository

GitHub runs these pages and the downloads, under its own privacy statement. We see what you post here, such as issues, and so can everyone else. Please leave out passwords, tokens and server addresses. The player log described in the README contains your access token, so remove that before you share it.

## Changes and questions

If the app starts to handle data differently, this page changes with it, and its [history](https://github.com/Saxndi-lab/StinkerFin/commits/main/PRIVACY.md) shows how. For questions, open an [issue](https://github.com/Saxndi-lab/StinkerFin/issues).
