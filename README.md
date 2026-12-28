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
AB Download Manager, Gopeed, Motrix and aria2 were measured on GitHub's computers, once as they are after installing and once with the most connections their settings allow. Wormhole kept its normal settings both times.

- **As installed:** Wormhole was fastest in 9 of 10 tests on the test server, and less than 0.1 s behind AB Download Manager in the tenth.
- **Others at their maximum of 64 to 256 connections:** Wormhole was fastest in 7 of 10. With 100 MB files it was often slower, because it starts with 16 connections and adds more only when they help. With larger files, and where a site refuses many connections, it was ahead.
- **Real sites:** the files arrived within three seconds, so the differences are small. As installed, AB Download Manager was faster on two of three.

**As installed**

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 |
|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **1.83 s** | 4.99 s | 2.65 s | 2.80 s | 40.0 s |
| Same, with a 1 GB file | **10.5 s** | 50.0 s | 25.2 s | 28.0 s | not finished |
| Same, with a 3 GB file | **20.5 s** | 150.0 s | 75.2 s | 75.2 s | not finished |
| Same, with 100 ms delay | **2.17 s** | 5.19 s | 3.17 s | 2.97 s | 40.1 s |
| Same, and connections keep breaking | **1.84 s** | 7.03 s | 3.85 s | 2.80 s | not finished |
| Same, and 1 in 5 connections is very slow | **2.10 s** | 11.0 s | 5.95 s | 25.2 s | 40.0 s † |
| Same, and at most 6 connections | **7.06 s** | 7.55 s | 10.1 s | 27.4 s † | 40.0 s |
| Your own connection is the limit (100 Mbit/s) | 8.04 s | **7.99 s** | 8.27 s | 8.11 s | 8.59 s |
| Same, at 1 Gbit/s with a 1 GB file | **8.25 s** | 10.1 s | 14.9 s | 18.5 s | 17.9 s |
| Nothing limits the speed, 1 GB file | **5.87 s** | 7.63 s | 13.2 s | 12.2 s | 14.1 s |
| Real site: kernel.org, 148 MB | 1.26 s | **0.65 s** | 1.71 s | 2.07 s | 2.17 s |
| Real site: Google, 87 MB | 0.88 s | 0.91 s | **0.84 s** | 1.52 s | 1.46 s |
| Real site: Mozilla, 73 MB | 0.74 s | **0.36 s** | 1.00 s | 1.40 s | 1.29 s |

<details>
<summary><b>With the most connections each program allows</b></summary>

| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 |
|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | 1.88 s | **0.54 s** | 1.23 s | 1.55 s | 2.88 s |
| Same, with a 1 GB file | **8.64 s** | 9.21 s | 10.1 s | 12.0 s | 27.8 s |
| Same, with a 3 GB file | **21.4 s** | 51.2 s | 39.3 s | 39.4 s | 75.9 s |
| Same, with 100 ms delay | 2.20 s | **0.63 s †** | 1.73 s | 1.98 s | 3.05 s |
| Same, and connections keep breaking | 1.85 s | **0.68 s** | 1.40 s | 1.70 s | 3.02 s |
| Same, and 1 in 5 connections is very slow | **2.16 s** | 2.18 s | 3.32 s | 4.29 s | 6.86 s |
| Same, and at most 6 connections | **7.04 s** | 40.6 s | 15.2 s | 12.5 s | 7.81 s |
| Your own connection is the limit (100 Mbit/s) | **8.04 s** | 8.20 s | 8.75 s | 8.60 s | 8.12 s |
| Same, at 1 Gbit/s with a 1 GB file | **10.2 s** | 21.0 s | 18.3 s | 18.3 s | 17.0 s |
| Nothing limits the speed, 1 GB file | **6.47 s** | 22.2 s | 14.2 s | 12.6 s | 16.1 s |
| Real site: kernel.org, 148 MB | **1.10 s** | 2.95 s | 1.71 s | 2.67 s | 2.34 s |
| Real site: Google, 87 MB | **0.82 s** | 0.91 s | 1.31 s | 2.21 s | 1.48 s |
| Real site: Mozilla, 73 MB | **0.66 s** | 0.68 s | 1.06 s | 2.22 s | 1.30 s |

AB Download Manager 256, Gopeed 256, Motrix 64, aria2 16. Wormhole 128, its normal setting.

</details>

Median of 5 runs, in seconds. The fastest is bold. "Not finished" means longer than 90 s, or 250 s for 3 GB. † Some of the 5 runs did not finish, and the median leaves them out. [All single results](docs/benchmarks-ci.json), and the [workflow](.github/workflows/benchmark.yml) that anybody can run again in a copy of this repository. Motrix was measured through the aria2 it contains, with the options of its profiles.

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
