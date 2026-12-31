"""Check resolver settings and the age of pins introduced on this branch."""

import argparse
import json
import os
import re
import subprocess
import sys
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta
from functools import cache
from pathlib import Path
from urllib.request import Request, urlopen

import tomllib
from check_repo_rules import ACTION_USES, SHA_PIN

MIN_RELEASE_AGE_DAYS = 14
WAIVED: dict[str, str] = {}

UV_PROJECTS = {"uv.lock": "pyproject.toml", "website/uv.lock": "website/pyproject.toml"}
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
GITHUB = "https://api.github.com/repos/"


def _timestamp(value: str) -> datetime:
    stamp = datetime.fromisoformat(value)
    if stamp.tzinfo is None:
        raise ValueError("timestamp needs a time zone")
    return stamp.astimezone(UTC)


def _configs(root: Path, errors: list[str]) -> dict[tuple[str, str], datetime]:
    floor = f"{MIN_RELEASE_AGE_DAYS} days"
    cutoffs = {}
    for lock, path in UV_PROJECTS.items():
        uv = tomllib.loads((root / path).read_text()).get("tool", {}).get("uv", {})
        if uv.get("exclude-newer") != floor:
            errors.append(f'{path}: tool.uv.exclude-newer must be "{floor}"')
        for name, value in uv.get("exclude-newer-package", {}).items():
            try:
                cutoffs[lock, name] = _timestamp(value)
            except (TypeError, ValueError):
                errors.append(
                    f"{path}: tool.uv.exclude-newer-package.{name} needs a fixed timestamp"
                )

    path = ".cargo/config.toml"
    cargo = tomllib.loads((root / path).read_text())
    if cargo.get("registry", {}).get("global-min-publish-age") != floor:
        errors.append(f'{path}: registry.global-min-publish-age must be "{floor}"')
    if cargo.get("resolver", {}).get("incompatible-publish-age", "deny") != "deny":
        errors.append(f'{path}: resolver.incompatible-publish-age must be "deny"')
    if "min-publish-age" in cargo.get("registries", {}).get("crates-io", {}):
        errors.append(f"{path}: remove registries.crates-io.min-publish-age")
    return cutoffs


@dataclass(frozen=True)
class Pin:
    kind: str
    name: str
    version: str
    source: str = ""
    uploads: tuple[str, ...] = field(default=(), compare=False)

    @property
    def id(self) -> str:
        return f"{self.kind}:{self.name}@{self.version}"


def _pins(path: str, content: str) -> Iterator[Pin]:
    if path in UV_PROJECTS:
        for pkg in tomllib.loads(content)["package"]:
            source = pkg["source"]
            if source.keys().isdisjoint({"registry", "url", "git"}):
                continue
            artifacts = list(pkg.get("wheels", []))
            if "sdist" in pkg:
                artifacts.append(pkg["sdist"])
            uploads = tuple(a.get("upload-time", "") for a in artifacts)
            yield Pin(
                path, pkg["name"], pkg["version"], json.dumps(source, sort_keys=True), uploads
            )
    elif path == "Cargo.lock":
        for pkg in tomllib.loads(content)["package"]:
            if "source" in pkg:
                yield Pin("cargo", pkg["name"], pkg["version"], pkg["source"])
    elif path == "swift/Package.resolved":
        for pin in json.loads(content)["pins"]:
            if pin["kind"] == "remoteSourceControl":
                yield Pin("swift", pin["identity"], pin["state"]["revision"], pin["location"])
    else:
        for line in content.splitlines():
            match = ACTION_USES.match(line)
            if match and SHA_PIN.search(match[1]) and not match[1].startswith("./"):
                action, sha = match[1].split("@")
                yield Pin("action", "/".join(action.split("/")[:2]), sha)


def _git(root: Path, *args: str) -> str:
    result = subprocess.run(["git", *args], cwd=root, text=True, capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.strip() or f"git {' '.join(args)} failed")
    return result.stdout


@cache
def _file_pins(root: Path, path: str, blob: str) -> tuple[Pin, ...]:
    return tuple(_pins(path, _git(root, "cat-file", "blob", blob)))


def _snapshot(root: Path, ref: str) -> set[Pin]:
    files = _git(
        root,
        "ls-tree",
        "-r",
        "--format=%(objectname) %(path)",
        ref,
        "--",
        *UV_PROJECTS,
        "Cargo.lock",
        "swift/Package.resolved",
        ".github/workflows",
    )
    pins = set()
    for line in files.splitlines():
        blob, path = line.split(" ", 1)
        if not path.startswith(".github/") or path.endswith((".yml", ".yaml")):
            pins.update(_file_pins(root, path, blob))
    return pins


def _fetch(url: str) -> str:
    request = Request(url)
    if url.startswith(GITHUB) and (token := os.getenv("GH_TOKEN")):
        request.add_unredirected_header("Authorization", f"Bearer {token}")
    with urlopen(request, timeout=15) as response:
        return response.read().decode()


def _published(pin: Pin, fetch: Callable[[str], str]) -> datetime:
    if pin.kind in UV_PROJECTS:
        if not pin.uploads or not all(pin.uploads):
            raise ValueError("missing upload-time")
        return max(map(_timestamp, pin.uploads))

    if pin.kind == "cargo":
        if pin.source != CRATES_IO:
            raise ValueError(f"unsupported Cargo source {pin.source}")
        name = pin.name.lower()
        prefix = {1: "1", 2: "2", 3: f"3/{name[:1]}"}.get(len(name), f"{name[:2]}/{name[2:4]}")
        index = fetch(f"https://index.crates.io/{prefix}/{name}")
        for entry in map(json.loads, index.splitlines()):
            if entry["vers"] == pin.version:
                return _timestamp(entry["pubtime"])
        raise ValueError("version missing from crates.io index")

    repo = pin.name
    if pin.kind == "swift":
        prefix = "https://github.com/"
        if not pin.source.startswith(prefix):
            raise ValueError(f"unsupported Swift source {pin.source}")
        repo = pin.source.removeprefix(prefix).removesuffix(".git")
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repo) or not SHA_PIN.fullmatch("@" + pin.version):
        raise ValueError("expected GitHub owner/repo and full commit SHA")
    commit = json.loads(fetch(f"{GITHUB}{repo}/commits/{pin.version}"))
    return _timestamp(commit["commit"]["committer"]["date"])


def _too_young(pin: Pin, published: datetime, age: timedelta) -> str:
    if pin.kind in UV_PROJECTS:
        limit = (published + timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%SZ")
        waiver = (
            f"waive in {UV_PROJECTS[pin.kind]} [tool.uv]: "
            f'exclude-newer-package = {{ {pin.name} = "{limit}" }}'
        )
    else:
        waiver = f'waive in scripts/check_dependency_age.py WAIVED: "{pin.id}": "<reason>"'
    days = age / timedelta(days=1)
    display_age = (
        f"<{MIN_RELEASE_AGE_DAYS}" if round(days, 1) == MIN_RELEASE_AGE_DAYS else f"{days:.1f}"
    )
    return (
        f"{pin.id} published {published:%Y-%m-%dT%H:%M:%SZ} "
        f"({display_age} days old, minimum {MIN_RELEASE_AGE_DAYS} days)\n"
        f"  {waiver}"
    )


def check(root: Path, base: str, now: datetime, fetch: Callable[[str], str] = _fetch) -> list[str]:
    errors = []
    cutoffs = _configs(root, errors)
    fork = _git(root, "merge-base", "--", "HEAD", base).strip()
    current = _snapshot(root, "HEAD")
    for key in sorted(WAIVED.keys() - {p.id for p in current if p.kind not in UV_PROJECTS}):
        errors.append(f"stale waiver {key}: delete it")

    if errors:
        return errors

    fetch = cache(fetch)
    for pin in sorted(current - _snapshot(root, fork), key=lambda p: p.id):
        if WAIVED.get(pin.id):
            continue
        try:
            published = _published(pin, fetch)
        except (OSError, ValueError, KeyError, TypeError) as exc:
            errors.append(f"could not verify release age for {pin.id}: {exc}")
            continue
        age = now - published
        if age >= timedelta(days=MIN_RELEASE_AGE_DAYS):
            continue
        cutoff = cutoffs.get((pin.kind, pin.name))
        if cutoff is None or published >= cutoff:
            errors.append(_too_young(pin, published, age))
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="origin/main")
    args = parser.parse_args()
    try:
        errors = check(Path(__file__).resolve().parents[1], args.base, datetime.now(UTC))
    except (OSError, ValueError, KeyError, TypeError) as exc:
        errors = [f"dependency age check against {args.base} failed: {exc}"]
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
