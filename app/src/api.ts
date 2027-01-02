import { invoke } from "@tauri-apps/api/core";

export type Kind = "file" | "stream" | "video" | "torrent";
export type State = "queued" | "running" | "waiting" | "paused" | "done" | "failed";
export type Action = "retry" | "new_link" | "login" | "save_page" | "install_tools" | "newest_tools" | "choose_videos" | "choose_folder" | "browser" | "report";
export interface Trouble { code: string; title: string; detail: string; actions: Action[] }
export interface Item {
  id: number; url: string; kind: Kind; name: string; dir: string; move_to: string | null; state: State; stopping: "pausing" | "removing" | "saving" | null; total: number | null; done: number;
  error: string | null;
  /** The same as `error`, with what can be done. Missing for downloads of older versions. */
  problem: Trouble | null;
  /** When a waiting download is tried again. Null while it waits for the internet. */
  next_try: number | null; category: string; added: number; finished: number | null; took: number | null; path: string | null;
}
export interface Live {
  id: number; name: string; total: number | null; done: number; received: number; connections: number;
  /** Everything has arrived, and the parts are being put into one file. */
  joining: boolean;
  /** A broadcast that is being recorded until it ends. */
  live: boolean;
  pieces: [start: number, pos: number, end: number, speed: number][];
  have: [start: number, end: number][];
  routes: [label: string, bytes: number, speed: number][];
}
/** The whole download, without pauses. Speeds are bytes per second, at equal distances. */
export interface SpeedGraph { seconds: number; speeds: number[]; average: number }
export interface Settings {
  folder: string; sort_into_folders: boolean; max_connections: number; parallel: number;
  parallel_per_server: number; speed_limit: number; watch_clipboard: boolean; schedule: [number, number] | null;
  bond: boolean; edges: boolean; race_protocols: boolean; proxies: string[]; max_height: number; subtitles: string[];
  /** The setup guide was finished or skipped. */
  toured: boolean;
  check_updates: boolean;
}
/** A newer version of Wormhole. `popup` is false once the user has closed its window. */
export interface Update { version: string; size: number; news: { version: string; text: string }[]; popup: boolean }
export interface Tools { ytdlp: string | null; deno: string | null; ffmpeg: string | null }
export interface Finding { good: boolean; title: string; detail: string; fix: string | null }
export interface NewDownload { url: string; dir?: string; name?: string; sha256?: string; mirrors?: string[]; kind?: Kind; pick?: Pick; page?: string; headers?: [string, string][] }
/** Whatever is missing follows the settings. */
export interface Pick { max_height?: number; audio_only: boolean; subtitles?: string[] }
export interface VideoMenu {
  title: string; qualities: { height: number; name: number; size: number | null }[]; sound_size: number | null;
  subtitles: { id: string; name: string | null; automatic: boolean }[];
  /** What the settings would choose. */
  max_height: number; chosen: string[];
  /** The videos of a playlist or album. Empty for a single video. */
  entries: Entry[]; more: boolean;
}
export interface Entry { url: string; title: string; seconds: number | null; kind: Kind }

/** Live figures with a smoothed speed, and that speed over the last minute. */
export type Active = Live & { speed: number; history: number[] };

export const api = {
  list: () => invoke<Item[]>("list"),
  live: () => invoke<Live[]>("live"),
  speeds: (id: number) => invoke<SpeedGraph | null>("speeds", { id }),
  add: (download: NewDownload) => invoke<number>("add", { download }),
  videoMenu: (url: string, kind?: Kind) => invoke<VideoMenu | null>("video_menu", { url, kind }),
  pause: (id: number) => invoke("pause", { id }),
  finish: (id: number) => invoke("finish", { id }),
  resume: (id: number) => invoke("resume", { id }),
  remove: (id: number, deleteFile: boolean) => invoke("remove", { id, deleteFile }),
  setFolder: (id: number, dir: string) => invoke("set_folder", { id, dir }),
  copiedLinks: () => invoke<string | null>("copied_links"),
  warm: (url: string) => invoke("warm", { url }),
  settings: () => invoke<Settings>("settings"),
  saveSettings: (settings: Settings) => invoke("save_settings", { settings }),
  diagnose: () => invoke<Finding[]>("diagnose_network"),
  fix: (fix: string) => invoke<string | null>("fix_network", { fix }),
  tools: () => invoke<Tools>("tools"),
  installTools: () => invoke<Tools>("install_tools"),
  addTorrent: (dir: string | null) => invoke<boolean>("add_torrent", { dir }),
  extensionFolder: () => invoke("extension_folder"),
  extensionPath: () => invoke<string>("extension_path"),
  browserSeen: () => invoke<boolean>("browser_seen"),
  about: (page: "source" | "licenses") => invoke("about", { page }),
  update: () => invoke<Update | null>("update"),
  checkUpdate: () => invoke<Update | null>("check_update"),
  updateLater: () => invoke("later"),
  installUpdate: () => invoke("install_update"),
  cancelUpdate: () => invoke("cancel_update"),
  openPage: (id: number) => invoke("open_page", { id }),
  newLink: (id: number) => invoke("new_link", { id }),
  savePage: (id: number) => invoke("save_page", { id }),
  newestTools: (id: number) => invoke("newest_tools", { id }),
  copyReport: (id: number) => invoke("copy_report", { id }),
  notice: () => invoke<string | null>("notice"),
  open: (id: number, folder: boolean) => invoke("open", { id, folder }),
};

export function size(n: number | null): string {
  if (n === null) return "unknown size";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < 4) { n /= 1000; i++; }
  return `${n.toFixed(i === 0 || n >= 100 ? 0 : 1)} ${units[i]}`;
}

export const joining = (i: Item) => `Putting the ${i.category === "Music" ? "sound" : "video"} together`;

/** A length of time, in at most two units. */
export function duration(s: number): string {
  if (!isFinite(s)) return "";
  s = Math.ceil(s);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
  return "over a day";
}

const TIME = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const DATE = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" });

/** "Today", "Yesterday" or a date, from seconds since 1970. */
export function day(at: number): string {
  const d = new Date(at * 1000), today = new Date();
  if (d.toDateString() === today.toDateString()) return "Today";
  today.setDate(today.getDate() - 1);
  return d.toDateString() === today.toDateString() ? "Yesterday" : DATE.format(d);
}

export const clock = (at: number) => TIME.format(at * 1000);
export const moment = (at: number) => `${day(at)}, ${TIME.format(at * 1000)}`;
