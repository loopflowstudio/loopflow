const {chromium}=require('/Users/jack/.cache/uv/archive-v0/Lg9SO6bDkIbSxSI9V43bl/playwright/driver/package')
const assert=require("node:assert")
;(async()=>{
const {execFileSync}=require('node:child_process')
const browser=await chromium.launch()
try{
const url=execFileSync('lf',['page','show','.lf/scratch/release-review.html','--print'],{encoding:'utf8'}).trim()
for (const width of [1366,390]){
 const p=await browser.newPage({viewport:{width,height:900}})
 const errors=[]
 p.on('pageerror',err=>errors.push(err.message))
 const response=await p.goto(url)
 assert(response.ok())
 const pairs=await p.locator('[data-panel^="topic:"] [data-show^="part:map "]').evaluateAll(els=>els.map(n=>[n.closest('[data-panel^="topic:"]').dataset.panel,n.dataset.show]))
 assert(pairs.length==41)
 for(const [t,m] of pairs){
  await p.locator('[data-show="'+t+'"]').click({timeout:2500})
  const panel=p.locator('[data-panel="'+t+'"]')
  await panel.locator('[data-show="'+m+'"]').click({timeout:2500})
  let key=m.split(' ').pop()
  const node=p.locator('[data-panel="'+key+'"]')
  assert(await node.isVisible(),key)
  await node.locator('[data-show="part:discuss '+t+'"]').click({timeout:2500})
  assert(await panel.isVisible(),t)
 }
 await p.locator('[data-show="topic:1"]').click()
 await p.evaluate(()=>window.scrollTo(0,0))
 await p.screenshot({path:__dirname+'/topics'+width+'.png'})
 console.log(width,'loopback pairs',pairs.length,'document width',await p.evaluate(()=>document.documentElement.scrollWidth),'errors',errors.length)
 await p.close()
}
}finally{await browser.close()}
})()
