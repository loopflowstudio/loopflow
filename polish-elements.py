from pathlib import Path
path=Path('rust/loopflow-definitions/src/builtins/page/runtime.js')
s=path.read_text()
def replace(a,b):
    global s
    assert a in s,a
    s=s.replace(a,b)
replace('      let part = tag;','      let part = tag === "span" ? "span:not(.lf-hl)" : tag;')
replace('        part += tag ===', '        part = tag + (tag ===')
replace('":nth-of-type(" + i + ")";', '":nth-of-type(" + i + ")");')
replace('    const id = node.id', '    const id = node.id')
replace('      const id = node.id && "#" + CSS.escape(node.id);\n      if (id && document.querySelectorAll(id).length === 1) return [id, ...parts].join(" > ");','''      const id = node.id && "#" + CSS.escape(node.id);
      if (id && document.querySelectorAll(id).length === 1) return [id, ...parts].join(" > ");''')
replace('  function composeMark(layer,', '  function composeMark(anchor,')
replace('panelScope(layer)', 'panelScope(anchor)')
replace('      image = e.target.matches("img[data-lf-src]") && e.target.naturalWidth;', '      image = e.target.matches("img[data-lf-src]") && e.target.naturalWidth > 0;')
replace('    mainEl.addEventListener("pointerleave",', '''    document.addEventListener("keydown", (e) => {
      if (start && e.key === "Escape") {
        e.stopImmediatePropagation();
        cancel();
      }
    }, true);
    mainEl.addEventListener("pointerleave",''')
replace('    if (node === hovered) return;', '    if (node === hovered) return;')
replace('    positionMark(outline, wholeElement, node.getBoundingClientRect());','''    const bounds = node.getBoundingClientRect();
    positionMark(outline, wholeElement, bounds);
    outline.style.setProperty("--label-width", Math.max(0, innerWidth - bounds.left - 8) + "px");''')
replace('      if (floatComposer || floatPill || hoverCardEl) {','      if (floatComposer || floatPill) {')
replace('      } else if (marking) {\n        setMarking(false);\n      }','      } else if (marking) {\n        setMarking(false);\n      } else {\n        hideHoverCard();\n      }')
replace('    if (note.target?.selector) return elementMarks.get(note.id)?.node;', '    if (note.target?.selector) return elementMarks.get(note.id)?.node || null;')
replace('    mainEl.addEventListener("scroll", placeElementMarks, true);','''    mainEl.addEventListener("scroll", placeElementMarks, true);
    window.addEventListener("resize", () => {
      highlight(null);
      placeElementMarks();
    });''')
path.write_text(s)
path=path.with_name('base.css')
s=path.read_text()
replace('  max-width: min(320px, 80vw);', '  max-width: min(320px, var(--label-width));')
path.write_text(s)
