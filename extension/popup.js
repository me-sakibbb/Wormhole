import { loadRules } from "./rules.js";

const $ = (id) => document.getElementById(id);
const words = (s) => s.toLowerCase().split(/[\s,]+/).map((w) => w.replace(/^(https?:\/\/)?\.?/, "").replace(/\/.*$/, "")).filter(Boolean);

const rules = await loadRules();
$("enabled").checked = rules.enabled;
$("minSize").value = rules.minSize / 1e6;
$("skipTypes").value = rules.skipTypes.join(", ");
$("skipSites").value = rules.skipSites.join(", ");

$("enabled").onchange = () => chrome.storage.local.set({ enabled: $("enabled").checked });
$("minSize").oninput = () => chrome.storage.local.set({ minSize: Math.max(0, $("minSize").valueAsNumber || 0) * 1e6 });
$("skipTypes").oninput = () => chrome.storage.local.set({ skipTypes: words($("skipTypes").value) });
$("skipSites").oninput = () => chrome.storage.local.set({ skipSites: words($("skipSites").value) });
$("show").onclick = () => chrome.runtime.sendMessage({ type: "show" }).then(() => close());

const reply = await chrome.runtime.sendMessage({ type: "ping" });
$("status").textContent = reply?.ok ? "Connected to the app." : "The app is not reachable. Open Wormhole once, then try again.";
