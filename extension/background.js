import { cookieHeader, formBody, innerPlaylists, isPrivate, listed, loadRules, mediaOf, offers, refererFor, remember, shouldCapture, showsButton, tallest } from "./rules.js";

const HOST = "app.wormhole.host";
const VERSION = 1;
const WAIT = 12_000;
/** Reading a video page takes the app a while. */
const LONG_WAIT = 125_000;

// --- Talking to the app -------------------------------------------------------------

let port = null;
let nextId = 1;
const waiting = new Map();

function connect() {
  // An open port also keeps this service worker alive while a reply is due.
  port = chrome.runtime.connectNative(HOST);
  port.onMessage.addListener((m) => {
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
    if (waiting.size === 0) disconnectSoon();
  });
  port.onDisconnect.addListener(() => {
    const error = chrome.runtime.lastError?.message ?? "disconnected";
    port = null;
    for (const done of waiting.values()) done({ ok: false, error });
    waiting.clear();
  });
}

let idle;
function disconnectSoon() {
  clearTimeout(idle);
  idle = setTimeout(() => {
    if (waiting.size === 0) { port?.disconnect(); port = null; }
  }, 20_000);
}

/** Never rejects: every failure comes back as { ok: false, error }. */
function send(message, wait = WAIT) {
  return new Promise((resolve) => {
    clearTimeout(idle);
    const id = nextId++;
    const timer = setTimeout(() => { waiting.delete(id); resolve({ ok: false, error: "no reply" }); }, wait);
    waiting.set(id, (reply) => { clearTimeout(timer); resolve(reply); });
    try {
      if (!port) connect();
      port.postMessage({ v: VERSION, id, ...message });
    } catch (e) {
      waiting.delete(id);
      clearTimeout(timer);
      resolve({ ok: false, error: String(e) });
    }
  });
}

// --- Remembering how the browser asked for each address ------------------------------

const SKIP = new Set(["host", "range", "if-range", "accept-encoding", "connection", "content-length"]);
const requests = new Map(); // address -> { method, headers, at, tabId, form }
const WEB = ["http://*/*", "https://*/*"];

/** Bodies of forms on their way, by request. Only until the headers are known, a moment later. */
const bodies = new Map();
chrome.webRequest.onBeforeRequest.addListener((d) => {
  if (d.method !== "POST" || !d.requestBody) return;
  bodies.set(d.requestId, d.requestBody);
  if (bodies.size > 20) bodies.delete(bodies.keys().next().value);
}, { urls: WEB, types: ["main_frame", "sub_frame"] }, ["requestBody"]);

chrome.webRequest.onSendHeaders.addListener((d) => {
  const headers = (d.requestHeaders ?? []).filter((h) => h.value && !SKIP.has(h.name.toLowerCase())).map((h) => [h.name, h.value]);
  const body = bodies.get(d.requestId);
  bodies.delete(d.requestId);
  requests.delete(d.url); // Re-insert, so the oldest entry is always first.
  requests.set(d.url, {
    method: d.method,
    headers,
    at: Date.now(),
    tabId: d.tabId,
    form: body ? formBody(body, headers.find(([n]) => n.toLowerCase() === "content-type")?.[1] ?? "") : null,
  });
  for (const [url, r] of requests) {
    if (requests.size <= 300 && Date.now() - r.at < 120_000) break;
    requests.delete(url);
  }
}, { urls: WEB, types: ["main_frame", "sub_frame", "xmlhttprequest", "media", "object", "other"] }, ["requestHeaders", "extraHeaders"]);

const SECRET = /^(cookie|authorization)$/i;

/** The headers for a file linked on `page`. Private windows lend no login. */
async function headersFor(url, page, incognito) {
  const seen = requests.get(url);
  if (seen) return incognito ? seen.headers.filter(([n]) => !SECRET.test(n)) : seen.headers;
  const headers = [["User-Agent", navigator.userAgent]];
  const referer = page && refererFor(url, page);
  if (referer) headers.push(["Referer", referer]);
  const cookies = incognito || !/^https?:/.test(url) ? "" : await cookiesAsHeader(url, page);
  if (cookies) headers.push(["Cookie", cookies]);
  return headers;
}

/** What the browser itself would send, cookies that belong to one embedding site included. */
async function cookiesAsHeader(url, page) {
  let all;
  try { all = await chrome.cookies.getAll({ url, partitionKey: {} }); } catch { all = await chrome.cookies.getAll({ url }).catch(() => []); }
  let site = null;
  try { const { protocol, hostname } = new URL(page); site = { protocol, hostname }; } catch { /* Not from a page. */ }
  const key = all.map((c) => c.partitionKey?.topLevelSite).find((t) => {
    try { const u = new URL(t); return site && u.protocol === site.protocol && (site.hostname === u.hostname || site.hostname.endsWith(`.${u.hostname}`)); } catch { return false; }
  });
  return cookieHeader(all, key);
}

/** The page on which a download was started, for getting a new link later. */
async function pageOf(url, referrer) {
  const web = (u) => /^https?:/.test(u ?? "") && u !== url;
  let tab = await chrome.tabs.get(requests.get(url)?.tabId ?? -1).catch(() => null);
  // Links that open a new tab leave it empty.
  if (tab && !web(tab.url) && tab.openerTabId) tab = await chrome.tabs.get(tab.openerTabId).catch(() => null);
  return web(tab?.url) ? tab.url : web(referrer) ? referrer : null;
}

/** The user's login for a video page. The app uses it only if the site refuses without it. */
async function cookiesFor(url, incognito) {
  // Private windows have their own login, which must not be stored.
  if (incognito || !/^https?:/.test(url)) return [];
  const all = await chrome.cookies.getAll({ url }).catch(() => []);
  return all.map(({ domain, path, name, value, secure, expirationDate }) => ({ domain, path, name, value, secure, expirationDate }));
}

// --- Taking over downloads ------------------------------------------------------------

let bypassUntil = 0;

chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  if (item.byExtensionId === chrome.runtime.id || Date.now() < bypassUntil) return;
  const url = item.finalUrl || item.url;
  const seen = requests.get(url);
  // What a form sent must be known completely to ask for its file again.
  if ((seen?.method ?? "GET") !== "GET" && !(seen.method === "POST" && seen.form)) return;
  takeOver(item, url, seen?.form ?? null).then((taken) => {
    if (!taken) return suggest();
    // The name must be settled before the browser will drop its copy.
    suggest();
    chrome.downloads.cancel(item.id).catch(() => {}).then(() => chrome.downloads.erase({ id: item.id }));
  }, () => suggest());
  return true; // The browser holds the file until suggest() is called.
});

async function takeOver(item, url, form) {
  const rules = await loadRules();
  if (item.incognito || form && !rules.forms || !shouldCapture(rules, { url, page: item.referrer, name: item.filename, size: item.totalBytes })) return false;
  const reply = await send({
    type: form ? "form" : "capture",
    url,
    headers: await headersFor(url, item.referrer, false),
    name: item.filename.split(/[\\/]/).pop() || null,
    size: item.totalBytes > 0 ? item.totalBytes : null,
    mime: item.mime || null,
    page: await pageOf(url, item.referrer),
    form,
  });
  if (!reply.ok) console.info("left to the browser:", reply.error);
  return reply.ok;
}

// --- Videos playing on a page ----------------------------------------------------------

/** Kept in session storage, which stays in memory and outlives this worker. */
const videosKey = (tabId) => `videos-${tabId}`;
const pageKey = (tabId) => `page-${tabId}`;
const inSession = async (key) => (await chrome.storage.session.get(key))[key];
let saving = Promise.resolve(); // One change at a time, so none is lost.

function changeVideos(tabId, change) {
  saving = saving.then(async () => {
    const key = videosKey(tabId);
    const before = (await inSession(key)) ?? [];
    const after = change(before);
    if (after === before) return;
    await chrome.storage.session.set({ [key]: after });
    const n = listed(after).length;
    await chrome.action.setBadgeText({ tabId, text: n ? String(n) : "" });
  }).catch(() => {}); // The tab may be gone already.
}
const addFind = (tabId, find) => changeVideos(tabId, (list) => remember(list, { ...find, at: Date.now() }));

chrome.webRequest.onResponseStarted.addListener((d) => {
  if (d.initiator?.startsWith("chrome-extension:")) return;
  if (d.type === "main_frame") {
    changeVideos(d.tabId, () => []);
    chrome.storage.session.remove(pageKey(d.tabId));
  }
  // 304 means that the browser still had it.
  if (d.statusCode >= 300 && d.statusCode !== 304) return;
  const media = mediaOf({ url: d.url, type: d.type, status: d.statusCode, headers: d.responseHeaders });
  if (!media) return;
  const find = { url: d.url, ...media, headers: requests.get(d.url)?.headers ?? [["User-Agent", navigator.userAgent]] };
  if (d.tabId >= 0) return addFind(d.tabId, { ...find, frame: d.frameId });
  // A service worker asked on behalf of some tab of its site.
  if (/^https?:/.test(d.initiator ?? "")) tabOf(d.initiator).then((id) => { if (id !== undefined) addFind(id, find); });
}, { urls: WEB, types: ["main_frame", "sub_frame", "xmlhttprequest", "media", "object", "other"] }, ["responseHeaders"]);

async function tabOf(origin) {
  // Patterns know no ports, so compare the origins.
  const tabs = (await chrome.tabs.query({ url: WEB })).filter((t) => { try { return new URL(t.url).origin === origin; } catch { return false; } });
  return (tabs.find((t) => t.audible) ?? tabs.find((t) => t.active) ?? tabs[0])?.id;
}

/** Sites that change the page without loading it: what was found before steps back. */
chrome.tabs.onUpdated.addListener(async (tabId, { url }) => {
  if (!url) return;
  const before = await inSession(pageKey(tabId));
  await chrome.storage.session.set({ [pageKey(tabId)]: url });
  const plain = (u) => u?.split("#")[0];
  if (!before || plain(before) === plain(url)) return;
  // Some sites load the next video shortly before they change the address.
  changeVideos(tabId, (list) => list.map((v) => (Date.now() - v.at > 3000 ? { ...v, old: true } : v)));
});

chrome.tabs.onRemoved.addListener((tabId) => chrome.storage.session.remove([videosKey(tabId), pageKey(tabId), `protected-${tabId}`, `entries-${tabId}`]));

const videosOf = async (tabId) => (await inSession(videosKey(tabId))) ?? [];

/** Playlists that finder.js noticed. The page could have made them up, so nothing is fetched here. */
async function fromFinder(m, { tab, frameId, url: sender }) {
  const page = /^https?:/.test(sender ?? "") ? sender : tab.url;
  const headers = async (url) => requests.get(url)?.headers ?? [["User-Agent", navigator.userAgent], ...[refererFor(url, page)].filter(Boolean).map((r) => ["Referer", r])];
  if (typeof m.url === "string" && /^https?:/.test(m.url)) {
    const own = new URL(m.url).origin === new URL(page).origin;
    if (!own && !requests.has(m.url) && isPrivate(m.url)) return;
    return addFind(tab.id, { url: m.url, kind: "stream", sound: false, size: null, mime: "", player: false, frame: frameId, headers: await headers(m.url) });
  }
  if (typeof m.text !== "string" || m.text.length > 500_000) return;
  // It needs some address to be told apart by; the addresses inside are usually complete.
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(m.text)));
  const url = `${page.split("#")[0]}#playlist-${[...digest.slice(0, 8)].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
  addFind(tab.id, { url, kind: "stream", text: m.text, sound: false, size: null, mime: "", player: false, frame: frameId, headers: await headers(page) });
}

async function videoLink({ tabId, url }) {
  const found = (await videosOf(tabId)).find((v) => v.url === url);
  if (!found) throw new Error("the video is no longer on the page");
  const tab = await chrome.tabs.get(tabId);
  return {
    url,
    kind: found.kind,
    headers: tab.incognito ? found.headers.filter(([n]) => !SECRET.test(n)) : found.headers,
    playlist: found.text ?? null,
    page: tab.url,
    // A plain file keeps its own name, because the title lacks the file type.
    name: found.kind === "stream" ? tab.title || null : null,
  };
}

async function addVideo(video) {
  try { return await send({ type: "add", links: [await videoLink(video)] }); } catch (e) { return { ok: false, error: e.message }; }
}

/** A web page for yt-dlp. Players that are embedded elsewhere often ask where. */
async function pageLink(url, tab) {
  const referer = tab.url !== url && refererFor(url, tab.url);
  return { url, kind: "video", page: tab.url, headers: referer ? [["Referer", referer]] : [], cookies: await cookiesFor(url, tab.incognito) };
}

// --- The button on videos ---------------------------------------------------------------

/** Reads the playlists among the finds: what is inside them is no find of its own. */
async function readPlaylists(list) {
  const plain = (u) => u.split("?")[0]; // The part after "?" often changes with each request.
  const read = await Promise.all(list.map(async (v) => {
    if (v.kind !== "stream") return v;
    try {
      let { text, url: base } = v;
      if (!text) {
        const reply = await fetch(v.url, { credentials: "include", signal: AbortSignal.timeout(2500) });
        [text, base] = [await reply.text(), reply.url];
      }
      return { ...v, height: tallest(text), inner: innerPlaylists(text, base).map(plain) };
    } catch { return v; }
  }));
  const inner = new Set(read.flatMap((v) => v.inner ?? []));
  return read.filter((v) => v.kind !== "stream" || !inner.has(plain(v.url)));
}

async function withoutInner(list, videos) {
  if (list.filter((o) => o.kind === "stream").length < 2) return list;
  const kept = new Set((await readPlaylists(videos.filter((v) => list.some((o) => o.url === v.url)))).map((v) => v.url));
  return list.filter((o) => o.kind !== "stream" || kept.has(o.url));
}

/** For the popup: everything found in a tab, and what stands in the way. */
async function found({ tabId, quick }) {
  const tab = await chrome.tabs.get(tabId);
  const all = listed(await videosOf(tabId)).reverse();
  const list = quick ? all : await readPlaylists(all);
  return {
    videos: list.map(({ url, kind, sound, size, mime, height }) => ({ url, kind, sound, size, mime, height })),
    title: tab.title,
    protected: !!(await inSession(`protected-${tabId}`)),
  };
}

/** Videos chosen from the list of a page. */
async function addEntries(entries, page, tab, pick) {
  for (let i = 0; i < entries.length; i += 20) {
    const links = await Promise.all(entries.slice(i, i + 20).map(async ({ url, title, kind }) => ({
      url, kind, page, name: kind === "file" ? null : title, pick,
      headers: url === page ? [] : await headersFor(url, page, tab.incognito),
      cookies: kind === "video" ? await cookiesFor(url, tab.incognito) : [],
    })));
    const reply = await send({ type: "add", links });
    if (!reply.ok) return reply;
  }
  return { ok: true };
}

/** Messages from button.js, which runs inside websites, so nothing in them is trusted. */
async function fromButton(m, { tab, frameId, url }) {
  const sender = /^https?:/.test(url ?? "") ? url : tab.url; // Frames without an address belong to the page.
  if (!showsButton(await loadRules(), tab.url ?? sender)) return m.type === "button" ? { show: false } : { ok: false, error: "turned off for this site" };
  if (m.type === "button") return { show: true };
  if (m.type === "protected") return chrome.storage.session.set({ [`protected-${tab.id}`]: true });
  const origin = (u) => { try { return new URL(u).origin; } catch { return null; } };
  if (m.type === "offers") {
    // A page may only name addresses of its own site as the page about a video.
    const page = origin(m.page) === origin(sender) ? m.page : sender;
    const videos = await videosOf(tab.id);
    return { offers: await withoutInner(offers({ videos, frame: frameId, src: String(m.src ?? ""), page, top: tab.url, sure: !!m.sure }), videos) };
  }
  const { url: wanted, kind } = m.offer ?? {};
  const link = async () => {
    if (kind === "stream") return videoLink({ tabId: tab.id, url: wanted });
    if (!/^https?:/.test(wanted ?? "")) throw new Error("that is not a web address");
    if (kind === "file") return { url: wanted, kind, page: tab.url, headers: await headersFor(wanted, sender, tab.incognito) };
    if (kind === "video" && (origin(wanted) === origin(sender) || wanted === tab.url)) return pageLink(wanted, tab);
    throw new Error("unknown request");
  };
  const listKey = `entries-${tab.id}`;
  if (m.type === "options") {
    const reply = await send({ type: "options", link: await link() }, LONG_WAIT);
    // Kept here, so that the page can choose from the list but add nothing to it.
    if (reply.menu?.entries?.length) await chrome.storage.session.set({ [listKey]: { page: wanted, entries: reply.menu.entries } });
    return reply;
  }
  if (Array.isArray(m.entries)) {
    const list = await inSession(listKey);
    if (list?.page !== wanted) throw new Error("the list is no longer known");
    const links = [...new Set(m.entries)].map((i) => list.entries[i]).filter(Boolean);
    return addEntries(links, wanted, tab, m.pick ?? null);
  }
  return send({ type: "add", links: [{ ...(await link()), pick: m.pick ?? null }] });
}

// --- Menus and messages ----------------------------------------------------------------

chrome.runtime.onInstalled.addListener(async ({ reason }) => {
  // Lets the setup guide in the app show that the browser is connected.
  if (reason === "install") send({ type: "ping" });
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: "link", title: "Download with Wormhole", contexts: ["link", "image", "video", "audio"] });
    chrome.contextMenus.create({ id: "all", title: "Choose from all links on this page", contexts: ["page", "selection"] });
  });
  // Pages that are already open get the button too, without having to be reloaded.
  for (const tab of await chrome.tabs.query({ url: ["http://*/*", "https://*/*"] }))
    chrome.scripting.executeScript({ target: { tabId: tab.id, allFrames: true }, files: ["button.js"] }).catch(() => {});
});

function flash(text) {
  chrome.action.setBadgeText({ text });
  setTimeout(() => chrome.action.setBadgeText({ text: "" }), 3000);
}

async function addLinks(urls, page, incognito, referer = page) {
  // Messages have a size limit, which the cookies of very many links would exceed.
  for (let i = 0; i < urls.length; i += 20) {
    const links = await Promise.all(urls.slice(i, i + 20).map(async (url) => ({
      url, page, headers: await headersFor(url, referer, incognito), cookies: await cookiesFor(url, incognito),
    })));
    const reply = await send({ type: "add", links });
    if (!reply.ok || i + 20 >= urls.length) { flash(reply.ok ? "✓" : "!"); return reply; }
  }
  return { ok: true };
}

/** A video or sound that plays from memory has no address, so take what the page has loaded for it. */
async function addPlaying(info, tab) {
  const videos = await videosOf(tab.id);
  const page = info.frameUrl ?? info.pageUrl;
  const [best] = await withoutInner(offers({ videos, frame: info.frameId ?? 0, src: "", page, top: tab.url, sure: false }), videos);
  const reply = best.kind === "video" ? await send({ type: "add", links: [await pageLink(best.url, tab)] }) : await addVideo({ tabId: tab.id, url: best.url });
  flash(reply.ok ? "✓" : "!");
}

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "link") {
    const url = info.mediaType ? info.srcUrl : info.linkUrl;
    if (/^(https?|ftps?|magnet):/.test(url ?? "")) addLinks([url], info.pageUrl, tab?.incognito, info.frameUrl ?? info.pageUrl);
    else if (["video", "audio"].includes(info.mediaType) && tab?.id >= 0) addPlaying(info, tab);
    else flash("!");
  } else if (info.menuItemId === "all") {
    chrome.tabs.create({ url: `links.html?tab=${tab.id}`, index: tab.index + 1 });
  }
});

chrome.runtime.onMessage.addListener((m, sender, respond) => {
  if (sender.id !== chrome.runtime.id) return;
  if (m.type === "bypass") { bypassUntil = Date.now() + 4000; return; }
  if (["button", "offers", "options", "grab", "protected"].includes(m.type) && sender.tab) {
    fromButton(m, sender).then(respond, (e) => respond({ ok: false, error: e.message }));
    return true;
  }
  if (m.type === "playlist" && sender.tab) { fromFinder(m, sender).catch(() => {}); return; }
  // The rest is only for our own pages, not for scripts running inside websites.
  if (!sender.url?.startsWith(chrome.runtime.getURL(""))) return;
  if (m.type === "ping" || m.type === "show") { send({ type: m.type }).then(respond); return true; }
  if (m.type === "video") { addVideo(m).then(respond); return true; }
  if (m.type === "found") { found(m).then(respond, () => respond(null)); return true; }
  if (m.type === "page") { chrome.tabs.get(m.tabId).then((tab) => pageLink(tab.url, tab)).then((link) => send({ type: "add", links: [link] })).then(respond, (e) => respond({ ok: false, error: e.message })); return true; }
  if (m.type === "add") { addLinks(m.urls, m.page, sender.tab?.incognito).then(respond); return true; }
});
