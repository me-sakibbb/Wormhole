import { innerPlaylists, loadRules, offers, shouldCapture, showsButton, videoKind } from "./rules.js";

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
const requests = new Map(); // address -> { method, headers, at }

chrome.webRequest.onSendHeaders.addListener((d) => {
  requests.delete(d.url); // Re-insert, so the oldest entry is always first.
  requests.set(d.url, {
    method: d.method,
    headers: (d.requestHeaders ?? []).filter((h) => h.value && !SKIP.has(h.name.toLowerCase())).map((h) => [h.name, h.value]),
    at: Date.now(),
  });
  for (const [url, r] of requests) {
    if (requests.size <= 300 && Date.now() - r.at < 120_000) break;
    requests.delete(url);
  }
}, { urls: ["http://*/*", "https://*/*"], types: ["main_frame", "sub_frame", "xmlhttprequest", "media", "other"] }, ["requestHeaders", "extraHeaders"]);

async function headersFor(url, referrer) {
  const seen = requests.get(url);
  if (seen) return seen.headers;
  const headers = [["User-Agent", navigator.userAgent]];
  if (referrer) headers.push(["Referer", referrer]);
  return headers;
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
  // Forms that produce a file cannot be repeated safely.
  if ((requests.get(url)?.method ?? "GET") !== "GET") return;
  takeOver(item, url).then((taken) => {
    if (!taken) return suggest();
    // The name must be settled before the browser will drop its copy.
    suggest();
    chrome.downloads.cancel(item.id).catch(() => {}).then(() => chrome.downloads.erase({ id: item.id }));
  }, () => suggest());
  return true; // The browser holds the file until suggest() is called.
});

async function takeOver(item, url) {
  if (item.incognito || !shouldCapture(await loadRules(), { url, page: item.referrer, name: item.filename, size: item.totalBytes })) return false;
  const reply = await send({
    type: "capture",
    url,
    headers: await headersFor(url, item.referrer),
    name: item.filename.split(/[\\/]/).pop() || null,
    size: item.totalBytes > 0 ? item.totalBytes : null,
    mime: item.mime || null,
  });
  if (!reply.ok) console.info("left to the browser:", reply.error);
  return reply.ok;
}

// --- Videos playing on a page ----------------------------------------------------------

/** Kept in session storage, which stays in memory and outlives this worker. */
const videosKey = (tabId) => `videos-${tabId}`;
let saving = Promise.resolve(); // One change at a time, so none is lost.

function changeVideos(tabId, change) {
  saving = saving.then(async () => {
    const key = videosKey(tabId);
    const before = (await chrome.storage.session.get(key))[key] ?? [];
    const after = change(before);
    if (after === before) return;
    await chrome.storage.session.set({ [key]: after });
    await chrome.action.setBadgeText({ tabId, text: after.length ? String(after.length) : "" });
  }).catch(() => {}); // The tab may be gone already.
}

chrome.webRequest.onResponseStarted.addListener((d) => {
  if (d.tabId < 0 || d.statusCode >= 300 || d.initiator?.startsWith("chrome-extension:")) return;
  if (d.type === "main_frame") return changeVideos(d.tabId, () => []);
  const mime = d.responseHeaders?.find((h) => h.name.toLowerCase() === "content-type")?.value ?? "";
  const kind = videoKind({ url: d.url, type: d.type, mime });
  if (!kind) return;
  const headers = requests.get(d.url)?.headers ?? [["User-Agent", navigator.userAgent]];
  changeVideos(d.tabId, (list) => (list.length >= 20 || list.some((v) => v.url === d.url) ? list : [...list, { url: d.url, kind, headers, frame: d.frameId }]));
}, { urls: ["http://*/*", "https://*/*"], types: ["main_frame", "xmlhttprequest", "media", "other"] }, ["responseHeaders"]);

chrome.tabs.onRemoved.addListener((tabId) => chrome.storage.session.remove(videosKey(tabId)));

const videosOf = async (tabId) => (await chrome.storage.session.get(videosKey(tabId)))[videosKey(tabId)] ?? [];

async function videoLink({ tabId, url, title }) {
  const found = (await videosOf(tabId)).find((v) => v.url === url);
  if (!found) throw new Error("the video is no longer on the page");
  // A plain file keeps its own name, because the title lacks the file type.
  return { ...found, name: found.kind === "stream" ? title || null : null };
}

async function addVideo(video) {
  try { return await send({ type: "add", links: [await videoLink(video)] }); } catch (e) { return { ok: false, error: e.message }; }
}

// --- The button on videos ---------------------------------------------------------------

/** Players load a main playlist and then the ones inside it. Only the main one is of use. */
async function withoutInner(list) {
  if (list.filter((o) => o.kind === "stream").length < 2) return list;
  const inner = await Promise.all(list.filter((o) => o.kind === "stream").map(async ({ url }) => {
    try {
      const reply = await fetch(url, { credentials: "include", signal: AbortSignal.timeout(2500) });
      return innerPlaylists(await reply.text(), reply.url);
    } catch { return []; }
  }));
  const plain = (u) => u.split("?")[0]; // The part after "?" often changes with each request.
  const known = new Set(inner.flat().map(plain));
  return list.filter((o) => o.kind !== "stream" || !known.has(plain(o.url)));
}

/** Messages from button.js, which runs inside websites, so nothing in them is trusted. */
async function fromButton(m, { tab, frameId, url }) {
  const sender = /^https?:/.test(url ?? "") ? url : tab.url; // Frames without an address belong to the page.
  if (!showsButton(await loadRules(), tab.url ?? sender)) return m.type === "button" ? { show: false } : { ok: false, error: "turned off for this site" };
  if (m.type === "button") return { show: true };
  const origin = (u) => { try { return new URL(u).origin; } catch { return null; } };
  if (m.type === "offers") {
    // A page may only name addresses of its own site as the page about a video.
    const page = origin(m.page) === origin(sender) ? m.page : sender;
    return { offers: await withoutInner(offers({ videos: await videosOf(tab.id), frame: frameId, src: String(m.src ?? ""), page, sure: !!m.sure })) };
  }
  const { url: wanted, kind } = m.offer ?? {};
  const link = async () => {
    if (kind === "stream") return videoLink({ tabId: tab.id, url: wanted, title: tab.title });
    if (!/^https?:/.test(wanted ?? "")) throw new Error("that is not a web address");
    if (kind === "file") return { url: wanted, kind, headers: await headersFor(wanted, sender) };
    if (kind === "video" && origin(wanted) === origin(sender)) return { url: wanted, kind, cookies: await cookiesFor(wanted, tab.incognito) };
    throw new Error("unknown request");
  };
  if (m.type === "options") return send({ type: "options", link: await link() }, LONG_WAIT);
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

async function addLinks(urls, page, incognito) {
  // Messages have a size limit, which the cookies of very many links would exceed.
  const few = urls.length <= 20;
  const links = await Promise.all(urls.map(async (url) => ({ url, headers: await headersFor(url, page), cookies: few ? await cookiesFor(url, incognito) : [] })));
  const reply = await send({ type: "add", links });
  flash(reply.ok ? "✓" : "!");
  return reply;
}

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "link") {
    const url = info.mediaType ? info.srcUrl : info.linkUrl;
    if (/^(https?|magnet):/.test(url ?? "")) addLinks([url], info.pageUrl, tab?.incognito); else flash("!");
  } else if (info.menuItemId === "all") {
    chrome.tabs.create({ url: `links.html?tab=${tab.id}`, index: tab.index + 1 });
  }
});

chrome.runtime.onMessage.addListener((m, sender, respond) => {
  if (sender.id !== chrome.runtime.id) return;
  if (m.type === "bypass") { bypassUntil = Date.now() + 4000; return; }
  if (["button", "offers", "options", "grab"].includes(m.type) && sender.tab) {
    fromButton(m, sender).then(respond, (e) => respond({ ok: false, error: e.message }));
    return true;
  }
  // The rest is only for our own pages, not for scripts running inside websites.
  if (!sender.url?.startsWith(chrome.runtime.getURL(""))) return;
  if (m.type === "ping" || m.type === "show") { send({ type: m.type }).then(respond); return true; }
  if (m.type === "video") { addVideo(m).then(respond); return true; }
  if (m.type === "page") { cookiesFor(m.url, m.incognito).then((cookies) => send({ type: "add", links: [{ url: m.url, kind: "video", cookies }] })).then(respond); return true; }
  if (m.type === "add") { addLinks(m.urls, m.page, sender.tab?.incognito).then(respond); return true; }
});
