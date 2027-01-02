/**
 * Notices video playlists that a page loads in ways the browser does not show to extensions, for
 * example from memory or under an address without a telling name. Runs as part of the page, so it
 * must never break it: every wrapper hands on exactly what the original gives. Only the address of
 * a playlist leaves this script, or its text if it has no address of its own.
 */
(() => {
  const MOST = 500_000; // Characters of a playlist.
  const { apply } = Reflect;
  const { dispatchEvent, CustomEvent, TextDecoder, Uint8Array, ArrayBuffer, Blob, URL, Proxy } = window;
  const stringify = JSON.stringify, decode = TextDecoder.prototype.decode, slice = Blob.prototype.slice, readText = Blob.prototype.text;
  const then = Promise.prototype.then, listen = EventTarget.prototype.addEventListener;
  const getter = (proto, name) => Object.getOwnPropertyDescriptor(proto, name)?.get;
  let left = 40; // A page cannot use this to flood the extension.

  const isPlaylist = (start) => /^\uFEFF?\s*#EXTM3U/.test(start) || /^\uFEFF?\s*<(\?xml[^>]*>\s*(<!--[^]*?-->\s*)*<)?MPD[\s>]/.test(start);
  function tell(url, text) {
    if (left <= 0) return;
    left--;
    const web = /^https?:/.test(url ?? "");
    if (!web && text.length > MOST) return;
    apply(dispatchEvent, window, [new CustomEvent("wormhole-playlist", { detail: stringify(web ? { url } : { text }) })]);
  }
  /** `value` is whatever the page is about to read. */
  function look(url, value) {
    try {
      if (typeof value === "string") {
        if (isPlaylist(value.slice(0, 1000))) tell(url, value);
      } else if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) {
        const bytes = value instanceof ArrayBuffer ? new Uint8Array(value) : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
        const text = (n) => apply(decode, new TextDecoder(), [bytes.subarray(0, n)]);
        if ((bytes[0] === 35 || bytes[0] === 60 || bytes[0] === 0xef) && isPlaylist(text(1000))) tell(url, text(4 * MOST));
      } else if (value instanceof Blob && value.size < 4 * MOST && !/^(image|video|audio|font)\/(?!.*mpegurl)/.test(value.type)) {
        const read = (n) => apply(readText, apply(slice, value, [0, n]), []);
        apply(then, read(1000), [(start) => { if (isPlaylist(start)) return apply(then, read(4 * MOST), [(all) => tell(url, all)]); }, () => {}]);
      }
    } catch { /* The page comes first. */ }
  }
  /** A proxy looks like the original to the page, its name and source text included. */
  const wrap = (owner, name, handler) => {
    const original = owner?.[name];
    if (typeof original === "function") try { owner[name] = new Proxy(original, { apply: handler }); } catch { /* Frozen by the page. */ }
  };

  const address = getter(Response.prototype, "url");
  for (const name of ["text", "arrayBuffer", "blob"]) {
    wrap(Response.prototype, name, (original, self, args) => {
      const result = apply(original, self, args);
      try { apply(then, result, [(value) => look(apply(address, self, []), value), () => {}]); } catch { /* Not a promise. */ }
      return result;
    });
  }

  const X = XMLHttpRequest.prototype;
  const [kind, body, from] = ["responseType", "response", "responseURL"].map((n) => getter(X, n));
  const loaded = (e) => {
    const x = e.target;
    try { if (["", "text", "arraybuffer", "blob"].includes(apply(kind, x, []))) look(apply(from, x, []), apply(body, x, [])); } catch { /* The page comes first. */ }
  };
  wrap(X, "send", (original, self, args) => {
    try { apply(listen, self, ["load", loaded, { once: true }]); } catch { /* Not a request. */ }
    return apply(original, self, args);
  });

  wrap(URL, "createObjectURL", (original, self, args) => {
    if (args[0] instanceof Blob) look(null, args[0]);
    return apply(original, self, args);
  });
})();
