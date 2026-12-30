"""Generate the built-in themes, prototype theme table, website and review page CSS.

Loopflow Light and Loopflow Dark are handwritten. Review pages use both, and
loopflow.studio uses Loopflow Light. WEB_STATUS_ROLES supplies the Working ink
and status fills for both CSS outputs. Edit other themes in the specs below.

    uv run python scripts/theme_catalogue.py           # regenerate all outputs
    uv run python scripts/theme_catalogue.py --check   # fail on stale outputs
"""
from __future__ import annotations

import json
import math
import sys
from pathlib import Path
from textwrap import indent

ROOT = Path(__file__).resolve().parents[1]
CATALOGUE = ROOT / "swift/LoopflowDesign/Themes/Catalogue"
PROTOTYPE = ROOT / "design/prototypes/desktop-themes.js"
WEBSITE = ROOT / "website/static/theme.css"
PAGE_THEME = ROOT / "rust/loopflow-definitions/src/builtins/page/theme.css"
HANDWRITTEN = ("Loopflow Light", "Loopflow Dark")

STATUS_HUE = {"warning": "yellow", "failure": "red", "success": "green"}
STATUS_INKS = [f"{status}-ink" for status in STATUS_HUE]
CSS_STATUSES = ("working", *STATUS_HUE)
CSS_STATUS_ROLES = [f"{status}-{part}" for status in CSS_STATUSES for part in ("ink", "fill")]
WEB_STATUS_ROLES = {
    "Loopflow Light": {
        "working-ink": "#3d5a78", "working-fill": "#dce7f2", "warning-fill": "#f9e9c9",
        "failure-fill": "#f9d6d4", "success-fill": "#d5ecdc",
    },
    "Loopflow Dark": {
        "working-ink": "#adbcca", "working-fill": "#3e454b", "warning-fill": "#4b463d",
        "failure-fill": "#504242", "success-fill": "#3d4a45",
    },
}

TERMINAL_KEYS = ["background", "foreground", "cursor-color", "cursor-text", "selection-background", "selection-foreground"]
ROLES = [
    "desk", "background", "surface", "surface-muted", "surface-element", "border", "border-strong",
    "border-active", "shadow", "text", "text-secondary", "text-tertiary",
    "link-ink", "emphasis-ink",
    "accent", "accent-hover", "accent-pressed", "accent-text", "accent-ink",
    "text-selection-fill", "text-selection-ink", "selection-fill",
    *STATUS_INKS, "diff-added", "diff-removed",
]
# The prototype's names for the roles it paints.
PROTOTYPE_ROLES = {
    "desk": "desk", "background": "background", "surface": "surface",
    "surface-muted": "surface-muted",
    "surface-element": "surface-element", "border": "border", "border-strong": "border-strong",
    "text": "text", "text-secondary": "text-secondary", "text-tertiary": "text-tertiary",
    "link-ink": "link-ink",
    "emphasis-ink": "emphasis-ink", "accent": "accent", "accent-text": "accent-text",
    "keyboard-focus": "accent-ink", "selection-fill": "selection-fill",
    "working": "accent-ink", "waiting": "warning-ink",
    "failure": "failure-ink", "success": "success-ink",
}
# The roles the website paints, under their own names.
WEBSITE_ROLES = [
    "desk", "background", "surface", "surface-muted", "surface-element", "border",
    "border-strong", "border-active", "shadow", "text", "text-secondary", "text-tertiary",
    "link-ink", "accent", "accent-hover", "accent-pressed",
    "accent-text", "accent-ink", *CSS_STATUS_ROLES,
]

PAGE_ROLES = [
    "text-selection-ink",
    "surface", "surface-muted", "surface-element", "border", "border-strong",
    "text", "text-secondary", "text-tertiary",
    "accent", "accent-hover", "accent-text", "accent-ink",
    *CSS_STATUS_ROLES,
]


# ── color, as `ThemeRGB` computes it ─────────────────────────────────────────

def _rgb_bytes(color: str) -> bytes:
    return bytes.fromhex(color.removeprefix("#"))


def rgb(color: str) -> tuple[float, ...]:
    return tuple(channel / 255 for channel in _rgb_bytes(color))


def hexs(c):
    return "#%02x%02x%02x" % tuple(min(255, max(0, int(v * 255 + 0.5))) for v in c)


def lum(h):
    c = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in rgb(h)]
    return c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722


def cr(a, b):
    x, y = lum(a), lum(b)
    return (max(x, y) + 0.05) / (min(x, y) + 0.05)


def mix(a, b, amount):
    """`ThemeRGB.mixed(with:amount:)`: amount of b over a."""
    return hexs(tuple(x * (1 - amount) + y * amount for x, y in zip(rgb(a), rgb(b))))


def _selection_paint(ground: str, fill: str) -> tuple[str, float]:
    """Minimum opacity that produces fill on ground, as in PaletteDefinition."""
    alpha = 0.0
    for base, target in zip(rgb(ground), rgb(fill)):
        if target < base:
            alpha = max(alpha, (base - target) / base)
        elif target > base:
            alpha = max(alpha, (target - base) / (1 - base))
    return (mix(ground, fill, 1 / alpha) if alpha else ground), alpha


def ok(L, C, h):
    """OKLCH to sRGB hex, clipped to the gamut."""
    a, b = C * math.cos(math.radians(h)), C * math.sin(math.radians(h))
    l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s = (L - 0.0894841775 * a - 1.2914855480 * b) ** 3
    lin = (4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
           -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
           -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s)
    out = []
    for v in lin:
        v = min(1, max(0, v))
        out.append(12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055)
    return "#%02x%02x%02x" % tuple(int(v * 255 + 0.5) for v in out)


def readable(color, surfaces, dark, ratio=4.5):
    """`ThemeRGB.readable(on:dark:ratio:)`: toward white (dark) or black until every surface reads."""
    end = "#ffffff" if dark else "#000000"
    for step in range(256):
        v = mix(color, end, step / 255)
        if all(cr(v, s) >= ratio + 0.02 for s in surfaces):
            return v
    return end


# ── the families ─────────────────────────────────────────────────────────────

HUES = {"red": 27, "green": 148, "yellow": 88, "blue": 255, "magenta": 330, "cyan": 200}

# One spec per appearance; `idea` heads both files.
# ground/text/accent are OKLCH. `on_accent` is the button text: "light" or "dark".
FAMILIES = [
    {
        "family": "Sorbet",
        "idea": "Pastels at one lightness on a violet-navy ground: every accent equally loud, none shouting.",
        "dark": dict(name="Sorbet", ground=(0.245, 0.035, 285), text=(0.92, 0.025, 285), accent=(0.80, 0.10, 350),
                     on_accent="dark", ink=(0.80, 0.10, 350), status_c=0.10, ansi_c=0.11,
                     hues=dict(blue=265, magenta=345, cyan=195)),
        "light": dict(name="Sorbet Day", ground=(0.972, 0.012, 300), text=(0.30, 0.05, 285), accent=(0.52, 0.15, 350),
                      on_accent="light", ink=(0.50, 0.15, 350), status_c=0.13, ansi_c=0.14,
                      hues=dict(blue=265, magenta=345, cyan=195)),
    },
    {
        "family": "Signal",
        "idea": "Saturated syntax on a neutral slate, the incumbent look: high chroma, clear separation.",
        "dark": dict(name="Signal", ground=(0.265, 0.018, 262), text=(0.90, 0.012, 262), accent=(0.60, 0.19, 300),
                     on_accent="light", ink=(0.78, 0.14, 300), status_c=0.15, ansi_c=0.17,
                     hues=dict(yellow=95, green=140)),
        "light": dict(name="Signal Light", ground=(0.985, 0.004, 262), text=(0.27, 0.02, 262), accent=(0.50, 0.21, 300),
                      on_accent="light", ink=(0.48, 0.20, 300), status_c=0.17, ansi_c=0.18,
                      hues=dict(yellow=80, green=145)),
    },
    {
        "family": "Tannin",
        "idea": "Roast and parchment with muted earth colors: warm, low glare, made for long sessions.",
        "dark": dict(name="Tannin", ground=(0.255, 0.016, 70), text=(0.89, 0.035, 85), accent=(0.70, 0.13, 58),
                     on_accent="dark", ink=(0.78, 0.11, 62), status_c=0.09, ansi_c=0.10,
                     hues=dict(green=125, blue=230, cyan=180, magenta=355, yellow=85)),
        "light": dict(name="Tannin Light", ground=(0.952, 0.03, 85), text=(0.30, 0.03, 60), accent=(0.52, 0.13, 50),
                      on_accent="light", ink=(0.48, 0.12, 50), status_c=0.10, ansi_c=0.11,
                      hues=dict(green=125, blue=230, cyan=180, magenta=355, yellow=80)),
    },
    {
        "family": "Fjord",
        "idea": "Calm blue-grey with frost accents: low chroma everywhere, a quiet room.",
        "dark": dict(name="Fjord", ground=(0.285, 0.027, 255), text=(0.93, 0.014, 240), accent=(0.76, 0.08, 215),
                     on_accent="dark", ink=(0.80, 0.08, 215), status_c=0.08, ansi_c=0.085,
                     hues=dict(blue=240, cyan=205)),
        "light": dict(name="Fjord Light", ground=(0.962, 0.01, 240), text=(0.31, 0.035, 255), accent=(0.48, 0.08, 212),
                      on_accent="light", ink=(0.47, 0.08, 212), status_c=0.09, ansi_c=0.10,
                      hues=dict(blue=240, cyan=205)),
    },
    {
        "family": "Folio",
        "idea": "Ink on newsprint, and the same inks reversed: one set of accents for both appearances.",
        "light": dict(name="Folio", ground=(0.975, 0.013, 95), text=(0.21, 0.01, 95), accent=(0.52, 0.17, 33),
                      on_accent="light", ink=(0.50, 0.16, 33), emphasis="text", status_c=0.14, ansi_c=0.15,
                      hues={}),
        "dark": dict(name="Folio Night", ground=(0.19, 0.006, 95), text=(0.92, 0.014, 95), accent=(0.55, 0.17, 33),
                     on_accent="light", ink=(0.74, 0.14, 33), emphasis="text", status_c=0.13, ansi_c=0.14,
                     hues={}),
    },
    {
        "family": "Arcade",
        "idea": "Neon on midnight, and a risograph print for day: the loud one, kept readable.",
        "dark": dict(name="Arcade", ground=(0.19, 0.06, 295), text=(0.93, 0.03, 300), accent=(0.72, 0.24, 345),
                     on_accent="dark", ink=(0.86, 0.12, 200), status_c=0.17, ansi_c=0.20,
                     hues=dict(magenta=345, cyan=200, blue=275, yellow=100)),
        "light": dict(name="Arcade Day", ground=(0.975, 0.006, 300), text=(0.26, 0.09, 290), accent=(0.55, 0.24, 350),
                      on_accent="light", ink=(0.46, 0.17, 250), status_c=0.17, ansi_c=0.19,
                      hues=dict(magenta=350, cyan=210, blue=265)),
    },
    {
        "family": "Graphite",
        "idea": "Almost no color. Structure by weight, one blue for action, and only an error is loud.",
        "dark": dict(name="Graphite", ground=(0.215, 0.0, 0), text=(0.91, 0.0, 0), accent=(0.58, 0.17, 258),
                     on_accent="light", ink=(0.78, 0.11, 258), emphasis="text", status_c=0.06, ansi_c=0.05,
                     loud="failure", hues={}),
        "light": dict(name="Graphite Light", ground=(0.985, 0.0, 0), text=(0.22, 0.0, 0), accent=(0.50, 0.18, 258),
                      on_accent="light", ink=(0.48, 0.16, 258), emphasis="text", status_c=0.07, ansi_c=0.06,
                      loud="failure", hues={}),
    },
    {
        "family": "Contrast",
        "idea": "7:1 for every word, pure ground, the selection drawn as an outline-strength fill.",
        "dark": dict(name="Contrast", ground=(0.0, 0.0, 0), text=(1.0, 0.0, 0), accent=(0.80, 0.16, 95),
                     on_accent="dark", ink=(0.90, 0.16, 95), status_c=0.13, ansi_c=0.15, ratio=7, secondary_L=0.92,
                     hues={}),
        "light": dict(name="Contrast Light", ground=(1.0, 0.0, 0), text=(0.0, 0.0, 0), accent=(0.40, 0.17, 258),
                      on_accent="light", ink=(0.38, 0.17, 258), status_c=0.15, ansi_c=0.16, ratio=7, secondary_L=0.26,
                      hues={}),
    },
    {
        "family": "Moss",
        "idea": "A forest floor: a deep moss ground with sulphur-yellow lichen as the accent by night, moss-green ink on pale lichen by day.",
        "dark": dict(name="Moss", ground=(0.265, 0.035, 128), text=(0.91, 0.03, 115), accent=(0.86, 0.13, 105),
                     on_accent="dark", ink=(0.86, 0.12, 105), status_c=0.10, ansi_c=0.11,
                     hues=dict(green=135, yellow=95, cyan=185)),
        "light": dict(name="Moss Light", ground=(0.95, 0.03, 112), text=(0.29, 0.04, 128), accent=(0.45, 0.10, 128),
                      on_accent="light", ink=(0.43, 0.10, 128), status_c=0.12, ansi_c=0.13,
                      hues=dict(green=135, yellow=90, cyan=185)),
    },
    {
        "family": "Fig",
        "idea": "The fruit and the leaf: a plum ground with a lime accent at night, a leaf-green ground with plum ink by day.",
        "dark": dict(name="Fig", ground=(0.24, 0.05, 345), text=(0.93, 0.02, 345), accent=(0.82, 0.16, 125),
                     on_accent="dark", ink=(0.84, 0.14, 125), status_c=0.11, ansi_c=0.12,
                     hues=dict(magenta=355, green=135)),
        "light": dict(name="Fig Leaf", ground=(0.965, 0.025, 125), text=(0.28, 0.07, 345), accent=(0.45, 0.14, 345),
                      on_accent="light", ink=(0.44, 0.14, 345), status_c=0.12, ansi_c=0.13,
                      hues=dict(magenta=355, green=135)),
    },
    {
        "family": "Terracotta",
        "idea": "Fired clay with a cobalt glaze: a burnt-orange ground and the deep blue painted over it.",
        "dark": dict(name="Terracotta", desk="#25120d", accent_link=True,
                     ground=(0.27, 0.045, 38), text=(0.92, 0.02, 60), accent=(0.72, 0.12, 268),
                     on_accent="dark", ink=(0.80, 0.10, 268), status_c=0.10, ansi_c=0.11,
                     hues=dict(red=18, blue=235)),
        "light": dict(name="Terracotta Light", accent_link=True,
                      ground=(0.95, 0.03, 50), text=(0.30, 0.05, 40), accent=(0.45, 0.15, 265),
                      on_accent="light", ink=(0.43, 0.15, 265), status_c=0.12, ansi_c=0.13,
                      hues=dict(red=18, blue=235)),
    },
]


def generate(spec, dark):
    ratio = spec.get("ratio", 4.5)
    L0, C0, h0 = spec["ground"]
    bg = ok(L0, C0, h0)
    step = (lambda d: ok(min(L0 + d, 0.995), C0, h0))
    if dark:
        ladder = [bg, step(0.028), step(0.05), step(0.075)]
    else:
        ladder = [bg, ok(min(L0 + 0.012, 1.0), C0 * 0.6, h0), step(-0.028), step(-0.05)]
    if ratio == 7:
        ladder = [bg, step(0.18 if dark else -0.015), step(0.24 if dark else -0.03), step(0.30 if dark else -0.045)]
    surface = ladder[1]
    stage = bg if dark else surface
    desk = spec.get("desk")
    if desk is None:
        toward_black = (mix(stage, "#000000", step / 255) for step in range(256))
        desk = next((color for color in toward_black if cr(stage, color) >= 1.17), "#000000")
    opacity = 0.12 if dark else 0.13
    grounds = ladder + [desk]
    text = readable(ok(*spec["text"]), grounds, dark, ratio)
    unfocused = mix(stage, desk, 0.5)
    selected_rows = [mix(base, text, opacity) for base in (desk, unfocused, surface, bg)]
    stage_well = mix(stage, text, 0.05)
    insets = [stage_well, mix(stage, text, 0.085)]

    tL, tC, th = spec["text"]
    secondary = readable(ok(spec.get("secondary_L", 0.82 if dark else 0.40), tC * 0.8, th),
                         grounds + selected_rows, dark, ratio)
    # Tertiary: as far toward the ground as it can go and still read.
    tertiary = secondary
    for amount in [x / 100 for x in range(45, 4, -1)]:
        candidate = mix(secondary, bg, amount)
        if all(cr(candidate, g) >= ratio + 0.02 for g in grounds + insets):
            tertiary = candidate
            break
    ink = readable(ok(*spec["ink"]), grounds, dark, ratio)
    link = ink if spec.get("accent_link") else text
    emphasis = text if spec.get("emphasis") == "text" else ink

    # The button: its own fill, with text that holds on rest, hover and pressed.
    fill = ok(*spec["accent"])
    if spec["on_accent"] == "dark":
        on = bg if L0 < 0.5 else text
        fill = readable(fill, [on], True, 4.6)
        hover, pressed = mix(fill, "#ffffff", 0.14), mix(fill, "#ffffff", 0.28)
    else:
        on = "#fbfaf8"
        fill = readable(fill, [on], False, 4.6)
        hover, pressed = mix(fill, "#000000", 0.14), mix(fill, "#000000", 0.28)

    hues = dict(HUES, **spec["hues"])
    roles = {
        "desk": desk, "background": bg, "surface": surface,
        "surface-muted": ladder[2], "surface-element": ladder[3],
        "border": mix(bg, secondary, 0.2), "border-strong": mix(bg, secondary, 0.36),
        "border-active": readable(mix(bg, secondary, 0.55), ladder, dark, 3.05), "shadow": "#000000",
        "text": text, "text-secondary": secondary, "text-tertiary": tertiary,
        "link-ink": link, "emphasis-ink": emphasis,
        "accent": fill, "accent-hover": hover, "accent-pressed": pressed, "accent-text": on, "accent-ink": ink,
        "text-selection-ink": text,
        "selection-fill": text,
    }

    def diff_fill(seed):
        highlight = stage
        for percent in range(1, 101):
            candidate = mix(stage, seed, percent / 100)
            if min(cr(text, candidate), cr(secondary, candidate)) < ratio + 0.02:
                break
            highlight = candidate
            if cr(stage, highlight) >= 1.8:
                break
        return highlight

    for status, hue_name in STATUS_HUE.items():
        c = spec["status_c"] * (2.4 if spec.get("loud") == status else 1)
        hue = hues[hue_name]
        roles[f"{status}-ink"] = readable(ok(0.80 if dark else 0.50, c, hue), grounds, dark, ratio)
        if status in ("success", "failure"):
            seed = ok(0.50 if dark else 0.72, max(c * 1.6, 0.12), hue)
            roles["diff-added" if status == "success" else "diff-removed"] = diff_fill(seed)

    plain = [desk, stage, unfocused, surface, *insets]
    words = [roles["diff-added"], roles["diff-removed"]]
    tints = words.copy()
    for base in (stage, unfocused):
        tints.extend(mix(base, word, 0.45) for word in words)
        tints.extend([mix(base, ink, 0.24), mix(base, text, opacity)])
    mobile = [bg, surface, stage_well, mix(bg, text, 0.05)]
    mobile_opacity = 0.35 if dark else 0.20

    def readable_selection(selection: str) -> bool:
        paint, alpha = _selection_paint(stage, selection)
        for bases, minimum in ((plain, 1.25), (tints, 1.2)):
            for ground in bases:
                selected = mix(ground, paint, alpha)
                # Allow for AppKit rounding premultiplied channels on diff words.
                if cr(selected, ground) < minimum or cr(text, selected) < ratio + 0.02:
                    return False
        for ground in mobile:
            tint = mix(ground, selection, 1 / mobile_opacity)
            if cr(ground, mix(ground, tint, mobile_opacity)) < 1.25:
                return False
        return True

    for percent in range(36 if ratio == 7 else 18, 6, -1):
        offset = (percent if dark else -percent) / 100
        selection = ok(L0 + offset, C0, h0)
        if readable_selection(selection):
            roles["text-selection-fill"] = selection
            break
    else:
        raise ValueError(f"{spec['name']} has no readable text selection")

    # Terminal: the same ground and text as the window; the accent ink is the cursor.
    def ansi(name, L, C, r=4.5):
        return readable(ok(L, C, hues[name]), [bg], dark, r)
    normal_L, bright_L = (0.74, 0.83) if dark else (0.50, 0.44)
    bright_C = 1.1 if dark else 1.3
    a = [None] * 16
    for i, name in enumerate(["red", "green", "yellow", "blue", "magenta", "cyan"], start=1):
        c = spec["ansi_c"] * (2.4 if spec.get("loud") == "failure" and name == "red" else 1)
        a[i] = ansi(name, normal_L, c)
        a[i + 8] = ansi(name, bright_L, c * bright_C)
    if dark:
        a[0], a[8], a[7], a[15] = ok(L0 + 0.09, C0, h0), readable(ok(0.62, C0 * 1.4, h0), [bg], True, 4.5), secondary, text
    else:
        a[0], a[8], a[7], a[15] = text, readable(ok(0.56, C0 * 2, h0), [bg], False, 4.5), ok(0.84, C0, h0), ok(0.995, C0 * 0.5, h0)
    return {
        "name": spec["name"], "dark": dark, "ansi": a, "selection-opacity": opacity, "roles": roles,
        "term": {"background": bg, "foreground": text, "cursor-color": ink, "cursor-text": bg,
                 "selection-background": text, "selection-foreground": bg},
    }


def catalogue():
    """The generated themes, each family's light theme before its dark one."""
    themes = []
    for family in FAMILIES:
        for mode in ("light", "dark"):
            theme = generate(family[mode], mode == "dark")
            theme["idea"] = family["idea"]
            themes.append(theme)
    return themes


# ── files ────────────────────────────────────────────────────────────────────

def theme_file(t):
    lines = [f"# {t['name']}: Loopflow built-in theme, written by scripts/theme_catalogue.py.", f"# {t['idea']}"]
    lines += [f"{k} = {t['term'][k]}" for k in TERMINAL_KEYS]
    lines += [f"palette = {i}={c}" for i, c in enumerate(t["ansi"])]
    lines.append(f"loopflow-appearance = {'dark' if t['dark'] else 'light'}")
    lines += [f"loopflow-{k} = {t['roles'][k]}" for k in ROLES]
    lines.append(f"loopflow-selection-opacity = {t['selection-opacity']:g}")
    return "\n".join(lines) + "\n"


def read_theme(path):
    """A handwritten theme file in the shape the specs build: name, appearance, terminal, ANSI and roles."""
    t = {"name": path.name, "dark": False, "term": {}, "roles": {}}
    ansi = {}
    for raw in path.read_text().splitlines():
        line = raw.strip()
        if line.startswith("#") or "=" not in line:
            continue
        key, value = [p.strip() for p in line.split("=", 1)]
        if key == "palette":
            index, color = value.split("=", 1)
            ansi[int(index)] = color.strip().lower()
        elif key in TERMINAL_KEYS:
            t["term"][key] = value.lower()
        elif key == "loopflow-appearance":
            t["dark"] = value == "dark"
        elif key == "loopflow-selection-opacity":
            t["selection-opacity"] = float(value)
        elif key.startswith("loopflow-"):
            t["roles"][key[len("loopflow-"):]] = value.lower()
    t["ansi"] = [ansi[i] for i in range(16)]
    return t


def prototype(themes: list[dict]) -> str:
    """`desktop-themes.js`: the roles the prototypes paint, in the app's order: Loopflow, then by name."""
    tokens = {}
    for t in themes:
        tokens[t["name"]] = {
            "_mode": "dark" if t["dark"] else "light",
            **{key: t["roles"][role] for key, role in PROTOTYPE_ROLES.items()},
            "selection-opacity": f'{t["selection-opacity"]:g}',
        }
    header = (
        "// Written by scripts/theme_catalogue.py from "
        "swift/LoopflowDesign/Themes/Catalogue; do not edit.\n"
    )
    return header + "var THEMES = " + json.dumps(tokens, indent=0) + ";\n"


def _web_roles(theme: dict) -> dict[str, str]:
    extra = WEB_STATUS_ROLES[theme["name"]]
    overlap = theme["roles"].keys() & extra.keys()
    if overlap:
        raise ValueError(f"{theme['name']} contains web-only roles: {', '.join(sorted(overlap))}")
    return theme["roles"] | extra


def website(light: dict) -> str:
    """`theme.css`: Loopflow Light's roles and light terminal, the only colors the site has."""
    roles = _web_roles(light)
    rows = [f"    --{role}: {roles[role]};" for role in WEBSITE_ROLES]
    rows += [f"    --terminal-{key}: {light['term'][key]};" for key in ("background", "foreground")]
    rows += [f"    --terminal-{i}: {c};" for i, c in enumerate(light["ansi"])]
    header = "/* Written by scripts/theme_catalogue.py from Loopflow Light; do not edit. */\n"
    return header + ":root {\n" + "\n".join(rows) + "\n}\n"


def _css_channels(color: str) -> str:
    return ", ".join(map(str, _rgb_bytes(color)))


def _page_selection(theme: dict) -> str:
    roles = _web_roles(theme)
    ink = roles["text-selection-ink"]
    paint, alpha = _selection_paint(roles["surface"], roles["text-selection-fill"])
    # Three decimal places can shift a channel by one byte on a saturated fill.
    alpha = round(alpha, 6)
    for ground in (
        "background", "surface", "surface-muted", "surface-element",
        *(f"{status}-fill" for status in CSS_STATUSES),
    ):
        selected = mix(roles[ground], paint, alpha)
        if cr(ink, selected) < 4.5 or cr(roles[ground], selected) < 1.2:
            raise ValueError(f"{theme['name']} selection has insufficient contrast on {ground}")
    return f"rgba({_css_channels(paint)}, {alpha})"


def _page_root(theme: dict) -> str:
    roles = _web_roles(theme)
    dark = theme["dark"]
    ink = _css_channels(roles["accent-ink"])
    shadow = _css_channels(roles["shadow"])
    tokens = {
        "bg": roles["background"],
        "text-selection-fill": _page_selection(theme),
        **{role: roles[role] for role in PAGE_ROLES},
        "highlight": f"rgba({ink}, {0.16 if dark else 0.14})",
        "highlight-active": f"rgba({ink}, {0.34 if dark else 0.28})",
        "highlight-line": f"rgba({ink}, {0.65 if dark else 0.45})",
    }
    if dark:
        tokens["shadow"] = f"0 10px 30px rgba({shadow}, 0.44)"
        tokens["shadow-sm"] = f"0 4px 14px rgba({shadow}, 0.30)"
    else:
        tokens["shadow"] = f"0 8px 26px rgba({shadow}, 0.14)"
        tokens["shadow-sm"] = f"0 3px 12px rgba({shadow}, 0.08)"
        tokens["font-serif"] = '"Old Standard TT", Georgia, "Times New Roman", serif'
        tokens["font-sans"] = (
            '"Atkinson Hyperlegible Next", -apple-system, BlinkMacSystemFont, '
            '"Segoe UI", sans-serif'
        )
        tokens["font-mono"] = (
            '"Spline Sans Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, monospace'
        )
    rows = [f"  --lf-{key}: {value};" for key, value in tokens.items()]
    return ":root {\n" + "\n".join(rows) + "\n}"


def page_theme(light: dict, dark: dict) -> str:
    names = " and ".join(HANDWRITTEN)
    return f"""/* Written by scripts/theme_catalogue.py from {names}. Do not edit.
 * Override individual properties in .lf/theme.css. */
{_page_root(light)}

@media (prefers-color-scheme: dark) {{
{indent(_page_root(dark), '  ')}
}}
"""


def outputs():
    light, dark = (read_theme(CATALOGUE / name) for name in HANDWRITTEN)
    themes = catalogue()
    files = {CATALOGUE / t["name"]: theme_file(t) for t in themes}
    files[PROTOTYPE] = prototype([light, dark, *sorted(themes, key=lambda t: t["name"])])
    files[WEBSITE] = website(light)
    files[PAGE_THEME] = page_theme(light, dark)
    return files


def stale(files):
    """Catalogue files neither handwritten nor generated."""
    keep = set(HANDWRITTEN) | {p.name for p in files if p.parent == CATALOGUE}
    return [p for p in CATALOGUE.iterdir() if p.is_file() and not p.name.startswith(".") and p.name not in keep]


def check():
    files = outputs()
    differ = [p for p, text in files.items() if not p.exists() or p.read_text() != text]
    return [str(p.relative_to(ROOT)) for p in differ + stale(files)]


def write():
    files = outputs()
    for path in stale(files):
        path.unlink()
    for path, text in files.items():
        path.write_text(text)


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        differ = check()
        if differ:
            sys.exit("Run `uv run python scripts/theme_catalogue.py`; these differ from a fresh run:\n  " + "\n  ".join(differ))
    elif sys.argv[1:]:
        sys.exit("usage: theme_catalogue.py [--check]")
    else:
        write()
