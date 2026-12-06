"""Exercise signed service registration, optionally hosting a disposable Work proof."""

import argparse
import hashlib
import json
import os
import plistlib
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LSREGISTER = (
    "/System/Library/Frameworks/CoreServices.framework/"
    "Frameworks/LaunchServices.framework/Support/lsregister"
)

PROBE = r"""
#import <Foundation/Foundation.h>
#import <ServiceManagement/ServiceManagement.h>
#include <stdio.h>
#include <unistd.h>
#include <string.h>
int lf_server_register(const char *, const char *, bool, char *, size_t);
int perform(int argc, const char **argv) {
    @autoreleasepool {
        if (argc < 3) return 2;
        if (!strcmp(argv[1], "serve")) {
            FILE *file = fopen(argv[2], "w");
            fprintf(file, "%d", getpid()); fclose(file);
            while (1) pause();
        }
        if (!strcmp(argv[1], "status")) {
            SMAppService *service = [SMAppService agentServiceWithPlistName:
                [NSString stringWithUTF8String:argv[2]]];
            switch (service.status) {
                case SMAppServiceStatusNotRegistered: puts("NotRegistered"); break;
                case SMAppServiceStatusEnabled: puts("Enabled"); break;
                case SMAppServiceStatusRequiresApproval: puts("RequiresApproval"); break;
                case SMAppServiceStatusNotFound: puts("NotFound"); break;
                default: printf("Unknown (%ld)\n", (long)service.status); break;
            }
            fflush(stdout);
            return 0;
        }
        if (!strcmp(argv[1], "remove")) {
            NSError *error = nil;
            SMAppService *service = [SMAppService agentServiceWithPlistName:
                [NSString stringWithUTF8String:argv[2]]];
            BOOL ok = [service unregisterAndReturnError:&error];
            if (!ok) fprintf(stderr, "%s\n", error.localizedDescription.UTF8String);
            return ok ? 0 : 1;
        }
        if (!strcmp(argv[1], "replace") && argc >= 4 && argv[3][0]) {
            NSString *helper = [NSBundle.mainBundle.bundlePath
                stringByAppendingPathComponent:@"Contents/MacOS/lf"];
            NSString *pending = [helper stringByAppendingString:@".replacement"];
            NSError *copyError = nil;
            NSString *source = [NSString stringWithUTF8String:argv[3]];
            if (![NSFileManager.defaultManager copyItemAtPath:source
                    toPath:pending error:&copyError]) {
                fprintf(stderr, "Cannot stage helper: %s\n",
                    copyError.localizedDescription.UTF8String);
                return 1;
            }
            if (rename(pending.fileSystemRepresentation, helper.fileSystemRepresentation)) {
                perror("Cannot replace helper"); return 1;
            }
        }
        char error[1024] = {0};
        int code = lf_server_register(
            argv[2], !strcmp(argv[1], "migrate") ? argv[3] : NULL,
            !strcmp(argv[1], "replace") || !strcmp(argv[1], "migrate"), error, sizeof(error));
        if (code) fprintf(stderr, "%s\n", error);
        return code;
    }
}
int main(int argc, const char **argv) {
    int code = perform(argc, argv);
    if (argc == 5) {
        FILE *file = fopen(argv[4], "w");
        if (!file) { perror("Cannot record registrar result"); return 2; }
        fprintf(file, "%d", code); fclose(file);
    }
    return code;
}
"""


def _run(*args: str) -> None:
    subprocess.run(args, check=True, stdin=subprocess.DEVNULL, capture_output=True, text=True)


def _probe(executable: Path, action: str, plist: str, candidate: Path | str | None = None) -> str:
    bundle = executable.parent.parent.parent
    result = bundle.parent / "probe-result"
    log = bundle.parent / "probe.log"
    result.unlink(missing_ok=True)
    log.unlink(missing_ok=True)
    # LaunchServices gives the signed app its own execution identity. A child of
    # the test runner cannot act as the app's updater under App Management.
    _run(
        "open",
        "-n",
        "--stdout",
        str(log),
        "--stderr",
        str(log),
        str(bundle),
        "--args",
        action,
        plist,
        str(candidate) if candidate else "",
        str(result),
    )
    # A short-lived updater may exit before `open -W` installs its process
    # watch. Its own result records completion without that launch/wait race.
    deadline = time.monotonic() + 30
    outcome = ""
    while time.monotonic() < deadline:
        outcome = result.read_text() if result.exists() else ""
        if outcome:
            break
        time.sleep(0.05)
    diagnostic = log.read_text().strip() if log.exists() else ""
    if outcome != "0":
        raise RuntimeError(diagnostic or f"Registrar did not succeed: {outcome or 'no result'}")
    return diagnostic


def _pid(path: Path, prior: str | None = None) -> str:
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        value = path.read_text() if path.exists() else ""
        if value and value != prior:
            return value
        time.sleep(0.05)
    raise RuntimeError("Registered bundled helper did not become ready")


def _job_loaded(target: str) -> bool:
    return (
        subprocess.run(["launchctl", "print", target], capture_output=True, check=False).returncode
        == 0
    )


def _bootout(target: str) -> None:
    _run("launchctl", "bootout", target)
    deadline = time.monotonic() + 10
    while _job_loaded(target):
        if time.monotonic() >= deadline:
            raise RuntimeError("Bootout left the proof job loaded")
        time.sleep(0.05)


def _probe_bootout(executable: Path, plist: str, target: str, pid_file: Path, prior: str) -> str:
    _bootout(target)
    status = _probe(executable, "status", plist)
    print(f"SMAppService.status after bootout: {status}", flush=True)
    _probe(executable, "register", plist)
    if _job_loaded(target):
        prior = _pid(pid_file, prior)
        print("Registration with replace=false restarted the helper.", flush=True)
        _bootout(target)
    else:
        print(
            "Registration with replace=false returned success without loading the helper.",
            flush=True,
        )
    _probe(executable, "replace", plist)
    current = _pid(pid_file, prior)
    print("Registration with replace=true restarted the helper.", flush=True)
    return current


def _ready(executable: Path, env: dict[str, str]) -> str:
    with executable.open("rb") as file:
        sha = hashlib.file_digest(file, "sha256").hexdigest()
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        result = subprocess.run(
            [executable, "server", "status"], env=env, check=True, capture_output=True, text=True
        )
        status = json.loads(result.stdout)
        if status["ready"] and status["executable_sha256"] == sha:
            return status["instance"]
        time.sleep(0.05)
    raise RuntimeError("Prior executable did not answer ready")


def _probe_rollback(executable: Path, helper: Path, plist: str, target: str, home: Path) -> None:
    env = {key: value for key, value in os.environ.items() if not key.startswith("LF_")}
    env.update(LF_HOME=str(home), LF_BIN=str(helper))
    first = _ready(helper, env)
    _bootout(target)
    assert _probe(executable, "status", plist) == "Enabled"
    _probe(executable, "register", plist)
    assert not _job_loaded(target), "Unexpectedly restored the job without replacement"
    with (home / "detached-helper.log").open("wb") as log:
        with subprocess.Popen(
            [helper, "server", "run"],
            cwd=home,
            env=env,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
        ) as child:
            try:
                assert _ready(helper, env) != first
                assert child.poll() is None and not _job_loaded(target)
                assert _probe(executable, "status", plist) == "Enabled"
                print("Prior build answered ready detached after bootout, with approval unchanged.")
            finally:
                if child.poll() is None:
                    child.kill()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--lf", type=Path)
    parser.add_argument("--home", type=Path)
    parser.add_argument("--rollback-lf", type=Path)
    args = parser.parse_args()
    if bool(args.lf) != bool(args.home):
        parser.error("--lf and --home must be supplied together")
    if args.rollback_lf and args.lf:
        parser.error("--rollback-lf uses a disposable Home instead of --lf and --home")
    label = "com.loopflow.server-proof." + uuid.uuid4().hex
    with tempfile.TemporaryDirectory(prefix="lf-service-package-") as temporary:
        root = Path(temporary)
        if args.rollback_lf:
            args.lf = args.rollback_lf
            args.home = root / "home"
            args.home.mkdir()
        contents = root / "ServerProof.app/Contents"
        executable = contents / "MacOS/probe"
        agents = contents / "Library/LaunchAgents"
        executable.parent.mkdir(parents=True)
        agents.mkdir(parents=True)
        plist_name = label + ".plist"
        (contents / "Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleIdentifier": label,
                    "CFBundleExecutable": "probe",
                    "CFBundlePackageType": "APPL",
                    "CFBundleVersion": "1",
                    "LSUIElement": True,
                }
            )
        )
        helper = contents / "MacOS/lf"
        if args.lf:
            shutil.copy2(args.lf, helper)
            _run(
                "codesign", "--force", "--sign", "-", "--identifier", label + ".helper", str(helper)
            )
        (agents / plist_name).write_bytes(
            plistlib.dumps(
                {
                    "Label": label,
                    "BundleProgram": "Contents/MacOS/lf" if args.lf else "Contents/MacOS/probe",
                    "ProgramArguments": [str(helper), "server", "run"]
                    if args.lf
                    else ["probe", "serve", str(root / "pid")],
                    "EnvironmentVariables": {"LF_HOME": str(args.home), "LF_BIN": str(helper)}
                    if args.lf
                    else {},
                    "StandardOutPath": str(args.home / "installed-helper.log")
                    if args.home
                    else str(root / "helper.log"),
                    "StandardErrorPath": str(args.home / "installed-helper.log")
                    if args.home
                    else str(root / "helper.log"),
                    "RunAtLoad": True,
                    "KeepAlive": True,
                    "AbandonProcessGroup": True,
                }
            )
        )
        legacy_name = label + ".legacy.plist"
        legacy_label = label + ".legacy"
        legacy = plistlib.loads((agents / plist_name).read_bytes())
        legacy["Label"] = legacy_label
        (agents / legacy_name).write_bytes(plistlib.dumps(legacy))
        source = root / "probe.m"
        source.write_text(PROBE)
        _run(
            "clang",
            "-fobjc-arc",
            "-framework",
            "Foundation",
            "-framework",
            "ServiceManagement",
            str(source),
            str(ROOT / "rust/loopflow-execution/src/installation/registration.m"),
            "-o",
            str(executable),
        )
        _run("codesign", "--force", "--sign", "-", str(contents.parent))
        replacement = root / "next-lf"
        if args.lf:
            # Stage signed bytes before registration. The app owns its own
            # replacement under macOS App Management; Python never mutates a
            # registered bundle. Identical signed bytes retain its resource seal.
            shutil.copy2(helper, replacement)
        # SMAppService resolves BundleProgram through the app's registered
        # container. Temporary proof bundles need the installation's LS entry
        # before registering their Background Item, not an indexing race.
        _run(LSREGISTER, "-f", str(contents.parent))
        replaced = False
        try:
            _probe(executable, "register", plist_name)
            if args.rollback_lf:
                _probe_rollback(
                    executable, helper, plist_name, f"gui/{os.getuid()}/{label}", args.home
                )
                return
            if args.lf:
                print(str(helper), flush=True)
                for line in sys.stdin:
                    if line.strip() != "replace":
                        raise RuntimeError("Unknown installation proof command")
                    original_inode = helper.stat().st_ino
                    _probe(executable, "replace", plist_name, replacement)
                    assert helper.stat().st_ino != original_inode
                    _run("codesign", "--verify", "--deep", "--strict", str(contents.parent))
                    replaced = True
                    print("replaced", flush=True)
                return
            pid_file = root / "pid"
            first = _pid(pid_file)
            _probe(executable, "register", plist_name)
            assert _pid(pid_file) == first, "Repeated registration replaced a live helper"
            _probe(executable, "replace", plist_name)
            second = _pid(pid_file, first)
            domain = f"gui/{os.getuid()}"
            restored = _probe_bootout(executable, plist_name, f"{domain}/{label}", pid_file, second)
            _probe(executable, "remove", plist_name)
            _probe(executable, "register", legacy_name)
            previous = _pid(pid_file, restored)
            _probe(executable, "migrate", plist_name, legacy_name)
            _pid(pid_file, previous)
            assert not _job_loaded(f"{domain}/{legacy_label}"), (
                "Migration left the old helper registered"
            )
            print(
                "Signed bundle registered, repeated startup preserved it, "
                "replacement and legacy migration each left one new helper."
            )
        finally:
            if args.lf and not replaced:
                diagnostic = subprocess.run(
                    ["launchctl", "print", f"gui/{os.getuid()}/{label}"],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                for line in diagnostic.stdout.splitlines():
                    if line.strip().startswith(
                        ("state =", "pid =", "last exit code =", "last exit reason =", "program =")
                    ):
                        print("launchd: " + line.strip(), file=sys.stderr)
            try:
                _probe(executable, "remove", legacy_name)
            except (RuntimeError, subprocess.CalledProcessError):
                pass
            try:
                _probe(executable, "remove", plist_name)
            except (RuntimeError, subprocess.CalledProcessError):
                pass  # bootout below also removes a job whose registrar exited.
            subprocess.run(
                ["launchctl", "bootout", f"gui/{os.getuid()}/{label}"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            subprocess.run(
                [LSREGISTER, "-u", str(contents.parent)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(
            f"{error.cmd[0]} exited {error.returncode}: {error.stderr.strip()}"
        ) from error
