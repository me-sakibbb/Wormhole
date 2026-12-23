export const DEFAULTS = {
  enabled: true,
  /** Smaller files stay in the browser. */
  minSize: 1_000_000,
  /** File types to leave alone, such as "pdf". */
  skipTypes: [],
  /** Sites to leave alone; covers their subdomains. */
  skipSites: [],
};

export async function loadRules() {
  return { ...DEFAULTS, ...(await chrome.storage.local.get(Object.keys(DEFAULTS))) };
}

function host(url) {
  try { return new URL(url).hostname; } catch { return ""; }
}

export function shouldCapture(rules, { url, page, name, size }) {
  if (!rules.enabled || !/^https?:/.test(url)) return false;
  if (size > 0 && size < rules.minSize) return false;
  const type = (name ?? "").split(".").pop().toLowerCase();
  if (rules.skipTypes.includes(type)) return false;
  return ![url, page].some((u) => rules.skipSites.some((s) => host(u) === s || host(u).endsWith(`.${s}`)));
}
