"""Count retained controls with an unambiguous, current recorded reply."""
import json
import re
import sqlite3
from collections import Counter
from pathlib import Path

home = Path.home() / ".lf"
db = sqlite3.connect(f"file:{home}/loopflow.db?mode=ro", uri=True)
start = '<script type="application/json" id="lf-page">'
source = Path("rust/loopflow-storage/src/sqlite/steers.rs").read_text()
query = re.search(r'"(SELECT p.text FROM steers p\s+WHERE \(p.task_id=.*?ORDER BY p.seq)"', source, re.S)[1]
query = query.format(**{
    name: re.search(rf'const {name}: &str = "([^"]+)"', source)[1]
    for name in ("LATEST", "SHARED_SOURCE")
})
for row in db.execute("EXPLAIN QUERY PLAN " + query, ("work",)):
    print(row[3])


def _answer(control, text):
    if control["kind"] == "question":
        return bool(re.split(r"[\r\n]| \([0-9]+\) `| \[already ran:| <!-- loopflow-", text, 1)[0].strip())
    if control["kind"] not in ("choice", "multiselect"):
        return False
    options = sorted(control["options"], key=lambda o: -len(o["reply"]))
    values = set()
    while True:
        for option in options:
            reply = option["reply"]
            if reply and text.startswith(reply):
                rest = text[len(reply):]
                if not rest or rest.startswith(", ") or rest[0].isspace():
                    values.add(option["value"])
                    break
        else:
            return False
        if not rest.startswith(", "):
            return control["kind"] == "multiselect" or len(values) == 1
        text = rest[2:]


def _matched(control, texts):
    prefix = control["reference"]
    if not prefix:
        return False
    for text in texts:
        for occurrence in reversed(list(re.finditer(r"(?<!\S)" + re.escape(prefix), text))):
            if _answer(control, text[occurrence.end():]):
                return True
    return False


pages = with_controls = controls = matched_controls = pages_any = 0
works_with_controls = set()
works_matched = set()
for directory in (home / "review").iterdir():
    work = directory.name
    texts = [r[0] for r in db.execute(query, (work,))][::-1]
    for page in directory.rglob("*.html"):
        html = page.read_text(errors="replace")
        if start not in html:
            continue
        pages += 1
        stamp = json.loads(html.rsplit(start, 1)[1].split("</script>", 1)[0])
        cs = stamp.get("controls") or []
        if not cs:
            continue
        with_controls += 1
        works_with_controls.add(work)
        counts = Counter(c.get("reference") for c in cs)
        controls += len(cs)
        matches = sum(counts[c.get("reference")] == 1 and _matched(c, texts)
                      for c in cs if {"reference", "id", "kind", "options"} <= c.keys())
        matched_controls += matches
        if matches:
            pages_any += 1
            works_matched.add(work)
print("compiled retained pages", pages)
print("pages with stamped controls", with_controls, "in works", len(works_with_controls))
print("controls", controls, "with a recorded reply", matched_controls)
print("pages with any recorded reply", pages_any, "works", len(works_matched))
