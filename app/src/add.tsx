import { useEffect, useRef, useState } from "react";
import { api, type Entry, type Kind, type NewDownload, type Pick } from "./api";
import { Choice, Dialog, Folder, Problem } from "./ui";
import { EntryList, useVideoMenu, VideoOptions, VideoStatus } from "./video";

export function AddDialog({ url: initial, kind: given, folder, onClose }: { url: string; kind?: Kind; folder: string; onClose: (added: number[]) => void }) {
  const [urls, setUrls] = useState(initial);
  const [dir, setDir] = useState("");
  const [name, setName] = useState("");
  const [sha256, setSha256] = useState("");
  const [mirrors, setMirrors] = useState("");
  const [kind, setKind] = useState<Kind | "auto">(given ?? "auto");
  const [pick, setPick] = useState<Pick | null>(null);
  const [chosen, setChosen] = useState<Entry[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const added = useRef<number[]>([]);
  const links = urls.split(/\s+/).filter(Boolean);
  const first = /^https?:/i.test(links[0] ?? "") && (kind === "auto" || kind === "file") ? links[0] : "";
  const video = useVideoMenu(links.length === 1 && kind !== "file" && kind !== "torrent" ? links[0] : "", kind === "auto" ? undefined : kind);
  const menu = video.found?.menu;
  const list = menu?.entries.length ? menu : null;
  useEffect(() => { setPick(null); setChosen(menu?.entries ?? []); }, [menu]);
  useEffect(() => {
    if (!first) return;
    // Wait for a pause in typing, so that half an address is not contacted.
    const t = setTimeout(() => { api.warm(first).catch(() => {}); }, 400);
    return () => clearTimeout(t);
  }, [first]);
  useEffect(() => {
    if (initial) return;
    // A link the user has just copied is most likely the one they want.
    api.copiedLinks().then((copied) => {
      if (!copied || box.current?.value) return;
      setUrls(copied.split(/\s+/).join("\n"));
      setTimeout(() => box.current?.select());
    }).catch(() => {});
  }, [initial]);
  const close = () => onClose(added.current);
  const submit = async () => {
    if (!links.length || busy) return;
    setBusy(true); setError("");
    if (list) {
      const page = links[0];
      for (const e of chosen) {
        const d: NewDownload = { url: e.url, name: e.title, kind: e.kind, page };
        // Plain files know their own name and type, and may ask where they are shown.
        if (e.kind === "file") delete d.name; else d.pick = pick ?? undefined;
        if (e.url !== page && /^https?:/i.test(page)) d.headers = [["Referer", page]];
        if (dir) d.dir = dir;
        try {
          added.current.push(await api.add(d));
        } catch (x) {
          setChosen(chosen.slice(chosen.indexOf(e))); // Keep only what was not added.
          setBusy(false);
          return setError(String(x));
        }
      }
      return close();
    }
    for (const [i, url] of links.entries()) {
      const d: NewDownload = { url };
      if (kind !== "auto") d.kind = kind;
      if (dir) d.dir = dir;
      if (links.length === 1 && menu && pick) d.pick = pick;
      if (links.length === 1 && name.trim()) d.name = name.trim();
      if (links.length === 1 && sha256.trim()) d.sha256 = sha256.trim();
      if (links.length === 1 && mirrors.trim()) d.mirrors = mirrors.trim().split(/\s+/);
      try {
        added.current.push(await api.add(d));
      } catch (e) {
        setUrls(links.slice(i).join("\n")); // Keep only what was not added.
        setBusy(false);
        return setError(String(e));
      }
    }
    close();
  };
  const torrent = () => api.addTorrent(dir || null).then((ok) => { if (ok) close(); }, (e) => setError(String(e)));
  return (
    <Dialog title="Add download" onClose={close}>
      <form onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <label>Links
          <textarea ref={box} rows={Math.min(8, Math.max(3, links.length + 1))} value={urls} onChange={(e) => setUrls(e.target.value)} spellCheck={false}
            placeholder="Paste one or more links"
            onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); e.currentTarget.form!.requestSubmit(); } }} />
          <small>Press Enter to start, or Shift+Enter for another line.</small>
        </label>
        <VideoStatus {...video} />
        {list && <EntryList key={video.found!.url} menu={list} chosen={chosen} onChange={(c, p) => { setChosen(c); setPick(p); }} />}
        {menu && !list && <VideoOptions key={video.found!.url} menu={menu} onChange={setPick} />}
        <div className="field"><span>Save in</span><Folder value={dir} empty={folder} onChange={setDir} /></div>
        <details><summary>More options</summary>
          <div className="more">
            <Choice label="What the link leads to" value={kind} onChange={setKind}
              options={[["auto", "Detect"], ["file", "File"], ["video", "Video page"], ["stream", "Stream"], ["torrent", "Torrent"]]} />
            {links.length <= 1 && !list && <>
              <label>File name <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Chosen by the server" /></label>
              <label>SHA-256 checksum <input value={sha256} onChange={(e) => setSha256(e.target.value)} placeholder="Checks that the file is intact" spellCheck={false}
                pattern="\s*[0-9a-fA-F]{64}\s*" title="64 characters, 0-9 and a-f" /></label>
              <label>Mirrors
                <textarea rows={2} value={mirrors} onChange={(e) => setMirrors(e.target.value)} spellCheck={false} placeholder="Other addresses of the same file" />
                <small>Used only if the checksum or the server's own file tag proves the files are identical.</small></label>
            </>}
          </div>
        </details>
        {error && <Problem>{error}</Problem>}
        <footer>
          <button type="button" className="start" onClick={torrent}>Open torrent file</button>
          <button type="button" onClick={close}>Cancel</button>
          <button className="primary" disabled={!links.length || busy || !!list && !chosen.length}>{list ? `Download ${chosen.length} ${chosen.length === 1 ? "video" : "videos"}` : links.length > 1 ? `Download ${links.length} files` : "Download"}</button>
        </footer>
      </form>
    </Dialog>
  );
}
