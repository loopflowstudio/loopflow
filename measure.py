import json, os, re, sqlite3, sys, glob
home = os.path.expanduser("~/.lf")
db = sqlite3.connect(f"file:{home}/loopflow.db?mode=ro", uri=True)
START = '<script type="application/json" id="lf-page">'
pages = with_controls = controls = matched_controls = pages_any = 0
works_with_controls = set(); works_matched = set()
for wdir in glob.glob(f"{home}/review/*"):
    work = os.path.basename(wdir)
    texts = [r[0] for r in db.execute(
        "select text from steers where retracted_at is null and (task_id=?1 or wave_id=?1 or session_id in (select id from agent_sessions where task_id=?1)) order by seq", (work,))]
    for root, _, files in os.walk(wdir):
        for f in files:
            if not f.endswith(".html"): continue
            try: html = open(os.path.join(root, f), encoding="utf8", errors="replace").read()
            except OSError: continue
            if START not in html: continue
            pages += 1
            js = html.rsplit(START, 1)[1].split("</script>", 1)[0]
            try: stamp = json.loads(js)
            except Exception: continue
            cs = stamp.get("controls") or []
            if not cs: continue
            with_controls += 1; works_with_controls.add(work)
            hit = False
            for c in cs:
                controls += 1
                if any(c["reference"] in t for t in texts):
                    matched_controls += 1; hit = True
            if hit: pages_any += 1; works_matched.add(work)
print("compiled retained pages", pages)
print("pages with stamped controls", with_controls, "in works", len(works_with_controls))
print("controls", controls, "with a recorded reply", matched_controls)
print("pages with any recorded reply", pages_any, "works", len(works_matched))
print("steers per source prefix among works with controls:")
for w in list(works_with_controls)[:400]:
    pass
n = db.execute("select count(*) from steers where task_id in (%s)" % ",".join("?"*len(works_with_controls)), list(works_with_controls)).fetchone()[0]
print("task steers on those works", n)
for row in db.execute("select substr(source,1,12), count(*) from steers where task_id in (%s) group by 1 order by 2 desc limit 8" % ",".join("?"*len(works_with_controls)), list(works_with_controls)):
    print("  ", row)
