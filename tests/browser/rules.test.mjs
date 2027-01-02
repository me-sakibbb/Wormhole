// Checks the extension's rules without a browser: node --test tests/browser/rules.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
// The extension has no package.json that would mark its files as modules.
const source = readFileSync(new URL("../../extension/rules.js", import.meta.url));
const { cookieHeader, formBody, isPrivate, listed, mediaOf, offers, refererFor, remember, tallest } = await import(`data:text/javascript;base64,${source.toString("base64")}`);

const reply = (url, type, headers = {}, status = 200) => mediaOf({ url, type, status, headers: Object.entries(headers).map(([name, value]) => ({ name, value })) });
const kind = (...a) => reply(...a)?.kind ?? null;

test("playlists are recognised by type, name and query", () => {
  assert.equal(kind("https://a.test/x/Master.M3U8?t=1", "xmlhttprequest"), "stream");
  assert.equal(kind("https://a.test/hls/playlist.m3u8/abc", "xmlhttprequest", { "Content-Type": "text/plain" }), "stream");
  assert.equal(kind("https://a.test/get?id=4", "xmlhttprequest", { "Content-Type": "application/vnd.apple.mpegurl; charset=utf-8" }), "stream");
  assert.equal(kind("https://a.test/get?file=film%2Emanifest.mpd", "xmlhttprequest", { "Content-Type": "application/octet-stream" }), "stream");
  assert.equal(kind("https://a.test/x.mpd", "xmlhttprequest", { "Content-Type": "application/xml" }), "stream");
  // A counter that only mentions the video.
  assert.equal(kind("https://a.test/ping?u=https://b.test/x.m3u8", "xmlhttprequest", { "Content-Type": "image/gif" }), null);
  assert.equal(kind("https://a.test/x.m3u8", "xmlhttprequest", { "Content-Type": "text/html" }), null);
});

test("whole files are told from parts and chimes", () => {
  assert.equal(kind("https://a.test/v", "media", { "Content-Type": "video/mp4" }), "file");
  assert.equal(kind("https://a.test/v", "media", { "Content-Type": "application/octet-stream" }), "file");
  assert.equal(kind("https://a.test/v.mp4", "media", {}, 304), "file");
  assert.equal(kind("https://a.test/seg1.ts", "xmlhttprequest", { "Content-Type": "video/mp2t", "Content-Length": "5000000" }), null);
  assert.equal(kind("https://a.test/seg1.m4s", "media", { "Content-Type": "video/mp4" }), null);
  assert.equal(kind("https://a.test/a.mp4", "xmlhttprequest", { "Content-Type": "video/mp4", "Content-Length": "300000" }), null);
  const whole = reply("https://a.test/a.mp4", "xmlhttprequest", { "Content-Type": "video/mp4", "Content-Range": "bytes 0-99/50000000" }, 206);
  assert.deepEqual([whole.kind, whole.size, whole.player], ["file", 50_000_000, false]);
  assert.equal(kind("https://a.test/ding.mp3", "media", { "Content-Type": "audio/mpeg", "Content-Length": "9000" }), null);
  assert.equal(reply("https://a.test/song.mp3", "media", { "Content-Type": "audio/mpeg", "Content-Length": "9000000" }).sound, true);
  assert.equal(kind("https://a.test/dl?id=1", "xmlhttprequest", { "Content-Type": "application/octet-stream", "Content-Disposition": 'attachment; filename="talk.mp4"', "Content-Length": "9000000" }), "file");
  assert.equal(kind("https://a.test/data.json", "xmlhttprequest", { "Content-Type": "application/json", "Content-Length": "9000000" }), null);
});

const file = (url, more = {}) => ({ url, kind: "file", player: true, frame: 0, ...more });
const stream = (url, more = {}) => ({ url, kind: "stream", player: false, frame: 0, ...more });

test("the newest finds are kept, and playlists longest", () => {
  let list = [stream("https://a.test/main.m3u8")];
  for (let i = 0; i < 80; i++) list = remember(list, file(`https://a.test/${i}.mp4`));
  assert.equal(list.length, 50);
  assert.equal(list[0].url, "https://a.test/main.m3u8");
  assert.equal(list.at(-1).url, "https://a.test/79.mp4");
  const live = stream("https://a.test/live.m3u8?x=1&_HLS_msn=5");
  assert.equal(remember([stream("https://a.test/live.m3u8?x=1")], live).length, 1);
  for (let i = 0; i < 9; i++) list = remember(list, stream(`https://a.test/#${i}`, { text: "#EXTM3U" }));
  assert.equal(list.filter((v) => v.text).length, 4);
});

test("parts and earlier videos are not listed", () => {
  const parts = [1, 2, 3, 4, 5].map((i) => file(`https://a.test/v/${i}.mp4`, { player: false }));
  assert.equal(listed(parts).length, 0);
  assert.equal(listed(parts.slice(0, 2)).length, 2, "picture and sound of a player");
  assert.deepEqual(listed([...parts.slice(0, 2), stream("s")]).map((v) => v.url), ["s"]);
  assert.deepEqual(listed([stream("old", { old: true }), stream("new")]).map((v) => v.url), ["new"]);
  assert.equal(listed([stream("old", { old: true })]).length, 1);
});

test("the button offers the best guess first", () => {
  const o = (more) => offers({ videos: [], frame: 0, src: "", page: "https://a.test/p", top: "https://a.test/p", sure: false, ...more }).map((x) => `${x.kind} ${x.url}`);
  assert.deepEqual(o({ sure: true }), ["video https://a.test/p"]);
  assert.deepEqual(o({ src: "https://a.test/v.mp4" }), ["file https://a.test/v.mp4"]);
  assert.deepEqual(o({ src: "blob:x", videos: [file("f"), stream("s", { frame: 3 })] }), ["stream s", "video https://a.test/p"]);
  assert.deepEqual(o({ src: "blob:x", videos: [file("f")] }), ["file f", "video https://a.test/p"]);
  assert.deepEqual(o({ page: "https://player.test/1" }), ["video https://player.test/1", "video https://a.test/p"]);
});

test("referers and cookies go out as the browser would send them", () => {
  assert.equal(refererFor("https://a.test/f", "https://a.test/p?x=1#y"), "https://a.test/p?x=1");
  assert.equal(refererFor("https://b.test/f", "https://a.test/p?x=1"), "https://a.test/");
  assert.equal(refererFor("http://a.test/f", "https://a.test/p"), null);
  assert.equal(refererFor("https://a.test/f", "about:blank"), null);
  const c = (name, path, topLevelSite) => ({ name, value: "1", path, ...(topLevelSite && { partitionKey: { topLevelSite } }) });
  const all = [c("a", "/"), c("b", "/deep"), c("mine", "/", "https://a.test"), c("other", "/", "https://b.test")];
  assert.equal(cookieHeader(all, "https://a.test"), "b=1; a=1; mine=1");
  assert.equal(cookieHeader(all, undefined), "b=1; a=1");
});

test("addresses in the home network are recognised", () => {
  for (const u of ["http://localhost/", "http://192.168.1.1/", "http://10.0.0.1/", "http://172.20.0.1/", "http://127.0.0.1:80/", "http://router/", "http://nas.local/", "http://[::1]/", "http://169.254.1.1/"]) assert.ok(isPrivate(u), u);
  for (const u of ["https://a.test/", "http://172.40.0.1/", "http://8.8.8.8/", "https://10.example.com/"]) assert.ok(!isPrivate(u), u);
});

test("forms are repeated only if everything about them is known", () => {
  const type = "application/x-www-form-urlencoded";
  assert.deepEqual(formBody({ formData: { a: ["1", "ü&"], b: [""] } }, type), { type, data: "a=1&a=%C3%BC%26&b=" });
  assert.deepEqual(formBody({ raw: [{ bytes: new Uint8Array([123, 255]).buffer }] }, "application/json"), { type: "application/json", data: "{ÿ" });
  assert.equal(formBody({ formData: { a: ["1"] } }, "multipart/form-data; boundary=x"), null);
  assert.equal(formBody({ raw: [{ file: "C:/a" }] }, type), null);
  assert.equal(formBody({ error: "x" }, type), null);
  assert.equal(formBody({ raw: [{ bytes: new ArrayBuffer(600_000) }] }, type), null);
});

test("the tallest picture is read from both kinds of playlist", () => {
  assert.equal(tallest("#EXT-X-STREAM-INF:RESOLUTION=640x360\na\n#EXT-X-STREAM-INF:RESOLUTION=1080x1920\nb"), 1080);
  assert.equal(tallest('<Representation id="1" width="1280" height="720"/>'), 720);
  assert.equal(tallest("#EXTM3U"), null);
});
