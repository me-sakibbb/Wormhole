/** Puts a download button on videos. Runs inside every page, so it stays out of the page's way. */
(() => {
  // Open pages get this script again after an update, when the old copy can no longer work.
  if (globalThis.wormholeWorks?.()) return;
  globalThis.wormholeWorks = () => !!chrome.runtime?.id;

  const BIG = [200, 110], LINGER = 4000;

  /**
   * Where to find the address of the video itself on sites that keep changing the page or show
   * many videos at once. Null means that this video has no page of its own.
   */
  const SITES = {
    "youtube.com": () => (/^\/(watch|shorts\/|live\/|embed\/|clip\/)/.test(location.pathname) ? location.href : null),
    "x.com": (video) => link(video, "article", 'a[href*="/status/"]:has(time)') ?? (/\/status\//.test(location.pathname) ? location.href : null),
    "instagram.com": (video) => link(video, "article", 'a[href*="/p/"], a[href*="/reel/"]') ?? (/\/(p|reels?|tv)\//.test(location.pathname) ? location.href : null),
    "reddit.com": (video) => {
      const path = closest(video, "shreddit-post")?.getAttribute("permalink");
      return path ? new URL(path, location.href).href : /\/comments\//.test(location.pathname) ? location.href : null;
    },
  };
  SITES["twitter.com"] = SITES["x.com"];
  SITES["youtube-nocookie.com"] = SITES["youtube.com"];
  const site = Object.entries(SITES).find(([name]) => location.hostname === name || location.hostname.endsWith(`.${name}`))?.[1];

  /** Like Element.closest, but also looks outside of shadow trees. */
  function closest(element, selector) {
    for (let e = element; e; e = e.getRootNode().host) {
      const found = e.closest(selector);
      if (found) return found;
    }
    return null;
  }
  const link = (video, around, selector) => closest(video, around)?.querySelector(selector)?.href ?? null;

  const shadowOf = (e) => { try { return chrome.dom.openOrClosedShadowRoot(e); } catch { return null; } };
  const contains = (v, x, y) => { const r = v.getBoundingClientRect(); return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom; };

  /** The video under the pointer, even when the player's controls cover it. */
  function videoAt(x, y, root = document) {
    for (const v of root.querySelectorAll("video")) if (contains(v, x, y) && suits(v)) return v;
    for (const e of root.elementsFromPoint(x, y)) {
      const inner = e !== host && e.localName.includes("-") && shadowOf(e);
      const found = inner && inner !== root && videoAt(x, y, inner);
      if (found) return found;
    }
    return null;
  }

  function suits(v) {
    const r = v.getBoundingClientRect();
    return v.isConnected && v.readyState > 1 && !encrypted.has(v) && r.width >= BIG[0] && r.height >= BIG[1] && !closed.has(v) && (!site || site(v) !== null);
  }

  // --- The button itself ---

  const closed = new WeakSet();
  /** Copy-protected videos cannot be saved, so they get no button. */
  const encrypted = new WeakSet();
  let host, box, main, menu, current, timer, following, allowed, shown = false, busy = false;

  const STYLE = `
    * { box-sizing: border-box; }
    .box { color-scheme: light dark; width: max-content; max-width: 320px; font: 13px/1.4 "Segoe UI Variable Text", "Segoe UI", sans-serif; color: light-dark(#1a1a1c, #f2f2f3);
      background: light-dark(#fff, #262629); border: 1px solid light-dark(#c6c6cc, #4a4a50); border-radius: 8px; box-shadow: 0 2px 10px rgb(0 0 0 / .3); overflow: hidden; }
    .row { display: flex; }
    button { font: inherit; color: inherit; background: none; border: 0; margin: 0; min-height: 32px; padding: 5px 12px; text-align: left; cursor: pointer; }
    button:hover { background: light-dark(rgb(0 0 0 / .06), rgb(255 255 255 / .08)); }
    button:focus-visible { outline: 2px solid light-dark(#0b766c, #3ccbb8); outline-offset: -2px; }
    .main { flex: 1; display: flex; align-items: center; gap: 8px; font-weight: 600; }
    .main:disabled { cursor: default; background: none; }
    svg { flex: none; width: 16px; height: 16px; fill: none; stroke: light-dark(#0b766c, #3ccbb8); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
    .close { width: 32px; padding: 0; text-align: center; border-left: 1px solid light-dark(#e1e1e5, #333337); }
    .close svg { width: 10px; height: 10px; stroke: currentColor; vertical-align: middle; }
    .menu { max-height: 200px; overflow-y: auto; border-top: 1px solid light-dark(#e1e1e5, #333337); }
    .menu:empty { display: none; }
    .menu button { display: block; width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }`;

  function make(tag, className, ...children) {
    const e = Object.assign(document.createElement(tag), { className });
    e.append(...children); // Added as text, so page content cannot inject markup.
    return e;
  }
  function drawing(path) {
    const NS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(NS, "svg"), p = document.createElementNS(NS, "path");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    p.setAttribute("d", path);
    svg.append(p);
    return svg;
  }

  function build() {
    host = document.createElement("div");
    const root = host.attachShadow({ mode: "closed" }); // The page can neither read nor restyle it.
    const sheet = new CSSStyleSheet(); // Allowed even where the page forbids inline styles.
    sheet.replaceSync(STYLE);
    root.adoptedStyleSheets = [sheet];
    main = make("button", "main", drawing("M8 2v8M4.5 7 8 10.5 11.5 7M2.5 13.5h11"), make("span", ""));
    main.title = "Download with Wormhole";
    const close = make("button", "close", drawing("M3 3l10 10M13 3 3 13"));
    close.title = "Hide for this video";
    close.setAttribute("aria-label", close.title);
    menu = make("div", "menu");
    menu.setAttribute("role", "status");
    box = make("div", "box", make("div", "row", main, close), menu);
    root.append(box);
    main.onclick = (e) => { if (e.isTrusted) choose(); };
    close.onclick = () => { closed.add(current); hide(); };
    box.onpointerenter = () => clearTimeout(timer);
    box.onpointerleave = () => linger();
    // The player must not see these as clicks on the video or as shortcuts.
    for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "touchstart", "touchend", "keydown", "keyup"])
      host.addEventListener(type, (e) => e.stopPropagation());
  }

  const say = (text) => { main.lastChild.textContent = text; };
  function reset() {
    busy = false;
    main.disabled = false;
    say("Download video");
    menu.replaceChildren();
  }

  /** Inline and important, so that no style of the page can move or hide the button. */
  const position = (rest) => { host.style.cssText = Object.entries({ all: "initial", position: "fixed", "z-index": 2147483647, ...rest }).map(([k, v]) => `${k}:${v}!important`).join(";"); };

  function place() {
    const r = current.getBoundingClientRect(), { width, height } = box.getBoundingClientRect();
    // Inside the video, because sites tend to have buttons of their own around it.
    position({
      display: "block",
      top: `${Math.max(8, Math.min(r.top + 8, innerHeight - height - 8))}px`,
      left: `${Math.max(8, Math.min(r.right - width - 8, innerWidth - width - 8))}px`,
    });
  }

  async function show(video) {
    if (document.fullscreenElement || busy && video !== current) return;
    allowed ??= ask({ type: "button" }).then((r) => !!r?.show);
    if (!(await allowed) || !suits(video)) return;
    if (!host) build();
    if (video !== current) { current = video; reset(); }
    if (!host.isConnected) document.documentElement.append(host);
    if (!shown) position({ display: "block", top: 0, left: 0 }); // It needs a size before it can be placed.
    shown = true;
    place();
    clearInterval(following);
    following = setInterval(follow, 250); // Pages move their players about while loading.
    if (!busy) linger();
  }
  function follow() {
    if (suits(current)) place(); else hide();
  }
  function hide() {
    clearTimeout(timer);
    clearInterval(following);
    shown = false;
    if (host) { position({ display: "none" }); reset(); }
  }
  function linger(ms = LINGER) {
    clearTimeout(timer);
    timer = setTimeout(hide, ms);
  }

  // --- Downloading ---

  /** Never rejects. After an update of the extension this copy is cut off, and goes away. */
  async function ask(message) {
    try { return await chrome.runtime.sendMessage(message); } catch { stop(); return null; }
  }

  async function choose() {
    if (busy) return;
    busy = true;
    main.disabled = true;
    clearTimeout(timer);
    say("Looking for the video");
    const page = site?.(current);
    const reply = await ask({ type: "offers", src: current.currentSrc, page: page ?? location.href, sure: !!page });
    const list = reply?.offers ?? [];
    // The page as a whole is only a fallback, so one real find is taken without asking.
    if (list.filter((o) => o.kind !== "video").length <= 1 && list.length) return grab(list[0]);
    if (!list.length) return finish(reply?.error ?? "Nothing to download was found", true);
    say("Choose what to download");
    const name = (o) => { const p = new URL(o.url).pathname.split("/").filter(Boolean); try { return decodeURIComponent(p.slice(-2).join("/")); } catch { return p.slice(-2).join("/"); } };
    menu.replaceChildren(...list.map((o) => {
      const b = make("button", "", o.kind === "video" ? "Let Wormhole search the page" : name(o));
      b.title = o.url;
      b.onclick = (e) => { if (e.isTrusted) grab(o); };
      return b;
    }));
    place();
    linger(15_000);
  }

  async function grab(offer) {
    clearTimeout(timer);
    menu.replaceChildren();
    say("Sending to Wormhole");
    const reply = await ask({ type: "grab", offer });
    finish(reply?.ok ? "Sent to Wormhole" : `Could not send: ${reply?.error ?? "no reply"}`, !reply?.ok);
  }

  function finish(text, bad) {
    say(text);
    place();
    linger(bad ? 8000 : LINGER);
  }

  // --- When to show it ---

  /** Muted videos that repeat are mostly decoration; those get the button only under the pointer. */
  const started = (v) => { if (v instanceof HTMLVideoElement && !v.paused && !(v.muted && v.loop) && !busy) show(v); };
  let looked = 0;
  const events = {
    pointermove: (e) => {
      if (e.timeStamp - looked < 150) return;
      looked = e.timeStamp;
      if (busy) return;
      const video = videoAt(e.clientX, e.clientY);
      if (video) show(video);
    },
    playing: (e) => started(e.target),
    encrypted: (e) => encrypted.add(e.target),
    scroll: () => { if (shown) follow(); },
    fullscreenchange: () => { if (document.fullscreenElement) hide(); },
  };
  const settings = () => { allowed = undefined; hide(); };
  function stop() {
    for (const [type, f] of Object.entries(events)) document.removeEventListener(type, f, true);
    hide();
    host?.remove();
  }
  for (const [type, f] of Object.entries(events)) document.addEventListener(type, f, { capture: true, passive: true });
  chrome.storage.onChanged.addListener((_, area) => { if (area === "local") settings(); });
  for (const v of document.querySelectorAll("video")) started(v);
})();
