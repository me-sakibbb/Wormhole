<div align="center">

<img src="docs/logo.svg" width="112" alt="">

# Wormhole

A fast, free and open-source **IDM alternative for Windows**.<br>It downloads files, videos and torrents over many connections and tunes itself while it runs.

<a href="https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe"><img src="docs/download.svg" width="230" alt="Download for Windows"></a>

Windows 10 or 11, 64-bit · 8 MB · no administrator rights needed

[![Newest release](https://img.shields.io/github/v/release/me-sakibbb/Wormhole?style=flat-square&label=release&color=555)](https://github.com/me-sakibbb/Wormhole/releases/latest)
[![Checks](https://img.shields.io/github/actions/workflow/status/me-sakibbb/Wormhole/ci.yml?branch=main&style=flat-square&label=checks&color=555)](https://github.com/me-sakibbb/Wormhole/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-GPL--3.0-555?style=flat-square)](LICENSE)

[Website](https://me-sakibbb.github.io/Wormhole/) · [Install](#install) · [How to use it](#how-to-use-it) · [Benchmarks](#benchmarks) · [Comparison](#comparison) · [Questions](#common-questions) · [Contributing](#contributing)

</div>

![A 1.5 GB file is added and finishes within seconds, while the file map fills up](docs/demo.gif)

<sub>A real recording, not sped up. The file comes from a test server on the same PC that gives each connection 2.5 MB/s.</sub>

## Features
- Faster than IDM, FDM, JDownloader and aria2 in all 11 [tests](#benchmarks), and about four times as fast with large files from sites that limit each connection. The tests against [Gopeed, Motrix and AB Download Manager](#against-other-open-source-programs) also show where it is slower
- Downloads files, videos from web pages, HLS and DASH streams, and torrents
- Takes over downloads from Chrome and Edge
- Resumes after a pause, a lost connection or a crash
- Shows the speed over the whole download, and which part of the file is arriving
- Tells you about new versions and installs them with one click
- No adverts, no account, no tracking

## Install
1. [Download the installer](https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe) and run it.
2. The installer is not signed, so Windows may show "Windows protected your PC". Choose "More info", then "Run anyway". Each [release](https://github.com/me-sakibbb/Wormhole/releases) lists the SHA-256 of its installer, so that you can check your copy.
3. A short guide opens the first time. It covers the theme, the download folder, sorting by type, connecting Chrome or Edge, video tools and extra speed. You can skip it, and open it again from the top of Settings.

### Update
From version 0.3.0 on, Wormhole tells you when there is a new version, shows what is new and installs it when you press "Download and install". Unfinished downloads go on afterwards. To look for a new version yourself, or to turn this off, open Settings, "Updates". What changed is also listed in the [changelog](CHANGELOG.md).

With an older version, quit Wormhole from its icon beside the clock and run the new [installer](https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe).

After either way, press the reload button of the extension on the browser's extensions page.

## How to use it
### Downloads from the browser
When the browser hands over a download, the Wormhole window opens with it selected. Hold Alt while clicking a link to leave that download to the browser.

Videos show a "Download video" button while they start and while the pointer moves over them. It can be turned off in the extension's popup, for all sites or for one.

### Videos and torrents
| Type | How to start it | Notes |
|---|---|---|
| HLS and DASH streams | Press "Download video" on the video, or pick it in the extension's popup. Or paste the `.m3u8` or `.mpd` address | Live broadcasts, copy-protected streams and streams that change format part-way are refused |
| Video pages such as YouTube | Press "Download video" on the video, paste the address, or use "Find the video on this page" in the popup | Needs yt-dlp and Deno: Settings, "Videos and torrents", "Install" next to "Video tools". Site terms may restrict downloading |
| Torrents | Paste a magnet link or `.torrent` address, or open a torrent file | Web seeds are used together with peers. Parts are shared while downloading, never afterwards |

Joining separate picture and sound needs ffmpeg. An installed copy on PATH is used; otherwise "Install" next to "Video tools" fetches one.

### Quality and subtitles
The arrow beside "Download video" lists the qualities and subtitle languages of that video, and "Sound only". "Add download" shows the same choices once you paste a link to a video. Without a choice, Settings decides.

Subtitles are saved as `.srt` files next to the video, and move with it. The languages you pick are remembered for later videos. Automatic subtitles are marked, because they contain mistakes; machine translations are not listed.

### Videos that need a login
Some videos are shown only to people who are logged in, or to some of them. If you can watch one in your browser, download it with the button on the video or from the extension's popup. Wormhole first asks without your login and uses it only if the site refuses. The login goes to that site alone, is stored encrypted, and is deleted when the download is finished. The site can then tell that the download came from your account. Addresses pasted into the app are always tried without a login, and so are videos from private windows.

### Changing the folder
Right-click a download, then choose "Change folder". It carries on undisturbed, and the file moves when it is complete. Finished files move at once.

### Speed graph
![The download list, with the speed, file map and servers of one download beside it](docs/screenshot.png)

Click a download to see its speed. While it runs, the graph shows the last minute; afterwards it shows the whole download without pauses. Downloads made before this was added have no graph.

### Extra routes
Wormhole can fetch one file over several routes at once and gives most of the work to the fastest.

| Route | Default | Notes |
|---|---|---|
| Every address of the server | On | |
| Mirrors | On | From Metalink files, `Link: rel=duplicate` headers, or added by hand. Used only if a checksum or strong ETag proves the file is identical |
| All networks at once | Off | Only helps while the PC is on two networks. Can use up mobile data |
| Public DNS lookup for more servers | Off | Tells four DNS services which sites you use |
| HTTP/2 and HTTP/3 | Off | No measurable gain in tests |
| Your own proxies | Off | HTTP and SOCKS5 |

"Network check" looks for Windows settings that limit speed. It changes nothing without a click and administrator approval.

## Limits
- Some sites allow only a few requests per link. The first download from such a site can fail; Wormhole then remembers the site and uses one connection there. Get a new link and try again.
- Copy protection (DRM) is not removed, and checks against bots are not circumvented.
- Only download what you are allowed to. Some sites forbid it in their terms.

## Benchmarks
Wormhole finished first in all 11 tests against IDM, Free Download Manager (FDM), JDownloader and aria2.

- **Sites that limit the speed of each connection**, as many do: a 3 GB file took 11.6 s. The next fastest, IDM, needed 48.4 s.
- **Your own internet connection is the limit:** the lead is small, because no program can go faster than the line.
- **Nothing limits the speed:** a 3 GB file took 2.6 s. The next fastest, JDownloader, needed 4.5 s.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/benchmark-dark.svg">
  <img src="docs/benchmark-light.svg" alt="Bar charts of the download times in the table below">
</picture>

| 100 MB file, unless noted | Wormhole | aria2 | FDM | JDownloader | IDM |
|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **1.9 s** | 2.7 s | 3.1 s | 3.1 s | 7.9 s |
| Same, with a 1 GB file | **5.3 s** | 25.6 s | 27.0 s | 21.5 s | 20.8 s |
| Same, with a 3 GB file | **11.6 s** | 75.5 s | 80.3 s | 61.5 s | 48.4 s |
| Same, with 100 ms delay | **2.3 s** | 2.9 s | 4.2 s | 3.5 s | 8.7 s |
| Same, and connections keep breaking | **1.9 s** | 2.7 s | 3.9 s | 4.1 s | 8.1 s |
| Same, and 1 in 5 connections is very slow | **2.2 s** | 4.3 s | 4.7 s | 21.0 s | 9.6 s |
| Same, and at most 6 connections | **7.1 s** | 7.7 s | 10.2 s | 42.0 s | 10.7 s |
| Your own connection is the limit (100 Mbit/s) | **8.1 s** | 8.4 s | 9.3 s | 8.3 s | 12.3 s |
| Same, at 1 Gbit/s with a 1 GB file | **8.0 s** | 8.8 s | 8.4 s | 8.7 s | 12.6 s |
| Nothing limits the speed, 1 GB file | **1.0 s** | 4.5 s | 2.4 s | 2.1 s | 8.5 s |
| Nothing limits the speed, 3 GB file | **2.6 s** | 13.3 s | 18.3 s | 4.5 s | 21.3 s |

The last two rows show how fast the programs themselves are. They ran at up to 1.2 GB/s, far more than most internet connections can carry.

### Against other open-source programs
**These results are for the next version of Wormhole, which is not released yet.** AB Download Manager, Gopeed, Motrix and aria2 were measured on GitHub's computers on 29 December 2026, once as they are after installing and once with the most connections their settings allow. Wormhole kept its normal settings both times. All programs were already open, as they are in daily use.

- **As installed:** Wormhole was fastest in 22 of 25 tests, level in 2 and behind in 1.
- **Others at their maximum of 64 to 256 connections:** Wormhole was fastest in 21 of 25 tests, level in 3 and behind in 1.
- **Where it is behind:** on a full line with a distant server, AB Download Manager is up to 0.3 s faster. With 100 MB files from sites that limit each connection, its 256 connections can finish sooner than Wormhole's 128. With 256, Wormhole was faster in 2 of 11 tests, slower in 3 and about equal in the rest, so it stays at 128.
- **A full line:** no program can go faster than the line, so differences there are small.
- **3 GB files vary:** they took Wormhole between 2 and 23 s without a limit, depending on when Windows begins writing to the disk.

**As installed**

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.50 s** | 5.00 s | 2.52 s | 2.73 s | 40.0 s | 161 MB/s |
| Same, 1 GB | **3.41 s** | 50.0 s | 25.0 s | 28.4 s | 400.0 s | 148 MB/s |
| Same, 3 GB | **24.6 s** | 150.0 s | 75.0 s | 75.4 s | not finished | 130 MB/s |
| Same, 10 GB | **58.6 s** | 500.0 s | 250.0 s | 250.5 s | not finished | 166 MB/s |
| Limit of 1 MB/s per connection | **1.04 s** | 12.5 s | 6.26 s | 6.36 s | 100.0 s | 166 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.42 s** | 3.79 s | 2.80 s | 3.57 s | 30.0 s | 167 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.57 s** | 5.22 s | 2.98 s | 2.93 s | 40.1 s | 168 MB/s |
| Same, 3 GB | **11.1 s** | 150.2 s | 75.5 s | 75.6 s | not finished | 49 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.52 s** | 7.00 s † | 3.52 s | 2.77 s | not finished | 170 MB/s |
| Same, 3 GB | **18.9 s** | 239.4 s | 139.0 s | not finished | not finished | 164 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.79 s** | 11.0 s | 5.97 s | 25.2 s | 40.0 s † | 166 MB/s |
| Same, 3 GB | **23.6 s** | 200.3 s | 94.9 s | 107.6 s | not finished | 119 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.84 s** | 7.54 s | 10.4 s | 27.6 s | 40.0 s | 163 MB/s |
| Same, 1 GB | **66.7 s** | 67.9 s | 90.8 s | 75.1 s | 400.0 s | 164 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.02 s** | **7.99 s** | 8.04 s | 8.08 s | 8.52 s | 137 MB/s |
| Same, and the server is far away | 8.43 s | **8.30 s** | 9.34 s | 9.02 s | 9.15 s | 124 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.97 s** | 10.3 s | 13.9 s | 18.3 s | 14.6 s | 164 MB/s |
| Same, 10 GB | **80.2 s** | 101.0 s | 193.1 s | 140.1 s | 161.1 s | 94 MB/s |
| Nothing limits the speed, 1 GB | **0.48 s** | 8.08 s | 14.3 s | 12.6 s | 14.1 s | 156 MB/s |
| Same, 3 GB | **18.9 s** | 23.6 s | 58.9 s | 39.9 s | 45.5 s | 167 MB/s |
| Same, 10 GB | **62.7 s** | 80.5 s † | 164.4 s | 114.3 s | 118.0 s | 167 MB/s |
| Real site: kernel.org, 148 MB | **0.24 s** | 0.61 s | 1.84 s | 1.85 s | 2.33 s | 162 MB/s |
| Real site: Google, 87 MB | **0.41 s** | 0.69 s | **0.45 s** | 1.23 s | 1.34 s | 162 MB/s |
| Real site: Mozilla, 73 MB | **0.20 s** | 0.35 s | 0.64 s | 0.84 s | 1.06 s | 162 MB/s |
| Real site: Google, 1.2 GB | **2.79 s** | 10.4 s | 6.10 s | 15.9 s | 18.9 s | 165 MB/s |

<details>
<summary><b>With the most connections each program allows</b></summary>

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.49 s** | **0.46 s** | 0.99 s | 1.88 s | 2.81 s | 164 MB/s |
| Same, 1 GB | **3.54 s** | 14.0 s | 21.9 s | 11.8 s | 27.7 s | 157 MB/s |
| Same, 3 GB | **20.9 s** | 42.6 s | 63.9 s | 42.5 s | 79.3 s | 150 MB/s |
| Same, 10 GB | **61.2 s** | 104.7 s | 180.4 s | 119.0 s | 253.6 s | 155 MB/s |
| Limit of 1 MB/s per connection | 1.04 s | **0.72 s †** | 0.90 s | 2.62 s | 6.48 s | 168 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.43 s** | 5.23 s | 3.54 s | 3.65 s | 3.73 s | 166 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.55 s** | 0.98 s | 1.17 s | 2.02 s | 3.04 s | 152 MB/s |
| Same, 3 GB | **18.2 s** | 54.2 s | 40.4 s | 36.1 s | 75.8 s | 168 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.49 s** | 0.72 s | 0.88 s | 1.86 s | 2.83 s | 137 MB/s |
| Same, 3 GB | **11.4 s** | 41.2 s | 41.7 s | not finished | not finished | 132 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.93 s** | 2.14 s | 3.13 s | 4.28 s | 4.48 s | 159 MB/s |
| Same, 3 GB | **12.0 s** | 30.7 s | 43.4 s | 40.0 s | 94.7 s | 152 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.81 s** | 40.5 s † | 15.0 s | 12.9 s | 8.11 s | 158 MB/s |
| Same, 1 GB | **66.7 s** | 112.4 s † | 115.5 s | 368.6 s | 75.3 s | 159 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.01 s** | 8.38 s | **8.02 s** | 8.56 s | **8.05 s** | 84 MB/s |
| Same, and the server is far away | **8.45 s** | **8.47 s** | 9.38 s | 8.89 s | 9.23 s | 138 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.99 s** | 11.9 s | 11.9 s | 17.3 s | 16.0 s | 165 MB/s |
| Same, 10 GB | **80.3 s** | 150.5 s | 159.1 s | 142.8 s | 168.1 s | 163 MB/s |
| Nothing limits the speed, 1 GB | **0.76 s** | 16.2 s | 10.3 s | 13.4 s | 13.7 s | 162 MB/s |
| Same, 3 GB | **1.67 s** | 29.1 s | 42.0 s | 36.4 s | 41.8 s | 166 MB/s |
| Same, 10 GB | **60.6 s** | 103.7 s | 149.4 s | 116.5 s | 124.9 s | 167 MB/s |
| Real site: kernel.org, 148 MB | **0.62 s** | 3.64 s | 1.90 s | 2.81 s | 2.48 s | 166 MB/s |
| Real site: Google, 87 MB | **0.78 s** | 6.02 s | 0.91 s | 2.57 s | 1.63 s | 166 MB/s |
| Real site: Mozilla, 73 MB | **0.55 s** | 1.06 s | 1.07 s | 1.09 s | 1.14 s | 166 MB/s |
| Real site: Google, 1.2 GB | **5.07 s** | 55.3 s | 8.55 s | 17.5 s | 21.4 s | 165 MB/s |

AB Download Manager 256, Gopeed 256, Motrix 64, aria2 16. Wormhole 128, its normal setting.

</details>

<details>
<summary><b>When starting the program counts too</b></summary>

This is how earlier results were measured. AB Download Manager has no command line, so it was already open and has an advantage here. Wormhole was fastest in 20 of 25 tests, level in 2 and behind in 3 with the others as installed, and fastest in 20 of 25 tests, level in 1 and behind in 4 with the others at their maximum.

**As installed**

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.49 s** | 4.98 s | 2.65 s | 2.73 s | 40.0 s | 168 MB/s |
| Same, 1 GB | **3.42 s** | 50.0 s | 25.2 s | 28.7 s | 400.0 s | 160 MB/s |
| Same, 3 GB | **19.9 s** | 150.0 s | 76.2 s | 75.4 s | not finished | 146 MB/s |
| Same, 10 GB | **59.0 s** | 500.0 s | 250.2 s | 250.4 s | not finished | 167 MB/s |
| Limit of 1 MB/s per connection | **1.09 s** | 12.5 s † | 6.50 s | 6.47 s | 100.0 s | 119 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.45 s** | 3.79 s | 2.91 s | 3.96 s | 30.0 s | 168 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.56 s** | 5.19 s | 3.11 s | 2.90 s | 40.1 s | 165 MB/s |
| Same, 3 GB | **11.2 s** | 150.2 s | 75.6 s | 75.4 s | not finished | 166 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.58 s** | 7.02 s | 3.71 s | 2.88 s | not finished | 151 MB/s |
| Same, 3 GB | **17.8 s** | 246.7 s | 139.4 s | not finished | not finished | 125 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.69 s** | 11.0 s | 6.33 s | 25.2 s | 40.0 s † | 120 MB/s |
| Same, 3 GB | **11.8 s** | 200.4 s | 94.1 s | 107.7 s | not finished | 118 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.82 s** | 7.55 s | 15.1 s | 27.6 s † | 40.1 s | 170 MB/s |
| Same, 1 GB | **66.7 s** | 68.0 s | 76.7 s | 87.7 s | 400.0 s | 166 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.03 s** | **7.99 s** | 8.27 s | 8.12 s | 8.53 s | 170 MB/s |
| Same, and the server is far away | 8.46 s | **8.15 s** | 9.36 s | 8.79 s | 8.99 s | 168 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.99 s** | 10.7 s | 15.3 s | 18.4 s | 16.8 s | 160 MB/s |
| Same, 10 GB | **80.1 s** | 98.5 s | 176.7 s | 138.6 s | 144.4 s | 169 MB/s |
| Nothing limits the speed, 1 GB | **0.66 s** | 7.67 s | 12.9 s | 13.2 s | 14.9 s | 162 MB/s |
| Same, 3 GB | **17.6 s** | 17.7 s | 37.9 s | 33.4 s | 37.1 s | 166 MB/s |
| Same, 10 GB | **63.0 s** | 65.0 s | 148.2 s | 113.8 s | 127.5 s | 163 MB/s |
| Real site: kernel.org, 148 MB | **0.41 s** | **0.41 s** | 1.60 s | 1.97 s | 2.26 s | 167 MB/s |
| Real site: Google, 87 MB | 1.19 s | **0.63 s** | 1.16 s | 1.83 s | 1.99 s | 167 MB/s |
| Real site: Mozilla, 73 MB | 0.44 s | **0.23 s** | 0.81 s | 1.12 s | 1.10 s | 167 MB/s |
| Real site: Google, 1.2 GB | **3.95 s** | 10.7 s | 6.09 s | 16.1 s | 19.7 s | 164 MB/s |

**With the most connections each program allows**

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | 0.49 s | **0.29 s** | 1.89 s | 2.03 s | 3.14 s | 118 MB/s |
| Same, 1 GB | **3.88 s** | 11.2 s | 17.7 s | 17.5 s | 28.6 s | 120 MB/s |
| Same, 3 GB | **10.5 s** | 27.5 s | 42.0 s | 43.4 s | 77.8 s | 167 MB/s |
| Same, 10 GB | **59.6 s** | 174.3 s | 167.0 s | 121.9 s | 251.8 s | 162 MB/s |
| Limit of 1 MB/s per connection | 1.06 s | **0.67 s** | 1.45 s | 2.73 s | 6.53 s | 154 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.46 s** | 3.83 s | 4.63 s | 3.69 s | 3.79 s | 166 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | 0.56 s | **0.50 s †** | 1.23 s | 2.04 s | 3.06 s | 167 MB/s |
| Same, 3 GB | **12.0 s** | 39.6 s | 39.3 s | 39.9 s | 78.1 s | 168 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.54 s** | 2.15 s | 1.20 s | 1.78 s | 2.85 s | 169 MB/s |
| Same, 3 GB | **10.6 s** | 48.9 s | 43.6 s | not finished | not finished | 151 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.78 s** | 2.16 s | 3.30 s | 4.41 s | 6.73 s | 83 MB/s |
| Same, 3 GB | **12.0 s** | 33.2 s | 47.0 s | 44.6 s | 94.9 s | 171 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.86 s** | 40.7 s † | 15.1 s | 12.5 s | 23.1 s † | 163 MB/s |
| Same, 1 GB | **66.9 s** | 106.9 s † | 110.6 s | 368.6 s | 84.4 s | 161 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.03 s** | **7.98 s** | 8.66 s | 8.53 s | 8.11 s | 151 MB/s |
| Same, and the server is far away | 8.46 s | **8.28 s** | 9.45 s | 8.86 s | 8.94 s | 165 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **8.02 s** | 21.4 s | 11.8 s | 18.0 s | 15.2 s | 136 MB/s |
| Same, 10 GB | **80.1 s** | 102.0 s | 183.0 s | 143.8 s | 166.4 s | 163 MB/s |
| Nothing limits the speed, 1 GB | **0.63 s** | 17.4 s | 12.6 s | 13.1 s | 13.6 s | 81 MB/s |
| Same, 3 GB | **1.82 s** | 28.8 s † | 40.0 s | 37.2 s | 38.4 s | 164 MB/s |
| Same, 10 GB | **58.3 s** | 160.4 s | 153.6 s | 116.5 s | 135.9 s | 165 MB/s |
| Real site: kernel.org, 148 MB | **0.32 s** | 2.99 s † | 2.46 s | 2.75 s | 2.38 s | 168 MB/s |
| Real site: Google, 87 MB | **0.68 s** | 3.60 s | 0.90 s | 2.27 s | 1.47 s | 168 MB/s |
| Real site: Mozilla, 73 MB | **0.44 s** | 0.65 s | 1.18 s | 2.41 s | 1.22 s | 168 MB/s |
| Real site: Google, 1.2 GB | **2.34 s** | 24.9 s | 4.11 s | 16.0 s | 19.8 s | 165 MB/s |

</details>

Median of 5 runs, or 15 for the smaller files from real sites. The fastest is bold, and so is anything within 0.05 s of it. "Not finished" means that the program gave up or needed longer than 4 to 15 minutes, depending on the size. † Some runs did not finish, and the median leaves them out. "Disk" is how fast that computer's disk could write. [All single results](docs/benchmarks-ci.json), and the [workflow](.github/workflows/benchmark.yml) that anybody can run again in a copy of this repository. Motrix was measured through the aria2 it contains, with the options of its profiles.

A download counts as finished when the complete file is ready to open. Wormhole hands over files of up to 4 GB while Windows is still writing them to the disk, like many programs. Larger files go straight to the disk.

### Why Wormhole is faster
- **More connections when they help.** It adds connections while the speed keeps rising, up to 128. IDM, FDM, JDownloader and aria2 stop at 15 to 32. This is the main reason for the lead with large files.
- **Slow connections do not hold it up.** It replaces them, and gives their remaining work to faster ones.
- **It starts quickly.** It begins with 16 connections. IDM began with one and added more over several seconds.

When your own internet connection is the limit, no download manager can go faster than it. The programs are then close together, except for IDM.

<details>
<summary><b>How it was measured</b></summary>

- On 27 December 2026, with aria2 1.37.0, FDM 6.37, JDownloader 2 and IDM 6.43 (trial), on a Ryzen 7 7730U with Windows 11.
- The rows with a 3 GB file, with your own connection as the limit and without a limit were measured with Wormhole 0.2.0, the others with 0.1.0.
- Each figure is the median of 5 runs. The programs took turns, and the contents of every finished file were checked.
- Each program was set to its own maximum of connections per file: aria2 16, FDM 15, JDownloader 20, IDM 32. Wormhole ran with its normal settings, from the command line.
- The server ran on the same PC and imitated these limits, so that all programs met the same conditions. These are not measurements of real websites, where results vary.
- The test server did not say yet that it can send parts of a file (`Accept-Ranges`). The programs used their full number of connections all the same, as their times with 3 GB show, but some may start a little faster with it.
- Before each download in the newer tests there was a pause, because the SSD is fast only for the first few GB.
- IDM did not finish 2 of its 55 downloads within the time limit (90 s, or 250 s for 3 GB). We do not know why, and left them out of its medians.
- FDM varied a lot with 3 GB and no limit, from 6.8 to 21.6 s.
- JDownloader deliberately waits between connections once a site has refused some, which explains its time with at most 6 connections.

[All single results](docs/benchmarks.json) are in the repository. To repeat the test, [build Wormhole](CONTRIBUTING.md) and follow the notes at the top of [`scripts/compare.py`](scripts/compare.py).

</details>

## Comparison
| | Wormhole | IDM | FDM | Gopeed | AB Download Manager | Motrix |
|---|---|---|---|---|---|---|
| Price | Free | Paid, with a trial | Free | Free | Free | Free |
| Open source | GPL-3.0 | No | No | GPL-3.0 | Apache-2.0 | MIT |
| Most connections per file | 128, up to 256 in Settings | 32 | 15 | 256 | 256 | 64 |
| Torrents | Yes | No | Yes | Yes | No | Yes |
| Video pages such as YouTube | Yes, after installing the video tools | Yes | With add-ons | With extensions | No, HLS streams only | With plugins |
| Browsers | Chrome, Edge | Chrome, Edge, Firefox and others | Chrome, Edge, Firefox | Chrome, Edge, Firefox | Chrome, Firefox | Chrome, Edge, Firefox |
| Extension in the browser's store | Not yet | Yes | Yes | Yes | Yes | Yes |
| Systems | Windows | Windows | Windows, Mac, Linux, Android | Windows, Mac, Linux, Android, iOS | Windows, Mac, Linux, Android | Windows, Mac, Linux |

Taken from each program's own website, documentation and source code on 28 December 2026. If something is wrong or out of date, please [open an issue](https://github.com/me-sakibbb/Wormhole/issues).

## Common questions
**Is it safe, and why does Windows warn me?** Windows warns about programs without a paid signature that few people have downloaded yet. The source code is public, GitHub builds the installer from it, and each [release](https://github.com/me-sakibbb/Wormhole/releases) lists its SHA-256. What Wormhole sends where is listed in [PRIVACY.md](PRIVACY.md).

**Can it make my internet faster than my contract?** No program can. It helps when a site gives each connection only part of your speed, when connections break or stall, and when a server is far away.

**Is there a version for Mac, Linux or Firefox?** Not yet.

## Contributing
If Wormhole is useful to you, a star helps other people find it.

Bug reports, ideas and code are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build and test Wormhole. Please report security problems [privately](SECURITY.md).

### Folder layout
| Folder | Purpose |
|---|---|
| `crates/engine` | HTTP engine: connection tuning, scheduling, disk writes, resume |
| `crates/media` | HLS, DASH and video pages; runs yt-dlp and ffmpeg |
| `crates/torrent` | Torrents (librqbit) with web seeds |
| `crates/core` | Queue, history (SQLite) and settings |
| `crates/ipc`, `crates/host` | Link between the browser extension and the app |
| `crates/cli` | `wormhole get <url>`, with a switch for each speed technique |
| `crates/testserver` | A server that misbehaves on request |
| `app` | Desktop app (Tauri and React) |
| `extension` | Chrome and Edge extension |

### Tests and benchmarks
```
cargo test --workspace
node tests/browser/capture.mjs chrome <folder with wormhole-app.exe and wormhole-host.exe>
python scripts/bench.py capped|line|raw|crash|ablate|recycle|disk|web [--aria2 path/to/aria2c.exe]
```

## License
Copyright © 2026 Sakib UL Hasan. Wormhole is free software under the [GNU General Public License, version 3](LICENSE). You may use, share and change it, also commercially, as long as you pass on the source code under the same license and keep the author credit described in [NOTICE](NOTICE). There is no warranty.

The libraries it uses are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
