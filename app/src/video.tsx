/** Choosing the quality and subtitles of a video before it is downloaded. */
import { useEffect, useState } from "react";
import { api, duration, size, type Entry, type Kind, type Pick, type VideoMenu } from "./api";
import { Problem } from "./ui";

const names = new Intl.DisplayNames(undefined, { type: "language", fallback: "code" });
function language(l: VideoMenu["subtitles"][number]): string {
  let name = l.name;
  if (!name) try { name = names.of(l.id.replace(/^auto:/, "")) ?? null; } catch { /* Not a real language code. */ }
  return `${(name ?? l.id).replace(" (Original)", "")}${l.automatic ? " (automatic)" : ""}`;
}

type Found = { url: string; menu?: VideoMenu | null; error?: string };

/** Looks at a link once typing has stopped. The app keeps the answer, so the download starts sooner too. */
export function useVideoMenu(url: string, kind: Kind | undefined) {
  const [found, setFound] = useState<Found | null>(null);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setFound(null); setSlow(false);
    if (!url) return;
    let current = true;
    const start = setTimeout(() => {
      api.videoMenu(url, kind).then((menu) => current && setFound({ url, menu }), (e) => current && setFound({ url, error: String(e) }));
    }, 400);
    // Links that are no videos are answered at once, and should show nothing.
    const wait = setTimeout(() => setSlow(true), 700);
    return () => { current = false; clearTimeout(start); clearTimeout(wait); };
  }, [url, kind]);
  return { found, reading: !!url && !found && slow };
}

const usual = (m: VideoMenu) => (m.max_height ? m.qualities.find((q) => q.height <= m.max_height) ?? m.qualities.at(-1) : m.qualities[0]);

export function VideoOptions({ menu, onChange }: { menu: VideoMenu; onChange: (pick: Pick) => void }) {
  const [quality, setQuality] = useState(() => String(usual(menu)?.height ?? ""));
  const [subtitles, setSubtitles] = useState(menu.chosen);
  const change = (q: string, s: string[]) => {
    setQuality(q); setSubtitles(s);
    // Only a changed choice of languages is remembered for later videos.
    const same = s.length === menu.chosen.length && s.every((l) => menu.chosen.includes(l));
    onChange({ audio_only: q === "sound", max_height: q === "sound" || !q ? undefined : Number(q), subtitles: same ? undefined : s });
  };
  // Remembered languages first, then those of this PC, then the spoken one, then the rest.
  const rank = (l: VideoMenu["subtitles"][number]) => {
    const mine = navigator.languages.findIndex((n) => n.split("-")[0] === l.id.split("-")[0]);
    return menu.chosen.includes(l.id) ? 0 : mine >= 0 ? 1 + mine : l.automatic ? 50 : 99;
  };
  const sorted = [...menu.subtitles].sort((a, b) => rank(a) - rank(b) || language(a).localeCompare(language(b)));
  const with_size = (text: string, bytes: number | null) => (bytes ? `${text}, ${size(bytes)}` : text);
  return <>
    <label>Quality
      <select value={quality} onChange={(e) => change(e.target.value, subtitles)}>
        {menu.qualities.length === 0 && <option value="">Best available</option>}
        {menu.qualities.map((q) => <option key={q.height} value={q.height}>{with_size(`${q.name}p`, q.size)}</option>)}
        <option value="sound">{with_size("Sound only", menu.sound_size)}</option>
      </select></label>
    {sorted.length > 0 && <fieldset className="languages"><legend>Subtitles</legend>
      <div>{sorted.map((l) => (
        <label key={l.id}><input type="checkbox" checked={subtitles.includes(l.id)}
          onChange={(e) => change(quality, e.target.checked ? [...subtitles, l.id] : subtitles.filter((s) => s !== l.id))} />{language(l)}</label>
      ))}</div>
      <small>Saved as .srt files next to the video. Your choice is remembered.</small></fieldset>}
  </>;
}

const HEIGHTS = [2160, 1440, 1080, 720, 480, 360];

/** Choosing from a playlist or album. */
export function EntryList({ menu, chosen, onChange }: { menu: VideoMenu; chosen: Entry[]; onChange: (chosen: Entry[], pick: Pick) => void }) {
  const [quality, setQuality] = useState(menu.max_height ? String(menu.max_height) : "");
  const change = (entries: Entry[], q: string) => {
    setQuality(q);
    onChange(entries, { audio_only: q === "sound", max_height: q === "sound" ? undefined : Number(q) });
  };
  const all = chosen.length === menu.entries.length;
  return <>
    <fieldset className="languages entries"><legend>{menu.title}</legend>
      <label><input type="checkbox" checked={all} ref={(e) => { if (e) e.indeterminate = !all && chosen.length > 0; }}
        onChange={() => change(all ? [] : menu.entries, quality)} />{all ? "All" : chosen.length} of {menu.entries.length} chosen</label>
      <div>{menu.entries.map((e, i) => (
        <label key={i}><input type="checkbox" checked={chosen.includes(e)}
          onChange={(c) => change(menu.entries.filter((o) => (o === e ? c.target.checked : chosen.includes(o))), quality)} /><span title={e.title}>{e.title}</span>
          {e.seconds !== null && <small>{duration(e.seconds)}</small>}</label>
      ))}</div>
      {menu.more && <small>Only the first {menu.entries.length} are shown.</small>}</fieldset>
    <label>Quality
      <select value={quality} onChange={(e) => change(chosen, e.target.value)}>
        <option value="">Best available</option>
        {HEIGHTS.map((h) => <option key={h} value={h}>Up to {h}p</option>)}
        {quality && quality !== "sound" && !HEIGHTS.includes(Number(quality)) && <option value={quality}>Up to {quality}p</option>}
        <option value="sound">Sound only</option>
      </select></label>
  </>;
}

export function VideoStatus({ found, reading }: ReturnType<typeof useVideoMenu>) {
  if (reading) return <p className="hint" role="status">Reading the video's qualities and subtitles. You can already start the download.</p>;
  return found?.error ? <Problem>{found.error}</Problem> : null;
}
