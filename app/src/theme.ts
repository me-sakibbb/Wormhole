import { getCurrentWindow } from "@tauri-apps/api/window";

export type Theme = "system" | "light" | "dark";

export const theme = (): Theme => {
  const t = localStorage.getItem("theme");
  return t === "light" || t === "dark" ? t : "system";
};

/** Also colours the title bar, which Windows draws. */
export function setTheme(t: Theme) {
  localStorage.setItem("theme", t);
  document.documentElement.style.colorScheme = t === "system" ? "light dark" : t;
  getCurrentWindow().setTheme(t === "system" ? null : t).catch(() => {});
}
