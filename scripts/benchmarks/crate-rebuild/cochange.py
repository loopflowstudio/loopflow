"""Report first-party Rust co-change from a bounded first-parent history sample."""

import argparse
import collections
import json
import subprocess


def _git(*args: str) -> str:
    return subprocess.check_output(["git", *args], text=True)


def _rust_files(sha: str, directory: str) -> list[dict]:
    stats = _git(
        "diff-tree",
        "--root",
        "--diff-merges=first-parent",
        "--no-commit-id",
        "-r",
        "--numstat",
        "--no-renames",
        "-w",
        sha,
        "--",
        directory,
    )
    files = []
    for row in stats.splitlines():
        added, deleted, path = row.split("\t")
        if path.endswith(".rs") and added != "-":
            files.append({"path": path, "lines": int(added) + int(deleted)})
    return files


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument("--count", type=int, default=80)
    parser.add_argument("--path", default="rust", help="directory holding the Rust sources")
    args = parser.parse_args()
    landings = []
    application_modules = collections.Counter()
    for line in _git(
        "log", "--first-parent", f"-{args.count}", "--format=%H %s", args.revision
    ).splitlines():
        sha, title = line.split(" ", 1)
        files = _rust_files(sha, args.path)
        if not files:
            continue
        # Keep broad changes visible; they are not automatically formatting.
        landings.append(
            {
                "sha": sha,
                "title": title,
                "files": files,
                "broad": len(files) > 30 or sum(f["lines"] for f in files) > 3000,
            }
        )
        application_modules.update(
            {
                f["path"].split("/")[3].removesuffix(".rs")
                for f in files
                if f["path"].startswith("rust/loopflow/src/")
            }
        )
    print(
        json.dumps(
            {
                "revision": _git("rev-parse", args.revision).strip(),
                "first_parent_commits": args.count,
                "rust_landings": len(landings),
                "application_module_touches": application_modules,
                "landings": landings,
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
