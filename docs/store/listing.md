# Store listing for the browser extension

Texts for the Edge Add-ons site and the Chrome Web Store. `python scripts/store.py wormhole-extension.zip` makes the package. Submit it to Edge first.

The extension must do what these texts say, so change them together with the code.

## Fields
| Field | Text |
|---|---|
| Name | Wormhole |
| Summary | Sends downloads to the Wormhole download manager. |
| Category | Chrome: Tools. Edge: Productivity |
| Language | English |
| Website | https://me-sakibbb.github.io/Wormhole/ |
| Support | https://github.com/me-sakibbb/Wormhole/issues |
| Privacy policy | https://github.com/me-sakibbb/Wormhole/blob/main/PRIVACY.md |

## Description
> Wormhole is a fast, free and open-source download manager for Windows. This extension connects it to your browser.
>
> You need the Wormhole app on a PC with Windows 10 or 11. The extension does nothing without it. Get the app at https://me-sakibbb.github.io/Wormhole/
>
> What the extension does:
> - Hands the downloads you start in the browser to Wormhole, which uses many connections per file and resumes after a lost connection or a crash
> - Adds "Download with Wormhole" to the right-click menu of links
> - Lists all links on a page, so that you can pick several at once
> - Works on sites where you are logged in
> - Can also show a download button on videos and sound players, and list those it finds on a page
> - Takes over files that a site sends after a form
>
> You stay in control:
> - Hold Alt while clicking to leave a download to the browser
> - Leave out small files, file types, forms or whole sites
> - Turn everything off with one switch
>
> No account, no adverts, no tracking. The extension talks only to the app on your own PC. The source code is public under the GNU GPL, version 3.
>
> Please download only what you are allowed to.

## Single purpose
> Sends downloads from the browser to the Wormhole download manager on the same PC.

## Why each permission is needed
| Permission | Reason |
|---|---|
| `downloads` | To notice a download the user starts, hand it to the app, and cancel the browser's copy once the app has accepted it. |
| `nativeMessaging` | To talk to the Wormhole app on the same PC. It is the only place the extension sends data to. |
| `webRequest` | To read, not change, three things. The headers the browser used for a file, so that the app can request it the same way, for example on a site that needs a login. The type of media a page loads, so that the download button and the popup can offer it. And what a form sends, if a download follows from it, so that the app can ask for the same file. The user can turn off this last part. |
| `cookies` | To pass the user's login for one page or link to the app when the user sends it there and the site needs a login. Never in the background, and not from private windows. |
| `contextMenus` | For "Download with Wormhole" and "Choose from all links on this page". |
| `scripting` | To add the download button on videos to pages that were already open when the extension was installed, and to read the links of a page when the user asks to choose from them. |
| `storage` | For the user's settings, and for the videos found on open tabs, which are kept in memory only. |
| Access to all sites | A download can start on any site, and only the user knows where. The Alt key, the link list and the download button on videos also have to work on every page. A small script (`finder.js`) runs as part of each page to recognise the playlists of video streams that a page loads from memory. It changes nothing, and hands on only the address of a playlist, or its text if it has none. |

Remote code: none. All code is in the package.

Data use: the extension handles authentication information (cookies), web addresses, and what the user entered in a form that leads to a download. All of it goes only to the user's own app, for the download the user started. Nothing is sold, passed on, or used for anything else.

## Notes for the reviewer
> The extension needs the free Wormhole app, a Windows program: https://github.com/me-sakibbb/Wormhole/releases/latest. Install it and open it once, then install the extension.
>
> To test: click any link to a file above 1 MB, for example an installer. The Wormhole window opens with the download, and the browser's own download is cancelled.
>
> The extension also shows a "Download video" or "Download audio" button on players, and its popup lists the videos and sounds of the current page. Both hand the address to the app. The app does not remove copy protection (DRM). The button can be switched off in the popup, for all sites or for one.
>
> The full source code is at https://github.com/me-sakibbb/Wormhole, in the folder "extension".
