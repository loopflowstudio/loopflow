import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const runtime = readFileSync(process.argv[2], "utf8");

class Element {
  children = [];
  classList = new Set();
  attrs = {};
  constructor() {
    this.classList.toggle = (key, on = !this.classList.has(key)) => {
      if (on) this.classList.add(key);
      else this.classList.delete(key);
      return on;
    };
  }
  setAttribute(key, value) { this.attrs[key] = value; }
  getAttribute(key) { return this.attrs[key] ?? null; }
  addEventListener(type, fn) { this[type] = fn; }
  append(...children) {
    this.children.push(...children);
    for (const child of children) child.parentElement = this;
  }
  replaceWith(node) { this.replacement = node; }
  replaceChildren(...children) { this.children = children; }
  querySelectorAll() { return []; }
}

function load(retained, desktop) {
  const body = new Element();
  const main = new Element();
  const block = new Element();
  block.attrs["data-path"] = "main.rs";
  const row = new Element();
  row.attrs["data-line"] = "1";
  const gutter = new Element();
  gutter.querySelector = () => null;
  gutter.insertBefore = button => gutter.append(button);
  row.querySelector = () => gutter;
  block.querySelectorAll = () => [row];
  const toggle = new Element();
  toggle.closest = () => block;
  const missing = Object.assign(new Element(), { alt: "Before", dataset: { lfSrc: "gone.png" } });
  const unknown = Object.assign(new Element(), { dataset: { lfSrc: "other.png" } });
  const kept = { src: "data:image/png;base64,AAAA" };
  const controls = {
    "[data-choice] button": new Element(),
    "[data-multiselect] button": new Element(),
    "[data-question] textarea": new Element(),
    "[data-question] input": new Element(),
    "[data-lf]": new Element(),
  };
  const svg = new Element();
  const stage = new Element();
  const node = new Element();
  node.attrs["data-lf-node"] = "work";
  stage.querySelectorAll = () => [node];
  stage.querySelector = selector => selector === ".lf-map-wires" ? svg : node;
  stage.getBoundingClientRect = node.getBoundingClientRect = () =>
    ({ left: 0, top: 0, width: 100, height: 80 });
  const map = new Element();
  const port = { node: "work", index: 0, count: 1 };
  map.attrs["data-lf-edges"] = JSON.stringify([
    { start: { ...port, side: "left" }, end: { ...port, side: "right" } },
  ]);
  map.querySelector = () => stage;
  const matches = {
    ".lf-map[data-lf-edges]": [map],
    "[data-notes-toggle]": [toggle],
    ".lf-codeblock[data-path]": [block],
    "img[data-lf-src]": [missing, unknown],
    "img": [missing, unknown, kept],
  };
  main.querySelectorAll = selector => selector.split(/,\s*/).flatMap(key =>
    matches[key] ?? (controls[key] ? [controls[key]] : []));
  const stamp = {
    images: [{ src: "gone.png" }],
    retained: retained ? { unkept: { "gone.png": "Its file was gone when this page was kept." } } : undefined,
  };
  const document = new Element();
  Object.assign(document, {
    body, documentElement: body, fonts: { ready: Promise.resolve() },
    getElementById: () => ({ textContent: JSON.stringify(stamp) }),
    querySelector: () => main,
    querySelectorAll: main.querySelectorAll,
    createElement: () => new Element(),
    createElementNS: () => new Element(),
    createDocumentFragment: () => new Element(),
  });
  const calls = [];
  const window = {
    addEventListener(type, fn) { this[type] = fn; },
    location: new URL("file:///qa.html"),
    localStorage: { getItem() { calls.push("storage"); } },
    webkit: desktop ? { messageHandlers: { loopflow: {
      postMessage(message) { calls.push(message.type); },
    } } } : undefined,
  };
  runInNewContext(runtime, {
    document, window,
    ResizeObserver: class { observe() {} },
    requestAnimationFrame(fn) { fn(); },
  });
  return { document, main, body, toggle, block, gutter, svg, missing, unknown, kept, controls, window, calls };
}

for (const desktop of [false, true]) {
  const page = load(true, desktop);
  assert(page.body.classList.has("lf-retained"));
  assert.deepEqual(page.calls, []);
  assert.equal(page.window.__lfDesktopApplyState, undefined);
  assert.deepEqual(page.body.children, []); // No dock, sidebar or review tools.
  assert.equal(page.document.keydown, undefined);
  assert.equal(page.document.mouseup, undefined);
  assert.equal(page.main.pointerdown, undefined);
  assert.equal(page.block.click, undefined);
  assert.deepEqual(page.gutter.children, []);
  for (const [selector, control] of Object.entries(page.controls)) {
    assert.equal(control.disabled, true, selector);
    assert.equal(control.attrs["aria-disabled"], "true", selector);
    assert.equal(control.click ?? control.input, undefined);
  }
  assert.equal(page.kept.src, "data:image/png;base64,AAAA");
  assert.equal(page.missing.src, undefined);
  assert.equal(page.missing.replacement.className, "lf-image-error");
  assert.equal(page.missing.replacement.textContent, "Before: Its file was gone when this page was kept.");
  assert.equal(page.unknown.replacement.textContent, "other.png: It was not kept with this page.");
  assert.equal(page.svg.children[0].children[0].attrs.d, "M0,40 L100,40");
  page.toggle.click();
  assert(page.block.classList.has("lf-notes-hidden"));
  page.toggle.click();
  assert(!page.block.classList.has("lf-notes-hidden"));
}

const live = load(false, false);
assert(live.body.children.some(el => el.className === "lf-dock"));
assert(live.body.children.some(el => el.className === "lf-review-tools"));
assert.equal(typeof live.document.keydown, "function");
assert.equal(live.gutter.children[0].className, "lf-gutter-plus");
assert.equal(typeof live.controls["[data-lf]"].click, "function");
assert.deepEqual(live.calls, ["storage"]);
assert.equal(live.missing.src, "gone.png");
live.missing.error();
assert.equal(live.missing.parentElement.replacement.textContent, "Before unavailable. Rebuild with lf page build.");
