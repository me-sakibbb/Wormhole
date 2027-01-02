# What is new in Wormhole

Each version's section becomes its release notes on GitHub, and Wormhole shows it when it offers the update. So write for users, in simple lists.

## Next version
- **Finds more videos and sounds.** The extension notices videos and audio however a page loads them. Sound players get a "Download audio" button.
- **Live broadcasts.** Wormhole records a live HLS stream until it ends or you press "Stop and save".
- **Playlists and albums.** Paste the address of one, or use the button on the video, and choose which videos you want.
- **More streams work:** with adverts in between, in several sections, with links that expire on the way, and with a few missing parts. If at most 1% is missing, the video is saved and Wormhole says where.
- **Files that come from forms**, and files from FTP servers.
- **Keeps trying.** After an outage Wormhole waits and continues by itself, for up to 24 hours.
- **Continues with a new link.** If a link has expired, "Get a new link" opens the page. Click the download there, and the old file continues.
- **Says what went wrong** and what you can do about it, with buttons for it. "Copy report" helps when you report a problem.
- Works with more servers: some refuse parts of files, compress files, set cookies on the way or can only be reached through the proxy set in Windows.
- Better file names and types when a server gives none or a wrong one.
- "Sound only" now works with MP3 files, which stay MP3 and keep their cover. FLAC, Ogg and WAV stay what they are, too.
- Magnet links in unusual forms work, and Wormhole says when nobody is sharing a torrent.
- Never replaces a partial file with a login page, and no longer hangs when a connection of a file of unknown size goes silent.

## 0.5.0
- **Much faster with big files that fit in memory.** Without a limit, 3 GB took 1.7 s in our tests instead of up to 23 s, and 10 GB 7 s instead of about 60 s. The file must fit in three quarters of your free memory; larger ones go straight to the disk, as before.
- These files are ready to use while Windows is still writing them to the disk. That can take about a minute with 10 GB. If the power fails in that time, the file can be damaged.
- **Up to 256 connections** for long downloads from sites that limit each connection. If you chose your own maximum in Settings, Wormhole keeps to it.
- Disc images are ready much sooner: 3 GB took 2.4 s instead of 17.7 s.
- The next file from the same site starts sooner for up to 4 minutes, instead of 50 seconds.

## 0.4.0
- **Much faster with big files.** In our tests, 1 GB from a site that limits each connection took 3.4 s, and without a limit 0.5 s.
- **Much faster with files that take only seconds.** Wormhole finds the best number of connections sooner, and a slow disk no longer holds up files of up to 4 GB: they are ready while Windows is still writing them. If the power fails in the seconds after a download, the file may be incomplete, as with files saved by other programs.
- Faster on sites that are slow to answer, and when some connections are much slower than others.
- Faster with large files from sites that allow only a few connections. Wormhole sometimes used one or two fewer than allowed.
- The next file from the same site starts sooner, because a few connections stay open for up to 50 seconds.

## 0.3.0
- **Updates inside the app.** Wormhole tells you about a new version, shows what is new and installs it with one click. You can turn this off in Settings, under "Updates".
- Updating also works while the browser is open.

## 0.2.0
- A setup guide opens the first time. It covers the theme, the download folder, connecting Chrome or Edge, video tools and extra speed. You can open it again from the top of Settings.
- Videos that need a login can be downloaded with the button on the video or from the extension's popup. Your browser's login is used only if the site refuses without it.
- Slightly faster when your own internet connection is the limit: 100 MB at 100 Mbit/s took 8.1 s in our test.

## 0.1.0
- The first version.
