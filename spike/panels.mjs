// Spike: can runtime.js start under node with a small hand-rolled DOM?
import fs from 'node:fs';
import assert from 'node:assert/strict';
const src = fs.readFileSync(process.argv[2], 'utf8');
const touched = new Set();
class El {
  constructor(tag, attrs = {}, children = []) {
    this.tagName = tag.toUpperCase(); this.nodeType = 1; this.attrs = { ...attrs };
    this.children = []; this.parentElement = null; this.listeners = {}; this.style = {}; this.dataset = {};
    this.textContent = ''; this.scrolled = 0;
    this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
    for (const c of children) this.append(c);
  }
  get id() { return this.attrs.id || ''; }
  append(...cs) { for (const c of cs) if (c instanceof El) { c.parentElement = this; this.children.push(c); } }
  appendChild(c) { this.append(c); return c; }
  prepend(...cs) { this.append(...cs); }
  replaceChildren() {} remove() {} focus() {}
  getAttribute(k) { return k in this.attrs ? this.attrs[k] : null; }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  removeAttribute(k) { delete this.attrs[k]; }
  hasAttribute(k) { return k in this.attrs; }
  toggleAttribute(k, on) { if (on) this.attrs[k] = ''; else delete this.attrs[k]; }
  addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); }
  removeEventListener() {}
  contains(o) { for (let e = o; e; e = e.parentElement) if (e === this) return true; return false; }
  closest(sel) { touched.add('closest ' + sel); const m = /^\[([\w-]+)\]$/.exec(sel);
    for (let e = this; e; e = e.parentElement) if (m && e.hasAttribute(m[1])) return e; return null; }
  matches() { return false; }
  all() { return this.children.flatMap((c) => [c, ...c.all()]); }
  querySelectorAll(sel) { touched.add('qsa ' + sel); const m = /^\[([\w-]+)\]$/.exec(sel);
    return m ? this.all().filter((e) => e.hasAttribute(m[1])) : []; }
  querySelector(sel) { touched.add('qs ' + sel); return sel === 'main.lf-page' ? main : null; }
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
  scrollIntoView() { this.scrolled++; }
}
const p = (key, kids = []) => new El('section', { 'data-panel': key }, kids);
const anchor = (id) => new El('h2', { id });
const showB = new El('button', { 'data-show': 'view:b topic:2' });
const main = new El('main', {}, [showB, anchor('outside'),
  p('view:a'), p('view:b'), p('topic:1', [anchor('inside-1')]), p('topic:2', [anchor('inside-2')])]);
const body = new El('body', {}, [main]);
const stamp = new El('script', { id: 'lf-page' }); stamp.textContent = '{}';
const winListeners = {};
const location = { hash: process.argv[3] || '', href: 'about:blank' };
const window = {
  location, history: { replaceState(_s, _t, url) { location.hash = url.includes('#') ? url.slice(url.indexOf('#')) : ''; } },
  webkit: { messageHandlers: { loopflow: { postMessage: () => null } } },
  addEventListener(ev, fn) { (winListeners[ev] ||= []).push(fn); }, removeEventListener() {},
  getSelection: () => ({ rangeCount: 0, isCollapsed: true }), matchMedia: () => ({ matches: false, addEventListener() {} }),
  innerWidth: 1000, innerHeight: 800, scrollX: 0, scrollY: 0,
};
const document = {
  body, documentElement: body, head: new El('head'),
  getElementById: (id) => (id === 'lf-page' ? stamp : body.all().find((e) => e.id === id) || null),
  querySelector: (sel) => body.querySelector(sel), querySelectorAll: (sel) => body.querySelectorAll(sel),
  createElement: (t) => new El(t), createDocumentFragment: () => new El('fragment'),
  createElementNS: (_n, t) => new El(t),
  addEventListener(ev, fn) { (winListeners['doc:' + ev] ||= []).push(fn); }, removeEventListener() {},
};
Object.assign(globalThis, { window, document, Node: { ELEMENT_NODE: 1 }, location,
  ResizeObserver: class { observe() {} disconnect() {} }, MutationObserver: class { observe() {} disconnect() {} },
  requestAnimationFrame: () => 0, localStorage: { getItem: () => null, setItem() {} }, CSS: { escape: (s) => s } });
(0, eval)(src);
const open = () => [...main.all()].filter((e) => e.hasAttribute('data-panel') && !e.hasAttribute('hidden')).map((e) => e.attrs['data-panel']).join(' ');
const go = (hash) => { location.hash = hash; for (const fn of winListeners.hashchange) fn(); return open(); };
console.log('initial', open());
showB.listeners.click[0]({ target: showB, preventDefault() {} });
console.log('click', open(), location.hash);
console.log('#outside', go('#outside'));
console.log('#inside-1', go('#inside-1'));
console.log('#topic:2', go('#topic:2'));
console.log('empty', go(''));
console.log([...touched].join('\n'));
console.log('--- more');
showB.listeners.click[0]({ target: showB, preventDefault() {} });
const s = (id) => body.all().find((e) => e.id === id).scrolled;
console.log('#inside-2 (open)', go('#inside-2'), 'scrolled', s('inside-2'));
console.log('#inside-1 (hidden)', go('#inside-1'), 'scrolled', s('inside-1'), location.hash);
console.log('#missing', go('#missing'));
console.log('#%zz', go('#%zz'));
console.log('#lf-page', go('#lf-page'));
console.log('#topic:2', go('#topic:2'));
console.log('#view:b', go('#view:b'));
console.log('empty', go(''));
