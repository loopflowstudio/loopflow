const {chromium}=require('/Users/jack/.cache/uv/archive-v0/Lg9SO6bDkIbSxSI9V43bl/playwright/driver/package')
const assert=require("node:assert")
const {pathToFileURL}=require('node:url')
const url=f=>pathToFileURL(__dirname+'/'+f+'.html').href
;(async()=>{
const browser=await chromium.launch({headless:true})
try {
for(const width of [1366,390]){
 const page=await browser.newPage({viewport:{width,height:900}})
 const errors=[]
 page.on("pageerror",e=>errors.push(e.message))
 await page.goto(url('tech-map'))
 await page.locator('[data-show="delta:off"]').click()
 await page.locator('[data-show="delta:on"]').click()
 const buttons=await page.locator('button[data-show^="view:"]:not([data-show*=" "])').all()
 assert(buttons.length==6)
 let total=0
 for(const b of buttons){
  await b.click()
  const v=(await b.getAttribute('data-show')).split(':')[1]
  const panel=page.locator('[data-panel="view:'+v+'"]')
  const nodes=await panel.locator('.lf-map-node').all()
  await panel.locator("svg path").first().waitFor({state:"attached",timeout:2000}); const metrics=await panel.evaluate(el=>[document.documentElement.scrollWidth,el.querySelectorAll('svg path').length,[...el.querySelectorAll('.lf-map-node')].filter(n=>n.scrollWidth>n.clientWidth+2).length])
  console.log(width,v,nodes.length,metrics)
  if(v=='work')await page.screenshot({path:__dirname+'/check'+width+'.png'})
  for(const node of nodes){
   await node.click({timeout:2500})
   const key=await node.getAttribute("data-show")
   const detail=page.locator('[data-panel="'+key+'"]')
   assert(await detail.isVisible(),key)
   assert(await detail.locator('.lf-codeblock:visible').count(),key)
   total++
  }
 }
 if(process.argv[2]){
 const getLinks=()=>page.locator('a[href^="tech-"]').evaluateAll(as=>as.map(a=>a.getAttribute('href')))
 const mt=await getLinks()
 await page.goto(url('tech-topics'))
 const tm=await getLinks()
 const rail=await page.locator('.lf-rail-list [data-show]').all()
 for(const button of rail){
  await button.click({timeout:2500})
  const key=await button.getAttribute('data-show')
  const topic=page.locator('[data-panel="'+key+'"]')
  assert(await topic.isVisible())
  for(let c of ['[data-choice]','[data-question]','.lf-codeblock:visible'])assert(await topic.locator(c).count(),key+c)
 }
 console.log('links',mt.length,tm.length,rail.length,await page.evaluate(()=>document.documentElement.scrollWidth))
 assert(mt.length===tm.length&&tm.length>0)
 for(const link of new Set([...mt,...tm])){
  const [file,keys]=link.split('#')
  await page.goto(url(file.split('.')[0])+'#'+keys)
  for(const key of keys.split('&'))await page.locator('[data-panel="'+key+'"]').waitFor({state:'visible',timeout:2000})
 }
 }
 console.log('nodes',total,'errors',errors)
 assert(!errors.length)
 await page.close()
}
}finally{await browser.close()}
})()
