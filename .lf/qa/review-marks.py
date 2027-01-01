"""Run with uv run --with playwright python .lf/qa/review-marks.py and local Chrome."""

from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import Browser, expect, sync_playwright

ASSETS = Path("rust/loopflow-definitions/src/builtins/page").resolve()


def _check_native(browser: Browser) -> None:
    page = browser.new_page(has_touch=True)
    page.evaluate("""() => {
        const canvas = document.createElement("canvas");
        canvas.width = 2400;
        canvas.height = 1200;
        const content_base64 = canvas.toDataURL().split(",")[1];
        window.webkit = { messageHandlers: { loopflow: { postMessage: async edit => {
            if (edit.type === "image") return { content_base64 };
            if (edit.type === "sync") window.lastEdit = structuredClone(edit);
            return null;
        } } } };
    }""")
    page.set_content("""
        <main class="lf-page">
          <section data-panel="view:a" class="capture-grid">
            <figure><img data-lf-src="capture.png"><figcaption>Dark · 1200×600</figcaption></figure>
            <figure>Another cell</figure>
          </section>
          <section data-panel="view:b"><img data-lf-src="capture.png"></section>
          <div data-question="direction"><input></div>
        </main>
        <script id="lf-page" type="application/json">
          {"images":[{"src":"capture.png","mime":"image/png"}]}
        </script>
    """)
    page.add_style_tag(path=ASSETS / "theme.css")
    page.add_style_tag(path=".lf/components/capture-grid/style.css")
    page.add_style_tag(path=ASSETS / "base.css")
    page.add_script_tag(path=ASSETS / "runtime.js")
    page.locator("img[src]").first.evaluate(
        "img => { window.original = img; return img.decode(); }"
    )
    image = page.locator("img:visible")
    thumb = image.bounding_box()
    image.tap()
    zoom = page.locator(".lf-zoom")
    stage = zoom.locator(".lf-zoom-stage")
    expect(zoom).to_be_visible()
    expect(zoom).to_contain_text("Dark · 1200×600")
    expect(zoom.get_by_label("Next image")).to_be_hidden()
    assert image.evaluate("img => img === original")
    assert page.locator(".lf-zoom-slot").bounding_box() == thumb
    assert thumb["width"] < image.bounding_box()["width"] < page.viewport_size["width"]
    zoom.get_by_text("1:1").tap()
    assert image.bounding_box()["width"] == 2400
    assert zoom.locator(".lf-capture").bounding_box() == image.bounding_box()
    assert stage.evaluate("s => s.scrollWidth > s.clientWidth")
    zoom.get_by_text("Fit").tap()
    assert image.bounding_box()["width"] < page.viewport_size["width"]
    viewport = page.viewport_size
    page.set_viewport_size({"width": viewport["width"], "height": 480})
    assert image.bounding_box()["height"] == stage.bounding_box()["height"]
    assert zoom.locator(".lf-capture").bounding_box() == image.bounding_box()
    page.set_viewport_size(viewport)
    page.keyboard.press("m")
    editor = page.locator(".lf-float-composer")

    def pin(x: int, y: int = 70) -> None:
        image.tap(position={"x": x, "y": y})
        editor.get_by_text("Like", exact=True).tap()
        editor.locator("button.lf-btn-accent").tap()

    expect(editor).to_have_count(0)
    image.tap()
    expect(editor).to_be_visible()
    page.keyboard.press("Escape")
    expect(editor).to_have_count(0)
    expect(zoom).to_be_visible()
    zoom.get_by_text("1:1").click()
    stage.evaluate("s => s.scrollTo(900, 300)")
    image.tap(position={"x": 1200, "y": 600})
    page.mouse.click(8, 200)
    expect(editor).to_have_count(0)
    expect(zoom).to_be_visible()
    pin(1200, 600)
    note = page.evaluate("lastEdit.state.notes[0]")
    assert note["panel"] == "view:a"
    assert note["rect"] == {"x": 0.5, "y": 0.5, "w": 0, "h": 0}
    expect(zoom.locator(".lf-mark-number")).to_have_text("1")
    page.keyboard.press("Escape")
    expect(zoom).to_be_visible()
    expect(page.locator(".lf-mark-toggle")).to_have_attribute("aria-pressed", "false")
    page.keyboard.press("Escape")
    expect(page.locator(".lf-zoom, .lf-zoom-slot")).to_have_count(0)
    assert image.bounding_box() == thumb
    expect(page.locator(".lf-mark-number:visible")).to_have_text("1")
    assert "#1 [Like]" in page.evaluate("lastEdit.items[0]")
    assert page.evaluate("lastEdit.composites[0].name") == "capture-marked"
    assert page.evaluate("""async () => {
        const img = new Image();
        img.src = "data:image/png;base64," + lastEdit.composites[0].content_base64;
        await img.decode();
        return img.width === 2048 && img.height === 1024;
    }""")
    image.click(position={"x": 30, "y": 30})
    zoom.locator(".lf-mark-number").click()
    expect(page.locator(".lf-hover-card")).to_be_visible()
    expect(zoom).to_be_visible()
    page.keyboard.press("Escape")
    expect(page.locator(".lf-hover-card")).to_have_count(0)
    expect(zoom).to_be_visible()
    zoom.get_by_text("Close", exact=True).click()
    expect(zoom).to_have_count(0)
    page.locator("main input").fill("Keep this")
    assert page.evaluate("!('composites' in lastEdit)")
    page.locator(".lf-mark-toggle").tap()
    pin(200)
    expect(zoom).to_have_count(0)
    assert page.evaluate("lastEdit.composites.length === 1 && lastEdit.state.nextMark === 3")
    page.locator(".lf-comments-toggle").tap()
    items = page.locator(".lf-sidebar-item")
    items.first.get_by_text("Edit").tap()
    items.first.get_by_text("Cut", exact=True).tap()
    items.first.locator("button.lf-btn-accent").tap()
    assert "#1 [Cut]" in page.evaluate("lastEdit.items[0]")
    assert page.evaluate("!('composites' in lastEdit)")
    for remaining in [1, 0]:
        items.first.get_by_text("Delete").tap()
        assert page.evaluate("lastEdit.composites.length") == remaining
    page.locator(".lf-sidebar").get_by_text("Close", exact=True).tap()
    page.evaluate("__lfDesktopApplyState({nextMark: 3})")
    pin(100)
    assert "#3 [Like]" in page.evaluate("lastEdit.items[0]")
    page.locator("[data-question='direction']").tap()
    editor.get_by_text("Like", exact=True).tap()
    editor.locator("button.lf-btn-accent").tap()
    page.keyboard.press("Escape")
    image.tap()
    expect(zoom).to_be_visible()
    page.locator(".lf-comments-toggle").tap()
    page.locator(".lf-sidebar-item").filter(has_text="#4").locator(".lf-anchor-quote").tap()
    expect(zoom).to_have_count(0)
    page.close()


def _check_retained(browser: Browser) -> None:
    page = browser.new_page(viewport={"width": 375, "height": 700})
    page.set_content("""
        <main class="lf-page">
          <img alt="First">
          <section data-panel="view:a"><img alt="Second"></section>
          <section data-panel="view:b"><img alt="Hidden"></section>
          <a href="#link"><img alt="Linked"></a>
        </main>
        <script id="lf-page" type="application/json">{"retained":{}}</script>
    """)
    page.evaluate("""async () => {
        const src = document.createElement('canvas').toDataURL();
        await Promise.all(Array.from(document.images, img => {
            img.src = src;
            return img.decode();
        }));
    }""")
    page.add_style_tag(path=ASSETS / "base.css")
    page.add_script_tag(path=ASSETS / "runtime.js")
    body = page.locator("body > *")
    count = body.count()
    page.get_by_alt_text("First").click()
    zoom = page.locator(".lf-zoom")
    expect(zoom).to_contain_text("1 / 2")
    expect(zoom.get_by_text("1:1")).to_be_hidden()
    assert zoom.locator("img").bounding_box()["width"] == 300
    expect(body).to_have_count(count)
    page.keyboard.press("ArrowRight")
    expect(zoom.get_by_alt_text("Second")).to_be_visible()
    page.keyboard.press("ArrowLeft")
    expect(zoom.get_by_alt_text("First")).to_be_visible()
    zoom.get_by_label("Next image").click()
    expect(zoom.get_by_alt_text("Second")).to_be_visible()
    page.keyboard.press("Escape")
    expect(zoom).to_have_count(0)
    expect(body).to_have_count(count)
    page.get_by_alt_text("Second").click()
    page.evaluate("location.hash = 'view:b'")
    expect(zoom).to_have_count(0)
    expect(page.get_by_alt_text("Hidden")).to_be_visible()
    page.get_by_alt_text("Linked").click()
    expect(zoom).to_have_count(0)
    page.close()


def _check() -> None:
    with TemporaryDirectory() as tmp, sync_playwright() as playwright:
        fixture = Path(tmp) / "review.html"
        fixture.write_text(f"""
            <meta charset="utf-8">
            <link rel="stylesheet" href="{(ASSETS / "theme.css").as_uri()}">
            <link rel="stylesheet" href="{(ASSETS / "base.css").as_uri()}">
            <main class="lf-page">
              <button data-show="view:a">Summary</button>
              <button data-show="view:b">Details</button>
              <p data-panel="view:a">Overview</p>
              <section data-panel="view:b" data-region="toolbar">
                <p>First row</p><p>Second row</p>
              </section>
              <input aria-label="Title">
            </main>
            <script id="lf-page" type="application/json">{{}}</script>
            <script src="{(ASSETS / "runtime.js").as_uri()}"></script>
        """)
        browser = playwright.chromium.launch(channel="chrome")
        page = browser.new_page()
        page.goto(fixture.as_uri())
        toggle = page.get_by_role("button", name="Mark", exact=True)
        editor = page.locator(".lf-float-composer")
        details = page.get_by_text("Details", exact=True)
        rows = page.locator("section p")

        page.get_by_label("Title").press("m")
        expect(toggle).to_have_attribute("aria-pressed", "false")
        toggle.click()
        details.click()
        expect(editor).to_be_visible()
        expect(rows.first).to_be_hidden()
        page.keyboard.press("Escape")
        page.keyboard.press("Escape")
        details.click()
        page.keyboard.press("m")
        rows.last.hover()
        expect(page.locator(".lf-mark-outline")).to_have_attribute("data-label", "toolbar")
        rows.last.click()
        editor.get_by_text("Like", exact=True).click()
        page.keyboard.press("Control+Enter")
        chip = page.locator(".lf-chip").filter(has_text="#1")
        assert (
            '#1 [Like] `data-region="toolbar"` (`main.lf-page > section > p:nth-of-type(2)`)'
            in chip.get_attribute("title")
        )

        # Drag backwards across siblings. The box belongs to their shared section.
        box = page.locator("section").bounding_box()
        page.mouse.move(box["x"] + box["width"] * 0.75, box["y"] + box["height"] * 0.75)
        page.mouse.down()
        page.mouse.move(box["x"] + box["width"] * 0.25, box["y"] + box["height"] * 0.25)
        page.mouse.up()
        editor.locator("textarea").fill("spacing")
        page.keyboard.press("Control+Enter")
        region = page.locator(".lf-chip").filter(has_text="spacing")
        title = region.get_attribute("title")
        assert "(`main.lf-page > section`) box x 0.25–0.75 y 0.25–0.75" in title
        page.keyboard.press("Escape")
        expect(toggle).to_have_attribute("aria-pressed", "false")
        page.get_by_text("Summary", exact=True).click()
        page.reload()
        expect(page.locator(".lf-mark:visible")).to_have_count(0)
        region.click()
        expect(rows.last).to_be_visible()
        page.set_viewport_size({"width": 375, "height": 700})
        shape = page.locator(".lf-mark").filter(has_text="1")
        expect(shape).to_have_css("width", rows.last.evaluate("p => getComputedStyle(p).width"))
        assert shape.bounding_box() == rows.last.bounding_box()
        shape.get_by_role("button").hover()
        page.locator(".lf-hover-card").get_by_text("Edit").click()
        editor.get_by_text("Cut", exact=True).click()
        editor.get_by_text("Save", exact=False).click()
        expect(chip).to_contain_text("#1 [Cut]")
        page.locator(".lf-comments-toggle").click()
        first = page.locator(".lf-sidebar-item").filter(has_text="#1 [Cut]")
        first.get_by_text("Delete").click()
        expect(page.locator(".lf-mark-number")).to_have_text("2")
        _check_retained(browser)
        _check_native(browser)
        browser.close()


if __name__ == "__main__":
    _check()
