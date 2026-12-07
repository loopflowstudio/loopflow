"""Homepage sections, examples, destinations, and capture layout."""

from pathlib import Path
from urllib.parse import urlsplit

import pytest
import yaml
from playwright.sync_api import Page, expect

MAC_DOWNLOAD_URL = (
    "https://github.com/loopflowstudio/loopflow/releases/latest/download/Loopflow.dmg"
)


def test_homepage_leads_with_work_and_terminals(homepage: Page) -> None:
    expect(homepage).to_have_title("Loopflow — Notion meets Rex for coding agents")
    expect(homepage.get_by_role("heading", level=1)).to_have_text(
        "Notion meets Rex for coding agents."
    )


def test_hero_offers_the_mac_app_or_the_cli(homepage: Page) -> None:
    hero = homepage.locator(".home-hero")
    expect(hero.get_by_role("link", name="Download for Mac")).to_have_attribute(
        "href", MAC_DOWNLOAD_URL
    )
    assert "loopflow.studio/install.sh" in hero.locator(".install-row pre").text_content()
    expect(hero.get_by_role("button", name="Copy", exact=True)).to_be_visible()
    expect(homepage.locator("#mac .atlas")).to_be_in_viewport()


def test_guide_links_resolve(homepage: Page, base_url: str) -> None:
    destinations = homepage.locator(
        'main a[href^="/docs"], main a[href^="/architecture"]'
    ).evaluate_all("links => links.map(link => link.getAttribute('href'))")
    assert destinations
    for destination in destinations:
        response = homepage.goto(f"{base_url}{destination}")
        assert response is None or response.ok
        fragment = urlsplit(destination).fragment
        if fragment:
            expect(homepage.locator(f'[id="{fragment}"]')).to_have_count(1)


def test_homepage_separates_live_surfaces_from_previews(homepage: Page) -> None:
    expect(homepage.locator("#mac figcaption").first).to_contain_text("Desktop preview")
    expect(homepage.locator("#mac .term")).to_contain_text("lf session attach --work ETU-14")
    expect(homepage.locator(".system")).to_contain_text(
        "a Flow-driven checkpoint inbox on iPhone are planned"
    )
    expect(homepage.locator(".system")).to_contain_text("reflowed live transcript")
    expect(homepage.locator(".system")).to_contain_text("lf machine ready")


def test_homepage_shows_a_complete_one_off_flow_recipe(homepage: Page) -> None:
    example = homepage.get_by_label("Run an agent-drafted Flow and find its checkpoint")
    draft, commands = example.text_content().split("\n\n", 1)
    assert yaml.safe_load(draft) == [
        {"cmd": "help work"},
        {"checkpoint": "approve"},
        {"cmd": "help ws"},
    ]
    assert commands.splitlines() == [
        "$ lf run ETU-14 --flow .lf/scratch/demo-flow.yaml",
        "$ lf machine ready",
    ]


FLOWS = Path(__file__).resolve().parents[3] / "rust/loopflow-definitions/src/builtins/task/graph"


def _flow_steps(items: list[dict | str]) -> list[tuple[str, bool]]:
    steps = []
    for item in items:
        if isinstance(item, str):
            steps.append((item, item == "checkpoint"))
            continue
        ((kind, value),) = item.items()
        if kind == "loop":
            steps += _flow_steps(value)
        else:
            steps.append((value, kind == "checkpoint"))
    return steps


@pytest.mark.parametrize("flow", ["feature", "code", "research"])
def test_flow_card_shows_the_steps_and_checkpoints(homepage: Page, flow: str) -> None:
    line = homepage.locator(".flow-cards li", has=homepage.locator("code", has_text=flow)).locator(
        ".line"
    )
    shown = line.evaluate(
        """el => [...el.querySelectorAll('span, b')].map(step =>
            [step.textContent.replace('→', '').trim(), step.tagName === 'B'])"""
    )
    expected = _flow_steps(yaml.safe_load((FLOWS / f"{flow}.yaml").read_text())["steps"])
    assert [tuple(step) for step in shown] == expected


def test_homepage_links_to_integrations_and_download(homepage: Page) -> None:
    expect(homepage.locator("#works li")).to_have_count(5)
    for link in homepage.locator("#works a").all():
        expect(link).to_have_attribute("target", "_blank")
    expect(
        homepage.locator(".belief").get_by_role("link", name="Download for Mac")
    ).to_have_attribute("href", MAC_DOWNLOAD_URL)


def test_no_superseded_or_review_content(homepage: Page) -> None:
    expect(
        homepage.locator(".home-stage, .home-autonomy, .review-note, .review-bar, form")
    ).to_have_count(0)
    body = homepage.locator("body").text_content()
    for text in (
        "Review note for Jack",
        "goes here",
        "stands in",
        "localhost",
        "--account",
        "multi-subscription balancing",
        "78% left",
    ):
        assert text not in body
    assert not homepage.locator(
        '[src*="/directions/"], [href*="/directions/"], script[src*="home.js"]'
    ).count()


@pytest.mark.parametrize("width", [390, 1440])
def test_page_fits_and_terminals_scroll_within_their_cells(
    page: Page, base_url: str, width: int
) -> None:
    page.set_viewport_size({"width": width, "height": 900})
    page.goto(base_url)
    assert page.evaluate("document.documentElement.scrollWidth") == width
    assert page.evaluate("document.body.scrollWidth") == width
    for terminal in page.locator(".term").all():
        box = terminal.bounding_box()
        assert box["x"] >= 0 and box["x"] + box["width"] <= width
        expect(terminal).to_have_attribute("tabindex", "0")


def test_body_command_names_use_monospace(homepage: Page) -> None:
    names = homepage.locator(".clihero p code")
    assert names.count() >= 2
    for name in names.all():
        assert "Spline Sans Mono" in name.evaluate("el => getComputedStyle(el).fontFamily")


def test_landing_variant_url_returns_404(page: Page, base_url: str):
    response = page.goto(f"{base_url}/landing/blend")
    assert response is not None
    assert response.status == 404


def test_legacy_redirects(page: Page, base_url: str):
    page.goto(f"{base_url}/agents")
    assert "/docs" in page.url
    page.goto(f"{base_url}/team")
    assert page.url == f"{base_url}/"
    page.goto(f"{base_url}/cli")
    assert page.url == f"{base_url}/"
    page.goto(f"{base_url}/story")
    assert page.url == f"{base_url}/"
    page.goto(f"{base_url}/loopflow")
    assert page.url == f"{base_url}/"


def test_llms_txt(page: Page, base_url: str):
    response = page.goto(f"{base_url}/llms.txt")
    assert response is not None
    assert response.status == 200
    body = response.text()
    assert "/docs" in body
    assert "install.sh" in body


def test_company_menu_reaches_the_studio_and_each_effort(page: Page, base_url: str) -> None:
    for label, path, heading in [
        ("Loopflow Studio", "/studio", "We make three things."),
        ("Etude", "/etude", "Experiment orchestration."),
        ("Fantasia", "/fantasia", "Superhuman Magic: The Gathering bots."),
        ("About", "/about", "Jack Heart"),
    ]:
        page.goto(base_url)
        page.locator("nav summary", has_text="Company").click()
        page.locator("nav .menu").get_by_role("link", name=label, exact=True).click()
        assert page.url == f"{base_url}{path}"
        expect(page.locator("h1")).to_have_text(heading)
