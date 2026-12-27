"""Run with uv run --with playwright python .lf/qa/review-marks.py and local Chrome."""

from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright

ASSETS = Path("rust/loopflow-definitions/src/builtins/page").resolve()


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
        browser.close()


if __name__ == "__main__":
    _check()
