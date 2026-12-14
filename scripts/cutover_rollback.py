"""Keep and restore the paired stores and installation. See docs/dev/cutover-rollback.md."""

from __future__ import annotations

import argparse
import errno
import fcntl
import hashlib
import json
import os
import pwd
import re
import shutil
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
from contextlib import ExitStack, closing
from datetime import datetime, timezone
from pathlib import Path

# Only these paths can be restored. Never take destinations from a manifest.
STATE = Path("lf_home/loopflow.db")
HISTORY = Path("lf_home/history.db")
BIN = Path("lf_home/bin")
INSTALL = Path("home/.lf-machine/install")
APP = Path("app")
ENTRY = Path("home/.local/bin/lf")
AGENTS = (
    Path("home/Library/LaunchAgents/com.loopflow.refresh.plist"),
    Path("home/Library/LaunchAgents/com.loopflow.cleanup.plist"),
)
HOLD = Path("lf_home/verification-hold")
STORES = (STATE, HISTORY)
TREES = (BIN, INSTALL, APP)
STORES_AND_INSTALL = (*STORES, *TREES, ENTRY, *AGENTS)
MEMBERS = (*STORES_AND_INSTALL, HOLD)
LABEL = r"[a-zA-Z0-9][a-zA-Z0-9_-]*"
STAMP = "%Y%m%dT%H%M%SZ"
Paths = dict[Path, Path]


def _exists(path: Path) -> bool:
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def _sidecars(path: Path):
    for suffix in ("-wal", "-shm", "-journal"):
        yield path.with_name(path.name + suffix)


def _account_home() -> Path:
    return Path(pwd.getpwuid(os.geteuid()).pw_dir).resolve()


def _layout(args: argparse.Namespace) -> Paths:
    home = (args.home or Path.home()).resolve()
    lf_home = args.lf_home
    if lf_home is None and args.home is None and os.environ.get("LF_HOME"):
        lf_home = Path(os.environ["LF_HOME"])
    lf_home = (lf_home or home / ".lf").resolve()
    roots = {"home": home, "lf_home": lf_home}
    app = args.app
    if app is None and home == _account_home():
        app = Path("/Applications/Loopflow.app")
    if app is not None:
        if app.suffix != ".app":
            raise ValueError("--app must name an app bundle")
        roots["app"] = app.parent.resolve() / app.name
    paths = {}
    for key in MEMBERS:
        root, *parts = key.parts
        if root in roots:
            paths[key] = roots[root].joinpath(*parts)
    return paths


def _check_paths(paths: Paths, bundle: Path) -> None:
    # A custom root must never turn a tree swap into a move of the backup itself.
    targets = [*paths.values(), bundle.parent]
    if bundle.parent.is_symlink():
        raise ValueError("symlinked rollback directory")
    for index, path in enumerate(targets):
        if path.parent.resolve() != path.parent:
            raise ValueError(f"symlink in parent of {path}")
        for other in targets[:index]:
            if path.is_relative_to(other) or other.is_relative_to(path):
                raise ValueError(f"overlapping rollback paths at {path}")


def _check_launch_agents() -> None:
    domain = f"gui/{os.geteuid()}"
    result = subprocess.run(
        ["launchctl", "print", domain], capture_output=True, text=True, timeout=30, check=True
    )
    # Only the services table lists loaded jobs. Disabled overrides can outlive a job.
    services = re.search(r"^\s*services = \{\n(.*?)^\s*\}$", result.stdout, re.M | re.S)
    if not services:
        raise ValueError(f"cannot identify loaded services in {domain}")
    for row in services[1].splitlines():
        fields = row.split(maxsplit=2)
        if len(fields) != 3:
            raise ValueError(f"cannot identify loaded service in {domain}")
        label = fields[2]
        if label.startswith("com.loopflow."):
            raise ValueError(f"launchd job loaded: {domain}/{label}")


def _quiet(paths: Paths) -> None:
    if sys.platform == "darwin" and paths[INSTALL].parents[1] == _account_home():
        _check_launch_agents()
    home = paths[STATE].parent
    digest = hashlib.sha256(os.fsencode(home)).hexdigest()[:16]
    transport = Path("/tmp").resolve() / f"lf-{os.geteuid()}-{digest}"
    for lock in (transport / "machine.lock", home / "loopflow.db.migration.lock"):
        if _exists(lock):
            with lock.open("rb") as handle:
                try:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError as exc:
                    raise ValueError(f"{lock.name} held") from exc
    with socket.socket(socket.AF_UNIX) as probe:
        probe.settimeout(1)
        try:
            probe.connect(str(transport / "machine.sock"))
        except (FileNotFoundError, ConnectionRefusedError):
            pass
        else:
            raise ValueError("machine.sock accepting connections")

    files = [p for k in STORES for p in (paths[k], *_sidecars(paths[k])) if _exists(p)]
    if not files:
        return
    result = subprocess.run(
        ["lsof", "-nP", "-Fp", "--", *files], capture_output=True, text=True, timeout=30
    )
    if result.stdout:
        pids = ", ".join(line[1:] for line in result.stdout.splitlines() if line.startswith("p"))
        raise ValueError(f"stores open by PID {pids}")
    if result.returncode != 1 or result.stderr:
        raise ValueError(f"cannot confirm quiet stores with lsof: {result.stderr.strip()}")


def _backup(source: Path, target: Path) -> None:
    if source.is_symlink():
        raise ValueError(f"symlinked store: {source.name}")
    if source.name == HISTORY.name and not _exists(source):
        if any(_exists(p) for p in _sidecars(source)):
            raise ValueError("orphan history.db sidecar")
        return
    target.touch(mode=0o600, exist_ok=False)
    with (
        closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as live,
        closing(sqlite3.connect(target)) as copy,
    ):
        live.backup(copy)
        if copy.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
            raise ValueError(f"could not seal {target.name}")
    # Apple's SQLite can leave the WAL index after switching to DELETE. This
    # closed, private backup has no other readers. Never unlink a source sidecar.
    target.with_name(target.name + "-shm").unlink(missing_ok=True)


def _database(path: Path) -> dict:
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
        if db.execute("PRAGMA journal_mode").fetchone() != ("delete",):
            raise ValueError(f"{path.name} was not sealed")
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError(f"{path.name} failed integrity_check")
        if db.execute("PRAGMA foreign_key_check").fetchone():
            raise ValueError(f"{path.name} failed foreign_key_check")
        facts = {"integrity_check": "ok", "foreign_key_check_rows": 0}
        if path.name == STATE.name:
            (facts["schema_migrations_count"],) = db.execute(
                "SELECT count(*) FROM schema_migrations"
            ).fetchone()
            latest = db.execute(
                "SELECT version FROM schema_migrations ORDER BY applied_at DESC, rowid DESC LIMIT 1"
            ).fetchone()
            facts["latest_migration_version"] = latest[0] if latest else None
        else:
            facts["user_version"] = db.execute("PRAGMA user_version").fetchone()[0]
            facts["has_turns_usage_index"] = bool(
                db.execute(
                    "SELECT 1 FROM sqlite_master WHERE type='index' AND name='turns_usage'"
                ).fetchone()
            )
        return facts


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _walk(path: Path):
    if stat.S_ISDIR(path.lstat().st_mode):
        for child in sorted(path.iterdir()):
            yield from _walk(child)
    yield path


def _sync(path: Path) -> None:
    if not path.is_symlink():
        fd = os.open(path, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def _sync_tree(path: Path) -> None:
    for item in _walk(path):
        _sync(item)


def _fingerprint(path: Path) -> dict:
    digest = hashlib.sha256()
    count = 0
    for item in _walk(path):
        mode = item.lstat().st_mode
        if stat.S_ISREG(mode):
            value = _sha256(item)
            count += 1
        elif stat.S_ISLNK(mode):
            value = os.readlink(item)
        elif stat.S_ISDIR(mode):
            value = None
        else:
            raise ValueError(f"unsupported file type in {path}")
        digest.update(json.dumps([str(item.relative_to(path)), mode, value]).encode())
    return {"file_count": count, "tree_sha256": digest.hexdigest()}


def _inside_tree(target: Path, paths: Paths) -> tuple[Path, Path]:
    for key in TREES:
        if key in paths and target.is_relative_to(paths[key]):
            return key, target.relative_to(paths[key])
    raise ValueError(f"install path outside captured trees: {target}")


def _check_selection(paths: Paths) -> None:
    if paths[ENTRY].is_symlink():
        _inside_tree(paths[ENTRY].resolve(strict=True), paths)
    active = json.loads((paths[INSTALL] / "active.json").read_text())
    selection = active["selection"]
    if Path(selection["store"]) != paths[STATE]:
        raise ValueError("active.json selects a different store")
    for group in (selection["artifact_set"], active["published_fallback"]):
        for artifact in group["artifacts"]:
            file = Path(artifact["path"])
            _inside_tree(file, paths)
            _inside_tree(file.resolve(strict=True), paths)
            if not file.is_file():
                raise ValueError(f"invalid install artifact: {file}")


def _entry_target(path: Path, paths: Paths) -> tuple[Path, Path]:
    return _inside_tree(Path(os.path.abspath(path.parent / os.readlink(path))), paths)


def _describe(key: Path, paths: Paths) -> dict:
    path = paths.get(key)
    kind = "sqlite" if key in STORES else "tree" if key in TREES else "file"
    present = path is not None and _exists(path)
    facts = dict(root=key.parts[0], relpath="/".join(key.parts[1:]), kind=kind, present=present)
    if key in STORES and any(_exists(p) for p in _sidecars(path)):
        raise ValueError(f"unexpected sidecar beside {key.name}")
    if not present:
        if key not in (HISTORY, APP, *AGENTS, HOLD):
            raise ValueError(f"missing {key}")
        return facts
    info = path.lstat()
    mode = info.st_mode
    if key == ENTRY and stat.S_ISLNK(mode):
        tree, relative = _entry_target(path, paths)
        facts.update(kind="symlink", target=str(tree / relative))
    elif key in TREES and stat.S_ISDIR(mode):
        facts.update(_fingerprint(path))
    elif key not in TREES and stat.S_ISREG(mode):
        facts.update(sha256=_sha256(path), mode=stat.S_IMODE(mode))
        if key in STORES:
            facts.update(size_bytes=info.st_size)
    else:
        raise ValueError(f"wrong file type for {key}")
    return facts


def _members(bundle: Path) -> Paths:
    return {key: bundle / "members" / key for key in MEMBERS}


def _manifest(name: str, paths: Paths) -> tuple[dict, dict[Path, dict]]:
    match = re.fullmatch(rf"(\d{{8}}T\d{{6}}Z)-({LABEL})", name)
    if not match:
        raise ValueError("expected a timestamped rollback directory")
    # Validate SQLite once on the sealed pair. Staged and restored copies must
    # match those exact bytes and have no sidecars.
    inventory = {key: _describe(key, paths) for key in MEMBERS}
    members = []
    for key, facts in inventory.items():
        if key in STORES and facts["present"]:
            facts = {**facts, **_database(paths[key])}
        members.append(facts)
    manifest = dict(
        schema_version=1,
        created_at_utc=match[1],
        label=match[2],
        platform=sys.platform,
        members=members,
    )
    return manifest, inventory


def _verify(bundle: Path) -> dict[Path, dict]:
    if bundle.is_symlink() or bundle.parent.name != "cutover-rollback":
        raise ValueError("expected a bundle inside cutover-rollback")
    recorded = json.loads((bundle / "manifest.json").read_text())
    actual, inventory = _manifest(bundle.name, _members(bundle))
    if recorded != actual:
        raise ValueError("manifest mismatch")
    return inventory


def _copy(source: Path, target: Path) -> None:
    if sys.platform == "darwin":
        # macOS cp falls back to copying when clonefile is unavailable.
        subprocess.run(["/bin/cp", "-cRpP", source, target], check=True)
    elif source.is_symlink():
        target.symlink_to(os.readlink(source))
    elif source.is_dir():
        shutil.copytree(source, target, symlinks=True)
    else:
        shutil.copy2(source, target)


def _transfer(key: Path, source: Paths, target: Path, dest: Paths) -> None:
    path = source[key]
    if key == ENTRY and path.is_symlink():
        tree, relative = _entry_target(path, source)
        link = dest[tree] / relative
        # Keep the archived link relative. A staged link moves out of its temporary
        # directory on restore, so point it directly at its final destination.
        target.symlink_to(os.path.relpath(link, target.parent) if target == dest[key] else link)
    else:
        _copy(path, target)


def _snapshot(args: argparse.Namespace) -> Path:
    paths = _layout(args)
    if not re.fullmatch(LABEL, args.label):
        raise ValueError("use letters, numbers, underscores or hyphens in the label")
    parent = paths[INSTALL].parent / "cutover-rollback"
    bundle = parent / f"{datetime.now(timezone.utc):{STAMP}}-{args.label}"
    _check_paths(paths, bundle)
    if _exists(bundle):
        raise ValueError("bundle already exists")
    _quiet(paths)
    _check_selection(paths)
    parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent, prefix=bundle.name + ".tmp-") as tmp:
        stage = Path(tmp)
        archived = _members(stage)
        for key, source in paths.items():
            target = archived[key]
            target.parent.mkdir(parents=True, exist_ok=True)
            if key in STORES:
                _backup(source, target)
            elif _exists(source):
                _transfer(key, paths, target, archived)
        manifest, inventory = _manifest(bundle.name, archived)
        for key, facts in inventory.items():
            if key not in STORES and facts != _describe(key, paths):
                raise ValueError(f"copy mismatch for {key}")
        if not archived[ENTRY].is_file():
            raise ValueError("broken archived CLI entry")
        (stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        _sync_tree(stage)
        _quiet(paths)
        stage.rename(bundle)
        _sync(parent)
    return bundle


def _displace(path: Path, parked: Path) -> None:
    if not _exists(path):
        return
    parked.parent.mkdir(parents=True, exist_ok=True)
    try:
        path.rename(parked)
    except OSError as exc:
        if exc.errno != errno.EXDEV:
            raise
        _copy(path, parked)
        if _fingerprint(path) != _fingerprint(parked):
            raise ValueError(f"displaced copy mismatch for {path}")
        _sync_tree(parked)
        _sync(parked.parent)
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        else:
            path.unlink()


def _put_back(key: Path, path: Path, parked: Path, staged: Path | None) -> None:
    _displace(path, parked)
    if key in STORES:
        for item in _sidecars(path):
            _displace(item, parked.with_name(item.name))
    if staged is not None:
        staged.replace(path)
    if path.parent.exists():
        _sync(path.parent)


def _restore(args: argparse.Namespace, bundle: Path) -> None:
    inventory = _verify(bundle)
    archived = _members(bundle)
    paths = _layout(args)
    keys = STORES if args.stores_only else MEMBERS
    if APP in keys and inventory[APP]["present"] and APP not in paths:
        raise ValueError("specify --app for the destination app")
    _check_paths(paths, bundle)
    _quiet(paths)
    with ExitStack() as stack:
        staged = {}
        for key in keys:
            if not inventory[key]["present"]:
                continue
            path = paths[key]
            path.parent.mkdir(parents=True, exist_ok=True)
            tmp = stack.enter_context(tempfile.TemporaryDirectory(dir=path.parent))
            target = Path(tmp) / path.name
            _transfer(key, archived, target, paths)
            _sync_tree(target)
            if _describe(key, {**paths, key: target}) != inventory[key]:
                raise ValueError(f"staging mismatch for {key}")
            staged[key] = target

        _quiet(paths)
        stamp = datetime.now(timezone.utc).strftime(STAMP)
        displaced = Path(
            tempfile.mkdtemp(dir=bundle.parent, prefix=f"{bundle.name}.displaced-{stamp}-")
        )
        (displaced / ".source").write_text(bundle.name)
        print(f"Displaced current state to {displaced}", flush=True)
        # Keep the hold until both stores and the installation pass verification.
        batches = (STORES,) if args.stores_only else (STORES_AND_INSTALL, (HOLD,))
        for batch in batches:
            for key in batch:
                if key in paths:
                    _put_back(key, paths[key], displaced / key, staged.get(key))
            for key in batch:
                if _describe(key, paths) != inventory[key]:
                    raise ValueError(f"restore mismatch for {key}")
    print(f"Restored and verified {len(keys)} members, zero store sidecars")


def _retire(bundle: Path) -> None:
    _verify(bundle)
    for path in bundle.parent.glob(f"{bundle.name}.displaced-*"):
        marker = path / ".source"
        if not path.is_symlink() and marker.is_file() and marker.read_text() == bundle.name:
            shutil.rmtree(path)
    shutil.rmtree(bundle)
    print(f"Retired {bundle}")


def main() -> None:
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    snapshot = commands.add_parser("snapshot")
    snapshot.add_argument("--label", required=True)
    restore = commands.add_parser("restore")
    restore.add_argument("--stores-only", action="store_true")
    for action in (snapshot, restore):
        action.add_argument("--home", type=Path)
        action.add_argument("--lf-home", type=Path)
        action.add_argument("--app", type=Path)
    for action in (commands.add_parser("verify"), restore, commands.add_parser("retire")):
        action.add_argument("bundle", type=Path)
    args = parser.parse_args()
    if args.command == "snapshot":
        print(f"Created {_snapshot(args)}")
        print(f"Recorded {len(MEMBERS)} members")
        return
    bundle = args.bundle.parent.resolve() / args.bundle.name
    if args.command == "verify":
        print(f"OK: {len(_verify(bundle))} members verified")
    elif args.command == "restore":
        _restore(args, bundle)
    else:
        _retire(bundle)


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        OSError,
        sqlite3.Error,
        subprocess.SubprocessError,
        KeyError,
        TypeError,
    ) as e:
        sys.exit(f"Rollback failed: {e}")
