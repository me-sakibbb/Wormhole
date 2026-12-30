# Contributing

Bug reports, ideas and code are all welcome. For anything larger than a small fix, please open an issue first, so that nobody works in vain.

## Set up
You need Windows 10 or 11 and:
- [Rust](https://rustup.rs) (newest stable version) with the Microsoft C++ Build Tools
- [Node](https://nodejs.org) 24 or newer, and pnpm (`npm install --global pnpm`)
- ffmpeg on PATH. Without it the video tests are skipped without a word.

Build once, in this order. The app packs the interface and the browser helper, so both must exist before it compiles.

    cd app
    pnpm install
    pnpm build
    cd ..
    cargo build --release -p wormhole-host
    cargo test --workspace

`cd app && pnpm tauri dev` starts the app with live changes. Quit an installed Wormhole first, because only one can run at a time. Set the environment variable `WORMHOLE_DATA` to an empty folder to leave your own download list alone.

`cd app && pnpm tauri build` makes the installer, in `target/release/bundle/nsis`.

## Folder layout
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

## Tests and benchmarks
```
cargo test --workspace
node tests/browser/capture.mjs chrome <folder with wormhole-app.exe and wormhole-host.exe>
python scripts/bench.py capped|line|raw|crash|ablate|recycle|disk|web [--aria2 path/to/aria2c.exe]
python scripts/benchmark.py run
```
The last one compares Wormhole with seven other download managers. It runs on GitHub's machines, also in your own copy of this repository, takes several hours, and then updates the graph and tables in `docs`. It needs GitHub's command line tool `gh`.

## Before a pull request
- `cargo clippy --workspace --all-targets` shows no warnings, and `cargo test --workspace` passes. GitHub runs both as well.
- Fixes and features come with a test where possible. `crates/testserver` can imitate many kinds of broken servers.
- The code is not formatted with `cargo fmt`. Please do not run it over existing files, because it hides the real change.
- After changing dependencies, run `python scripts/licenses.py`.

[CLAUDE.md](CLAUDE.md) lists the design rules and the traps that already caused bugs. It was written for AI assistants but is just as useful to people. The most important ones:
- Correct files come before speed.
- A speed technique needs a benchmark that shows a gain, or it stays off by default.
- No removal of copy protection, and no tricks to get past a site's bot checks.

## License
By contributing you agree that your work is published under the same terms as Wormhole: the GNU GPL, version 3, with the extra term in [NOTICE](NOTICE). You keep the copyright to your work.

## Conduct
Be kind and stay on the subject. Insults, harassment and spam are removed, and repeated cases are blocked.

## Making a release
For maintainers:
1. Add a section for the new version to `CHANGELOG.md`. It becomes the release notes, and the app shows it to everyone it offers the update to. Set the new version in `Cargo.toml`, `app/package.json`, `app/src-tauri/tauri.conf.json` and `extension/manifest.json`. Run `cargo check` to update `Cargo.lock`, then commit.
2. `git tag v0.2.0 && git push origin main v0.2.0`
3. GitHub builds the installer and creates a draft release. Try the installer, then press Publish. From then on, installed copies offer the update. They need the name `Wormhole-setup.exe` and the text above `<!-- install -->` in the notes, so leave both as they are.
