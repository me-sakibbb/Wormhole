import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, ProgressBarStatus } from "@tauri-apps/api/window";
import { StrictMode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { AddDialog } from "./add";
import { api, day, duration, size, type Active, type Item, type Settings } from "./api";
import { Details, HISTORY } from "./details";
import { NetworkPage, SettingsPage } from "./settings";
import { setTheme, theme } from "./theme";
import { Dialog, Icon, IconButton, Menu, pickFolder, type Command, type IconName } from "./ui";
import "./style.css";

const POLL = 500;
const CATEGORIES = ["Video", "Music", "Documents", "Programs", "Compressed", "Images", "Other"] as const;
type View = "All" | "In progress" | "Finished" | "Failed" | (typeof CATEGORIES)[number] | "Network check" | "Settings";
const VIEW_ICONS: Partial<Record<View, IconName>> = { All: "all", "In progress": "active", Finished: "finished", Failed: "failed", "Network check": "network", Settings: "settings" };

const matches = (i: Item, v: View) =>
  v === "All" || (v === "In progress" ? i.state !== "done" : v === "Finished" ? i.state === "done" : v === "Failed" ? i.state === "failed" : i.category === v);

/** Live figures plus a smoothed speed history for each running download. */
function useLive(running: boolean) {
  const [live, setLive] = useState(new Map<number, Active>());
  const last = useRef(new Map<number, { received: number; at: number; speed: number; history: number[] }>());
  useEffect(() => {
    if (!running) { setLive(new Map()); last.current.clear(); return; }
    const look = async () => {
      const now = performance.now();
      const next = new Map<number, Active>();
      const seen: typeof last.current = new Map();
      for (const l of await api.live()) {
        const p = last.current.get(l.id);
        const raw = p ? Math.max(0, l.received - p.received) / ((now - p.at) / 1000) : 0;
        const speed = p && p.speed > 0 ? p.speed * 0.6 + raw * 0.4 : raw;
        const history = [...(p?.history ?? []), speed].slice(-HISTORY);
        seen.set(l.id, { received: l.received, at: now, speed, history });
        next.set(l.id, { ...l, speed, history });
      }
      last.current = seen;
      setLive(next);
    };
    const timer = setInterval(() => { look().catch(() => {}); }, POLL);
    return () => clearInterval(timer);
  }, [running]);
  return live;
}

function App() {
  const [items, setItems] = useState<Item[] | null>(null);
  const [view, setView] = useState<View>("All");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<number | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [removing, setRemoving] = useState<Item | null>(null);
  const [clearing, setClearing] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; id: number } | null>(null);
  const [toast, setToast] = useState<{ text: string; bad: boolean } | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const all = useMemo(() => (items ?? []).filter((i) => i.stopping !== "removing"), [items]);
  const live = useLive(all.some((i) => i.state === "running"));

  const run = useCallback((p: Promise<unknown>) => { p.catch((e) => setToast({ text: String(e), bad: true })); }, []);
  // A download can change the remembered subtitle languages, so the settings are read again too.
  const refresh = useCallback(() => { run(api.list().then(setItems)); run(api.settings().then(setSettings)); }, [run]);
  useEffect(() => {
    refresh();
    const stops = [listen("changed", refresh), listen<string>("offer", (e) => setAdding((now) => now ?? e.payload)),
      listen<number>("started", (e) => { setView("All"); setQuery(""); setSelected(e.payload); })];
    return () => stops.forEach((s) => s.then((stop) => stop()));
  }, [refresh, run]);
  useEffect(() => {
    if (!toast || toast.bad) return; // Errors stay until dismissed.
    const t = setTimeout(() => setToast(null), 3000);
    return () => clearTimeout(t);
  }, [toast]);

  // The button in the Windows taskbar shows overall progress.
  useEffect(() => {
    const known = [...live.values()].filter((l) => l.total);
    const total = known.reduce((s, l) => s + l.total!, 0);
    const progress = Math.round((known.reduce((s, l) => s + l.done, 0) / total) * 100);
    getCurrentWindow().setProgressBar(total ? { status: ProgressBarStatus.Normal, progress } : { status: ProgressBarStatus.None }).catch(() => {});
  }, [live]);

  const count = (v: View) => all.filter((i) => matches(i, v)).length;
  const page = view === "Settings" || view === "Network check";
  const views: View[] = ["All", "In progress", "Finished", ...(count("Failed") ? ["Failed" as const] : [])];
  const types = CATEGORIES.filter((c) => count(c));
  // A list can disappear when its last download is removed.
  const current: View = page || views.includes(view) || types.some((t) => t === view) ? view : "All";
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = all.filter((i) => matches(i, current) && words.every((w) => `${i.name} ${i.url}`.toLowerCase().includes(w)));
  const groups = new Map<string, Item[]>();
  for (const i of [...shown.filter((i) => i.state !== "done"), ...shown.filter((i) => i.state === "done").sort((a, b) => b.finished! - a.finished!)]) {
    const title = i.state === "done" ? day(i.finished ?? i.added) : "In progress";
    groups.set(title, [...(groups.get(title) ?? []), i]);
  }
  const order = [...groups.values()].flat();
  const item = page ? undefined : all.find((i) => i.id === selected);
  const speed = [...live.values()].reduce((s, l) => s + l.speed, 0);
  const running = all.filter((i) => i.state === "running" && !i.stopping).length;
  const waiting = all.filter((i) => i.state === "queued").length;
  const paused = all.filter((i) => i.state === "paused" || i.stopping);
  const pausable = all.filter((i) => (i.state === "running" || i.state === "queued") && !i.stopping);

  const copy = (i: Item) => run(navigator.clipboard.writeText(i.url).then(() => setToast({ text: "Link copied.", bad: false })));
  const move = async (i: Item) => { const dir = await pickFolder(i.move_to ?? i.dir); if (dir) await api.setFolder(i.id, dir); };
  /** The most likely next step for a download. */
  const main = (i: Item): Command => ({
    running: { label: "Pause", icon: "pause" as const, run: () => run(api.pause(i.id)) },
    queued: { label: "Pause", icon: "pause" as const, run: () => run(api.pause(i.id)) },
    paused: { label: "Resume", icon: "play" as const, run: () => run(api.resume(i.id)) },
    failed: { label: "Try again", icon: "retry" as const, run: () => run(api.resume(i.id)) },
    done: { label: "Open", icon: "open" as const, run: () => run(api.open(i.id, false)) },
  })[i.stopping ? "paused" : i.state];
  const showFolder = (i: Item): Command => ({ label: i.state === "done" ? "Show in folder" : "Open folder", icon: "folder", run: () => run(api.open(i.id, true)) });
  const changeFolder = (i: Item): Command => ({ label: i.state === "done" ? "Move to folder" : "Change folder", icon: "move", run: () => run(move(i)) });
  const remove = (i: Item): Command => ({ label: "Remove", icon: "remove", danger: true, run: () => setRemoving(i) });

  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  keys.current = (e) => {
    if (document.querySelector("dialog[open]") || menu) return;
    const typing = (e.target as HTMLElement).closest("input, textarea, select");
    const key = e.key.toLowerCase();
    if (e.ctrlKey && key === "n") setAdding("");
    else if (e.ctrlKey && key === "f" && !page) { search.current?.focus(); search.current?.select(); }
    else if (e.ctrlKey && key === ",") setView("Settings");
    else if (e.key === "Escape" && typing === search.current && query) setQuery("");
    else if (typing) return;
    else if (e.key === "Escape" && item) setSelected(null);
    else if (e.key === "Delete" && item) setRemoving(item);
    else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !page && order.length) {
      const i = order.findIndex((o) => o.id === selected);
      const next = order[i < 0 ? 0 : Math.max(0, Math.min(order.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
      setSelected(next.id);
      document.getElementById(`row-${next.id}`)?.focus();
    } else return;
    e.preventDefault();
  };
  useEffect(() => {
    const down = (e: KeyboardEvent) => keys.current(e);
    // Pasting a link anywhere starts a download.
    const paste = (e: ClipboardEvent) => {
      if (document.querySelector("dialog[open]") || (e.target as HTMLElement).closest("input, textarea")) return;
      const text = e.clipboardData?.getData("text").trim() ?? "";
      if (/^(https?:\/\/|magnet:)/i.test(text)) setAdding(text);
    };
    addEventListener("keydown", down);
    addEventListener("paste", paste);
    return () => { removeEventListener("keydown", down); removeEventListener("paste", paste); };
  }, []);

  const tab = (v: View, icon: IconName, n?: number) => (
    <button key={v} className={v === current ? "on" : ""} aria-current={v === current ? "page" : undefined} title={v} onClick={() => setView(v)}>
      <Icon name={icon} /><span>{v}</span>{!!n && <small>{n}</small>}
    </button>
  );
  const summary = [running && `${running} downloading`, waiting && `${waiting} waiting`].filter(Boolean).join(", ");
  const menuItem = menu && all.find((i) => i.id === menu.id);

  return (
    <div className={`app ${item ? "with-details" : ""}`}>
      <nav aria-label="Main">
        <div className="brand"><Mark /><span>Wormhole</span></div>
        {views.map((v) => tab(v, VIEW_ICONS[v]!, v === "All" ? 0 : count(v)))}
        {types.length > 0 && <h2>Types</h2>}
        {types.map((c) => tab(c, c, count(c)))}
        <div className="gap" />
        {tab("Network check", "network")}
        {tab("Settings", "settings")}
      </nav>
      <main>
        {current === "Network check" && <NetworkPage />}
        {current === "Settings" && settings && <SettingsPage initial={settings} onSaved={setSettings} />}
        {!page && <>
          <header className="bar">
            <div className="title"><h1>{current === "All" ? "Downloads" : current}</h1>
              <p>{running > 0 && <strong>{size(speed)}/s</strong>}{summary}</p></div>
            <label className="search"><Icon name="search" />
              <input ref={search} type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label="Search downloads" title="Search (Ctrl+F)" spellCheck={false} /></label>
            {pausable.length > 0
              ? <button title="Pause all downloads" onClick={() => run(Promise.all(pausable.map((i) => api.pause(i.id))))}><Icon name="pause" />Pause all</button>
              : paused.length > 0 && <button title="Resume all downloads" onClick={() => run(Promise.all(paused.map((i) => api.resume(i.id))))}><Icon name="play" />Resume all</button>}
            <button className="primary" title="Add download (Ctrl+N)" onClick={() => setAdding("")}><Icon name="add" />Add download</button>
          </header>
          <div className="list">
            {items && all.length === 0 && <Welcome onAdd={setAdding} onBrowser={() => setView("Settings")} />}
            {all.length > 0 && shown.length === 0 && <div className="empty"><h2>{words.length ? `Nothing matches "${query.trim()}"` : "Nothing here right now"}</h2>
              {words.length > 0 && <button onClick={() => setQuery("")}>Clear search</button>}</div>}
            {[...groups].map(([title, list], g) => (
              <section key={title} aria-label={title}>
                <div className="group-head"><h2>{title}</h2>
                  {title !== "In progress" && g === (groups.has("In progress") ? 1 : 0) && !words.length && (current === "All" || current === "Finished") &&
                    <button className="plain" onClick={() => setClearing(true)}>Clear finished</button>}</div>
                <ul>{list.map((i) => (
                  <Row key={i.id} item={i} live={live.get(i.id)} selected={i.id === selected} main={main(i)}
                    onSelect={() => setSelected(i.id)}
                    onOpen={() => { if (i.state === "done") main(i).run(); }}
                    onMenu={(x, y) => { setSelected(i.id); setMenu({ x, y, id: i.id }); }} />
                ))}</ul>
              </section>
            ))}
          </div>
        </>}
      </main>
      {item && <Details item={item} live={live.get(item.id)} onClose={() => setSelected(null)} onCopy={() => copy(item)}
        commands={[main(item), showFolder(item), changeFolder(item), remove(item)]} />}
      {menu && menuItem && <Menu x={menu.x} y={menu.y} onClose={() => setMenu(null)}
        commands={[main(menuItem), null, showFolder(menuItem), changeFolder(menuItem), { label: "Copy link", icon: "copy", run: () => copy(menuItem) }, null, remove(menuItem)]} />}
      {adding !== null && <AddDialog key={adding} url={adding} folder={settings?.sort_into_folders ? `${settings.folder}, sorted by type` : settings?.folder ?? "Default folder"} onClose={(added) => {
        setAdding(null);
        if (!added.length) return;
        if (page) setView("All");
        if (added.length === 1) setSelected(added[0]);
        else setToast({ text: `${added.length} downloads added.`, bad: false });
      }} />}
      {removing && <RemoveDialog item={removing} run={run} onClose={() => setRemoving(null)} />}
      {clearing && <Dialog title="Clear finished downloads?" onClose={() => setClearing(false)}>
        <p>They disappear from this list. The files stay where they are.</p>
        <footer><button onClick={() => setClearing(false)}>Cancel</button>
          <button className="primary" onClick={() => { run(Promise.all(all.filter((i) => i.state === "done").map((i) => api.remove(i.id, false)))); setClearing(false); }}>Clear list</button></footer>
      </Dialog>}
      {toast && <div className={`toast ${toast.bad ? "bad" : ""}`} role={toast.bad ? "alert" : "status"}>{toast.text}<IconButton icon="close" label="Dismiss" onClick={() => setToast(null)} /></div>}
    </div>
  );
}

function Row({ item, live, selected, main, onSelect, onOpen, onMenu }: {
  item: Item; live?: Active; selected: boolean; main: Command; onSelect: () => void; onOpen: () => void; onMenu: (x: number, y: number) => void;
}) {
  const total = live?.total ?? item.total;
  const done = live ? live.done : item.done;
  const amount = total ? `${size(done)} of ${size(total)}` : size(done);
  const arriving = live && !item.stopping && live.done + live.received > 0;
  const status = {
    queued: "Waiting for its turn",
    paused: `Paused at ${amount}`,
    done: [size(item.total), item.error].filter(Boolean).join(", "),
    failed: item.error ?? "Failed",
    running: item.stopping ? "Pausing" : arriving ? amount : "Connecting",
  }[item.state];
  return (
    <li className={`${item.state} ${selected ? "selected" : ""}`} onContextMenu={(e) => { e.preventDefault(); onMenu(e.clientX, e.clientY); }}>
      <button id={`row-${item.id}`} className="info" onClick={onSelect} onDoubleClick={onOpen} aria-pressed={selected}>
        <span className="kind"><Icon name={(CATEGORIES as readonly string[]).includes(item.category) ? item.category as IconName : "Other"} /></span>
        <span className="text">
          <strong>{live?.name || item.name}</strong>
          <span className="status">{status}</span>
        </span>
        {arriving && <span className="figures"><b>{size(live.speed)}/s</b><span>{total && live.speed > 0 ? `${duration((total - done) / live.speed)} left` : ""}</span></span>}
        {item.state !== "done" && <progress max={total || 1} value={total ? done : item.state === "running" && !item.stopping ? undefined : 0} aria-label="Progress" />}
      </button>
      <div className="actions">
        <IconButton icon={main.icon} label={main.label} onClick={main.run} />
        <IconButton icon="more" label="More" aria-haspopup="menu" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); onMenu(r.right - 190, r.bottom + 4); }} />
      </div>
    </li>
  );
}

/** The app's symbol, drawn in the text colours of the current theme. */
function Mark() {
  return (
    <svg viewBox="140 170 744 700" width="22" height="21" aria-hidden="true" fill="none" strokeLinecap="round" strokeLinejoin="round">
      <g stroke="var(--accent)" strokeWidth="64"><ellipse cx="512" cy="330" rx="330" ry="120" /><path d="M182 330C190 520 420 500 420 700M842 330C834 520 604 500 604 700" /></g>
      <path d="M512 330V800M412 716L512 816L612 716" stroke="var(--busy)" strokeWidth="80" />
    </svg>
  );
}

function Welcome({ onAdd, onBrowser }: { onAdd: (url: string) => void; onBrowser: () => void }) {
  const [url, setUrl] = useState("");
  return (
    <div className="empty">
      <h2>Paste a link to download it</h2>
      <p>Files, video streams, pages with a video, and torrents all work.</p>
      <form onSubmit={(e) => { e.preventDefault(); if (url.trim()) onAdd(url.trim()); }}>
        <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://" aria-label="Link" spellCheck={false} autoFocus />
        <button className="primary" disabled={!url.trim()}>Continue</button>
      </form>
      <p>Or <button className="text-link" onClick={onBrowser}>connect Chrome or Edge</button> and click downloads as usual.</p>
    </div>
  );
}

function RemoveDialog({ item, run, onClose }: { item: Item; run: (p: Promise<unknown>) => void; onClose: () => void }) {
  const go = (file: boolean) => { run(api.remove(item.id, file)); onClose(); };
  const finished = item.state === "done";
  return (
    <Dialog title={finished ? "Remove from the list?" : "Remove unfinished download?"} onClose={onClose}>
      <p><b>{item.name}</b></p>
      <p>{finished ? "You can keep the file, or delete it as well." : "The part downloaded so far will be deleted."}</p>
      <footer>
        <button onClick={onClose}>Cancel</button>
        {finished && <button className="danger" onClick={() => go(true)}>Delete file too</button>}
        <button className={finished ? "primary" : "primary bad"} onClick={() => go(false)}>{finished ? "Keep file" : "Remove"}</button>
      </footer>
    </Dialog>
  );
}

setTheme(theme());
createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
