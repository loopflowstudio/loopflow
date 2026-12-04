#!/usr/bin/env python3

from __future__ import annotations

import argparse
import json
import os
import shlex
import subprocess
import time
import urllib.request
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Literal, NoReturn

APP = "loopflow-website"
PRODUCTION_URL = "https://loopflow.studio"
HEALTH_USER_AGENT = "loopflow-release-health/1"


@dataclass(frozen=True)
class DeployReceipt:
    tag: str
    source_commit: str
    previous_image: str | None
    deployed_image: str | None
    outcome: Literal["deployed", "unchanged"]


def _run(
    cmd: list[str],
    cwd: Path,
    *,
    capture: bool = False,
) -> subprocess.CompletedProcess[str]:
    print(f"$ {shlex.join(cmd)}", flush=True)
    return subprocess.run(
        cmd,
        env=None
        if cmd[0] == "flyctl"
        else {name: value for name, value in os.environ.items() if name != "FLY_API_TOKEN"},
        cwd=cwd,
        check=True,
        capture_output=capture,
        text=True,
    )


def _open_production(path: str):
    request = urllib.request.Request(
        PRODUCTION_URL + path, headers={"User-Agent": HEALTH_USER_AGENT}
    )
    return urllib.request.urlopen(request, timeout=10)


def _healthy(tag: str | None = None) -> bool:
    # A rollback can restore any previous image. A promotion must serve its exact tag.
    try:
        if tag is not None:
            with _open_production("/healthz") as response:
                if response.status != 200 or json.load(response) != {
                    "status": "ok",
                    "release": tag,
                }:
                    return False
        with _open_production("/") as response:
            return response.status == 200
    except (OSError, ValueError):
        return False


def _wait_for_health(tag: str | None = None, attempts: int = 10) -> bool:
    expected = f"release {tag}" if tag is not None else "the restored site"
    for attempt in range(1, attempts + 1):
        if _healthy(tag):
            return True
        print(f"Health check {attempt}/{attempts} is waiting for {expected}", flush=True)
        if attempt < attempts:
            time.sleep(5)
    return False


def _current_image(repo: Path) -> str | None:
    result = _run(
        ["flyctl", "releases", "--json", "--image", "-a", APP],
        repo,
        capture=True,
    )
    releases = json.loads(result.stdout)
    if not isinstance(releases, list) or not releases:
        return None
    image = releases[0].get("ImageRef") if isinstance(releases[0], dict) else None
    return image if isinstance(image, str) and image else None


def _verify_tag(repo: Path, tag: str) -> str:
    result = _run(["git", "tag", "--points-at", "HEAD"], repo, capture=True)
    if tag not in result.stdout.splitlines():
        raise RuntimeError(f"website checkout needs tag {tag} at HEAD")
    return _run(["git", "rev-parse", "HEAD"], repo, capture=True).stdout.strip()


def _rollback(repo: Path, previous_image: str | None, reason: str) -> NoReturn:
    if previous_image is None:
        raise RuntimeError(f"{reason}; no previous image to roll back")

    try:
        _run(
            [
                "flyctl",
                "deploy",
                "--image",
                previous_image,
                "-a",
                APP,
                "--wait-timeout",
                "120",
            ],
            repo / "website",
        )
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"{reason}; rollback command failed") from error

    if not _wait_for_health():
        raise RuntimeError(f"{reason}; rollback did not restore health")

    raise RuntimeError(f"{reason}; restored {previous_image}")


def deploy_website(tag: str, repo: Path) -> DeployReceipt:
    if not os.environ.get("FLY_API_TOKEN"):
        raise RuntimeError("FLY_API_TOKEN is missing")

    source_commit = _verify_tag(repo, tag)
    if _healthy(tag):
        return DeployReceipt(tag, source_commit, None, None, "unchanged")

    _run(
        ["uv", "run", "python", "website/dev.py", "sync-docs", "--source", "docs"],
        repo,
    )
    _run(["uv", "run", "python", "scripts/check_website_screens.py"], repo)
    previous_image = _current_image(repo)

    reason = f"production did not report {tag}"
    try:
        _run(
            [
                "flyctl",
                "deploy",
                "--config",
                "fly.toml",
                "--remote-only",
                "--wait-timeout",
                "120",
                "--build-arg",
                f"LOOPFLOW_RELEASE_TAG={tag}",
            ],
            repo / "website",
        )
    except subprocess.CalledProcessError:
        reason = f"Fly deployment failed for {tag}"

    if _wait_for_health(tag):
        return DeployReceipt(tag, source_commit, previous_image, _current_image(repo), "deployed")

    _rollback(repo, previous_image, reason)


def main() -> None:
    parser = argparse.ArgumentParser(description="Deploy one tagged Loopflow website release")
    parser.add_argument("--tag", required=True)
    parser.add_argument(
        "--repo",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
    )
    args = parser.parse_args()
    receipt = deploy_website(args.tag, args.repo.resolve())
    print(json.dumps(asdict(receipt), sort_keys=True))


if __name__ == "__main__":
    main()
