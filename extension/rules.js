export const DEFAULTS = {
  enabled: true,
  /** Show a download button on videos. */
  button: true,
  /** Also take over files that come from forms, which sends the form a second time. */
  forms: true,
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

const PLAYLIST = /\.(m3u8|mpd)(?![a-z0-9])/i;
const VIDEO = /\.(mp4|m4v|webm|mkv|mov|avi|flv|ogv|3gp|wmv|mpe?g)(?![a-z0-9])/i;
const SOUND = /\.(mp3|m4a|m4b|aac|ogg|oga|opus|flac|wav|wma|aiff?)(?![a-z0-9])/i;
/** Pieces of a stream, useless by themselves. */
const PART = /\.(ts|m2ts|m4s|m4f|m4i|cmf[vat]|mp4s)(?![a-z0-9])/i;
/** Smaller sounds are clicks and chimes of the page. */
const CHIME = 100_000;
/** What a player fetches by itself counts as a whole file only above this size. */
const WHOLE = 1_000_000;

const number = (v) => (/^\d+$/.test(v ?? "") ? Number(v) : null);

/**
 * What a reply that the browser received is good for: { kind, sound, size, mime, player }, or null.
 * `kind` is "stream" for a playlist and "file" for a whole video or sound file. `player` means
 * that a video or audio element, or a tab, loaded it directly.
 */
export function mediaOf({ url, type, status, headers }) {
  let address;
  try { address = new URL(url); } catch { return null; }
  const header = (name) => headers?.find((h) => h.name.toLowerCase() === name)?.value ?? "";
  const mime = header("content-type").split(";")[0].trim().toLowerCase();
  const size = number(/\/(\d+)\s*$/.exec(header("content-range"))?.[1]) ?? (status === 206 ? null : number(header("content-length")));
  const found = (kind, sound = false) => ({ kind, sound, size, mime, player: type !== "xmlhttprequest" && type !== "other" });
  // Without a type worth the name, as from a cache or a plain file server, the address decides.
  const vague = ["", "application/octet-stream", "binary/octet-stream", "text/plain", "application/x-download", "application/force-download"].includes(mime);
  let query = address.search;
  try { query = decodeURIComponent(query); } catch { /* Keep it as it is. */ }
  const names = [header("content-disposition"), address.pathname, query];
  if (/^(application|audio|video)\/(x-|vnd\.apple\.)?mpegurl$/.test(mime) || /^(application|video)\/(dash\+xml|vnd\.mpeg\.dash\.mpd)$/.test(mime)) return found("stream");
  if (PLAYLIST.test(address.pathname) && (vague || /xml$/.test(mime))) return found("stream");
  if (vague && PLAYLIST.test(query)) return found("stream");
  if (/^(video\/(mp2t|iso\.segment)|audio\/iso\.segment)$/.test(mime) || PART.test(address.pathname)) return null;
  const sound = mime.startsWith("audio/") || (!mime.startsWith("video/") && names.some((n) => SOUND.test(n)) && !names.some((n) => VIDEO.test(n)));
  const named = names.some((n) => VIDEO.test(n) || SOUND.test(n));
  const isMedia = /^(video|audio)\//.test(mime) || (vague && named);
  if (type === "media" ? !(isMedia || vague) : !isMedia) return null;
  if (sound && size !== null && size < CHIME) return null;
  // Parts of streams often look like small files. One with unknown size proves nothing.
  if (!found().player && (size ?? 0) < WHOLE) return null;
  return found("file", sound);
}

/** Players that reload a live playlist number each request. */
const plainly = (url) => url.replace(/([?&])_HLS_[a-z]+=[^&]*&?/g, "$1").replace(/[?&]$/, "");

/** Adds one find. The newest are kept, and playlists longer than files. */
export function remember(list, find, most = 50) {
  if (list.some((v) => plainly(v.url) === plainly(find.url) && !v.old)) return list;
  const all = [...list.filter((v) => plainly(v.url) !== plainly(find.url)), find];
  if (all.length > most) {
    const drop = [all.findIndex((v) => v.old), all.findIndex((v) => v.kind === "file" && !v.player), all.findIndex((v) => v.kind === "file"), 0].find((i) => i >= 0);
    all.splice(drop, 1);
  }
  // Playlists without an address are stored whole, so only a few of them.
  const whole = all.filter((v) => v.text);
  return whole.length > 4 ? all.filter((v) => v !== whole[0]) : all;
}

/** The finds worth showing: those of the current view, without the pieces that players put together. */
export function listed(list) {
  const now = list.filter((v) => !v.old);
  const all = now.length ? now : list;
  const folder = (v) => v.url.split("?")[0].replace(/[^/]*$/, "");
  const fetched = all.filter((v) => v.kind === "file" && !v.player);
  const isPart = (v) => fetched.includes(v) && (all.some((o) => o.kind === "stream") || fetched.filter((o) => folder(o) === folder(v)).length > 3);
  return all.filter((v) => !isPart(v));
}

const PRIVATE = /^(localhost|.*\.(localhost|local|internal|lan|home\.arpa)|(0|10|127|169\.254|192\.168|172\.(1[6-9]|2\d|3[01]))(\.\d+){2,3}|\[.*\])$/i;
/** Addresses that only work inside the user's own network. Names without a dot belong there too. */
export const isPrivate = (url) => { const h = host(url); return !h.includes(".") || PRIVATE.test(h); };

/** What a browser would send as the page a request came from. */
export function refererFor(url, page) {
  try {
    const [to, from] = [new URL(url), new URL(page)];
    if (!/^https?:$/.test(from.protocol) || (from.protocol === "https:" && to.protocol === "http:")) return null;
    from.hash = from.username = from.password = "";
    return to.origin === from.origin ? from.href : `${from.origin}/`;
  } catch { return null; }
}

/** The cookies that a request for `url` from a page on `topSite` would carry, as one header. */
export function cookieHeader(cookies, topSite) {
  const mine = (c) => !c.partitionKey?.topLevelSite || c.partitionKey.topLevelSite === topSite;
  return cookies.filter(mine).sort((a, b) => b.path.length - a.path.length).map((c) => (c.name ? `${c.name}=${c.value}` : c.value)).join("; ");
}

const FORM = "application/x-www-form-urlencoded";
/** The body of a form, one character per byte, and its type, or null if it must not or cannot be sent again. */
export function formBody(requestBody, contentType, most = 500_000) {
  // With file uploads the browser does not tell what was sent, and both look alike here.
  if (!requestBody || requestBody.error || /^multipart\//i.test(contentType)) return null;
  let bytes;
  if (requestBody.formData) {
    const pairs = Object.entries(requestBody.formData).flatMap(([k, all]) => all.map((v) => [k, v]));
    if (pairs.some(([, v]) => typeof v !== "string")) return null;
    bytes = new TextEncoder().encode(new URLSearchParams(pairs).toString());
  } else {
    const raw = requestBody.raw ?? [];
    if (raw.some((r) => r.file || !r.bytes)) return null;
    bytes = new Uint8Array(raw.reduce((n, r) => n + r.bytes.byteLength, 0));
    let at = 0;
    for (const r of raw) { bytes.set(new Uint8Array(r.bytes), at); at += r.bytes.byteLength; }
  }
  if (bytes.length > most) return null;
  let text = "";
  for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return { type: contentType || FORM, data: text };
}

/** The tallest picture that a playlist offers, or null. */
export function tallest(text) {
  const all = [...text.matchAll(/RESOLUTION=(\d+)x(\d+)/gi), ...text.matchAll(/<Representation\b[^>]*?\bwidth="(\d+)"[^>]*?\bheight="(\d+)"/gi)];
  return all.length ? Math.max(...all.map(([, w, h]) => Math.min(w, h))) : null;
}

/** Addresses of the other playlists that an HLS playlist refers to. */
export function innerPlaylists(text, base) {
  const found = [...text.matchAll(/^#EXT-X-(?:MEDIA|I-FRAME-STREAM-INF):.*URI="([^"]+)"/gm), ...text.matchAll(/^#EXT-X-STREAM-INF:.*\r?\n(?:#.*\r?\n)*([^#\s].*)/gm)];
  return found.flatMap(([, uri]) => { try { return [new URL(uri.trim(), base).href]; } catch { return []; } });
}

/**
 * What a click on the button of one video can download, best guess first.
 * `videos` is what the tab has loaded, `src` the video's own address, `page` the address
 * of the page or post about this video, and `top` that of the tab, which differs for embedded
 * players. `sure` means that the page is known to have it.
 */
export function offers({ videos, frame, src, page, top, sure }) {
  const pages = [{ url: page, kind: "video" }];
  if (sure) return pages;
  if (top && top !== page) pages.push({ url: top, kind: "video" });
  if (/^https?:/.test(src)) return [{ url: src, kind: "file" }];
  const near = (kind) => {
    const all = listed(videos).filter((v) => v.kind === kind);
    const here = all.filter((v) => v.frame === frame);
    return (here.length ? here : all).map(({ url }) => ({ url, kind })).reverse();
  };
  const streams = near("stream");
  return [...(streams.length ? streams : near("file")), ...pages];
}
