# Wormhole

A download manager for Windows that opens many connections per file and tunes itself while it runs.

## Install
1. Run `target/release/bundle/nsis/Wormhole_0.1.0_x64-setup.exe`. It is unsigned, so SmartScreen will ask for confirmation.
2. In Wormhole, open Settings, then "Connect Chrome or Edge", and follow the steps there.

Hold Alt while clicking a link to leave that download to the browser.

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

"Check my network" looks for Windows settings that limit speed. It changes nothing without a click and administrator approval.

## Build
Needs Rust, the Microsoft C++ Build Tools, Node and pnpm.

    cd app && pnpm install && pnpm tauri build

## Layout
| Folder | Purpose |
|---|---|
| `crates/engine` | HTTP engine: connection tuning, scheduling, disk writes, resume |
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
