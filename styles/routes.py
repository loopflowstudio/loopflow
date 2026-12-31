exec(open('../.lf/scratch/styles/probe.py').read().split('with contextmanager')[0])
import main
paths = ['/','/studio','/etude','/fantasia','/about','/download','/docs','/no-such-page']
paths += ['/docs/'+s for _,s in main.DOCS_NAV if s!='index' and main.doc_path(s)]
paths += [main._architecture_href(s) for s in sorted(main.ARCHITECTURE_SLUGS) if main.doc_path(s)]
with contextmanager(server.__wrapped__)() as base, sync_playwright() as pw:
 b=pw.chromium.launch()
 p=b.new_page(viewport={'width':390,'height':844})
 external=[]
 p.on("request",lambda req: external.append(req.url) if not req.url.startswith(base+"/") else None)
 for path in paths:
  r=p.goto(base+path)
  assert r.status==(404 if path=='/no-such-page' else 200),(path,r.status)
  p.evaluate('document.fonts.ready')
  size=p.evaluate('[document.body.scrollWidth,document.documentElement.scrollWidth]')
  if size!=[390,390]: print('width',path,size)
  if path=='/docs/work':
   pre=p.locator('.docs-content pre').first
   print('block scroll',pre.evaluate('el=>{el.scrollLeft=30;return [getComputedStyle(el).overflowX,el.scrollLeft]}'))
   longest=p.locator('.docs-content p code').evaluate_all('els=>els.reduce((a,b)=>a.innerText.length>b.innerText.length?a:b).innerText')
   p.locator('.docs-content p code').get_by_text(longest,exact=True).first if False else p.locator('.docs-content p code').filter(has_text=longest).first.scroll_into_view_if_needed()
   p.screenshot(path=out/'wrap.png')
 print(len(paths),'routes',len(external),'external requests')
 assert not external
 b.close()
