import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const runtime = readFileSync(process.argv[2], "utf8");

function load(hash, expected, scroll = [], metadata = {}) {
  const scrolled = [];
  const elements = [];
  class Element {
    nodeType = 1;
    style = {};
    classList = { add() {}, remove() {}, toggle() {} };
    constructor(tag, attrs = {}, parentElement = null) {
      this.tagName = tag.toUpperCase();
      this.attrs = attrs;
      this.parentElement = parentElement;
    }
    getAttribute(key) { return this.attrs[key] ?? null; }
    setAttribute(key, value) { this.attrs[key] = String(value); }
    toggleAttribute(key, on) {
      if (on) this.attrs[key] = "";
      else delete this.attrs[key];
    }
    closest(selector) { return selector === "[data-show]" ? this : null; }
    querySelectorAll(selector) {
      const attr = /^\[([\w-]+)\]$/.exec(selector);
      return attr ? elements.filter(el => attr[1] in el.attrs) : [];
    }
    addEventListener(type, fn) { this[type] = fn; }
    scrollIntoView() {
      for (let el = this; el; el = el.parentElement) assert(!("hidden" in el.attrs));
      scrolled.push(this.attrs.id);
    }
    append() {}
    replaceChildren() {}
  }

  const main = new Element("main");
  const buttons = ["view:b topic:2", "topic:1", "detail:a", "detail:b", "tab:y"]
    .map(keys => new Element("button", { "data-show": keys }, main));
  const panel = (key, parent = main) => new Element("section", { "data-panel": key }, parent);
  const anchor = (id, parent = main) => new Element("h2", { id }, parent);
  const first = panel("topic:1");
  const second = panel("topic:2");
  const nested = panel("detail:b", first);
  elements.push(...buttons, panel("view:a"), panel("view:b"), first, second,
    panel("detail:a", first), nested, panel("tab:x", nested), panel("tab:y", nested),
    anchor("deep link", nested),
    anchor("outside"), anchor("inside-1", first), anchor("inside-2", second));

  const body = new Element("body");
  const stamp = new Element("script");
  stamp.textContent = JSON.stringify(metadata);
  const document = {
    body, documentElement: body,
    getElementById: id => id === "lf-page" ? stamp : elements.find(el => el.attrs.id === id),
    querySelectorAll: selector => main.querySelectorAll(selector),
    querySelector: selector => selector === "main.lf-page" ? main : null,
    createElement: tag => new Element(tag),
    addEventListener() {},
  };
  const window = {
    location: new URL(hash, "https://example.org/page"),
    history: { replaceState(_state, _title, url) { window.location = new URL(url, window.location); } },
    webkit: { messageHandlers: { loopflow: { postMessage() {} } } },
    addEventListener(type, fn) { this[type] = fn; },
  };
  runInNewContext(runtime, {
    document, window, Node: { ELEMENT_NODE: 1 },
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame() {},
  });

  function check(fragment, selected, scroll = []) {
    const open = main.querySelectorAll("[data-panel]").filter(el => !("hidden" in el.attrs));
    assert.equal(open.map(el => el.attrs["data-panel"]).join(" "), selected, fragment);
    assert.equal(window.location.hash, fragment);
    assert.deepEqual(scrolled.splice(0), scroll);
  }
  check(hash, expected, scroll);
  return {
    click(keys, fragment, selected) {
      const show = buttons.find(button => button.attrs["data-show"] === keys);
      show.click({ target: show, preventDefault() {} });
      check(fragment, selected);
    },
    go(fragment, selected, scroll) {
      window.location.hash = fragment;
      window.hashchange();
      check(fragment, selected, scroll);
    },
  };
}

const defaults = "view:a topic:1 detail:a tab:x";
const selected = "view:b topic:2 detail:a tab:x";
const page = load("", defaults);
page.click("view:b topic:2", "#view:b&topic:2", selected);
for (const hash of ["#outside", "#missing", "#%zz", "#lf-page", "#inside-2"]) {
  page.go(hash, selected);
}
page.go("#inside-1", "view:b topic:1 detail:a tab:x", ["inside-1"]);
page.go("#topic:2", "view:a topic:2 detail:a tab:x");
page.go("", defaults);
page.click("view:b topic:2", "#view:b&topic:2", selected);
page.go("#deep%20link", "view:b topic:1 detail:b tab:x", ["deep link"]);

load("#topic:2&view:b", selected);
load("#outside", defaults);
load("#inside-1", defaults);
load("#inside-2", "view:a topic:2 detail:a tab:x", ["inside-2"]);

const nested = load("", defaults);
nested.click("detail:b", "#detail:b", "view:a topic:1 detail:b tab:x");
nested.click("tab:y", "#detail:b&tab:y", "view:a topic:1 detail:b tab:y");
nested.click("detail:a", "", "view:a topic:1 detail:a tab:y");
nested.click("detail:b", "#detail:b&tab:y", "view:a topic:1 detail:b tab:y");
nested.click("view:b topic:2", "#view:b&topic:2", "view:b topic:2 detail:b tab:y");
nested.go("#outside", "view:b topic:2 detail:b tab:y");
nested.click("topic:1", "#view:b&detail:b&tab:y", "view:b topic:1 detail:b tab:y");

const retained = load("", defaults, [], { retained: { unkept: {} } });
retained.click("view:b topic:2", "#view:b&topic:2", selected);
retained.go("#inside-1", "view:b topic:1 detail:a tab:x", ["inside-1"]);
