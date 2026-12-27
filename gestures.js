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
    positionMark(outline, wholeElement, node.getBoundingClientRect());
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
    if (!marking || target.closest("img, .lf-capture, .lf-gutter-plus, .lf-action-confirm, .lf-image-error")) return null;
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
    mainEl.addEventListener("pointerleave", () => highlight(null));
    mainEl.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || !e.isPrimary) return;
      image = e.target.matches("img[data-lf-src]") && e.target.naturalWidth;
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
      if (markableElement(e.target) || e.target.matches("img[data-lf-src]")) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    }, true);
    mainEl.addEventListener("scroll", placeElementMarks, true);
    mainEl.addEventListener("toggle", placeElementMarks, true);
  }
