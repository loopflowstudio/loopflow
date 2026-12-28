from pathlib import Path
from playwright.sync_api import sync_playwright
folder=Path(__file__).resolve().parent
with sync_playwright() as p:
    browser=p.chromium.launch(channel="chrome")
    for mode in ("light","dark"):
        page=browser.new_page(color_scheme=mode, viewport={"width":860,"height":500})
        page.goto((folder/"selection.html").as_uri())
        page.evaluate("""async () => {
            await document.fonts.ready
            const first = document.querySelector('main p').firstChild
            const last = Array.from(document.querySelectorAll('.lf-code-row td:last-child')).find(c=>c.innerText.includes('--lf-text-selection-fill'))
            const range = document.createRange()
            range.setStart(first,5)
            range.setEnd(last.firstChild,last.firstChild.length-6)
            getSelection().removeAllRanges()
            getSelection().addRange(range)
        }""")
        print(mode,page.evaluate("getComputedStyle(document.querySelector('p'),'::selection').backgroundColor"),page.evaluate("getSelection().toString()"))
        page.screenshot(path=folder/f"selection-{mode}.png")
        page.close()
    browser.close()
