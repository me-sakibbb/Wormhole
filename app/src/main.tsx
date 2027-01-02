import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, ProgressBarStatus } from "@tauri-apps/api/window";
import { StrictMode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { AddDialog } from "./add";
import { api, clock, day, duration, joining, size, type Action, type Active, type Item, type Settings, type Update } from "./api";
import { Details, HISTORY } from "./details";
import { NetworkPage, SettingsPage } from "./settings";
import { setTheme, theme } from "./theme";
import { Tour } from "./tour";
import { UpdateDialog } from "./update";
import { Dialog, Icon, IconButton, Menu, pickFolder, type Command, type IconName } from "./ui";
import "./style.css";

const POLL = 500;
const CATEGORIES = ["Video", "Music", "Documents", "Programs", "Compressed", "Images", "Other"] as const;
type View = "All" | "In progress" | "Finished" | "Failed" | (typeof CATEGORIES)[number] | "Network check" | "Settings";
const VIEW_ICONS: Partial<Record<View, IconName>> = { All: "all", "In progress": "active", Finished: "finished", Failed: "failed", "Network check": "network", Settings: "settings" };

/** Still to be downloaded. A failed download waits for the user instead. */
const unfinished = (i: Item) => i.state !== "done" && i.state !== "failed";
/** The time a download is listed under. Failures have only the time they were added. */
const when = (i: Item) => i.finished ?? i.added;

const matches = (i: Item, v: View) =>
  v === "All" || (v === "In progress" ? unfinished(i) : v === "Finished" ? i.state === "done" : v === "Failed" ? i.state === "failed" : i.category === v);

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
        const speed = l.joining ? 0 : p && p.speed > 0 ? p.speed * 0.6 + raw * 0.4 : raw;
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
  /** A page with several videos, from which the user is choosing. */
  const [choosing, setChoosing] = useState<Item | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [removing, setRemoving] = useState<Item | null>(null);
  /** Opened again from the settings. The first time, it opens by itself. */
  const [guide, setGuide] = useState(false);
  const touring = !!settings && (guide || !settings.toured);
  const [update, setUpdate] = useState<Update | null>(null);
  const [updating, setUpdating] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; id: number } | null>(null);
  const [toast, setToast] = useState<{ text: string; bad: boolean } | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const all = useMemo(() => (items ?? []).filter((i) => i.stopping !== "removing"), [items]);
  const live = useLive(all.some((i) => i.state === "running"));

  const run = useCallback((p: Promise<unknown>) => { p.catch((e) => setToast({ text: String(e), bad: true })); }, []);
  // A download can change the remembered subtitle languages, so the settings are read again too.
  const refresh = useCallback(() => { run(api.list().then(setItems)); run(api.settings().then(setSettings)); }, [run]);
  useEffect(() => { api.notice().then((text) => { if (text) setToast({ text, bad: true }); }, () => {}); }, []);
  useEffect(() => {
    refresh();
    const stops = [listen("changed", refresh), listen<string>("offer", (e) => setAdding((now) => now ?? e.payload)),
      listen<number>("started", (e) => { setView("All"); setQuery(""); setSelected(e.payload); })];
    return () => stops.forEach((s) => s.then((stop) => stop()));
  }, [refresh, run]);
  useEffect(() => {
    const show = (u: Update | null) => { setUpdate(u); if (u?.popup) setUpdating(true); };
    const stop = listen<Update | null>("update", (e) => show(e.payload));
    api.update().then((u) => { if (u) show(u); }, () => {});
    return () => { stop.then((s) => s()); };
  }, []);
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
  for (const i of [...shown.filter(unfinished), ...shown.filter((i) => !unfinished(i)).sort((a, b) => when(b) - when(a))]) {
    const title = unfinished(i) ? "In progress" : day(when(i));
    groups.set(title, [...(groups.get(title) ?? []), i]);
  }
  const order = [...groups.values()].flat();
  const item = page ? undefined : all.find((i) => i.id === selected);
  const speed = [...live.values()].reduce((s, l) => s + l.speed, 0);
  const running = all.filter((i) => i.state === "running" && !i.stopping).length;
  const waiting = all.filter((i) => i.state === "queued" || i.state === "waiting").length;
  const paused = all.filter((i) => i.state === "paused" || i.stopping === "pausing");
  const pausable = all.filter((i) => (i.state === "running" || i.state === "queued" || i.state === "waiting") && !i.stopping);

  const copy = (i: Item) => run(navigator.clipboard.writeText(i.url).then(() => setToast({ text: "Link copied.", bad: false })));
  const move = async (i: Item) => { const dir = await pickFolder(i.move_to ?? i.dir); if (dir) await api.setFolder(i.id, dir); };
  const pause = (i: Item): Command => ({ label: "Pause", icon: "pause", run: () => run(api.pause(i.id)) });
  const save = (i: Item): Command => ({ label: "Stop and save", icon: "stop", run: () => run(api.finish(i.id)) });
  const recording = (i: Item) => i.state === "running" && !i.stopping && !!live.get(i.id)?.live;
  /** The most likely next step for a download. */
  const main = (i: Item): Command => ({
    running: recording(i) ? save(i) : pause(i),
    queued: pause(i),
    waiting: { label: "Try now", icon: "retry" as const, run: () => run(api.resume(i.id)) },
    paused: { label: "Resume", icon: "play" as const, run: () => run(api.resume(i.id)) },
    failed: { label: "Try again", icon: "retry" as const, run: () => run(api.resume(i.id)) },
    done: { label: "Open", icon: "open" as const, run: () => run(api.open(i.id, false)) },
  })[i.stopping && i.stopping !== "saving" ? "paused" : i.state];
  /** Pausing stays possible where another command is more likely. */
  const second = (i: Item) => (i.state === "waiting" || recording(i) ? [pause(i)] : []);
  /** Buttons for what can be done about a problem. Trying again is already the main command. */
  const remedies = (i: Item): Command[] => {
    const all: Partial<Record<Action, Command>> = {
      login: { label: "Open the page to log in", icon: "login", run: () => run(api.openPage(i.id)) },
      new_link: { label: "Get a new link", icon: "web", run: () => run(api.newLink(i.id).then(() => setToast({ text: "Click the download on the page again. Wormhole then continues this file.", bad: false }))) },
      browser: { label: "Open in the browser", icon: "web", run: () => run(api.openPage(i.id)) },
      save_page: { label: "Save the page", icon: "Documents", run: () => run(api.savePage(i.id)) },
      install_tools: { label: "Install video tools", icon: "tools", run: () => setView("Settings") },
      newest_tools: { label: "Try the newest yt-dlp", icon: "update", run: () => { setToast({ text: "Getting the newest version of yt-dlp.", bad: false }); run(api.newestTools(i.id)); } },
      choose_videos: { label: "Choose videos", icon: "all", run: () => setChoosing(i) },
      choose_folder: { label: "Choose another folder", icon: "move", run: () => run(move(i)) },
      report: { label: "Copy report", icon: "copy", run: () => run(api.copyReport(i.id).then(() => setToast({ text: "Report copied. It contains no logins.", bad: false }))) },
    };
    return (i.problem?.actions ?? []).flatMap((a) => all[a] ?? []);
  };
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
      if (/^((https?|ftps?):\/\/|magnet:)/i.test(text)) setAdding(text);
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
        {update && <button className="update-entry" title={`Update to ${update.version}`} onClick={() => setUpdating(true)}><Icon name="update" /><span>Update to {update.version}</span></button>}
        {tab("Network check", "network")}
        {tab("Settings", "settings")}
      </nav>
      <main>
        {current === "Network check" && <NetworkPage />}
        {current === "Settings" && settings && <SettingsPage key={String(touring)} initial={settings} onSaved={setSettings} onGuide={() => setGuide(true)} onUpdate={(u) => { setUpdate(u); setUpdating(true); }} />}
        {!page && <>
          <header className="bar">
            <div className="title"><h1>{current === "All" ? "Downloads" : current}</h1>
              <p>{running > 0 && ![...live.values()].every((l) => l.joining) && <strong>{size(speed)}/s</strong>}{summary}</p></div>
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
                  {title !== "In progress" && g === (groups.has("In progress") ? 1 : 0) && count("Finished") > 0 && !words.length && (current === "All" || current === "Finished") &&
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
        remedies={remedies(item)} commands={[main(item), ...second(item), showFolder(item), changeFolder(item), remove(item)]} />}
      {menu && menuItem && <Menu x={menu.x} y={menu.y} onClose={() => setMenu(null)}
        commands={[main(menuItem), ...second(menuItem), null, showFolder(menuItem), changeFolder(menuItem), { label: "Copy link", icon: "copy", run: () => copy(menuItem) }, null, remove(menuItem)]} />}
      {touring && <Tour initial={settings} onSaved={setSettings} onClose={() => setGuide(false)} />}
      {adding !== null && !touring && <AddDialog key={adding} url={adding} folder={settings?.sort_into_folders ? `${settings.folder}, sorted by type` : settings?.folder ?? "Default folder"} onClose={(added) => {
        setAdding(null);
        if (!added.length) return;
        if (page) setView("All");
        if (added.length === 1) setSelected(added[0]);
        else setToast({ text: `${added.length} downloads added.`, bad: false });
      }} />}
      {choosing && <AddDialog url={choosing.url} kind="video" folder={settings?.sort_into_folders ? `${settings.folder}, sorted by type` : settings?.folder ?? "Default folder"} onClose={(added) => {
        // The page itself has done its part.
        if (added.length) { run(api.remove(choosing.id, false)); setToast({ text: `${added.length} ${added.length === 1 ? "download" : "downloads"} added.`, bad: false }); }
        setChoosing(null);
      }} />}
      {/* It waits while the user is doing something else. */}
      {update && updating && !touring && adding === null && !choosing && !removing && !clearing && <UpdateDialog update={update} onClose={() => { setUpdating(false); run(api.updateLater()); }} />}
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
  const joins = live?.joining && !item.stopping;
  const arriving = live && !item.stopping && !joins && live.done + live.received > 0;
  const status = {
    queued: "Waiting for its turn",
    paused: `Paused at ${amount}`,
    done: [size(item.total), item.error].filter(Boolean).join(", "),
    waiting: item.next_try === null ? "Waiting for the internet" : `${item.problem?.title ?? "Waiting"} at ${clock(item.next_try)}`,
    failed: item.problem?.title ?? item.error ?? "Failed",
    running: item.stopping === "saving" ? "Saving the recording" : item.stopping ? "Pausing" : joins ? joining(item) : live?.live ? `Recording live, ${size(done)} so far` : arriving ? amount : "Connecting",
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
        {item.state !== "done" && <progress max={total || 1} value={joins ? undefined : total ? done : item.state === "running" && !item.stopping ? undefined : 0} aria-label="Progress" />}
      </button>
      <div className="actions">
        <IconButton icon={main.icon} label={main.label} onClick={main.run} />
        <IconButton icon="more" label="More" aria-haspopup="menu" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); onMenu(r.right - 190, r.bottom + 4); }} />
      </div>
    </li>
  );
}

/** The app's symbol (icon.svg), drawn in the colours of the current theme. */
function Mark() {
  return (
    <svg viewBox="152 100 720 824" width="21" height="24" aria-hidden="true">
      <path fill="color-mix(in srgb, var(--accent) 38%, var(--side))" d="M852 224C848 252 792 279 747 307C702 335 671 362 649 390C626 417 612 445 605 472C598 500 599 528 606 555C613 583 626 610 647 638C668 665 695 693 729 721C764 748 802 776 852 803A340 109 0 0 1 172 803C222 776 260 748 295 721C329 693 356 665 377 638C398 610 411 583 418 555C425 528 426 500 419 472C412 445 398 417 375 390C353 362 322 335 277 307C232 279 176 252 172 224Z" />
      <path fill="color-mix(in srgb, var(--accent) 55%, var(--side))" d="M852 224C848 253 789 281 744 309C698 337 668 366 645 394C623 422 610 451 604 479C598 507 600 535 608 564C617 592 633 620 655 649C678 677 708 705 746 733A234 75 0 0 1 278 733C316 705 346 677 369 649C391 620 407 592 416 564C424 535 426 507 420 479C414 451 401 422 379 394C356 366 326 337 280 309C235 281 176 253 172 224Z" />
      <path fill="color-mix(in srgb, var(--accent) 75%, var(--side))" d="M852 224C847 254 783 284 737 313C691 343 661 373 639 402C617 432 605 462 602 491C598 521 602 551 614 580C626 610 646 640 674 669A162 52 0 0 1 350 669C378 640 398 610 410 580C422 551 426 521 422 491C419 462 407 432 385 402C363 373 333 343 287 313C241 284 177 254 172 224Z" />
      <path fill="color-mix(in srgb, var(--accent) 90%, var(--side))" d="M852 224C848 250 802 275 758 300C714 326 684 351 660 377C637 402 621 427 611 453C602 478 599 504 601 529C604 554 612 580 626 605A114 36 0 0 1 398 605C412 580 420 554 423 529C425 504 422 478 413 453C403 427 387 402 364 377C340 351 310 326 266 300C222 275 176 250 172 224Z" />
      <path fill="var(--accent)" d="M852 224C848 251 795 278 750 305C706 332 675 359 652 386C629 413 615 439 607 466C599 493 598 520 604 547A92 29 0 0 1 420 547C426 520 425 493 417 466C409 439 395 413 372 386C349 359 318 332 274 305C229 278 176 251 172 224Z" />
      <path fill="var(--text)" d="M852 224C848 252 790 280 745 309C699 337 669 365 646 393C624 421 613 449 604 477A92 29 0 0 1 420 477C411 449 400 421 378 393C355 365 325 337 279 309C234 280 176 252 172 224Z" />
      <ellipse fill="var(--text)" cx="512" cy="221" rx="340" ry="109" />
      <ellipse fill="var(--side)" cx="512" cy="221" rx="272" ry="87" />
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
