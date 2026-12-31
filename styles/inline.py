exec(open('../.lf/scratch/styles/probe.py').read().split('with contextmanager')[0])
with contextmanager(server.__wrapped__)() as base, sync_playwright() as pw:
 b=pw.chromium.launch()
 p=b.new_page(viewport={'width':390,'height':844})
 p.goto(base+'/docs/work')
 p.evaluate('document.fonts.ready')
 for css in ('','.docs-content code {display:inline-block; max-width:100%; overflow-wrap:anywhere; line-height:normal; white-space: normal} .docs-content pre code {display:block;white-space:pre;line-height:1.62}'):
  if css: p.add_style_tag(content=css)
  print(p.evaluate("""() => [...document.querySelectorAll('.docs-content, .docs-content p, .docs-content li, .docs-content h4, .docs-content code:not(pre code)')].filter(e=>e.scrollWidth>e.clientWidth+1).map(e=>[e.tagName,e.scrollWidth-e.clientWidth,e.innerText.slice(0,35)])""")[:28])
  print(p.evaluate('document.body.scrollWidth'))
 b.close()
