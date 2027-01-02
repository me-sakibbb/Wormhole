import { loadRules } from "./rules.js";

const $ = (id) => document.getElementById(id);
const words = (s) => s.toLowerCase().split(/[\s,]+/).map((w) => w.replace(/^(https?:\/\/)?\.?/, "").replace(/\/.*$/, "")).filter(Boolean);

const rules = await loadRules();
$("enabled").checked = rules.enabled;
$("button").checked = rules.button;
$("button").onchange = () => chrome.storage.local.set({ button: $("button").checked });
$("forms").checked = rules.forms;
$("forms").onchange = () => chrome.storage.local.set({ forms: $("forms").checked });
$("minSize").value = rules.minSize / 1e6;
$("skipTypes").value = rules.skipTypes.join(", ");
$("skipSites").value = rules.skipSites.join(", ");

$("enabled").onchange = () => { chrome.storage.local.set({ enabled: $("enabled").checked }); drawSite(); };
$("minSize").oninput = () => chrome.storage.local.set({ minSize: Math.max(0, $("minSize").valueAsNumber || 0) * 1e6 });
$("skipTypes").oninput = () => chrome.storage.local.set({ skipTypes: words($("skipTypes").value) });
$("skipSites").oninput = () => { chrome.storage.local.set({ skipSites: skipped() }); drawSite(); };
$("show").onclick = () => chrome.runtime.sendMessage({ type: "show" }).then(() => close());

const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });

// --- The site in the current tab ---

const site = /^https?:/.test(tab?.url ?? "") ? new URL(tab.url).hostname : "";
const skipped = () => words($("skipSites").value);
const covers = (s) => site === s || site.endsWith(`.${s}`);
function drawSite() {
  $("siteRow").hidden = !site;
  $("siteName").textContent = site;
  $("site").checked = $("enabled").checked && !skipped().some(covers);
  $("site").disabled = !$("enabled").checked;
}
$("site").onchange = () => {
  const rest = skipped().filter((s) => !covers(s));
  const skipSites = $("site").checked ? rest : [...rest, site];
  $("skipSites").value = skipSites.join(", ");
  chrome.storage.local.set({ skipSites });
};
drawSite();

// --- Videos and sound on the current page ---

const done = (reply) => {
  $("result").textContent = reply?.ok ? "Sent to Wormhole." : `Could not send: ${reply?.error ?? "no reply"}`;
  $("result").className = reply?.ok ? "" : "bad";
};
const name = (url) => { const last = new URL(url).pathname.split("/").filter(Boolean).pop() ?? ""; try { return decodeURIComponent(last); } catch { return last; } };
const size = (n) => (!n ? "" : n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : n >= 1e6 ? `${Math.round(n / 1e6)} MB` : `${Math.max(1, Math.round(n / 1e3))} kB`);
function format({ url, mime, kind }) {
  if (kind === "stream") return "";
  const known = /\.([a-z0-9]{2,4})$/i.exec(name(url))?.[1] ?? mime.split("/")[1]?.replace(/^(x-|mpeg$)/, (x) => (x === "mpeg" ? "mp3" : ""));
  return known && known !== "octet-stream" ? known.toUpperCase() : "";
}
function draw(found) {
  const videos = found?.videos ?? [];
  $("videos").replaceChildren(...videos.map((v) => {
    const button = document.createElement("button");
    // Set as text, so page content cannot inject markup.
    const text = document.createElement("span"), about = document.createElement("small"), get = document.createElement("b");
    text.append((v.kind === "stream" ? found.title : name(v.url)) || new URL(v.url).hostname, about);
    about.textContent = [v.kind === "stream" ? "Stream" : v.sound ? "Sound" : "Video", v.height ? `up to ${v.height}p` : "", format(v), size(v.size)].filter(Boolean).join(", ");
    get.textContent = "Download";
    button.append(text, get);
    button.title = v.url;
    button.onclick = () => chrome.runtime.sendMessage({ type: "video", tabId: tab.id, url: v.url }).then(done);
    const li = document.createElement("li");
    li.append(button);
    return li;
  }));
  $("none").hidden = videos.length > 0;
  if (found?.protected) $("none").textContent = "The video on this page is copy-protected, so it cannot be downloaded.";
}
const look = (quick) => chrome.runtime.sendMessage({ type: "found", tabId: tab?.id, quick }).then(draw);
// Reading the playlists takes a moment, so show what is known first.
await look(true);
look(false);
$("page").disabled = !site;
$("page").onclick = () => chrome.runtime.sendMessage({ type: "page", tabId: tab.id }).then(done);

const reply = await chrome.runtime.sendMessage({ type: "ping" });
$("status").hidden = !!reply?.ok;
$("status").textContent = reply?.ok ? "" : "Wormhole is not reachable. Open the app once, then try again.";
