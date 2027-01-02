// Holding Alt while clicking leaves that download to the browser.
addEventListener("click", (e) => {
  if (e.altKey && e.isTrusted) chrome.runtime.sendMessage({ type: "bypass" }).catch(() => {});
}, true);

// Playlists that finder.js noticed. Pages can send such events too, so background.js checks them.
addEventListener("wormhole-playlist", (e) => {
  e.stopImmediatePropagation();
  if (typeof e.detail !== "string" || e.detail.length > 1_200_000) return;
  try {
    const { url, text } = JSON.parse(e.detail);
    chrome.runtime.sendMessage({ type: "playlist", url, text }).catch(() => {});
  } catch { /* Made up by the page, or this copy was cut off by an update. */ }
}, true);
