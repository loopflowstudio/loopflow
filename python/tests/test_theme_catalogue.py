import json
import re

from scripts import theme_catalogue


def test_committed_themes_equal_a_fresh_run() -> None:
    assert theme_catalogue.check() == []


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
    for mode, css in (("light", light), ("dark", dark)):
        tokens = dict(re.findall(r"--lf-([\w-]+): ([^;]+);", css))

        def check(ink: str, ground: str, overlay: str | None = None) -> None:
            background = tokens[ground]
            if overlay:
                background = _over(tokens[overlay], background)
            ratio = theme_catalogue.cr(tokens[ink], background)
            assert ratio >= 4.5, (mode, ink, ground, overlay, ratio)

        for ground in ("bg", "surface", "surface-muted", "surface-element"):
            for ink in ("text", "text-secondary", "text-tertiary", "accent-ink"):
                check(ink, ground)
        for ground in ("bg", "surface"):
            check("accent-ink", ground, "highlight")
            check("text", ground, "highlight")
        for ground in ("bg", "surface", "success-fill", "failure-fill"):
            check("text", ground, "highlight-active")
        for fill in ("accent", "accent-hover"):
            check("accent-text", fill)
        for status in ("working", "warning", "failure", "success"):
            check(f"{status}-ink", f"{status}-fill")
