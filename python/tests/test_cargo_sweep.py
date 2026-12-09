import fcntl
import os
import shutil
import subprocess
import time
from pathlib import Path

import cargo_sweep as sweep
import pytest

pytestmark = pytest.mark.skipif(shutil.which("cargo") is None, reason="needs cargo")

IDLE = 2 * 3600
# Fixtures elsewhere narrow PATH; cargo needs the one the suite started with.
TOOLS = os.environ["PATH"]


class Project:
    """An offline workspace whose dependency version bump leaves a second generation."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.target = root / "target"
        self.profile = self.target / "debug"
        (root / "dep/src").mkdir(parents=True)
        (root / "app/src").mkdir(parents=True)
        (root / "dep/src/lib.rs").write_text("pub fn f() -> u32 { 1 }\n")
        (root / "app/src/main.rs").write_text('fn main() { println!("{}", dep::f()); }\n')
        (root / "app/Cargo.toml").write_text(
            '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n'
            '[features]\nextra = []\n[dependencies]\ndep = { path = "../dep" }\n'
        )
        self.version("0.1.0")

    def version(self, version: str) -> None:
        (self.root / "dep/Cargo.toml").write_text(
            f'[package]\nname = "dep"\nversion = "{version}"\nedition = "2021"\n'
        )

    def build(self, *args: str) -> str:
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "RUSTFLAGS"))}
        env.update(CARGO_TARGET_DIR=str(self.target), PATH=TOOLS)
        result = subprocess.run(
            [shutil.which("cargo", path=TOOLS), "build", "--offline", *args],
            cwd=self.root / "app",
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        return result.stderr

    def run(self) -> str:
        return subprocess.run(
            [self.profile / "app"], capture_output=True, text=True, check=True
        ).stdout.strip()

    def generations(self, package: str) -> list[Path]:
        return sorted((self.profile / ".fingerprint").glob(f"{package}-*"))

    def require_fingerprints(self) -> None:
        if self.generations("app"):
            return
        assert any(self.profile.glob("build/*/*/fingerprint")), "cargo wrote no fingerprints"
        pytest.skip(
            "this Cargo keeps units under build/<package>/<hash>/; the sweep reads .fingerprint/"
        )

    def age(self, directory: Path, seconds: float = 6 * 3600) -> None:
        """Make one generation's records and outputs look untouched."""
        stamp = time.time() - seconds
        digest = directory.name[-16:]
        for path in [
            *directory.rglob("*"),
            directory,
            *(self.profile / "deps").glob(f"*{digest}*"),
        ]:
            os.utime(path, (stamp, stamp), follow_symlinks=False)

    def sweep(self, held=lambda _: False, apply: bool = True) -> sweep.Plan:
        with sweep.build_lock(self.profile) as locked:
            assert locked
            plan = sweep.plan(self.profile, time.time(), held, idle=IDLE)
            if apply:
                sweep.apply(plan)
        return plan


@pytest.fixture
def project(tmp_path: Path) -> Project:
    project = Project(tmp_path)
    project.build()
    project.version("0.1.1")
    project.build()
    project.require_fingerprints()
    return project


def _older(project: Project, package: str) -> Path:
    first, second = sorted(
        project.generations(package),
        key=lambda path: (path / "invoked.timestamp").stat().st_mtime,
    )
    return first


def test_superseded_generation_goes_and_cargo_stays_correct(project: Project) -> None:
    old = [_older(project, "app"), _older(project, "dep")]
    kept = [p for p in project.generations("app") + project.generations("dep") if p not in old]
    for path in old:
        project.age(path)
    plan = project.sweep()
    assert {unit.directory for unit in plan.units} == set(old)
    assert all(not path.exists() for path in old)
    assert all(path.exists() for path in kept)
    for path in old:
        assert not list((project.profile / "deps").glob(f"*{path.name[-16:]}*"))
    assert (project.profile / "app").is_file()
    # A no-op build stays a no-op, and the binary still runs.
    assert "Compiling" not in project.build()
    assert project.run() == "1"
    # Returning to the swept generation rebuilds it instead of trusting a removed output.
    project.version("0.1.0")
    (project.root / "dep/src/lib.rs").write_text("pub fn f() -> u32 { 2 }\n")
    assert "Compiling dep" in project.build()
    assert project.run() == "2"


def test_recent_or_held_generation_survives(project: Project) -> None:
    old = [_older(project, "app"), _older(project, "dep")]
    project.age(old[0], 3600)  # an hour is inside the idle window
    project.age(old[1])
    plan = project.sweep(lambda path: old[1].name[-16:] in path.name)
    assert not plan.units
    assert all(path.exists() for path in old)


def test_generation_still_referenced_by_a_kept_unit_survives(project: Project) -> None:
    old_dep, old_app = _older(project, "dep"), _older(project, "app")
    # The old app is not idle, so it stays and may still call its dependency fresh.
    project.age(old_dep)
    plan = project.sweep()
    assert not plan.units
    assert plan.kept["still referenced by a kept unit"] == 1
    assert old_dep.exists()
    project.age(old_app)
    assert {unit.directory for unit in project.sweep().units} == {old_dep, old_app}


def test_locked_target_is_left_alone(project: Project) -> None:
    old = _older(project, "dep")
    project.age(old)
    descriptor = os.open(project.profile / ".cargo-build-lock", os.O_RDONLY)
    fcntl.flock(descriptor, fcntl.LOCK_EX)
    try:
        with sweep.build_lock(project.profile) as locked:
            assert not locked
    finally:
        os.close(descriptor)
    with sweep.build_lock(project.profile) as locked:
        assert locked


def test_same_crate_with_other_features_is_a_current_sibling(project: Project) -> None:
    project.build("--features", "extra")
    project.build()
    variants = project.generations("app")
    assert len(variants) == 3
    for path in variants:
        project.age(path)
    plan = project.sweep(apply=False)
    # Features are part of identity: the extra-feature build is not superseded
    # by the plain one, whatever their order.
    assert len(plan.units) <= 1


def test_output_linked_to_a_final_binary_is_kept(project: Project) -> None:
    old = _older(project, "app")
    project.age(old)
    output = next((project.profile / "deps").glob(f"app-{old.name[-16:]}"))
    os.link(output, project.profile / "app-final")
    plan = project.sweep()
    assert old.exists() and output.exists()
    assert old not in {unit.directory for unit in plan.units}


def test_unrecognized_fingerprints_are_kept(project: Project) -> None:
    (project.profile / ".fingerprint/mystery-0123456789abcdef").mkdir()
    assert project.sweep(apply=False).kept["unrecognized fingerprint"] == 1


def test_stale_codegen_leftovers_go_and_recent_ones_stay(project: Project) -> None:
    deps = project.profile / "deps"
    stale = deps / "dep-0123456789abcdef.stale.0.rcgu.o"
    fresh = deps / "dep-0123456789abcdef.fresh.0.rcgu.o"
    for path in (stale, fresh):
        path.write_bytes(b"x" * 4096)
    old = time.time() - 6 * 3600
    os.utime(stale, (old, old))
    project.sweep()
    assert not stale.exists()
    assert fresh.exists()


def test_incremental_directory_goes_only_with_its_superseded_unit(project: Project) -> None:
    old = [_older(project, "app"), _older(project, "dep")]
    for path in old:
        project.age(path)
    incremental = project.profile / "incremental"
    first, second = sorted(incremental.glob("dep-*"))
    # rustc settles an incremental directory just after cargo stamps its unit.
    settled = (old[1] / "invoked.timestamp").stat().st_mtime + 30
    for path in (first, *first.iterdir()):
        os.utime(path, (settled, settled))
    plan = project.sweep()
    assert plan.incremental == [first]
    assert not first.exists() and second.exists()
