const $ = (id) => document.getElementById(id);
const tabId = Number(new URLSearchParams(location.search).get("tab"));
const chosen = new Set();
let links = [];
let page = "";

const shown = () => links.filter((u) => u.toLowerCase().includes($("filter").value.toLowerCase()));

function draw() {
  $("list").replaceChildren(...shown().map((url) => {
    const box = Object.assign(document.createElement("input"), { type: "checkbox", checked: chosen.has(url) });
    box.onchange = () => { box.checked ? chosen.add(url) : chosen.delete(url); count(); };
    const label = document.createElement("label");
    label.className = "check";
    const text = document.createElement("span");
    text.textContent = url;
    label.append(box, text); // Added as text, so page content cannot inject markup.
    const li = document.createElement("li");
    li.append(label);
    return li;
  }));
  count();
}

function count() {
  $("go").disabled = chosen.size === 0;
  $("go").textContent = chosen.size ? `Download ${chosen.size}` : "Download";
}

$("filter").oninput = draw;
$("toggle").onclick = () => {
  const all = shown();
  const on = !all.every((u) => chosen.has(u));
  all.forEach((u) => (on ? chosen.add(u) : chosen.delete(u)));
  draw();
};
$("go").onclick = async () => {
  $("go").disabled = true;
  const reply = await chrome.runtime.sendMessage({ type: "add", urls: [...chosen], page });
  $("status").textContent = reply.ok ? "Sent to Wormhole." : `Could not send: ${reply.error}`;
  if (reply.ok) chosen.clear();
  draw();
};

try {
  const frames = await chrome.scripting.executeScript({
    target: { tabId, allFrames: true },
    func: () => ({ page: location.href, links: [...document.links].map((a) => a.href) }),
  });
  page = frames[0].result.page;
  links = [...new Set(frames.flatMap((f) => f.result?.links ?? []))].filter((u) => /^(https?|ftps?|magnet):/.test(u));
  $("status").textContent = links.length ? "" : "No links found.";
} catch {
  $("status").textContent = "The browser does not allow reading this page.";
}
draw();
