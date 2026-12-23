# Wormhole

A download manager for Windows that opens many connections per file and tunes itself while it runs.

## Install
1. Run `target/release/bundle/nsis/Wormhole_0.1.0_x64-setup.exe`. It is unsigned, so SmartScreen will ask for confirmation.
2. In Wormhole, open Settings, then "Connect Chrome or Edge", and follow the steps there.

Hold Alt while clicking a link to leave that download to the browser.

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
    python scripts/bench.py capped|raw|ablate|recycle|disk|crash [--aria2 path/to/aria2c.exe]
