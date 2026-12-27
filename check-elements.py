import base64,json,shutil,subprocess,tempfile,time
from pathlib import Path
from playwright.sync_api import sync_playwright
lf=str(Path("target/debug/lf").resolve())
with tempfile.TemporaryDirectory(dir="/tmp") as folder:
    home=Path(folder)
    repo=home/"repo"
    scratch=repo/".lf/scratch"
    scratch.mkdir(parents=True)
    env={"PATH":"/usr/bin:/bin","LF_HOME":folder,"HOME":folder,"LF_BIN":lf}
    def run(*args):
        return subprocess.run(args,cwd=repo,env=env,stdout=subprocess.PIPE,check=True).stdout.decode().strip()
    run("git","init","-q")
    run("git","-c","user.name=QA","-c","user.email=qa@example.org","commit","-qm","start","--allow-empty")
    server=subprocess.Popen([lf,"server","run"],env=env,cwd=repo,stderr=subprocess.DEVNULL,stdout=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if json.loads(run(lf,"server","status")).get("ready"): break
            time.sleep(.1)
        from PIL import Image
        issue=json.loads(run(lf,"task","create","Image QA","--json"))['task']['identifier']
        base=Image.open('design/prototypes/desktop-dev.png')
        base.resize((3200,2000)).save(scratch/"dev.png")
        base.convert("RGB").save(scratch/"other.jpg")
        (scratch/"demo.page.html").write_text('<section data-region="header"><h1>Review captures</h1><p>Compare the workspace gutter and sidebar.</p></section><div style="display:grid;grid-template-columns: 1fr 1fr;gap:20px"><img src="dev.png" alt="Desktop"><img src="other.jpg" alt="Example"></div>')
        run(lf,"--work",issue,"page","build",".lf/scratch/demo.page.html","--base","HEAD")
        url=run(lf,"page","show",".lf/scratch/demo.html","--print")
        with sync_playwright() as p:
            for mode in ["chrome","webkit","file"]:
                browser=p.chromium.launch(channel="chrome") if mode!="webkit" else p.webkit.launch(executable_path=str(Path.home()/"Library/Caches/ms-playwright/webkit-2359/pw_run.sh"))
                try:
                    mobile=mode=="webkit"
                    page=browser.new_page(viewport={"width":375 if mobile else 850,"height":780},has_touch=mobile,is_mobile=mobile)
                    page.set_default_timeout(4500)
                    requests=[]
                    page.on("pageerror",lambda e:print("JS error",str(e).split("http")[0]))
                    page.on("websocket",lambda ws:ws.on("framesent",lambda f:requests.append(json.loads(f))))
                    page.on("response",lambda r:print("upload",r.status) if "/attachments?" in r.url else None)
                    if mobile:
                        captures={name:base64.b64encode((scratch/name).read_bytes()).decode() for name in ["dev.png","other.jpg"]}
                        page.evaluate("""captures=>{window.webkit={messageHandlers:{loopflow:{postMessage:async({type,src,items})=>type==="image"?{content_base64:captures[src]}:(window.items=items,null)}}}}""",captures)
                        page.set_content((scratch/"demo.html").read_text())
                    elif mode=="chrome":
                        page.goto(url)
                        page.locator('.lf-dock-actions button.lf-btn-accent:has-text("Steer")').wait_for()
                    else:
                        page.goto((scratch/'demo.html').as_uri())
                        page.evaluate('Object.defineProperty(navigator,"clipboard",{value:{writeText:async s=>window.copied=s}})')
                    page.locator("img[src]").last.wait_for()
                    page.evaluate("Promise.all([...document.images].map(i=>i.decode()))")
                    editor=page.locator('.lf-float-composer')
                    save=editor.locator('button.lf-btn-accent')
                    first=page.locator("img").first
                    if mobile:
                        first.tap()
                        editor.get_by_text("Like",exact=True).click()
                        save.click()
                        assert '#1 [Like]' in page.evaluate('items[0]')
                        page.screenshot(path=".lf/scratch/webkit-pin.png")
                        page.locator(".lf-mark-toggle").tap()
                        page.locator("h1").tap()
                        editor.get_by_text("Cut",exact=True).tap()
                        save.tap()
                        print(page.evaluate('items'))
                        assert '#2 [Cut] `data-region="header"`' in page.evaluate('items[0]')
                        page.screenshot(path=".lf/scratch/marks-narrow.png")
                        print('WebKit tap OK')
                        continue
                    first.click()
                    assert save.is_disabled()
                    page.keyboard.press("Escape")
                    assert page.locator(".lf-mark-preview").count()==0
                    b=first.bounding_box()
                    page.mouse.move(b['x']+b['width']*.48,b['y']+b['height']*.55)
                    page.mouse.down()
                    page.mouse.move(b['x']+b['width']*.12,b['y']+b['height']*.3,steps=10)
                    page.mouse.up()
                    editor.get_by_text("Iterate",exact=True).click()
                    editor.locator("textarea").fill("gutter too tight")
                    page.screenshot(path=f".lf/scratch/marks-{mode}-editor.png")
                    page.keyboard.press("Meta+Enter")
                    assert page.locator(".lf-mark-number").all_text_contents()==["1"]
                    if mode=="file":
                        page.keyboard.press("Meta+Enter")
                        page.wait_for_function("window.copied && document.querySelector('.lf-dock-status').textContent.includes('not attached')")
                        print("Offline OK")
                        continue
                    first.click()
                    editor.get_by_text("Like",exact=True).click()
                    save.click()
                    page.locator(".lf-mark-number").last.hover()
                    page.locator(".lf-hover-card").get_by_text("Edit",exact=True).click()
                    editor.get_by_text("Like",exact=True).click()
                    assert save.is_disabled()
                    editor.get_by_text("Incorporate",exact=True).click()
                    save.click()
                    assert "Incorporate" in page.locator(".lf-chip").last.inner_text()
                    page.locator(".lf-comments-toggle").click()
                    item=page.locator(".lf-sidebar-item").last
                    item.get_by_text("Edit",exact=True).click()
                    item.locator("textarea").fill("second note")
                    item.locator(".lf-btn-accent").click()
                    assert "second note" in item.inner_text()
                    item.get_by_text("Delete",exact=True).click()
                    page.locator(".lf-sidebar-head button").click()
                    page.reload()
                    page.locator('.lf-dock-actions button.lf-btn-accent:has-text("Steer")').wait_for()
                    page.locator("img").last.click()
                    editor.get_by_text("Cut",exact=True).click()
                    save.click()
                    assert page.locator(".lf-mark-number").all_text_contents()==["1","3"]
                    page.evaluate("window.scrollTo(0,0)")
                    page.keyboard.press("m")
                    page.locator("h1").hover()
                    page.screenshot(path=".lf/scratch/marks-hover.png")
                    page.locator("h1").click()
                    editor.get_by_text("Like",exact=True).click()
                    save.click()
                    page.keyboard.press("Escape")
                    page.emulate_media(color_scheme="light")
                    page.screenshot(path=".lf/scratch/marks-light.png")
                    page.emulate_media(color_scheme="dark")
                    page.screenshot(path=".lf/scratch/marks-dark.png")
                    page.route("**/attachments?*",lambda route:route.fulfill(status=429),times=1)
                    page.keyboard.press("Meta+Enter")
                    page.locator(".lf-dock-status.is-error,.lf-dock-status.is-ok").wait_for()
                    assert "64 images" in page.locator(".lf-dock-status").inner_text()
                    print("First submit",page.locator(".lf-dock-status").text_content())
                    assert page.locator(".lf-mark-number").count()==3
                    assert len(requests)==2
                    page.evaluate("""()=>{window.pendingUpload=new Promise(resolve=>window.resumeUpload=resolve); const fetch=window.fetch; window.fetch=async(...args)=>{
                      window.fetch=fetch
                      await window.pendingUpload
                      return fetch(...args)
                    }}""")
                    page.keyboard.press("Meta+Enter")
                    page.locator(".lf-dock-actions .lf-btn-accent:disabled").wait_for()
                    first.click(position={"x":60,"y":60})
                    editor.locator("textarea").fill("after submit")
                    save.click()
                    page.evaluate("window.resumeUpload()")
                    page.locator(".lf-dock-status.is-ok,.lf-dock-status.is-error").wait_for()
                    print(page.locator('.lf-dock-status').text_content())
                    assert page.locator(".lf-mark-number").all_text_contents()==["5"]
                    msg=requests[-1]["operation"]["body"]
                    firstpath,secondpath,text=msg.split("\n\n")
                    print(text)
                    assert "#5" not in text and '#4 [Like] `data-region="header"` (`main.lf-page > section > h1`) “Review captures”' in text
                    assert "#1 [Iterate] `dev.png` box" in text and "#3 [Cut] `other.jpg` pin" in text
                    for path in [firstpath,secondpath]:
                        img=Image.open(path)
                        assert Path(path).parent.resolve()==(scratch/'attachments').resolve() and '-marked-' in path
                        assert img.format=="PNG" and max(img.size)<=2048
                        assert sum(n for n,rgb in img.getcolors(5000000) if rgb[:3]==(139,30,45))>100
                        img.thumbnail((780,780))
                        img.save(".lf/scratch/"+Path(path).name.split("-")[0]+"-composite.png")
                    print("Loopback OK")
                finally:
                    browser.close()
    finally:
        server.terminate()
        server.wait()
