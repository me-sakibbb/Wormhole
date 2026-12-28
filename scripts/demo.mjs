// Records docs/demo.gif: a real download in the real app, from the local test server.
// usage: node scripts/demo.mjs <test build of wormhole-app.exe> <output folder>
// The test build needs another identifier and the debugging port 9347, as CLAUDE.md describes.
// Needs ffmpeg on PATH and target/release/wormhole-testserver.exe.
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

const [exe, out] = process.argv.slice(2).map((p) => resolve(p));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const root = mkdtempSync(join(tmpdir(), "wh-demo-"));
const [data, frames] = ["data", "frames"].map((d) => { const p = join(root, d); mkdirSync(p); return p; });
// The window shows this folder, so it must not contain anybody's name. Fails if it exists already.
const files = "C:\\Downloads";
mkdirSync(files);
mkdirSync(out, { recursive: true });

const db = new DatabaseSync(join(data, "wormhole.db"));
db.exec("CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL)");
db.prepare("INSERT INTO settings VALUES (1, ?)").run(JSON.stringify({ folder: files, toured: true, check_updates: false }));
db.close();

// The app registers itself with the browsers; put back whatever was there before.
const keys = ["Google\\Chrome", "Microsoft\\Edge"].map((b) => `HKCU\\Software\\${b}\\NativeMessagingHosts\\app.wormhole.host`);
const reg = (...a) => { try { return String(execFileSync("reg", a, { stdio: ["ignore", "pipe", "ignore"] })); } catch { return ""; } };
const registered = keys.map((k) => /REG_SZ\s+(.+?)\r?\n/.exec(reg("query", k, "/ve"))?.[1]);

const server = spawn(join(import.meta.dirname, "../target/release/wormhole-testserver.exe"), ["127.0.0.1:0"]);
const address = new URL(await new Promise((r) => server.stdout.once("data", (d) => r(String(d).trim()))));
const app = spawn(exe, [], { env: { ...process.env, WORMHOLE_DATA: data, WORMHOLE_PIPE: `-demo-${process.pid}` }, stdio: "ignore" });

try {
  let page;
  for (let i = 0; i < 40 && !page; i++) {
    await sleep(500);
    page = await fetch("http://127.0.0.1:9347/json").then((r) => r.json()).then((l) => l.find((t) => t.type === "page"), () => null);
  }
  if (!page) throw new Error("the app has no debugging port");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r) => { socket.onopen = r; });
  let id = 0;
  const waiting = new Map(), shots = [];
  const send = (method, params = {}) => new Promise((ok, bad) => {
    waiting.set(++id, (m) => (m.error ? bad(new Error(`${method}: ${m.error.message}`)) : ok(m.result)));
    socket.send(JSON.stringify({ id, method, params }));
  });
  socket.onmessage = ({ data: text }) => {
    const m = JSON.parse(text);
    if (m.id) return waiting.get(m.id)?.(m);
    if (m.method !== "Page.screencastFrame") return;
    shots.push({ at: m.params.metadata.timestamp, data: m.params.data });
    send("Page.screencastFrameAck", { sessionId: m.params.sessionId });
  };
  const run = async (expression) => (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })).result.value;
  const click = async (text) => {
    const at = await run(`(() => { const b = [...document.querySelectorAll("button")].find((b) => b.textContent.includes(${JSON.stringify(text)})); if (!b) return null; const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
    if (!at) throw new Error(`there is no button "${text}"`);
    for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
  };
  await run(`localStorage.setItem("theme", "dark"); document.documentElement.style.colorScheme = "dark"`);
  await send("Emulation.setDeviceMetricsOverride", { width: 1180, height: 760, deviceScaleFactor: 1, mobile: false });
  await send("Page.startScreencast", { format: "png", everyNthFrame: 1 });
  await sleep(700);
  await click("Add download");
  await sleep(500);
  await run(`document.querySelector("dialog textarea, [role=dialog] textarea").select()`);
  // 2.5 MB/s per connection, as on a site that limits every connection.
  await send("Input.insertText", { text: `${address.origin}/linux-desktop-amd64.iso?size=1500000000&cap=2500000` });
  await sleep(900);
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  const begun = Date.now();
  let still = false;
  for (let i = 0; i < 300; i++) {
    await sleep(100);
    const text = await run("document.body.innerText");
    if (!still && Date.now() - begun > 3500) {
      still = true;
      writeFileSync(join(out, "demo-still.png"), Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
    }
    if (/Finished\s+1/.test(text) && !/1 downloading/.test(text)) break;
    if (i === 299) throw new Error(`the download did not finish: ${text}`);
  }
  console.log(`finished in ${((Date.now() - begun) / 1000).toFixed(1)} s, ${shots.length} pictures`);
  await sleep(2200);
  await send("Page.stopScreencast");
  // The app sends a picture only when something changes, so each lasts until the next one.
  const list = shots.map((s, i) => {
    const file = join(frames, `${i}.png`).replaceAll("\\", "/");
    writeFileSync(file, Buffer.from(s.data, "base64"));
    return `file '${file}'\nduration ${Math.max(0.01, (shots[i + 1]?.at ?? s.at + 2) - s.at).toFixed(3)}`;
  });
  // ffmpeg ignores how long the last picture should last, unless it is named once more.
  writeFileSync(join(root, "list.txt"), [...list, list.at(-1).split("\n")[0]].join("\n"));
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", join(root, "list.txt"), "-vf",
    "fps=12,scale=960:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=96:stats_mode=diff[p];[b][p]paletteuse=dither=none:diff_mode=rectangle", join(out, "demo.gif")]);
  socket.close();
} finally {
  app.kill();
  server.kill();
  keys.forEach((k, i) => (registered[i] ? reg("add", k, "/ve", "/d", registered[i], "/f") : reg("delete", k, "/f")));
  await sleep(1000);
  rmSync(files, { recursive: true, force: true, maxRetries: 5 });
  rmSync(root, { recursive: true, force: true, maxRetries: 5 });
}
