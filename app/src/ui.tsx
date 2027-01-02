/** Building blocks shared by all screens. */
import { open as pick } from "@tauri-apps/plugin-dialog";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";

/** Characters in the icon font that comes with Windows. */
const ICONS = {
  add: 0xe710, update: 0xe777, all: 0xe71d, active: 0xe896, finished: 0xe73e, failed: 0xe7ba, search: 0xe721, settings: 0xe713, network: 0xe839,
  pause: 0xe769, stop: 0xe71a, play: 0xe768, retry: 0xe72c, close: 0xe711, remove: 0xe74d, more: 0xe712, web: 0xe774, login: 0xe77b, tools: 0xe90f, open: 0xe8a7, folder: 0xe838, move: 0xe8de, copy: 0xe8c8,
  Video: 0xe714, Music: 0xe8d6, Documents: 0xe8a5, Programs: 0xecaa, Compressed: 0xf012, Images: 0xe8b9, Other: 0xe7c3,
};
export type IconName = keyof typeof ICONS;

export function Icon({ name }: { name: IconName }) {
  return <span className="icon" aria-hidden="true">{String.fromCharCode(ICONS[name])}</span>;
}

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement>;

export function IconButton({ icon, label, keys, ...rest }: { icon: IconName; label: string; keys?: string } & ButtonProps) {
  return <button type="button" className="plain square" aria-label={label} title={keys ? `${label} (${keys})` : label} {...rest}><Icon name={icon} /></button>;
}

export interface Command { label: string; icon: IconName; run: () => void; danger?: boolean }

/** A menu at a point on the screen. Null draws a dividing line. */
export function Menu({ x, y, commands, onClose }: { x: number; y: number; commands: (Command | null)[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState({ left: x, top: y });
  useLayoutEffect(() => {
    const { width, height } = ref.current!.getBoundingClientRect();
    setAt({ left: Math.max(8, Math.min(x, innerWidth - width - 8)), top: Math.max(8, Math.min(y, innerHeight - height - 8)) });
  }, [x, y]);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    ref.current!.querySelector("button")?.focus();
    const away = (e: Event) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    addEventListener("pointerdown", away, true);
    addEventListener("wheel", away, true);
    addEventListener("resize", onClose);
    addEventListener("blur", onClose);
    return () => {
      removeEventListener("pointerdown", away, true);
      removeEventListener("wheel", away, true);
      removeEventListener("resize", onClose);
      removeEventListener("blur", onClose);
      before?.focus();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- set up once per opening
  }, []);
  const keys = (e: React.KeyboardEvent) => {
    const all = [...ref.current!.querySelectorAll("button")];
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: -1 }[e.key];
    if (to !== undefined) all.at(to % all.length)!.focus();
    else if (e.key === "Escape" || e.key === "Tab") onClose();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  return (
    <div ref={ref} className="menu" role="menu" style={at} onKeyDown={keys} onContextMenu={(e) => e.preventDefault()}>
      {commands.map((c, i) => c
        ? <button key={c.label} role="menuitem" className={c.danger ? "danger" : ""} onClick={() => { onClose(); c.run(); }}><Icon name={c.icon} />{c.label}</button>
        : <hr key={i} />)}
    </div>
  );
}

export function Dialog({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    if (!ref.current?.open) ref.current?.showModal();
    // The first field, or else the first button of the footer, which is always the harmless one.
    ref.current?.querySelector<HTMLElement>("textarea, footer button")?.focus();
    return () => before?.focus();
  }, []);
  return (
    <dialog ref={ref} onClose={onClose} aria-label={title}>
      <div className="dialog-head"><h2>{title}</h2><IconButton icon="close" label="Close" onClick={onClose} /></div>
      {children}
    </dialog>
  );
}

export async function pickFolder(from?: string): Promise<string | null> {
  const dir = await pick({ directory: true, defaultPath: from || undefined });
  return typeof dir === "string" ? dir : null;
}

export function Folder({ value, empty, onChange }: { value: string; empty?: string; onChange: (v: string) => void }) {
  const choose = async () => { const dir = await pickFolder(value); if (dir) onChange(dir); };
  return (
    <span className="folder">
      <Icon name="folder" /><output title={value}>{value || empty}</output>
      <button type="button" onClick={choose}>Change</button>
    </span>
  );
}

/** One choice out of a few, all visible. */
export function Choice<T extends string>({ label, value, options, onChange }: {
  label: string; value: T; options: [value: T, label: string][]; onChange: (v: T) => void;
}) {
  const group = useId(); // The same choice can be on the page and in a dialog above it.
  return (
    <fieldset className="choice">
      <legend>{label}</legend>
      <div>{options.map(([v, text]) => (
        <label key={v}><input type="radio" name={group} checked={v === value} onChange={() => onChange(v)} /><span>{text}</span></label>
      ))}</div>
    </fieldset>
  );
}

export function Problem({ children }: { children: ReactNode }) {
  return <p className="problem" role="alert">{children}</p>;
}
