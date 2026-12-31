import base64
import hashlib
import json
import plistlib
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from urllib.parse import urlsplit

import pytest
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from scripts import ci_release

RELEASES = ci_release.RELEASES
RELEASE_NOTES = "\n# v0.17.0\r\n\r\nNew in Loopflow — résumé search.\r\n\r\n"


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
        self.objects = {"appcast-stable.xml": b"prior appcast"}
        self.assets = {}
        self.notes = []
        self.next_release_id = 1
        self.failure = None
        self.smoked = []

    def interrupt(self, operation):
        if self.failure == operation:
            self.failure = None
            raise RuntimeError(f"lost response from {operation}")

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
            if url.hostname == "downloads.loopflow.studio":
                data = self.objects[url.path.removeprefix("/")]
            else:
                assert url.hostname == "github.com"
                prefix = "/loopflowstudio/loopflow/releases/download/"
                assert url.path.startswith(prefix)
                data = self.assets[url.path.removeprefix(prefix)]
            Path(args[args.index("--output") + 1]).write_bytes(data)
            return ""
        if args[0] == "docker":
            mount = args[args.index("--mount") + 1]
            proof = Path(mount.split("source=")[1].split(",")[0])
            tag = args[-1]
            downloads = {"install.sh", "lf-x86_64-unknown-linux-gnu.tar.gz"}
            mounted = {path.name for path in proof.iterdir()}
            assert mounted == downloads | {"release_install_smoke.py"}
            for name in downloads:
                assert (proof / name).read_bytes() == self.assets[f"{tag}/{name}"]
            self.smoked.append(tag)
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
                        "browser_download_url": (
                            f"https://github.com/loopflowstudio/loopflow/releases/download/{remote}"
                        ),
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


def _land_notes(git, tag="v0.17.0", body=RELEASE_NOTES):
    path = Path("release") / tag / "NOTES.md"
    (ci_release.ROOT / path).parent.mkdir(parents=True, exist_ok=True)
    (ci_release.ROOT / path).write_bytes(body.encode())
    git("add", str(path))
    git("commit", "-qm", f"land notes for {tag}")
    git("update-ref", "refs/remotes/origin/main", "HEAD")


def _assert_feed(services, stream, tag, build):
    item = ET.fromstring(services.objects[f"appcast-{stream}.xml"]).find("channel/item")
    enclosure = item.find("enclosure")
    assert enclosure.attrib["url"] == (
        f"https://github.com/loopflowstudio/loopflow/releases/download/{tag}/Loopflow.dmg"
    )
    assert enclosure.attrib["length"] == str(len(services.assets[f"{tag}/Loopflow.dmg"]))
    assert item.findtext(f"{{{ci_release.SPARKLE_NAMESPACE}}}version") == build


@pytest.mark.parametrize(
    ("candidate", "promote", "final"),
    [
        ("", "", ""),
        ("0.17.0", "v0.17.0-rc.1", ""),
        ("0.17.0", "", "0.17.0"),
        ("", "v0.17.0-rc.1", "0.17.0"),
        ("0.17.0-rc.1", "", ""),
        ("0.017.0", "", ""),
        ("0.1000.0", "", ""),
        ("0.17.1000", "", ""),
        ("0.17.0\n", "", ""),
        ("", "v0.17.0", ""),
        ("", "0.17.0-rc.0", ""),
        ("", "v0.17.0-rc.999", ""),
        ("", "", "0.17.0-rc.1"),
    ],
)
def test_planner_refuses_ambiguous_or_invalid_inputs(candidate, promote, final):
    with pytest.raises(ValueError, match="expected|exactly one"):
        ci_release.plan_release(candidate=candidate, promote=promote, final=final)


@pytest.mark.parametrize(
    ("operation", "tag"), [("CANDIDATE", "v0.17.0-rc.2"), ("FINAL", "v0.17.0")]
)
@pytest.mark.parametrize("named_ref", [False, True], ids=["newest-dev", "named-ref"])
def test_dispatch_cuts_the_selected_commit(
    publisher, tmp_path, monkeypatch, capsys, named_ref, operation, tag
):
    services, _ = publisher
    services.git("commit", "--allow-empty", "-qm", "main advanced before packages finished")
    unbuilt_commit = services.git("rev-parse", "HEAD")
    services.git("commit", "--allow-empty", "-qm", "current main")
    services.git("update-ref", "refs/remotes/origin/main", "HEAD")
    services.git("tag", "v0.17.0-rc.1")
    if operation == "FINAL":
        _land_notes(services.git)
    output = tmp_path / "outputs"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    for name in ("CANDIDATE", "PROMOTE", "FINAL"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv(operation, "v0.17.0")
    monkeypatch.setenv("RELEASE_REF", unbuilt_commit[:12] if named_ref else "")
    if named_ref:
        services.dev_commit = None
    monkeypatch.setattr(sys, "argv", ["ci_release.py", "plan"])
    ci_release.main()
    commit = unbuilt_commit if named_ref else services.dev_commit
    assert output.read_text().splitlines() == [
        f"tag={tag}",
        f"commit={commit}",
        "previous_tag=v0.16.0" if operation == "CANDIDATE" else "previous_tag=",
    ]
    assert capsys.readouterr().out == output.read_text() + f"::notice::{tag} from {commit}\n"


@pytest.mark.parametrize("operation", ["candidate", "final"])
def test_release_without_ref_requires_a_successful_dev_build(publisher, operation):
    services, _ = publisher
    services.dev_commit = None
    with pytest.raises(ValueError, match=r"no successful Packages \(main\) run"):
        ci_release.plan_release(**{operation: "0.17.0"})


@pytest.mark.parametrize("operation", ["candidate", "final"])
def test_release_ref_must_resolve_to_a_commit(release_checkout, operation):
    with pytest.raises(ValueError, match="does not resolve to a commit"):
        ci_release.plan_release(**{operation: "0.17.0"}, ref="--help")


@pytest.mark.parametrize("operation", ["candidate", "final"])
def test_release_ref_must_be_on_main(release_checkout, operation):
    release_checkout("switch", "-qc", "unmerged")
    release_checkout("commit", "--allow-empty", "-qm", "unmerged commit")
    with pytest.raises(ValueError, match="not an ancestor of origin/main"):
        ci_release.plan_release(**{operation: "0.17.0"}, ref="unmerged")


@pytest.mark.parametrize("operation", ["candidate", "final", "promote"])
def test_release_checks_migration_order_at_selected_commit(publisher, operation):
    services, _ = publisher
    git = services.git
    storage = ci_release.ROOT / "rust/loopflow-storage"
    migrations = storage / "src/migrations"
    migrations.mkdir(parents=True)
    order = storage / "migration-order.txt"
    (migrations / "z_first.sql").write_text("SELECT 1;")
    order.write_text("z_first\n")
    git("add", "rust")
    git("commit", "-qm", "complete snapshot")
    complete = git("rev-parse", "HEAD")
    (migrations / "a_second.sql").write_text("SELECT 2;")
    git("add", "rust")
    git("commit", "-qm", "new migration")
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    order.write_text("z_first\na_second\n")
    inputs = {operation: "0.17.0", "ref": "HEAD"}
    if operation == "promote":
        tag = "v0.17.0-rc.1"
        git("tag", tag)
        services.releases.append({"tag_name": tag, "prerelease": True, "draft": False})
        inputs = {"promote": tag}
    with pytest.raises(ValueError, match="check_migrations.py --write-package-order"):
        ci_release.plan_release(**inputs)
    assert ci_release.plan_release(candidate="0.17.0", ref=complete).commit == complete


def test_promotion_ref_is_an_input_error():
    with pytest.raises(ValueError, match="not with promote"):
        ci_release.plan_release(promote="v0.17.0-rc.1", ref="origin/main")


def test_candidates_count_tags_and_refuse_a_version_that_already_shipped(publisher):
    services, _ = publisher
    git = services.git
    git("tag", "v0.18.0-rc.1")
    git("tag", "v0.17.0-rc.2")
    git("tag", "v0.17.0-rc.999")
    plan = ci_release.plan_release(candidate="v0.17.0")
    assert plan.tag == "v0.17.0-rc.3"
    assert plan.previous_tag == "v0.17.0-rc.2"
    git("tag", "v0.17.0-rc.998")
    with pytest.raises(ValueError, match="998 candidate numbers"):
        ci_release.plan_release(candidate="0.17.0")
    git("tag", "v0.17.0")
    with pytest.raises(ValueError, match="already exists"):
        ci_release.plan_release(candidate="v0.17.0")


def test_promotion_requires_a_published_candidate_on_main(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release(candidate="0.17.0")
    ci_release.stage_release(candidate, directory)
    with pytest.raises(ValueError, match="does not exist"):
        ci_release.plan_release(promote=candidate.tag)
    services.git("tag", candidate.tag)
    with pytest.raises(ValueError, match="no published candidate"):
        ci_release.plan_release(promote=candidate.tag)
    services.git("tag", "-d", candidate.tag)
    ci_release.publish_release(candidate, directory)
    services.git("update-ref", "refs/remotes/origin/main", "v0.16.0")
    with pytest.raises(ValueError, match="not an ancestor of origin/main"):
        ci_release.plan_release(promote=candidate.tag)


@pytest.mark.parametrize("operation", ["PROMOTE", "FINAL"])
@pytest.mark.parametrize("body", [None, "", " \t\n"], ids=["uncommitted", "empty", "whitespace"])
def test_final_planning_requires_landed_nonempty_notes(
    publisher, tmp_path, monkeypatch, capsys, operation, body
):
    services, directory = publisher
    value = "0.17.0"
    if operation == "PROMOTE":
        candidate = ci_release.plan_release(candidate=value)
        _publish(candidate, directory)
        value = candidate.tag
    if body is None:
        path = tmp_path / "release/v0.17.0/NOTES.md"
        path.parent.mkdir(parents=True)
        path.write_text(RELEASE_NOTES)
    else:
        _land_notes(services.git, body=body)

    output = tmp_path / "outputs"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    for name in ("CANDIDATE", "PROMOTE", "FINAL", "RELEASE_REF"):
        monkeypatch.setenv(name, "")
    monkeypatch.setenv(operation, value)
    monkeypatch.setattr(sys, "argv", ["ci_release.py", "plan"])
    with pytest.raises(SystemExit) as error:
        ci_release.main()
    assert error.value.code == 1
    assert not output.exists()
    problem = "missing" if body is None else "empty"
    assert capsys.readouterr().err == (
        f"{problem} release/v0.17.0/NOTES.md on main; run `lf release-notes 0.17.0` and land it\n"
    )


def test_candidate_then_promotion_advance_the_correct_streams(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release(candidate="v0.17.0")
    _publish(candidate, directory)

    assert candidate.tag == "v0.17.0-rc.1"
    assert services.latest == "v0.16.0"
    assert services.objects["appcast-stable.xml"] == b"prior appcast"
    _assert_feed(services, "preview", candidate.tag, "17000001")

    _land_notes(services.git)
    final = ci_release.plan_release(promote=candidate.tag.removeprefix("v"))
    assert final.commit == candidate.commit != services.git("rev-parse", "HEAD")
    (directory / "Loopflow.dmg").write_bytes(b"newly built final DMG")
    _publish(final, directory)

    assert services.git("rev-parse", final.tag) == services.git("rev-parse", candidate.tag)
    assert services.latest == "v0.17.0"
    assert set(services.objects) == {"appcast-preview.xml", "appcast-stable.xml"}
    for stream in ("preview", "stable"):
        _assert_feed(services, stream, final.tag, "17000999")
    preview, stable = services.releases
    assert preview["body"] == "Generated notes"
    assert (stable["name"], stable["body"]) == (final.tag, RELEASE_NOTES)
    assert services.notes == [
        {
            "tag_name": candidate.tag,
            "target_commitish": candidate.commit,
            "previous_tag_name": "v0.16.0",
        }
    ]
    assert services.smoked == [candidate.tag, final.tag]


def test_final_publishes_without_a_candidate_and_uses_landed_notes(publisher):
    services, directory = publisher
    services.git("tag", "v0.16.1-rc.1")
    _land_notes(services.git)
    final = ci_release.plan_release(final="0.17.0", ref=services.dev_commit)
    _publish(final, directory)

    assert services.git("rev-parse", "v0.17.0") == services.dev_commit
    assert services.latest == "v0.17.0"
    (release,) = services.releases
    assert not release["prerelease"]
    assert set(services.objects) == {"appcast-preview.xml", "appcast-stable.xml"}
    for stream in ("preview", "stable"):
        _assert_feed(services, stream, "v0.17.0", "17000999")
    assert (release["name"], release["body"]) == (final.tag, RELEASE_NOTES)
    assert not services.notes
    assert services.smoked == ["v0.17.0"]
    with pytest.raises(ValueError, match=r"v0\.17\.0 already exists"):
        ci_release.plan_release(final="0.17.0")


def test_final_and_promotion_must_advance_past_published_finals(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release(candidate="0.17.0")
    _publish(candidate, directory)
    _land_notes(services.git, "v0.18.0")
    _publish(ci_release.plan_release(final="0.18.0"), directory)
    # Before cutover, GitHub Latest was behind the newest published final.
    services.latest = "v0.16.0"

    with pytest.raises(ValueError, match=r"v0\.17\.0 must be newer than .*v0\.18\.0"):
        ci_release.plan_release(final="0.17.0")
    with pytest.raises(ValueError, match=r"v0\.17\.0 must be newer than .*v0\.18\.0"):
        ci_release.plan_release(promote=candidate.tag)


def test_old_draft_cannot_move_stable_back_on_retry(publisher):
    services, directory = publisher
    _land_notes(services.git)
    older = ci_release.plan_release(final="0.17.0")
    ci_release.stage_release(older, directory)
    _land_notes(services.git, "v0.18.0")
    newer = ci_release.plan_release(final="0.18.0")
    _publish(newer, directory)

    with pytest.raises(ValueError, match=r"v0\.17\.0 must be newer than .*v0\.18\.0"):
        ci_release.publish_release(older, directory)

    assert services.latest == newer.tag
    assert services.releases[0]["draft"]
    _assert_feed(services, "stable", newer.tag, "18000999")


@pytest.mark.parametrize(
    "failure",
    [
        "draft",
        "asset",
        "public",
        "appcast-preview.xml",
        "appcast-stable.xml",
        "docker",
    ],
)
def test_failed_publish_resumes_without_replacing_public_assets(publisher, failure):
    services, directory = publisher
    candidate = ci_release.plan_release(candidate="0.17.0")
    _publish(candidate, directory)
    _land_notes(services.git)
    final = ci_release.plan_release(promote=candidate.tag)
    previous_preview = services.objects["appcast-preview.xml"]
    services.failure = failure
    with pytest.raises(RuntimeError, match="lost response"):
        _publish(final, directory)

    if failure in {"draft", "asset", "public"}:
        assert services.objects["appcast-preview.xml"] == previous_preview
        assert services.objects["appcast-stable.xml"] == b"prior appcast"
    if failure in {"draft", "asset"}:
        assert services.latest == "v0.16.0"
    else:
        assert services.latest == final.tag
    _publish(final, directory)

    assert services.latest == final.tag
    _assert_feed(services, "stable", final.tag, "17000999")
    assert len(services.notes) == 1
    assert services.releases[-1]["id"] == 2
    assert len(services.releases) == 2
    assert len([name for name in services.assets if name.startswith(f"{final.tag}/")]) == 7


@pytest.mark.parametrize("operation", ["candidate", "promote", "final"])
def test_fresh_dispatch_replaces_a_failed_draft(publisher, operation):
    services, directory = publisher
    value = "0.17.0"
    if operation == "promote":
        candidate = ci_release.plan_release(candidate=value)
        _publish(candidate, directory)
        value = candidate.tag
    if operation != "candidate":
        _land_notes(services.git)
    inputs = {operation: value}
    failed = ci_release.plan_release(**inputs)
    services.failure = "before public"
    with pytest.raises(RuntimeError, match="lost response from before public"):
        _publish(failed, directory)

    draft = services.releases[-1]
    assert draft["draft"]
    assert services.git("tag", "--list", failed.tag) == ""

    services.git("commit", "--allow-empty", "-qm", "fix the failed release")
    services.git("update-ref", "refs/remotes/origin/main", "HEAD")
    services.dev_commit = services.git("rev-parse", "HEAD")
    (directory / "Loopflow.dmg").write_bytes(b"newly signed DMG")
    retry = ci_release.plan_release(**inputs)
    assert retry.tag == failed.tag
    assert retry.commit == (failed.commit if operation == "promote" else services.dev_commit)
    _publish(retry, directory)

    release = services.releases[-1]
    assert release["id"] != draft["id"]
    assert not release["draft"]
    assert len(services.releases) == (2 if operation == "promote" else 1)
    assert services.git("rev-parse", retry.tag) == retry.commit
    assert services.assets[f"{retry.tag}/Loopflow.dmg"] == b"newly signed DMG"
    assert retry.tag.encode() in services.objects["appcast-preview.xml"]


@pytest.mark.parametrize("change", ["name", "body"])
def test_final_retry_replaces_a_draft_with_stale_notes(publisher, change):
    services, directory = publisher
    _land_notes(services.git)
    final = ci_release.plan_release(final="0.17.0")
    ci_release.stage_release(final, directory)
    (draft,) = services.releases
    body = RELEASE_NOTES
    if change == "name":
        draft["name"] = "Old title"
    else:
        body = "# v0.17.0\n\nUpdated notes.\n"
        _land_notes(services.git, body=body)

    retry = ci_release.plan_release(final="0.17.0")
    assert retry == final
    with pytest.raises(RuntimeError, match="draft .* does not match the release plan"):
        ci_release.publish_release(retry, directory)
    _publish(retry, directory)

    (release,) = services.releases
    assert release["id"] != draft["id"]
    assert (release["name"], release["body"]) == (final.tag, body)
    assert not services.notes


def test_public_release_rejects_changed_artifacts_on_retry(publisher):
    services, directory = publisher
    plan = ci_release.plan_release(candidate="0.17.0")
    services.failure = "public"
    with pytest.raises(RuntimeError, match="lost response from public"):
        _publish(plan, directory)

    original_dmg = services.assets[f"{plan.tag}/Loopflow.dmg"]
    (directory / "Loopflow.dmg").write_bytes(b"newly signed DMG")
    with pytest.raises(RuntimeError, match="assets differ"):
        _publish(plan, directory)

    assert services.assets[f"{plan.tag}/Loopflow.dmg"] == original_dmg
    assert "appcast-preview.xml" not in services.objects


def test_public_read_back_rejects_an_appcast_linking_to_another_dmg(publisher):
    services, directory = publisher
    plan = ci_release.plan_release(candidate="0.17.0")
    _publish(plan, directory)
    feed = "appcast-preview.xml"
    services.objects[feed] = services.objects[feed].replace(
        f"/download/{plan.tag}/".encode(), b"/download/v0.16.0/"
    )
    with pytest.raises(RuntimeError, match="appcast-preview.xml does not advertise"):
        ci_release.verify_release(plan, directory)


def test_public_download_must_match_the_staged_digest_before_install(publisher):
    services, directory = publisher
    plan = ci_release.plan_release(candidate="0.17.0")
    ci_release.stage_release(plan, directory)
    ci_release.publish_release(plan, directory)
    services.assets[f"{plan.tag}/install.sh"] = b"changed after upload"

    with pytest.raises(RuntimeError, match="public GitHub asset install.sh differs"):
        ci_release.verify_release(plan, directory)
    assert not services.smoked


def test_old_retry_can_finish_stable_without_resetting_preview(publisher):
    services, directory = publisher
    candidate = ci_release.plan_release(candidate="0.17.0")
    _publish(candidate, directory)
    _land_notes(services.git)
    final = ci_release.plan_release(promote=candidate.tag)
    services.failure = "public"
    with pytest.raises(RuntimeError, match="lost response"):
        _publish(final, directory)

    newer = ci_release.plan_release(candidate="0.18.0")
    _publish(newer, directory)
    preview = services.objects["appcast-preview.xml"]
    _publish(final, directory)

    assert services.objects["appcast-preview.xml"] == preview
    assert final.tag.encode() in services.objects["appcast-stable.xml"]


def test_mismatched_assets_never_publish_a_draft(publisher):
    services, directory = publisher
    plan = ci_release.plan_release(candidate="0.17.0")
    ci_release.stage_release(plan, directory)
    (directory / "install.sh").write_text("different installer")
    with pytest.raises(RuntimeError, match="assets differ"):
        ci_release.publish_release(plan, directory)
    assert services.releases[0]["draft"]


def test_public_read_back_rejects_an_appcast_with_the_wrong_signature(publisher):
    services, directory = publisher
    plan = ci_release.plan_release(candidate="0.17.0")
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
