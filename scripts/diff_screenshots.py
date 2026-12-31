"""Compare PNG trees byte-for-byte. Exit 0 for a match, 1 for differences, 2 for errors."""

from __future__ import annotations

import argparse
import sys
from functools import reduce
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageChops


def _pngs(root: Path) -> set[str]:
    if not root.is_dir():
        raise ValueError(f"Not a directory: {root}")
    return {p.relative_to(root).as_posix() for p in root.rglob("*.png") if p.is_file()}


def _decode(path: Path, data: bytes) -> Image.Image:
    try:
        with Image.open(BytesIO(data), formats=["PNG"]) as image:
            return image.convert("RGBA")
    except Image.UnidentifiedImageError as error:
        raise ValueError(f"Not a PNG: {path}") from error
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


def _compare(a: Path, b: Path, write: Path | None) -> tuple[list[str], int]:
    if write is not None:
        destination = write.resolve()
        if destination.is_relative_to(a.resolve()) or destination.is_relative_to(b.resolve()):
            raise ValueError(f"--write {write} must be outside both input directories")
        if write.is_symlink() or destination.exists():
            if not destination.is_dir() or any(destination.iterdir()):
                raise ValueError(f"--write {write} must be a new or empty directory")
        write = destination

    left, right = _pngs(a), _pngs(b)
    names = left | right
    if not names:
        raise ValueError(f"No PNGs in {a} or {b}")
    lines = []
    for name in sorted(names):
        if name not in left or name not in right:
            root = a if name in left else b
            label = root.name if root.name and a.name != b.name else root
            lines.append(f"only in {label}  {name}")
            continue

        # Simulator PNGs can carry 16-bit channels. Pillow drops their low bytes.
        first, second = (a / name).read_bytes(), (b / name).read_bytes()
        if first == second:
            continue
        before, after = _decode(a / name, first), _decode(b / name, second)
        if before.size != after.size:
            delta = None
            sizes = f"{before.width}x{before.height} -> {after.width}x{after.height}"
            lines.append(f"resized    {name}  {sizes}")
        else:
            delta = reduce(ImageChops.lighter, ImageChops.difference(before, after).split())
            lines.append(f"changed    {name}  {_describe(delta)}")

        if write is not None:
            path = write / name
            path.parent.mkdir(parents=True, exist_ok=True)
            _sheet(before, after, delta).save(path)
    return lines, len(names)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("a", type=Path)
    parser.add_argument("b", type=Path)
    parser.add_argument(
        "--write",
        type=Path,
        metavar="DIR",
        help="Save comparison sheets in a new or empty directory outside both inputs",
    )
    args = parser.parse_args(argv)
    try:
        lines, total = _compare(args.a, args.b, args.write)
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 2
    print(*lines, f"{len(lines)} of {total} differ", sep="\n")
    return 1 if lines else 0


if __name__ == "__main__":
    sys.exit(main())
