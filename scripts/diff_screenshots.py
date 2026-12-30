"""Compare PNG trees byte-for-byte. Exit 0 for a match, 1 for differences, 2 for errors."""

from __future__ import annotations

import argparse
import sys
from dataclasses import dataclass
from functools import reduce
from pathlib import Path

from PIL import Image, ImageChops


@dataclass(frozen=True)
class Difference:
    name: str
    kind: str
    detail: str = ""


def _pngs(root: Path) -> set[str]:
    if not root.is_dir():
        raise ValueError(f"Not a directory: {root}")
    return {p.relative_to(root).as_posix() for p in root.rglob("*.png") if p.is_file()}


def _decode(path: Path) -> Image.Image:
    try:
        with Image.open(path, formats=["PNG"]) as image:
            return image.convert("RGBA")
    except (OSError, ValueError, Image.DecompressionBombError) as error:
        raise ValueError(f"Cannot decode {path}: {error}") from error


def _sheet(a: Image.Image, b: Image.Image, delta: Image.Image | None) -> Image.Image:
    width = a.width + b.width + (b.width if delta is not None else 0)
    sheet = Image.new("RGB", (width, max(a.height, b.height)), "#222222")
    sheet.paste(a)
    sheet.paste(b, (a.width, 0))
    if delta is not None:
        highlight = b.convert("RGB").point(lambda x: x // 3)
        highlight.paste("#ff00ff", mask=delta.point(lambda x: 255 if x else 0))
        sheet.paste(highlight, (a.width + b.width, 0))
    return sheet


def _describe(delta: Image.Image) -> str:
    bounds = delta.getbbox()
    if bounds is None:
        return "no 8-bit pixel change (low bits or encoding)"
    x0, y0, x1, y1 = bounds
    histogram = delta.histogram()
    changed = sum(histogram[1:])
    peak = max(i for i, count in enumerate(histogram) if count)
    return f"{changed} px, max {peak} of 255, x{x0}-{x1 - 1} y{y0}-{y1 - 1}"


def compare(a: Path, b: Path, write: Path | None = None) -> tuple[list[Difference], int]:
    left, right = _pngs(a), _pngs(b)
    names = left | right
    if not names:
        raise ValueError(f"No PNGs in {a} or {b}")
    labels = (a.name or str(a), b.name or str(b)) if a.name != b.name else (str(a), str(b))
    differences = []
    for name in sorted(names):
        if name not in left or name not in right:
            label = labels[0] if name in left else labels[1]
            differences.append(Difference(name, f"only in {label}"))
            continue
        # Simulator PNGs can carry 16-bit channels. Pillow drops their low bytes.
        if (a / name).read_bytes() == (b / name).read_bytes():
            continue
        before, after = _decode(a / name), _decode(b / name)
        if before.size != after.size:
            delta = None
            sizes = f"{before.width}x{before.height} -> {after.width}x{after.height}"
            differences.append(Difference(name, "resized", sizes))
        else:
            delta = reduce(ImageChops.lighter, ImageChops.difference(before, after).split())
            differences.append(Difference(name, "changed", _describe(delta)))
        if write is not None:
            path = write / name
            parents = path.resolve().parents
            if a.resolve() in parents or b.resolve() in parents:
                raise ValueError(f"Write diff sheets outside the input directories: {path}")
            path.parent.mkdir(parents=True, exist_ok=True)
            _sheet(before, after, delta).save(path)
    return differences, len(names)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("a", type=Path)
    parser.add_argument("b", type=Path)
    parser.add_argument("--write", type=Path, metavar="DIR", help="Save comparison sheets in DIR")
    args = parser.parse_args()
    try:
        differences, total = compare(args.a, args.b, args.write)
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 2
    for diff in differences:
        print(f"{diff.kind:<9}  {diff.name}  {diff.detail}".rstrip())
    print(f"{len(differences)} of {total} differ")
    return 1 if differences else 0


if __name__ == "__main__":
    sys.exit(main())
