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
        shutil.copyfile("design/prototypes/desktop-dev.png",scratch/"dev.png")
        shutil.copyfile("/System/Library/Image Capture/Automatic Tasks/MakePDF.app/Contents/Resources/horiz.jpg",scratch/"example.jpg")
        (scratch/"demo.page.html").write_text('<h1>Captures</h1><img src="dev.png" alt="Desktop"><img src="example.jpg" alt="Example">')
        run(lf,"page","build",".lf/scratch/demo.page.html","--base","HEAD")
        manifest=json.loads((scratch/"demo.html").read_text().split('id="lf-page">',1)[1].split('</script>',1)[0])
        assert [(v['mime'],v['width'],v['height']) for v in manifest['images']]==[('image/png',1600,1000),('image/jpeg',640,480)]
        url=run(lf,"page","show",".lf/scratch/demo.html","--print")
        with sync_playwright() as p:
            for mode in ["chrome","webkit"]:
                browser=p.chromium.launch(channel="chrome") if mode=="chrome" else p.webkit.launch(executable_path=str(Path.home()/"Library/Caches/ms-playwright/webkit-2359/pw_run.sh"))
                try:
                    page=browser.new_page(viewport={"width":720 if mode=="chrome" else 375, "height":620})
                    page.set_default_timeout(4500)
                    if mode=="chrome":
                        page.goto(url)
                    else:
                        captures={name:base64.b64encode((scratch/name).read_bytes()).decode() for name in ["dev.png","example.jpg"]}
                        page.evaluate("""captures=>{window.webkit={messageHandlers:{loopflow:{postMessage:async({type,src})=>type==="image"?{content_base64:captures[src]}:null}}}}""",captures)
                        page.set_content((scratch/"demo.html").read_text())
                    page.wait_for_function('document.images.length==2 && [...document.images].every(i=>i.naturalWidth>0)')
                    dims=page.evaluate("""()=>Array.from(document.images,i=>{const c=document.createElement("canvas");c.getContext("2d").drawImage(i,0,0);return [i.naturalWidth,i.naturalHeight,i.width,i.src.split(":")[0],c.toDataURL().startsWith('data:image/png')]})""")
                    print(mode,dims)
                    assert all(v[-1] and v[-2]==('blob' if mode=='webkit' else 'http') for v in dims)
                    assert [v[:2] for v in dims]==[[1600,1000],[640,480]]
                    page.screenshot(path=f".lf/scratch/captures-{mode}.png")
                    if mode=='chrome':
                        (scratch/'dev.png').write_bytes(b'changed')
                        page.reload()
                        print(page.locator('.lf-image-error').inner_text())
                        shutil.copyfile("design/prototypes/desktop-dev.png",scratch/"dev.png")
                finally:
                    browser.close()
    finally:
        server.terminate()
        server.wait()
