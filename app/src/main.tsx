import { listen } from "@tauri-apps/api/event";
import { open as pick } from "@tauri-apps/plugin-dialog";
import { StrictMode, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { api, duration, size, type Finding, type Item, type Live, type NewDownload, type Settings } from "./api";
import "./style.css";

const POLL = 500;
const HISTORY = 120;
const FILTERS = ["All", "Active", "Finished"] as const;
const CATEGORIES = ["Video", "Music", "Documents", "Programs", "Compressed", "Images", "Other"];

/** Live figures plus a smoothed speed history for each running download. */
function useLive(running: boolean) {
  const [live, setLive] = useState(new Map<number, Live & { speed: number; history: number[] }>());
  const last = useRef(new Map<number, { received: number; at: number; speed: number; history: number[] }>());
  useEffect(() => {
    if (!running) { setLive(new Map()); last.current.clear(); return; }
    const timer = setInterval(async () => {
      const now = performance.now();
      const next = new Map();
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
    }, POLL);
    return () => clearInterval(timer);
  }, [running]);
  return live;
}

function App() {
  const [items, setItems] = useState<Item[]>([]);
  const [filter, setFilter] = useState("All");
  const [selected, setSelected] = useState<number | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [checking, setChecking] = useState(false);
  const [removing, setRemoving] = useState<Item | null>(null);
  const [error, setError] = useState("");
  const live = useLive(items.some((i) => i.state === "running"));

  const run = useCallback((p: Promise<unknown>) => { p.catch((e) => setError(String(e))); }, []);
  const refresh = useCallback(() => run(api.list().then(setItems)), [run]);
  useEffect(() => {
    refresh();
    const stops = [listen("changed", refresh), listen<string>("offer", (e) => setAdding(e.payload))];
    return () => stops.forEach((s) => s.then((stop) => stop()));
  }, [refresh]);

  const shown = items.filter((i) =>
    filter === "All" || (filter === "Active" ? i.state !== "done" : filter === "Finished" ? i.state === "done" : i.category === filter));
  const total = [...live.values()].reduce((s, l) => s + l.speed, 0);
  const current = items.find((i) => i.id === selected);
  const detail = current && live.get(current.id);

  return (
    <div className="app">
      <nav aria-label="Filters">
        <h1>Wormhole</h1>
        {[...FILTERS, ...CATEGORIES.filter((c) => items.some((i) => i.category === c))].map((f) => (
          <button key={f} className={f === filter ? "on" : ""} aria-pressed={f === filter} onClick={() => setFilter(f)}>{f}</button>
        ))}
        <button className="bottom" onClick={() => setChecking(true)}>Check my network</button>
        <button onClick={() => run(api.settings().then(setSettings))}>Settings</button>
      </nav>
      <main>
        <header>
          <button className="primary" onClick={() => setAdding("")}>Add download</button>
          <output>{live.size > 0 && `${size(total)}/s`}</output>
        </header>
        {error && <p className="error" role="alert">{error} <button onClick={() => setError("")}>Dismiss</button></p>}
        {shown.length === 0
          ? <p className="empty">{items.length ? "Nothing in this list." : "No downloads yet. Add a link to start."}</p>
          : <ul>{shown.map((i) => (
              <Row key={i.id} item={i} live={live.get(i.id)} selected={i.id === selected}
                onSelect={() => setSelected(i.id === selected ? null : i.id)}
                onRemove={() => setRemoving(i)} run={run} />
            ))}</ul>}
        {detail && <Detail live={detail} />}
      </main>
      {adding !== null && <AddDialog url={adding} onClose={() => setAdding(null)} />}
      {settings && <SettingsDialog initial={settings} onClose={() => setSettings(null)} />}
      {checking && <NetworkDialog onClose={() => setChecking(false)} />}
      {removing && <RemoveDialog item={removing} run={run} onClose={() => setRemoving(null)} />}
    </div>
  );
}

function Row({ item, live, selected, onSelect, onRemove, run }: {
  item: Item; live?: Live & { speed: number }; selected: boolean;
  onSelect: () => void; onRemove: () => void; run: (p: Promise<unknown>) => void;
}) {
  const total = live?.total ?? item.total;
  const done = live ? live.done : item.done;
  const status = {
    queued: "Waiting",
    paused: `Paused at ${size(done)}${total ? ` of ${size(total)}` : ""}`,
    done: size(item.total),
    failed: item.error ?? "Failed",
    running: live && live.done + live.received > 0
      ? [`${size(done)}${total ? ` of ${size(total)}` : ""}`, `${size(live.speed)}/s`,
         total && live.speed > 0 ? duration((total - done) / live.speed) : ""].filter(Boolean).join(" · ")
      : "Connecting",
  }[item.state];
  return (
    <li className={`${item.state} ${selected ? "selected" : ""}`}>
      <button className="info" onClick={onSelect} aria-expanded={selected} title={item.url}>
        <strong>{live?.name || item.name}</strong>
        <span>{status}</span>
        {item.state !== "done" && <progress max={total || 1} value={total ? done : undefined} aria-label="Progress" />}
      </button>
      <div className="actions">
        {(item.state === "running" || item.state === "queued") && <button onClick={() => run(api.pause(item.id))}>Pause</button>}
        {item.state === "paused" && <button onClick={() => run(api.resume(item.id))}>Resume</button>}
        {item.state === "failed" && <button onClick={() => run(api.resume(item.id))}>Retry</button>}
        {item.state === "done" && <button onClick={() => run(api.open(item.id, false))}>Open</button>}
        {item.state === "done" && <button onClick={() => run(api.open(item.id, true))}>Folder</button>}
        <button onClick={onRemove}>Remove</button>
      </div>
    </li>
  );
}

function Detail({ live }: { live: Live & { speed: number; history: number[] } }) {
  const top = Math.max(...live.history, 1);
  const points = live.history.map((v, i) => `${(i / (HISTORY - 1)) * 100},${38 - (v / top) * 36}`);
  const last = ((live.history.length - 1) / (HISTORY - 1)) * 100;
  return (
    <section className="detail" aria-label="Download details">
      <div className="graph">
        <span>Peak {size(top)}/s</span>
        <svg viewBox="0 0 100 38" preserveAspectRatio="none" role="img" aria-label={`Speed, now ${size(live.speed)} per second`}>
          <polygon points={`0,38 ${points.join(" ")} ${last},38`} />
          <polyline points={points.join(" ")} />
        </svg>
      </div>
      <div className="pieces">
        <span>{live.connections} connections</span>
        {live.total !== null && (
          <svg viewBox="0 0 1000 10" preserveAspectRatio="none" role="img" aria-label="Where each connection is working in the file">
            {live.pieces.map(([start, pos, end]) => {
              const x = (n: number) => (n / live.total!) * 1000;
              return (
                <g key={start}>
                  <rect className="todo" x={x(start)} width={Math.max(x(end) - x(start), 1)} height="10" />
                  <rect className="got" x={x(start)} width={Math.max(x(Math.min(pos, end)) - x(start), 1)} height="10" />
                </g>
              );
            })}
          </svg>
        )}
      </div>
      {live.routes.length > 1 && <table>
        <thead><tr><th>Route</th><th>Received</th><th>Per connection</th></tr></thead>
        <tbody>{[...live.routes].sort((a, b) => b[1] - a[1]).slice(0, 6).map(([label, bytes, speed]) => (
          <tr key={label}><td>{label}</td><td>{size(bytes)}</td><td>{size(speed)}/s</td></tr>
        ))}</tbody>
      </table>}
    </section>
  );
}

function Dialog({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { ref.current?.showModal(); }, []);
  return <dialog ref={ref} onClose={onClose} aria-label={title}><h2>{title}</h2>{children}</dialog>;
}

function Folder({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const choose = async () => {
    const dir = await pick({ directory: true, defaultPath: value || undefined });
    if (typeof dir === "string") onChange(dir);
  };
  return <span className="folder"><output>{value}</output><button type="button" onClick={choose}>Change</button></span>;
}

function AddDialog({ url: initial, onClose }: { url: string; onClose: () => void }) {
  const [urls, setUrls] = useState(initial);
  const [dir, setDir] = useState("");
  const [name, setName] = useState("");
  const [sha256, setSha256] = useState("");
  const [mirrors, setMirrors] = useState("");
  const [error, setError] = useState("");
  const links = urls.split(/\s+/).filter(Boolean);
  const submit = async () => {
    for (const [i, url] of links.entries()) {
      const d: NewDownload = { url };
      if (dir) d.dir = dir;
      if (links.length === 1 && name.trim()) d.name = name.trim();
      if (links.length === 1 && sha256.trim()) d.sha256 = sha256.trim();
      if (links.length === 1 && mirrors.trim()) d.mirrors = mirrors.trim().split(/\s+/);
      try {
        await api.add(d);
      } catch (e) {
        setUrls(links.slice(i).join("\n")); // Keep only what was not added.
        return setError(String(e));
      }
    }
    onClose();
  };
  return (
    <Dialog title="Add download" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <label>Links, one per line
          <textarea autoFocus rows={3} value={urls} onChange={(e) => setUrls(e.target.value)} spellCheck={false} />
        </label>
        <label>Save in <Folder value={dir || "Default folder"} onChange={setDir} /></label>
        {links.length <= 1 && <>
          <label>File name <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Chosen by the server" /></label>
          <label>SHA-256 checksum <input value={sha256} onChange={(e) => setSha256(e.target.value)} placeholder="Optional" spellCheck={false}
            pattern="\s*[0-9a-fA-F]{64}\s*" title="64 characters, 0-9 and a-f" /></label>
          <details><summary>Mirrors</summary>
            <label>Other addresses of the same file, one per line
              <textarea rows={2} value={mirrors} onChange={(e) => setMirrors(e.target.value)} spellCheck={false} /></label>
            <p className="hint">Used only if the checksum or the server's own file tag proves the files are identical.</p>
          </details>
        </>}
        {error && <p className="error" role="alert">{error}</p>}
        <footer>
          <button type="button" onClick={onClose}>Cancel</button>
          <button className="primary" disabled={links.length === 0}>{links.length > 1 ? `Download ${links.length} files` : "Download"}</button>
        </footer>
      </form>
    </Dialog>
  );
}

const clock = (m: number) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
const minutes = (t: string) => { const [h, m] = t.split(":").map(Number); return h * 60 + m; };

function SettingsDialog({ initial, onClose }: { initial: Settings; onClose: () => void }) {
  const [s, setS] = useState(initial);
  const [error, setError] = useState("");
  const set = (p: Partial<Settings>) => setS({ ...s, ...p });
  const number = (key: "max_connections" | "parallel" | "parallel_per_server", max: number) => (
    <input type="number" min={1} max={max} required value={s[key] || ""} onChange={(e) => set({ [key]: e.target.valueAsNumber || 0 })} />
  );
  const save = () => api.saveSettings(s).then(onClose, (e) => setError(String(e)));
  return (
    <Dialog title="Settings" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); save(); }}>
        <label>Save downloads in <Folder value={s.folder} onChange={(folder) => set({ folder })} /></label>
        <label className="check"><input type="checkbox" checked={s.sort_into_folders} onChange={(e) => set({ sort_into_folders: e.target.checked })} />
          Sort into folders by type</label>
        <label className="check"><input type="checkbox" checked={s.watch_clipboard} onChange={(e) => set({ watch_clipboard: e.target.checked })} />
          Offer to download file links I copy</label>
        <label className="line">Most connections per file {number("max_connections", 256)}</label>
        <label className="line">Files at the same time {number("parallel", 32)}</label>
        <label className="line">Files at the same time from one server {number("parallel_per_server", 32)}</label>
        <label className="line">Speed limit in MB/s, 0 for none
          <input type="number" min={0} step="any" value={s.speed_limit / 1e6} onChange={(e) => set({ speed_limit: Math.round((e.target.valueAsNumber || 0) * 1e6) })} /></label>
        <label className="check"><input type="checkbox" checked={!!s.schedule} onChange={(e) => set({ schedule: e.target.checked ? [60, 420] : null })} />
          Only start downloads between set times</label>
        {s.schedule && <div className="line">
          <input type="time" aria-label="From" required value={clock(s.schedule[0])} onChange={(e) => e.target.value && set({ schedule: [minutes(e.target.value), s.schedule![1]] })} />
          <span>to</span>
          <input type="time" aria-label="To" required value={clock(s.schedule[1])} onChange={(e) => e.target.value && set({ schedule: [s.schedule![0], minutes(e.target.value)] })} />
        </div>}
        <details><summary>Extra speed</summary>
          <label className="check"><input type="checkbox" checked={s.bond} onChange={(e) => set({ bond: e.target.checked })} />
            Use all networks at once</label>
          <p className="hint">Adds the speed of Wi-Fi, cable and phone tethering together. This can use up mobile data.</p>
          <label className="check"><input type="checkbox" checked={s.edges} onChange={(e) => set({ edges: e.target.checked })} />
            Look for faster servers through public DNS</label>
          <p className="hint">Tells Cloudflare, Google, Quad9 and OpenDNS which sites you download from.</p>
          <label className="check"><input type="checkbox" checked={s.race_protocols} onChange={(e) => set({ race_protocols: e.target.checked })} />
            Also try HTTP/2 and HTTP/3</label>
          <p className="hint">Made no difference in tests, but may help on some networks.</p>
          <label>Also download through these proxies, one per line
            <textarea rows={2} value={s.proxies.join("\n")} onChange={(e) => set({ proxies: e.target.value.split("\n") })}
              placeholder="socks5://host:port" spellCheck={false} /></label>
        </details>
        <details><summary>Connect Chrome or Edge</summary>
          <ol>
            <li>Open <code>chrome://extensions</code> or <code>edge://extensions</code>.</li>
            <li>Turn on Developer mode.</li>
            <li>Choose "Load unpacked" and select the extension folder.</li>
          </ol>
          <button type="button" onClick={() => api.extensionFolder().catch((e) => setError(String(e)))}>Open extension folder</button>
        </details>
        {error && <p className="error" role="alert">{error}</p>}
        <footer><button type="button" onClick={onClose}>Cancel</button><button className="primary">Save</button></footer>
      </form>
    </Dialog>
  );
}

function NetworkDialog({ onClose }: { onClose: () => void }) {
  const [found, setFound] = useState<Finding[] | null>(null);
  const [error, setError] = useState("");
  const [undo, setUndo] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const check = useCallback(() => api.diagnose().then(setFound, (e) => setError(String(e))), []);
  useEffect(() => { check(); }, [check]);
  const apply = async (fix: string, undoing: boolean) => {
    setBusy(true); setError("");
    try {
      const back = await api.fix(fix);
      setUndo(undoing ? null : back);
      await check();
    } catch (e) { setError(String(e)); }
    setBusy(false);
  };
  return (
    <Dialog title="Check my network" onClose={onClose}>
      {!found && !error && <p>Checking. This takes a few seconds.</p>}
      {found?.map((f) => (
        <div key={f.title} className={`finding ${f.good ? "" : "problem"}`}>
          <strong><span>{f.good ? "OK" : "Slow"}</span> {f.title}</strong>
          {f.detail && <p>{f.detail}</p>}
          {f.fix && <button disabled={busy} onClick={() => apply(f.fix!, false)}>Fix, with administrator permission</button>}
        </div>
      ))}
      {error && <p className="error" role="alert">{error}</p>}
      <footer>
        {undo && <button disabled={busy} onClick={() => apply(undo, true)}>Undo the change</button>}
        <button className="primary" onClick={onClose}>Close</button>
      </footer>
    </Dialog>
  );
}

function RemoveDialog({ item, run, onClose }: { item: Item; run: (p: Promise<unknown>) => void; onClose: () => void }) {
  const go = (file: boolean) => { run(api.remove(item.id, file)); onClose(); };
  const finished = item.state === "done";
  return (
    <Dialog title={finished ? "Remove from list?" : "Remove unfinished download?"} onClose={onClose}>
      <p>{item.name}{!finished && ": the part downloaded so far will be deleted."}</p>
      <footer>
        <button onClick={onClose}>Cancel</button>
        {finished && <button className="danger" onClick={() => go(true)}>Delete file too</button>}
        <button className={finished ? "primary" : "danger"} onClick={() => go(false)}>{finished ? "Remove, keep file" : "Remove"}</button>
      </footer>
    </Dialog>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
