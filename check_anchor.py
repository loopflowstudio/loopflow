from playwright.sync_api import expect, sync_playwright

with sync_playwright() as playwright:
    browser = playwright.chromium.launch(executable_path='/Users/jack/Library/Caches/ms-playwright/chromium_headless_shell-1228/chrome-headless-shell-mac-arm64/chrome-headless-shell')
    page = browser.new_page()
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.route("http://review.test/", lambda route: route.fulfill(content_type="text/html", body="""
        <main class="lf-page">
          <button data-show="view:b topic:2">Select</button>
          <a href="#outside">Outside</a><a href="#deep%20link">Nested</a>
          <section data-panel="view:a">A</section><section data-panel="view:b">B</section>
          <h2 id="outside">Outside</h2>
          <div style="height:200vh"></div>
          <section data-panel="topic:1">
            <div data-panel="detail:a">One</div>
            <div data-panel="detail:b"><h2 id="deep link">Deep</h2></div>
          </section>
          <section data-panel="topic:2">Two</section>
          <div style="height:200vh"></div>
        </main>
        <script id="lf-page" type="application/json">{}</script>"""))
    page.goto("http://review.test/")
    page.evaluate("window.webkit = {messageHandlers: {loopflow: {postMessage() {}}}}")
    page.add_script_tag(path="rust/loopflow-definitions/src/builtins/page/runtime.js")
    page.locator("button[data-show]").click()
    page.get_by_role("link", name="Outside").click()
    expect(page.locator(":target")).to_have_text("Outside")
    expect(page.locator("[data-panel]:visible")).to_have_text(["B", "Two"])
    page.get_by_role("link", name="Nested").click()
    expect(page.locator(":target")).to_have_text("Deep")
    expect(page.locator(":target")).to_be_in_viewport()
    expect(page.locator('[data-panel="view:b"]')).to_be_visible()
    print(page.url, page.evaluate("window.scrollY"), errors)
    assert not errors
    browser.close()
