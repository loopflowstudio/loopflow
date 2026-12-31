exec(open('../.lf/scratch/styles/probe.py').read().split('with contextmanager')[0])
import subprocess
original=subprocess.check_output(['git','show','HEAD:website/static/style.css']).decode()
with contextmanager(server.__wrapped__)() as base, sync_playwright() as pw:
 b=pw.chromium.launch()
 for mode in ['before','after']:
  p=b.new_page(viewport={'width':390,'height':844})
  if mode=='before':
   p.route('**/static/style.css*',lambda r:r.fulfill(body=(out/'pico.css').read_text()+':root{--pico-font-size:100%;}'+original,content_type='text/css'))
  p.goto(base+'/docs/surfaces')
  p.evaluate('document.fonts.ready')
  print(mode,p.evaluate("""() => [...document.querySelectorAll('body, .docs-content, .docs-content *')].filter(e=>e.scrollWidth>e.clientWidth+1&&e.clientWidth&&getComputedStyle(e).overflowX!=='auto').map(e=>[e.tagName,e.className,e.scrollWidth-e.clientWidth,e.innerText.slice(0,75)])""")[:12])
  p.close()
 b.close()
