# Privacy

Wormhole has no account, no advertising and no tracking. Its author receives no data from you: there is no server that could collect any.

## The browser extension
The extension hands downloads from Chrome or Edge to the Wormhole app on the same PC. It sends data only to that app, through the browser's own "native messaging". Nothing goes to the author or to other companies.

| What it uses | Why | How long it is kept |
|---|---|---|
| Address, file name and size of a download | So that the app can download the file | In the app's download list, until you remove the entry |
| The headers of recent requests, which can contain cookies | So that downloads work on sites where you are logged in | In the browser's memory: for about two minutes, or as long as the tab is open if they belong to a video found there |
| Addresses, names and sizes of videos, sounds and streams that a page loads | For the download button on players and the list in the popup | In the browser's memory, until the tab closes or shows another page |
| Playlists of streams. A small script in each page looks at the beginning of what the page loads, only to recognise them | So that videos are found that the browser does not show to extensions. Only the address of a playlist leaves the page, or its text if it has no address | Like the addresses above. A playlist without an address is stored with its download |
| What you enter in a form, if the form leads to a download | To ask for the same file in the app. Passwords and files are part of it if the form has them; forms of the kind that can upload files are left alone. You can turn this off in the popup | In the browser's memory for about two minutes. The app uses it once and never stores it |
| The address of the page a download came from | So that you can go back for a new link | With the download, until you remove the entry |
| Cookies of a page whose video you download, or of links you send | So that a video that needs your login can be downloaded | Stored encrypted by the app, and deleted when the download is finished or you remove its entry |
| Your settings for the extension | To remember them | In the browser, until you remove the extension |

It does not record which pages you visit. In private windows it leaves downloads to the browser, and it never passes on a login.

## The app
The app contacts:
- the servers of the files you download, and their mirrors. They see your IP address, as with any download
- GitHub, a few times a day, to look for a new version. You can turn this off in Settings, "Updates"
- the publishers of the video tools (yt-dlp, Deno and ffmpeg), if you press "Install" next to "Video tools"
- the publisher of yt-dlp, if you press "Try the newest yt-dlp" after a video page failed
- other people's computers, if you download a torrent. They see your IP address
- public DNS services, only if you turn on "Public DNS lookup for more servers"

If a direct connection fails, the app uses the proxy set in Windows, so the proxy's operator sees the download as it would see one from your browser.

The list of downloads and the settings stay on your PC. So does a small log of what went wrong, without logins and without the part of addresses after the question mark. It leaves your PC only if you copy a report and send it to somebody.

## Questions
Open an [issue](https://github.com/me-sakibbb/Wormhole/issues), or report a security problem [privately](SECURITY.md).
