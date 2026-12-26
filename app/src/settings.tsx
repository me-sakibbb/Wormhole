/** Settings and the network check. Every change on the settings page is saved at once. */
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, size, type Finding, type Settings, type Tools } from "./api";
import { Choice, Folder, Icon, Problem } from "./ui";
import { setTheme, theme, type Theme } from "./theme";

const clock = (m: number) => `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
const minutes = (t: string) => { const [h, m] = t.split(":").map(Number); return h * 60 + m; };

function Group({ title, children }: { title: string; children: ReactNode }) {
  return <section className="group"><h2>{title}</h2><div className="card">{children}</div></section>;
}

function Setting({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return <label className="setting"><span>{label}{hint && <small>{hint}</small>}</span>{children}</label>;
}

function Toggle({ label, hint, on, onChange }: { label: string; hint?: string; on: boolean; onChange: (on: boolean) => void }) {
  return <Setting label={label} hint={hint}><input type="checkbox" role="switch" checked={on} onChange={(e) => onChange(e.target.checked)} /></Setting>;
}

/** Takes effect when the user leaves the field or presses Enter, and puts nonsense right. */
function NumberField({ value, min, max, step, onChange }: { value: number; min: number; max: number; step?: string; onChange: (n: number) => void }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const n = text.trim() === "" ? NaN : Number(text);
    const good = isFinite(n) ? Math.min(max, Math.max(min, step ? n : Math.round(n))) : value;
    setText(String(good));
    if (good !== value) onChange(good);
  };
  return <input type="number" min={min} max={max} step={step} value={text} onChange={(e) => setText(e.target.value)}
    onBlur={commit} onKeyDown={(e) => { if (e.key === "Enter") commit(); }} />;
}

export function SettingsPage({ initial, onSaved }: { initial: Settings; onSaved: (s: Settings) => void }) {
  const [s, setS] = useState(initial);
  const [proxies, setProxies] = useState(initial.proxies.join("\n"));
  const [languages, setLanguages] = useState(initial.subtitles.join(", "));
  const [look, setLook] = useState<Theme>(theme());
  const [error, setError] = useState("");
  const [version, setVersion] = useState("");
  useEffect(() => { getVersion().then(setVersion).catch(() => {}); }, []);
  const about = (page: "source" | "licenses") => { api.about(page).catch((e) => setError(String(e))); };
  const latest = useRef(initial);
  const set = async (p: Partial<Settings>) => {
    const before = latest.current, next = { ...before, ...p };
    latest.current = next; setS(next); setError("");
    try {
      await api.saveSettings(next);
      onSaved(next);
    } catch (e) {
      if (latest.current === next) { latest.current = before; setS(before); }
      setError(String(e));
    }
  };
  return (
    <div className="page">
      <header className="page-head"><h1>Settings</h1><p>Changes are saved as you make them.</p></header>
      {error && <Problem>Not saved. {error}</Problem>}
      <Group title="Saving files">
        <div className="setting tall"><span>Download folder</span><Folder value={s.folder} onChange={(folder) => set({ folder })} /></div>
        <Toggle label="Sort into folders by type" hint="For example Video, Music and Documents." on={s.sort_into_folders} onChange={(v) => set({ sort_into_folders: v })} />
        <Toggle label="Offer to download links I copy" hint="Opens the download form when you copy a link to a file." on={s.watch_clipboard} onChange={(v) => set({ watch_clipboard: v })} />
      </Group>
      <Group title="Speed">
        <Toggle label="Limit download speed" hint="Leaves room for calls, games and other people." on={s.speed_limit > 0} onChange={(v) => set({ speed_limit: v ? 5e6 : 0 })} />
        {s.speed_limit > 0 && <Setting label="Highest speed, in MB/s"><NumberField value={s.speed_limit / 1e6} min={0.05} max={10000} step="any" onChange={(n) => set({ speed_limit: Math.round(n * 1e6) })} /></Setting>}
        <Setting label="Files at the same time"><NumberField value={s.parallel} min={1} max={32} onChange={(parallel) => set({ parallel })} /></Setting>
        <Setting label="Files at the same time from one server"><NumberField value={s.parallel_per_server} min={1} max={32} onChange={(parallel_per_server) => set({ parallel_per_server })} /></Setting>
        <Setting label="Most connections per file" hint="Wormhole finds the best number itself and stays below this."><NumberField value={s.max_connections} min={1} max={256} onChange={(max_connections) => set({ max_connections })} /></Setting>
      </Group>
      <Group title="Schedule">
        <Toggle label="Only start downloads between set times" on={!!s.schedule} onChange={(v) => set({ schedule: v ? [60, 420] : null })} />
        {s.schedule && <div className="setting"><span>Start between</span><span className="times">
          <input type="time" aria-label="From" value={clock(s.schedule[0])} onChange={(e) => e.target.value && set({ schedule: [minutes(e.target.value), s.schedule![1]] })} />
          and
          <input type="time" aria-label="To" value={clock(s.schedule[1])} onChange={(e) => e.target.value && set({ schedule: [s.schedule![0], minutes(e.target.value)] })} />
        </span></div>}
      </Group>
      <Group title="Videos and torrents">
        <Setting label="Video quality">
          <select value={s.max_height} onChange={(e) => set({ max_height: Number(e.target.value) })}>
            <option value={0}>Best available</option>
            {[2160, 1440, 1080, 720, 480].map((h) => <option key={h} value={h}>Up to {h}p</option>)}
          </select></Setting>
        <Setting label="Subtitles" hint="Languages to save with every video that has them, such as en, bn. Write auto:en for automatic ones.">
          <input value={languages} onChange={(e) => setLanguages(e.target.value)} placeholder="None" spellCheck={false}
            onBlur={() => { const list = languages.split(/[\s,]+/).filter(Boolean); if (list.join() !== s.subtitles.join()) set({ subtitles: list }); }} /></Setting>
        <VideoTools />
        <p className="note">While a torrent downloads, parts of it are also sent to other people. This stops when it is finished.</p>
      </Group>
      <Group title="Browser">
        <div className="steps">
          <p>Send downloads from Chrome or Edge to Wormhole:</p>
          <ol>
            <li>Open <code>chrome://extensions</code> or <code>edge://extensions</code>.</li>
            <li>Turn on Developer mode.</li>
            <li>Choose "Load unpacked" and select the extension folder.</li>
          </ol>
          <button type="button" onClick={() => api.extensionFolder().catch((e) => setError(String(e)))}><Icon name="folder" />Open extension folder</button>
        </div>
      </Group>
      <Group title="Appearance">
        <div className="setting"><Choice label="Theme" value={look} options={[["system", "Same as Windows"], ["light", "Light"], ["dark", "Dark"]]}
          onChange={(t) => { setLook(t); setTheme(t); }} /></div>
      </Group>
      <Group title="Extra speed">
        <Toggle label="Use all networks at once" hint="Adds the speed of Wi-Fi, cable and phone tethering together. This can use up mobile data." on={s.bond} onChange={(bond) => set({ bond })} />
        <Toggle label="Look for faster servers through public DNS" hint="Tells Cloudflare, Google, Quad9 and OpenDNS which sites you download from." on={s.edges} onChange={(edges) => set({ edges })} />
        <Toggle label="Also try HTTP/2 and HTTP/3" hint="Made no difference in tests, but may help on some networks." on={s.race_protocols} onChange={(race_protocols) => set({ race_protocols })} />
        <label className="setting tall"><span>Proxies<small>Also download through these, one per line.</small></span>
          <textarea rows={2} value={proxies} onChange={(e) => setProxies(e.target.value)} placeholder="socks5://host:port" spellCheck={false}
            onBlur={() => { const list = proxies.split("\n").map((p) => p.trim()).filter(Boolean); if (list.join("\n") !== s.proxies.join("\n")) set({ proxies: list }); }} /></label>
      </Group>
      <Group title="About">
        <div className="steps">
          <p>Wormhole {version}. Made by Sakib UL Hasan.</p>
          <p className="note">Copyright © 2026 Sakib UL Hasan. Free software under the GNU GPL, version 3: you may share and change it under the same terms. It comes without any warranty.</p>
          <div className="buttons">
            <button type="button" onClick={() => about("source")}>Source code</button>
            <button type="button" onClick={() => about("licenses")}><Icon name="folder" />Licenses</button>
          </div>
        </div>
      </Group>
    </div>
  );
}

function VideoTools() {
  const [tools, setTools] = useState<Tools | null>(null);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    api.tools().then(setTools, (e) => setError(String(e)));
    const stop = listen<[number, number | null]>("tools", (e) => setBusy(`${size(e.payload[0])} of ${size(e.payload[1])}`));
    return () => { stop.then((s) => s()); };
  }, []);
  const missing = tools ? [!tools.ytdlp && "yt-dlp", !tools.deno && "Deno", !tools.ffmpeg && "ffmpeg"].filter(Boolean) : [];
  const install = () => {
    setBusy("Starting"); setError("");
    api.installTools().then(setTools, (e) => setError(String(e))).finally(() => setBusy(""));
  };
  return <>
    {tools && <div className="setting">
      <span>Video tools<small>{missing.length === 0
        ? "Needed for videos on web pages such as YouTube."
        : `Videos on web pages such as YouTube need ${missing.join(", ")}. Wormhole downloads the official versions from GitHub, checks them, and keeps the ones it downloaded up to date.`}</small></span>
      {missing.length === 0 ? <span className="good"><Icon name="finished" />Installed</span>
        : <button type="button" disabled={!!busy} onClick={install}>{busy || "Install"}</button>}
    </div>}
    {error && <Problem>{error}</Problem>}
  </>;
}

export function NetworkPage() {
  const [found, setFound] = useState<Finding[] | null>(null);
  const [error, setError] = useState("");
  const [undo, setUndo] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const check = useCallback(async () => {
    setBusy(true); setError("");
    try { setFound(await api.diagnose()); } catch (e) { setError(String(e)); }
    setBusy(false);
  }, []);
  useEffect(() => { check(); }, [check]);
  const apply = async (fix: string, undoing: boolean) => {
    setBusy(true); setError("");
    try {
      const back = await api.fix(fix);
      setUndo(undoing ? null : back);
    } catch (e) { setError(String(e)); setBusy(false); return; }
    await check();
  };
  const slow = found?.filter((f) => !f.good).length ?? 0;
  return (
    <div className="page">
      <header className="page-head"><h1>Network check</h1>
        <p role="status">{!found ? (error ? "" : "Checking. This takes a few seconds.") : slow === 0 ? "Nothing on this PC is slowing your downloads down."
          : slow === 1 ? "One thing may be slowing your downloads down." : `${slow} things may be slowing your downloads down.`}</p></header>
      {error && <Problem>{error}</Problem>}
      {found && <div className="card">{[...found].sort((a, b) => Number(a.good) - Number(b.good)).map((f) => (
        <div key={f.title} className={`finding ${f.good ? "" : "slow"}`}>
          <Icon name={f.good ? "finished" : "failed"} />
          <div><strong>{f.title}</strong>{f.detail && <p>{f.detail}</p>}
            {f.fix && <button disabled={busy} onClick={() => apply(f.fix!, false)}>Fix, with administrator permission</button>}</div>
        </div>
      ))}</div>}
      <div className="page-actions">
        <button disabled={busy} onClick={check}><Icon name="retry" />{busy ? "Checking" : "Check again"}</button>
        {undo && <button disabled={busy} onClick={() => apply(undo, true)}>Undo the change</button>}
      </div>
    </div>
  );
}
