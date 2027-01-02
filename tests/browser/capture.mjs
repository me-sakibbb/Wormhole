// End-to-end test: a real browser, the extension, the relay and the app.
// usage: node capture.mjs chrome|edge <folder with wormhole-app.exe and wormhole-host.exe>
import { spawn, execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

const [which, bin] = process.argv.slice(2);
const exe = [
  ...(which === "edge" ? ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"]
    : ["C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe", `${process.env.LOCALAPPDATA}/Google/Chrome/Application/chrome.exe`]),
].find(existsSync);
if (!exe) { console.log(`${which}: not installed`); process.exit(2); }

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const root = mkdtempSync(join(tmpdir(), "wh-e2e-"));
const [profile, data, ours, theirs] = ["profile", "data", "wormhole", "browser"].map((d) => { const p = join(root, d); mkdirSync(p); return p; });
// The user's own yt-dlp, which the test app would not find in its empty folder.
const tools = `${process.env.LOCALAPPDATA}/Wormhole/tools`;
const ytdlp = [...(existsSync(tools) ? readdirSync(tools).map((d) => join(tools, d)) : []), ...process.env.PATH.split(";")].find((d) => existsSync(join(d, "yt-dlp.exe")));
const env = { ...process.env, PATH: `${process.env.PATH};${ytdlp ?? ""}`, WORMHOLE_DATA: data, WORMHOLE_PIPE: `-test-${process.pid}` };

// --- A site that behaves like real ones -------------------------------------------------
const file = randomBytes(6_000_000);
const hash = (b) => createHash("sha256").update(b).digest("hex");
let used = 0;
const seen = [];
const posts = []; // Bodies of forms.
const members = []; // Whether each request for the members' video had the login.
const site = createServer((q, r) => {
  const path = q.url.split("?")[0];
  seen.push(`${q.method} ${path} ${q.headers.range ?? ""}`);
  const page = (html) => r.writeHead(200, { "Content-Type": "text/html" }).end(html);
  const send = (name) => {
    const h = { "Content-Type": "application/zip", ETag: '"1"', "Accept-Ranges": "bytes", "Content-Disposition": `attachment; filename="${name}"` };
    const m = /bytes=(\d+)-(\d*)/.exec(q.headers.range ?? "");
    if (!m) return r.writeHead(200, { ...h, "Content-Length": file.length }).end(file);
    const [a, b] = [Number(m[1]), m[2] ? Number(m[2]) : file.length - 1];
    r.writeHead(206, { ...h, "Content-Length": b - a + 1, "Content-Range": `bytes ${a}-${b}/${file.length}` }).end(file.subarray(a, b + 1));
  };
  const port = site.address().port;
  if (path.startsWith("/hls/")) {
    try { return r.writeHead(200, { "Content-Type": path.endsWith("m3u8") ? "application/vnd.apple.mpegurl" : "video/mp2t" }).end(readFileSync(join(root, path))); }
    catch { return r.writeHead(404).end(); }
  }
  switch (path) {
    case "/": return page(`<a id=plain href=/plain.zip>a</a> <a id=private href=/private.zip>b</a> <a id=redirect href=/redirect>c</a>
      <a id=once href=/once.zip>d</a> <a id=alt href=/alt.zip>e</a> <a id=small href=/small>f</a><form id=form method=post action=/form.zip><input type=hidden name=a value="1 &amp;"><button>g</button></form>
      <form id=upload method=post enctype=multipart/form-data action=/upload.zip><input name=a value=1><button>h</button></form>`);
    case "/form.zip": case "/upload.zip": {
      let body = "";
      q.on("data", (d) => { body += d; }).on("end", () => { posts.push(`${path} ${body}`); if (q.method === "POST") send(path.slice(1)); else r.writeHead(405).end(); });
      return;
    }
    // Ways in which players load media without a telling address or type.
    case "/hidden": return page(`<title>Hidden film</title><script>fetch("/api/play?id=7").then((r) => r.text())</script>`);
    case "/xhr": return page(`<title>Xhr film</title><script>const x = new XMLHttpRequest(); x.open("GET", "/api/play?id=8"); x.responseType = "arraybuffer"; x.send()</script>`);
    case "/api/play": return r.writeHead(200, { "Content-Type": "application/json" }).end(readFileSync(join(root, "hls", "out.m3u8"), "utf8").replace(/^out/gm, `http://127.0.0.1:${port}/hls/out`));
    case "/memory": return page(`<title>Memory film</title><script>fetch("/api/odd").then((r) => r.json()).then(({ list }) => fetch(URL.createObjectURL(new Blob([list]))))</script>`);
    case "/api/odd": return r.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify({ list: readFileSync(join(root, "hls", "out.m3u8"), "utf8").replace(/^out/gm, `http://127.0.0.1:${port}/hls/out`) }));
    case "/worker": return page(`<title>Worker film</title><script>navigator.serviceWorker.register("/sw.js")</script>`);
    case "/sw.js": return r.writeHead(200, { "Content-Type": "text/javascript" }).end(`oninstall = (e) => e.waitUntil(fetch("/hls/out.m3u8?worker"))`);
    case "/raw": return page(`<title>Raw</title><video muted autoplay width=640 height=360 src=/stream/55></video>`);
    case "/stream/55": return r.writeHead(200, { "Content-Type": "application/octet-stream" }).end(readFileSync(join(root, "clip.mp4")));
    case "/song": return page(`<title>A song</title><body style="margin:120px"><audio controls src=/song.mp3></audio>`);
    case "/song.mp3": return r.writeHead(200, { "Content-Type": "audio/mpeg" }).end(readFileSync(join(root, "song.mp3")));
    case "/private2.zip": return /session=ok/.test(q.headers.cookie ?? "") ? send("private2.zip") : page("please log in");
    case "/film": return page(`<title>My film</title><script>fetch("/hls/out.m3u8")</script>`);
    case "/album/one.mp4": case "/album/two.mp4":
    case "/clip.mp4": try { return r.writeHead(200, { "Content-Type": "video/mp4" }).end(readFileSync(join(root, "clip.mp4"))); } catch { return r.writeHead(404).end(); }
    case "/members.mp4":
      members.push(/session=ok/.test(q.headers.cookie ?? ""));
      return members.at(-1) ? r.writeHead(200, { "Content-Type": "video/mp4" }).end(readFileSync(join(root, "clip.mp4"))) : r.writeHead(403).end();
    // The player shows nothing that could be found, but the page names two videos.
    case "/album": return page(`<title>Album</title><body style="margin:60px"><video muted autoplay width=640 height=360></video><canvas hidden></canvas>
      <template><video src="/album/one.mp4"></video><video src="/album/two.mp4"></video></template>
      <script>const c = document.querySelector("canvas"); setInterval(() => c.getContext("2d").fillRect(0, 0, 9, 9), 40); document.querySelector("video").srcObject = c.captureStream()</script>`);
    case "/watch": return page(`<title>A clip</title><body style="margin:60px"><video muted autoplay width=640 height=360 src=/clip.mp4></video>`);
    // As real players do: the picture comes from memory, after a main playlist and one inside it.
    case "/player": return page(`<title>Blob film</title><body style="margin:60px"><video muted width=640 height=360></video><script>(async () => {
      await fetch("/hls/main.m3u8"); await fetch("/hls/out.m3u8");
      const v = document.querySelector("video"); v.src = URL.createObjectURL(await (await fetch("/clip.mp4")).blob()); v.play();
    })()</script>`);
    case "/login": return r.writeHead(200, { "Set-Cookie": "session=ok; HttpOnly", "Content-Type": "text/html" }).end("ok");
    case "/private.zip": return /session=ok/.test(q.headers.cookie ?? "") ? send("private.zip") : page("please log in");
    case "/redirect": return r.writeHead(302, { Location: `http://localhost:${port}/redirected.zip` }).end();
    case "/once.zip": return used++ ? r.writeHead(403).end() : send("once.zip");
    case "/small": return r.writeHead(200, { "Content-Disposition": "attachment; filename=small.txt", "Content-Length": 2 }).end("hi");
    case "/favicon.ico": return r.writeHead(404).end();
    default: return send(path.slice(1));
  }
});
await new Promise((r) => site.listen(0, "0.0.0.0", r));
const base = `http://127.0.0.1:${site.address().port}`;

// --- The app and the browser --------------------------------------------------------------
{
  const db = new DatabaseSync(join(data, "wormhole.db"));
  db.exec("CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL)");
  db.prepare("INSERT INTO settings VALUES (1, ?)").run(JSON.stringify({ folder: ours }));
  db.close();
}
// The app registers itself with the browsers; put back whatever was there before.
const keys = ["Google", "Microsoft"].map((v) => ["HKCU", "Software", v, v === "Google" ? "Chrome" : "Edge", "NativeMessagingHosts", "app.wormhole.host"].join("\\"));
const reg = (...a) => { try { return String(execFileSync("reg", a, { stdio: ["ignore", "pipe", "ignore"] })); } catch { return ""; } };
const registered = keys.map((k) => /REG_SZ\s+(.+?)\r?\n/.exec(reg("query", k, "/ve"))?.[1]);

const startApp = () => spawn(join(resolve(bin), "wormhole-app.exe"), ["--hidden"], { env, stdio: "ignore" });
let app = startApp();
await sleep(2500);
mkdirSync(join(profile, "Default"));
writeFileSync(join(profile, "Default", "Preferences"), JSON.stringify({ download: { default_directory: theirs, prompt_for_download: false } }));
const browser = spawn(exe, [`--user-data-dir=${profile}`, "--remote-debugging-pipe", "--enable-unsafe-extension-debugging", "--no-first-run", // Covered windows ignore simulated clicks.
  "--disable-features=CalculateNativeWinOcclusion", "--disable-backgrounding-occluded-windows", "--no-default-browser-check", "about:blank"],
  { env, stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
let id = 0, buffer = "";
const waiting = new Map(), logs = [];
browser.stdio[4].on("data", (d) => {
  buffer += d;
  for (let i; (i = buffer.indexOf("\0")) >= 0; buffer = buffer.slice(i + 1)) {
    const m = JSON.parse(buffer.slice(0, i));
    if (m.id) waiting.get(m.id)?.(m);
    else if (/consoleAPICalled|exceptionThrown/.test(m.method)) logs.push(JSON.stringify(m.params.args?.map((a) => a.value ?? a.description) ?? m.params.exceptionDetails));
  }
});
const cdp = (method, params = {}, sessionId) => new Promise((ok, bad) => {
  waiting.set(++id, (m) => (m.error ? bad(new Error(`${method}: ${m.error.message}`)) : ok(m.result)));
  browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
});

const history = () => {
  const db = new DatabaseSync(join(data, "wormhole.db"), { readOnly: true });
  try { return db.prepare("SELECT name, state, error, path FROM downloads").all(); } finally { db.close(); }
};
const results = [];
const check = (name, ok, extra = "") => { results.push(ok); console.log(`${which}: ${ok ? "ok  " : "FAIL"} ${name} ${ok ? "" : extra}`); };
const names = (dir) => readdirSync(dir).filter((f) => !/crdownload|tmp$|\.wh/.test(f));
const arrives = async (dir, name) => {
  for (let i = 0; i < 60; i++) {
    if (names(dir).includes(name)) { await sleep(150); return hash(readFileSync(join(dir, name))) === hash(file); }
    await sleep(200);
  }
  return false;
};
try {
  const ext = await cdp("Extensions.loadUnpacked", { path: resolve(import.meta.dirname, "../../extension") });
  check("extension has the registered ID", readFileSync(join(data, "app.wormhole.host.json"), "utf8").includes(ext.id), ext.id);
  await sleep(800);
  const { targetInfos } = await cdp("Target.getTargets");
  const attach = async (t) => (await cdp("Target.attachToTarget", { targetId: t.targetId, flatten: true })).sessionId;
  // Edge also opens a sign-in dialog, which is a page but not a tab.
  const tab = await attach(targetInfos.find((t) => t.type === "page" && t.url === "about:blank"));
  const worker = targetInfos.find((t) => t.type === "service_worker" && t.url.includes(ext.id));
  const inWorker = worker && await attach(worker);
  if (worker) await cdp("Runtime.enable", {}, inWorker);
  /** What the browser thinks happened, for failure reports. */
  const downloads = async () => {
    const expression = `chrome.downloads.search({}).then((l) => l.map((d) => [d.url.split("/").pop(), d.state, d.error, d.filename].join(" ")))`;
    const r = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }, inWorker).catch((e) => ({ result: { value: String(e) } }));
    return JSON.stringify(r.result.value ?? r.exceptionDetails ?? r);
  };
  const go = async (url) => { await cdp("Page.navigate", { url }, tab); await cdp("Page.bringToFront", {}, tab); await sleep(700); };
  const click = async (sel, modifiers = 0) => {
    // Browsers drop simulated clicks while the screen is off or locked. Click again only if
    // the page never saw the first one, so that no download can start twice.
    const page = async (expression) => (await cdp("Runtime.evaluate", { returnByValue: true, expression }, tab)).result.value;
    await page(`window.clicked = false; addEventListener("click", () => { window.clicked = true; }, { capture: true, once: true })`);
    const { result } = await cdp("Runtime.evaluate", { returnByValue: true, expression: `(()=>{const r=document.querySelector("${sel}").getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()` }, tab);
    for (let i = 0; i < 10; i++) {
      for (const type of ["mousePressed", "mouseReleased"])
        await cdp("Input.dispatchMouseEvent", { type, x: result.value[0], y: result.value[1], button: "left", clickCount: 1, modifiers }, tab);
      await sleep(300);
      if (await page("window.clicked")) return;
      await cdp("Page.bringToFront", {}, tab);
    }
    throw new Error(`the page never received the click on ${sel}`);
  };
  const report = (dir) => `ours=${names(ours)} theirs=${names(theirs)} logs=${logs.splice(0)}`;

  await go(`${base}/login`);
  await go(base);
  await click("#plain");
  check("plain link goes to Wormhole", await arrives(ours, "plain.zip"), report());
  const window = () => String(execFileSync("powershell", ["-NoProfile", "-Command", `(Get-Process -Id ${app.pid}).MainWindowTitle`])).trim();
  check("the hidden app opens its window when a download starts", window() === "Wormhole", window());
  await click("#private");
  check("logged-in download works", await arrives(ours, "private.zip"), report());
  await click("#redirect");
  check("redirect to another site works", await arrives(ours, "redirected.zip"), report());
  await click("#once");
  check("single-use link stays in the browser", await arrives(theirs, "once.zip"), report());
  await click("#alt", 1);
  check("Alt+click stays in the browser", await arrives(theirs, "alt.zip"), report());
  await sleep(4200);
  await click("#small");
  for (let i = 0; i < 40 && !names(theirs).includes("small.txt"); i++) await sleep(200);
  check("small file stays in the browser", names(theirs).includes("small.txt"), report());
  await click("#form button");
  check("a file from a form goes to Wormhole", await arrives(ours, "form.zip"), `${report()} ${posts}`);
  await click("#upload button");
  check("a form that could hold files stays in the browser", await arrives(theirs, "upload.zip") && posts.filter((p) => p.startsWith("/upload")).length === 1, `${report()} ${posts}`);

  mkdirSync(join(root, "hls"));
  let ffmpeg = true;
  try {
    execFileSync("ffmpeg", "-v error -f lavfi -i testsrc2=size=320x180:duration=8 -f lavfi -i sine=duration=8 -c:a aac -c:v libx264 -preset ultrafast -g 25 -f hls -hls_time 1 -hls_playlist_type vod out.m3u8".split(" "), { cwd: join(root, "hls") });
  } catch { ffmpeg = false; console.log(`${which}: skipped the stream check, because ffmpeg is not installed`); }
  if (ffmpeg) {
    await go(`${base}/film`);
    const { targetId } = await cdp("Target.createTarget", { url: `chrome-extension://${ext.id}/links.html?tab=0`, background: true });
    const own = await attach({ targetId });
    await sleep(500);
    const expression = `(async () => {
      const all = await chrome.storage.session.get();
      const key = Object.keys(all).find((k) => k.startsWith("videos-") && all[k].some((v) => v.url.endsWith("/hls/out.m3u8")));
      if (!key) return "not detected: " + JSON.stringify(all);
      const reply = await chrome.runtime.sendMessage({ type: "video", tabId: Number(key.split("-")[1]), url: "${base}/hls/out.m3u8", title: "My film" });
      return reply.ok ? "ok" : reply.error;
    })()`;
    const r = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }, own);
    check("a playing stream is detected and sent", r.result.value === "ok", JSON.stringify(r));
    for (let i = 0; i < 60 && !names(ours).includes("My film.mp4"); i++) await sleep(200);
    check("the stream arrives as one video", names(ours).includes("My film.mp4"), `${report()} ${JSON.stringify(history())}`);
    await cdp("Target.closeTarget", { targetId });

    execFileSync("ffmpeg", "-v error -f lavfi -i testsrc2=size=640x360:duration=20 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -movflags +faststart clip.mp4".split(" "), { cwd: root });
    writeFileSync(join(root, "hls", "main.m3u8"), "#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"English\",LANGUAGE=\"en\",URI=\"en.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x180,SUBTITLES=\"s\"\nout.m3u8\n");
    writeFileSync(join(root, "hls", "en.m3u8"), "#EXTM3U\n#EXTINF:8,\nen.vtt\n#EXT-X-ENDLIST\n");
    writeFileSync(join(root, "hls", "en.vtt"), "WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n");
    execFileSync("ffmpeg", "-v error -f lavfi -i sine=duration=20 song.mp3".split(" "), { cwd: root });
    {
      const { targetId } = await cdp("Target.createTarget", { url: `chrome-extension://${ext.id}/links.html?tab=0`, background: true });
      const own = await attach({ targetId });
      const inOwn = async (expression) => { const r = await cdp("Runtime.evaluate", { expression: `(async () => { ${expression} })()`, awaitPromise: true, returnByValue: true }, own); return r.result.value ?? JSON.stringify(r); };
      await sleep(500);
      for (const [path, title, what] of [
        ["/hidden", "Hidden film", "a playlist without a telling name or type is found"],
        ["/xhr", "Xhr film", "a playlist loaded as raw data is found"],
        ["/memory", "Memory film", "a playlist that exists only in memory is found"],
        ["/worker", "Worker film", "a playlist loaded by a service worker is found"],
      ]) {
        await go(base + path);
        const sent = await inOwn(`
          const [tab] = (await chrome.tabs.query({})).filter((t) => t.url === "${base}${path}");
          for (let i = 0; i < 20; i++) {
            const { videos } = await chrome.runtime.sendMessage({ type: "found", tabId: tab.id });
            if (videos.length) { const r = await chrome.runtime.sendMessage({ type: "video", tabId: tab.id, url: videos[0].url }); return videos.length === 1 && r.ok ? "ok" : JSON.stringify([videos, r]); }
            await new Promise((r) => setTimeout(r, 150));
          }
          return "nothing found";`);
        for (let i = 0; i < 50 && !names(ours).includes(`${title}.mp4`); i++) await sleep(200);
        check(what, sent === "ok" && names(ours).includes(`${title}.mp4`), `${sent} ${report()} ${JSON.stringify(history())}`);
      }
      await go(`${base}/raw`);
      const raw = await inOwn(`const [tab] = (await chrome.tabs.query({})).filter((t) => t.url === "${base}/raw"); await new Promise((r) => setTimeout(r, 500)); return (await chrome.runtime.sendMessage({ type: "found", tabId: tab.id })).videos.map((v) => v.url.split("/").pop()).join();`);
      check("a video sent as unknown data is found", raw === "55", raw);
      const linked = await inOwn(`return (await chrome.runtime.sendMessage({ type: "add", urls: ["${base}/private2.zip"], page: "${base}/" })).ok`);
      check("a link that needs a login works without being opened first", linked === true && await arrives(ours, "private2.zip"), `${linked} ${report()} ${JSON.stringify(history())}`);
      await cdp("Target.closeTarget", { targetId });
    }
    if (ytdlp) {
      const { targetId } = await cdp("Target.createTarget", { url: `chrome-extension://${ext.id}/links.html?tab=0`, background: true });
      const own = await attach({ targetId });
      await sleep(500);
      const inWorker = async (expression) => {
        const worker = (await cdp("Target.getTargets")).targetInfos.find((t) => t.type === "service_worker" && t.url.startsWith(`chrome-extension://${ext.id}`));
        return cdp("Runtime.evaluate", { expression }, await attach(worker));
      };
      // Tests cannot open private windows with extensions, so the tab is made to look like one.
      const sendPage = async (incognito) => {
        await cdp("Runtime.evaluate", { expression: `chrome.runtime.sendMessage({ type: "found", tabId: 0 })`, awaitPromise: true }, own); // Wakes the worker.
        await inWorker(`globalThis.realGet ??= chrome.tabs.get.bind(chrome.tabs); chrome.tabs.get = async (id) => (id === -7 ? { id, url: "${base}/members.mp4", incognito: ${incognito} } : realGet(id)); 0`);
        const r = await cdp("Runtime.evaluate", { expression: `chrome.runtime.sendMessage({ type: "page", tabId: -7 })`, awaitPromise: true, returnByValue: true }, own);
        return r.result.value?.ok === true || JSON.stringify(r);
      };
      const ended = async (n) => { for (let i = 0; i < 200; i++) { const h = history().filter((d) => /members/.test(d.name)); if (h.length === n && h.every((d) => /done|failed/.test(d.state))) return h; await sleep(200); } return history(); };
      const sent = await sendPage(true);
      const [refused] = await ended(1);
      check("a private window's login is not used", sent === true && refused.state === "failed" && /log in there/.test(refused.error) && !members.includes(true), JSON.stringify([sent, refused, members]));
      members.length = 0;
      await sendPage(false);
      const all = await ended(2);
      const video = all.find((d) => d.state === "done");
      check("a video page that needs a login works", !!video && hash(readFileSync(video.path)) === hash(readFileSync(join(root, "clip.mp4"))), JSON.stringify([all, members]));
      check("the login is used only after a refusal", members[0] === false && members.includes(true), JSON.stringify(members));
      const db = new DatabaseSync(join(data, "wormhole.db"), { readOnly: true });
      check("the login is forgotten afterwards", db.prepare("SELECT count(*) AS n FROM downloads WHERE cookies IS NOT NULL").get().n === 0);
      db.close();
      const left = join(tmpdir(), "wormhole-login");
      check("no login file is left behind", !existsSync(left) || readdirSync(left).length === 0);
      await cdp("Target.closeTarget", { targetId });
    } else console.log(`${which}: skipped the login check, because yt-dlp is not installed`);

    /** Clicks the button; its insides are hidden from the page, so by position. */
    const press = async (path) => {
      await go(base + path);
      for (let i = 0; i < 20; i++) {
        const find = `(() => { const h = [...document.documentElement.children].at(-1); const r = h.getBoundingClientRect(); const v = document.querySelector("video").getBoundingClientRect(); return h.localName === "div" && r.width && r.right <= v.right && r.left >= v.left && r.top >= v.top && r.bottom <= v.bottom ? [r.x + 40, r.y + r.height / 2] : null; })()`;
        const at = (await cdp("Runtime.evaluate", { expression: find, returnByValue: true }, tab)).result.value;
        if (at) {
          if (process.env.SHOT) writeFileSync(`${process.env.SHOT}${path.slice(1)}.png`, Buffer.from((await cdp("Page.captureScreenshot", {}, tab)).data, "base64"));
          for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 }, tab);
          await sleep(1500);
          if (process.env.SHOT) writeFileSync(`${process.env.SHOT}${path.slice(1)}-sent.png`, Buffer.from((await cdp("Page.captureScreenshot", {}, tab)).data, "base64"));
          return true;
        }
        await sleep(200);
      }
      return false;
    };
    const saved = async (name) => { for (let i = 0; i < 50 && !names(ours).includes(name); i++) await sleep(200); return names(ours).includes(name); };
    check("a video gets a download button", await press("/watch"), report());
    check("the button downloads the video", await saved("clip.mp4"), `${report()} ${JSON.stringify(history())}`);
    check("a player gets a download button", await press("/player"), report());
    check("the button downloads the player's stream", await saved("Blob film.mp4"), `${report()} ${JSON.stringify(history())}`);

    /** Clicks something inside the button's closed shadow tree, which only the debugger can see. */
    const pressInside = async (want) => {
      for (let i = 0; i < 40; i++) {
        const { root: doc } = await cdp("DOM.getDocument", { depth: -1, pierce: true }, tab);
        const all = (n) => [n, ...(n.shadowRoots ?? []).filter((s) => s.shadowRootType !== "user-agent").flatMap(all), ...(n.children ?? []).flatMap(all)];
        const title = (n) => { const a = n.attributes ?? []; const at = a.indexOf("title"); return at % 2 === 0 ? a[at + 1] : null; };
        const node = all(doc).find((n) => (n.nodeName === "#text" ? n.nodeValue : title(n)) === want);
        const box = node && await cdp("DOM.getContentQuads", { nodeId: node.nodeId, backendNodeId: node.nodeId ? undefined : node.backendNodeId }, tab).catch(() => null);
        if (box?.quads.length) {
          const q = box.quads[0];
          if (process.env.SHOT) writeFileSync(`${process.env.SHOT}menu.png`, Buffer.from((await cdp("Page.captureScreenshot", {}, tab)).data, "base64"));
          for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x: (q[0] + q[4]) / 2, y: (q[1] + q[5]) / 2, button: "left", clickCount: 1 }, tab);
          return true;
        }
        await sleep(200);
      }
      return false;
    };
    await go(`${base}/song`);
    await cdp("Runtime.evaluate", { expression: `document.querySelector("audio").muted = true; document.querySelector("audio").play()`, userGesture: true }, tab);
    check("a sound player gets a download button", await pressInside("Download audio"), report());
    check("the button downloads the sound", await saved("song.mp3"), `${report()} ${JSON.stringify(history())}`);
    await go(`${base}/player`);
    let steps = true;
    for (const s of ["Quality and subtitles", "Sound only", "English", "Download"]) steps = steps && await pressInside(s);
    check("the menu offers quality and subtitles", steps, report());
    if (ytdlp) {
      await go(`${base}/album`);
      let chosen = true;
      for (const s of ["Quality and subtitles", "Download 2"]) chosen = chosen && await pressInside(s);
      check("the videos of a page are listed to choose from", chosen, `${report()} ${logs}`);
      check("all chosen videos arrive", await saved("one.mp4") && await saved("two.mp4"), `${report()} ${JSON.stringify(history())}`);
    }
    check("the chosen sound and subtitles arrive", await saved("Blob film.m4a") && await saved("Blob film.en.srt"), `${report()} ${JSON.stringify(history())}`);
  }

  app.kill();
  await sleep(800);
  await go(`${base}/`);
  await click("#plain");
  check("a closed app is started when needed", await arrives(ours, "plain (1).zip"), `${report()}\n  requests: ${seen.slice(-4)}\n  browser: ${await downloads()}\n  app: ${JSON.stringify(history())}`);
  check("nothing was downloaded twice", names(ours).filter((n) => n.endsWith(".zip")).length === (ffmpeg ? 6 : 5) && names(theirs).length === 4, report());
} catch (e) {
  check("test ran to the end", false, e.stack + logs);
} finally {
  browser.kill();
  app.kill();
  // The relay started its own copy of the app; stop only the one from this folder.
  const path = join(resolve(bin), "wormhole-app.exe").replaceAll("'", "''");
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-Process wormhole-app -ErrorAction SilentlyContinue | Where-Object Path -eq '${path}' | Stop-Process -Force`]); } catch {}
  keys.forEach((k, i) => (registered[i] ? reg("add", k, "/ve", "/d", registered[i], "/f") : reg("delete", k, "/f")));
  site.close();
  await sleep(1000);
  try { rmSync(root, { recursive: true, force: true, maxRetries: 5 }); } catch {}
}
process.exit(results.every(Boolean) ? 0 : 1);
