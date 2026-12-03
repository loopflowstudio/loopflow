"""Read and stamp app versions and source revisions."""

from __future__ import annotations

import argparse
import os
import plistlib
import re
import subprocess
from pathlib import Path

# The installed app's identity. Source and every other build carry
# `com.loopflow.mac.dev`, so Launch Services never mistakes one for it.
RELEASE_BUNDLE_ID = "com.loopflow.mac"
VERSION = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})(?:-rc\.([1-9][0-9]{0,2}))?"
)


def read_release_version(repo_root: Path) -> str:
    """Use the release stamp or the checkout's nearest version tag."""
    tag = os.environ.get("LOOPFLOW_RELEASE_TAG") or os.environ.get("RELEASE_TAG")
    if tag:
        return tag.removeprefix("refs/tags/").removeprefix("v")

    result = subprocess.run(
        ["git", "describe", "--tags", "--abbrev=0", "--match", "v[0-9]*"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        check=False,
    )
    version = result.stdout.strip().removeprefix("v")
    return version if result.returncode == 0 and VERSION.fullmatch(version) else "0.0.0"


def bundle_version(version: str) -> str:
    match = VERSION.fullmatch(version)
    if match is None or match[4] == "999":
        raise ValueError(f"expected X.Y.Z or X.Y.Z-rc.N (1–998), got {version!r}")
    major, minor, patch = map(int, match.groups()[:3])
    stage = int(match[4]) if match[4] else 999
    return str(((major * 1000 + minor) * 1000 + patch) * 1000 + stage)


def read_source_revision(repo_root: Path) -> str:
    """The checkout's HEAD, else GITHUB_SHA, else `unknown`.

    HEAD comes first: a `workflow_run` build checks out the commit it packages,
    while its GITHUB_SHA names main's newest commit.
    """
    result = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=repo_root, capture_output=True, text=True, check=False
    )
    if result.returncode == 0:
        return result.stdout.strip()
    return os.environ.get("GITHUB_SHA") or "unknown"


def read_build_revision(repo_root: Path) -> str:
    revision = read_source_revision(repo_root)
    status = subprocess.run(
        ["git", "status", "--porcelain"], cwd=repo_root, capture_output=True, text=True, check=False
    )
    return f"{revision}-dirty" if status.returncode != 0 or status.stdout.strip() else revision


def stamp_bundle_version(info_plist: Path, version: str, revision: str) -> None:
    """Desktop names its version and source revision in every launch and diagnostic."""
    data = plistlib.loads(info_plist.read_bytes())
    data["CFBundleShortVersionString"] = version
    data["CFBundleVersion"] = bundle_version(version)
    data["LoopflowSourceRevision"] = revision
    info_plist.write_bytes(plistlib.dumps(data))


def stamp_release_bundle_id(info_plist: Path) -> None:
    """Make a packaged release the installed app `lf open` and Spotlight reach."""
    data = plistlib.loads(info_plist.read_bytes())
    data["CFBundleIdentifier"] = RELEASE_BUNDLE_ID
    info_plist.write_bytes(plistlib.dumps(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("info_plist", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    stamp_bundle_version(args.info_plist, read_release_version(root), read_build_revision(root))
