from pathlib import Path
p=Path("rust/loopflow-definitions/src/builtins/page/runtime.js")
s=p.read_text()
def change(a,b):
    global s
    assert a in s,a
    s=s.replace(a,b)
change('    const groups = new Map();\n','')
change('groups.', 'captures.')
change('      captures.get(src).push(img);','      captures.get(src).push(img);\n      wireImage(img);')
change('img.replaceWith(notice);','img.parentElement.replaceWith(notice);')
change('Notes (prose & diff/file lines)', 'Notes (prose, marks & diff/file lines)')
change('      notes: [],','      notes: [],\n      nextMark: 1,')
change('        notes: Array.isArray', '        nextMark: loaded.nextMark || 1,\n        notes: Array.isArray')
change('    state = emptyState();\n    state.receipts = receipts;', '    state = { ...emptyState(), nextMark: state.nextMark, receipts };')
change('    if (note.kind === "line") return formatLineAnchor(note);','''    if (note.kind === "mark") return markLabel(note) + " " + markTarget(note);
    if (note.kind === "line") return formatLineAnchor(note);''')
change('    return mainEl.querySelector(\'.lf-hl[data-lf-note-id="\' + CSS.escape(note.id) + \'"]\');','''    const scope = panels.get(note.panel) || mainEl;
    return scope.querySelector('[data-lf-note-id="' + CSS.escape(note.id) + '"]');''')
change('function editNote(id, text) {\n    state.notes = state.notes.map((note) => note.id === id ? { ...note, text } : note);','''function editNote(id, text, tag) {
    state.notes = state.notes.map((note) => note.id === id ? { ...note, text, tag } : note);''')
change('      if (note.kind === "line") {\n        const anchor', '''      if (note.kind === "mark") {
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
        const anchor''')
change('    renderHighlights();','    renderHighlights();\n    renderMarks();')
change('      state.notes.map((n) =>','      state.notes.filter((n) => n.kind !== "mark").map((n) =>')
change('    for (const note of state.notes) {\n      if (note.kind === "line")', '    for (const note of state.notes) {\n      if (note.kind === "mark") continue;\n      if (note.kind === "line")')
change('  // --- Floating selection',Path('.lf/scratch/marks.js').read_text()+'  // --- Floating selection')
change('  function dismissFloatComposer() {','''  function dismissFloatComposer() {
    pendingShape?.remove();
    pendingShape = null;''')
change('function buildNoteEditor({ initialText, placeholder','function buildNoteEditor({ initialText, initialTag, placeholder')
change('    const commit = () => {\n      const val = oneLine(ta.value);\n      if (val) onSave(val);','''    let tag = initialTag;
    const commit = () => {
      const val = oneLine(ta.value);
      if (val || tag) onSave(val, tag);''')
change('    const actionsEl = el(\n      "div",\n      "lf-card-actions",','''    const save = makeButton("Save ⌘↩", wrap(commit), "lf-btn-accent");
    const actionsEl = el(
      "div",
      "lf-card-actions",''')
change('      makeButton("Save ⌘↩", wrap(commit), "lf-btn-accent")\n    );\n    return { ta, actionsEl };','''      save
    );
    const fields = [ta];
    if (initialTag !== undefined) {
      const tags = el("div", "lf-mark-tags");
      const update = () => {
        save.disabled = !tag && !oneLine(ta.value);
        for (const button of tags.children) setPressed(button, tag === button.textContent);
      };
      for (const label of markTags) {
        tags.append(makeButton(label, wrap(() => {
          tag = label === tag ? "" : label;
          update();
        }), "lf-btn-quiet"));
      }
      ta.addEventListener("input", update);
      update();
      fields.push(tags);
    }
    fields.push(actionsEl);
    return { ta, fields };''')
change('const { ta, actionsEl } = buildNoteEditor','const { ta, fields } = buildNoteEditor')
change('      initialText: opts.initialText,','      initialText: opts.initialText,\n      initialTag: opts.initialTag,')
change('      onSave: (val) => {\n        dismissFloatComposer();\n        opts.onSave(val);','      onSave: (val, tag) => {\n        dismissFloatComposer();\n        opts.onSave(val, tag);')
change('      ta,\n      actionsEl','      ...fields')
change('item.append(ta, actionsEl);','item.append(...fields);')
change('onSave: (val) => editNote(note.id, val),','initialTag: note.tag,\n        onSave: (val, tag) => editNote(note.id, val, tag),')
change('          initialTag: note.tag,\n        onSave:', '          initialTag: note.tag,\n          onSave:')
change('event.target.closest(".lf-hl[data-lf-note-id]");\n      if (hl)', 'event.target.closest("[data-lf-note-id]");\n      if (hl)')
change('event.target.closest(".lf-hl[data-lf-note-id], tr.', 'event.target.closest("[data-lf-note-id], tr.')
change('      const operation = buildSteerOperation(message);\n      sendOperation(operation, randomId()).then(', '      sendReview(sent.notes, message).then(')
change('setStatus(formatReceipt(operation.kind, result), "ok");','setStatus(formatReceipt("steer.send", result), "ok");')
change('    copyText(message).then(', '    const marked = imageMarks(state.notes).size > 0;\n    copyText(message).then(')
change('        setStatus(serverDisconnected ? "Copied reply (server disconnected)" : "Copied reply", "ok");','''        setStatus(marked
          ? "Copied reply (marked-up images not attached — run lf page show " + pagePath + ")"
          : serverDisconnected ? "Copied reply (server disconnected)" : "Copied reply", "ok");''')
p.write_text(s)
