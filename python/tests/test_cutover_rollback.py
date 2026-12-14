from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
import pwd
import shutil
import socket
import sqlite3
import stat
import subprocess
import sys
from contextlib import closing
from pathlib import Path
from types import SimpleNamespace

import pytest

from scripts import cutover_rollback

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/cutover_rollback.py"
STORES = ("loopflow.db", "history.db")
SIDECARS = ("-wal", "-shm", "-journal")
APP = "Applications/Loopflow.app"
HELPER = "Contents/Helpers/lf"
ENTRY = ".local/bin/lf"
INSTALL = ".lf-machine/install"
CLEANUP = "Library/LaunchAgents/com.loopflow.cleanup.plist"
REFRESH = "Library/LaunchAgents/com.loopflow.refresh.plist"
CLI = "lf-" + "a" * 64


def _run(*args, error: str | None = None) -> str:
    result = subprocess.run(
        [sys.executable, SCRIPT, *args], capture_output=True, text=True, timeout=30
    )
    if error:
        assert result.returncode != 0
        assert error in result.stderr, result.stderr
    else:
        assert result.returncode == 0, result.stderr
    return result.stdout


def _write(path: Path, contents: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents)
    return path


def _install(home: Path, build: str, desktop: bool = True) -> None:
    cli = _write(home / ".lf/bin" / (CLI if build == "old" else "lf-" + "b" * 64), build)
    cli.chmod(0o755)
    install = home / INSTALL
    _write(install / "gates/1/lf", f"gate {build}")
    artifacts = [{"path": str(cli)}]
    entry = home / ENTRY
    entry.parent.mkdir(parents=True, exist_ok=True)
    if desktop:
        helper = _write(home / APP / HELPER, f"helper {build}")
        entry.symlink_to(helper)
        (helper.parent / "current").symlink_to("lf")
        app = _write(install / "artifacts/published-test/Loopflow.app" / HELPER, build)
        artifacts.append({"path": str(app)})
    else:
        _write(entry, build)
    active = {
        "selection": {
            "store": str(home / ".lf/loopflow.db"),
            "artifact_set": {"artifacts": artifacts},
        },
        "published_fallback": {"artifacts": [{"path": str(cli)}]},
    }
    _write(install / "active.json", json.dumps(active))


def _wal(home: Path, row: str, history: int | None = 7, shm: bool = True) -> None:
    # Freeze an uncheckpointed writer's files, then close it. No process holds the copies.
    for name in STORES:
        if name == "history.db" and history is None:
            continue
        source = home / f"writer-{name}"
        with closing(sqlite3.connect(source)) as db:
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("CREATE TABLE turns(usage_at TEXT)")
            if name == "loopflow.db":
                db.execute("CREATE TABLE schema_migrations(version TEXT, applied_at INTEGER)")
                db.execute("INSERT INTO schema_migrations VALUES ('baseline', 1)")
            else:
                db.execute(f"PRAGMA user_version={history}")
                if history == 7:
                    db.execute("CREATE INDEX turns_usage ON turns(usage_at)")
            db.commit()
            db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
            db.execute("INSERT INTO turns VALUES (?)", (row,))
            db.commit()
            for suffix in ("", "-wal", "-shm") if shm else ("", "-wal"):
                shutil.copyfile(str(source) + suffix, home / ".lf" / (name + suffix))
        source.unlink()


def _assert_stores(root: Path, row: str, version: int | None) -> None:
    for name in STORES:
        if name == "history.db" and version is None:
            assert not (root / name).exists()
            continue
        with closing(sqlite3.connect(root / name)) as db:
            assert db.execute("SELECT * FROM turns").fetchall() == [(row,)]
            assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
            if name == "history.db":
                assert db.execute("PRAGMA user_version").fetchone() == (version,)
                assert bool(db.execute("PRAGMA index_list(turns)").fetchall()) == (version == 7)


def _snapshot(home: Path, *args) -> Path:
    output = _run("snapshot", "--home", home, "--label", "before", *args)
    created, count = output.splitlines()
    assert count == "Recorded 9 members"
    return Path(created.removeprefix("Created "))


@pytest.fixture
def home(tmp_path: Path) -> Path:
    path = tmp_path.resolve() / "old"
    _install(path, "old", desktop=False)
    _wal(path, "before")
    return path


@pytest.mark.parametrize("version,shm", [(6, False), (7, True), (None, True)])
def test_paired_rollback(tmp_path: Path, version: int | None, shm: bool) -> None:
    source = tmp_path.resolve() / "original"
    _install(source, "old")
    _wal(source, "before", version, shm)
    bundle = _snapshot(source, "--app", source / APP)
    assert bundle.parent == source / ".lf-machine/cutover-rollback"
    assert stat.S_IMODE(bundle.stat().st_mode) == 0o700
    manifest = bundle / "manifest.json"
    assert stat.S_IMODE(manifest.stat().st_mode) == 0o600
    assert str(source) not in manifest.read_text()
    state, history, *_ = json.loads(manifest.read_text())["members"]
    assert state["latest_migration_version"] == "baseline"
    assert history["present"] == (version is not None)
    if version:
        assert history["user_version"] == version
        assert history["has_turns_usage_index"] == (version == 7)
    archived = bundle / "members/lf_home"
    for name in STORES:
        for suffix in SIDECARS:
            assert not (archived / (name + suffix)).exists()
        if (archived / name).exists():
            assert stat.S_IMODE((archived / name).stat().st_mode) == 0o600
            with closing(sqlite3.connect(archived / name)) as db:
                assert db.execute("PRAGMA journal_mode").fetchone() == ("delete",)
    _assert_stores(archived, "before", version)
    _run("verify", bundle)

    dest = tmp_path.resolve() / "switched"
    _install(dest, "new")
    _wal(dest, "after")
    _write(dest / INSTALL / "switch.json", "pending")
    for name in STORES:
        (dest / ".lf" / (name + "-journal")).touch()
    before = (source / INSTALL / "active.json").read_bytes()
    shutil.rmtree(source / APP)
    restore = ("restore", bundle, "--home", dest, "--app", dest / APP)
    _run(*restore)
    for name in STORES:
        for suffix in SIDECARS:
            assert not (dest / ".lf" / (name + suffix)).exists()
    _assert_stores(dest / ".lf", "before", version)
    assert (dest / ENTRY).resolve(strict=True) == dest / APP / HELPER
    assert (dest / ENTRY).read_text() == "helper old"
    assert (dest / ".lf/bin" / CLI).read_text() == "old"
    assert (dest / INSTALL / "active.json").read_bytes() == before
    assert (dest / INSTALL / "gates/1/lf").read_text() == "gate old"
    assert not (dest / INSTALL / "switch.json").exists()

    pattern = f"{bundle.name}.displaced-*"
    (parked,) = bundle.parent.glob(pattern)
    for name in STORES:
        for suffix in SIDECARS:
            assert (parked / "lf_home" / (name + suffix)).exists()
    _assert_stores(parked / "lf_home", "after", 7)
    assert (parked / "home" / INSTALL / "switch.json").read_text() == "pending"
    assert (parked / "app" / HELPER).read_text() == "helper new"
    _run(*restore)
    assert len(list(bundle.parent.glob(pattern))) == 2
    unrelated = bundle.with_name(bundle.name + ".displaced-unrelated")
    unrelated.mkdir()
    _run("retire", bundle)
    assert not bundle.exists()
    assert list(bundle.parent.glob(pattern)) == [unrelated]


def test_raw_copy_replays_newer_rows_despite_integrity_check(home: Path, tmp_path: Path) -> None:
    dest = tmp_path / "target"
    _install(dest, "new", desktop=False)
    _wal(dest, "after")
    for name in STORES:
        with closing(sqlite3.connect(home / ".lf" / name)) as db:
            db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        shutil.copyfile(home / ".lf" / name, dest / ".lf" / name)
    _assert_stores(dest / ".lf", "after", 7)


def test_stores_only_keeps_install_and_full_restore_removes_new_app(home: Path) -> None:
    bundle = _snapshot(home)
    _write(home / ENTRY, "new")
    _write(home / APP / HELPER, "new")
    _run("restore", bundle, "--home", home, "--app", home / APP, "--stores-only")
    assert (home / ENTRY).read_text() == "new"
    assert (home / APP).is_dir()
    _run("restore", bundle, "--home", home, "--app", home / APP)
    assert (home / ENTRY).read_text() == "old"
    assert not (home / APP).exists()


def test_failed_promotion_stays_held_until_full_restore(
    home: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    bundle = _snapshot(home)
    store = home / ".lf"
    _wal(home, "after")
    marker = store / "verification-hold"
    held = b'{"held_at":"2026-12-14T18:00:00Z"}\n'
    marker.write_bytes(held)
    invoked = home / "lf-invoked"
    _write(home / "lf", '#!/bin/sh\ntouch "$INVOKED"\n').chmod(0o755)
    monkeypatch.setenv("INVOKED", str(invoked))
    monkeypatch.setenv("PATH", f"{home}:{os.environ['PATH']}")

    restore = ("restore", bundle, "--home", home)
    _run(*restore, "--stores-only")
    _assert_stores(store, "before", 7)
    assert marker.read_bytes() == held
    pattern = f"{bundle.name}.displaced-*"
    (retry,) = bundle.parent.glob(pattern)
    assert not (retry / "lf_home/verification-hold").exists()

    _run(*restore)
    assert not marker.exists()
    (rollback,) = set(bundle.parent.glob(pattern)) - {retry}
    assert (rollback / "lf_home/verification-hold").read_bytes() == held
    assert not invoked.exists()


def test_full_restore_reinstates_a_preexisting_hold(home: Path) -> None:
    marker = home / ".lf/verification-hold"
    held = b'{"held_at":"2026-12-13T18:00:00Z"}\n'
    marker.write_bytes(held)
    bundle = _snapshot(home)
    marker.unlink()
    _run("restore", bundle, "--home", home)
    assert marker.read_bytes() == held


def test_failed_restore_verification_leaves_the_machine_held(
    home: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _write(home / CLEANUP, "lf task retire")
    bundle = _snapshot(home)
    marker = _write(home / ".lf/verification-hold", "held")
    replace = Path.replace

    def _replace_with_late_write(source: Path, target: Path) -> Path:
        result = replace(source, target)
        if target == home / CLEANUP:
            (home / ".lf/loopflow.db-wal").touch()
        return result

    monkeypatch.setattr(Path, "replace", _replace_with_late_write)
    args = argparse.Namespace(home=home, app=None, lf_home=None, stores_only=False)
    with pytest.raises(ValueError, match="unexpected sidecar beside loopflow.db"):
        cutover_rollback._restore(args, bundle)
    assert marker.read_text() == "held"


@pytest.mark.parametrize("scheduled", [True, False])
def test_restore_reinstates_launch_agents_and_parks_replacements(
    home: Path, scheduled: bool
) -> None:
    original = {CLEANUP: "lf task retire", REFRESH: "daily refresh"}
    if scheduled:
        for path, contents in original.items():
            _write(home / path, contents)
    bundle = _snapshot(home)
    assert "OK: 9 members verified" in _run("verify", bundle)
    replacement = {CLEANUP: "lf machine cleanup", REFRESH: "hourly refresh"}
    for path, contents in replacement.items():
        _write(home / path, contents)
    assert "Restored and verified 9 members" in _run("restore", bundle, "--home", home)
    (parked,) = bundle.parent.glob(f"{bundle.name}.displaced-*")
    for path, contents in replacement.items():
        assert (parked / "home" / path).read_text() == contents
        if scheduled:
            assert (home / path).read_text() == original[path]
        else:
            assert not (home / path).exists()


@pytest.mark.skipif(sys.platform != "darwin", reason="macOS launchd")
def test_loaded_launch_agents_block_only_the_account_home(
    home: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    launchctl = _write(
        home / "launchctl",
        """#!/bin/sh
[ "$*" = "print gui/$(id -u)" ] || exit 1
echo 'services = {'
echo '  123  -  org.example.other'
echo "    0  0  $JOB"
echo '}'
echo 'disabled services = {'
echo '  "com.loopflow.refresh" => disabled'
echo '}'
""",
    )
    launchctl.chmod(0o755)
    monkeypatch.setenv("PATH", f"{home}:{os.environ['PATH']}")
    monkeypatch.setenv("JOB", "com.loopflow.cleanup")
    bundle = _snapshot(home)
    _run("restore", bundle, "--home", home)

    monkeypatch.setattr(pwd, "getpwuid", lambda uid: SimpleNamespace(pw_dir=str(home)))
    args = argparse.Namespace(
        home=home, app=home / APP, lf_home=None, label="busy", stores_only=False
    )
    with pytest.raises(ValueError, match="com.loopflow.cleanup"):
        cutover_rollback._snapshot(args)
    monkeypatch.setenv("JOB", "com.loopflow.server.custom")
    with pytest.raises(ValueError, match="com.loopflow.server.custom"):
        cutover_rollback._restore(args, bundle)
    monkeypatch.setenv("JOB", "")
    with pytest.raises(ValueError, match="cannot identify loaded service"):
        cutover_rollback._snapshot(args)
    monkeypatch.setenv("JOB", "org.example.idle")
    cutover_rollback._restore(args, bundle)


@pytest.mark.parametrize("damage", ["manifest", "tree", "history", "sidecar", "agent"])
def test_tamper_refused_before_any_swap(home: Path, damage: str) -> None:
    bundle = _snapshot(home)
    if damage == "manifest":
        manifest = bundle / "manifest.json"
        data = json.loads(manifest.read_text())
        data["members"][0]["relpath"] = "../../unrelated"
        manifest.write_text(json.dumps(data))
    elif damage == "tree":
        (bundle / "members/lf_home/bin" / CLI).chmod(0o600)
    elif damage == "history":
        with closing(sqlite3.connect(bundle / "members/lf_home/history.db")) as db:
            db.execute("PRAGMA user_version=99")
    elif damage == "agent":
        _write(bundle / "members/home" / CLEANUP, "unexpected job")
    else:
        (bundle / "members/lf_home/history.db-wal").touch()
    for cmd in (("restore", "--home", home), ("retire",), ("verify",)):
        _run(*cmd, bundle, error="sidecar" if damage == "sidecar" else "manifest mismatch")
    assert bundle.exists()
    assert (home / ".lf/loopflow.db-wal").exists()
    assert not list(bundle.parent.glob("*.displaced-*"))


def test_refuses_uncovered_fallback_and_unrelated_retirement(home: Path) -> None:
    active = home / INSTALL / "active.json"
    data = json.loads(active.read_text())
    data["published_fallback"]["artifacts"][0]["path"] = str(_write(home / "outside", "cli"))
    active.write_text(json.dumps(data))
    _run("snapshot", "--home", home, "--label", "x", error="outside captured")
    assert not (home / ".lf-machine/cutover-rollback").exists()
    _run("retire", home, error="expected a bundle")
    assert active.exists()


def _refuses_busy_home(home: Path, bundle: Path, error: str) -> None:
    _run("snapshot", "--home", home, "--label", "busy", error=error)
    _run("restore", bundle, "--home", home, error=error)
    assert list(bundle.parent.iterdir()) == [bundle]


def test_lock_and_socket_probes(home: Path) -> None:
    bundle = _snapshot(home)
    digest = hashlib.sha256(os.fsencode(home / ".lf")).hexdigest()[:16]
    transport = Path("/tmp").resolve() / f"lf-{os.geteuid()}-{digest}"
    transport.mkdir(mode=0o700)
    try:
        for lock in (transport / "machine.lock", home / ".lf/loopflow.db.migration.lock"):
            with lock.open("wb") as handle:
                fcntl.flock(handle, fcntl.LOCK_EX)
                _refuses_busy_home(home, bundle, lock.name + " held")
            assert lock.exists()
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(transport / "machine.sock"))
            listener.listen()
            _refuses_busy_home(home, bundle, "machine.sock accepting")
    finally:
        shutil.rmtree(transport)


@pytest.mark.parametrize("file", [*STORES, "history.db-wal"])
def test_direct_store_holder_without_lock(home: Path, file: str) -> None:
    bundle = _snapshot(home)
    with subprocess.Popen(
        [
            sys.executable,
            "-c",
            "import sys; f=open(sys.argv[1]); print('open', flush=True); sys.stdin.read()",
            home / ".lf" / file,
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as child:
        assert child.stdout.readline() == b"open\n"
        _refuses_busy_home(home, bundle, str(child.pid))


def test_invalid_foreign_key_never_publishes_a_partial_bundle(home: Path) -> None:
    with closing(sqlite3.connect(home / ".lf/history.db")) as db:
        db.execute("CREATE TABLE parent(id INTEGER PRIMARY KEY)")
        db.execute("CREATE TABLE child(id INTEGER REFERENCES parent)")
        db.execute("INSERT INTO child VALUES(42)")
        db.commit()
    _run("snapshot", "--home", home, "--label", "invalid", error="foreign_key_check")
    assert not list((home / ".lf-machine/cutover-rollback").iterdir())


def test_inherited_home_cannot_redirect_an_explicit_copy(
    home: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    other = tmp_path.resolve() / "other"
    _install(other, "new", desktop=False)
    _wal(other, "after")
    monkeypatch.setenv("LF_HOME", str(other / ".lf"))
    _run(
        "snapshot",
        "--home",
        home,
        "--lf-home",
        other / ".lf",
        "--label",
        "wrong",
        error="different store",
    )
    bundle = _snapshot(home)
    _run("restore", bundle, "--home", home)
    _assert_stores(other / ".lf", "after", 7)
    _assert_stores(home / ".lf", "before", 7)


@pytest.mark.skipif(sys.platform != "darwin", reason="macOS system SQLite")
def test_system_python_seals_backups_without_leaving_wal_indexes(home: Path) -> None:
    # The system SQLite can retain a -shm file where the project Python removes it.
    subprocess.run(
        ["/usr/bin/python3", SCRIPT, "snapshot", "--home", home, "--label", "system"],
        check=True,
        timeout=30,
    )
    (bundle,) = (home / ".lf-machine/cutover-rollback").iterdir()
    _run("verify", bundle)
    for name in STORES:
        assert not (bundle / "members/lf_home" / (name + "-shm")).exists()
        assert (home / ".lf" / (name + "-shm")).exists()
