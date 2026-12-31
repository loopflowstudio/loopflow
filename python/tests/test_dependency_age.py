import json
import subprocess
from datetime import UTC, datetime, timedelta
from pathlib import Path

import pytest

from scripts import check_dependency_age as age

NOW = datetime(2026, 12, 30, 21, tzinfo=UTC)
PUBLISHED = "2026-12-28T14:00:00Z"
SHA = "a" * 40
UV = '[tool.uv]\nexclude-newer = "14 days"\n'
CARGO = '[registry]\nglobal-min-publish-age = "14 days"\n'
CRATE = f'''[[package]]
name = "openssl-src"
version = "300.5.0"
source = "{age.CRATES_IO}"
'''
PYTHON = f'''[[package]]
name = "example"
version = "2"
source = {{ registry = "https://pypi.org/simple" }}
sdist = {{ upload-time = "2025-01-01T00:00:00Z" }}
wheels = [{{ upload-time = "{PUBLISHED}" }}]
'''
SWIFT = json.dumps(
    {
        "pins": [
            {
                "identity": "example",
                "kind": "remoteSourceControl",
                "location": "https://github.com/org/example.git",
                "state": {"revision": SHA},
            }
        ]
    }
)
WORKFLOW = ".github/workflows/ci.yml"
ACTION = f"- uses: org/example/setup@{SHA} # v2\n"
CASES = [
    ("uv.lock", PYTHON, "uv.lock:example@2"),
    ("website/uv.lock", PYTHON, "website/uv.lock:example@2"),
    ("Cargo.lock", CRATE, "cargo:openssl-src@300.5.0"),
    ("swift/Package.resolved", SWIFT, f"swift:example@{SHA}"),
    (WORKFLOW, ACTION, f"action:org/example@{SHA}"),
]


def _git(root, *args):
    subprocess.run(
        [
            "git",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        cwd=root,
        check=True,
    )


def _write(root, path, text):
    file = root / path
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(text)


def _commit(root):
    _git(root, "add", ".")
    _git(root, "commit", "-qm", "Update pins")


@pytest.fixture
def repo(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    for key in ("GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"):
        monkeypatch.delenv(key, raising=False)
    _git(tmp_path, "init", "-q", "-b", "main")
    _write(tmp_path, "pyproject.toml", UV)
    _write(tmp_path, "website/pyproject.toml", UV)
    _write(tmp_path, ".cargo/config.toml", CARGO)
    _commit(tmp_path)
    _git(tmp_path, "checkout", "-qb", "feature")
    return tmp_path


def _offline(url):
    pytest.fail(f"unexpected lookup {url}")


def _fetch(url):
    if url == "https://index.crates.io/op/en/openssl-src":
        return json.dumps({"vers": "300.5.0", "pubtime": PUBLISHED})
    assert url == f"https://api.github.com/repos/org/example/commits/{SHA}"
    return json.dumps({"commit": {"committer": {"date": PUBLISHED}}})


@pytest.mark.parametrize("path,content,key", CASES)
def test_floor_and_scoped_waiver(repo, monkeypatch, path, content, key) -> None:
    _write(repo, path, content)
    _commit(repo)
    boundary = datetime.fromisoformat(PUBLISHED) + timedelta(days=14)
    assert age.check(repo, "main", boundary, _fetch) == []
    (early,) = age.check(repo, "main", boundary - timedelta(seconds=1), _fetch)
    assert "<14 days old" in early
    (message,) = age.check(repo, "main", NOW, _fetch)
    assert message.startswith(f"{key} published {PUBLISHED} (2.3 days old, minimum 14 days)\n")
    if path in age.UV_PROJECTS:
        config = age.UV_PROJECTS[path]
        assert config in message
        _write(repo, config, UV + message.split("[tool.uv]: ")[1])
    else:
        assert message.endswith(f'WAIVED: "{key}": "<reason>"')
        monkeypatch.setitem(age.WAIVED, key, "urgent fix")
    assert age.check(repo, "main", NOW, _offline) == []

    other = "website/uv.lock" if path == "uv.lock" else "uv.lock"
    _write(repo, other, PYTHON)
    _commit(repo)
    (error,) = age.check(repo, "main", NOW, _offline)
    assert error.startswith(f"{other}:example@2 ")


def test_only_branch_bumps_trigger_lookups(repo) -> None:
    _write(repo, "Cargo.lock", CRATE)
    _commit(repo)
    _git(repo, "branch", "topic")
    _write(repo, "Cargo.lock", CRATE.replace("300.5.0", "300.6.0"))
    _commit(repo)
    _git(repo, "checkout", "-q", "topic")
    _write(repo, WORKFLOW, "- uses: ./local\n")
    _commit(repo)
    assert age.check(repo, "feature", NOW, _offline) == []


def test_duplicate_github_pins_share_lookup(repo) -> None:
    _write(repo, WORKFLOW, ACTION * 2)
    _write(repo, "swift/Package.resolved", SWIFT)
    _commit(repo)
    calls = []

    def fetch(url):
        calls.append(url)
        return _fetch(url)

    assert len(age.check(repo, "main", NOW, fetch)) == 2
    assert len(calls) == 1


def test_stale_waiver(repo, monkeypatch) -> None:
    monkeypatch.setitem(age.WAIVED, "cargo:gone@1", "urgent fix")
    assert age.check(repo, "main", NOW, _offline) == ["stale waiver cargo:gone@1: delete it"]


@pytest.mark.parametrize(
    "path,text,key",
    [
        ("pyproject.toml", "", "exclude-newer"),
        ("website/pyproject.toml", UV.replace("14", "7"), "exclude-newer"),
        ("pyproject.toml", UV + "exclude-newer-package = { pkg = false }", "exclude-newer-package"),
        (".cargo/config.toml", "", "global-min-publish-age"),
        (
            ".cargo/config.toml",
            CARGO + '[resolver]\nincompatible-publish-age = "allow"',
            "resolver",
        ),
        (
            ".cargo/config.toml",
            CARGO + '[registries.crates-io]\nmin-publish-age = "1 day"',
            "registries",
        ),
    ],
)
def test_config_guard(repo, path, text, key) -> None:
    _write(repo, path, text)
    (error,) = age.check(repo, "main", NOW, _offline)
    assert path in error and key in error


@pytest.mark.parametrize(
    "path,content,reason",
    [
        ("uv.lock", PYTHON.replace("upload-time", "missing"), "upload-time"),
        (
            "uv.lock",
            PYTHON.replace("registry", "url").replace("upload-time", "missing"),
            "upload-time",
        ),
        ("Cargo.lock", CRATE.replace(age.CRATES_IO, "git+https://example.org"), "unsupported"),
        ("swift/Package.resolved", SWIFT.replace("github.com", "example.org"), "unsupported"),
        ("Cargo.lock", CRATE, "pubtime"),
        (WORKFLOW, ACTION, "offline"),
    ],
)
def test_unverifiable_age(repo, path, content, reason) -> None:
    _write(repo, path, content)
    _commit(repo)

    def fetch(url):
        if "crates.io" in url:
            return '{"vers":"300.5.0"}'
        raise OSError("offline")

    (error,) = age.check(repo, "main", NOW, fetch)
    assert error.startswith("could not verify release age for ") and reason in error


def test_missing_base(repo) -> None:
    with pytest.raises(ValueError):
        age.check(repo, "absent", NOW, _offline)
