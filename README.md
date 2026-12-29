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
- Fastest in every [test](#benchmarks) with files of 1 GB or more, against seven other download managers
- Downloads files, videos from web pages, HLS and DASH streams, and torrents
- Takes over downloads from Chrome and Edge
- Resumes after a pause, a lost connection or a crash
- Tells you about new versions and installs them with one click
- No adverts, no account, no tracking

## Install
1. [Download the installer](https://github.com/me-sakibbb/Wormhole/releases/latest/download/Wormhole-setup.exe) and run it.
2. The installer is not signed, so Windows may show "Windows protected your PC". Choose "More info", then "Run anyway".
3. A short guide opens the first time and helps you to connect Chrome or Edge.

Wormhole offers new versions by itself. After an update, press the reload button of the extension on the browser's extensions page. With a version older than 0.3.0, quit Wormhole from its icon beside the clock and run the new installer.

## How to use it
- **Files:** click a download in the browser, and Wormhole takes it over. Hold Alt while clicking to leave it to the browser. You can also paste an address into the app.
- **Videos:** press "Download video" on the video. The arrow beside it lists qualities and subtitles.
- **Torrents:** paste a magnet link or open a torrent file.

![The download list, with the speed, file map and servers of one download beside it](docs/screenshot.png)

The [guide](docs/GUIDE.md) explains video tools, logins, subtitles, mirrors, proxies and more.

## Benchmarks
Wormhole 0.4.0 was the fastest in all 13 tests with files of 1 to 10 GB, against AB Download Manager, Gopeed, Motrix and aria2. The graph shows eight of them, with every other program set to the most connections it allows.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/benchmark-dark.svg">
  <img src="docs/benchmark-light.svg" alt="Bar charts of download times for files of 1 to 10 GB. Wormhole is the fastest in each. The full tables have the same figures.">
</picture>

- **Sites that limit each connection:** 10 GB took 59 s. Gopeed, the next fastest as installed, needed 250 s.
- **A real 1.2 GB file from Google:** 5.1 s, against 8.6 s for Gopeed.
- **3 GB without a limit varies:** between 2 and 23 s, depending on when Windows begins writing to the disk.
- **Small files:** differences are often a few tenths of a second. AB Download Manager was faster in some of these tests, also on a full line with a distant server.
- **Your own connection is the limit:** no program can be faster than your line.

Against IDM, Free Download Manager (FDM) and JDownloader, measured earlier with Wormhole 0.1 and 0.2:

| Big files | Wormhole | aria2 | FDM | JDownloader | IDM |
|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s, 1 GB | **5.3 s** | 25.6 s | 27.0 s | 21.5 s | 20.8 s |
| Same, 3 GB | **11.6 s** | 75.5 s | 80.3 s | 61.5 s | 48.4 s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **8.0 s** | 8.8 s | 8.4 s | 8.7 s | 12.6 s |
| Nothing limits the speed, 1 GB | **1.0 s** | 4.5 s | 2.4 s | 2.1 s | 8.5 s |
| Same, 3 GB | **2.6 s** | 13.3 s | 18.3 s | 4.5 s | 21.3 s |

Each figure is the median of 5 runs. Most tests use a server that imitates such limits. [All results, including the lost tests, and how they were measured](docs/BENCHMARKS.md)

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

## Limits
- Some sites allow only a few requests per link. The first download from such a site can fail; Wormhole then remembers the site and uses one connection there. Get a new link and try again.
- Copy protection (DRM) is not removed, and checks against bots are not circumvented.
- Only download what you are allowed to. Some sites forbid it in their terms.

## Common questions
**Is it safe, and why does Windows warn me?** Windows warns about programs without a paid signature that few people have downloaded yet. The source code is public, GitHub builds the installer from it, and each [release](https://github.com/me-sakibbb/Wormhole/releases) lists its SHA-256. What Wormhole sends where is listed in [PRIVACY.md](PRIVACY.md).

**Can it make my internet faster than my contract?** No program can. It helps when a site gives each connection only part of your speed, when connections break or stall, and when a server is far away.

**Is there a version for Mac, Linux or Firefox?** Not yet.

## Contributing
If Wormhole is useful to you, a star helps other people find it.

Bug reports, ideas and code are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains the folders, and how to build and test Wormhole. Please report security problems [privately](SECURITY.md).

## License
Copyright © 2026 Sakib UL Hasan. Wormhole is free software under the [GNU General Public License, version 3](LICENSE). You may use, share and change it, also commercially, as long as you pass on the source code under the same license and keep the author credit described in [NOTICE](NOTICE). There is no warranty.

The libraries it uses are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
