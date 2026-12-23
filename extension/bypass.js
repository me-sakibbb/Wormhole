// Holding Alt while clicking leaves that download to the browser.
addEventListener("click", (e) => {
  if (e.altKey && e.isTrusted) chrome.runtime.sendMessage({ type: "bypass" }).catch(() => {});
}, true);
