from pathlib import Path
p=Path('rust/loopflow-definitions/src/builtins/page/runtime.js')
s=p.read_text()
def splice(start,end,new):
    global s
    a=s.index(start)
    s=s[:a]+new+s[s.index(end,a):]
def sub(old,new):
    global s
    assert old in s,old
    s=s.replace(old,new)
splice('      const notice = document.createElement', '    }\n    for (const {src, mime}', '''      img.parentElement.replaceWith(el("p", {
        cls: "lf-image-error",
        text: (img.alt || img.dataset.lfSrc) + " unavailable. Rebuild with lf page build.",
      }));
''')
splice('  function editNote(', '  function queueEntries()', '''  function saveNote(note) {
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

''')
splice('  // Only geometry', '  const syncError', '''  // A saved mark's number and geometry are immutable. Text edits need no PNG.
  function imageMarkIds() {
    return state.notes.filter(isImageMark).map((note) => note.id).join(",");
  }

  let syncedImageIds = "";
''')
sub('      const groups = imageMarks(state.notes);\n      const shapes = imageShapes(groups);','      const ids = imageMarkIds();')
sub('syncedShapes = null','syncedImageIds = null')
sub('if (shapes !== syncedShapes)', 'if (ids !== syncedImageIds)')
sub('Array.from(groups, ([src, marks]) => {','Array.from(imageMarks(state.notes), ([src, marks]) => {')
sub('syncedShapes = shapes','syncedImageIds = ids')
sub('syncedShapes = imageShapes(imageMarks(state.notes))','syncedImageIds = imageMarkIds()')
sub('syncedShapes = "[]"','syncedImageIds = ""')
sub('const marked = imageMarks(state.notes).size > 0;', 'const marked = state.notes.some(isImageMark);')
sub('  function imageMarks(notes) {','''  function isImageMark(note) {
    return note.kind === "mark" && note.target.src;
  }

  function imageMarks(notes) {''')
sub('if (note.kind !== "mark" || !note.target.src) continue;', 'if (!isImageMark(note)) continue;')
sub('    const sig = JSON.stringify(\n      state.notes.filter((n) => n.kind !== "mark").map((n) =>','    const notes = state.notes.filter((note) => note.kind !== "mark");\n    const sig = JSON.stringify(\n      notes.map((n) =>')
sub('    for (const note of state.notes) {\n      if (note.kind === "mark") continue;', '    for (const note of notes) {')
splice('    openFloatingComposer(preview.getBoundingClientRect()', '    pendingShape = preview;', '''    openFloatingComposer(preview.getBoundingClientRect(), note, {
      placeholder: "Add a note or choose a tag",
    });
''')
splice('  function buildNoteEditor(', '    const onKey = (e) => {', '''  function buildNoteEditor(note, { placeholder, onSave, onCancel, stopProp }) {
    const draft = { ...note };
    const ta = el("textarea", { rows: 2, placeholder, value: draft.text || "" });
    const commit = () => {
      draft.text = oneLine(ta.value);
      if (draft.text || draft.tag) onSave(draft);
    };
''')
sub('if (initialTag !== undefined)', 'if (draft.kind === "mark")')
sub('save.disabled = !tag &&', 'save.disabled = !draft.tag &&')
sub('setPressed(button, tag === button.textContent)', 'setPressed(button, draft.tag === button.textContent)')
sub('tag = label === tag ? "" : label;', 'draft.tag = label === draft.tag ? "" : label;')
splice('  function saveProseNote(', '    floatComposer = el(', '''  function proseNote({ scope, range, section, quote, match }) {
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

''')
sub('text: opts.anchorLabel', 'text: formatNoteAnchorLabel(note)')
splice('      openFloatingComposer(r, {', '    }, "lf-btn-quiet");', '      openFloatingComposer(r, note);\n')
sub('openProseComposer(selInfo)', 'openFloatingComposer(selInfo.rect, proseNote(selInfo))')
sub('saveProseNote(selInfo, "Flagged for follow-up")', 'saveNote({ ...proseNote(selInfo), text: "Flagged for follow-up" })')
splice('        openFloatingComposer(composerRect, {', '      });\n    });\n  }\n\n  // --- Collapsible', '''        openFloatingComposer(composerRect, previewNote, {
          placeholder: lineStart === lineEnd ? "Add comment… (Shift+click another line for range, ⌘↩ to save)" : undefined,
          selectedRows: selectedRows.length ? selectedRows : [tr],
        });
''')
splice('        const { ta, fields } = buildNoteEditor({', '          onCancel: () => {', '''        const { ta, fields } = buildNoteEditor(note, {
          placeholder: "Edit comment… (⌘↩ to save)",
          stopProp: true,
          onSave: saveNote,
''')
p.write_text(s)
