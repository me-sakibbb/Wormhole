# How to use Wormhole

## Downloads from the browser
When the browser hands over a download, the Wormhole window opens with it selected. Hold Alt while clicking a link to leave that download to the browser.

Videos show a "Download video" button while they start and while the pointer moves over them. Sound players show "Download audio". It can be turned off in the extension's popup, for all sites or for one.

The popup lists all videos and sounds found on the page, also those without a visible player. Start playing one if the list is empty, because many pages load it only then.

Some sites send a file only after a form, for example after you press "Create PDF". For such a file Wormhole sends the same form a second time. The browser keeps its own download until Wormhole has received the same file. You can turn this off in the popup, under "Files that come from forms". Forms of the kind that can upload files always stay in the browser.

## Videos, torrents and FTP
| Type | How to start it | Notes |
|---|---|---|
| HLS and DASH streams | Press "Download video" on the video, or pick it in the extension's popup. Or paste the `.m3u8` or `.mpd` address | Adverts inside the stream are saved with it. Copy-protected streams are refused |
| Video pages such as YouTube | Press "Download video" on the video, paste the address, or use "Find the video on this page" in the popup | Needs yt-dlp and Deno: Settings, "Videos and torrents", "Install" next to "Video tools". Site terms may restrict downloading |
| Playlists, albums and pages with several videos | Paste the address, or press the arrow beside "Download video" | Choose from the list; each video becomes its own download. Up to 500 are listed |
| Files from FTP servers | Paste an `ftp://` or `ftps://` address | With a login: `ftp://name:password@server/file`. Only single files, over one connection. Encrypted if the server offers it |
| Torrents | Paste a magnet link or `.torrent` address, or open a torrent file | Web seeds are used together with peers. Parts are shared while downloading, never afterwards. Torrents that exist only in the new format (version 2) do not work |

Joining separate picture and sound needs ffmpeg. An installed copy on PATH is used; otherwise "Install" next to "Video tools" fetches one.

If a page that should work suddenly does not, the site has probably changed. Wormhole then offers "Try the newest yt-dlp", a version that is made every day.

## Live broadcasts
Wormhole records a live HLS stream from the moment you start until it ends, or until you press "Stop and save". The video then contains everything up to that point. "Pause" also keeps what was recorded, but what is broadcast during the pause is usually lost. Recordings do not hold up other downloads. Live DASH streams cannot be recorded.

## Missing parts
Sometimes a part of a stream is gone from the server. If that is at most 1% of the video, Wormhole saves the rest and tells you at which time something is missing. If more is missing, the download fails.

## Quality and subtitles
The arrow beside "Download video" lists the qualities and subtitle languages of that video, and "Sound only". "Add download" shows the same choices once you paste a link to a video. Without a choice, Settings decides.

Subtitles are saved as `.srt` files next to the video, and move with it. The languages you pick are remembered for later videos. Automatic subtitles are marked, because they contain mistakes; machine translations are not listed.

## Videos that need a login
Some videos are shown only to people who are logged in, or to some of them. If you can watch one in your browser, download it with the button on the video or from the extension's popup. Wormhole first asks without your login and uses it only if the site refuses. The login goes to that site alone, is stored encrypted, and is deleted when the download is finished. The site can then tell that the download came from your account. Addresses pasted into the app are always tried without a login, and so are videos from private windows.

## When a download fails
Click the download to see the reason and what you can do about it. What has arrived is kept.

- **Waiting:** after an outage, or while a site is busy, Wormhole tries again by itself for up to 24 hours. "Try again" does so at once.
- **Get a new link:** many links work only for some time. This button opens the page the download came from. Click the download there again, and Wormhole continues the old file if the new one has the same size.
- **This is a web page:** the address leads to a page and not to a file, and no video was found on it. Open it in the browser and click the download there, or save the page itself.
- **The connection is not secure:** the certificate of the site is wrong or has expired. Wormhole does not accept such files. First check the date and time of your PC.
- **Copy report:** copies the reason and the last steps, for an [issue](https://github.com/me-sakibbb/Wormhole/issues). It leaves out logins, and the part of addresses after the question mark. Read it before you post it.

If a direct connection fails, Wormhole also tries the proxy set in Windows.

## Changing the folder
Right-click a download, then choose "Change folder". It carries on undisturbed, and the file moves when it is complete. Finished files move at once.

## Speed graph
![The download list, with the speed, file map and servers of one download beside it](screenshot.png)

Click a download to see its speed. While it runs, the graph shows the last minute; afterwards it shows the whole download without pauses. Downloads made before this was added have no graph.

"Total time" below the graph is how long the download took from start to usable file, without pauses. For videos it is longer than the graph, because Wormhole first looks the video up and at the end puts its parts into one file. During that last step no data arrives, and Wormhole shows "Putting the video together" instead of a speed.

## Extra routes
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

## Updates
Wormhole tells you when there is a new version, shows what is new and installs it when you press "Download and install". Unfinished downloads go on afterwards. To look for a new version yourself, or to turn this off, open Settings, "Updates". What changed is listed in the [changelog](../CHANGELOG.md).

Each [release](https://github.com/me-sakibbb/Wormhole/releases) lists the SHA-256 of its installer, so that you can check your copy.
