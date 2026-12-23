import { loadRules, shouldCapture } from "./rules.js";

const HOST = "app.wormhole.host";
const VERSION = 1;
const WAIT = 12_000;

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
function send(message) {
  return new Promise((resolve) => {
    clearTimeout(idle);
    const id = nextId++;
    const timer = setTimeout(() => { waiting.delete(id); resolve({ ok: false, error: "no reply" }); }, WAIT);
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
}, { urls: ["http://*/*", "https://*/*"], types: ["main_frame", "sub_frame", "xmlhttprequest", "other"] }, ["requestHeaders", "extraHeaders"]);

async function headersFor(url, referrer) {
  const seen = requests.get(url);
  if (seen) return seen.headers;
  const headers = [["User-Agent", navigator.userAgent]];
  if (referrer) headers.push(["Referer", referrer]);
  return headers;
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

// --- Menus and messages ----------------------------------------------------------------

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: "link", title: "Download with Wormhole", contexts: ["link", "image", "video", "audio"] });
    chrome.contextMenus.create({ id: "all", title: "Choose from all links on this page", contexts: ["page", "selection"] });
  });
});

function flash(text) {
  chrome.action.setBadgeText({ text });
  setTimeout(() => chrome.action.setBadgeText({ text: "" }), 3000);
}

async function addLinks(urls, page) {
  const links = await Promise.all(urls.map(async (url) => ({ url, headers: await headersFor(url, page) })));
  const reply = await send({ type: "add", links });
  flash(reply.ok ? "✓" : "!");
  return reply;
}

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "link") {
    const url = info.mediaType ? info.srcUrl : info.linkUrl;
    if (/^https?:/.test(url ?? "")) addLinks([url], info.pageUrl); else flash("!");
  } else if (info.menuItemId === "all") {
    chrome.tabs.create({ url: `links.html?tab=${tab.id}`, index: tab.index + 1 });
  }
});

chrome.runtime.onMessage.addListener((m, sender, respond) => {
  if (sender.id !== chrome.runtime.id) return;
  if (m.type === "bypass") { bypassUntil = Date.now() + 4000; return; }
  // The rest is only for our own pages, not for scripts running inside websites.
  if (!sender.url?.startsWith(chrome.runtime.getURL(""))) return;
  if (m.type === "ping" || m.type === "show") { send({ type: m.type }).then(respond); return true; }
  if (m.type === "add") { addLinks(m.urls, m.page).then(respond); return true; }
});
