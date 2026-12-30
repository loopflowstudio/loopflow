import sys
from pathlib import Path

import pytest
from PIL import Image
from PIL.PngImagePlugin import PngInfo

from scripts import diff_screenshots


def _run(monkeypatch, *args):
    monkeypatch.setattr(sys, "argv", ["diff_screenshots.py", *map(str, args)])
    return diff_screenshots.main()


@pytest.fixture
def trees(tmp_path: Path):
    a, b = tmp_path / "before", tmp_path / "after"
    a.mkdir()
    b.mkdir()
    return a, b


def test_matches_nested_paths_and_ignores_other_files(trees, monkeypatch, capsys):
    a, b = trees
    for root in trees:
        (root / "dark").mkdir()
        Image.new("RGB", (2, 2), "white").save(root / "chat.png")
        Image.new("RGB", (2, 2), "black").save(root / "dark/chat.png")
    (a / "manifest.json").write_text("{}")
    assert _run(monkeypatch, a, b) == 0
    assert capsys.readouterr().out == "0 of 2 differ\n"


@pytest.mark.parametrize("pixel", [(80, 60, 60, 255), (60, 60, 60, 235)])
def test_one_changed_pixel_in_any_channel(trees, tmp_path, monkeypatch, capsys, pixel):
    a, b = trees
    output = tmp_path / "diff"
    name = "dark/chat.png"
    for root in trees:
        (root / "dark").mkdir()
    image = Image.new("RGBA", (4, 3), (60, 60, 60, 255))
    image.save(a / name)
    image.putpixel((2, 1), pixel)
    image.save(b / name)
    assert _run(monkeypatch, a, b, "--write", output) == 1
    assert capsys.readouterr().out.splitlines() == [
        "changed    dark/chat.png  1 px, max 20 of 255, x2-2 y1-1",
        "1 of 1 differ",
    ]
    with Image.open(output / name) as sheet:
        assert sheet.size == (12, 3)
        assert sheet.getpixel((2, 1)) == (60, 60, 60)
        assert sheet.getpixel((6, 1)) == pixel[:3]
        assert sheet.getpixel((10, 1)) == (255, 0, 255)
        assert sheet.getpixel((11, 1)) == (20, 20, 20)


def test_low_bits_of_16_bit_png_count_even_when_the_preview_matches(trees, monkeypatch, capsys):
    a, b = trees
    Image.new("I;16", (1, 1), 0x8000).save(a / "chat.png")
    Image.new("I;16", (1, 1), 0x8001).save(b / "chat.png")
    assert _run(monkeypatch, a, b) == 1
    assert "no 8-bit pixel change (low bits or encoding)" in capsys.readouterr().out


def test_reencoding_still_counts_as_a_difference(trees, monkeypatch, capsys):
    a, b = trees
    image = Image.new("RGBA", (1, 1))
    image.save(a / "chat.png")
    metadata = PngInfo()
    metadata.add_text("Description", "same pixels")
    image.save(b / "chat.png", pnginfo=metadata)
    assert _run(monkeypatch, a, b) == 1
    assert "no 8-bit pixel change (low bits or encoding)" in capsys.readouterr().out


def test_extras_and_resizes_share_a_sorted_report(trees, tmp_path, monkeypatch, capsys):
    a, b = (root / "screens" for root in trees)
    a.mkdir()
    b.mkdir()
    output = tmp_path / "diff"
    for root, size, color, extra in [(a, (3, 1), "red", "old"), (b, (2, 4), "blue", "new")]:
        image = Image.new("RGB", size, color)
        image.save(root / "sheet.png")
        image.save(root / f"{extra}.png")
    assert _run(monkeypatch, a, b, "--write", output) == 1
    assert capsys.readouterr().out.splitlines() == [
        f"only in {b}  new.png",
        f"only in {a}  old.png",
        "resized    sheet.png  3x1 -> 2x4",
        "3 of 3 differ",
    ]
    assert list(output.iterdir()) == [output / "sheet.png"]
    with Image.open(output / "sheet.png") as sheet:
        assert sheet.size == (5, 4)
        assert sheet.getpixel((2, 0)) == (255, 0, 0)
        assert sheet.getpixel((3, 3)) == (0, 0, 255)


@pytest.mark.parametrize("problem", ["empty", "missing", "file", "corrupt"])
def test_reports_errors_without_a_verdict(trees, monkeypatch, capsys, problem):
    a, b = trees
    if problem in ("missing", "file"):
        b.rmdir()
        if problem == "file":
            b.touch()
    if problem == "corrupt":
        Image.new("RGB", (1, 1)).save(a / "chat.png")
        (b / "chat.png").write_bytes(b"broken")
    assert _run(monkeypatch, a, b) == 2
    captured = capsys.readouterr()
    assert captured.err
    assert not captured.out


def test_write_cannot_replace_the_original(trees, monkeypatch):
    a, b = trees
    Image.new("RGB", (1, 1)).save(a / "chat.png")
    Image.new("RGB", (2, 1)).save(b / "chat.png")
    original = (a / "chat.png").read_bytes()
    assert _run(monkeypatch, a, b, "--write", a) == 2
    assert (a / "chat.png").read_bytes() == original
