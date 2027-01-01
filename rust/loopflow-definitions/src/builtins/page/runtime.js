(function () {
  "use strict";

  const stampEl = document.getElementById("lf-page");
  if (!stampEl) return;
  let stamp;
  try {
    stamp = JSON.parse(stampEl.textContent || "{}");
  } catch (_) {
    return;
  }

  const mainEl =
    document.querySelector("main.lf-page") || document.querySelector("main") || document.body;

  const panels = new Map();
  const elementMarks = new Map();
  const zoom = wireImageZoom();
  const selectPanels = wirePanels(wireMaps());
  wireNoteToggles();

  function imageError(img, suffix) {
    return el("p", { cls: "lf-image-error", text: (img.alt || img.dataset.lfSrc) + suffix });
  }

  // A retained page never opens a reply channel or reads local captures.
  if (stamp.retained && typeof stamp.retained === "object") {
    document.documentElement.classList.add("lf-retained");
    for (const img of mainEl.querySelectorAll("img[data-lf-src]")) {
      const reason = stamp.retained.unkept?.[img.dataset.lfSrc];
      const message = typeof reason === "string" ? reason : "It was not kept with this page.";
      img.replaceWith(imageError(img, ": " + message));
    }
    showRetainedAnswers(stamp.retained.answers);
    for (const control of mainEl.querySelectorAll(
      "[data-choice] button, [data-multiselect] button, [data-question] textarea, [data-question] input, [data-lf]"
    )) {
      control.disabled = true;
      control.setAttribute("aria-disabled", "true");
    }
    return;
  }

  const pagePath = String(stamp.path || ".lf/scratch/page.html");
  const buildId = String(stamp.build_id || "0");
  const work = stamp.work || { kind: "repository" };
  const protocol =
    stamp.protocol && typeof stamp.protocol === "object" ? stamp.protocol : null;
  const protocolRevision = Number(protocol && protocol.revision);
  const protocolMinRevision = Number(protocol && protocol.min_revision);
  const storageKey = "lf-page:" + pagePath + ":" + buildId;
  const desktopHandler =
    window.webkit &&
    window.webkit.messageHandlers &&
    window.webkit.messageHandlers.loopflow;

  const captures = new Map();

  // WebKit pages may have a file: base or no base at all. Load each capture
  // once from its Workspace and use an origin-clean URL for canvas export.
  async function loadImages() {
    for (const img of mainEl.querySelectorAll("img[data-lf-src]")) {
      const src = img.dataset.lfSrc;
      if (!captures.has(src)) captures.set(src, []);
      captures.get(src).push(img);
      const layer = el("span", "lf-capture");
      img.replaceWith(layer);
      layer.append(img);
      img.draggable = false;
    }
    function unavailable(img) {
      img.parentElement.replaceWith(imageError(img, " unavailable. Rebuild with lf page build."));
    }
    for (const {src, mime} of stamp.images || []) {
      const images = captures.get(src);
      if (!images) continue;
      let url = src;
      if (desktopHandler) {
        try {
          const reply = await desktopHandler.postMessage({type: "image", src});
          if (!reply?.content_base64) throw new Error(reply?.error);
          const raw = atob(reply.content_base64);
          const bytes = new Uint8Array(raw.length);
          for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
          url = URL.createObjectURL(new Blob([bytes], {type: mime}));
        } catch (_) {
          images.forEach(unavailable);
          continue;
        }
      }
      for (const img of images) {
        img.addEventListener("error", () => unavailable(img), {once: true});
        img.src = url;
      }
    }
  }

  let hostMode = desktopHandler ? "desktop" : "clipboard";
  let socket = null;
  let nextReqId = 1;
  const pending = new Map();
  const cancelledAction = Symbol("cancelled action");
  let serverDisconnected = false;
  let sendingReply = false;

  // Draft & receipt state.
  // Notes (prose, marks & diff/file lines), choices, multiselects, questions, offline actions,
  // and optional browser overall direction enter the reply queue.
  // Executed direct `data-lf` receipts stay separate and only ride as a suffix on ⌘↩.
  function emptyState() {
    return {
      notes: [],
      nextMark: 1,
      choices: {},
      multiselects: {},
      questions: {},
      offlineActions: [],
      overall: "",
      receipts: [],
    };
  }

  let state = emptyState();

  function oneLine(text) {
    return String(text || "")
      .replace(/[\r\n\t\x00-\x1f]+/g, " ")
      .replace(/\s+/g, " ")
      .trim();
  }

  function buttonValue(btn) {
    return btn.getAttribute("data-value") || oneLine(btn.textContent);
  }

  function receiptId(kind, result) {
    if (kind.startsWith("memory.")) return result && result.id;
    return result && ((result.task && result.task.identifier) || result.identifier);
  }

  function errorMessage(err) {
    return String(err && err.message ? err.message : err);
  }

  function el(tag, opts, ...children) {
    const node = document.createElement(tag);
    if (typeof opts === "string") {
      if (opts) node.className = opts;
    } else if (opts) {
      for (const [k, v] of Object.entries(opts)) {
        if (v == null || v === false) continue;
        if (k === "cls") node.className = v;
        else if (k === "text") node.textContent = v;
        else if (k === "on") {
          for (const [ev, fn] of Object.entries(v)) node.addEventListener(ev, fn);
        } else if (k === "attrs") {
          for (const [ak, av] of Object.entries(v)) node.setAttribute(ak, av);
        } else {
          node[k] = v;
        }
      }
    }
    for (const child of children) {
      if (child != null && child !== false) node.append(child);
    }
    return node;
  }

  function makeButton(label, onClick, className) {
    return el("button", { type: "button", cls: className || "", text: label, on: { click: onClick } });
  }

  function setPressed(btn, active) {
    btn.classList.toggle("is-selected", active);
    btn.setAttribute("aria-pressed", active ? "true" : "false");
  }

  function selectButtons(group, values) {
    for (const btn of group.querySelectorAll("button")) {
      setPressed(btn, values.includes(buttonValue(btn)));
    }
  }

  function showRetainedAnswers(answers) {
    if (!Array.isArray(answers) || !answers.length) return;
    const kinds = ["choice", "multiselect", "question"];
    const selected = new Map();
    for (const answer of answers) {
      if (!kinds.includes(answer?.kind) || typeof answer.id !== "string") continue;
      selected.set(answer.kind + ":" + answer.id, answer.values);
    }
    for (const kind of kinds) {
      const attr = "data-" + kind;
      for (const group of mainEl.querySelectorAll("[" + attr + "]")) {
        const values = selected.get(kind + ":" + group.getAttribute(attr));
        if (!Array.isArray(values) || !values.length) continue;
        if (kind !== "question") {
          selectButtons(group, values);
          continue;
        }
        const answer = el("p", { cls: "lf-answer", text: values[0] });
        const input = group.querySelector("textarea, input");
        if (input) input.replaceWith(answer);
        else group.append(answer);
      }
    }
  }

  function authoredBindings(attr) {
    return Array.from(mainEl.querySelectorAll("[" + attr + "]")).filter(
      (element) => !element.parentElement.closest("pre, code")
    );
  }

  function isPanel(element) {
    return panels.get(element.getAttribute("data-panel")) === element;
  }

  function panelScope(node) {
    let element = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
    while (element && element !== mainEl) {
      if (isPanel(element)) return element;
      element = element.parentElement;
    }
    return mainEl;
  }

  function panelKeysFor(target) {
    const keys = [];
    for (let scope = panelScope(target); scope !== mainEl; scope = panelScope(scope.parentElement)) {
      keys.unshift(scope.getAttribute("data-panel"));
    }
    return keys;
  }

  function revealElement(target) {
    const keys = panelKeysFor(target);
    if (keys.length) selectPanels(keys);
  }

  function wireImageZoom() {
    const stage = el("div", "lf-zoom-stage");
    const caption = el("span", "lf-zoom-caption");
    const scale = makeButton("1:1", toggleSize);
    const bar = el("div", "lf-zoom-bar", caption, scale, makeButton("Close", close));
    const overlay = el("div", "lf-zoom", stage, bar);
    const slot = el("span", "lf-zoom-slot");
    const prev = makeButton("←", () => step(-1));
    const next = makeButton("→", () => step(1));
    prev.setAttribute("aria-label", "Previous image");
    next.setAttribute("aria-label", "Next image");
    const counter = el("span", { attrs: { "aria-live": "polite" } });
    const navigation = el("span", "lf-zoom-nav", prev, counter, next);
    let current = null;
    let dismissedComposer = false;

    function eligible(img) {
      return img.complete && img.naturalWidth > 0 &&
        !img.closest("[hidden], a[href], button, .lf-zoom") && img.getClientRects().length;
    }

    // The slot keeps the capture’s document order and panel while it is on stage.
    function images() {
      return Array.from(mainEl.querySelectorAll("img, .lf-zoom-slot"))
        .filter(node => node === slot || eligible(node));
    }

    function fit() {
      overlay.classList.toggle("is-actual", false);
      scale.textContent = "1:1";
      scale.hidden = current.naturalWidth <= stage.clientWidth && current.naturalHeight <= stage.clientHeight;
      stage.scrollTop = stage.scrollLeft = 0;
    }

    function toggleSize() {
      if (scale.hidden) return;
      if (overlay.classList.contains("is-actual")) return fit();
      overlay.classList.add("is-actual");
      scale.textContent = "Fit";
    }

    function restore() {
      slot.replaceWith(stage.firstElementChild);
    }

    function show(img, index, count) {
      const capture = img.closest(".lf-capture") || img;
      caption.textContent = img.closest("figure")?.querySelector("figcaption")?.textContent ||
        img.alt || shortPath(img.dataset.lfSrc) || "";
      const rect = capture.getBoundingClientRect();
      slot.style.width = rect.width + "px";
      slot.style.height = rect.height + "px";
      capture.replaceWith(slot);
      stage.append(capture);
      current = img;
      if (count > 1) {
        counter.textContent = (index + 1) + " / " + count;
        if (!navigation.parentElement) caption.after(navigation);
      }
      fit();
    }

    function step(delta) {
      if (!current) return;
      const list = images();
      if (list.length < 2) return;
      const index = (list.indexOf(slot) + delta + list.length) % list.length;
      restore();
      show(list[index], index, list.length);
    }

    function close() {
      if (!current) return;
      restore();
      overlay.remove();
      current = null;
      if (navigation.parentElement) navigation.remove();
      document.documentElement.classList.remove("lf-zoomed");
      window.removeEventListener("resize", fit);
      if (stamp.retained) document.removeEventListener("keydown", onKey);
    }

    function onKey(event) {
      if (!current) return;
      if (event.key === "Escape") return close();
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      if (event.altKey || event.metaKey || event.ctrlKey ||
          event.target.closest("input, textarea, select, [contenteditable]")) return;
      event.preventDefault();
      step(event.key === "ArrowLeft" ? -1 : 1);
    }

    window.addEventListener("hashchange", close);
    mainEl.addEventListener("click", (event) => {
      const img = event.target;
      if (current) {
        if (img === current) toggleSize();
        else if ((img === stage || img === overlay) && !dismissedComposer) close();
        return;
      }
      if (!img.matches("img") || !eligible(img)) return;
      const list = images();
      mainEl.append(overlay);
      show(img, list.indexOf(img), list.length);
      document.documentElement.classList.add("lf-zoomed");
      window.addEventListener("resize", fit);
      if (stamp.retained) document.addEventListener("keydown", onKey);
    });

    return {
      close, onKey,
      slot: img => img === current ? slot : null,
      dismissingComposer: active => { dismissedComposer = active; },
    };
  }

  function wirePanels(redrawMaps) {
    const groupOf = (key) => key.split(":", 1)[0];
    const defaults = new Map();
    for (const panel of authoredBindings("data-panel")) {
      const key = panel.getAttribute("data-panel");
      panels.set(key, panel);
      const group = groupOf(key);
      if (!defaults.has(group)) defaults.set(group, key);
    }
    if (!panels.size) return;

    const triggers = authoredBindings("data-show").map((element) => ({
      element,
      keys: element.getAttribute("data-show").trim().split(/\s+/),
    }));
    const active = new Map(defaults);
    const isActive = (key) => active.get(groupOf(key)) === key;
    const isVisible = (key) => panelKeysFor(panels.get(key)).every(isActive);

    function apply(keys) {
      zoom.close();
      for (const key of keys) {
        if (panels.has(key)) active.set(groupOf(key), key);
      }
      for (const [key, panel] of panels) panel.toggleAttribute("hidden", !isActive(key));
      for (const { element, keys } of triggers) setPressed(element, keys.every(isActive));
      redrawMaps();
      placeElementMarks();
    }

    function select(keys) {
      apply(keys);
      const hash = Array.from(active.values())
        .filter((key) => key !== defaults.get(groupOf(key)) && isVisible(key))
        .join("&");
      try {
        if (window.location.hash.slice(1) !== hash) {
          window.history.replaceState(null, "", hash ? "#" + hash : window.location.href.split("#", 1)[0]);
        }
      } catch (_) {
        // Desktop can host a page at about:blank, where history writes may fail.
      }
    }

    for (const { element, keys } of triggers) {
      element.addEventListener("click", (event) => {
        if (event.target.closest("[data-show]") !== element) return;
        event.preventDefault();
        select(keys);
      });
      if (element.tagName === "BUTTON") continue;
      element.setAttribute("role", "button");
      if (!element.hasAttribute("tabindex")) element.setAttribute("tabindex", "0");
      element.addEventListener("keydown", (event) => {
        if (event.target !== element) return;
        if (event.key !== "Enter" && event.key !== " ") return;
        if (event.metaKey || event.ctrlKey || event.altKey) return;
        event.preventDefault();
        if (!event.repeat) select(keys);
      });
    }

    function applyHash() {
      const hash = window.location.hash.slice(1);
      const keys = hash.split("&").filter((key) => panels.has(key));
      if (!hash || keys.length) return apply([...defaults.values(), ...keys]);

      // An anchor changes only the panels that hide its target.
      let id = hash;
      try {
        id = decodeURIComponent(hash);
      } catch (_) {
        // A malformed escape can still be part of a literal ID.
      }
      const target = document.getElementById(id);
      const enclosing = target ? panelKeysFor(target) : [];
      const hidden = !enclosing.every(isActive);
      apply(enclosing);
      if (hidden) target.scrollIntoView();
    }
    window.addEventListener("hashchange", applyHash);
    applyHash();
    return select;
  }

  function drawMapWires(stage, svg, nodes, wires) {
    const rect = stage.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const boxes = new Map(Array.from(nodes, (node) => [node.getAttribute("data-lf-node"), node.getBoundingClientRect()]));
    const tier = stage.querySelector(".lf-map-tier").getBoundingClientRect();
    const gutterWidth = rect.right - tier.right;
    const svgNS = "http://www.w3.org/2000/svg";
    const lines = document.createDocumentFragment();

    function portPoint(port) {
      const box = boxes.get(port.node);
      const fraction = (port.index + 1) / (port.count + 1);
      const x = box.left - rect.left;
      const y = box.top - rect.top;
      switch (port.side) {
        case "left": return [x, y + box.height * fraction];
        case "right": return [x + box.width, y + box.height * fraction];
        case "top": return [x + box.width * fraction, y];
        case "bottom": return [x + box.width * fraction, y + box.height];
      }
    }

    function arrow(tip, from, diff) {
      const dx = tip[0] - from[0];
      const dy = tip[1] - from[1];
      const length = Math.hypot(dx, dy);
      const ux = dx / length;
      const uy = dy / length;
      const size = Math.min(length, 6);
      const x = tip[0] - ux * size;
      const y = tip[1] - uy * size;
      const wing = size / 2;
      const head = document.createElementNS(svgNS, "polygon");
      if (diff) head.setAttribute("data-lf-diff", diff);
      head.setAttribute("points", `${tip} ${x - uy * wing},${y + ux * wing} ${x + uy * wing},${y - ux * wing}`);
      lines.append(head);
    }

    for (const wire of wires) {
      const a = portPoint(wire.start);
      const b = portPoint(wire.end);
      const points = [a];
      if (wire.kind === "adjacent") {
        const y = a[1] + (b[1] - a[1]) * (wire.track + 1) / (wire.tracks + 1);
        points.push([a[0], y], [b[0], y]);
      } else if (wire.kind === "skip") {
        const distance = gutterWidth * (wire.lane + 1) / 3;
        const x = wire.side === "left" ? tier.left - rect.left - distance : tier.right - rect.left + distance;
        points.push([x, a[1]], [x, b[1]]);
      }
      points.push(b);
      const path = document.createElementNS(svgNS, "path");
      path.setAttribute("d", "M" + points.join(" L"));
      if (wire.dashed || wire.diff === "removed") path.setAttribute("stroke-dasharray", "4 3");
      if (wire.diff) path.setAttribute("data-lf-diff", wire.diff);
      lines.append(path);
      if (wire.start_arrow) arrow(a, points[1], wire.diff);
      if (wire.end_arrow) arrow(b, points[points.length - 2], wire.diff);
    }
    svg.setAttribute("viewBox", `0 0 ${rect.width} ${rect.height}`);
    svg.replaceChildren(lines);
  }

  function wireMaps() {
    const redraws = [];
    for (const map of mainEl.querySelectorAll(".lf-map[data-lf-edges]")) {
      const wires = JSON.parse(map.getAttribute("data-lf-edges"));
      if (!wires.length) continue;
      const stage = map.querySelector(".lf-map-stage");
      const svg = stage.querySelector(".lf-map-wires");
      const nodes = stage.querySelectorAll(".lf-map-node[data-lf-node]");
      let scheduled = false;
      const redraw = () => {
        if (scheduled) return;
        scheduled = true;
        requestAnimationFrame(() => {
          scheduled = false;
          drawMapWires(stage, svg, nodes, wires);
        });
      };
      const observer = new ResizeObserver(redraw);
      observer.observe(stage);
      for (const node of nodes) observer.observe(node);
      redraws.push(redraw);
    }
    const redrawMaps = () => redraws.forEach((redraw) => redraw());
    if (redraws.length) {
      document.fonts.ready.then(redrawMaps);
      redrawMaps();
    }
    return redrawMaps;
  }

  function focusEnd(ta) {
    ta.focus();
    ta.setSelectionRange(ta.value.length, ta.value.length);
  }

  function clearSelection() {
    try {
      window.getSelection().removeAllRanges();
    } catch (_) {}
  }

  function randomId() {
    if (window.crypto && typeof window.crypto.randomUUID === "function") {
      return window.crypto.randomUUID();
    }
    return "lf-" + Math.random().toString(16).slice(2) + "-" + Date.now().toString(16);
  }

  function shortPath(path) {
    const parts = String(path || "").split("/");
    return parts[parts.length - 1] || path;
  }

  function truncate(text, max) {
    const s = oneLine(text);
    return s.length > max ? s.slice(0, max - 1) + "…" : s;
  }

  function nearestSection(node) {
    const scope = panelScope(node);
    if (scope !== mainEl) {
      const label = oneLine(scope.getAttribute("data-panel-label"));
      if (label) return label;
      for (const heading of scope.querySelectorAll("h1, h2, h3, h4")) {
        if (panelScope(heading) === scope) return oneLine(heading.textContent);
      }
    }
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (cur && cur !== document.body) {
      let prev = cur.previousElementSibling;
      while (prev) {
        if (/^H[1-4]$/.test(prev.tagName)) return oneLine(prev.textContent);
        prev = prev.previousElementSibling;
      }
      cur = cur.parentElement;
    }
    const h1 = document.querySelector("h1");
    return h1 ? oneLine(h1.textContent) : "Top";
  }

  function formatLineSpan(note) {
    const start = Number(note.lineStart);
    const end = Number(note.lineEnd || note.lineStart);
    const span = start === end ? String(start) : start + "–" + end;
    return note.side === "old" ? "old:" + span : span;
  }

  function formatLineAnchor(note) {
    const scope = panels.get(note.panel);
    const label = scope ? nearestSection(scope) + " · " : "";
    return label + oneLine(note.path) + ":" + formatLineSpan(note);
  }

  function formatNoteAnchorLabel(note) {
    if (note.kind === "mark") return markLabel(note) + " " + markTarget(note);
    if (note.kind === "line") return formatLineAnchor(note);
    return "§ " + oneLine(note.section) + ' · "' + truncate(note.quote, 46) + '"';
  }

  function pulseElement(target) {
    if (!target) return;
    revealElement(target);
    try {
      target.scrollIntoView({ behavior: "smooth", block: "center" });
    } catch (_) {}
    target.classList.add("lf-pulse-ring");
    setTimeout(() => target.classList.remove("lf-pulse-ring"), 950);
  }

  function rowsForLineNote(note) {
    const attr = note.side === "old" ? "data-old-line" : "data-line";
    const start = Number(note.lineStart);
    const end = Number(note.lineEnd || note.lineStart);
    const selector = '.lf-codeblock[data-path="' + CSS.escape(note.path) + '"] tr.lf-code-row[' + attr + ']';
    function rowsIn(root) {
      return Array.from(root.querySelectorAll(selector)).filter((row) => {
        const line = Number(row.getAttribute(attr));
        return line >= start && line <= end;
      });
    }
    const scope = panels.get(note.panel) || mainEl;
    const scoped = rowsIn(scope).filter((row) => panelScope(row) === scope);
    // Older drafts or removed panels may only match by path and line.
    return scoped.length || !panels.size ? scoped : rowsIn(mainEl);
  }

  function jumpToNote(note) {
    const mark = elementMarks.get(note.id);
    if (mark) revealElement(mark.node);
    pulseElement(mark ? mark.shape : noteAnchorElement(note));
  }

  function noteAnchorElement(note) {
    if (note.target?.selector) return elementMarks.get(note.id)?.node || null;
    if (note.kind === "line") return rowsForLineNote(note)[0] || null;
    const scope = panels.get(note.panel) || mainEl;
    return scope.querySelector('[data-lf-note-id="' + CSS.escape(note.id) + '"]');
  }

  function notesInDocumentOrder() {
    if (state.notes.length <= 1) return state.notes.slice();
    return state.notes
      .map((note, idx) => ({ note, idx, el: noteAnchorElement(note) }))
      .sort((a, b) => {
        if (a.el && b.el && a.el !== b.el) {
          const pos = a.el.compareDocumentPosition(b.el);
          if (pos & Node.DOCUMENT_POSITION_FOLLOWING) return -1;
          if (pos & Node.DOCUMENT_POSITION_PRECEDING) return 1;
        }
        if (a.el !== b.el) return a.el ? -1 : 1;
        return a.idx - b.idx;
      })
      .map((entry) => entry.note);
  }

  function deleteNote(id) {
    state.notes = state.notes.filter((n) => n.id !== id);
    if (sidebarEditingId === id) sidebarEditingId = null;
    hideHoverCard();
    refresh(true);
  }

  function saveNote(note) {
    if (note.id) {
      // Replace the object so an in-flight send only clears the version it sent.
      state.notes = state.notes.map((old) => old.id === note.id ? note : old);
      sidebarEditingId = null;
    } else {
      if (note.kind === "mark") note.n = state.nextMark++;
      if (note.kind === "prose") {
        pendingSelection = null;
        clearSelection();
      }
      state.notes.push({ ...note, id: randomId() });
    }
    refresh(true);
  }

  function queueEntries() {
    const entries = [];
    for (const note of notesInDocumentOrder()) {
      const text = oneLine(note.text);
      const jump = () => jumpToNote(note);
      const remove = () => deleteNote(note.id);
      if (note.kind === "mark") {
        const suffix = text ? " — " + text : "";
        const title = formatNoteAnchorLabel(note) + suffix;
        entries.push({
          tag: "mark",
          summary: markLabel(note) + suffix,
          title,
          ref: "`" + pagePath + "` " + title,
          jump,
          remove,
        });
      } else if (note.kind === "line") {
        const anchor = formatLineAnchor(note);
        entries.push({
          tag: "lines",
          summary: shortPath(note.path) + ":" + formatLineSpan(note) + " — " + text,
          title: anchor + " — " + text,
          ref: "`" + pagePath + "` § " + anchor + " — " + text,
          jump,
          remove,
        });
      } else {
        const section = oneLine(note.section);
        const quote = oneLine(note.quote);
        entries.push({
          tag: "note",
          summary: '"' + truncate(quote, 26) + '" — ' + text,
          title: section + ' › "' + quote + '" — ' + text,
          ref: "`" + pagePath + "` § " + section + ' › "' + quote + '" ' + text,
          jump,
          remove,
        });
      }
    }

    function pushControl(tag, attr, key, label, val, remove) {
      const summary = label + ": " + val;
      entries.push({
        tag,
        summary,
        title: summary,
        ref: "`" + pagePath + "` § " + summary,
        jump: () => pulseElement(document.querySelector("[" + attr + '="' + CSS.escape(key) + '"]')),
        remove: () => {
          remove();
          refresh(true);
        },
      });
    }

    for (const [group, entry] of Object.entries(state.choices)) {
      if (!entry || !entry.value) continue;
      pushControl(
        "choice",
        "data-choice",
        group,
        oneLine(entry.label || group),
        oneLine(entry.value),
        () => delete state.choices[group]
      );
    }
    for (const [group, entry] of Object.entries(state.multiselects)) {
      if (!entry || !Array.isArray(entry.values) || entry.values.length === 0) continue;
      pushControl(
        "choice",
        "data-multiselect",
        group,
        oneLine(entry.label || group),
        entry.values.map(oneLine).join(", "),
        () => delete state.multiselects[group]
      );
    }
    for (const [qid, entry] of Object.entries(state.questions)) {
      const ans = entry && oneLine(entry.answer);
      if (!ans) continue;
      pushControl(
        "answer",
        "data-question",
        qid,
        oneLine(entry.label || qid),
        ans,
        () => delete state.questions[qid]
      );
    }
    for (const act of state.offlineActions) {
      const summary = oneLine(act.summary);
      entries.push({
        tag: "run",
        summary,
        title: "Run: " + summary,
        ref: "`" + pagePath + "` Run: " + summary,
        jump: () => {
          const found = actions.find((a) => a.key === act.key);
          if (found) pulseElement(found.slot);
        },
        remove: () => {
          state.offlineActions = state.offlineActions.filter((a) => a.id !== act.id);
          refresh(true);
        },
      });
    }
    return entries;
  }

  function queueItems(entries) {
    const items = (entries || queueEntries()).map((e) => e.ref);
    const overall = oneLine(state.overall);
    if (!desktopHandler && overall) {
      items.push("`" + pagePath + "` Overall: " + overall);
    }
    return items;
  }

  function formatReplyMessage(items) {
    if (!items.length) return "";
    let message = items.map((ref, idx) => "(" + (idx + 1) + ") " + oneLine(ref)).join(" ");
    const unreported = state.receipts.filter((r) => !r.reported);
    if (unreported.length > 0) {
      const ran = unreported
        .map((r) => oneLine(r.kind + (r.summary ? " → " + r.summary : "")))
        .join("; ");
      message += " [already ran: " + ran + "]";
    }
    return oneLine(message);
  }

  // A saved mark's number and geometry are immutable. Text edits need no PNG.
  function imageMarkIds() {
    return state.notes.filter(isImageMark).map((note) => note.id).join(",");
  }

  let syncedImageIds = "";
  const syncError = el("p", "lf-image-error");

  function saveState() {
    if (desktopHandler) {
      const ids = imageMarkIds();
      const edit = { type: "sync", build_id: buildId, state, items: queueItems() };
      function failed(error) {
        syncedImageIds = null;
        syncError.textContent = "Chat did not receive this edit. " + errorMessage(error);
        document.body.prepend(syncError);
      }
      try {
        // WebKit edits must post in order, before the next input or Send.
        // Mark gestures already require a loaded image.
        if (ids !== syncedImageIds) {
          edit.composites = Array.from(imageMarks(state.notes), ([src, marks]) => {
            const { name, canvas } = drawComposite(src, marks);
            const url = canvas.toDataURL("image/png");
            canvas.width = canvas.height = 0;
            if (!url.startsWith("data:image/png;base64,")) throw new Error("Cannot render " + src);
            return { src, name, content_base64: url.split(",")[1] };
          });
        }
        const reply = desktopHandler.postMessage(edit);
        syncedImageIds = ids;
        syncError.remove();
        reply?.then((result) => { if (result?.error) failed(result.error); }, failed);
      } catch (error) { failed(error); }
      return;
    }
    try {
      window.localStorage.setItem(storageKey, JSON.stringify(state));
    } catch (_) {}
  }

  function loadBrowserState() {
    if (desktopHandler) return;
    try {
      const raw = window.localStorage.getItem(storageKey);
      if (!raw) return;
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object") applyState(parsed);
    } catch (_) {}
  }

  // `persist` marks an edit: the last send's sentence no longer describes the queue.
  function refresh(persist) {
    if (persist) setStatus("", "");
    syncControlsFromState();
    renderHighlights();
    renderMarks();
    renderSidebar();
    if (persist) saveState();
    renderDock();
  }

  function applyState(loaded) {
    if (!loaded || typeof loaded !== "object") {
      state = emptyState();
    } else {
      state = {
        nextMark: loaded.nextMark || 1,
        notes: Array.isArray(loaded.notes) ? loaded.notes : [],
        choices: loaded.choices && typeof loaded.choices === "object" ? loaded.choices : {},
        multiselects:
          loaded.multiselects && typeof loaded.multiselects === "object" ? loaded.multiselects : {},
        questions: loaded.questions && typeof loaded.questions === "object" ? loaded.questions : {},
        offlineActions: Array.isArray(loaded.offlineActions) ? loaded.offlineActions : [],
        overall: typeof loaded.overall === "string" ? loaded.overall : "",
        receipts: Array.isArray(loaded.receipts) ? loaded.receipts : [],
      };
    }
    if (desktopHandler) syncedImageIds = imageMarkIds();
    refresh(false);
  }

  // Desktop applies the remaining state (receipts and numbering) after Send.
  // Swift already owns this state, so do not echo it back.
  window.__lfDesktopApplyState = function (loaded) {
    if (loaded) applyState(loaded);
    else {
      syncedImageIds = "";
      clearDrafts({ markReported: true, persist: false });
    }
  };

  // --- Loopback WebSocket carrier ---

  function loopbackPath() {
    if (window.location.protocol !== "http:" || window.location.hostname !== "127.0.0.1") return null;
    const parts = window.location.pathname.split("/").filter(Boolean);
    if (parts.length < 3 || parts[1] !== "f" || !/^[A-Za-z0-9_-]{43}$/.test(parts[0])) return null;
    return "/" + parts[0];
  }

  function markDisconnected(reason) {
    hostMode = "clipboard";
    serverDisconnected = true;
    showBanner(reason || "Loopflow server disconnected — run lf page show " + pagePath);
    renderDock();
  }

  function serverErrorLine({ sentence, machine }) {
    if ((sentence !== null && typeof sentence !== "string") ||
        (machine !== null && typeof machine !== "string") ||
        (sentence === null && machine === null)) {
      return "Cannot read the server error. Update Loopflow and rebuild this page.";
    }
    if (sentence === null) return machine;
    if (machine === null) return sentence;
    return sentence + (/[.!?]$/.test(sentence) ? " " : ": ") + machine;
  }

  function connectLoopback() {
    if (desktopHandler) return;
    const path = loopbackPath();
    if (!path) return;
    if (!Number.isInteger(protocolRevision) || !Number.isInteger(protocolMinRevision)) {
      markDisconnected("Review page is missing server protocol version — rebuild with lf page build");
      return;
    }
    let ws;
    try {
      ws = new WebSocket("ws://" + window.location.host + path + "/machine");
    } catch (_) {
      markDisconnected("");
      return;
    }
    let handshakeError = "";
    let closingForUnload = false;
    ws.addEventListener("open", () => {
      ws.send(
        JSON.stringify({
          type: "hello",
          revision: protocolRevision,
          min_revision: protocolMinRevision,
          client: { kind: "page", platform: "browser", name: "review-page", version: "1" },
        })
      );
    });
    ws.addEventListener("message", (event) => {
      let msg;
      try {
        msg = JSON.parse(event.data);
      } catch (_) {
        return;
      }
      if (msg.type === "welcome") {
        socket = ws;
        hostMode = "loopback";
        serverDisconnected = false;
        hideBanner();
        renderDock();
        return;
      }
      if (msg.type === "error" && !msg.id) {
        handshakeError = serverErrorLine(msg);
        showBanner(handshakeError);
        return;
      }
      if ((msg.type === "response" || msg.type === "error") && msg.id && pending.has(msg.id)) {
        const entry = pending.get(msg.id);
        pending.delete(msg.id);
        if (msg.type === "response") entry.resolve(msg.result);
        else entry.reject(new Error(serverErrorLine(msg)));
      }
    });
    ws.addEventListener("close", () => {
      if (socket === ws) socket = null;
      for (const [, entry] of pending) entry.reject(new Error("Connection closed"));
      pending.clear();
      if (!closingForUnload) markDisconnected(handshakeError);
    });
    window.addEventListener("pagehide", () => {
      closingForUnload = true;
      try {
        ws.close();
      } catch (_) {}
    });
  }

  function sendOperation(operation, key) {
    // A creation names itself in its body; the server takes no key for it.
    const idempotencyKey = operation.creation_id ? null : key || null;
    if (desktopHandler) {
      try {
        return Promise.resolve(
          desktopHandler.postMessage({
            type: "operation",
            operation,
            idempotency_key: idempotencyKey,
          })
        ).then((result) => {
          if (result && result.error) throw new Error(result.error);
          if (result && result.cancelled) return cancelledAction;
          return result && result.result !== undefined ? result.result : result;
        });
      } catch (err) {
        return Promise.reject(err);
      }
    }
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error("Loopflow server is not connected"));
    }
    return new Promise((resolve, reject) => {
      const id = "req-" + nextReqId++;
      pending.set(id, { resolve, reject });
      try {
        socket.send(JSON.stringify({
          type: "request",
          id,
          operation,
          idempotency_key: idempotencyKey,
        }));
      } catch (error) {
        pending.delete(id);
        reject(error);
      }
    });
  }

  // --- Banner ---

  let bannerEl = null;
  function showBanner(text) {
    if (!bannerEl) {
      bannerEl = el("div", "lf-banner");
      mainEl.insertBefore(bannerEl, mainEl.firstChild);
    }
    bannerEl.textContent = text;
    bannerEl.hidden = false;
  }

  function hideBanner() {
    if (bannerEl) bannerEl.hidden = true;
  }

  // --- Controls & direct `data-lf` actions ---

  // Each `data-lf` button and the element now standing in its place.
  const actions = [];

  function showInSlot(action, node) {
    if (action.slot !== node) action.slot.replaceWith(node);
    action.slot = node;
  }

  function wireNoteToggles() {
    document.querySelectorAll("[data-notes-toggle]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const block = btn.closest(".lf-codeblock");
        if (!block) return;
        const hidden = block.classList.toggle("lf-notes-hidden");
        btn.textContent = hidden ? "Show line notes" : "Hide line notes";
      });
    });
  }

  function wireControls() {
    document.querySelectorAll("[data-choice]").forEach((groupEl) => {
      const group = groupEl.getAttribute("data-choice");
      const label = groupEl.getAttribute("data-label") || group;
      groupEl.querySelectorAll("button").forEach((btn) => {
        btn.addEventListener("click", () => {
          const value = buttonValue(btn);
          if (state.choices[group] && state.choices[group].value === value) {
            delete state.choices[group];
          } else {
            state.choices[group] = { label, value };
          }
          refresh(true);
        });
      });
    });

    document.querySelectorAll("[data-multiselect]").forEach((groupEl) => {
      const group = groupEl.getAttribute("data-multiselect");
      const label = groupEl.getAttribute("data-label") || group;
      groupEl.querySelectorAll("button").forEach((btn) => {
        btn.addEventListener("click", () => {
          const value = buttonValue(btn);
          const current = (state.multiselects[group] && state.multiselects[group].values) || [];
          const next = current.includes(value)
            ? current.filter((v) => v !== value)
            : current.concat([value]);
          if (next.length === 0) delete state.multiselects[group];
          else state.multiselects[group] = { label, values: next };
          refresh(true);
        });
      });
    });

    document.querySelectorAll("[data-question]").forEach((box) => {
      const qid = box.getAttribute("data-question");
      const label = box.getAttribute("data-label") || qid;
      let input = box.querySelector("textarea, input");
      if (!input) {
        input = el("textarea", { rows: 2 });
        box.append(input);
      }
      input.addEventListener("input", () => {
        const answer = input.value;
        if (!oneLine(answer)) delete state.questions[qid];
        else state.questions[qid] = { label, answer };
        setStatus("", "");
        saveState();
        renderDock();
      });
    });

    document.querySelectorAll("[data-lf]").forEach((btn, idx) => {
      let template;
      try {
        template = JSON.parse(btn.getAttribute("data-lf") || "{}");
      } catch (_) {
        return;
      }
      const action = {
        key: btn.getAttribute("data-lf-id") || "action-" + idx,
        btn,
        template,
        slot: btn,
      };
      actions.push(action);
      btn.addEventListener("click", (event) => {
        if (event.isTrusted) openActionConfirm(action);
      });
    });
  }

  // Receipts and offline-queued actions outlive reloads; an action with neither shows its button.
  function syncActionsFromState() {
    for (const action of actions) {
      const receipt = state.receipts.find((r) => r.key === action.key);
      const offline = state.offlineActions.find((a) => a.key === action.key);
      if (receipt) {
        showInSlot(action, el("span", { cls: "lf-action-receipt", text: receipt.text || receipt.summary }));
      } else if (offline) {
        showInSlot(action, el("span", { cls: "lf-action-summary", text: "Offline — added to reply" }));
      } else if (
        action.slot.classList.contains("lf-action-receipt") ||
        action.slot.classList.contains("lf-action-summary")
      ) {
        showInSlot(action, action.btn);
      }
    }
  }

  function syncControlsFromState() {
    syncActionsFromState();
    document.querySelectorAll("[data-choice]").forEach((groupEl) => {
      const entry = state.choices[groupEl.getAttribute("data-choice")];
      selectButtons(groupEl, [entry?.value]);
    });
    document.querySelectorAll("[data-multiselect]").forEach((groupEl) => {
      const entry = state.multiselects[groupEl.getAttribute("data-multiselect")];
      selectButtons(groupEl, entry?.values || []);
    });
    document.querySelectorAll("[data-question]").forEach((box) => {
      let input = box.querySelector("textarea, input");
      if (!input) {
        input = el("textarea", { rows: 2 });
        box.append(input);
      }
      const entry = state.questions[box.getAttribute("data-question")];
      const saved = entry ? entry.answer : "";
      if (input.value !== saved) input.value = saved;
    });
  }

  function summarizeOperation(op) {
    const parts = [op.kind || "operation"];
    for (const [k, v] of Object.entries(op)) {
      if (k === "kind" || k === "repository" || k === "creation_id" || k === "parent_id" || v === null || v === false || v === "") {
        continue;
      }
      if (Array.isArray(v) && v.length === 0) continue;
      parts.push(k + "=" + (typeof v === "string" ? v : JSON.stringify(v)));
    }
    return parts.join(" ");
  }

  function materializeOperation(template, requestId) {
    const copy = JSON.parse(JSON.stringify(template));
    if (copy.creation_id === "__LF_CREATION_ID__") copy.creation_id = requestId;
    return copy;
  }

  function formatReceipt(kind, result) {
    if (result && typeof result === "object") {
      const id = receiptId(kind, result);
      if (kind === "work.create" && id) return "Filed " + id;
      if (result.delivery && result.delivery.sentence) return result.delivery.sentence;
      if (id) return kind + " → " + id;
      if (result.sentence) return result.sentence;
    }
    return "Ran " + kind;
  }

  function openActionConfirm(action) {
    const template = action.template;
    if (hostMode === "clipboard") {
      state.offlineActions.push({ id: randomId(), key: action.key, summary: summarizeOperation(template) });
      refresh(true);
      return;
    }

    const requestId = randomId();
    if (desktopHandler) execute();
    else {
      showInSlot(action, el(
        "span",
        "lf-action-confirm",
        el("span", { cls: "lf-action-summary", text: summarizeOperation(template) }),
        makeButton("Run", execute, "lf-btn-accent"),
        makeButton("Cancel", () => showInSlot(action, action.btn))
      ));
    }

    function execute(event) {
      if (event && !event.isTrusted) return;
      showInSlot(action, el("span", { cls: "lf-action-confirm", text: "Running…" }));
      const op = materializeOperation(template, requestId);
      sendOperation(op, requestId).then(
        (result) => {
          if (result === cancelledAction) {
            showInSlot(action, action.btn);
            return;
          }
          const text = formatReceipt(op.kind, result);
          state.receipts.push({ key: action.key, kind: op.kind, summary: receiptId(op.kind, result) || text, text });
          refresh(true);
        },
        (err) => {
          showInSlot(
            action,
            el("span", "lf-action-error", el("span", { text: errorMessage(err) }), makeButton("Retry", execute))
          );
        }
      );
    }
  }

  // --- Cross-element prose highlight anchoring ---

  const EXCLUDED_TEXT_SELECTOR =
    "button, textarea, input, script, style, .lf-gutter-plus, .lf-ln, .lf-sign, " +
    ".lf-float-pill, .lf-float-composer, .lf-hover-card, .lf-sidebar, .lf-zoom, .lf-dock, " +
    ".lf-comments-toggle, .lf-banner, .lf-action-confirm, .lf-action-receipt, .lf-action-error";

  const BLOCK_TAGS = new Set([
    "P", "DIV", "LI", "TR", "TD", "TH", "H1", "H2", "H3", "H4", "H5", "H6",
    "PRE", "BLOCKQUOTE", "SECTION", "ARTICLE", "ASIDE", "HEADER", "FOOTER", "DT", "DD",
  ]);

  function nearestBlock(node) {
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (cur && cur !== mainEl) {
      if (BLOCK_TAGS.has(cur.tagName)) return cur;
      cur = cur.parentElement;
    }
    return mainEl;
  }

  function* scopedTextNodes(scope) {
    for (let ancestor = scope; ancestor; ancestor = ancestor.parentElement) {
      if ((ancestor.hasAttribute("hidden") && !isPanel(ancestor)) || ancestor.matches(EXCLUDED_TEXT_SELECTOR)) return;
    }
    const walker = document.createTreeWalker(scope, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (node.nodeType === Node.TEXT_NODE) {
          return node.nodeValue ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        }
        return isPanel(node) || node.matches(EXCLUDED_TEXT_SELECTOR + ", [hidden], .lf-notes-hidden .lf-line-note")
          ? NodeFilter.FILTER_REJECT
          : NodeFilter.FILTER_SKIP;
      },
    });
    let node;
    while ((node = walker.nextNode())) yield node;
  }

  function buildNormalizedIndex(scope) {
    let flat = "";
    const positions = [];
    let lastWasSpace = true;
    let lastBlock = null;
    for (const node of scopedTextNodes(scope)) {
      const block = nearestBlock(node);
      if (lastBlock && block !== lastBlock && !lastWasSpace) {
        flat += " ";
        positions.push(null);
        lastWasSpace = true;
      }
      lastBlock = block;
      const val = node.nodeValue;
      for (let i = 0; i < val.length; i++) {
        const ch = val[i];
        if (/\s/.test(ch)) {
          if (!lastWasSpace) {
            flat += " ";
            positions.push({ node, offset: i });
            lastWasSpace = true;
          }
        } else {
          flat += ch;
          positions.push({ node, offset: i });
          lastWasSpace = false;
        }
      }
    }
    if (flat.endsWith(" ")) {
      flat = flat.slice(0, -1);
      positions.pop();
    }
    return { flat, positions };
  }

  function findOccurrenceForRange(scope, range, needle) {
    if (!needle) return 0;
    const index = buildNormalizedIndex(scope);
    let rangeFlatPos = -1;
    for (let i = 0; i < index.positions.length; i++) {
      const p = index.positions[i];
      if (!p) continue;
      try {
        if (range.comparePoint(p.node, p.offset) === 0) {
          rangeFlatPos = i;
          break;
        }
      } catch (_) {}
    }
    if (rangeFlatPos < 0) return 0;
    let count = 0;
    let from = 0;
    while (from < rangeFlatPos) {
      const hit = index.flat.indexOf(needle, from);
      if (hit < 0 || hit >= rangeFlatPos) break;
      count++;
      from = hit + 1;
    }
    return count;
  }

  function findNormalizedRange(scope, needle, occurrence) {
    if (!needle) return null;
    const index = buildNormalizedIndex(scope);
    let hit = -1;
    let from = 0;
    const targetOcc = Math.max(0, Number(occurrence) || 0);
    for (let occ = 0; occ <= targetOcc; occ++) {
      const next = index.flat.indexOf(needle, from);
      if (next < 0) break;
      hit = next;
      from = next + 1;
    }
    if (hit < 0) return null;
    let s = hit;
    let e = hit + needle.length - 1;
    while (s <= e && !index.positions[s]) s++;
    while (e >= s && !index.positions[e]) e--;
    if (s > e || !index.positions[s] || !index.positions[e]) return null;
    try {
      const range = document.createRange();
      range.setStart(index.positions[s].node, index.positions[s].offset);
      range.setEnd(index.positions[e].node, index.positions[e].offset + 1);
      return range;
    } catch (_) {
      return null;
    }
  }

  function wrapRange(scope, range, noteId) {
    const hits = [];
    for (const node of scopedTextNodes(scope)) {
      try {
        if (!range.intersectsNode(node)) continue;
      } catch (_) {
        continue;
      }
      const start = node === range.startContainer ? range.startOffset : 0;
      const end = node === range.endContainer ? range.endOffset : node.nodeValue.length;
      if (end > start && node.nodeValue.slice(start, end).trim()) {
        hits.push({ node, start, end });
      }
    }
    for (let i = hits.length - 1; i >= 0; i--) {
      const { node: tn, start, end } = hits[i];
      const text = tn.nodeValue;
      const frag = document.createDocumentFragment();
      if (start > 0) frag.append(text.slice(0, start));
      frag.append(el("span", { cls: "lf-hl", text: text.slice(start, end), attrs: { "data-lf-note-id": noteId } }));
      if (end < text.length) frag.append(text.slice(end));
      if (tn.parentNode) tn.parentNode.replaceChild(frag, tn);
    }
  }

  function unwrapAllHighlights() {
    const spans = Array.from(mainEl.querySelectorAll("span.lf-hl[data-lf-note-id]"));
    const parents = new Set();
    for (let i = spans.length - 1; i >= 0; i--) {
      const span = spans[i];
      const parent = span.parentNode;
      if (!parent) continue;
      parents.add(parent);
      while (span.firstChild) parent.insertBefore(span.firstChild, span);
      parent.removeChild(span);
    }
    for (const parent of parents) {
      if (parent.isConnected) parent.normalize();
    }
  }

  let lastHighlightSig = "";

  function renderHighlights() {
    const notes = state.notes.filter((note) => note.kind !== "mark");
    const sig = JSON.stringify(
      notes.map((n) =>
        n.kind === "line"
          ? [n.id, "line", n.panel, n.path, n.side, n.lineStart, n.lineEnd]
          : [n.id, "prose", n.panel, n.match || n.quote, n.occurrence || 0]
      )
    );
    if (sig === lastHighlightSig) return;
    lastHighlightSig = sig;

    unwrapAllHighlights();
    mainEl.querySelectorAll("tr.lf-code-row.lf-row-has-note").forEach((tr) => {
      tr.classList.remove("lf-row-has-note");
      tr.removeAttribute("data-lf-line-note-ids");
    });

    for (const note of notes) {
      if (note.kind === "line") {
        for (const tr of rowsForLineNote(note)) {
          tr.classList.add("lf-row-has-note");
          const existing = tr.getAttribute("data-lf-line-note-ids");
          const list = existing ? existing.split(",") : [];
          if (!list.includes(note.id)) list.push(note.id);
          tr.setAttribute("data-lf-line-note-ids", list.join(","));
        }
      } else {
        const scope = note.panel ? panels.get(note.panel) : mainEl;
        if (!scope) continue;
        const range = findNormalizedRange(scope, oneLine(note.match || note.quote), note.occurrence || 0);
        if (range) wrapRange(scope, range, note.id);
      }
    }
  }

  // Image marks share the page's note numbers. Repeated views of a capture
  // show the same marks and produce a single attachment.
  const markTags = ["Incorporate", "Like", "Iterate", "Cut"];

  function markLabel(note) {
    return "#" + note.n + (note.tag ? " [" + note.tag + "]" : "");
  }

  function formatRect({ x, y, w, h }) {
    const xy = (v) => Number(v.toFixed(3));
    return w || h
      ? "box x " + xy(x) + "–" + xy(x + w) + " y " + xy(y) + "–" + xy(y + h)
      : "pin x " + xy(x) + " y " + xy(y);
  }

  function markTarget(note) {
    const { src, selector, region, label } = note.target;
    if (src) return "`" + src + "` " + formatRect(note.rect);
    const css = "`" + selector + "`";
    const location = region ? '`data-region="' + region + '"` (' + css + ')' : css;
    const box = note.rect.w === 1 && note.rect.h === 1 ? "" : " " + formatRect(note.rect);
    return location + box + (label ? ' “' + label + '”' : "");
  }

  function isImageMark(note) {
    return note.kind === "mark" && note.target.src;
  }

  function imageMarks(notes) {
    const groups = new Map();
    for (const note of notes) {
      if (!isImageMark(note)) continue;
      const src = note.target.src;
      if (!groups.has(src)) groups.set(src, []);
      groups.get(src).push(note);
    }
    return groups;
  }

  function normalizedRect(bounds, start, end) {
    const fraction = (v) => Math.max(0, Math.min(1, v));
    const x = (point) => fraction((point.clientX - bounds.left) / bounds.width);
    const y = (point) => fraction((point.clientY - bounds.top) / bounds.height);
    return {
      x: Math.min(x(start), x(end)), y: Math.min(y(start), y(end)),
      w: Math.abs(x(end) - x(start)), h: Math.abs(y(end) - y(start)),
    };
  }

  function positionMark(shape, { x, y, w, h }, bounds) {
    const pct = (v) => (100 * v) + "%";
    Object.assign(shape.style, bounds ? {
      left: scrollX + bounds.left + x * bounds.width + "px",
      top: scrollY + bounds.top + y * bounds.height + "px",
      width: w * bounds.width + "px",
      height: h * bounds.height + "px",
    } : { left: pct(x), top: pct(y), width: pct(w), height: pct(h) });
    shape.classList.toggle("is-box", Boolean(w || h));
  }

  function drawMark(layer, note) {
    const shape = el("span", "lf-mark");
    if (note.target.src) positionMark(shape, note.rect);
    const badge = makeButton(String(note.n), (event) => {
      event.preventDefault();
      event.stopPropagation();
      showHoverCard(badge, note);
    }, "lf-mark-number");
    badge.setAttribute("aria-label", formatNoteAnchorLabel(note));
    badge.dataset.lfNoteId = note.id;
    shape.append(badge);
    layer.append(shape);
    return shape;
  }

  // Skip the transient spans inserted by prose highlighting. A selector must
  // keep finding the authored element after a reload or deleting another note.
  function elementSelector(node) {
    const parts = [];
    while (node !== mainEl) {
      const id = node.id && "#" + CSS.escape(node.id);
      if (id && document.querySelectorAll(id).length === 1) return [id, ...parts].join(" > ");
      const tag = CSS.escape(node.localName);
      const siblings = Array.from(node.parentElement.children).filter(
        (child) => child.localName === node.localName && !child.matches(".lf-hl")
      );
      let part = tag === "span" ? "span:not(.lf-hl)" : tag;
      if (siblings.length > 1) {
        const i = siblings.indexOf(node) + 1;
        part = tag + (tag === "span" ? ":nth-child(" + i + " of span:not(.lf-hl))" : ":nth-of-type(" + i + ")");
      }
      parts.unshift(part);
      node = node.parentElement;
    }
    return ["main.lf-page", ...parts].join(" > ");
  }

  function elementTarget(node) {
    return {
      selector: elementSelector(node),
      region: node.closest("[data-region]")?.dataset.region || "",
      label: truncate(node.getAttribute("aria-label") || node.innerText, 60),
    };
  }

  // Keep badges out of authored controls, table rows and text selections.
  // Use document coordinates so ordinary scrolling requires no layout work.
  const markObserver = new ResizeObserver(placeElementMarks);
  function placeElementMarks() {
    for (const { node, shape, rect } of elementMarks.values()) {
      const bounds = node.getBoundingClientRect();
      shape.hidden = !bounds.width || !bounds.height;
      if (!shape.hidden) positionMark(shape, rect, bounds);
    }
  }

  let lastMarks = "";
  function renderMarks() {
    const marks = state.notes.filter((note) => note.kind === "mark");
    const signature = JSON.stringify(marks);
    if (signature === lastMarks) return;
    lastMarks = signature;
    mainEl.querySelectorAll(".lf-mark").forEach((node) => node.remove());
    markObserver.disconnect();
    for (const { shape } of elementMarks.values()) shape.remove();
    elementMarks.clear();
    for (const note of marks) {
      if (note.target.src) {
        for (const img of captures.get(note.target.src) || []) {
          if (img.isConnected) drawMark(img.parentElement, note);
        }
      } else {
        const node = document.querySelector(note.target.selector);
        if (!node || !mainEl.contains(node)) continue;
        const shape = drawMark(document.body, note);
        elementMarks.set(note.id, { node, shape, rect: note.rect });
        markObserver.observe(node);
      }
    }
    if (elementMarks.size) markObserver.observe(mainEl);
    placeElementMarks();
  }

  let pendingShape = null;
  function composeMark(anchor, target, rect, preview) {
    const note = {
      kind: "mark", n: state.nextMark, target, rect, tag: "",
      panel: panelScope(zoom.slot(anchor) || anchor).getAttribute("data-panel") || undefined,
    };
    openFloatingComposer(preview.getBoundingClientRect(), note, {
      placeholder: "Add a note or choose a tag",
    });
    pendingShape = preview;
  }

  let marking = false;
  const markToggle = makeButton("Mark", () => setMarking(!marking), "lf-mark-toggle");
  markToggle.title = "Mark an element or drag a box (M)";
  markToggle.setAttribute("aria-keyshortcuts", "m");
  setPressed(markToggle, false);
  const outline = el("span", "lf-mark-outline");
  let hovered = null;

  function highlight(node) {
    if (node === hovered) return;
    hovered = node;
    if (!node) return outline.remove();
    outline.dataset.label = node.closest("[data-region]")?.dataset.region || elementSelector(node);
    document.body.append(outline);
    const bounds = node.getBoundingClientRect();
    positionMark(outline, wholeElement, bounds);
    outline.style.setProperty("--label-width", Math.max(0, innerWidth - bounds.left - 8) + "px");
  }

  function setMarking(active) {
    marking = active;
    setPressed(markToggle, active);
    mainEl.classList.toggle("lf-marking", active);
    highlight(null);
    dismissFloats();
    hideHoverCard();
    clearPendingSelection();
    clearSelection();
  }

  const wholeElement = { x: 0, y: 0, w: 1, h: 1 };

  function markableElement(target) {
    if (!marking || target.closest("img, .lf-capture, .lf-zoom, .lf-gutter-plus, .lf-action-confirm, .lf-image-error")) return null;
    return target.closest(".lf-hl")?.parentElement || target;
  }

  function containingElement(node, start, end) {
    while (node !== mainEl) {
      const b = node.getBoundingClientRect();
      const inside = (p) => p.clientX >= b.left && p.clientX <= b.right && p.clientY >= b.top && p.clientY <= b.bottom;
      if (inside(start) && inside(end)) break;
      node = node.parentElement;
    }
    return node;
  }

  function wireMarks() {
    let start, preview, node, image;
    function cancel() {
      preview?.remove();
      preview = start = null;
    }
    document.addEventListener("keydown", (e) => {
      if (start && e.key === "Escape") {
        e.stopImmediatePropagation();
        cancel();
      }
    }, true);
    mainEl.addEventListener("pointerleave", () => highlight(null));
    mainEl.addEventListener("pointerdown", (e) => {
      if (!marking || e.button !== 0 || !e.isPrimary) return;
      image = e.target.matches("img[data-lf-src]") && e.target.naturalWidth > 0;
      node = image ? e.target : markableElement(e.target);
      if (!node) return;
      e.preventDefault();
      highlight(null);
      dismissFloats();
      clearPendingSelection();
      clearSelection();
      hideHoverCard();
      mainEl.setPointerCapture(e.pointerId);
      start = e;
      preview = el("span", "lf-mark-preview");
      (image ? node.parentElement : document.body).append(preview);
      update(e);
    });

    function update(e) {
      const drag = Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) >= 6;
      if (drag && e.pointerType === "touch") return cancel();
      const anchor = image || !drag ? node : containingElement(node, start, e);
      const bounds = anchor.getBoundingClientRect();
      const rect = image || drag ? normalizedRect(bounds, start, drag ? e : start) : wholeElement;
      positionMark(preview, rect, image ? null : bounds);
      return { anchor, rect };
    }
    mainEl.addEventListener("pointermove", (e) => {
      if (start?.pointerId === e.pointerId) update(e);
      else if (!start && e.pointerType !== "touch" && !floatComposer) highlight(markableElement(e.target));
    });
    mainEl.addEventListener("pointerup", (e) => {
      if (start?.pointerId !== e.pointerId) return;
      const result = update(e);
      if (!result) return;
      const target = image ? { src: node.dataset.lfSrc } : elementTarget(result.anchor);
      composeMark(result.anchor, target, result.rect, preview);
      preview = start = null;
    });
    mainEl.addEventListener("lostpointercapture", cancel);
    // A mark on a link, panel switch or action must never activate it.
    mainEl.addEventListener("click", (e) => {
      if (marking && (markableElement(e.target) || e.target.matches("img[data-lf-src]"))) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    }, true);
    mainEl.addEventListener("scroll", placeElementMarks, true);
    window.addEventListener("resize", () => {
      highlight(null);
      placeElementMarks();
    });
    mainEl.addEventListener("toggle", placeElementMarks, true);
  }

  function drawComposite(src, notes) {
    const img = captures.get(src)?.find((image) => image.isConnected && image.naturalWidth);
    if (!img) throw new Error("Cannot render " + src + ". Rebuild with lf page build.");
    const scale = Math.min(1, 2048 / Math.max(img.naturalWidth, img.naturalHeight));
    const width = Math.max(1, Math.round(img.naturalWidth * scale));
    const height = Math.max(1, Math.round(img.naturalHeight * scale));
    const canvas = el("canvas", { width, height });
    const ctx = canvas.getContext("2d");
    const ink = "#8b1e2d";
    const size = Math.max(18, Math.round(Math.max(width, height) / 52));
    const stroke = Math.round(size / 10);
    ctx.drawImage(img, 0, 0, width, height);
    ctx.font = "bold " + Math.round(size * 0.68) + "px sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    for (const { rect } of notes) {
      if (!rect.w && !rect.h) continue;
      for (const [color, lineWidth] of [["white", stroke + 2], [ink, stroke]]) {
        ctx.strokeStyle = color;
        ctx.lineWidth = lineWidth;
        ctx.strokeRect(rect.x * width, rect.y * height, rect.w * width, rect.h * height);
      }
    }
    for (const { n, rect } of notes) {
      const w = Math.max(size, Math.ceil(ctx.measureText(String(n)).width) + 6);
      const x = Math.max(1, Math.min(width - w - 1, Math.round(rect.x * width - w / 2)));
      const y = Math.max(1, Math.min(height - size - 1, Math.round(rect.y * height - size / 2)));
      ctx.fillStyle = "white";
      ctx.fillRect(x - 1, y - 1, w + 2, size + 2);
      ctx.fillStyle = ink;
      ctx.fillRect(x, y, w, size);
      ctx.fillStyle = "white";
      ctx.fillText(String(n), x + w / 2, y + size / 2);
    }
    return { name: shortPath(src).replace(/\.[^.]+$/, "").slice(0, 57) + "-marked", canvas };
  }

  async function sendReview(notes, message) {
    const paths = [];
    for (const [src, marks] of imageMarks(notes)) {
      const img = captures.get(src)?.find((image) => image.isConnected);
      const unavailable = "Cannot render " + src + ". Rebuild with lf page build.";
      try {
        await img.decode();
      } catch (_) {
        throw new Error(unavailable);
      }
      const { name, canvas } = drawComposite(src, marks);
      const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
      canvas.width = canvas.height = 0;
      if (!blob) throw new Error(unavailable);
      const url = loopbackPath() + "/attachments?name=" + encodeURIComponent(name);
      const response = await fetch(url, { method: "POST", body: blob, mode: "same-origin", redirect: "error" });
      if (response.status === 429) throw new Error("64 images saved. Reopen with lf page show " + pagePath);
      if (!response.ok) throw new Error("Cannot attach " + src + " (HTTP " + response.status + ").");
      const { path } = await response.json();
      paths.push(path);
    }
    const operation = buildSteerOperation([...paths, message].join("\n\n"));
    return formatReceipt(operation.kind, await sendOperation(operation, randomId()));
  }

  // --- Floating selection pill, composer, and hover cards (1c) ---

  let floatPill = null;
  let floatComposer = null;
  let pendingSelection = null; // { scope, range, rect, section, quote, match }
  let hoverCardEl = null;
  let hoverHideTimer = null;

  function dismissFloatPill() {
    if (floatPill) {
      floatPill.remove();
      floatPill = null;
    }
  }

  function clearPendingSelection() {
    pendingSelection = null;
    dismissFloatPill();
  }

  function dismissFloatComposer() {
    pendingShape?.remove();
    pendingShape = null;
    if (floatComposer) {
      floatComposer.remove();
      floatComposer = null;
    }
    mainEl.querySelectorAll("tr.lf-code-row.lf-row-selecting").forEach((tr) => {
      tr.classList.remove("lf-row-selecting");
    });
  }

  function dismissFloats() {
    dismissFloatPill();
    dismissFloatComposer();
  }

  function hideHoverCard() {
    clearTimeout(hoverHideTimer);
    if (hoverCardEl) {
      hoverCardEl.remove();
      hoverCardEl = null;
    }
  }

  function clampFixedBox(box, rect, preferAbove) {
    const w = box.offsetWidth;
    const h = box.offsetHeight;
    const dockAllowance = desktopHandler ? 12 : 96;
    let top;
    if (preferAbove) {
      top = rect.top - h - 8;
      if (top < 8) top = Math.min(window.innerHeight - h - dockAllowance, rect.bottom + 8);
    } else {
      top = rect.bottom + 8;
      if (top + h > window.innerHeight - dockAllowance) {
        top = Math.max(8, rect.top - h - 8);
      }
    }
    top = Math.max(8, Math.min(window.innerHeight - h - 8, top));
    const centered = preferAbove ? rect.left + rect.width / 2 - w / 2 : rect.left;
    const left = Math.max(8, Math.min(window.innerWidth - w - 8, centered));
    box.style.top = top + "px";
    box.style.left = left + "px";
  }

  function buildNoteEditor(note, { placeholder, onSave, onCancel, stopProp }) {
    const draft = { ...note };
    const ta = el("textarea", { rows: 2, placeholder, value: draft.text || "" });
    const commit = () => {
      draft.text = oneLine(ta.value);
      if (draft.text || draft.tag) onSave(draft);
    };
    const onKey = (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        commit();
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    };
    ta.addEventListener("keydown", onKey);
    const wrap = (fn) => (e) => {
      if (stopProp) e.stopPropagation();
      fn();
    };
    const save = makeButton("Save ⌘↩", wrap(commit), "lf-btn-accent");
    const actionsEl = el(
      "div",
      "lf-card-actions",
      makeButton("Cancel", wrap(onCancel), "lf-btn-quiet"),
      save
    );
    const fields = [ta];
    if (draft.kind === "mark") {
      const tags = el("div", "lf-mark-tags");
      tags.addEventListener("keydown", onKey);
      const update = () => {
        save.disabled = !draft.tag && !oneLine(ta.value);
        for (const button of tags.children) setPressed(button, draft.tag === button.textContent);
      };
      for (const label of markTags) {
        tags.append(makeButton(label, wrap(() => {
          draft.tag = label === draft.tag ? "" : label;
          update();
        }), "lf-btn-quiet"));
      }
      ta.addEventListener("input", update);
      update();
      fields.push(tags);
    }
    fields.push(actionsEl);
    return { ta, fields };
  }

  function showFloatPill(rect, buttons) {
    dismissFloatPill();
    floatPill = el("div", "lf-float-pill");
    buttons.forEach((b, idx) => {
      if (idx > 0) floatPill.append(el("span", "lf-float-pill-sep"));
      floatPill.append(
        el("button", {
          type: "button",
          text: b.label,
          on: {
            mousedown: (e) => e.preventDefault(),
            click: () => {
              dismissFloatPill();
              b.onClick();
            },
          },
        })
      );
    });
    document.body.append(floatPill);
    clampFixedBox(floatPill, rect, true);
  }

  function proseNote({ scope, range, section, quote, match }) {
    return {
      kind: "prose",
      panel: scope.getAttribute("data-panel") || undefined,
      section, quote, match,
      occurrence: findOccurrenceForRange(scope, range, match),
    };
  }

  function openFloatingComposer(rect, note, { selectedRows = [], placeholder = "Add comment… (⌘↩ to save)" } = {}) {
    dismissFloats();
    hideHoverCard();
    for (const tr of selectedRows) tr.classList.add("lf-row-selecting");

    const { ta, fields } = buildNoteEditor(note, {
      placeholder,
      onSave: (draft) => {
        dismissFloatComposer();
        saveNote(draft);
      },
      onCancel: dismissFloatComposer,
    });

    floatComposer = el(
      "div",
      "lf-float-composer",
      el("div", { cls: "lf-anchor-quote", text: formatNoteAnchorLabel(note) }),
      ...fields
    );
    document.body.append(floatComposer);
    clampFixedBox(floatComposer, rect, false);
    focusEnd(ta);
  }

  function showHoverCard(targetEl, note) {
    if (floatComposer) return;
    hideHoverCard();

    const editBtn = makeButton("Edit", () => {
      const r = targetEl.getBoundingClientRect();
      hideHoverCard();
      openFloatingComposer(r, note);
    }, "lf-btn-quiet");

    hoverCardEl = el(
      "div",
      {
        cls: "lf-hover-card",
        on: {
          mouseenter: () => clearTimeout(hoverHideTimer),
          mouseleave: () => {
            hoverHideTimer = setTimeout(hideHoverCard, 200);
          },
        },
      },
      el("div", { cls: "lf-anchor-quote", text: formatNoteAnchorLabel(note) }),
      el("div", { cls: "lf-card-body", text: note.text }),
      el("div", "lf-card-actions", editBtn, makeButton("Delete", () => deleteNote(note.id), "lf-btn-quiet"))
    );
    document.body.append(hoverCardEl);
    clampFixedBox(hoverCardEl, targetEl.getBoundingClientRect(), false);
  }

  function wireSelectionNotes() {
    document.addEventListener("mouseup", (event) => {
      if (
        event.target.closest(
          ".lf-float-pill, .lf-float-composer, .lf-hover-card, .lf-sidebar, .lf-zoom, .lf-dock, .lf-comments-toggle, button, textarea, input, .lf-action-confirm, td.lf-ln"
        )
      ) {
        return;
      }

      const sel = window.getSelection();
      if (!sel || sel.isCollapsed) return clearPendingSelection();
      const quote = oneLine(sel.toString());
      if (!quote) return clearPendingSelection();

      const range = sel.getRangeAt(0).cloneRange();
      const containerEl =
        range.commonAncestorContainer.nodeType === 1
          ? range.commonAncestorContainer
          : range.commonAncestorContainer.parentElement;
      if (!containerEl || !mainEl.contains(containerEl)) return clearPendingSelection();

      const scope = panelScope(containerEl);
      if (panelScope(range.startContainer) !== scope || panelScope(range.endContainer) !== scope) {
        return clearPendingSelection();
      }

      const selInfo = {
        scope,
        range,
        rect: range.getBoundingClientRect(),
        section: nearestSection(containerEl),
        quote: quote.slice(0, 140),
        match: quote.slice(0, 240),
      };
      pendingSelection = selInfo;

      showFloatPill(selInfo.rect, [
        { label: "Comment (c)", onClick: () => openFloatingComposer(selInfo.rect, proseNote(selInfo)) },
        { label: "Flag", onClick: () => saveNote({ ...proseNote(selInfo), text: "Flagged for follow-up" }) },
        {
          label: "Copy",
          onClick: () => {
            copyText(quote).catch(() => {});
            pendingSelection = null;
            clearSelection();
          },
        },
      ]);
    });

    document.addEventListener("mousedown", (event) => {
      zoom.dismissingComposer(!!floatComposer);
      if (
        floatComposer &&
        !floatComposer.contains(event.target) &&
        !event.target.closest(".lf-float-pill, .lf-gutter-plus, td.lf-ln")
      ) {
        dismissFloatComposer();
      }
    });

    document.addEventListener("mouseover", (event) => {
      if (marking && !event.target.closest(".lf-mark-number")) return;
      const hl = event.target.closest("[data-lf-note-id]");
      if (hl) {
        const note = state.notes.find((n) => n.id === hl.getAttribute("data-lf-note-id"));
        if (note) showHoverCard(hl, note);
        return;
      }
      const lnCell = event.target.closest("tr.lf-code-row.lf-row-has-note td.lf-ln");
      if (lnCell) {
        const tr = lnCell.closest("tr.lf-code-row");
        const firstId = (tr.getAttribute("data-lf-line-note-ids") || "").split(",")[0];
        const note = firstId ? state.notes.find((n) => n.id === firstId) : null;
        if (note) showHoverCard(lnCell, note);
      }
    });

    document.addEventListener("mouseout", (event) => {
      if (event.target.closest("[data-lf-note-id], tr.lf-code-row.lf-row-has-note td.lf-ln")) {
        hoverHideTimer = setTimeout(hideHoverCard, 220);
      }
    });

    mainEl.addEventListener("click", (event) => {
      const hl = event.target.closest(".lf-hl[data-lf-note-id]");
      if (!hl) return;
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed) return;
      openSidebar(hl.getAttribute("data-lf-note-id"));
    });
  }

  // --- Diff & file gutter `+` and Shift+click line ranges (2a) ---

  let lastGutterAnchor = null; // { block, newLine, oldLine }

  function rowLineInfo(tr) {
    const n = tr.getAttribute("data-line");
    const o = tr.getAttribute("data-old-line");
    const newLine = n !== null && n !== "" ? Number(n) : null;
    const oldLine = o !== null && o !== "" ? Number(o) : null;
    return newLine !== null || oldLine !== null ? { newLine, oldLine } : null;
  }

  function wireCodeBlocks() {
    mainEl.querySelectorAll(".lf-codeblock[data-path]").forEach((block) => {
      const path = block.getAttribute("data-path") || "";
      if (!path) return;

      block.querySelectorAll("tr.lf-code-row").forEach((tr) => {
        const info = rowLineInfo(tr);
        if (!info) return;
        const firstLn = tr.querySelector("td.lf-ln");
        if (!firstLn || firstLn.querySelector(".lf-gutter-plus")) return;
        const label = info.newLine !== null ? "line " + info.newLine : "old line " + info.oldLine;
        firstLn.insertBefore(
          el("button", {
            type: "button",
            cls: "lf-gutter-plus",
            text: "+",
            title: "Comment on " + label + " (Shift+click for range)",
            attrs: { "aria-label": "Comment on " + path + " " + label },
          }),
          firstLn.firstChild
        );
      });

      block.addEventListener("mousedown", (event) => {
        if (event.shiftKey && event.target.closest("td.lf-ln")) event.preventDefault();
      });

      block.addEventListener("click", (event) => {
        const trigger = event.target.closest(".lf-gutter-plus, td.lf-ln");
        if (!trigger) return;
        const tr = trigger.closest("tr.lf-code-row");
        const info = tr && rowLineInfo(tr);
        if (!info) return;
        event.preventDefault();
        dismissFloatPill();
        hideHoverCard();

        let rangeSide = info.newLine !== null ? "new" : "old";
        let lineStart = info.newLine !== null ? info.newLine : info.oldLine;
        let lineEnd = lineStart;

        if (event.shiftKey && lastGutterAnchor && lastGutterAnchor.block === block) {
          if (lastGutterAnchor.newLine !== null && info.newLine !== null) {
            rangeSide = "new";
            lineStart = Math.min(lastGutterAnchor.newLine, info.newLine);
            lineEnd = Math.max(lastGutterAnchor.newLine, info.newLine);
          } else if (lastGutterAnchor.oldLine !== null && info.oldLine !== null) {
            rangeSide = "old";
            lineStart = Math.min(lastGutterAnchor.oldLine, info.oldLine);
            lineEnd = Math.max(lastGutterAnchor.oldLine, info.oldLine);
          }
        }
        lastGutterAnchor = { block, newLine: info.newLine, oldLine: info.oldLine };

        const panel = panelScope(block).getAttribute("data-panel") || undefined;
        const previewNote = { kind: "line", panel, path, side: rangeSide, lineStart, lineEnd };
        const selectedRows = rowsForLineNote(previewNote);
        // Span the whole range so a composer that flips above it never covers it.
        const firstRect = (selectedRows[0] || tr).getBoundingClientRect();
        const anchorRow = selectedRows[selectedRows.length - 1] || tr;
        const rowRect = anchorRow.getBoundingClientRect();
        const codeCell = anchorRow.lastElementChild;
        const codeLeft = codeCell ? codeCell.getBoundingClientRect().left : rowRect.left + 110;
        const composerRect = {
          top: firstRect.top,
          bottom: rowRect.bottom,
          left: codeLeft + 12,
          right: rowRect.right,
          width: Math.max(0, rowRect.right - codeLeft - 12),
        };

        openFloatingComposer(composerRect, previewNote, {
          placeholder: lineStart === lineEnd ? "Add comment… (Shift+click another line for range, ⌘↩ to save)" : undefined,
          selectedRows: selectedRows.length ? selectedRows : [tr],
        });
      });
    });
  }

  // --- Collapsible slide-over Comments sidebar (1c) ---

  let commentsToggleBtn = null;
  let commentsCountEl = null;
  let sidebarEl = null;
  let sidebarTitleEl = null;
  let sidebarListEl = null;
  let sidebarOpen = false;
  let sidebarEditingId = null;

  function closeSidebar() {
    sidebarOpen = false;
    sidebarEditingId = null;
    renderSidebar();
  }

  function ensureSidebar() {
    if (sidebarEl) return;

    commentsCountEl = el("span", { cls: "lf-comments-count", hidden: true });
    commentsToggleBtn = el(
      "button",
      {
        type: "button",
        cls: "lf-comments-toggle",
        on: {
          click: () => {
            sidebarOpen = !sidebarOpen;
            renderSidebar();
          },
        },
      },
      el("span", { text: "Comments" }),
      commentsCountEl
    );

    sidebarTitleEl = el("span");
    sidebarListEl = el("div", "lf-sidebar-list");
    sidebarEl = el(
      "aside",
      { cls: "lf-sidebar", attrs: { "aria-label": "Comments sidebar" } },
      el("div", "lf-sidebar-head", sidebarTitleEl, makeButton("Close", closeSidebar, "lf-btn-quiet")),
      sidebarListEl
    );
    document.body.append(el("div", "lf-review-tools", markToggle, commentsToggleBtn), sidebarEl);
  }

  function openSidebar(focusNoteId) {
    ensureSidebar();
    sidebarOpen = true;
    renderSidebar();
    if (focusNoteId && sidebarListEl) {
      const card = sidebarListEl.querySelector('[data-lf-sidebar-note="' + CSS.escape(focusNoteId) + '"]');
      if (card) pulseElement(card);
    }
  }

  function renderSidebar() {
    ensureSidebar();
    const ordered = notesInDocumentOrder();
    const count = ordered.length;

    commentsCountEl.textContent = String(count);
    commentsCountEl.hidden = count === 0;
    commentsToggleBtn.classList.toggle("has-notes", count > 0);
    commentsToggleBtn.setAttribute("aria-expanded", sidebarOpen ? "true" : "false");

    sidebarEl.classList.toggle("is-open", sidebarOpen);
    sidebarTitleEl.textContent = count > 0 ? "Comments (" + count + ")" : "Comments";

    sidebarListEl.innerHTML = "";
    if (!count) {
      sidebarListEl.append(
        el("div", {
          cls: "lf-sidebar-empty",
          text: "Select text, click + on a code line, or use Mark to leave a comment.",
        })
      );
      return;
    }

    for (const note of ordered) {
      const item = el(
        "div",
        {
          cls: "lf-sidebar-item",
          attrs: { "data-lf-sidebar-note": note.id },
          on: {
            click: (e) => {
              if (!e.target.closest("button, textarea")) jumpToNote(note);
            },
          },
        },
        el("div", { cls: "lf-anchor-quote", text: formatNoteAnchorLabel(note) })
      );

      if (sidebarEditingId === note.id) {
        const { ta, fields } = buildNoteEditor(note, {
          placeholder: "Edit comment… (⌘↩ to save)",
          stopProp: true,
          onSave: saveNote,
          onCancel: () => {
            sidebarEditingId = null;
            renderSidebar();
          },
        });
        item.append(...fields);
        setTimeout(() => focusEnd(ta), 0);
      } else {
        item.append(
          el("div", { cls: "lf-card-body", text: note.text }),
          el(
            "div",
            "lf-card-actions",
            makeButton(
              "Edit",
              (e) => {
                e.stopPropagation();
                sidebarEditingId = note.id;
                renderSidebar();
              },
              "lf-btn-quiet"
            ),
            makeButton(
              "Delete",
              (e) => {
                e.stopPropagation();
                deleteNote(note.id);
              },
              "lf-btn-quiet"
            )
          )
        );
      }
      sidebarListEl.append(item);
    }
  }

  // --- Browser T3 Code attached-chip composer dock (3b; hidden in Desktop) ---

  let dockEl = null;
  let dockChipsEl = null;
  let dockPreviewEl = null;
  let dockStatusEl = null;
  let dockOverallInput = null;
  let dockPreviewBtn = null;
  let dockClearBtn = null;
  let dockSendBtn = null;
  let dockPreviewOpen = false;
  let statusText = "";
  let statusKind = "";

  function setStatus(text, kind) {
    statusText = text;
    statusKind = kind || "";
  }

  function steerTargetLabel() {
    if (work.kind === "task" && work.issue) return work.issue;
    if (work.kind === "wave" && work.wave) return "wave " + work.wave;
    if (work.kind === "session" && work.session) return "session";
    return "repository";
  }

  function buildSteerOperation(message) {
    return {
      kind: "steer.send",
      sender_session_id: null,
      target: stamp.steer,
      body: message,
      delivery: "immediate",
      work_id: null,
      machine: null,
    };
  }

  function copyText(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text);
    }
    return new Promise((resolve, reject) => {
      const ta = el("textarea", { value: text });
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.append(ta);
      ta.select();
      try {
        if (document.execCommand("copy")) resolve();
        else reject(new Error("Clipboard is unavailable"));
      } catch (err) {
        reject(err);
      } finally {
        ta.remove();
      }
    });
  }

  // Drop unsent drafts while keeping rendered receipts; mark receipts reported only after a reply is sent.
  function clearDrafts(options) {
    const markReported = Boolean(options && options.markReported);
    const persist = !options || options.persist !== false;
    const receipts = markReported
      ? state.receipts.map((r) => Object.assign({}, r, { reported: true }))
      : state.receipts.slice();
    state = { ...emptyState(), nextMark: state.nextMark, receipts };
    sidebarEditingId = null;
    hideHoverCard();
    refresh(persist);
  }

  function submitReply() {
    if (desktopHandler || sendingReply) return;
    const items = queueItems();
    if (!items.length) return;
    const message = formatReplyMessage(items);

    if (hostMode === "loopback") {
      // Retain edits made after the send, including receipts from actions
      // that finish while the steer is in flight.
      const sent = {
        notes: new Set(state.notes),
        choices: { ...state.choices },
        multiselects: { ...state.multiselects },
        questions: { ...state.questions },
        offlineActions: new Set(state.offlineActions),
        overall: state.overall,
        receipts: new Set(state.receipts),
      };
      sendingReply = true;
      setStatus("Sending…", "");
      renderDock();
      sendReview(sent.notes, message).then(
        (receiptText) => {
          sendingReply = false;
          state.notes = state.notes.filter((note) => !sent.notes.has(note));
          state.offlineActions = state.offlineActions.filter((action) => !sent.offlineActions.has(action));
          for (const group of ["choices", "multiselects", "questions"]) {
            for (const [key, value] of Object.entries(sent[group])) {
              if (state[group][key] === value) delete state[group][key];
            }
          }
          if (state.overall === sent.overall) state.overall = "";
          for (const receipt of state.receipts) {
            if (sent.receipts.has(receipt)) receipt.reported = true;
          }
          setStatus(receiptText, "ok");
          saveState();
          refresh(false);
        },
        (err) => {
          sendingReply = false;
          setStatus(errorMessage(err), "error");
          renderDock();
        }
      );
      return;
    }

    const marked = state.notes.some(isImageMark);
    copyText(message).then(
      () => {
        setStatus(marked
          ? "Copied reply (marked-up images not attached — run lf page show " + pagePath + ")"
          : serverDisconnected ? "Copied reply (server disconnected)" : "Copied reply", "ok");
        renderDock();
      },
      (err) => {
        setStatus("Copy failed: " + errorMessage(err), "error");
        renderDock();
      }
    );
  }

  function ensureDock() {
    if (desktopHandler || dockEl) return;

    dockChipsEl = el("div", "lf-dock-chips");
    dockPreviewEl = el("div", { cls: "lf-dock-preview", hidden: true });
    dockStatusEl = el("div", { cls: "lf-dock-status", hidden: true });

    dockOverallInput = el("input", {
      type: "text",
      cls: "lf-dock-input",
      placeholder: "Overall direction (optional)…",
      attrs: { "aria-label": "Overall direction" },
      on: {
        input: () => {
          state.overall = dockOverallInput.value;
          setStatus("", "");
          saveState();
          updateDockMeta();
        },
      },
    });

    dockPreviewBtn = makeButton("Preview", () => {
      dockPreviewOpen = !dockPreviewOpen;
      updateDockMeta();
    }, "lf-btn-quiet");
    dockClearBtn = makeButton("Clear", () => clearDrafts({ markReported: false }), "lf-btn-quiet");
    dockSendBtn = makeButton("", submitReply, "lf-btn-accent");

    dockEl = el(
      "div",
      "lf-dock",
      dockChipsEl,
      dockPreviewEl,
      dockStatusEl,
      el("div", "lf-dock-row", dockOverallInput, el("div", "lf-dock-actions", dockPreviewBtn, dockClearBtn, dockSendBtn))
    );
    document.body.append(dockEl);
    // Reserve the dock's height below the page so the last control stays reachable.
    new ResizeObserver(() => {
      document.documentElement.style.setProperty("--lf-dock-room", dockEl.offsetHeight + 40 + "px");
    }).observe(dockEl);
  }

  function updateDockMeta(entries) {
    if (desktopHandler || !dockEl) return;
    const items = queueItems(entries);
    const hasItems = items.length > 0;

    if (dockOverallInput.value !== state.overall) dockOverallInput.value = state.overall;

    dockPreviewBtn.hidden = !hasItems;
    setPressed(dockPreviewBtn, dockPreviewOpen && hasItems);
    dockClearBtn.hidden = !hasItems;

    dockSendBtn.disabled = !hasItems || sendingReply;
    dockSendBtn.textContent =
      hostMode === "loopback" ? "Steer " + steerTargetLabel() + " ⌘↩" : "Copy reply ⌘↩";

    dockPreviewEl.hidden = !(dockPreviewOpen && hasItems);
    if (dockPreviewOpen && hasItems) dockPreviewEl.textContent = formatReplyMessage(items);

    dockStatusEl.hidden = !statusText;
    if (statusText) {
      dockStatusEl.textContent = statusText;
      dockStatusEl.className =
        "lf-dock-status" + (statusKind === "error" ? " is-error" : statusKind === "ok" ? " is-ok" : "");
    }
  }

  function renderDock() {
    if (desktopHandler) return;
    ensureDock();

    const entries = queueEntries();
    dockChipsEl.innerHTML = "";
    dockChipsEl.hidden = entries.length === 0;
    for (const entry of entries) {
      dockChipsEl.append(
        el(
          "span",
          { cls: "lf-chip", title: entry.title, on: { click: () => entry.jump() } },
          el("span", { cls: "lf-chip-tag tag-" + entry.tag, text: entry.tag[0].toUpperCase() + entry.tag.slice(1) }),
          el("span", { cls: "lf-chip-text", text: entry.summary }),
          el("button", {
            type: "button",
            cls: "lf-chip-x",
            text: "×",
            title: "Remove",
            attrs: { "aria-label": "Remove " + entry.tag },
            on: {
              click: (e) => {
                e.stopPropagation();
                entry.remove();
              },
            },
          })
        )
      );
    }

    updateDockMeta(entries);
  }

  // --- Global keyboard shortcuts ---

  document.addEventListener("keydown", (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
      if (floatComposer && floatComposer.contains(document.activeElement)) return;
      if (sidebarEl && sidebarEl.contains(document.activeElement) && document.activeElement.tagName === "TEXTAREA") {
        return;
      }
      if (!desktopHandler && queueItems().length > 0) {
        event.preventDefault();
        submitReply();
      }
      return;
    }

    if (event.key === "Escape") {
      if (floatComposer || floatPill) {
        dismissFloats();
        hideHoverCard();
      } else if (sidebarOpen) {
        closeSidebar();
      } else if (marking) {
        setMarking(false);
      } else {
        hideHoverCard();
        zoom.close();
      }
      return;
    }

    if (!floatComposer) zoom.onKey(event);
    if (
      !event.metaKey &&
      !event.ctrlKey &&
      !event.altKey &&
      !event.repeat &&
      !event.isComposing &&
      !event.target.closest("input, textarea, select, [contenteditable]")
    ) {
      if (event.key.toLowerCase() === "m") {
        event.preventDefault();
        setMarking(!marking);
        return;
      }
      if (event.key.toLowerCase() !== "c" || !pendingSelection) return;
      event.preventDefault();
      const selInfo = pendingSelection;
      dismissFloatPill();
      openFloatingComposer(selInfo.rect, proseNote(selInfo));
    }
  });

  loadImages();
  wireControls();
  wireCodeBlocks();
  wireSelectionNotes();
  wireMarks();
  renderSidebar();

  if (desktopHandler) {
    try {
      const reply = desktopHandler.postMessage({
        type: "ready",
        build_id: buildId,
      });
      if (reply && typeof reply.then === "function") {
        reply.then((loaded) => applyState(loaded), () => {});
      }
    } catch (_) {}
  } else {
    renderDock();
    loadBrowserState();
    connectLoopback();
  }
})();
