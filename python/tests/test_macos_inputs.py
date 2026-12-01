from pathlib import Path

import pytest

from scripts.macos_inputs import (
    JOBS,
    LOOPFLOW_UI_TEST,
    MACOS_PROCESS_TEST,
    SWIFT_TEST,
    affected_jobs,
)

_FILES = {
    "rust/loopflow-execution/src/ops/task.rs": "pub fn run() {}\n",
    "rust/loopflow-execution/src/app_process.rs": '#[cfg(target_os = "macos")]\nfn ps() {}\n',
}


def _jobs(*paths: str) -> set[str]:
    return affected_jobs(list(paths), _FILES.get)


def test_rust_only_change_runs_no_macos_job() -> None:
    assert _jobs("rust/loopflow-execution/src/ops/task.rs", "Cargo.lock", "docs/config.md") == set()


@pytest.mark.parametrize(
    "path",
    [
        "swift/LoopflowMac/WorkModel.swift",
        "swift/LoopflowMobile/RemoteMobileClient.swift",
        "swift/LoopflowiOS/MobileClient.swift",
        "swift/project.yml",
        "swift/GhosttyKitPatches/a",
    ],
)
def test_swift_change_runs_every_swift_job(path: str) -> None:
    assert _jobs(path) == {SWIFT_TEST, LOOPFLOW_UI_TEST}


@pytest.mark.parametrize(
    "path",
    [
        "scripts/loopflow-dev.py",
        "rust/loopflow/build.rs",
        "rust/loopflow-execution/build.rs",
        "rust/loopflow-terminal/build.rs",
        "rust/loopflow-terminal/ghostty-vt.json",
        "rust/loopflow-terminal/ghostty-vt-patches/0004-vt-darwin-runtime.patch",
    ],
)
def test_native_build_changes_run_both_desktop_builds(path: str) -> None:
    assert _jobs(path) == {SWIFT_TEST, LOOPFLOW_UI_TEST}


@pytest.mark.parametrize(
    "path",
    [
        "python/tests/test_desktop_performance.py",
        "scripts/swift_test_limit.py",
        "scripts/check_desktop_launch.py",
    ],
)
def test_wire_fixtures_and_swift_scripts_run_swift_test(path: str) -> None:
    assert _jobs(path) == {SWIFT_TEST}


@pytest.mark.parametrize("file", ["client.rs", "ssh.rs"])
def test_peer_transport_changes_run_two_machine_swift_tests(file: str) -> None:
    assert _jobs(f"rust/loopflow-execution/src/machine/{file}") == {SWIFT_TEST}


@pytest.mark.parametrize(
    "path",
    [
        "tests/fixtures/dto/work_first_entry.json",
        "rust/loopflow-execution/tests/fixtures/dto/server/hello.json",
        "rust/loopflow/src/server/wire.rs",
        "rust/loopflow-execution/src/machine/wire.rs",
        "rust/loopflow-execution/src/machine/mobile.rs",
        "rust/loopflow-execution/src/machine/schema.rs",
        "rust/loopflow-execution/src/read_stream.rs",
        "rust/loopflow-execution/src/read_stream/events.rs",
        "rust/loopflow-execution/src/terminal_holder/wire.rs",
        "rust/loopflow-execution/src/transport/wire.rs",
    ],
)
def test_shared_protocol_changes_reach_desktop_and_ios(path: str) -> None:
    assert _jobs(path) == {SWIFT_TEST, LOOPFLOW_UI_TEST}


@pytest.mark.parametrize(
    "path",
    [
        "rust/loopflow-execution/src/app_process.rs",
        "rust/loopflow-storage/src/copy.rs",
        "rust/loopflow/src/lf/commands/install/published.rs",
    ],
)
def test_macos_rust_runs_the_process_test(path: str) -> None:
    assert _jobs(path) == {MACOS_PROCESS_TEST}


def test_tailscale_discovery_runs_the_native_fixtures() -> None:
    assert MACOS_PROCESS_TEST in _jobs("rust/loopflow/src/server/mobile/tailscale/macos.rs")


@pytest.mark.parametrize("source", ["observe.rs", "observe/fs.rs", "observe/fs/tests.rs"])
def test_filesystem_observation_runs_the_native_fixtures(source: str) -> None:
    path = f"rust/loopflow-execution/src/{source}"
    root = Path(__file__).resolve().parents[2]
    assert affected_jobs([path], lambda name: (root / name).read_text()) == {MACOS_PROCESS_TEST}


def test_deleted_rust_file_without_text_skips_the_process_test() -> None:
    assert _jobs("rust/loopflow-execution/src/gone.rs") == set()


@pytest.mark.parametrize("path", [".github/workflows/ci.yml", "scripts/macos_inputs.py"])
def test_ci_changes_run_every_job(path: str) -> None:
    assert _jobs("docs/config.md", path) == set(JOBS)


@pytest.mark.parametrize("paths", [None, []])
def test_an_unknown_diff_runs_every_job(paths: list[str] | None) -> None:
    assert affected_jobs(paths, _FILES.get) == set(JOBS)
