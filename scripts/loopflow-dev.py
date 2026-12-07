#!/usr/bin/env python3
"""Development commands for the Loopflow Swift app.

Usage:
    uv run python scripts/loopflow-dev.py <command>

Commands:
    setup           Install/check repo dev environment tools
    build           Build the app
    install         Build and install without launching
    test            Build and run tests
    ghostty-build   Build the pinned patched GhosttyKit
    ghostty-vt-build  Build the libghostty-vt archives lf links (--publish uploads)
    grammars-build  Build TreeSitterGrammars.xcframework (--queries copies upstream queries)
    run             Build and launch Loopflow Dev on the live Machine
    run-debug       The same, with stdout visible
    release         Build release .app and .dmg (delegates to release-loopflow.py)
    clean           Remove dev app and reset permissions
    xcode           Open in Xcode
    logs            Tail the app logs

    screenshots     Capture offscreen UI screenshots

Streaming logs (long-running commands):
    ~/.lf/logs/dev/<repo>.loopflow-run-debug.log
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

import boto3
import botocore.exceptions
from app_bundle import install_app_executable
from bundle_version import read_build_revision, read_release_version, stamp_bundle_version

from third_party import download as download_source

REPO_ROOT = Path(__file__).resolve().parent.parent
SWIFT_DIR = REPO_ROOT / "swift"
DEV_APP = Path.home() / "Applications" / "Loopflow Dev.app"
# Dev build runs under its own bundle id so it keeps preferences separate from
# the installed Loopflow app.
DEV_BUNDLE_ID = "com.loopflow.mac.dev"
# Stable self-signed identity used to sign dev builds. Ad-hoc signing (`--sign -`)
# yields a fresh cdhash every build, so the keychain ACL that "Always Allow"
# stays stable across builds and macOS keeps previously granted permissions.
DEV_SIGNING_IDENTITY = "Loopflow Dev"
# The dev app's executable gets its own name so `pgrep -x Loopflow`, Activity
# Monitor and `ps` address the release app without touching Loopflow Dev.
DEV_EXECUTABLE = DEV_APP.stem
LOGIN_KEYCHAIN = Path.home() / "Library" / "Keychains" / "login.keychain-db"
ENV_SETUP = REPO_ROOT / "scripts" / "env-setup.sh"
DEV_LOG_DIR = Path.home() / ".lf" / "logs" / "dev"
LOOPFLOW_STREAM_LOG = DEV_LOG_DIR / f"{REPO_ROOT.name}.loopflow-run-debug.log"
# One pin for the Ghostty revision Desktop's framework and lf's terminal library
# are built from; build.rs reads the same file to fetch and link libghostty-vt.
GHOSTTY_VT_PIN = REPO_ROOT / "rust" / "loopflow-terminal" / "ghostty-vt.json"
GHOSTTY_REVISION = json.loads(GHOSTTY_VT_PIN.read_text())["revision"]
GHOSTTY_ARTIFACT = "GhosttyKit-a60e9e2-lf8.xcframework.zip"
# The tree-sitter grammars Desktop colors with, pinned with their notices.
THIRD_PARTY_MANIFEST = REPO_ROOT / "third_party" / "manifest.json"
GRAMMARS_SCOPE = "TreeSitterGrammars"
GRAMMAR_QUERIES = SWIFT_DIR / "LoopflowMac" / "Grammars"
# Rust target → Zig target for the libghostty-vt archives `lf` links.
GHOSTTY_VT_TARGETS = {
    "aarch64-apple-darwin": "aarch64-macos",
    "x86_64-apple-darwin": "x86_64-macos",
    "x86_64-unknown-linux-gnu": "x86_64-linux-gnu",
    "aarch64-unknown-linux-gnu": "aarch64-linux-gnu",
}


def run(cmd: list[str], cwd: Path | None = None, check: bool = True) -> subprocess.CompletedProcess:
    """Run a command, optionally checking return code."""
    return subprocess.run(cmd, cwd=cwd, check=check)


def run_capture(cmd: list[str], cwd: Path | None = None) -> subprocess.CompletedProcess:
    """Run a command and capture output."""
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)


def run_app_bundle_with_log(open_args: list[str], env: dict[str, str]) -> int:
    """Stream the Dev app's output until it quits."""
    log_path = LOOPFLOW_STREAM_LOG
    log_path.parent.mkdir(parents=True, exist_ok=True)
    open_cmd = ["open", "-W", "--stdout", str(log_path), "--stderr", str(log_path), *open_args]
    with log_path.open("a", encoding="utf-8") as log_file:
        log_file.write(f"\n\n=== {time.strftime('%Y-%m-%d %H:%M:%S')} ===\n")
        log_file.write(f"$ {' '.join(open_cmd)}\n\n")
        log_file.flush()

    tail_process = subprocess.Popen(["tail", "-n", "0", "-F", str(log_path)])
    try:
        return subprocess.run(open_cmd, env=env).returncode
    except KeyboardInterrupt:
        print("\nStopping app...")
        _stop_loopflow_app(DEV_APP)
        return 130
    finally:
        if tail_process.poll() is None:
            tail_process.terminate()
            try:
                tail_process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                tail_process.kill()


def _stop_loopflow_app(app_path: Path) -> None:
    """Quit Loopflow Dev, falling back to killing the app if a modal blocks quit."""
    # A prefix of both `Loopflow Dev` and an older install's `Loopflow`, so an
    # upgrade stops the app it replaces; the bundled `lf` never matches.
    executable = app_path / "Contents" / "MacOS" / "Loopflow"

    run(["osascript", "-e", f'tell application id "{DEV_BUNDLE_ID}" to quit'], check=False)
    if _wait_for_process_exit(str(executable), timeout_seconds=3):
        return

    print("App did not quit cleanly; forcing shutdown...")
    run(["pkill", "-f", str(executable)], check=False)
    _wait_for_process_exit(str(executable), timeout_seconds=2)


def _wait_for_process_exit(pattern: str, timeout_seconds: float) -> bool:
    deadline = time.time() + timeout_seconds
    while time.time() < deadline:
        result = run_capture(["pgrep", "-f", pattern])
        if result.returncode != 0:
            return True
        time.sleep(0.1)
    return False


# --- Swift commands ---


def cmd_setup(install: bool = False, dry_run: bool = False) -> int:
    """Install or check idempotent repo dev environment tooling."""
    if not ENV_SETUP.exists():
        print(f"Error: missing {ENV_SETUP}")
        return 1

    mode = "--install" if install else "--check"
    cmd = [str(ENV_SETUP), mode]
    if dry_run:
        cmd.append("--dry-run")
    return run(cmd, cwd=REPO_ROOT, check=False).returncode


def cmd_build() -> int:
    """Build the app."""
    print("Building Loopflow...")
    return run(["swift", "build"], cwd=SWIFT_DIR, check=False).returncode


def cmd_install() -> int:
    """Build and install the app without opening a live operator surface."""
    result = cmd_build()
    if result != 0:
        return result
    _stop_loopflow_app(DEV_APP)
    _install_dev_app()
    return 0


def cmd_test() -> int:
    """Build and run tests."""
    print("Building and testing...")
    result = run(["swift", "build"], cwd=SWIFT_DIR, check=False)
    if result.returncode != 0:
        return result.returncode
    return run(["swift", "test"], cwd=SWIFT_DIR, check=False).returncode


def _normalize_ghostty_library(framework: Path) -> None:
    """Give SwiftPM the static-library basename it requires."""
    manifest = framework / "Info.plist"
    info = plistlib.loads(manifest.read_bytes())
    for library in info["AvailableLibraries"]:
        directory = framework / library["LibraryIdentifier"]
        original = library["LibraryPath"]
        name = "libghostty.a"
        if original != name:
            (directory / original).rename(directory / name)
        library["LibraryPath"] = name
        library["BinaryPath"] = name
    manifest.write_bytes(plistlib.dumps(info))


def _strip_ghostty_debug_info(framework: Path) -> None:
    """Ghostty strips its own Zig code in ReleaseFast; its C++ dependencies (glslang,
    SPIRV-Cross) keep DWARF, about 80% of each slice. Apps never ship it: the linker
    leaves DWARF out of the executable.
    """
    for library in plistlib.loads((framework / "Info.plist").read_bytes())["AvailableLibraries"]:
        path = framework / library["LibraryIdentifier"] / library["LibraryPath"]
        subprocess.run(["xcrun", "strip", "-S", str(path)], check=True)


def cmd_ghostty_build() -> int:
    """Build the pinned GhosttyKit with Loopflow's small embedder patch."""
    build_root = SWIFT_DIR / ".build" / "ghostty-kit"
    local_framework = SWIFT_DIR / ".build" / "local" / "GhosttyKit.xcframework"
    artifact = SWIFT_DIR / ".build" / "artifacts" / GHOSTTY_ARTIFACT
    source = _download_ghostty_source(build_root)

    if (code := _apply_patches(source, SWIFT_DIR / "GhosttyKitPatches")) != 0:
        return code

    # Patch behavior, the protocol parser it consumes, and the exported action ABI.
    result = run(
        [
            "zig",
            "build",
            "test",
            "-Dtest-filter=command",
            "-Dtest-filter=bounded text",
            "-Dtest-filter=semantic prompt",
            "-Dtest-filter=execCommand",
            "-Dtest-filter=program status",
            "-Dtest-filter=OSC 7501",
            "-Dtest-filter=ghostty.h Action.Key",
            "-Dtest-filter=c_get:",
            "-Dtest-filter=terminal contrast",
            "-Dtest-filter=terminal feedback",
            "-Dtest-filter=renderer.cell",
            "-Dtest-filter=external io",
        ],
        cwd=source,
        check=False,
    )
    if result.returncode != 0:
        return result.returncode

    result = run(
        [sys.executable, str(REPO_ROOT / "scripts" / "check_ghostty_shaders.py"), str(source)],
        check=False,
    )
    if result.returncode != 0:
        return result.returncode

    result = run(
        ["zig", "build", "-Doptimize=ReleaseFast", "-Demit-macos-app=false", "-Di18n=false"],
        cwd=source,
        check=False,
    )
    if result.returncode != 0:
        return result.returncode

    if local_framework.exists():
        shutil.rmtree(local_framework)
    local_framework.parent.mkdir(parents=True, exist_ok=True)
    result = run(
        ["ditto", str(source / "macos" / "GhosttyKit.xcframework"), str(local_framework)],
        check=False,
    )
    if result.returncode != 0:
        return result.returncode

    _normalize_ghostty_library(local_framework)
    _strip_ghostty_debug_info(local_framework)
    run(
        [
            sys.executable,
            str(REPO_ROOT / "scripts/third_party.py"),
            "package",
            str(local_framework),
            "--scope",
            "GhosttyKit",
        ]
    )

    artifact.parent.mkdir(parents=True, exist_ok=True)
    artifact.unlink(missing_ok=True)
    result = run(
        [
            "ditto",
            "-c",
            "-k",
            "--sequesterRsrc",
            "--keepParent",
            str(local_framework),
            str(artifact),
        ],
        check=False,
    )
    if result.returncode != 0:
        return result.returncode

    run(
        [sys.executable, str(REPO_ROOT / "scripts/third_party.py"), "verify-archive", str(artifact)]
    )
    checksum = run_capture(["swift", "package", "compute-checksum", str(artifact)])
    if checksum.returncode != 0:
        print(checksum.stderr, file=sys.stderr)
        return checksum.returncode
    print(f"Artifact: {artifact}")
    print(f"SwiftPM checksum: {checksum.stdout.strip()}")
    return 0


def _grammar_components() -> list[dict]:
    manifest = json.loads(THIRD_PARTY_MANIFEST.read_text())
    return [c for c in manifest["components"] if c["scope"] == GRAMMARS_SCOPE]


def _extract_grammar_source(component: dict, build_root: Path) -> Path:
    """The component's source tree, with a single top-level directory stripped."""
    archive = download_source(component["source"], REPO_ROOT / ".lf/tmp/third-party")
    root = build_root / component["id"]
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    with tarfile.open(archive) as source:
        source.extractall(root, filter="data")
    entries = [p for p in root.iterdir() if p.name != "pax_global_header"]
    return entries[0] if len(entries) == 1 and entries[0].is_dir() else root


def _compile_grammar(name: str, source: Path, objects: Path) -> list[Path]:
    built = []
    for file in ["parser.c", "scanner.c"]:
        if not (source / file).is_file():
            continue
        output = objects / f"{name}-{Path(file).stem}.o"
        command = ["xcrun", "clang", "-c", "-Os", "-std=c11", "-w", "-arch", "arm64"]
        command += ["-mmacosx-version-min=26.0", "-I", str(source), str(source / file), "-o"]
        run([*command, str(output)])
        built.append(output)
    return built


def cmd_grammars_build(queries: bool = False) -> int:
    """Build every pinned grammar into one static xcframework the app links."""
    build_root = SWIFT_DIR / ".build" / "grammars"
    local_framework = SWIFT_DIR / ".build" / "local" / "TreeSitterGrammars.xcframework"
    objects = build_root / "objects"
    include = build_root / "include"
    for directory in [objects, include]:
        if directory.exists():
            shutil.rmtree(directory)
        directory.mkdir(parents=True)

    names = []
    built: list[Path] = []
    for component in _grammar_components():
        root = _extract_grammar_source(component, build_root)
        for grammar in component["grammars"]:
            print(f"Compiling {grammar['name']}...", flush=True)
            built += _compile_grammar(grammar["name"], root / grammar["path"], objects)
            names.append(grammar["name"])
            if queries and "queries" in grammar:
                destination = GRAMMAR_QUERIES / grammar["name"]
                destination.mkdir(parents=True, exist_ok=True)
                for query in (root / grammar["queries"]).glob("highlights*.scm"):
                    shutil.copyfile(query, destination / query.name)

    library = build_root / "libTreeSitterGrammars.a"
    library.unlink(missing_ok=True)
    run(["xcrun", "libtool", "-static", "-o", str(library), *map(str, built)])
    declarations = "".join(f"const TSLanguage *tree_sitter_{n}(void);\n" for n in names)
    (include / "TreeSitterGrammars.h").write_text(
        "#pragma once\n\ntypedef struct TSLanguage TSLanguage;\n\n" + declarations
    )
    (include / "module.modulemap").write_text(
        'module TreeSitterGrammars {\n    header "TreeSitterGrammars.h"\n    export *\n}\n'
    )
    if local_framework.exists():
        shutil.rmtree(local_framework)
    local_framework.parent.mkdir(parents=True, exist_ok=True)
    run(
        ["xcodebuild", "-create-xcframework", "-library", str(library), "-headers", str(include)]
        + ["-output", str(local_framework)]
    )
    run(
        [sys.executable, str(REPO_ROOT / "scripts/third_party.py"), "package"]
        + [str(local_framework), "--scope", GRAMMARS_SCOPE]
    )

    artifact = SWIFT_DIR / ".build" / "artifacts" / "TreeSitterGrammars.xcframework.zip"
    artifact.parent.mkdir(parents=True, exist_ok=True)
    artifact.unlink(missing_ok=True)
    run(["ditto", "-c", "-k", "--keepParent", str(local_framework), str(artifact)])
    checksum = run_capture(["swift", "package", "compute-checksum", str(artifact)])
    print(f"{len(names)} grammars in {local_framework}")
    print(f"Artifact: {artifact}")
    print(f"SwiftPM checksum: {checksum.stdout.strip()}")
    return checksum.returncode


def _download_ghostty_source(build_root: Path) -> Path:
    """Extract the pinned upstream Ghostty revision under build_root."""
    source = build_root / f"ghostty-{GHOSTTY_REVISION}"
    archive = build_root / "source.tar.gz"
    if build_root.exists():
        shutil.rmtree(build_root)
    build_root.mkdir(parents=True)
    url = f"https://github.com/ghostty-org/ghostty/archive/{GHOSTTY_REVISION}.tar.gz"
    print(f"Downloading Ghostty {GHOSTTY_REVISION}...")
    with urllib.request.urlopen(url) as response, archive.open("wb") as output:
        shutil.copyfileobj(response, output)
    with tarfile.open(archive) as source_archive:
        source_archive.extractall(build_root, filter="data")
    return source


def _apply_patches(source: Path, patches: Path) -> int:
    for patch in sorted(patches.glob("*.patch")):
        print(f"Applying {patch.name}...")
        with patch.open("rb") as patch_input:
            result = subprocess.run(
                ["patch", "--batch", "--forward", "-p1"],
                cwd=source,
                stdin=patch_input,
                check=False,
            )
        if result.returncode != 0:
            return result.returncode
    return 0


def _zig_0_16() -> str:
    """The Zig the pinned Ghostty revision builds with: `LOOPFLOW_ZIG` or `zig` on PATH."""
    zig = os.environ.get("LOOPFLOW_ZIG") or shutil.which("zig")
    if not zig:
        raise SystemExit("zig 0.16 is required: install it and set LOOPFLOW_ZIG or PATH")
    version = run_capture([zig, "version"]).stdout.strip()
    if not version.startswith("0.16."):
        raise SystemExit(f"{zig} is Zig {version}; the pinned Ghostty needs 0.16.x")
    return zig


def cmd_ghostty_vt_build(publish: bool = False) -> int:
    """Cross-compile the libghostty-vt archives `lf` links, one per release target."""
    pin = json.loads(GHOSTTY_VT_PIN.read_text())
    zig = _zig_0_16()
    build_root = SWIFT_DIR / ".build" / "ghostty-vt"
    source = _download_ghostty_source(build_root)
    if (code := _apply_patches(source, GHOSTTY_VT_PIN.parent / "ghostty-vt-patches")) != 0:
        return code
    # Prove each formatter patch before producing archives.
    for test_filter in (
        "hyperlink",
        "TerminalFormatter vt with palette",
        "Screen vt with kitty",
        "Terminal vt with",
    ):
        result = run(
            [
                zig,
                "build",
                "test-lib-vt",
                "-Demit-lib-vt=true",
                "-Dsimd=false",
                f"-Dtest-filter={test_filter}",
            ],
            cwd=source,
            check=False,
        )
        if result.returncode != 0:
            return result.returncode
    artifacts = SWIFT_DIR / ".build" / "artifacts"
    artifacts.mkdir(parents=True, exist_ok=True)
    for rust_target, zig_target in GHOSTTY_VT_TARGETS.items():
        prefix = build_root / "out" / rust_target
        print(f"Building libghostty-vt for {rust_target}...")
        result = run(
            [
                zig,
                "build",
                "-Demit-lib-vt=true",
                "-Demit-xcframework=false",
                "-Dsimd=false",
                "-Dcpu=baseline",
                "-Dstrip=true",
                # The owner needs the terminal, its snapshot codec and the VT
                # formatter; a selection restricts the formatter to a row range.
                "-Dvt-features=-all,+snapshot,+formatter,+selection",
                "-Doptimize=ReleaseFast",
                f"-Dtarget={zig_target}",
                "--prefix",
                str(prefix),
            ],
            cwd=source,
            check=False,
        )
        if result.returncode != 0:
            return result.returncode
        name = f"libghostty-vt-{pin['revision'][:7]}-{pin['artifact']}-{rust_target}.tar.gz"
        archive = artifacts / name
        _write_ghostty_vt_archive(archive, prefix, source)
        pin["sha256"][rust_target] = hashlib.sha256(archive.read_bytes()).hexdigest()
        print(f"Artifact: {archive}\nSHA-256: {pin['sha256'][rust_target]}")
        if publish:
            pin["sha256"][rust_target] = _publish_ghostty_vt_archive(
                archive, name, pin["sha256"][rust_target], pin["base_url"]
            )
    GHOSTTY_VT_PIN.write_text(json.dumps(pin, indent=2) + "\n")
    print(f"Pinned checksums in {GHOSTTY_VT_PIN}")
    return 0


def _write_ghostty_vt_archive(archive: Path, prefix: Path, source: Path) -> None:
    """Normalize archive metadata; Zig output itself is not byte-reproducible."""

    def _normalize(info: tarfile.TarInfo) -> tarfile.TarInfo:
        info.mtime = 0
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    with (
        archive.open("wb") as raw,
        gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed,
        tarfile.open(fileobj=compressed, mode="w") as output,
    ):
        output.add(prefix / "lib" / "libghostty-vt.a", arcname="libghostty-vt.a", filter=_normalize)
        output.add(prefix / "include" / "ghostty", arcname="include/ghostty", filter=_normalize)
        output.add(source / "LICENSE", arcname="LICENSE", filter=_normalize)


def _publish_ghostty_vt_archive(archive: Path, name: str, sha256: str, base_url: str) -> str:
    """Publish an immutable archive, retaining an existing name's checksum."""
    # Check the bucket directly: the edge caches misses for four hours and
    # published names for a year. Changed patches or flags need a new artifact.
    bucket = boto3.client(
        "s3",
        endpoint_url=f"https://{os.environ['R2_ACCOUNT_ID'].strip()}.r2.cloudflarestorage.com",
        aws_access_key_id=os.environ["R2_ACCESS_KEY_ID"].strip(),
        aws_secret_access_key=os.environ["R2_SECRET_ACCESS_KEY"].strip(),
        region_name="auto",
    )
    try:
        stored = bucket.head_object(Bucket="bin", Key=name)["Metadata"].get("sha256")
    except botocore.exceptions.ClientError as error:
        if error.response["Error"]["Code"] != "404":
            raise
        stored = None
    else:
        stored = (
            stored
            or hashlib.sha256(bucket.get_object(Bucket="bin", Key=name)["Body"].read()).hexdigest()
        )
    if stored is not None:
        print(f"Already published {base_url}/{name}; keeping its SHA-256 {stored}")
        return stored
    print(f"Uploading {name} to R2...")
    bucket.upload_file(
        str(archive),
        "bin",
        name,
        ExtraArgs={
            "ContentType": "application/gzip",
            "CacheControl": "public, max-age=31536000, immutable",
            "Metadata": {"sha256": sha256},
        },
    )
    # A query string keeps the read-back off the edge cache; the bucket ignores it.
    request = urllib.request.Request(
        f"{base_url}/{name}?sha256={sha256}", headers={"User-Agent": "loopflow-dev"}
    )
    with urllib.request.urlopen(request) as response:
        published = hashlib.sha256(response.read()).hexdigest()
    if published != sha256:
        raise SystemExit(f"{name} read back with SHA-256 {published}, built {sha256}")
    print(f"Published {base_url}/{name}")
    return sha256


def cmd_run(repo: Path = REPO_ROOT, debug: bool = False) -> int:
    result = cmd_install()
    if result != 0:
        return result

    print("Opening the Machine.", flush=True)
    open_args = [
        "-n",
        "--env",
        f"LOOPFLOW_DEV_WAVE_REPO={repo}",
        str(DEV_APP),
        "--args",
        "--repo",
        str(repo),
    ]
    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}
    if debug:
        print(f"Logs: {Path.home()}/.lf/logs/lf.log (exits: lf doctor)")
        print("Telemetry dashboard: Go → Telemetry (⌘1)")
        print("Review checklist:")
        print("  1. Select a Wave: inspect its plan, Tasks and Runs.")
        print("  2. Open a Task Session and check that its terminal survives navigation.")
        print("  3. Verify Task conditions and PR delivery in lf work show.")
        print(f"Stream log: {LOOPFLOW_STREAM_LOG} (Ctrl+C to quit)")
        return run_app_bundle_with_log(open_args, env)
    return subprocess.run(["open", *open_args], env=env).returncode


def cmd_release() -> int:
    """Build release .app and .dmg. Delegates to scripts/release-loopflow.py."""
    script = REPO_ROOT / "scripts" / "release-loopflow.py"
    result = run([sys.executable, str(script)], check=False)
    return result.returncode


def cmd_clean() -> int:
    """Remove dev app and reset permissions."""
    print("Removing dev app...")
    if DEV_APP.exists():
        shutil.rmtree(DEV_APP)

    print("Resetting Accessibility permissions...")
    run(["tccutil", "reset", "Accessibility", DEV_BUNDLE_ID], check=False)
    print("Resetting Automation permissions...")
    run(["tccutil", "reset", "AppleEvents", DEV_BUNDLE_ID], check=False)
    print("Resetting Microphone permissions...")
    run(["tccutil", "reset", "Microphone", DEV_BUNDLE_ID], check=False)
    print("Done. Next run will require re-granting permissions.")
    return 0


def cmd_xcode() -> int:
    """Open in Xcode."""
    print("Opening in Xcode...")
    return run(["open", str(SWIFT_DIR / "LoopflowSwift.xcodeproj")], check=False).returncode


def cmd_logs() -> int:
    """Tail the app logs."""
    log_dir = Path.home() / "Library" / "Logs" / "Loopflow"
    if log_dir.exists():
        logs = list(log_dir.glob("*.log"))
        if logs:
            return run(["tail", "-f"] + [str(log) for log in logs], check=False).returncode
    print("No logs yet. Run the app first.")
    return 1


def _find_stable_signing_identity() -> str | None:
    """Pick a stable codesigning identity already in the keychain.

    Prefers our dedicated dev cert, then a real Apple identity (what Xcode uses
    for local debug builds). Any of these keeps the cdhash constant across
    builds so the connection-token ACL persists. Returns None if none exist.
    """
    result = run_capture(["security", "find-identity", "-v", "-p", "codesigning"])
    names = []
    for line in result.stdout.splitlines():
        start = line.find('"')
        end = line.rfind('"')
        if start != -1 and end > start:
            names.append(line[start + 1 : end])

    for preferred in (DEV_SIGNING_IDENTITY, "Apple Development", "Developer ID Application"):
        for name in names:
            if name.startswith(preferred):
                return name
    return names[0] if names else None


def _create_dev_signing_identity() -> None:
    """Create a stable, trusted self-signed code-signing identity.

    Fallback for machines with no Apple developer identity. The cert must be
    trusted for code signing or `codesign` and `find-identity` won't accept it;
    the trust skill may raise a one-time authorization dialog.
    """
    print(f'Creating stable dev signing identity "{DEV_SIGNING_IDENTITY}"...')
    p12_password = "loopflow-dev"  # transient; only unlocks the export archive
    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        config = tmp_dir / "cert.conf"
        key = tmp_dir / "key.pem"
        cert = tmp_dir / "cert.pem"
        p12 = tmp_dir / "identity.p12"
        config.write_text(
            "[req]\n"
            "distinguished_name = dn\n"
            "x509_extensions = v3\n"
            "prompt = no\n"
            "[dn]\n"
            f"CN = {DEV_SIGNING_IDENTITY}\n"
            "[v3]\n"
            "basicConstraints = critical,CA:false\n"
            "keyUsage = critical,digitalSignature\n"
            "extendedKeyUsage = critical,codeSigning\n"
        )
        run(
            [
                "openssl",
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                str(key),
                "-out",
                str(cert),
                "-days",
                "3650",
                "-config",
                str(config),
                "-extensions",
                "v3",
            ]
        )
        # An empty p12 password trips a MAC-verification failure in macOS'
        # `security import`, so use a transient one.
        run(
            [
                "openssl",
                "pkcs12",
                "-export",
                "-inkey",
                str(key),
                "-in",
                str(cert),
                "-out",
                str(p12),
                "-name",
                DEV_SIGNING_IDENTITY,
                "-passout",
                f"pass:{p12_password}",
            ]
        )
        # -A lets any app (incl. codesign) use the private key without an access
        # prompt. Importing into the already-unlocked login keychain is
        # non-interactive.
        run(
            [
                "security",
                "import",
                str(p12),
                "-k",
                str(LOGIN_KEYCHAIN),
                "-P",
                p12_password,
                "-A",
            ]
        )
        # Trust the cert for code signing so codesign/find-identity accept it.
        run(
            [
                "security",
                "add-trusted-cert",
                "-r",
                "trustRoot",
                "-p",
                "codeSign",
                "-k",
                str(LOGIN_KEYCHAIN),
                str(cert),
            ]
        )


def _ensure_dev_signing_identity() -> str:
    identity = _find_stable_signing_identity()
    if identity is None:
        _create_dev_signing_identity()
        identity = _find_stable_signing_identity()
    if identity is None:
        raise RuntimeError("Failed to create a dev signing identity")
    return identity


def _install_dev_app() -> None:
    """Install debug build to stable location for permissions persistence."""
    app_dir = DEV_APP / "Contents"
    # Replace the previous bundle contents, including older bundled helpers and agents.
    if app_dir.exists():
        shutil.rmtree(app_dir)
    (app_dir / "Resources").mkdir(parents=True)

    plist = app_dir / "Info.plist"
    info = plistlib.loads((SWIFT_DIR / "LoopflowMac" / "Info.plist").read_bytes())
    info.update(
        CFBundleIdentifier=DEV_BUNDLE_ID,
        CFBundleExecutable=DEV_EXECUTABLE,
        CFBundleName=DEV_EXECUTABLE,
        CFBundleDisplayName=DEV_EXECUTABLE,
    )
    plist.write_bytes(plistlib.dumps(info))
    stamp_bundle_version(plist, read_release_version(REPO_ROOT), read_build_revision(REPO_ROOT))
    install_app_executable(SWIFT_DIR / ".build" / "debug", plist, app_dir)
    shutil.copy(SWIFT_DIR / "LoopflowMac" / "AppIcon.icns", app_dir / "Resources")

    run(
        [
            sys.executable,
            str(REPO_ROOT / "scripts/third_party.py"),
            "package",
            str(app_dir / "Resources"),
        ]
    )

    identity = _ensure_dev_signing_identity()
    entitlements = SWIFT_DIR / "LoopflowMac" / "Loopflow.entitlements"
    codesign_cmd = ["codesign", "--force", "--deep", "--sign", identity]
    if entitlements.exists():
        codesign_cmd += ["--entitlements", str(entitlements)]
    codesign_cmd.append(str(DEV_APP))
    run(codesign_cmd)


def _build_lf() -> Path:
    """Build the helper used by Xcode bundles and private test Machines."""
    target_dir = REPO_ROOT / "target" / "dev-app-control"
    cargo_cmd = [
        "/usr/bin/env",
        "LOOPFLOW_BUILD_PROVENANCE=development",
        "cargo",
        "build",
        "--locked",
        "--bin",
        "lf",
        "--target-dir",
        str(target_dir),
    ]
    run(cargo_cmd, cwd=REPO_ROOT)
    source = target_dir / "debug" / "lf"
    if not source.exists():
        raise RuntimeError(f"Missing built binary: {source}")
    return source


def cmd_prepare_control_tools() -> int:
    """Prepare the same control binary the app verifies and copies."""
    _build_lf()
    return 0


def cmd_bundle_control_tools(output: Path) -> int:
    """Build control tools into an Xcode app bundle."""
    output.mkdir(parents=True, exist_ok=True)
    agents = output.parent / "Library/LaunchAgents"
    shutil.copytree(SWIFT_DIR / "LaunchAgents", agents, dirs_exist_ok=True)
    shutil.copy(_build_lf(), output / "lf")
    return 0


# --- Screenshots ---


def cmd_screenshots(output: Path, themes: str | None = None, skip_build: bool = False) -> int:
    """Capture the Swift fixture views without opening an app or connecting to a Machine."""
    env = {name: value for name, value in os.environ.items() if not name.startswith("LF_")}
    env.pop("LOOPFLOW_SNAPSHOT_THEMES", None)
    if themes is not None:
        env["LOOPFLOW_SNAPSHOT_THEMES"] = themes
    already_headless = env.get("LOOPFLOW_DESKTOP_ISOLATED") == "1"
    if not skip_build:
        build_command = ["swift", "build", "--build-tests", "--package-path", str(SWIFT_DIR)]
        if already_headless:
            build_command.append("--disable-sandbox")
        build = subprocess.run(
            build_command,
            cwd=REPO_ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
        )
        if build.returncode:
            return build.returncode

    capture = [
        "swift",
        "test",
        "--skip-build",
        "--disable-sandbox",
        "--disable-xctest",
        "--package-path",
        str(SWIFT_DIR),
        "--filter",
        "OffscreenSnapshotHarnessTests/captureRequestedSnapshots",
    ]
    if not already_headless:
        capture = [
            sys.executable,
            str(REPO_ROOT / "scripts/test_network.py"),
            "--desktop",
            *capture,
        ]

    # Publish only files created by this run. A skipped test must fail even
    # when the output directory already holds a previous capture.
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".capture-", dir=output) as directory:
        staging = Path(directory)
        env["LOOPFLOW_SNAPSHOT_OUTPUT_DIR"] = str(staging.resolve())
        result = subprocess.run(capture, cwd=REPO_ROOT, env=env, stdin=subprocess.DEVNULL)
        if result.returncode:
            return result.returncode

        pngs = sorted(staging.glob("*.png"))
        files = [*pngs, staging / "manifest.json"]
        if not pngs or any(not path.is_file() or path.stat().st_size == 0 for path in files):
            print("Screenshot capture did not produce PNGs and a manifest.", file=sys.stderr)
            return 1
        for path in files:
            destination = output / path.name
            path.replace(destination)
            print(destination)
    return 0


# --- Main ---


COMMANDS = {
    "setup": (cmd_setup, "Install/check repo dev environment tools"),
    "build": (cmd_build, "Build the app"),
    "install": (cmd_install, "Build and install without launching"),
    "test": (cmd_test, "Build and run tests"),
    "ghostty-build": (cmd_ghostty_build, "Build the pinned patched GhosttyKit"),
    "ghostty-vt-build": (cmd_ghostty_vt_build, "Build the libghostty-vt archives lf links"),
    "grammars-build": (cmd_grammars_build, "Build the tree-sitter grammars Desktop colors with"),
    "run": (cmd_run, "Build and launch the app"),
    "run-debug": (cmd_run, "Build and run with stdout visible"),
    "release": (cmd_release, "Build release .app and .dmg"),
    "clean": (cmd_clean, "Remove dev app and reset permissions"),
    "xcode": (cmd_xcode, "Open in Xcode"),
    "logs": (cmd_logs, "Tail the app logs"),
    "bundle-control-tools": (
        cmd_bundle_control_tools,
        "Build control tools into an app bundle",
    ),
    "prepare-control-tools": (cmd_prepare_control_tools, "Prepare control tools"),
    "screenshots": (cmd_screenshots, "Capture offscreen UI screenshots"),
}


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Development commands for Loopflow",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    subparsers = parser.add_subparsers(dest="command", metavar="command")

    for name, (func, help_text) in COMMANDS.items():
        sub = subparsers.add_parser(name, help=help_text)
        if name == "run-debug":
            sub.add_argument(
                "--repo",
                type=lambda p: Path(p).expanduser().resolve(),
                default=REPO_ROOT,
                help="Repo the app opens on launch (default: this checkout)",
            )
        if name == "screenshots":
            sub.add_argument("--themes", help="Comma-separated bundled theme names")
            sub.add_argument(
                "--output",
                type=lambda p: Path(p).expanduser().resolve(),
                default=REPO_ROOT / ".lf/scratch/screenshots",
                help="Destination directory (default: .lf/scratch/screenshots)",
            )
            sub.add_argument("--skip-build", action="store_true", help="Reuse the Swift test build")
        if name == "ghostty-vt-build":
            sub.add_argument(
                "--publish",
                action="store_true",
                help="upload each archive to bin.loopflow.studio (R2 credentials from Doppler)",
            )
        if name == "grammars-build":
            sub.add_argument(
                "--queries",
                action="store_true",
                help="overwrite swift/LoopflowMac/Grammars with each grammar's upstream highlights",
            )
        if name == "setup":
            sub.add_argument(
                "--install",
                action="store_true",
                help="install missing tools (default is check-only)",
            )
            sub.add_argument(
                "--dry-run",
                action="store_true",
                help="print what would be installed",
            )
        if name == "bundle-control-tools":
            sub.add_argument(
                "--output",
                type=lambda p: Path(p).expanduser().resolve(),
                required=True,
                help="Contents/MacOS directory that receives lf",
            )
    args = parser.parse_args()

    if not args.command:
        parser.print_help()
        return 0

    func, _ = COMMANDS[args.command]
    if args.command == "run-debug":
        return func(repo=args.repo, debug=True)
    if args.command == "setup":
        return func(install=args.install, dry_run=args.dry_run)
    if args.command == "bundle-control-tools":
        return func(output=args.output)
    if args.command == "ghostty-vt-build":
        return func(publish=args.publish)
    if args.command == "grammars-build":
        return func(queries=args.queries)
    if args.command == "screenshots":
        return func(output=args.output, themes=args.themes, skip_build=args.skip_build)
    return func()


if __name__ == "__main__":
    sys.exit(main())
