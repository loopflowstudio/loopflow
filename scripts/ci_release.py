"""Plan and publish a Loopflow release from GitHub Actions."""

from __future__ import annotations

import argparse
import base64
import email.utils
import hashlib
import json
import os
import plistlib
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

import boto3
from bundle_version import bundle_version
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

ROOT = Path(__file__).resolve().parents[1]
VERSION = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})(?:-rc\.([1-9][0-9]{0,2}))?"
)
ARTIFACTS = (
    "lf-aarch64-apple-darwin.tar.gz",
    "lf-x86_64-apple-darwin.tar.gz",
    "lf-x86_64-unknown-linux-gnu.tar.gz",
    "lf-aarch64-unknown-linux-gnu.tar.gz",
    "Loopflow.dmg",
    "install.sh",
)
CHECKSUMS = "SHA256SUMS"
DOWNLOADS_URL = "https://downloads.loopflow.studio"
SPARKLE_NAMESPACE = "http://www.andymatuschak.org/xml-namespaces/sparkle"
RELEASES = "repos/{owner}/{repo}/releases"
MAIN_PACKAGE_RUNS = "repos/{owner}/{repo}/actions/workflows/main-packages.yml/runs"


@dataclass(frozen=True)
class ReleasePlan:
    tag: str
    commit: str
    previous_tag: str = ""

    @property
    def version(self) -> str:
        return self.tag.removeprefix("v")

    @property
    def prerelease(self) -> bool:
        return "-rc." in self.tag


def _run(*command: str, input_: str | None = None) -> str:
    result = subprocess.run(
        command, cwd=ROOT, check=False, input=input_, capture_output=True, text=True
    )
    if result.returncode:
        raise RuntimeError(f"{' '.join(command[:2])} failed: {result.stderr.strip()}")
    return result.stdout.strip()


def _git(*args: str) -> str:
    return _run("git", *args)


def _api(path: str, *, method: str = "GET", data: dict | None = None):
    if data is None:
        return json.loads(_run("gh", "api", path))
    return json.loads(
        _run("gh", "api", "--method", method, path, "--input", "-", input_=json.dumps(data))
    )


def _releases() -> list[dict]:
    pages = json.loads(_run("gh", "api", "--paginate", "--slurp", f"{RELEASES}?per_page=100"))
    return [release for page in pages for release in page]


def _resolve_cut_commit(ref: str) -> str:
    if ref:
        try:
            return _git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}")
        except RuntimeError as error:
            raise ValueError(f"ref {ref!r} does not resolve to a commit") from error
    # Match main_run in the dev installer: newest successful package run on main.
    runs = _api(f"{MAIN_PACKAGE_RUNS}?branch=main&status=success&per_page=1")["workflow_runs"]
    if not runs:
        raise ValueError("no successful Packages (main) run yet")
    return runs[0]["head_sha"]


def _version_key(version: str) -> tuple[int, int, int, int] | None:
    match = VERSION.fullmatch(version)
    if match is None or match[4] == "999":
        return None
    return int(match[1]), int(match[2]), int(match[3]), int(match[4] or "999")


def _check_new_final(tag: str, releases: list[dict]) -> None:
    key = _version_key(tag.removeprefix("v"))
    if key is None:
        raise ValueError(f"invalid final tag {tag}")
    newest = max(
        (
            (version, release["tag_name"])
            for release in releases
            if not release["draft"]
            and not release["prerelease"]
            and (version := _version_key(release["tag_name"].removeprefix("v"))) is not None
        ),
        default=None,
    )
    if newest is not None and key <= newest[0]:
        raise ValueError(f"{tag} must be newer than the published final {newest[1]}")


def _read_release_notes(tag: str) -> str:
    version = tag.removeprefix("v")
    match = VERSION.fullmatch(version)
    if not tag.startswith("v") or match is None or match[4] is not None:
        raise ValueError(f"invalid final tag {tag}")
    path = f"release/{tag}/NOTES.md"
    # The workflow checks out the dispatch commit, distinct from the build commit.
    result = subprocess.run(
        ["git", "cat-file", "blob", f"HEAD:{path}"], cwd=ROOT, capture_output=True, check=False
    )
    body = result.stdout.decode("utf-8")
    if result.returncode or not body.strip():
        problem = "missing" if result.returncode else "empty"
        raise ValueError(f"{problem} {path} on main; run `lf release-notes {version}` and land it")
    return body


def plan_release(
    candidate: str = "", promote: str = "", *, final: str = "", ref: str = ""
) -> ReleasePlan:
    if sum(bool(value) for value in (candidate, promote, final)) != 1:
        raise ValueError("pass exactly one of candidate=X.Y.Z, promote=vX.Y.Z-rc.N, or final=X.Y.Z")
    if promote and ref:
        raise ValueError("ref can be used with candidate or final, but not with promote")
    version = (candidate or promote or final).removeprefix("v")
    key = _version_key(version)
    if key is None or ("-rc." in version) != bool(promote):
        raise ValueError("expected candidate=X.Y.Z, promote=vX.Y.Z-rc.N (1–998), or final=X.Y.Z")
    final_tag = f"v{version.partition('-rc.')[0]}"
    tags = {
        tag: parsed
        for tag in _git("tag", "--list", "v[0-9]*").splitlines()
        if (parsed := _version_key(tag[1:])) is not None
    }
    if final_tag in tags:
        raise ValueError(f"{final_tag} already exists")

    tag = final_tag
    if candidate:
        number = max((value[3] for value in tags.values() if value[:3] == key[:3]), default=0) + 1
        if number == 999:
            raise ValueError(f"{final_tag} has used all 998 candidate numbers")
        tag = f"{final_tag}-rc.{number}"

    if promote:
        candidate_tag = f"v{version}"
        if candidate_tag not in tags:
            raise ValueError(f"candidate {candidate_tag} does not exist")
        releases = _releases()
        if not any(
            release["tag_name"] == candidate_tag and release["prerelease"] and not release["draft"]
            for release in releases
        ):
            raise ValueError(f"{candidate_tag} has no published candidate release")
        commit = _git("rev-parse", f"refs/tags/{candidate_tag}^{{commit}}")
    else:
        commit = _resolve_cut_commit(ref)

    if subprocess.run(
        ["git", "merge-base", "--is-ancestor", commit, "origin/main"], cwd=ROOT, check=False
    ).returncode:
        raise ValueError(f"{commit} is not an ancestor of origin/main")
    if not candidate:
        _check_new_final(final_tag, releases if promote else _releases())
        _read_release_notes(final_tag)
    # The next candidate follows every existing tag on its version line. Finals skip candidates.
    reachable = _git("tag", "--merged", commit).splitlines()
    previous = max(
        (
            tag
            for tag in reachable
            if tag in tags and tags[tag][:3] <= key[:3] and (candidate or "-rc." not in tag)
        ),
        key=tags.__getitem__,
        default="",
    )
    return ReleasePlan(tag, commit, previous)


def _sha256(path: Path) -> str:
    with path.open("rb") as file:
        digest = hashlib.sha256()
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
        return digest.hexdigest()


def _write_checksums(directory: Path) -> dict[str, str]:
    hashes = {name: _sha256(directory / name) for name in ARTIFACTS}
    manifest = directory / CHECKSUMS
    manifest.write_text("".join(f"{digest}  {name}\n" for name, digest in hashes.items()))
    hashes[CHECKSUMS] = _sha256(manifest)
    return {name: f"sha256:{digest}" for name, digest in hashes.items()}


def _asset_digests(release: dict) -> dict[str, str | None]:
    return {
        asset["name"]: asset["digest"] if asset["state"] == "uploaded" else None
        for asset in release["assets"]
    }


def _check_asset_digests(release: dict, expected: dict[str, str]) -> None:
    if _asset_digests(release) != expected:
        raise RuntimeError("GitHub release assets differ from the assembled release")


def _tag_commit(tag: str) -> str | None:
    ref = f"refs/tags/{tag}"
    output = _git("ls-remote", "origin", ref, f"{ref}^{{}}")
    refs = {name: sha for sha, name in (line.split() for line in output.splitlines())}
    return refs.get(f"{ref}^{{}}", refs.get(ref))


def _check_identity(plan: ReleasePlan, release: dict | None) -> None:
    commit = _tag_commit(plan.tag)
    if commit is not None and commit != plan.commit:
        raise RuntimeError(f"{plan.tag} points to {commit}, expected {plan.commit}")
    if release is None or release["draft"]:
        return
    if release["prerelease"] != plan.prerelease:
        raise RuntimeError(f"{plan.tag} has an unexpected prerelease flag")
    if commit is None:
        raise RuntimeError(f"{plan.tag} is public but its Git tag is missing")


def _draft_matches_plan(release: dict, plan: ReleasePlan, body: str | None) -> bool:
    return (
        release["target_commitish"] == plan.commit
        and release["prerelease"] == plan.prerelease
        and (body is None or (release["name"] == plan.tag and release["body"] == body))
    )


def _r2_client():
    return boto3.client(
        "s3",
        endpoint_url=f"https://{os.environ['R2_ACCOUNT_ID'].strip()}.r2.cloudflarestorage.com",
        aws_access_key_id=os.environ["R2_ACCESS_KEY_ID"].strip(),
        aws_secret_access_key=os.environ["R2_SECRET_ACCESS_KEY"].strip(),
        region_name="auto",
    )


def _create_draft(plan: ReleasePlan, body: str | None) -> dict:
    target = {"tag_name": plan.tag, "target_commitish": plan.commit}
    name = plan.tag
    if body is None:
        notes_input = dict(target)
        if plan.previous_tag:
            notes_input["previous_tag_name"] = plan.previous_tag
        notes = _api(f"{RELEASES}/generate-notes", method="POST", data=notes_input)
        name, body = notes["name"], notes["body"]
    return _api(
        RELEASES,
        method="POST",
        data={
            **target,
            "name": name,
            "body": body,
            "draft": True,
            "prerelease": plan.prerelease,
            "make_latest": "false",
        },
    )


def stage_release(plan: ReleasePlan, directory: Path) -> None:
    expected = _write_checksums(directory)
    # The list includes drafts, which may not have a Git tag yet.
    release = next((release for release in _releases() if release["tag_name"] == plan.tag), None)
    _check_identity(plan, release)
    if release and not release["draft"]:
        _check_asset_digests(release, expected)
        return

    body = None if plan.prerelease else _read_release_notes(plan.tag)
    retained = _asset_digests(release) if release else {}
    # An interrupted upload may have any subset of the planned assets.
    if release and (
        not _draft_matches_plan(release, plan, body) or not retained.items() <= expected.items()
    ):
        print(f"Replacing stale draft for {plan.tag}", flush=True)
        _run("gh", "api", "--method", "DELETE", f"{RELEASES}/{release['id']}")
        release = None
        retained = {}

    if release is None:
        release = _create_draft(plan, body)
    missing = [str(directory / name) for name in expected if name not in retained]
    if missing:
        _run("gh", "release", "upload", plan.tag, "--clobber", *missing)
    _check_asset_digests(_api(f"{RELEASES}/{release['id']}"), expected)


def _dmg_url(release: dict) -> str:
    return next(
        asset["browser_download_url"]
        for asset in release["assets"]
        if asset["name"] == "Loopflow.dmg"
    )


def _appcast(
    plan: ReleasePlan, stream: str, dmg: Path, dmg_url: str, signature: bytes, published: str
) -> str:
    version = plan.version
    return f"""<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="{SPARKLE_NAMESPACE}">
<channel>
<title>Loopflow {stream}</title>
<item>
<title>Loopflow {version}</title>
<pubDate>{published}</pubDate>
<sparkle:version>{bundle_version(version)}</sparkle:version>
<sparkle:shortVersionString>{version}</sparkle:shortVersionString>
<sparkle:minimumSystemVersion>26.0</sparkle:minimumSystemVersion>
<sparkle:releaseNotesLink>https://github.com/loopflowstudio/loopflow/releases/tag/{plan.tag}</sparkle:releaseNotesLink>
<enclosure url="{dmg_url}" length="{dmg.stat().st_size}"
  type="application/octet-stream" sparkle:edSignature="{base64.b64encode(signature).decode()}"/>
</item>
</channel>
</rss>
"""


def _public_key(plan: ReleasePlan) -> Ed25519PublicKey:
    info = plistlib.loads(_git("show", f"{plan.commit}:swift/LoopflowMac/Info.plist").encode())
    return Ed25519PublicKey.from_public_bytes(base64.b64decode(info["SUPublicEDKey"]))


def _streams(plan: ReleasePlan) -> list[str]:
    # A late retry can finish stable while preview has already moved to a new candidate.
    public = [release for release in _releases() if not release["draft"]]
    preview = max(public, key=lambda release: release["published_at"])
    streams = ["preview"] if preview["tag_name"] == plan.tag else []
    if not plan.prerelease and _api(f"{RELEASES}/latest")["tag_name"] == plan.tag:
        streams.append("stable")
    return streams


def publish_release(plan: ReleasePlan, directory: Path) -> None:
    releases = _releases()
    release = next((release for release in releases if release["tag_name"] == plan.tag), None)
    if release is None:
        raise RuntimeError(f"no staged release for {plan.tag}")
    _check_identity(plan, release)
    if release["draft"]:
        body = None if plan.prerelease else _read_release_notes(plan.tag)
        if not _draft_matches_plan(release, plan, body):
            raise RuntimeError(f"the draft for {plan.tag} does not match the release plan")
    _check_asset_digests(release, _write_checksums(directory))
    dmg = directory / "Loopflow.dmg"
    key = base64.b64decode(os.environ["SPARKLE_ED_PRIVATE_KEY"].strip(), validate=True)
    dmg_bytes = dmg.read_bytes()
    signature = Ed25519PrivateKey.from_private_bytes(key[:32]).sign(dmg_bytes)
    _public_key(plan).verify(signature, dmg_bytes)
    del dmg_bytes

    if release["draft"]:
        if not plan.prerelease:
            _check_new_final(plan.tag, releases)
        release = _api(
            f"{RELEASES}/{release['id']}",
            method="PATCH",
            data={"draft": False, "make_latest": "false" if plan.prerelease else "true"},
        )
        streams = ["preview"] if plan.prerelease else ["preview", "stable"]
    else:
        streams = _streams(plan)
    published = email.utils.format_datetime(
        datetime.fromisoformat(release["published_at"].replace("Z", "+00:00")), True
    )
    dmg_url = _dmg_url(release)
    r2 = _r2_client()
    for stream in streams:
        r2.put_object(
            Bucket="downloads",
            Key=f"appcast-{stream}.xml",
            Body=_appcast(plan, stream, dmg, dmg_url, signature, published).encode(),
            ContentType="application/rss+xml",
            CacheControl="public, max-age=60",
        )


def _download(url: str, destination: Path) -> None:
    _run("curl", "-fsSL", "--retry", "4", "--max-time", "120", "--output", str(destination), url)


def _verify_appcast(plan: ReleasePlan, feed: Path, dmg: Path, dmg_url: str) -> None:
    sparkle = f"{{{SPARKLE_NAMESPACE}}}"
    item = ET.parse(feed).find("channel/item")
    if item is None:
        raise RuntimeError(f"missing release in {feed.name}")
    enclosure = item.find("enclosure")
    if (
        enclosure is None
        or enclosure.get("url") != dmg_url
        or enclosure.get("length") != str(dmg.stat().st_size)
        or item.findtext(f"{sparkle}version") != bundle_version(plan.version)
        or item.findtext(f"{sparkle}shortVersionString") != plan.version
    ):
        raise RuntimeError(f"{feed.name} does not advertise {plan.tag}")
    signature = base64.b64decode(enclosure.attrib[f"{sparkle}edSignature"], validate=True)
    _public_key(plan).verify(signature, dmg.read_bytes())


def _verify_public_installer(public: Path, tag: str) -> None:
    # Verification is finished. Move the two downloads into the read-only smoke mount.
    proof = public / "installer-smoke"
    proof.mkdir()
    for name in ("install.sh", "lf-x86_64-unknown-linux-gnu.tar.gz"):
        (public / name).rename(proof / name)
    shutil.copy(ROOT / "scripts/release_install_smoke.py", proof)
    command = """set -eu
apt-get update
apt-get install -y --no-install-recommends ca-certificates curl python3
sh /proof/install.sh --version "$1" --cli-only
python3 /proof/release_install_smoke.py "$1"
"""
    output = _run(
        "docker",
        "run",
        "--rm",
        "--platform",
        "linux/amd64",
        "--mount",
        f"type=bind,source={proof},target=/proof,readonly",
        "ubuntu:24.04",
        "timeout",
        "900",
        "sh",
        "-ec",
        command,
        "installer-smoke",
        tag,
    )
    print(output, flush=True)


def verify_release(plan: ReleasePlan, directory: Path) -> None:
    release = _api(f"{RELEASES}/tags/{plan.tag}")
    if release["draft"]:
        raise RuntimeError(f"{plan.tag} is still a draft")
    _check_identity(plan, release)
    expected = _write_checksums(directory)
    _check_asset_digests(release, expected)
    with tempfile.TemporaryDirectory() as temp:
        public = Path(temp)
        for asset in release["assets"]:
            path = public / asset["name"]
            _download(asset["browser_download_url"], path)
            if f"sha256:{_sha256(path)}" != expected[path.name]:
                raise RuntimeError(f"public GitHub asset {path.name} differs from the release")

        # Read mutable objects through a fresh cache key for each attempt.
        readback = (
            f"run={os.environ.get('GITHUB_RUN_ID', '')}-{os.environ.get('GITHUB_RUN_ATTEMPT', '')}"
        )
        streams = _streams(plan)
        dmg_url = _dmg_url(release)
        for stream in streams:
            feed = public / f"appcast-{stream}.xml"
            _download(f"{DOWNLOADS_URL}/{feed.name}?{readback}", feed)
            _verify_appcast(plan, feed, public / "Loopflow.dmg", dmg_url)

        _verify_public_installer(public, plan.tag)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="operation", required=True)
    subcommands.add_parser("plan")
    operations = {"stage": stage_release, "publish": publish_release, "verify": verify_release}
    for name in operations:
        command = subcommands.add_parser(name)
        command.add_argument("--tag", required=True)
        command.add_argument("--commit", required=True)
        command.add_argument("--previous-tag", default="")
        command.add_argument("--artifacts", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.operation == "plan":
            plan = plan_release(
                candidate=os.environ.get("CANDIDATE", ""),
                promote=os.environ.get("PROMOTE", ""),
                final=os.environ.get("FINAL", ""),
                ref=os.environ.get("RELEASE_REF", ""),
            )
            outputs = {"tag": plan.tag, "commit": plan.commit, "previous_tag": plan.previous_tag}
            lines = "".join(f"{key}={value}\n" for key, value in outputs.items())
            if output := os.environ.get("GITHUB_OUTPUT"):
                with Path(output).open("a") as file:
                    file.write(lines)
            print(lines, end="")
            print(f"::notice::{plan.tag} from {plan.commit}")
        else:
            plan = ReleasePlan(args.tag, args.commit, args.previous_tag)
            operations[args.operation](plan, args.artifacts.resolve())
    except (RuntimeError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
