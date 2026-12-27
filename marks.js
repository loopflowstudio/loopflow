  // Image marks share the page's note numbers. Repeated views of a capture
  // show the same marks and produce a single attachment.
  const captures = new Map();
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
    return "`" + note.target.src + "` " + formatRect(note.rect);
  }

  function imageMarks(notes) {
    const groups = new Map();
    for (const note of notes) {
      if (note.kind !== "mark" || !note.target.src) continue;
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

  function positionMark(shape, { x, y, w, h }) {
    const pct = (v) => (100 * v) + "%";
    Object.assign(shape.style, { left: pct(x), top: pct(y), width: pct(w), height: pct(h) });
    shape.classList.toggle("is-box", Boolean(w || h));
  }

  function drawMark(layer, note) {
    const shape = el("span", "lf-mark");
    positionMark(shape, note.rect);
    const badge = makeButton(String(note.n), (event) => {
      event.preventDefault();
      event.stopPropagation();
      showHoverCard(badge, note);
    }, "lf-mark-number");
    badge.setAttribute("aria-label", formatNoteAnchorLabel(note));
    badge.dataset.lfNoteId = note.id;
    shape.append(badge);
    layer.append(shape);
  }

  let lastMarks = "";
  function renderMarks() {
    const marks = state.notes.filter((note) => note.kind === "mark");
    const signature = JSON.stringify(marks);
    if (signature === lastMarks) return;
    lastMarks = signature;
    mainEl.querySelectorAll(".lf-mark").forEach((node) => node.remove());
    for (const [src, notes] of imageMarks(marks)) {
      for (const img of captures.get(src) || []) {
        if (!img.isConnected) continue;
        for (const note of notes) drawMark(img.parentElement, note);
      }
    }
  }

  let pendingShape = null;
  function composeMark(layer, target, rect, preview) {
    const note = {
      kind: "mark", n: state.nextMark, target, rect, tag: "",
      panel: panelScope(layer).getAttribute("data-panel") || undefined,
    };
    openFloatingComposer(preview.getBoundingClientRect(), {
      anchorLabel: formatNoteAnchorLabel(note),
      initialTag: "",
      onSave: (text, tag) => {
        state.notes.push({ ...note, id: randomId(), n: state.nextMark++, tag, text });
        refresh(true);
      },
    });
    pendingShape = preview;
  }

  function wireImage(img) {
    const layer = el("span", "lf-capture");
    img.replaceWith(layer);
    layer.append(img);
    img.draggable = false;
    img.addEventListener("click", (e) => e.preventDefault());
    let start, preview;
    function cancel() {
      preview?.remove();
      preview = start = null;
    }
    img.addEventListener("pointerdown", (e) => {
      if (!img.naturalWidth || e.button !== 0 || !e.isPrimary) return;
      e.preventDefault();
      dismissFloats();
      clearPendingSelection();
      clearSelection();
      hideHoverCard();
      img.setPointerCapture(e.pointerId);
      start = e;
      preview = el("span", "lf-mark-preview");
      layer.append(preview);
      positionMark(preview, normalizedRect(img.getBoundingClientRect(), start, start));
    });
    function update(e) {
      const drag = Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) >= 6;
      const rect = normalizedRect(img.getBoundingClientRect(), start, drag ? e : start);
      positionMark(preview, rect);
      return rect;
    }
    img.addEventListener("pointermove", (e) => {
      if (start?.pointerId === e.pointerId && e.pointerType !== "touch") update(e);
    });
    img.addEventListener("pointerup", (e) => {
      if (start?.pointerId !== e.pointerId) return;
      const rect = update(e);
      if (e.pointerType === "touch" && (rect.w || rect.h)) return cancel();
      composeMark(layer, { src: img.dataset.lfSrc }, rect, preview);
      preview = start = null;
    });
    img.addEventListener("lostpointercapture", cancel);
  }

  async function renderComposite(src, notes) {
    const img = captures.get(src)?.find((image) => image.isConnected);
    const unavailable = "Cannot render " + src + ". Rebuild with lf page build.";
    if (!img) throw new Error(unavailable);
    try {
      await img.decode();
    } catch (_) {
      throw new Error(unavailable);
    }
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
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
    canvas.width = canvas.height = 0;
    if (!blob) throw new Error(unavailable);
    return { src, name: shortPath(src).replace(/\.[^.]+$/, "").slice(0, 57) + "-marked", blob };
  }

  async function sendReview(notes, message) {
    const paths = [];
    for (const [src, marks] of imageMarks(notes)) {
      const { name, blob } = await renderComposite(src, marks);
      const url = "/" + location.pathname.split("/")[1] + "/attachments?name=" + encodeURIComponent(name);
      const response = await fetch(url, { method: "POST", body: blob, mode: "same-origin", redirect: "error" });
      if (response.status === 429) throw new Error("64 images saved. Reopen with lf page show " + pagePath);
      if (!response.ok) throw new Error("Cannot attach " + src + " (HTTP " + response.status + ").");
      const { path } = await response.json();
      paths.push(path);
    }
    const operation = buildSteerOperation([...paths, message].join("\n\n"));
    return sendOperation(operation, randomId());
  }

