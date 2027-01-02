# Wormhole

Windows download manager (Rust engine, Tauri app, Chrome/Edge extension). The goal is the fastest possible download of any file; PC resource use does not matter. See CONTRIBUTING.md for the folder layout, README.md and docs/GUIDE.md for user-facing features.

## Commands
In Git Bash, first run `export PATH="$HOME/.cargo/bin:$PATH"`.

| Task | Command |
|---|---|
| Lint (keep at zero warnings) | `cargo clippy --workspace --all-targets` |
| Test | `cargo test --workspace` |
| Quick optimised build | `cargo build --profile fast -p wormhole-cli -p wormhole-testserver` |
| Installer | `cd app && pnpm tauri build` |
| CLI, test server and other binaries | `cargo build --release --workspace --bins` |
| Browser tests | `node tests/browser/capture.mjs chrome\|edge target/release` |
| Look up public pages of many sites, without downloading | `cargo build --profile fast -p wormhole-media --example look`, then `python scripts/sites.py [part of an address]` |
| Rules of the extension | `node --test tests/browser/rules.test.mjs` |
| Corruption stress | `cargo build --release -p wormhole-engine --example stress`, then `target/release/examples/stress.exe <seconds> direct\|cached\|mapped "<query>"` |
| Benchmarks | `python scripts/bench.py capped\|line\|raw\|crash\|ablate\|recycle\|disk\|web` |

- **Compare with the rivals: `python scripts/benchmark.py run`.** It starts the `Benchmark` workflow on the pushed branch, waits, takes the results into `docs/benchmarks-ci.json`, and writes the README graph and the tables of `docs/BENCHMARKS.md`. `collect <run id>` does the last part for a run that is already finished. The sentences in README, BENCHMARKS and `site/` stay handwritten; it prints who won what.
- `scripts/compare.py` does the measuring on each machine. JDownloader slows down for an address that once answered 429, so that test must come last.
- The `Benchmark` workflow compares Wormhole with IDM, FDM, JDownloader, AB Download Manager, Gopeed, Motrix and aria2 on GitHub's machines. `scripts/rivals.py` installs the first three on every machine, straight from their makers: never put their installers into an artifact, which anybody could download. Look at the connections it prints first: a program that opened too few was not measured fairly. Without `Accept-Ranges` from the test server, Gopeed once used a single connection.
- **Measure on GitHub, not on the user's PC** (the user's wish): `gh workflow run benchmark.yml --ref <branch> -f what=lab|correctness|full`. `lab` compares variants of Wormhole (`-f variants='new=;s32=-s 32;old=' -f old=v0.3.0`) and prints the trace of the slowest run; `-f pause=<seconds>` pauses and resumes instead, to see how long the button takes. `correctness` runs the stress, crash and pause tests; `full` compares with the rivals, already running (`method=running`) or started for each file. `-f tools=<run id>` reuses the rivals' programs of an earlier run (kept 3 days).
- `WORMHOLE_TRACE=<seconds since 1970>` makes the engine print each step with its time (`trace.rs`). Read it before guessing where time goes: on fast sites it was mostly the disk.
- Downloads one after another disturb each other, because Windows still writes the previous file. `compare.py` measures the disk and waits accordingly.
- `bench.py line` imitates a user whose own line is the limit, and shows the bytes wasted. `--old <wormhole.exe>` compares with an earlier build, here and in `capped`. In the test server, `rtt=80` adds distance and slow start.
- Do not build while something is being timed, and build before starting the stress example: a running .exe cannot be replaced, so the old one gets tested.
- `cargo build --example x -p wormhole-cli` builds only the example. Programs need a call of their own with `--bins`; an old CLI was once crash-tested for several changes without anybody noticing. Check the time of the file.
- `pnpm tauri build` does not rebuild the CLI. Build the release binaries too before benchmarking, or old code gets measured.
- The browser tests also need the release app and host, so build the installer first.

## Releases
The repository is public: github.com/me-sakibbb/Wormhole, GPL-3.0 with an extra term in NOTICE. A pushed `v*` tag builds the installer into a draft release (`.github/workflows/release.yml`). After changing dependencies, run `python scripts/licenses.py`. CONTRIBUTING.md has the steps.

## Website and stores
- `site/` is published to me-sakibbb.github.io/Wormhole by `pages.yml`, together with the pictures in `docs/`. Its comparison table and figures repeat the README; change both. The README stays short and shows big files (the user's wish); all results belong in `docs/BENCHMARKS.md`, details of use in `docs/GUIDE.md`.
- `node scripts/demo.mjs <test build> <folder>` records `docs/demo.gif`. Pictures must not show a user name in a path.
- `python scripts/store.py OUT.zip` packs the extension for the stores; `docs/store/listing.md` has the texts. They must state everything the extension does, including the button on videos. A store gives the extension another ID, which `crates/ipc` must accept.

## Rules
- **A speed technique must earn its place.** Each has an `Options` field and a CLI switch, and is benchmarked both ways. If it shows no gain, it stays off by default.
- **Correct bytes come before speed.** After changing `download.rs`, `sched.rs`, `writer.rs` or `route.rs`, run the stress example with `lie&cap=8000000`, `norange`, `chunked`, `reset=700001` and `maxconn=2`, plus `bench.py crash`.
- Windows IoRing was measured (`cargo run --release -p wormhole-engine --example diskbench <folder> 512 7`) and left out: no faster than plain unbuffered threads.
- Compare speed by alternating old and new builds, with medians of at least 5 runs. Single runs on real servers vary several-fold.
- Left out on purpose: TLS fingerprint imitation or other anti-bot bypass, DRM removal, `SetFileValidData`, a fixed `SO_RCVBUF` on TCP (it disables Windows auto-tuning).

## Engine invariants
- Files of known size that fit in three quarters of the free memory (`cached_share`), on fixed drives, are written through a file mapping (`Mapped` in `writer.rs`). Windows slows down ordinary cached writes once much is waiting for the disk, but not mapped ones: 3 GB without a limit went from 17.3 to 1.5 s. The copy uses `WriteProcessMemory`, so that a disk error gives an error and not a crash. Larger files go straight to the disk: 20 GB gained nothing from memory.
- A mapped file is complete and usable when it is handed over, but Windows may still be writing it (3 GB about 18 s, 10 GB about a minute on GitHub's machines). A power cut then can damage it. The benchmark page must say so.
- Without a mapping, files up to `cached_up_to` (4 GB, at most a quarter of the free memory) go through the Windows cache, larger ones past it. `cached_up_to: 0` turns off both. Cached files stay sparse while downloading, or Windows fills the gaps with zeros. Clearing the sparse mark flushes the whole file, so it happens after handing over (`unmark_later`), except for disc images, which Windows refuses to mount while sparse. Mapped disc images are created without either mark, so they need not wait for the disk (3 GB: 17.7 to 2.4 s).
- Cached files within the 4 GB and quarter rule carry Windows' "temporary" mark until they are handed over (`write_later`), so that Windows does not begin writing them to disk. While it does, even asking for a file's size takes up to half a second. `unmark` removes both marks. Never hold a finished file open for writing: Windows then refuses to start it as a program.
- The command line tool leaves the marks to a second process (`wormhole unmark`), because a process cannot end while one of its threads waits for the disk.
- A finished download leaves up to 6 connections open for 4 minutes for the next file from the same site (`warm.rs`, `keep_long`). Only the first request uses one older than 50 s, and gives it 1.5 s to answer, because the server may have dropped it silently.
- Going from many to fewer connections is judged only once the surplus ones have finished their pieces, and never below 8 (`FEW`). A single refusal below a number that has worked does not lower the limit, because servers still count a connection that has just closed.
- 192 and 256 connections were measured against 128 on 29 December 2026 (11 tests). Slower: 100 MB with 2.5 MB/s per connection (0.51 to 0.85 s), breaking connections, a distant server. Faster: 1 MB/s per connection, and 1 GB with 2.5 MB/s (3.4 to 2.7 s). The rest was about equal, so downloads begin with at most 128. If the site limits each connection and the rest would still take over 0.5 s, the maximum doubles to 256 (`crowd_from`, `Controller::crowd`). Only the normal 128 (`NORMAL_MAX`) doubles: any other maximum was chosen by the user and must be kept. That helps long downloads: 1 GB from 3.6 to 2.0 s, together with the mapping. Starting with 64 or 128 was slower on real sites.
- Saving the journal of a cached download flushes everything too. It is skipped in the last 10 s, or the last 60 s for mapped files arriving faster than 150 MB/s, because the end once waited up to a minute for a record under way. A finished download does not wait for it. For mapped files, flush the mapping first and then the file.
- The controller judges the first steps from short readings (`climb_quickly`): 100 kB per connection, at least 45 ms. Half of that misjudged many starts. Servers that are near but reply slowly start with 128 connections (`bold_start`), or 64 on a line known to be slow.
- Once any byte of a reply is dropped, that reply cannot be used again: everything after it would land in the wrong place. Extend the piece before dropping data (`Ctx::receive`). Breaking this once corrupted files.
- Pausing gives queued writes one second (`Writer::hurry`) and drops the rest: a slow disk once needed 21 s, and the button seemed dead. Dropped data is never marked as done. `Item::stopping` shows the click at once.
- The journal is saved only after the data is flushed, so it never claims bytes that a crash could lose.
- On a full line (`Sched::set_line`), every byte sent twice or dropped costs time, and idle connections cost nothing. So there is no hedging, recycling or moving then, and stealing only while the total speed sags. Each cut lowers the useful speed for a moment; without the pause after it (`last_cut`), one cut led to the next.
- The first reply is open-ended and must be cut once. On a full line that happens early, while its connection has little data under way.
- `lines.json` remembers the speed of the user's line, because short downloads end before the controller knows it. Sites limited to one connection must not use it: cutting costs them requests.
- We compare ETag, Last-Modified and length on every reply ourselves, and do not send `If-Range`.
- Mirror data needs a known SHA-256 or an equal strong ETag. The checksum is stored in the journal so that the check survives a restart.
- Cookies and login headers never go to another origin: not on redirects, and not to mirrors.
- A new folder for a running download is stored as `move_to`; the file moves only after it is finished (`core/src/relocate.rs`). `dir` must keep naming the folder with the partial data, or resuming fails.
- A refused connection limits its own route first, and the whole download only if no other route has room.
- Pick final names only through `filename::claim`, `place` and `settle`. Checking for a free name and taking it in two steps once let two downloads of the same name overwrite each other. `Work::open` does the same for folders.
- `Manager::shutdown` is final (`closing`): without it, a stopped download started again from the queue while the app was closing.
- Some sites (freeconvert) refuse a link for good after a few requests. `hosts.rs` remembers the whole site for 30 days in `limited.json`, because each file has another server name, and such sites get one connection and no extra routes. Hosts shared by unrelated sites belong in its `SHARED` list. Video tracks are exempt.

- Windows shows a renamed file up to 1.8 s before it can be opened. `compare.py` therefore counts a file as finished only once it opens, for every program (`arrived`).

## Failures
- An error keeps its type (`Error`, `Cause`) up to `core/src/problem.rs`, which makes title, explanation and buttons from it. Do not turn errors into `Other(text)` on the way. The codes there are used by tests and reports; keep them.
- A resumed download that gets a web page or a reply without usable length ends with `NotTheFile` and keeps the partial file. It once was deleted and the login page saved in its place.
- `identify.rs` decides from type, first bytes and name what a reply is, and `LeadsTo` tells the core, which changes the item's `Kind`. Captures stay files.
- Waiting (`State::Waiting`) has its times in `problem.rs` and holds no place in the queue. Captures fail at once, because the browser still has the download.
- A download with a new link keeps its old key (`Request::key`); journal and work folder are found by it, not by the address.
- Forms are sent by a capture exactly once and never stored or repeated: a second time could repeat an order.
- `log.rs` cuts addresses at the question mark (`clean`). Never log headers, cookies or form contents.

## Media and torrents
- Some sites refuse Wormhole because it gives its real name (`Wormhole/<version>`). That stays: do not pose as a browser. The explanation sends the user to the browser instead (`Problem::refused`).
- `live.rs` records a growing HLS playlist. `Feed::seen` passes on the parts seen while checking whether it is live, or the beginning is lost. Live DASH is refused.
- Streams with adverts are divided into stretches (`Part::stretch`). Each is joined by itself, and the format that plays longest is the main one; by bytes, an advert once won.
- Parts cut from a whole reply, missing parts (`MAY_MISS`, 1%) and links that expire on the way are handled in `segments.rs`, not by its callers.
- `tools.rs` remembers its daily check by the time of an empty file. Writing nothing to an empty file leaves its time as it was, so use `touch`.
- `ftp.rs` uses one connection and has its own loop, but the same journal and `finish`.
- Every crate must compile by itself: a feature of a dependency that only another crate switches on is missing in `cargo test -p`.
- `crates/media/src/segments.rs` has its own fetcher for many small parts; `download.rs` handles whole files only.
- `Choice` (quality, sound only, subtitles) is settled when a download is added and stored with it. `Choice::work_key` names its work folder: two qualities in one folder would mix their parts.
- A yt-dlp look-up made for the menu is kept for the download (`LOOKUPS` in `ytdlp.rs`). yt-dlp lists formats from worst to best, and `pick` relies on it. YouTube's links only start working some seconds after the look-up (`available_at`).
- Subtitles never fail a video; problems end up in `Outcome::note`. HLS subtitle parts can follow each other without a line break. YouTube's automatic WebVTT repeats every line, so SRT is preferred.
- Always tell ffmpeg the input format (`mux.rs`). If it guesses, a hostile stream can make it open local files. An ID3 tag says nothing about the format, so `format` looks behind it.
- Logins for video pages: the extension sends whole cookies (`cookiesFor`), because yt-dlp needs their domains. `describe` in `ytdlp.rs` asks without them first. `login.rs` writes only the page's own cookies to a short-lived file, never to the command line. Private windows send none.
- YouTube slows requests above 10 MiB to about 0.4 MB/s, so `http_chunk_size` from yt-dlp must reach `max_chunk`, and `bounded_start` must limit the first request too (median 4.1 s instead of 7.3 s).
- librqbit has no web seeds. `webseed.rs` poses as local peers, and librqbit still checks every piece.
- librqbit stays because it beat libtorrent once its peer limit was raised to 500; its default of 128 was slower.
- Unfinished streams and torrents live in a `*.whwork` folder next to the target (`engine/src/work.rs`).

## Updates
- `core/src/update.rs` asks GitHub for releases and offers the newest that is published, is no pre-release, and has `Wormhole-setup.exe` with a SHA-256 (`digest`). The news come from `CHANGELOG.md` through the release workflow; the app shows what stands above `<!-- install -->`, for every version the user missed.
- `app/src-tauri/src/updates.rs` ends all downloads before it starts the installer (`/P /R /UPDATE`), which opens Wormhole again. The popup opens by itself once per version (`update-seen.txt`); after that the entry in the sidebar stays.
- The browser keeps `wormhole-host.exe` running, so the installer renames it instead of replacing it (`hooks.nsh`).
- To test: set `WORMHOLE_UPDATES` to the address of a folder with `releases.json`, in GitHub's format, and the installer. Use a build with another identifier and product name, or the user's own copy gets replaced.

## Interface
- `app/src`: `main.tsx` (list and shortcuts), `details.tsx` (side panel and file map), `add.tsx`, `settings.tsx`, `tour.tsx` (setup guide; it shows the same components as the settings page), `video.tsx` (quality and subtitles; `extension/button.js` has its own copy of this menu), `update.tsx` (new versions), `ui.tsx` (shared parts). The extension's `ui.css` repeats the colours of `style.css`; change both.
- The user wants no gradients, no emojis and no generic decoration. Everything is black, white and grey with one accent, a muted "dusty orange": main button, progress bar, current page and arriving data. Received parts of the file map use the text colour. The user finds bright orange too much.
- Icons are characters of the icon font that comes with Windows, listed in `ui.tsx`.
- `extension/button.js` (the button on videos) runs inside websites: `fromButton` in `background.js` must check everything it sends. Its styles are set inline with `!important`; an `all: initial !important` in `:host` once wiped its position.
- `extension/finder.js` runs as part of each page (`world: "MAIN"`). What it reports is as untrusted as the page, and it must never throw or change what the page gets.
- The speed graph is recorded by the core (`core/src/speeds.rs`), not by the window, and saved each time a download stops. It leaves out pauses and always has at most 240 values. The live "last minute" graph is separate and lives in `main.tsx`.
- "About" in Settings shows the author, license and warranty notice that NOTICE requires. Keep it.
- The setup guide opens while `Settings::toured` is false. The settings page is rebuilt when the guide closes, because it keeps its own copy of the settings and would write old values back.
- No program can open `chrome://extensions`, so the guide copies the address. The extension pings once when installed, which makes the guide say "connected" (`BrowserSeen`).
- Settings save on every change. Dialogs focus their first field, or else the harmless button, which must come first in the footer.

## Tests
- The stream tests need ffmpeg on PATH and silently pass without it.
- `crates/testserver` misbehaves according to the query string; the options are listed at the top of its `lib.rs`.
- Tests in `downloads.rs` that judge speed use `get_alone` or `simple_alone`, because parallel tests slow them down.
- Run the tests of `downloads.rs` with nothing beside them. `a_full_line_keeps_connections_low` failed twice in about 17 runs of the whole suite, for an unknown reason; set `WORMHOLE_TRACE` and use `--nocapture` to catch it.
- Tests that pause after a fixed time break when the engine gets faster. Wait for an amount of data, or use a big file.
- GitHub's test PC is slow. Wait for a state or an amount of data in tests, not for a fixed time. To imitate it: `start /affinity 3 <test.exe>`, several times.
- Only one app can run at a time, so the browser tests fail while the user's own copy is open. A build with another identifier avoids that: `pnpm tauri build --no-bundle --config '{"identifier":"app.wormhole.test"}'` with its own `CARGO_TARGET_DIR`.
- To look at or click through the window itself, add `"additionalBrowserArgs": "--remote-debugging-port=9347"` to the window in such a test configuration. The WebView2 environment variable for this is ignored.
- Set `WORMHOLE_DATA` when running the app in a test, so that it leaves the real download list alone. `WORMHOLE_PIPE` separates the pipe name.
- Running the app registers the native messaging host under HKCU for Chrome and Edge. `capture.mjs` restores the old value; anything else that starts the app must clean up itself.
- The extension ID `fmadlehgpjklofhbimecedencjgdfcip` is fixed by the key in the manifest and must match `crates/ipc`.
