from contextlib import contextmanager
from pathlib import Path
from collections import Counter
import sys,json
from playwright.sync_api import sync_playwright
sys.path.insert(0,str(Path.cwd()))
from tests.conftest import server
out=Path(__file__).parent
mode=sys.argv[1]
js="""() => [...document.querySelectorAll('html,body,body *')].map(e=>{
const s=getComputedStyle(e), rect=e.getBoundingClientRect();
return [e.tagName+'.'+e.className, Object.fromEntries('display color backgroundColor fontFamily fontSize fontWeight lineHeight letterSpacing textDecorationLine textTransform whiteSpace listStyleType width height margin padding borderRadius borderTop boxShadow overflowX position verticalAlign textAlign'.split(' ').map(k=>[k,s[k]])), e.clientWidth>0 && e.scrollWidth>e.clientWidth+1 ? e.scrollWidth-e.clientWidth : 0]})"""
with contextmanager(server.__wrapped__)() as base, sync_playwright() as pw:
 b=pw.chromium.launch()
 for w,h in [(1440,900),(390,844)]:
  p=b.new_page(viewport=dict(width=w,height=h), reduced_motion="reduce")
  external=[]
  def route(r):
   u=r.request.url
   if u.startswith(base+"/"): return r.continue_()
   external.append(u)
   if mode=='before' and 'pico.min.css' in u: return r.fulfill(path=out/'pico.css',content_type="text/css")
   r.abort()
  p.route("**/*",route)
  for path in ['/','/studio','/docs','/docs/work','/architecture','/download','/no-such-page']:
   slug=str(w)+path.replace('/','-')
   res=p.goto(base+path)
   assert res.status==(404 if path=='/no-such-page' else 200)
   p.evaluate('document.fonts.ready')
   pico=p.evaluate('getComputedStyle(document.documentElement).getPropertyValue("--pico-font-size")')
   assert bool(pico)==(mode=='before'),(path,pico)
   data=p.evaluate(js)
   (out/(mode+slug+'.json')).write_text(json.dumps(data))
   print(slug,len(data),data[0][2],data[1][2],flush=True)
   if mode=='after':
    assert not external,external
    p.screenshot(path=out/(mode+slug+'.png'))
    old=json.loads((out/('before'+slug+'.json')).read_text())
    diff=Counter()
    for (name,s,ov),(prior,t,prev) in zip(data,old,strict=True):
     assert name==prior
     if ov>prev: print('overflow increase',name,prev,ov)
     for k,v in s.items():
      if v!=t[k]:diff[name,k,t[k],v]+=1
    (out/(slug+'.diff')).write_text('\n'.join(f'{n} {name} {k} {a} => {v}' for (name,k,a,v),n in diff.most_common()))
    if path=='/docs/work':
     heading=p.locator('.docs-content h4').first
     heading.hover()
     p.wait_for_function("document.querySelector('.docs-content h4 .anchor-link') && getComputedStyle(document.querySelector('.docs-content h4 .anchor-link')).opacity > 0",timeout=2000)
     p.screenshot(path=out/('heading'+slug+'.png'))
    if path=='/docs' and w==390:
     p.locator('.docs-nav-disclosure > summary').click()
     p.screenshot(path=out/('nav'+slug+'.png'))
    if path=='/download':
     p.context.grant_permissions(['clipboard-read','clipboard-write'])
     p.locator('.copy-btn').click()
     p.get_by_text("Copied",exact=True).wait_for()
     p.screenshot(path=out/('copied'+slug+'.png'))
  p.close()
 b.close()
