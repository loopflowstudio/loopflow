import json
import re

import pytest

from scripts import theme_catalogue


def test_committed_themes_equal_a_fresh_run() -> None:
    assert theme_catalogue.check() == []


def test_generated_selection_moves_when_the_desk_matches_the_fill() -> None:
    spec = next(family["light"] for family in theme_catalogue.FAMILIES if family["family"] == "Contrast")
    desk = theme_catalogue.generate(spec, dark=False)["roles"]["text-selection-fill"]
    roles = theme_catalogue.generate({**spec, "desk": desk}, dark=False)["roles"]
    assert theme_catalogue.cr(roles["text-selection-fill"], desk) >= 1.25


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


def test_review_page_contrast() -> None:
    stylesheet = theme_catalogue.PAGE_THEME.read_text()
    light, dark = stylesheet.split("@media (prefers-color-scheme: dark)")
    for mode, css in zip(theme_catalogue.HANDWRITTEN, (light, dark)):
        tokens = dict(re.findall(r"--lf-([\w-]+): ([^;]+);", css))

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
        actual = _over(selection_fill, tokens["surface"])
        expected = theme["roles"]["text-selection-fill"]
        assert theme_catalogue.rgb(actual) == pytest.approx(
            theme_catalogue.rgb(expected), abs=3 / 255
        )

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


@pytest.mark.parametrize(
    ("fill", "failure"),
    [("#dce7f2", "expected #dce7f2"), ("#fafafa", "contrast"), ("#333231", "contrast")],
)
def test_page_generation_rejects_inaccurate_or_unreadable_selection(
    fill: str, failure: str
) -> None:
    light, dark = (
        theme_catalogue.read_theme(theme_catalogue.CATALOGUE / name)
        for name in theme_catalogue.HANDWRITTEN
    )
    light["roles"]["text-selection-fill"] = fill
    with pytest.raises(ValueError, match=failure):
        theme_catalogue.page_theme(light, dark)
