# Wormhole

A download manager for Windows that opens many connections per file and tunes itself while it runs.

## Install
1. Run `target/release/bundle/nsis/Wormhole_0.1.0_x64-setup.exe`. It is unsigned, so SmartScreen will ask for confirmation.
2. In Wormhole, open Settings, then "Connect Chrome or Edge", and follow the steps there.

Hold Alt while clicking a link to leave that download to the browser.

When the browser hands over a download, the Wormhole window opens with it selected.

Videos show a "Download video" button while they start and while the pointer moves over them. It can be turned off in the extension's popup, for all sites or for one. After updating Wormhole, press the reload button of the extension on the browser's extensions page.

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

## Build
Needs Rust, the Microsoft C++ Build Tools, Node and pnpm.

    cd app && pnpm install && pnpm tauri build

## Layout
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

## Test
    cargo test --workspace
    node tests/browser/capture.mjs chrome <folder with wormhole-app.exe and wormhole-host.exe>
    target/release/wormhole networks
    python scripts/bench.py capped|raw|ablate|recycle|disk|crash [--aria2 path/to/aria2c.exe]
