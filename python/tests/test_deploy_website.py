import json
import subprocess
import urllib.error
import urllib.request
from pathlib import Path

import pytest

from scripts import deploy_website


def _completed(stdout: str = "") -> subprocess.CompletedProcess[str]:
    return subprocess.CompletedProcess([], 0, stdout, "")


@pytest.mark.parametrize("live_tag", ["v1.2.3", "v1.2.2"])
def test_health_probe_checks_the_tag_served_in_production(monkeypatch, live_tag):
    class Response:
        status = 200

        def __init__(self, body: bytes):
            self._body = body

        def __enter__(self):
            return self

        def __exit__(self, *args: object) -> None:
            return None

        def read(self) -> bytes:
            return self._body

    def production(request: urllib.request.Request, timeout: int) -> Response:
        if request.get_header("User-agent") is None:
            raise urllib.error.HTTPError(request.full_url, 403, "Forbidden", {}, None)
        body = (
            json.dumps({"status": "ok", "release": live_tag}).encode()
            if request.full_url.endswith("healthz")
            else b""
        )
        return Response(body)

    monkeypatch.setattr(deploy_website.urllib.request, "urlopen", production)

    assert deploy_website._healthy("v1.2.3") == (live_tag == "v1.2.3")


def test_deploy_is_a_green_noop_when_the_tag_is_already_live(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.setenv("FLY_API_TOKEN", "injected-by-test")
    monkeypatch.setattr(deploy_website, "_verify_tag", lambda repo, tag: "abc123")
    monkeypatch.setattr(deploy_website, "_healthy", lambda tag: True)

    receipt = deploy_website.deploy_website("v1.2.3", tmp_path)

    assert receipt.outcome == "unchanged"


@pytest.mark.parametrize("fly_times_out", [False, True])
@pytest.mark.parametrize("healthy", [False, True], ids=["rollback", "deployed"])
def test_production_health_decides_whether_to_restore_the_previous_image(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, fly_times_out: bool, healthy: bool
):
    images = iter(("registry/previous", "registry/deployed"))
    monkeypatch.setenv("FLY_API_TOKEN", "injected-by-test")
    monkeypatch.setattr(deploy_website, "_verify_tag", lambda repo, tag: "abc123")
    live_tag = "v1.2.2"
    monkeypatch.setattr(deploy_website, "_healthy", lambda tag=None: tag is None or tag == live_tag)
    monkeypatch.setattr(deploy_website.time, "sleep", lambda seconds: None)
    monkeypatch.setattr(deploy_website, "_current_image", lambda repo: next(images))
    restored = []

    def run(command, cwd):
        nonlocal live_tag
        if "--build-arg" in command:
            if healthy:
                live_tag = command[command.index("--build-arg") + 1].removeprefix(
                    "LOOPFLOW_RELEASE_TAG="
                )
            if fly_times_out:
                raise subprocess.CalledProcessError(1, command)
        if "--image" in command:
            restored.append(command[command.index("--image") + 1])
        return _completed()

    monkeypatch.setattr(deploy_website, "_run", run)
    if healthy:
        assert deploy_website.deploy_website("v1.2.3", tmp_path) == deploy_website.DeployReceipt(
            tag="v1.2.3",
            source_commit="abc123",
            previous_image="registry/previous",
            deployed_image="registry/deployed",
            outcome="deployed",
        )
        assert restored == []
    else:
        reason = "Fly deployment failed" if fly_times_out else "production did not report"
        with pytest.raises(RuntimeError, match=f"{reason}.*restored registry/previous"):
            deploy_website.deploy_website("v1.2.3", tmp_path)
        assert restored == ["registry/previous"]
