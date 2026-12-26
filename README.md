<div align="center">

<img src="docs/logo.svg" width="112" alt="">

# Wormhole

A fast, free and open-source download manager for Windows.<br>It opens many connections per file and tunes itself while it runs.

<a href="https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe"><img src="docs/download.svg" width="340" alt="Download for Windows"></a>

Windows 10 or 11, 64-bit · 8 MB · no administrator rights needed

[See all releases](https://github.com/me-sakibbb/Wormhole/releases)

</div>

![The download list, with the speed, file map and servers of one download beside it](docs/screenshot.png)

- Downloads files, videos from web pages, HLS and DASH streams, and torrents
- Takes over downloads from Chrome and Edge
- Resumes after a pause, a lost connection or a crash
- Shows the speed over the whole download, and which part of the file is arriving
- No adverts, no account, no tracking

## Benchmarks
Time to download the same 100 MB file, shorter is better:

| The server | Wormhole | aria2 | Wormhole needs |
|---|---|---|---|
| Limits each connection to 2.5 MB/s | **1.95 s** | 2.76 s | 29% less time |
| Same, with 100 ms delay | **2.26 s** | 3.02 s | 25% less time |
| Same, and connections keep breaking | **1.96 s** | 2.80 s | 30% less time |
| Same, and 1 in 5 connections is very slow | **3.29 s** | 4.37 s | 25% less time |
| Same, and allows only 6 connections | 7.21 s | 7.37 s | about the same |

A single connection, as browsers normally use, would need 40 s on such a server.

Measured on 26 December 2026 with Wormhole 0.1.0 and aria2 1.37.0 at its maximum of 16 connections per server. Each figure is the median of 5 runs, with the two programs taking turns. The server ran on the same PC (Ryzen 7 7730U, Windows 11) and imitated these limits, so that both met identical conditions. On the internet, your own connection and the site often set the limit, and then the difference between download managers is small.

To repeat it, [build Wormhole](CONTRIBUTING.md) and run `python scripts/bench.py capped --aria2 path/to/aria2c.exe`.

## Install
1. [Download the installer](https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe) and run it.
2. The installer is not signed, so Windows may show "Windows protected your PC". Choose "More info", then "Run anyway". Each [release](https://github.com/me-sakibbb/Wormhole/releases) lists the SHA-256 of its installer, so that you can check your copy.
3. In Wormhole, open Settings, then "Browser", and follow the steps to connect Chrome or Edge.

To update, quit Wormhole from its icon beside the clock and run the new installer. Then press the reload button of the extension on the browser's extensions page.

## Browser downloads
When the browser hands over a download, the Wormhole window opens with it selected. Hold Alt while clicking a link to leave that download to the browser.

Videos show a "Download video" button while they start and while the pointer moves over them. It can be turned off in the extension's popup, for all sites or for one.

## Videos and torrents
| Type | How to start it | Notes |
|---|---|---|
| HLS and DASH streams | Press "Download video" on the video, or pick it in the extension's popup. Or paste the `.m3u8` or `.mpd` address | Live broadcasts, copy-protected streams and streams that change format part-way are refused |
| Video pages such as YouTube | Press "Download video" on the video, paste the address, or use "Find the video on this page" in the popup | Needs yt-dlp and Deno: Settings, "Videos and torrents", "Install" next to "Video tools". Site terms may restrict downloading |
| Torrents | Paste a magnet link or `.torrent` address, or open a torrent file | Web seeds are used together with peers. Parts are shared while downloading, never afterwards |

Joining separate picture and sound needs ffmpeg. An installed copy on PATH is used; otherwise "Install" next to "Video tools" fetches one.

### Quality and subtitles
The arrow beside "Download video" lists the qualities and subtitle languages of that video, and "Sound only". "Add download" shows the same choices once you paste a link to a video. Without a choice, Settings decides.

Subtitles are saved as `.srt` files next to the video, and move with it. The languages you pick are remembered for later videos. Automatic subtitles are marked, because they contain mistakes; machine translations are not listed.

## Changing the folder
Right-click a download, then choose "Change folder". It carries on undisturbed, and the file moves when it is complete. Finished files move at once.

## Speed graph
Click a download to see its speed. While it runs, the graph shows the last minute; afterwards it shows the whole download without pauses. Downloads made before this was added have no graph.

## Extra routes
Wormhole can fetch one file over several routes at once and gives most of the work to the fastest.

| Route | Default | Notes |
|---|---|---|
| Every address of the server | On | |
| Mirrors | On | From Metalink files, `Link: rel=duplicate` headers, or added by hand. Used only if a checksum or strong ETag proves the file is identical |
| All networks at once | Off | Can use up mobile data |
| Public DNS lookup for more servers | Off | Tells four DNS services which sites you use |
| HTTP/2 and HTTP/3 | Off | No measurable gain in tests |
| Your own proxies | Off | HTTP and SOCKS5 |

"Network check" looks for Windows settings that limit speed. It changes nothing without a click and administrator approval.

## Limits
- Some sites allow only a few requests per link. The first download from such a site can fail; Wormhole then remembers the site and uses one connection there. Get a new link and try again.
- Copy protection (DRM) is not removed, and checks against bots are not circumvented.
- Only download what you are allowed to. Some sites forbid it in their terms.

## Contributing
Bug reports, ideas and code are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build and test Wormhole. Please report security problems [privately](SECURITY.md).

### Layout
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
    cargo test --workspace
    node tests/browser/capture.mjs chrome <folder with wormhole-app.exe and wormhole-host.exe>
    python scripts/bench.py capped|raw|ablate|recycle|disk|crash [--aria2 path/to/aria2c.exe]

## License
Copyright © 2026 Sakib UL Hasan. Wormhole is free software under the [GNU General Public License, version 3](LICENSE). You may use, share and change it, also commercially, as long as you pass on the source code under the same license and keep the author credit described in [NOTICE](NOTICE). There is no warranty.

The libraries it uses are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
