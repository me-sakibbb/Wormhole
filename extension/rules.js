export const DEFAULTS = {
  enabled: true,
  /** Show a download button on videos. */
  button: true,
  /** Smaller files stay in the browser. */
  minSize: 1_000_000,
  /** File types to leave alone, such as "pdf". */
  skipTypes: [],
  /** Sites to leave alone; covers their subdomains. */
  skipSites: [],
};

export async function loadRules() {
  return { ...DEFAULTS, ...(await chrome.storage.local.get(Object.keys(DEFAULTS))) };
}

function host(url) {
  try { return new URL(url).hostname; } catch { return ""; }
}

const skipped = (rules, url) => rules.skipSites.some((s) => host(url) === s || host(url).endsWith(`.${s}`));

/** Whether videos on this page get a download button. */
export const showsButton = (rules, page) => rules.enabled && rules.button && !skipped(rules, page);

export function shouldCapture(rules, { url, page, name, size }) {
  if (!rules.enabled || !/^https?:/.test(url)) return false;
  if (size > 0 && size < rules.minSize) return false;
  const type = (name ?? "").split(".").pop().toLowerCase();
  if (rules.skipTypes.includes(type)) return false;
  return ![url, page].some((u) => skipped(rules, u));
}

/** "stream" for a playlist, "file" for a whole video or sound file, otherwise null. */
export function videoKind({ url, type, mime }) {
  let path = "";
  try { path = new URL(url).pathname.toLowerCase(); } catch { return null; }
  mime = mime.split(";")[0].trim().toLowerCase();
  if (/\.(m3u8|mpd)$/.test(path) || /^(application|audio)\/(x-|vnd\.apple\.)?mpegurl$/.test(mime) || mime === "application/dash+xml") return "stream";
  return type === "media" && /^(video|audio)\//.test(mime) ? "file" : null;
}

/** Addresses of the other playlists that an HLS playlist refers to. */
export function innerPlaylists(text, base) {
  const found = [...text.matchAll(/^#EXT-X-(?:MEDIA|I-FRAME-STREAM-INF):.*URI="([^"]+)"/gm), ...text.matchAll(/^#EXT-X-STREAM-INF:.*\r?\n(?:#.*\r?\n)*([^#\s].*)/gm)];
  return found.flatMap(([, uri]) => { try { return [new URL(uri.trim(), base).href]; } catch { return []; } });
}

/**
 * What a click on the button of one video can download, best guess first.
 * `videos` is what the tab has loaded, `src` the video's own address, and `page` the address
 * of the page or post about this video. `sure` means that the page is known to have it.
 */
export function offers({ videos, frame, src, page, sure }) {
  const pageOffer = { url: page, kind: "video" };
  if (sure) return [pageOffer];
  if (/^https?:/.test(src)) return [{ url: src, kind: "file" }];
  const streams = videos.filter((v) => v.kind === "stream");
  const near = streams.filter((v) => v.frame === frame);
  return [...(near.length ? near : streams).map(({ url }) => ({ url, kind: "stream" })), pageOffer];
}
