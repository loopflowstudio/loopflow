"""Reclaim superseded generations inside a Cargo target that is still in use.

Cargo never collects its own history: every change to a dependency, feature
set or toolchain leaves another hashed copy of each unit in `deps/`, and
`incremental/` keeps one directory per hash. Cargo's own records say which
copies are current: `.fingerprint/<package>-<hash>/` holds one JSON per unit,
and a unit's `deps` list names the fingerprints of what it was built against.

A unit is superseded only when all of these hold:
- a sibling with the same identity (name, features, profile, target, flags,
  toolchain, dependency names) was built after it,
- nothing it was built from or into is still in use (no kept unit refers to it),
- nothing under it was written, opened or read for the idle window,
- none of its outputs is hard-linked elsewhere (a final binary).
Anything else is kept. Removal takes Cargo's own build-directory locks and drops
a unit's fingerprint before its outputs, so Cargo can never call a removed
output fresh.
"""

from __future__ import annotations

import fcntl
import json
import os
import re
import shutil
import stat
from collections import Counter
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Iterator

IDLE_SECONDS = 3 * 3600
# rustc finishes an incremental session minutes after cargo stamps the unit.
COMPILE_WINDOW_SECONDS = 3600
LOCK_NAMES = (".cargo-build-lock", ".cargo-lock")
SWEEPABLE_KINDS = ("lib-", "test-", "bin-", "example-", "bench-")
OUTPUT_NAME = re.compile(r"^(.+?)-([0-9a-f]{16})(\..*)?$")
FINGERPRINT_DIR = re.compile(r"^(.+)-([0-9a-f]{16})$")


@dataclass
class Unit:
    directory: Path
    package: str
    digest: str
    key: tuple
    fingerprint: int
    references: frozenset[int]
    invoked: float
    touched: float
    names: set[str] = field(default_factory=set)
    outputs: list[Path] = field(default_factory=list)
    linked: bool = False


@dataclass
class Plan:
    profile: Path
    units: list[Unit] = field(default_factory=list)
    incremental: list[Path] = field(default_factory=list)
    leftovers: list[Path] = field(default_factory=list)
    bytes: int = 0
    kept: Counter = field(default_factory=Counter)
    removed_paths: int = 0


def profiles(target: Path) -> list[Path]:
    """Profile directories of a target, including `<triple>/<profile>`."""
    found = []
    for first in sorted(_directories(target)):
        if _is_profile(first):
            found.append(first)
        else:
            found.extend(path for path in sorted(_directories(first)) if _is_profile(path))
    return found


def unrecognized(target: Path) -> list[Path]:
    """Directories that carry Cargo build locks or `deps/` but not the records `profiles` reads."""
    found = []
    for first in sorted(_directories(target)):
        for path in (first, *sorted(_directories(first))):
            if _is_profile(path):
                break
            if (path / "deps").is_dir() or any((path / name).exists() for name in LOCK_NAMES):
                found.append(path)
    return found


def _directories(path: Path) -> list[Path]:
    try:
        with os.scandir(path) as entries:
            return [Path(e.path) for e in entries if e.is_dir(follow_symlinks=False)]
    except OSError:
        return []


def _is_profile(path: Path) -> bool:
    return (path / ".fingerprint").is_dir() and (path / "deps").is_dir()


@contextmanager
def build_lock(profile: Path) -> Iterator[bool]:
    """Hold Cargo's exclusive build locks; yield False when any is taken or absent."""
    descriptors: list[int] = []
    acquired = False
    try:
        for name in LOCK_NAMES:
            path = profile / name
            if not path.exists():
                continue
            descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
            descriptors.append(descriptor)
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        acquired = bool(descriptors)
    except (BlockingIOError, OSError):
        acquired = False
    try:
        yield acquired
    finally:
        for descriptor in descriptors:
            os.close(descriptor)


def _size(path: Path) -> int:
    info = path.lstat()
    total = info.st_blocks * 512
    if stat.S_ISDIR(info.st_mode):
        with os.scandir(path) as entries:
            for entry in entries:
                total += _size(Path(entry.path))
    return total


def _newest(path: Path, depth: int = 1) -> float:
    info = path.lstat()
    newest = info.st_mtime
    if depth and stat.S_ISDIR(info.st_mode):
        with os.scandir(path) as entries:
            for entry in entries:
                newest = max(newest, _newest(Path(entry.path), depth - 1))
    return newest


def _identity(package: str, name: str, record: dict) -> tuple | None:
    try:
        return (
            package,
            name,
            record["features"],
            record["target"],
            record["profile"],
            record["path"],
            record["compile_kind"],
            record["rustc"],
            record.get("config"),
            tuple(record.get("rustflags") or ()),
            tuple(sorted({str(dep[1]) for dep in record["deps"]})),
        )
    except (KeyError, IndexError, TypeError):
        return None


def _read_unit(directory: Path) -> Unit | None:
    match = FINGERPRINT_DIR.match(directory.name)
    if not match:
        return None
    records = [p for p in directory.glob("*.json") if p.name.startswith(SWEEPABLE_KINDS)]
    if len(records) != 1:
        return None
    record_path = records[0]
    digest_file = record_path.with_suffix("")
    try:
        record = json.loads(record_path.read_text())
        fingerprint = int.from_bytes(bytes.fromhex(digest_file.read_text().strip()), "little")
        references = frozenset(int(dep[3]) for dep in record["deps"])
        invoked = (directory / "invoked.timestamp").stat().st_mtime
        touched = max(
            _newest(directory),
            digest_file.stat().st_atime,
            record_path.stat().st_atime,
        )
    except (OSError, ValueError, KeyError, IndexError, TypeError):
        return None
    key = _identity(match[1], record_path.name, record)
    if key is None:
        return None
    return Unit(directory, match[1], match[2], key, fingerprint, references, invoked, touched)


def plan(
    profile: Path,
    now: float,
    is_held: Callable[[Path], bool],
    tick: Callable[[], None] = lambda: None,
    idle: float = IDLE_SECONDS,
) -> Plan:
    result = Plan(profile)
    units = {}
    for directory in _directories(profile / ".fingerprint"):
        tick()
        unit = _read_unit(directory)
        if unit is None:
            result.kept["unrecognized fingerprint"] += 1
        else:
            units[unit.digest] = unit

    finals = _finals(profile)
    deps = profile / "deps"
    leftovers = []
    with os.scandir(deps) as entries:
        for entry in entries:
            tick()
            match = OUTPUT_NAME.match(entry.name)
            if not match:
                continue
            path = Path(entry.path)
            unit = units.get(match[2])
            info = entry.stat(follow_symlinks=False)
            if unit is None:
                if entry.name.endswith(".rcgu.o"):
                    leftovers.append((path, info))
                continue
            unit.outputs.append(path)
            unit.names.add(match[1].removeprefix("lib").replace("-", "_"))
            unit.names.add(match[1].replace("-", "_"))
            unit.touched = max(unit.touched, info.st_mtime)
            unit.linked |= (info.st_dev, info.st_ino) in finals
            if entry.name.endswith(".rcgu.o") and not is_held(path):
                leftovers.append((path, info))

    # Superseded: a newer sibling of the same identity exists.
    groups: dict[tuple, list[Unit]] = {}
    for unit in units.values():
        groups.setdefault(unit.key, []).append(unit)
    gone: dict[str, Unit] = {}
    for group in groups.values():
        newest = max(unit.invoked for unit in group)
        for unit in group:
            if unit.invoked >= newest:
                continue
            reason = _keep_reason(unit, now, idle, is_held)
            if reason:
                result.kept[reason] += 1
            else:
                gone[unit.digest] = unit

    # Anything a kept unit was built against stays: Cargo may still call it fresh.
    wanted = {
        reference
        for unit in units.values()
        if unit.digest not in gone
        for reference in unit.references
    }
    changed = True
    while changed:
        changed = False
        for digest, unit in list(gone.items()):
            if unit.fingerprint in wanted:
                del gone[digest]
                result.kept["still referenced by a kept unit"] += 1
                wanted |= unit.references
                changed = True

    # A dependency whose every dependent was removed is orphaned, not current.
    kept_refs = {
        ref for unit in units.values() if unit.digest not in gone for ref in unit.references
    }
    removed_refs = {ref for unit in gone.values() for ref in unit.references}
    while True:
        orphans = {
            unit.digest: unit
            for unit in units.values()
            if unit.digest not in gone
            and unit.fingerprint in removed_refs
            and unit.fingerprint not in kept_refs
            and unit.invoked <= now - idle
            and _keep_reason(unit, now, idle, is_held) is None
        }
        if not orphans:
            break
        gone.update(orphans)
        kept_refs = {
            ref for unit in units.values() if unit.digest not in gone for ref in unit.references
        }
        removed_refs |= {ref for unit in orphans.values() for ref in unit.references}

    result.units = list(gone.values())
    removed_digests = set(gone)
    for unit in result.units:
        tick()
        result.bytes += _size(unit.directory)
        for path in unit.outputs:
            result.bytes += _size(path)

    # Remaining codegen-unit leftovers cannot affect freshness: Cargo records no
    # `.rcgu.o` as an output.
    cutoff = now - idle
    for path, info in leftovers:
        if _digest_of(path) in removed_digests or info.st_mtime > cutoff:
            continue
        result.leftovers.append(path)
        result.bytes += info.st_blocks * 512

    _plan_incremental(result, units, gone, now, idle, is_held, tick)
    return result


def _finals(profile: Path) -> set[tuple[int, int]]:
    """Identities of the uplifted binaries and libraries users run.

    Cargo hard-links them out of `deps/`; rustc hard-links its own object files
    into `incremental/`, which are not finals.
    """
    found = set()
    for directory in (profile, profile / "examples"):
        try:
            with os.scandir(directory) as entries:
                for entry in entries:
                    if entry.is_file(follow_symlinks=False):
                        info = entry.stat(follow_symlinks=False)
                        found.add((info.st_dev, info.st_ino))
        except OSError:
            continue
    return found


def _digest_of(path: Path) -> str | None:
    match = OUTPUT_NAME.match(path.name)
    return match[2] if match else None


def _keep_reason(
    unit: Unit, now: float, idle: float, is_held: Callable[[Path], bool]
) -> str | None:
    if unit.linked:
        return "output linked elsewhere"
    if unit.touched > now - idle:
        return "touched within the idle window"
    if is_held(unit.directory) or any(is_held(path) for path in unit.outputs):
        return "held open"
    return None


def _plan_incremental(
    result: Plan,
    units: dict[str, Unit],
    gone: dict[str, Unit],
    now: float,
    idle: float,
    is_held: Callable[[Path], bool],
    tick: Callable[[], None],
) -> None:
    """An incremental directory belongs to the unit compiled just before it settled.

    Its name hashes rustc's own crate id, not Cargo's, so the owner is inferred
    from time. Removal needs every unit that could own it to be superseded.
    """
    for directory in _directories(result.profile / "incremental"):
        tick()
        name = directory.name.rpartition("-")[0].replace("-", "_")
        try:
            settled = _newest(directory)
        except OSError:
            continue
        if settled > now - idle:
            result.kept["incremental touched within the idle window"] += 1
            continue
        owners = [
            unit
            for unit in units.values()
            if name in unit.names and -5 <= settled - unit.invoked <= COMPILE_WINDOW_SECONDS
        ]
        if not owners or any(unit.digest not in gone for unit in owners):
            result.kept["incremental owner unclear or current"] += 1
        elif any(is_held(path) for path in _walk(directory)):
            result.kept["incremental held open"] += 1
        else:
            result.incremental.append(directory)
            result.bytes += _size(directory)


def _walk(path: Path) -> Iterator[Path]:
    yield path
    if path.is_dir() and not path.is_symlink():
        with os.scandir(path) as entries:
            for entry in entries:
                yield from _walk(Path(entry.path))


def apply(result: Plan) -> int:
    """Remove a plan's files, fingerprints first. Returns how many paths went."""
    removed = 0
    for unit in result.units:
        _remove(unit.directory)
        removed += 1
    for unit in result.units:
        for path in unit.outputs:
            _remove(path)
            removed += 1
    for path in (*result.leftovers, *result.incremental):
        _remove(path)
        removed += 1
    result.removed_paths = removed
    return removed


def _remove(path: Path) -> None:
    try:
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        else:
            path.unlink()
    except FileNotFoundError:
        pass


def summary(result: Plan) -> str:
    kept = ", ".join(f"{count} {reason}" for reason, count in sorted(result.kept.items()))
    return (
        f"{len(result.units)} superseded units, {len(result.incremental)} incremental "
        f"directories and {len(result.leftovers)} codegen leftovers"
        + (f"; kept {kept}" if kept else "")
    )
