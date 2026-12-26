import { loadRules } from "./rules.js";

const $ = (id) => document.getElementById(id);
const words = (s) => s.toLowerCase().split(/[\s,]+/).map((w) => w.replace(/^(https?:\/\/)?\.?/, "").replace(/\/.*$/, "")).filter(Boolean);

const rules = await loadRules();
$("enabled").checked = rules.enabled;
$("button").checked = rules.button;
$("button").onchange = () => chrome.storage.local.set({ button: $("button").checked });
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

// --- Videos on the current page ---

const done = (reply) => {
  $("result").textContent = reply?.ok ? "Sent to Wormhole." : `Could not send: ${reply?.error ?? "no reply"}`;
  $("result").className = reply?.ok ? "" : "bad";
};
const name = (path) => { const last = path.split("/").pop(); try { return decodeURIComponent(last); } catch { return last; } };
const key = `videos-${tab?.id}`;
const videos = (await chrome.storage.session.get(key))[key] ?? [];
$("videos").replaceChildren(...videos.map((v) => {
  const { hostname, pathname } = new URL(v.url);
  const button = document.createElement("button");
  // Set as text, so page content cannot inject markup.
  const text = document.createElement("span"), get = document.createElement("b");
  text.textContent = `${v.kind === "stream" ? "Stream" : "File"}: ${name(pathname) || hostname}`;
  get.textContent = "Download";
  button.append(text, get);
  button.title = v.url;
  button.onclick = () => chrome.runtime.sendMessage({ type: "video", tabId: tab.id, url: v.url, title: tab.title }).then(done);
  const li = document.createElement("li");
  li.append(button);
  return li;
}));
$("none").hidden = videos.length > 0;
$("page").disabled = !site;
$("page").onclick = () => chrome.runtime.sendMessage({ type: "page", url: tab.url, incognito: tab.incognito }).then(done);

const reply = await chrome.runtime.sendMessage({ type: "ping" });
$("status").hidden = !!reply?.ok;
$("status").textContent = reply?.ok ? "" : "Wormhole is not reachable. Open the app once, then try again.";
