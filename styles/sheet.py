from playwright.sync_api import sync_playwright
from pathlib import Path
root=Path(__file__).resolve().parent
with sync_playwright() as pw:
 b=pw.chromium.launch()
 for width in (1440,390):
  paths=sorted(root.glob(f'*{width}-*.png'))
  cols,size=(3,490) if width==1440 else (5,300)
  p=b.new_page(viewport={'width':cols*size,'height':100})
  p.goto(root.as_uri()+'/')
  p.set_content('<style>body{margin:0;display:grid;grid-template-columns:repeat('+str(cols)+',1fr)}img{width:100%;outline:1px solid #888}</style>'+''.join(f'<img src="{x.as_uri()}">' for x in paths))
  p.screenshot(path=root/f'sheet{width}.png',full_page=True)
  p.close()
 b.close()
