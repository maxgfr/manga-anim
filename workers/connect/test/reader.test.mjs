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

async function reader(pages = 4) {
  const nodes = new Map();
  const server = {
    pages: Array.from({ length: pages }, (_, i) => ({ page: `${i}.png`, width: 10, height: 10, panels: [], texts: [{ id: `${i}_t0`, bbox: [0, 0, 1, 1], text: `text ${i}`, speaker: null, essential: true }] })),
    puts: [],
    held: [],
    hold: () => false,
    refuse: null,
  };
  const fetch = async (url, { method = "GET", body } = {}) => {
    if (url === "/api/project") return { json: async () => ({ title: "T", name: "t", direction: "ltr", pages: server.pages.map((_, i) => ({ file: `${i}.png`, chapter: 1, page: i + 1 })) }) };
    const page = Number(url.split("/").at(-1));
    if (method === "PUT") server.puts.push({ page, sent: JSON.parse(body) });
    if (server.hold(method, page)) await new Promise((release) => server.held.push(release));
    if (method === "PUT") {
      if (server.refuse instanceof Error) throw server.refuse;
      if (server.refuse) return { ok: false, status: 500, text: async () => server.refuse };
      server.pages[page] = JSON.parse(body);
      return { ok: true, status: 204 };
    }
    const answer = structuredClone(server.pages[page]);
    return { ok: true, json: async () => answer };
  };
  const $ = (id) => {
    if (!nodes.has(id)) nodes.set(id, new Node("div"));
    return nodes.get(id);
  };
  const document = { getElementById: $, createElement: (tag) => new Node(tag), createElementNS: (_, tag) => new Node(tag), querySelectorAll: () => [], addEventListener() {}, body: new Node("body"), activeElement: { tagName: "BODY" } };
  class Audio { pause() {} play() { queueMicrotask(() => this.onended()); return Promise.resolve(); } }
  vm.runInNewContext(SCRIPT, { document, window: { addEventListener() {} }, Image: class extends Node {}, Audio, fetch, history: { replaceState() {} }, location: { hash: "" }, setTimeout, console });
  await settle();
  const box = () => $("list").children[0]?.querySelector("textarea");
  return {
    $, server, box,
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
