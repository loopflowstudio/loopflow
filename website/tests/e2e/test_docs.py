from playwright.sync_api import Page

# Slugs the sidebar must offer; content of each page is not pinned here.
NAV_SLUGS = [
    "getting-started",
    "work",
    "sessions",
    "ops",
    "surfaces",
    "telemetry",
    "orchestration",
    "agent-api",
    "lf-reference",
    "config",
    "subscriptions",
    "security",
    "troubleshooting",
]


def test_docs_page_loads(page: Page, base_url: str):
    page.goto(f"{base_url}/docs")
    assert page.locator(".docs-layout").is_visible()
    assert page.locator(".docs-nav").is_visible()
    assert page.locator(".docs-content").is_visible()
    assert page.locator(".docs-nav-area-title").all_text_contents() == [
        "Start",
        "Work and sessions",
        "See and extend",
        "Reference",
    ]


def test_long_inline_commands_fit_the_mobile_column(page: Page, base_url: str) -> None:
    page.set_viewport_size({"width": 390, "height": 844})
    page.goto(f"{base_url}/docs/work")
    page.evaluate("document.fonts.ready")
    assert page.locator(".docs-content").evaluate("el => el.scrollWidth <= el.clientWidth")


def test_docs_sidebar_links_resolve(page: Page, base_url: str):
    page.goto(f"{base_url}/docs")
    nav = page.locator(".docs-nav")
    hrefs = [nav.locator("a").nth(i).get_attribute("href") for i in range(nav.locator("a").count())]
    for slug in NAV_SLUGS:
        assert f"/docs/{slug}" in hrefs, f"sidebar missing /docs/{slug}"


def test_every_nav_doc_renders(page: Page, base_url: str):
    for slug in NAV_SLUGS:
        page.goto(f"{base_url}/docs/{slug}")
        assert page.url.endswith(f"/docs/{slug}"), f"/docs/{slug} redirected (missing doc?)"
        content = page.locator(".docs-content")
        assert content.locator("h1").first.is_visible(), f"/docs/{slug} has no h1"


def test_docs_sidebar_navigation(page: Page, base_url: str):
    page.goto(f"{base_url}/docs")
    page.locator(".docs-nav").locator("a", has_text="Config").click()
    assert "/docs/config" in page.url


def test_docs_security_page_states_resident_login_guarantees(page: Page, base_url: str):
    page.goto(f"{base_url}/docs/security")
    content = page.locator(".docs-content")
    assert content.is_visible()
    text = " ".join(content.inner_text().split())
    assert "Only the first is general containment" in text
    assert "never ask, whatever yolo says" in text
    assert "Loopflow checks the saved Machine identity before transfer" in text
    assert "Credential bytes travel through SSH stdin" in text
    assert "Existing destination files are retained" in text
    assert "Only variables and home files named in personal" in text
    assert "SSH agent forwarding remains opt-in" in text
    assert "forward.agent" in text


def test_docs_subscriptions_page_owns_native_auth_and_retry_policy(page: Page, base_url: str):
    page.goto(f"{base_url}/docs/subscriptions")
    content = page.locator(".docs-content")
    assert content.is_visible()
    text = " ".join(content.inner_text().split())
    assert "Each launch uses the native client's authentication" in text
    assert "Flow step, with or without a Task" in text
    assert "Other headless work" in text
    assert "Interactive, with or without a Task" in text
    assert "Waits 1, then 5 minutes" in text
    assert "Waits 5, 15, 30, then 60 minutes" in text
    assert "already has a named file keeps its own" in text


def test_docs_nonexistent_redirects(page: Page, base_url: str):
    page.goto(f"{base_url}/docs/nonexistent-page")
    assert page.url == f"{base_url}/docs"


def test_developer_architecture_is_hidden_from_public_docs(page: Page, base_url: str):
    page.goto(f"{base_url}/docs")
    assert page.locator('.docs-nav a[href="/docs/architecture"]').count() == 0

    page.goto(f"{base_url}/docs/architecture")
    assert page.url == f"{base_url}/docs"


def test_developer_architecture_has_its_own_reading_surface(page: Page, base_url: str):
    page.goto(f"{base_url}/architecture")
    assert page.locator('meta[name="robots"]').get_attribute("content") == "noindex,nofollow"
    assert page.locator(".docs-content h1").inner_text() == "Architecture"
    assert page.locator(".docs-nav-architecture").is_visible()
    assert page.locator(".docs-outline").is_visible()
    assert (
        page.locator(".docs-content").evaluate("el => getComputedStyle(el).backgroundColor")
        == "rgba(0, 0, 0, 0)"
    )
    assert page.locator('a[href="/architecture/execution"]').count() >= 1
    assert page.locator(".docs-md-link a").get_attribute("href") == "/architecture.md"

    response = page.request.get(f"{base_url}/architecture")
    assert response.headers["x-robots-tag"] == "noindex, nofollow"


def test_architecture_area_routes_render(page: Page, base_url: str):
    for slug in (
        "execution",
        "planning",
        "delivery",
        "machines",
        "server",
        "environment",
        "data",
        "codebase",
        "reference",
    ):
        page.goto(f"{base_url}/architecture/{slug}")
        assert page.url.endswith(f"/architecture/{slug}")
        assert page.locator(".docs-content h1").is_visible()


def test_retired_docs_redirect(page: Page, base_url: str):
    # lf, waves, conducting, planning and authoring dissolved into the
    # staged pages; no retired slug may 500
    for retired in (
        "wave-authoring",
        "fleet",
        "lf",
        "waves",
        "conducting",
        "planning",
        "authoring",
    ):
        page.goto(f"{base_url}/docs/{retired}")
        assert page.url == f"{base_url}/docs"


def test_server_guide_and_developer_links_have_distinct_destinations(page: Page, base_url: str):
    page.goto(f"{base_url}/docs/server")
    assert page.locator(".docs-content h1").inner_text() == "Connect clients"
    assert page.locator('.docs-nav a[href="/docs/server"]').is_visible()
    assert "lf server status" in page.locator(".docs-content").inner_text()
    assert "lf machine add mini" in page.locator(".docs-content").inner_text()

    page.goto(f"{base_url}/docs/glossary")
    link = page.locator('.docs-content a[href="/architecture/reference-cutover#cutover-status"]')
    link.click()
    assert page.locator(".docs-content h1").inner_text() == "Cutover status"

    response = page.request.get(f"{base_url}/docs/server.md")
    assert response.status == 200
    assert "# Connect clients" in response.text()
