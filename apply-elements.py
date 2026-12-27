from pathlib import Path
root=Path('rust/loopflow-definitions/src/builtins/page')
path=root/'runtime.js'
s=path.read_text()
def replace(a,b):
    global s
    assert a in s,a
    s=s.replace(a,b)
replace('      wireImage(img);','''      const layer = el("span", "lf-capture");
      img.replaceWith(layer);
      layer.append(img);
      img.draggable = false;''')
replace('      redrawMaps();\n    }\n\n    function select','      redrawMaps();\n      placeElementMarks();\n    }\n\n    function select')
replace('  function noteAnchorElement(note) {','''  function jumpToNote(note) {
    const mark = elementMarks.get(note.id);
    if (mark) revealElement(mark.node);
    pulseElement(mark ? mark.shape : noteAnchorElement(note));
  }

  function noteAnchorElement(note) {
    if (note.target?.selector) return elementMarks.get(note.id)?.node;''')
replace('pulseElement(noteAnchorElement(note))','jumpToNote(note)')
replace('    return "`" + note.target.src + "` " + formatRect(note.rect);','''    const { src, selector, region, label } = note.target;
    if (src) return "`" + src + "` " + formatRect(note.rect);
    const css = "`" + selector + "`";
    const location = region ? '`data-region="' + region + '"` (' + css + ')' : css;
    const box = note.rect.w === 1 && note.rect.h === 1 ? "" : " " + formatRect(note.rect);
    return location + box + (label ? ' “' + label + '”' : "");''')
replace('  function positionMark(shape, { x, y, w, h }) {\n    const pct = (v) => (100 * v) + "%";\n    Object.assign(shape.style, { left: pct(x), top: pct(y), width: pct(w), height: pct(h) });','''  function positionMark(shape, { x, y, w, h }, bounds) {
    const pct = (v) => (100 * v) + "%";
    Object.assign(shape.style, bounds ? {
      left: scrollX + bounds.left + x * bounds.width + "px",
      top: scrollY + bounds.top + y * bounds.height + "px",
      width: w * bounds.width + "px",
      height: h * bounds.height + "px",
    } : { left: pct(x), top: pct(y), width: pct(w), height: pct(h) });''')
replace('    positionMark(shape, note.rect);','    if (note.target.src) positionMark(shape, note.rect);')
replace('    layer.append(shape);','    layer.append(shape);\n    return shape;')
replace(s[s.index('  let lastMarks'):s.index('  let pendingShape')],Path('.lf/scratch/elements.js').read_text()+'\n')
replace(s[s.index('  function wireImage'):s.index('  async function renderComposite')],Path('.lf/scratch/gestures.js').read_text()+'\n')
replace('mainEl.addEventListener("mouseover", (event) => {','document.addEventListener("mouseover", (event) => {\n      if (marking && !event.target.closest(".lf-mark-number")) return;')
replace('mainEl.addEventListener("mouseout", (event) => {','document.addEventListener("mouseout", (event) => {')
replace('    document.body.append(commentsToggleBtn, sidebarEl);','    document.body.append(el("div", "lf-review-tools", markToggle, commentsToggleBtn), sidebarEl);')
replace('No comments yet. Drag across text or click + on a code line to leave one.', 'Select text, click + on a code line, or use Mark to leave a comment.')
replace('      } else if (sidebarOpen) {\n        closeSidebar();','''      } else if (sidebarOpen) {
        closeSidebar();
      } else if (marking) {
        setMarking(false);''')
replace('      event.key.toLowerCase() === "c" &&\n      pendingSelection &&\n      !(document.activeElement && document.activeElement.closest("input, textarea"))\n    ) {','''      !event.repeat &&
      !event.isComposing &&
      !event.target.closest("input, textarea, select, [contenteditable]")
    ) {
      if (event.key.toLowerCase() === "m") {
        event.preventDefault();
        setMarking(!marking);
        return;
      }
      if (event.key.toLowerCase() !== "c" || !pendingSelection) return;''')
replace('  wireSelectionNotes();','  wireSelectionNotes();\n  wireMarks();')
path.write_text(s)
path=root/'base.css'
s=path.read_text()
replace('/* Top-right Comments toggle + collapsible slide-over sidebar */\n.lf-comments-toggle {','''/* Review controls and collapsible slide-over sidebar */
.lf-review-tools {''')
replace('  z-index: 920;\n  display: inline-flex;', '''  z-index: 920;
  display: flex;
  gap: 6px;
}

.lf-review-tools button {
  display: inline-flex;''')
replace('  padding: 5px 11px;\n  border-radius: 999px;\n  border: 1px solid var(--lf-border-strong);\n  background: var(--lf-surface);\n  color: var(--lf-text);', '  padding: 5px 11px;')
replace('  min-width: 18px;\n  height: 18px;\n  padding: 0 5px;\n  border-radius: 999px;\n  background: var(--lf-accent);\n  color: var(--lf-accent-text);\n  font-size: 11px;', '  color: var(--lf-accent-ink);')
replace('/* Visual notes use the capture\'s coordinate space, including after a resize. */','''/* HTML marks float over the document. Image marks scale with the capture. */
.lf-marking, .lf-marking * {
  cursor: crosshair;
  user-select: none;
  -webkit-user-select: none;
}
body > :is(.lf-mark, .lf-mark-preview, .lf-mark-outline) { z-index: 910; }
.lf-mark-outline {
  position: absolute;
  pointer-events: none;
  outline: 1.5px solid var(--lf-accent-ink);
}
.lf-mark-outline::before {
  content: attr(data-label);
  position: absolute;
  bottom: 100%;
  left: 0;
  max-width: min(320px, 80vw);
  padding: 2px 6px;
  background: var(--lf-accent);
  color: var(--lf-accent-text);
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}''')
path.write_text(s)
