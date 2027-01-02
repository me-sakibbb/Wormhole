/** Puts a download button on videos and sound players. Runs inside every page, so it stays out of the page's way. */
(() => {
  // Open pages get this script again after an update, when the old copy can no longer work.
  if (globalThis.wormholeWorks?.()) return;
  globalThis.wormholeWorks = () => !!chrome.runtime?.id;

  const BIG = [200, 110], BAR = [150, 24], LINGER = 4000, PATIENT = 60_000;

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

  const isSound = (v) => v instanceof HTMLAudioElement;
  /** The video or sound player under the pointer, even when the player's controls cover it. */
  function videoAt(x, y, root = document) {
    for (const v of root.querySelectorAll("video, audio")) if (contains(v, x, y) && suits(v)) return v;
    for (const e of root.elementsFromPoint(x, y)) {
      const inner = e !== host && e.localName.includes("-") && shadowOf(e);
      const found = inner && inner !== root && videoAt(x, y, inner);
      if (found) return found;
    }
    return null;
  }

  function suits(v) {
    const r = v.getBoundingClientRect();
    const least = isSound(v) ? BAR : BIG;
    // Sound players load nothing until they are started, but know their address.
    const ready = v.readyState > 1 || isSound(v) && !!v.currentSrc;
    return v.isConnected && ready && !encrypted.has(v) && r.width >= least[0] && r.height >= least[1] && !closed.has(v) && (!site || site(v) !== null);
  }

  // --- The button itself ---

  const closed = new WeakSet();
  /** Copy-protected videos cannot be saved, so they get no button. */
  const encrypted = new WeakSet();
  let turn = 0; // Goes up when the button hides, so that late answers are ignored.
  let patience = LINGER;
  let host, box, main, more, menu, current, timer, following, allowed, shown = false, busy = false;

  const STYLE = `
    * { box-sizing: border-box; }
    .box { color-scheme: light dark; width: max-content; max-width: 320px; font: 13px/1.4 "Segoe UI Variable Text", "Segoe UI", sans-serif; color: light-dark(#161616, #f5f5f5);
      background: light-dark(#fff, #222222); border: 1px solid light-dark(#c6c6c6, #4a4a4a); border-radius: 8px; box-shadow: 0 2px 10px rgb(0 0 0 / .3); overflow: hidden; }
    .row { display: flex; }
    button { font: inherit; color: inherit; background: none; border: 0; margin: 0; min-height: 32px; padding: 5px 12px; text-align: left; cursor: pointer; }
    button:hover { background: light-dark(rgb(0 0 0 / .06), rgb(255 255 255 / .08)); }
    button:focus-visible { outline: 2px solid light-dark(#96522f, #d98d6b); outline-offset: -2px; }
    .main { flex: 1; display: flex; align-items: center; gap: 8px; font-weight: 600; }
    .main:disabled { cursor: default; background: none; }
    svg { flex: none; width: 16px; height: 16px; fill: none; stroke: light-dark(#96522f, #d98d6b); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
    .small { width: 32px; padding: 0; text-align: center; border-left: 1px solid light-dark(#dfdfdf, #323232); }
    .small svg { width: 10px; height: 10px; stroke: currentColor; vertical-align: middle; }
    .menu { max-height: min(340px, 60vh); overflow-y: auto; border-top: 1px solid light-dark(#dfdfdf, #323232); }
    .menu:empty { display: none; }
    .menu button { display: block; width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    form { margin: 0; width: 280px; padding: 10px 12px 12px; display: grid; gap: 10px; }
    fieldset { border: 0; margin: 0; padding: 0; min-width: 0; }
    legend { padding: 0; margin-bottom: 4px; font-weight: 600; }
    .list { max-height: 116px; overflow-y: auto; }
    label { display: flex; align-items: center; gap: 8px; padding: 4px 6px; border-radius: 5px; cursor: pointer; }
    label:hover { background: light-dark(rgb(0 0 0 / .06), rgb(255 255 255 / .08)); }
    label span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    label small { margin-left: auto; font-size: 12px; color: light-dark(#5e5e5e, #a3a3a3); }
    input { margin: 0; flex: none; accent-color: light-dark(#96522f, #d98d6b); }
    .menu .start { position: sticky; bottom: 0; text-align: center; font-weight: 600; border-radius: 6px; background: light-dark(#96522f, #d98d6b); color: light-dark(#fff, #1c0b05); }`;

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
    more = make("button", "small", drawing("M3 5.5l5 5 5-5"));
    more.title = "Quality and subtitles";
    more.setAttribute("aria-label", more.title);
    const close = make("button", "small", drawing("M3 3l10 10M13 3 3 13"));
    close.title = "Hide for this video";
    close.setAttribute("aria-label", close.title);
    menu = make("div", "menu");
    menu.setAttribute("role", "status");
    box = make("div", "box", make("div", "row", main, more, close), menu);
    root.append(box);
    main.onclick = (e) => { if (e.isTrusted) choose(grab); };
    more.onclick = (e) => { if (e.isTrusted) choose(options); };
    box.onkeydown = (e) => { if (e.key === "Escape") hide(); };
    close.onclick = () => { closed.add(current); hide(); };
    box.onpointerenter = () => clearTimeout(timer);
    box.onpointerleave = () => linger();
    // The player must not see these as clicks on the video or as shortcuts.
    for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "touchstart", "touchend", "keydown", "keyup"])
      host.addEventListener(type, (e) => e.stopPropagation());
  }

  const say = (text) => { main.lastChild.textContent = text; };
  function reset() {
    turn++;
    busy = false;
    patience = LINGER;
    main.disabled = more.disabled = false;
    say(current && isSound(current) ? "Download audio" : "Download video");
    menu.replaceChildren();
  }

  /** Inline and important, so that no style of the page can move or hide the button. */
  const position = (rest) => { host.style.cssText = Object.entries({ all: "initial", position: "fixed", "z-index": 2147483647, ...rest }).map(([k, v]) => `${k}:${v}!important`).join(";"); };

  function place() {
    const r = current.getBoundingClientRect(), { width, height } = box.getBoundingClientRect();
    // Inside the video, because sites tend to have buttons of their own around it. A sound
    // player is too small for that.
    const top = !isSound(current) ? r.top + 8 : r.top >= height + 12 ? r.top - height - 4 : r.bottom + 4;
    position({
      display: "block",
      top: `${Math.max(8, Math.min(top, innerHeight - height - 8))}px`,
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
  function linger(ms = patience) {
    patience = ms;
    clearTimeout(timer);
    timer = setTimeout(hide, ms);
  }

  // --- Downloading ---

  /** Never rejects. After an update of the extension this copy is cut off, and goes away. */
  async function ask(message) {
    try { return await chrome.runtime.sendMessage(message); } catch { stop(); return null; }
  }

  /** Finds out what there is to download, then goes on with `next`. */
  async function choose(next) {
    if (busy) return;
    busy = true;
    main.disabled = more.disabled = true;
    patience = PATIENT;
    const mine = turn;
    clearTimeout(timer);
    say(isSound(current) ? "Looking for the sound" : "Looking for the video");
    const page = site?.(current);
    const reply = await ask({ type: "offers", src: current.currentSrc, page: page ?? location.href, sure: !!page });
    if (mine !== turn) return;
    const list = reply?.offers ?? [];
    // The page as a whole is only a fallback, so one real find is taken without asking.
    const finds = list.filter((o) => o.kind !== "video").length;
    if (finds === 1 || list.length === 1) return next(list[0]);
    if (!list.length) return finish(reply?.error ?? "Nothing to download was found", true);
    say("Choose what to download");
    const name = (o) => { const p = new URL(o.url).pathname.split("/").filter(Boolean); try { return decodeURIComponent(p.slice(-2).join("/")); } catch { return p.slice(-2).join("/"); } };
    menu.replaceChildren(...list.map((o) => {
      const b = make("button", "", o.kind !== "video" ? name(o) : o.url === list.at(-1).url ? "Let Wormhole search the page" : "Let Wormhole search the player");
      b.title = o.url;
      b.onclick = (e) => { if (e.isTrusted) next(o); };
      return b;
    }));
    place();
    linger(PATIENT);
  }

  const names = new Intl.DisplayNames(undefined, { type: "language", fallback: "code" });
  function language(l) {
    let name = l.name;
    if (!name) try { name = names.of(l.id.replace(/^auto:/, "")); } catch { /* Not a real language code. */ }
    return `${(name || l.id).replace(" (Original)", "")}${l.automatic ? " (automatic)" : ""}`;
  }
  const size = (n) => (!n ? "" : n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(n / 1e6))} MB`);

  /** One line to tick, with something small at its end. */
  function line(type, group, value, checked, text, end = "") {
    const input = Object.assign(document.createElement("input"), { type, name: group, value, checked });
    return make("label", "", input, make("span", "", text), make("small", "", end));
  }
  function group(title, lines) {
    return make("fieldset", "", make("legend", "", title), make("div", "list", ...lines));
  }

  /** Shows the qualities and subtitles of one video. */
  async function options(offer) {
    clearTimeout(timer);
    menu.replaceChildren();
    if (offer.kind === "file") return finish("There is only one quality", false);
    say("Reading the video");
    place();
    const mine = turn;
    const reply = await ask({ type: "options", offer });
    if (mine !== turn) return;
    const m = reply?.menu;
    if (!m) return finish(reply?.error ?? "Wormhole gave no answer", true);
    if (m.entries?.length) return several(offer, m);
    // The app marks what the settings would choose.
    const usual = m.max_height ? m.qualities.find((q) => q.height <= m.max_height) ?? m.qualities.at(-1) : m.qualities[0];
    const sizes = m.qualities.map((q) => line("radio", "quality", q.height, q === usual, `${q.name}p`, size(q.size)));
    if (!sizes.length) sizes.push(line("radio", "quality", "", true, "Best available"));
    sizes.push(line("radio", "quality", "sound", false, "Sound only", size(m.sound_size)));
    // Remembered languages first, then those of the browser, then the spoken one, then the rest.
    const rank = (l) => {
      const mine = navigator.languages.findIndex((n) => n.split("-")[0] === l.id.split("-")[0]);
      return m.chosen.includes(l.id) ? 0 : mine >= 0 ? 1 + mine : l.automatic ? 50 : 99;
    };
    const texts = [...m.subtitles].sort((a, b) => rank(a) - rank(b) || language(a).localeCompare(language(b)))
      .map((l) => line("checkbox", "subtitles", l.id, m.chosen.includes(l.id), language(l)));
    const form = make("form", "", group("Quality", sizes), ...(texts.length ? [group("Subtitles", texts)] : []), make("button", "start", "Download"));
    form.onsubmit = (e) => {
      e.preventDefault();
      if (!e.isTrusted) return;
      const data = new FormData(form), quality = data.get("quality"), subtitles = data.getAll("subtitles");
      const same = subtitles.length === m.chosen.length && subtitles.every((l) => m.chosen.includes(l));
      grab(offer, {
        audio_only: quality === "sound",
        max_height: Number(quality) || null,
        subtitles: same ? null : subtitles, // Only a changed choice is remembered for later videos.
      });
    };
    menu.replaceChildren(form);
    say("Choose what to download");
    place();
    linger(PATIENT);
  }

  /** Lists the videos of a playlist or album. */
  function several(offer, m) {
    const time = (s) => (s == null ? "" : `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`);
    const lines = m.entries.map((e, i) => line("checkbox", "entries", i, true, e.title, time(e.seconds)));
    const sound = line("checkbox", "sound", "1", false, "Sound only");
    const start = make("button", "start", "");
    const title = m.more ? `The first ${m.entries.length} videos` : `${m.entries.length} videos`;
    const form = make("form", "", group(title, lines), sound, start);
    const count = () => {
      const n = new FormData(form).getAll("entries").length;
      start.textContent = n ? `Download ${n}` : "Choose at least one";
      start.disabled = !n;
    };
    form.onchange = count;
    form.onsubmit = (e) => {
      e.preventDefault();
      if (!e.isTrusted) return;
      const data = new FormData(form);
      grab(offer, { audio_only: data.has("sound"), max_height: null, subtitles: null }, data.getAll("entries").map(Number));
    };
    count();
    menu.replaceChildren(form);
    say("Choose what to download");
    place();
    linger(PATIENT);
  }

  async function grab(offer, pick = null, entries = null) {
    clearTimeout(timer);
    menu.replaceChildren();
    say("Sending to Wormhole");
    place();
    const mine = turn;
    const reply = await ask({ type: "grab", offer, pick, entries });
    if (mine !== turn) return;
    finish(reply?.ok ? "Sent to Wormhole" : `Could not send: ${reply?.error ?? "no reply"}`, !reply?.ok);
  }

  function finish(text, bad) {
    say(text);
    place();
    linger(bad ? 8000 : LINGER);
  }

  // --- When to show it ---

  /** Muted videos that repeat are mostly decoration; those get the button only under the pointer. */
  const started = (v) => { if (v instanceof HTMLMediaElement && !v.paused && !(v.muted && v.loop) && !busy) show(v); };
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
    encrypted: (e) => { encrypted.add(e.target); ask({ type: "protected" }); },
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
  for (const v of document.querySelectorAll("video, audio")) started(v);
})();
