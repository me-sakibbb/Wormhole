<div align="center">

<img src="docs/logo.svg" width="112" alt="">

# Wormhole

A fast, free and open-source download manager for Windows.<br>It opens many connections per file and tunes itself while it runs.

<a href="https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe"><img src="docs/download.svg" width="230" alt="Download for Windows"></a>

Windows 10 or 11, 64-bit · 8 MB · no administrator rights needed

[Install](#install) · [How to use it](#how-to-use-it) · [Benchmarks](#benchmarks) · [Limits](#limits) · [Contributing](#contributing) · [All releases](https://github.com/me-sakibbb/Wormhole/releases)

</div>

![The download list, with the speed, file map and servers of one download beside it](docs/screenshot.png)

## Features
- Faster than IDM, FDM, JDownloader and aria2 in all 11 [tests](#benchmarks), and about four times as fast with large files from sites that limit each connection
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

### Why Wormhole is faster
- **More connections when they help.** It adds connections while the speed keeps rising, up to 128. The others stop at 15 to 32. This is the main reason for the lead with large files.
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
- Before each download in the newer tests there was a pause, because the SSD is fast only for the first few GB.
- IDM did not finish 2 of its 55 downloads within the time limit (90 s, or 250 s for 3 GB). We do not know why, and left them out of its medians.
- FDM varied a lot with 3 GB and no limit, from 6.8 to 21.6 s.
- JDownloader deliberately waits between connections once a site has refused some, which explains its time with at most 6 connections.

[All single results](docs/benchmarks.json) are in the repository. To repeat the test, [build Wormhole](CONTRIBUTING.md) and follow the notes at the top of [`scripts/compare.py`](scripts/compare.py).

</details>

## Contributing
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
