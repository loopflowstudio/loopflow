import base64
import hashlib
import json
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit

import pytest
from botocore.exceptions import ClientError
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from scripts import ci_release

RELEASES = ci_release.RELEASES


@pytest.fixture
def release_checkout(tmp_path, monkeypatch):
    monkeypatch.setattr(ci_release, "ROOT", tmp_path)
    key = Ed25519PrivateKey.generate()
    monkeypatch.setenv("SPARKLE_ED_PRIVATE_KEY", base64.b64encode(key.private_bytes_raw()).decode())
    plist = tmp_path / "swift/LoopflowMac/Info.plist"
    plist.parent.mkdir(parents=True)
    plist.write_bytes(
        plistlib.dumps(
            {"SUPublicEDKey": base64.b64encode(key.public_key().public_bytes_raw()).decode()}
        )
    )

    def git(*args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.com", *args],
            cwd=tmp_path,
            text=True,
        ).strip()

    git("init", "-q", "-b", "main")
    git("remote", "add", "origin", ".")
    git("add", ".")
    git("commit", "-qm", "prior stable build")
    git("tag", "v0.16.0")
    git("commit", "--allow-empty", "-qm", "main commit to release")
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    return git


class ReleaseServices:
    def __init__(self, git):
        self.git = git
        self.dev_commit = git("rev-parse", "HEAD")
        self.releases = []
        self.latest = "v0.16.0"
        self.objects = {
            "appcast-stable.xml": b"prior appcast",
            "Loopflow-latest.dmg": b"prior stable dmg",
        }
        self.metadata = {}
        self.assets = {}
        self.notes = []
        self.next_release_id = 1
        self.failure = None
        self.smoked = []

    def interrupt(self, operation):
        if self.failure == operation:
            self.failure = None
            raise RuntimeError(f"lost response from {operation}")

    def upload_file(self, file, bucket, key, *, ExtraArgs):
        assert bucket == "downloads"
        self.objects[key] = Path(file).read_bytes()
        self.metadata[key] = ExtraArgs["Metadata"]
        self.interrupt(key)

    def head_object(self, *, Bucket, Key):
        assert Bucket == "downloads"
        if Key not in self.metadata:
            raise ClientError({"ResponseMetadata": {"HTTPStatusCode": 404}}, "HeadObject")
        return {"Metadata": self.metadata[Key]}

    def put_object(self, *, Bucket, Key, Body, **_):
        assert Bucket == "downloads"
        assert self.exact_release_for_feed(Body)
        self.objects[Key] = Body
        self.interrupt(Key)

    def exact_release_for_feed(self, body):
        return any(
            not release["draft"] and f"/releases/tag/{release['tag_name']}<".encode() in body
            for release in self.releases
        )

    def run(self, *args, input_=None):
        if args[0] == "gh":
            return self.gh(*args[1:], data=json.loads(input_) if input_ else None)
        if args[0] == "curl":
            url = urlsplit(args[-1])
            source = self.objects if url.hostname == "downloads.loopflow.studio" else self.assets
            Path(args[args.index("--output") + 1]).write_bytes(source[url.path.removeprefix("/")])
            return ""
        if args[0] == "docker":
            mount = args[args.index("--mount") + 1]
            proof = Path(mount.split("source=")[1].split(",")[0])
            assert (proof / "install.sh").read_bytes() == self.assets[f"{args[-1]}/install.sh"]
            assert (proof / "lf-x86_64-unknown-linux-gnu.tar.gz").is_file()
            self.smoked.append(args[-1])
            self.interrupt("docker")
            return "installer smoke passed"
        return ci_release_run(*args, input_=input_)

    def gh(self, *args, data):
        if args[:2] == ("release", "upload"):
            tag = args[2]
            release = next(item for item in self.releases if item["tag_name"] == tag)
            assert release["draft"]
            for file in args[4:]:
                path = Path(file)
                name = path.name
                remote = f"{tag}/{name}"
                self.assets[remote] = path.read_bytes()
                release["assets"] = [asset for asset in release["assets"] if asset["name"] != name]
                release["assets"].append(
                    {
                        "name": name,
                        "state": "uploaded",
                        "digest": "sha256:" + hashlib.sha256(self.assets[remote]).hexdigest(),
                        "browser_download_url": f"https://github.test/{remote}",
                    }
                )
                self.interrupt("asset")
            return ""

        path = args[3] if data else args[-1]
        if path == (
            "repos/{owner}/{repo}/actions/workflows/main-packages.yml/runs"
            "?branch=main&status=success&per_page=1"
        ):
            runs = [{"head_sha": self.dev_commit}] if self.dev_commit else []
            return json.dumps({"workflow_runs": runs})
        if path == f"{RELEASES}?per_page=100":
            return json.dumps([self.releases])
        if path == f"{RELEASES}/generate-notes":
            self.notes.append(data)
            return json.dumps({"name": data["tag_name"], "body": "Generated notes"})
        if path == RELEASES:
            release = {**data, "id": self.next_release_id, "assets": [], "published_at": None}
            self.next_release_id += 1
            self.releases.append(release)
            self.interrupt("draft")
            return json.dumps(release)
        if path == f"{RELEASES}/latest":
            return json.dumps({"tag_name": self.latest})
        release = next(
            release
            for release in self.releases
            if path in (f"{RELEASES}/{release['id']}", f"{RELEASES}/tags/{release['tag_name']}")
        )
        if args[:3] == ("api", "--method", "DELETE"):
            assert release["draft"]
            self.releases.remove(release)
            for asset in release["assets"]:
                del self.assets[f"{release['tag_name']}/{asset['name']}"]
            return ""
        if data:
            assert len(release["assets"]) == 7
            self.interrupt("before public")
            release.update(data)
            release["published_at"] = f"2026-12-03T00:00:{release['id']:02}Z"
            self.git("tag", release["tag_name"], release["target_commitish"])
            if data["make_latest"] == "true":
                self.latest = release["tag_name"]
            self.interrupt("public")
        return json.dumps(release)


ci_release_run = ci_release._run


@pytest.fixture
def publisher(tmp_path, release_checkout, monkeypatch):
    services = ReleaseServices(release_checkout)
    monkeypatch.setattr(ci_release, "_run", services.run)
    monkeypatch.setattr(ci_release, "_r2_client", lambda: services)
    source = Path(__file__).resolve().parents[2] / "scripts/release_install_smoke.py"
    (tmp_path / "scripts").mkdir()
    shutil.copyfile(source, tmp_path / "scripts" / source.name)
    artifacts = tmp_path / "artifacts"
    artifacts.mkdir()
    for name in ci_release.ARTIFACTS:
        (artifacts / name).write_text(f"artifact {name}")
    return services, artifacts


def _publish(plan, directory):
    ci_release.stage_release(plan, directory)
    ci_release.publish_release(plan, directory)
    ci_release.verify_release(plan, directory)


@pytest.mark.parametrize(
    ("candidate", "promote"),
    [
        ("", ""),
        ("0.17.0", "v0.17.0-rc.1"),
        ("0.17.0-rc.1", ""),
        ("0.017.0", ""),
        ("0.1000.0", ""),
        ("0.17.1000", ""),
        ("0.17.0\n", ""),
        ("", "v0.17.0"),
        ("", "0.17.0-rc.0"),
        ("", "v0.17.0-rc.999"),
    ],
)
def test_planner_refuses_ambiguous_or_invalid_inputs(candidate, promote):
    with pytest.raises(ValueError, match="expected|exactly one"):
        ci_release.plan_release(candidate, promote)


@pytest.mark.parametrize("named_ref", [False, True], ids=["newest-dev", "named-ref"])
def test_dispatch_cuts_the_selected_commit(publisher, tmp_path, monkeypatch, capsys, named_ref):
    services, _ = publisher
    services.git("commit", "--allow-empty", "-qm", "main advanced before packages finished")
    unbuilt_commit = services.git("rev-parse", "HEAD")
    services.git("commit", "--allow-empty", "-qm", "current main")
    services.git("update-ref", "refs/remotes/origin/main", "HEAD")
    services.git("tag", "v0.17.0-rc.1")
    output = tmp_path / "outputs"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    monkeypatch.setenv("CANDIDATE", "v0.17.0")
    monkeypatch.delenv("PROMOTE", raising=False)
    monkeypatch.setenv("RELEASE_REF", unbuilt_commit[:12] if named_ref else "")
    if named_ref:
        services.dev_commit = None
    monkeypatch.setattr(sys, "argv", ["ci_release.py", "plan"])
    ci_release.main()
    assert output.read_text().splitlines() == [
        "tag=v0.17.0-rc.2",
        f"commit={unbuilt_commit if named_ref else services.dev_commit}",
        "previous_tag=v0.16.0",
    ]
    assert capsys.readouterr().out == output.read_text()


def test_candidate_requires_a_successful_dev_build(publisher):
    services, _ = publisher
    services.dev_commit = None
    with pytest.raises(ValueError, match=r"no successful Packages \(main\) run"):
        ci_release.plan_release("0.17.0", "")


def test_candidate_ref_must_resolve_to_a_commit(release_checkout):
    with pytest.raises(ValueError, match="does not resolve to a commit"):
        ci_release.plan_release("0.17.0", "", "--help")


def test_candidate_ref_must_be_on_main(release_checkout):
    release_checkout("switch", "-qc", "unmerged")
    release_checkout("commit", "--allow-empty", "-qm", "unmerged commit")
    with pytest.raises(ValueError, match="not an ancestor of origin/main"):
        ci_release.plan_release("0.17.0", "", "unmerged")


def test_promotion_ref_is_an_input_error():
    with pytest.raises(ValueError, match="ref can only be used with candidate"):
        ci_release.plan_release("", "v0.17.0-rc.1", "origin/main")


def test_candidates_count_tags_and_refuse_a_version_that_already_shipped(publisher):
    services, _ = publisher
    git = services.git
    git("tag", "v0.17.0-rc.2")
    git("tag", "v0.17.0-rc.999")
    plan = ci_release.plan_release("v0.17.0", "")
    assert plan.tag == "v0.17.0-rc.3"
    assert plan.previous_tag == "v0.17.0-rc.2"
    git("tag", "v0.17.0-rc.998")
    with pytest.raises(ValueError, match="998 candidate numbers"):
        ci_release.plan_release("0.17.0", "")
    git("tag", "v0.17.0")
    with pytest.raises(ValueError, match="already exists"):
        ci_release.plan_release("v0.17.0", "")


def test_promotion_requires_a_published_candidate_on_main(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release("0.17.0", "")
    ci_release.stage_release(candidate, directory)
    with pytest.raises(ValueError, match="does not exist"):
        ci_release.plan_release("", candidate.tag)
    services.git("tag", candidate.tag)
    with pytest.raises(ValueError, match="no published candidate"):
        ci_release.plan_release("", candidate.tag)
    services.git("tag", "-d", candidate.tag)
    ci_release.publish_release(candidate, directory)
    services.git("update-ref", "refs/remotes/origin/main", "v0.16.0")
    with pytest.raises(ValueError, match="not an ancestor of origin/main"):
        ci_release.plan_release("", candidate.tag)


def test_candidate_then_promotion_advance_the_correct_streams(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release("v0.17.0", "")
    _publish(candidate, directory)

    assert candidate.tag == "v0.17.0-rc.1"
    assert services.latest == "v0.16.0"
    assert services.objects["appcast-stable.xml"] == b"prior appcast"
    assert services.objects["Loopflow-latest.dmg"] == b"prior stable dmg"
    assert b"<sparkle:version>17000001</sparkle:version>" in services.objects["appcast-preview.xml"]

    services.git("commit", "--allow-empty", "-qm", "main moved")
    services.git("update-ref", "refs/remotes/origin/main", "HEAD")
    final = ci_release.plan_release("", candidate.tag.removeprefix("v"))
    assert final.commit == candidate.commit != services.git("rev-parse", "HEAD")
    (directory / "Loopflow.dmg").write_bytes(b"newly built final DMG")
    _publish(final, directory)

    assert services.git("rev-parse", final.tag) == services.git("rev-parse", candidate.tag)
    assert services.latest == "v0.17.0"
    assert services.objects["Loopflow-latest.dmg"] == b"newly built final DMG"
    for stream in ("preview", "stable"):
        feed = services.objects[f"appcast-{stream}.xml"]
        assert b"<sparkle:version>17000999</sparkle:version>" in feed
    assert services.notes == [
        {
            "tag_name": plan.tag,
            "target_commitish": candidate.commit,
            "previous_tag_name": "v0.16.0",
        }
        for plan in (candidate, final)
    ]
    assert services.smoked == [candidate.tag, final.tag]


@pytest.mark.parametrize(
    "failure",
    [
        "Loopflow-0.17.0.dmg",
        "draft",
        "asset",
        "public",
        "appcast-preview.xml",
        "appcast-stable.xml",
        "Loopflow-latest.dmg",
        "docker",
    ],
)
def test_failed_publish_resumes_without_replacing_public_assets(publisher, failure):
    services, directory = publisher
    candidate = ci_release.plan_release("0.17.0", "")
    _publish(candidate, directory)
    final = ci_release.plan_release("", candidate.tag)
    previous_preview = services.objects["appcast-preview.xml"]
    services.failure = failure
    with pytest.raises(RuntimeError, match="lost response"):
        _publish(final, directory)

    if failure in {final.dmg_name, "draft", "asset", "public"}:
        assert services.objects["appcast-preview.xml"] == previous_preview
        assert services.objects["Loopflow-latest.dmg"] == b"prior stable dmg"
        assert services.objects["appcast-stable.xml"] == b"prior appcast"
    if failure in {"draft", "asset", "public"}:
        assert final.dmg_name not in services.objects
    if failure in {"draft", "asset"}:
        assert services.latest == "v0.16.0"
    else:
        assert services.latest == final.tag
    _publish(final, directory)

    assert services.latest == final.tag
    assert services.objects["Loopflow-latest.dmg"] == (directory / "Loopflow.dmg").read_bytes()
    assert len(services.notes) == 2
    assert len(services.releases) == 2
    assert len([name for name in services.assets if name.startswith(f"{final.tag}/")]) == 7


@pytest.mark.parametrize("promote", [False, True], ids=["candidate", "promotion"])
def test_fresh_dispatch_replaces_a_failed_draft(publisher, promote):
    services, directory = publisher
    candidate = ci_release.plan_release("0.17.0", "")
    if promote:
        _publish(candidate, directory)
    inputs = ("", candidate.tag) if promote else ("0.17.0", "")
    failed = ci_release.plan_release(*inputs)
    services.failure = "before public"
    with pytest.raises(RuntimeError, match="lost response from before public"):
        _publish(failed, directory)

    draft = services.releases[-1]
    assert draft["draft"]
    assert failed.dmg_name not in services.objects
    assert services.git("tag", "--list", failed.tag) == ""

    services.git("commit", "--allow-empty", "-qm", "fix the failed release")
    services.git("update-ref", "refs/remotes/origin/main", "HEAD")
    services.dev_commit = services.git("rev-parse", "HEAD")
    (directory / "Loopflow.dmg").write_bytes(b"newly signed DMG")
    retry = ci_release.plan_release(*inputs)
    assert retry.tag == failed.tag
    assert retry.commit == (candidate.commit if promote else services.git("rev-parse", "HEAD"))
    _publish(retry, directory)

    release = services.releases[-1]
    assert release["id"] != draft["id"]
    assert not release["draft"]
    assert len(services.releases) == (2 if promote else 1)
    assert services.git("rev-parse", retry.tag) == retry.commit
    assert services.assets[f"{retry.tag}/Loopflow.dmg"] == b"newly signed DMG"
    assert services.objects[retry.dmg_name] == b"newly signed DMG"
    assert retry.tag.encode() in services.objects["appcast-preview.xml"]


def test_public_release_rejects_changed_artifacts_on_retry(publisher):
    services, directory = publisher
    plan = ci_release.plan_release("0.17.0", "")
    services.failure = "public"
    with pytest.raises(RuntimeError, match="lost response from public"):
        _publish(plan, directory)

    original_dmg = services.assets[f"{plan.tag}/Loopflow.dmg"]
    (directory / "Loopflow.dmg").write_bytes(b"newly signed DMG")
    with pytest.raises(RuntimeError, match="assets differ"):
        _publish(plan, directory)

    assert services.assets[f"{plan.tag}/Loopflow.dmg"] == original_dmg
    assert plan.dmg_name not in services.objects
    assert "appcast-preview.xml" not in services.objects


def test_public_release_rejects_conflicting_versioned_dmg(publisher):
    services, directory = publisher
    plan = ci_release.plan_release("0.17.0", "")
    _publish(plan, directory)
    services.objects[plan.dmg_name] = b"different DMG"
    services.metadata[plan.dmg_name] = {"sha256": hashlib.sha256(b"different DMG").hexdigest()}
    with pytest.raises(RuntimeError, match="immutable DMG.*different bytes"):
        _publish(plan, directory)
    assert services.objects[plan.dmg_name] == b"different DMG"


def test_old_retry_can_finish_stable_without_resetting_preview(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release("0.17.0", "")
    _publish(candidate, directory)
    final = ci_release.plan_release("", candidate.tag)
    services.failure = "public"
    with pytest.raises(RuntimeError, match="lost response"):
        _publish(final, directory)

    newer = ci_release.plan_release("0.18.0", "")
    _publish(newer, directory)
    preview = services.objects["appcast-preview.xml"]
    _publish(final, directory)

    assert services.objects["appcast-preview.xml"] == preview
    assert final.tag.encode() in services.objects["appcast-stable.xml"]


def test_mismatched_assets_never_publish_a_draft(publisher):
    services, directory = publisher
    plan = ci_release.plan_release("0.17.0", "")
    ci_release.stage_release(plan, directory)
    (directory / "install.sh").write_text("different installer")
    with pytest.raises(RuntimeError, match="assets differ"):
        ci_release.publish_release(plan, directory)
    assert services.releases[0]["draft"]


def test_public_read_back_rejects_an_appcast_with_the_wrong_signature(publisher):
    services, directory = publisher
    plan = ci_release.plan_release("0.17.0", "")
    _publish(plan, directory)
    feed = "appcast-preview.xml"
    previous = services.objects[feed]
    head, tail = previous.split(b'sparkle:edSignature="', maxsplit=1)
    _, rest = tail.split(b'"', maxsplit=1)
    services.objects[feed] = (
        head + b'sparkle:edSignature="' + base64.b64encode(bytes(64)) + b'"' + rest
    )
    with pytest.raises(InvalidSignature):
        ci_release.verify_release(plan, directory)
