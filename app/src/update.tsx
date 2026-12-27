/** Offers a new version of Wormhole and installs it. */
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState, type ReactNode } from "react";
import { api, size, type Update } from "./api";
import { Dialog, Problem } from "./ui";

/** Bold text and links, which are shown without their address. Everything else stays plain text. */
const inline = (text: string): ReactNode[] =>
  text.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/`/g, "").split("**").map((t, i) => (i % 2 ? <b key={i}>{t}</b> : t));

/** The simple Markdown of the release notes: lists, headings and paragraphs. */
function News({ text }: { text: string }) {
  const blocks: ReactNode[] = [];
  let list: string[] = [];
  const endList = () => {
    if (list.length) blocks.push(<ul key={blocks.length}>{list.map((l, i) => <li key={i}>{inline(l)}</li>)}</ul>);
    list = [];
  };
  for (const line of text.split("\n").map((l) => l.trim())) {
    const item = /^[-*] +(.*)/.exec(line);
    if (item) { list.push(item[1]); continue; }
    endList();
    if (!line) continue;
    const heading = /^#+ +(.*)/.exec(line);
    blocks.push(heading ? <h4 key={blocks.length}>{inline(heading[1])}</h4> : <p key={blocks.length}>{inline(line)}</p>);
  }
  endList();
  return <>{blocks}</>;
}

export function UpdateDialog({ update, onClose }: { update: Update; onClose: () => void }) {
  const [done, setDone] = useState<number | null>(null);
  const [error, setError] = useState("");
  const busy = done !== null;
  useEffect(() => {
    const stop = listen<number>("update-progress", (e) => setDone((now) => (now === null ? null : e.payload)));
    return () => { stop.then((s) => s()); };
  }, []);
  const close = () => { if (busy) api.cancelUpdate().catch(() => {}); onClose(); };
  const install = () => {
    setDone(0); setError("");
    // When all goes well, Wormhole closes before this returns.
    api.installUpdate().catch((e) => { setError(String(e)); setDone(null); });
  };
  const complete = busy && done >= update.size;
  return (
    <Dialog title={`Wormhole ${update.version} is available`} onClose={close}>
      <div className="update">
        {error && <Problem>The update was not installed. {error}</Problem>}
        <div className="news" tabIndex={0} aria-label="What is new">
          {update.news.length === 0 && <p>There is no description of this version.</p>}
          {update.news.map((n) => <section key={n.version}><h3>What is new in {n.version}</h3><News text={n.text} /></section>)}
        </div>
        {busy
          ? <div role="status"><progress max={update.size} value={done} aria-label="Progress" />
            <p className="hint">{complete ? "Installing. Wormhole closes and opens again by itself." : `${size(done)} of ${size(update.size)}`}</p></div>
          : <p className="hint">Wormhole closes for a moment and opens again. Unfinished downloads go on where they were.
            If you use the browser extension, press its reload button on the browser's extensions page afterwards.</p>}
      </div>
      <footer>
        <button onClick={close} disabled={complete}>{busy ? "Cancel" : "Later"}</button>
        <button className="primary" disabled={busy} onClick={install}>{busy ? "Downloading" : `Download and install (${size(update.size)})`}</button>
      </footer>
    </Dialog>
  );
}
