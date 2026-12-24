// The script of src/reader/index.html on a page reduced to what it touches, with a server whose
// answers the test holds back or refuses: slow and failed requests are what loses corrections.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const HTML = readFileSync(new URL("../../../src/reader/index.html", import.meta.url), "utf8");
const SCRIPT = /<script>([\s\S]*)<\/script>/.exec(HTML)[1];

class Node {
  constructor(tag) {
    Object.assign(this, { tag, children: [], dataset: {}, style: {}, value: "", textContent: "", disabled: false });
    this.classList = { toggle() {} };
  }
  append(...nodes) { this.children.push(...nodes); }
  prepend(...nodes) { this.children.unshift(...nodes); }
  setAttribute() {}
  addEventListener() {}
  scrollIntoView() {}
  focus() { Node.focused = this; }
  set innerHTML(html) {
    this.html = html;
    this.children = [...html.matchAll(/<(input|textarea|button)([^>]*)>/g)].map(([, tag, attributes]) => {
      const node = new Node(tag);
      node.dataset.a = /data-a="(\w+)"/.exec(attributes)?.[1];
      return node;
    });
  }
  querySelectorAll(tag) { return this.children.filter((c) => c.tag === tag); }
  querySelector(tag) { return this.querySelectorAll(tag)[0]; }
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

/** `silent`: no line has a voice yet, so each one waits for a timer, kept in `timers`. */
async function reader(pages = 4, { silent = false } = {}) {
  const nodes = new Map();
  const timers = [];
  const on = {};
  const server = {
    pages: Array.from({ length: pages }, (_, i) => ({ page: `${i}.png`, width: 10, height: 10, panels: [], texts: [{ id: `${i}_t0`, bbox: [0, 0, 1, 1], text: `text ${i}`, speaker: null, essential: true }] })),
    puts: [],
    held: [],
    hold: () => false,
    refuse: null,
    etag: undefined,
    broken: null,
  };
  const etag = () => ({ get: () => server.etag });
  const fetch = async (url, { method = "GET", body, headers = {} } = {}) => {
    if (url === "/api/project") return { json: async () => ({ title: "T", name: "t", direction: "ltr", pages: server.pages.map((_, i) => ({ file: `${i}.png`, chapter: 1, page: i + 1 })) }) };
    const page = Number(url.split("/").at(-1));
    if (method === "PUT") server.puts.push({ page, sent: JSON.parse(body) });
    if (server.hold(method, page)) await new Promise((release) => server.held.push(release));
    if (method === "PUT") {
      if (server.refuse instanceof Error) throw server.refuse;
      if (server.refuse) return { ok: false, status: 500, text: async () => server.refuse };
      if (server.etag && headers["if-match"] && headers["if-match"] !== server.etag) return { ok: false, status: 412, headers: etag(), text: async () => "changed" };
      server.pages[page] = JSON.parse(body);
      if (server.etag) server.etag += "+";
      return { ok: true, status: 204, headers: etag() };
    }
    if (server.broken) return { ok: false, status: 500, text: async () => server.broken };
    const answer = structuredClone(server.pages[page]);
    return { ok: true, json: async () => answer, headers: etag() };
  };
  const $ = (id) => {
    if (!nodes.has(id)) nodes.set(id, new Node("div"));
    return nodes.get(id);
  };
  const document = { getElementById: $, createElement: (tag) => new Node(tag), createElementNS: (_, tag) => new Node(tag), querySelectorAll: () => [], addEventListener(type, handler) { on[type] = handler; }, body: new Node("body"), activeElement: { tagName: "BODY" } };
  class Audio { pause() {} play() { if (silent) return Promise.reject(new Error("no voice")); queueMicrotask(() => this.onended()); return Promise.resolve(); } }
  vm.runInNewContext(SCRIPT, { document, window: { addEventListener() {} }, Image: class extends Node {}, Audio, fetch, history: { replaceState() {} }, location: { hash: "" }, setTimeout: silent ? (f) => timers.push(f) : setTimeout, console });
  await settle();
  const box = () => $("list").children[0]?.querySelector("textarea");
  return {
    $, server, box, timers,
    /** Presses a key with a control of this kind focused. Returns whether the reader took it. */
    press: async (key, tagName = "BODY", modifiers = {}) => {
      let taken = false;
      document.activeElement = { tagName };
      on.keydown({ key, ...modifiers, preventDefault() { taken = true; } });
      await settle();
      return taken;
    },
    edit: (text) => { box().value = text; box().oninput(); },
    click: async (id) => { $(id).onclick(); await settle(); },
    release: async () => { server.held.splice(0).forEach((r) => r()); await settle(); },
  };
}

test("a late answer does not put a page's bubbles over another page", async () => {
  const r = await reader();
  r.server.hold = (method, page) => method === "GET" && page === 1;
  await r.click("next");
  assert.equal(r.box(), undefined, "the previous page can still be edited while the next one loads");
  await r.click("next");
  assert.equal(r.box().value, "text 2");
  await r.release();
  assert.equal(r.box().value, "text 2");
  r.edit("fixed");
  await r.click("save");
  assert.deepEqual(r.server.puts.map((p) => [p.page, p.sent.page, p.sent.texts[0].text]), [[2, "2.png", "fixed"]]);
});

for (const refuse of ["disk full", new Error("connection lost")]) {
  test(`a page whose edit is not saved stays on screen (${refuse})`, async () => {
    const r = await reader();
    r.edit("fixed");
    r.server.refuse = refuse;
    await r.click("next");
    assert.match(r.$("where").textContent, /^page 1\//);
    assert.equal(r.box().value, "fixed");
    assert.equal(r.$("save").disabled, false);
    assert.match(r.$("status").textContent, /not saved/);
    r.server.refuse = null;
    await r.click("next");
    assert.match(r.$("where").textContent, /^page 2\//);
    assert.equal(r.server.pages[0].texts[0].text, "fixed");
  });
}

test("an edit made while saving is saved too", async () => {
  const r = await reader();
  r.edit("one");
  r.server.hold = (method) => method === "PUT";
  await r.click("save");
  r.edit("two");
  r.server.hold = () => false;
  await r.release();
  assert.equal(r.server.pages[0].texts[0].text, "two");
  await r.click("next");
  assert.match(r.$("where").textContent, /^page 2\//);
});

test("playback goes from page to page, and stops at one it cannot leave", async () => {
  const r = await reader();
  await r.click("read");
  assert.match(r.$("where").textContent, /^page 4\//);
  const stuck = await reader();
  stuck.edit("fixed");
  stuck.server.refuse = "disk full";
  await stuck.click("read");
  await settle();
  assert.equal(stuck.server.puts.length, 1, "it plays the same page over and over");
});

test("a page changed elsewhere is only replaced when asked to", async () => {
  const r = await reader();
  r.server.etag = "v1";
  await r.click("next");
  r.edit("mine");
  // Another tab, or a command, saves the page meanwhile.
  r.server.pages[1].texts[0].text = "theirs";
  r.server.etag = "v2";
  for (let i = 0; i < 2; i++) {
    await r.click("next");
    assert.match(r.$("where").textContent, /^page 2\//);
    assert.match(r.$("status").textContent, /changed in another tab/);
    assert.equal(r.server.pages[1].texts[0].text, "theirs");
    assert.equal(r.box().value, "mine");
  }
  await r.click("save");
  assert.equal(r.server.pages[1].texts[0].text, "mine");
  r.edit("mine again");
  await r.click("next");
  assert.match(r.$("where").textContent, /^page 3\//, "its own version is taken for someone else's");
});

test("replacing the version one was told about does not replace a later one", async () => {
  const r = await reader();
  r.server.etag = "v1";
  await r.click("next");
  r.edit("mine");
  r.server.etag = "v2";
  await r.click("save");
  assert.match(r.$("status").textContent, /changed in another tab/);
  r.server.pages[1].texts[0].text = "theirs, later";
  r.server.etag = "v3";
  await r.click("save");
  assert.equal(r.server.pages[1].texts[0].text, "theirs, later");
  assert.match(r.$("status").textContent, /changed in another tab/);
  await r.click("save");
  assert.equal(r.server.pages[1].texts[0].text, "mine");
});

test("an analysis that cannot be read is not said to be missing", async () => {
  const r = await reader();
  r.server.broken = "invalid analysis: 0002.json: trailing comma at line 3";
  await r.click("next");
  assert.match(r.$("status").textContent, /trailing comma/);
  assert.doesNotMatch(r.$("status").textContent, /manga analyze/, "analyzing again would replace the corrections");
});

test("a playback stopped and started again plays once", async () => {
  const r = await reader(4, { silent: true });
  await r.click("read");
  const stopped = r.timers.splice(0);
  await r.click("read");
  await r.click("read");
  stopped.forEach((end) => end());
  await settle();
  assert.match(r.$("where").textContent, /^page 1\//, "the stopped playback turned the page");
});

test("the keyboard keeps its place and its keys", async () => {
  const r = await reader();
  r.server.pages[1].texts.push({ ...r.server.pages[1].texts[0], id: "1_t1", text: "second" });
  await r.click("next");
  const down = r.$("list").children[0].querySelectorAll("button").find((b) => b.dataset.a === "down");
  Node.focused = null;
  down.onclick();
  assert.equal(r.box().value, "second");
  assert.ok(Node.focused && Node.focused === r.$("list").children[1].querySelectorAll("button")[1], "the focus is lost when a bubble moves");
  assert.equal(await r.press(" ", "BUTTON"), false, "Space no longer presses the focused button");
  await r.press("ArrowRight", "BODY", { altKey: true });
  assert.match(r.$("where").textContent, /^page 2\//, "a browser shortcut turned the page");
  await r.press("ArrowRight");
  assert.match(r.$("where").textContent, /^page 3\//);
});

test("text from an analysis file is never markup, and every control has a name", async () => {
  const r = await reader();
  r.server.pages[1].texts[0].id = "<img src=x onerror=alert(1)>";
  await r.click("next");
  const html = r.$("list").children[0].html;
  assert.ok(!html.includes("<img"), html);
  for (const [control] of (HTML.split("<main>")[0] + html).matchAll(/<button[^>]*>[^<]*|<textarea[^>]*>|<input type="text"[^>]*>/g)) {
    assert.match(control, /aria-label="|>.*[a-z]/i, `${control} has no name`);
  }
});
