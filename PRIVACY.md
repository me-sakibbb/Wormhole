# Privacy

Wormhole has no account, no advertising and no tracking. Its author receives no data from you: there is no server that could collect any.

## The browser extension
The extension hands downloads from Chrome or Edge to the Wormhole app on the same PC. It sends data only to that app, through the browser's own "native messaging". Nothing goes to the author or to other companies.

| What it uses | Why | How long it is kept |
|---|---|---|
| Address, file name and size of a download | So that the app can download the file | In the app's download list, until you remove the entry |
| The headers of recent requests, which can contain cookies | So that downloads work on sites where you are logged in | In the browser's memory: for about two minutes, or as long as the tab is open if they belong to a video found there |
| Addresses of videos and streams that a page loads | For the download button on videos and the list in the popup | In the browser's memory, until the tab closes or shows another page |
| Cookies of a page whose video you download, or of links you send | So that a video that needs your login can be downloaded | Stored encrypted by the app, and deleted when the download is finished or you remove its entry |
| Your settings for the extension | To remember them | In the browser, until you remove the extension |

It does not record which pages you visit. In private windows it leaves downloads to the browser, and it does not pass on the login for video pages.

## The app
The app contacts:
- the servers of the files you download, and their mirrors. They see your IP address, as with any download
- GitHub, a few times a day, to look for a new version. You can turn this off in Settings, "Updates"
- the publishers of the video tools (yt-dlp, Deno and ffmpeg), if you press "Install" next to "Video tools"
- other people's computers, if you download a torrent. They see your IP address
- public DNS services, only if you turn on "Public DNS lookup for more servers"

The list of downloads and the settings stay on your PC.

## Questions
Open an [issue](https://github.com/me-sakibbb/Wormhole/issues), or report a security problem [privately](SECURITY.md).
