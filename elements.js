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
      let part = tag;
      if (siblings.length > 1) {
        const i = siblings.indexOf(node) + 1;
        part += tag === "span" ? ":nth-child(" + i + " of span:not(.lf-hl))" : ":nth-of-type(" + i + ")";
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
  const elementMarks = new Map();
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
