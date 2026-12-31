import json
import re

import pytest

from scripts import theme_catalogue


def test_committed_themes_equal_a_fresh_run() -> None:
    assert theme_catalogue.check() == []


def test_catalogue_and_web_status_roles_are_disjoint() -> None:
    app_roles = set(theme_catalogue.ROLES)
    for path in theme_catalogue.CATALOGUE.glob("[!.]*"):
        assert theme_catalogue.read_theme(path)["roles"].keys() == app_roles, path.name

    assert theme_catalogue.WEB_STATUS_ROLES.keys() == set(theme_catalogue.HANDWRITTEN)
    for name, extra in theme_catalogue.WEB_STATUS_ROLES.items():
        assert extra.keys() == set(theme_catalogue.CSS_STATUS_ROLES) - app_roles, name


def test_web_generation_rejects_a_status_fill_in_the_theme_file() -> None:
    light = theme_catalogue.read_theme(theme_catalogue.CATALOGUE / "Loopflow Light")
    light["roles"]["warning-fill"] = "#ffffff"
    with pytest.raises(ValueError, match="warning-fill"):
        theme_catalogue.website(light)


def test_generated_selection_is_visible_over_a_desk_matching_the_original_fill() -> None:
    spec = next(
        family["light"] for family in theme_catalogue.FAMILIES if family["family"] == "Contrast"
    )
    desk = theme_catalogue.generate(spec, dark=False)["roles"]["text-selection-fill"]
    roles = theme_catalogue.generate({**spec, "desk": desk}, dark=False)["roles"]
    paint, alpha = theme_catalogue._selection_paint(roles["surface"], roles["text-selection-fill"])
    assert theme_catalogue.cr(theme_catalogue.mix(desk, paint, alpha), desk) >= 1.25


def test_generated_selection_keeps_diff_words_visible_and_readable() -> None:
    for theme in theme_catalogue.catalogue():
        roles = theme["roles"]
        stage = roles["background" if theme["dark"] else "surface"]
        fill = roles["text-selection-fill"]
        paint, alpha = theme_catalogue._selection_paint(stage, fill)
        assert 0 < alpha < 1
        assert theme_catalogue.mix(stage, paint, alpha) == fill
        minimum = 7 if theme["name"].startswith("Contrast") else 4.5
        for word in ("diff-added", "diff-removed"):
            selected = theme_catalogue.mix(roles[word], paint, alpha)
            assert theme_catalogue.cr(roles[word], selected) >= 1.2, theme["name"]
            ink = roles["text-selection-ink"]
            assert theme_catalogue.cr(ink, selected) >= minimum + 0.02, theme["name"]


def test_prototype_sidebar_selection_keeps_both_inks_readable() -> None:
    script = theme_catalogue.PROTOTYPE.read_text()
    themes = json.loads(script.split("var THEMES = ", 1)[1].strip().removesuffix(";"))
    for name, tokens in themes.items():
        selected = theme_catalogue.mix(
            tokens["surface-muted"], tokens["selection-fill"], float(tokens["selection-opacity"])
        )
        for ink in ("text", "text-secondary"):
            assert theme_catalogue.cr(tokens[ink], selected) >= 4.5, (name, ink)


def _over(rgba: str, background: str) -> str:
    red, green, blue, alpha = rgba.removeprefix("rgba(").removesuffix(")").split(",")
    color = bytes(map(int, (red, green, blue))).hex()
    return theme_catalogue.mix(background, color, float(alpha))


def _page_tokens(css: str) -> dict[str, str]:
    return dict(re.findall(r"--lf-([\w-]+): ([^;]+);", css))


def test_review_page_contrast() -> None:
    stylesheet = theme_catalogue.PAGE_THEME.read_text()
    light, dark = stylesheet.split("@media (prefers-color-scheme: dark)")
    for mode, css in zip(theme_catalogue.HANDWRITTEN, (light, dark)):
        tokens = _page_tokens(css)

        def check(ink: str, ground: str, overlay: str | None = None) -> None:
            background = tokens[ground]
            if overlay:
                background = _over(tokens[overlay], background)
            ratio = theme_catalogue.cr(tokens[ink], background)
            assert ratio >= 4.5, (mode, ink, ground, overlay, ratio)

        theme = theme_catalogue.read_theme(theme_catalogue.CATALOGUE / mode)
        selection_fill = tokens["text-selection-fill"]
        selection_ink = tokens["text-selection-ink"]
        assert selection_ink == theme["roles"]["text-selection-ink"]
        assert _over(selection_fill, tokens["surface"]) == theme["roles"]["text-selection-fill"]

        def check_selection(ground: str) -> None:
            selected = _over(selection_fill, ground)
            assert theme_catalogue.cr(selection_ink, selected) >= 4.5, (mode, ground)
            assert theme_catalogue.cr(ground, selected) >= 1.2, (mode, ground)

        for ground in ("bg", "surface", "surface-muted", "surface-element"):
            check_selection(tokens[ground])
            for ink in ("text", "text-secondary", "text-tertiary", "accent-ink"):
                check(ink, ground)
        for ground in ("bg", "surface"):
            check_selection(_over(tokens["highlight"], tokens[ground]))
            check("accent-ink", ground, "highlight")
            check("text", ground, "highlight")
        for ground in ("bg", "surface", "success-fill", "failure-fill"):
            check("text", ground, "highlight-active")
        for fill in ("accent", "accent-hover"):
            check("accent-text", fill)
        for status in ("working", "warning", "failure", "success"):
            check_selection(tokens[f"{status}-fill"])
            check(f"{status}-ink", f"{status}-fill")


@pytest.mark.parametrize("fill", ["#dce7f2", "#a18a15"])
def test_page_selection_reproduces_colored_fills_exactly(fill: str) -> None:
    light = theme_catalogue.read_theme(theme_catalogue.CATALOGUE / "Loopflow Light")
    light["roles"]["text-selection-fill"] = fill
    tokens = _page_tokens(theme_catalogue._page_root(light))
    assert _over(tokens["text-selection-fill"], tokens["surface"]) == fill


@pytest.mark.parametrize("fill", ["#fafafa", "#333231", "#ffffff"])
def test_page_generation_rejects_unreadable_selection(fill: str) -> None:
    light, dark = (
        theme_catalogue.read_theme(theme_catalogue.CATALOGUE / name)
        for name in theme_catalogue.HANDWRITTEN
    )
    light["roles"]["text-selection-fill"] = fill
    with pytest.raises(ValueError, match="contrast"):
        theme_catalogue.page_theme(light, dark)
