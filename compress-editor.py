from pathlib import Path
from playwright.sync_api import sync_playwright, expect

assets=Path('rust/loopflow-definitions/src/builtins/page')
with sync_playwright() as playwright:
    browser=playwright.chromium.launch(channel='chrome')
    page=browser.new_page()
    page.set_default_timeout(3000)
    errors=[]
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.set_content("""
      <main class="lf-page">
        <h1>Design</h1><p>Opening <code>line</code> example</p>
        <div class="lf-codeblock" data-path="src/file.rs"><table>
          <tr class="lf-code-row" data-line="2"><td class="lf-ln">2</td><td>before</td></tr>
          <tr class="lf-code-row" data-line="3"><td class="lf-ln">3</td><td>after</td></tr>
        </table></div>
      </main>
      <script id="lf-page" type="application/json">{}</script>
    """)
    for css in ['theme','base']: page.add_style_tag(path=assets/(css+'.css'))
    page.add_script_tag(path=assets/'runtime.js')
    page.locator("main p").evaluate("""p=>{
        const range = document.createRange();
        range.selectNodeContents(p);
        window.getSelection().addRange(range);
        p.dispatchEvent(new MouseEvent('mouseup',{bubbles:true}));
    }""")
    page.keyboard.press('c')
    editor=page.locator('.lf-float-composer')
    def save(text):
        expect(editor.locator('.lf-mark-tags')).to_have_count(0)
        editor.locator('textarea').fill(text)
        page.keyboard.press('Control+Enter')
    save('Opening note')
    expect(page.locator('code .lf-hl')).to_have_text("line")
    rows=page.locator("td.lf-ln")
    rows.first.click()
    page.keyboard.press("Escape")
    rows.last.click(modifiers=['Shift'])
    save('Range note')
    expect(page.locator('.lf-row-has-note')).to_have_count(2)
    expect(page.locator('.lf-chip').filter(has_text='Range note')).to_contain_text('file.rs:2–3')
    page.locator(".lf-comments-toggle").click()
    item=page.locator(".lf-sidebar-item").first
    item.get_by_text("Edit").click()
    item.locator("textarea").fill("Changed note")
    page.keyboard.press("Control+Enter")
    expect(item).to_contain_text("Changed note")
    assert not errors, errors
    print('Prose, edited prose, and Shift+click line range passed')
    browser.close()
