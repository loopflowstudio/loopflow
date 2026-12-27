from pathlib import Path
p=Path('rust/loopflow-definitions/src/builtins/page/runtime.js')
s=p.read_text()
i=s.index('  function saveState()')
j=s.index('    try {\n      window.localStorage',i)
s=s[:i]+'''  // Only geometry and numbers affect pixels. Typing answers and editing tags
  // must not encode or transfer the same captures on every keystroke.
  function imageShapes(groups) {
    return JSON.stringify(Array.from(groups, ([src, marks]) =>
      [src, marks.map(({ n, rect }) => [n, rect.x, rect.y, rect.w, rect.h])]));
  }

  let syncedShapes = "[]";
  const syncError = el("p", "lf-image-error");

  function saveState() {
    if (desktopHandler) {
      const groups = imageMarks(state.notes);
      const shapes = imageShapes(groups);
      const edit = { type: "sync", build_id: buildId, state, items: queueItems() };
      function failed(error) {
        syncedShapes = null;
        syncError.textContent = "Chat did not receive this edit. " + errorMessage(error);
        document.body.prepend(syncError);
      }
      try {
        // WebKit edits must post in order, before the next input or Send.
        // Mark gestures already require a loaded image.
        if (shapes !== syncedShapes) {
          edit.composites = Array.from(groups, ([src, marks]) => {
            const { name, canvas } = drawComposite(src, marks);
            const url = canvas.toDataURL("image/png");
            canvas.width = canvas.height = 0;
            if (!url.startsWith("data:image/png;base64,")) throw new Error("Cannot render " + src);
            return { src, name, content_base64: url.split(",")[1] };
          });
        }
        const reply = desktopHandler.postMessage(edit);
        syncedShapes = shapes;
        syncError.remove();
        reply?.then((result) => { if (result?.error) failed(result.error); }, failed);
      } catch (error) { failed(error); }
      return;
    }
'''+s[j:]
s=s.replace('    refresh(false);\n  }\n\n  // Desktop calls', '''    if (desktopHandler) syncedShapes = imageShapes(imageMarks(state.notes));
    refresh(false);
  }

  // Desktop calls''')
s=s.replace('  // Desktop calls this with `null` after `ReviewComments.insert(into:)` sends the page\'s items;','  // Desktop applies the remaining state (receipts and numbering) after Send.')
s=s.replace('  // Swift has already updated its stored page state, so don\'t echo a redundant `sync` back.', '  // Swift already owns this state, so do not echo it back.')
s=s.replace('    else clearDrafts({ markReported: true, persist: false });','''    else {
      syncedShapes = "[]";
      clearDrafts({ markReported: true, persist: false });
    }''')
i=s.index('  async function renderComposite')
j=s.index('    const scale =',i)
s=s[:i]+'''  function drawComposite(src, notes) {
    const img = captures.get(src)?.find((image) => image.isConnected && image.naturalWidth);
    if (!img) throw new Error("Cannot render " + src + ". Rebuild with lf page build.");
'''+s[j:]
i=s.index('    const blob = await new Promise((resolve) => canvas.toBlob')
j=s.index('      const url = loopbackPath()',i)
s=s[:i]+'''    return { name: shortPath(src).replace(/\\.[^.]+$/, "").slice(0, 57) + "-marked", canvas };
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
'''+s[j:]
p.write_text(s)
