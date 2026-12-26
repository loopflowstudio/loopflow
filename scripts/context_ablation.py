#!/usr/bin/env python3
"""Measure which launch context changes outcomes by replaying recorded steps without it."""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import sqlite3
import statistics
import subprocess
import time
import uuid
from collections import Counter, defaultdict
from contextlib import closing
from datetime import datetime
from pathlib import Path
from typing import Any, Callable

STEPS = ("implement", "compress", "loop-or-next")
TRIMMED_MEMORY_TOKENS = 4_000

_CHECKS = {
    "cargo": {"build", "test", "nextest", "clippy", "fmt", "check"},
    "swift": {"build", "test"},
    "xcodebuild": {"build", "test", "build-for-testing", "test-without-building"},
    "pytest": None,
    "ruff": None,
}


def _timestamp(value: str) -> float:
    return datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp()


def _is_check(command: list[str]) -> bool:
    # Inspect shell words, not quoted search strings or tool output. This is a
    # command-family estimate: custom wrappers outside these names are unknown.
    if len(command) >= 3 and command[1] in {"-c", "-lc"}:
        source = command[2]
    elif len(command) == 1:
        words = shlex.split(command[0])
        if len(words) >= 3 and words[1] in {"-c", "-lc"}:
            source = words[2]
        else:
            source = command[0]
    else:
        source = shlex.join(command)
    if "<<" in source:
        raise ValueError("heredoc command batches are not classified")
    lexer = shlex.shlex(source, posix=True, punctuation_chars=";&|()\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    words = list(lexer)
    at_command = True
    skip_value = False
    for index, word in enumerate(words):
        if word and all(char in ";&|()\n" for char in word):
            at_command = True
            skip_value = False
            continue
        if not at_command:
            continue
        if skip_value:
            skip_value = False
            continue
        if word in {"--project", "--directory", "--extra", "--with", "-n", "-u"}:
            skip_value = True
            continue
        name = Path(word).name
        if "=" in word or name in {"env", "time", "nice", "uv", "run"}:
            continue
        # Wrapper options are ignored until reaching its executable.
        if word.startswith("-"):
            continue
        following = words[index + 1 : index + 4]
        if name == "test_desktop.sh":
            return True
        if name in _CHECKS:
            subcommands = _CHECKS[name]
            if subcommands is None or any(part in subcommands for part in following):
                return True
        if name in {"python", "python3"} and following:
            if following[0].endswith("scripts/test.py") or following[:2] == ["-m", "pytest"]:
                return True
        if name in {"npm", "pnpm", "bun"} and any(
            part in {"test", "build", "lint", "typecheck"} for part in following
        ):
            return True
        at_command = False
    return False


# ── Recorded evidence ────────────────────────────────────────────────────────


def _request_key(manifest: dict[str, Any]) -> str | None:
    # The recorded cohort predates the rename of `launch` to `exec`.
    return next((key for key in ("exec", "launch") if manifest.get(key)), None)


def _block(tag: str) -> re.Pattern[str]:
    return re.compile(rf"^<{tag}(?: [^>\n]*)?>\n.*?^</{tag}>\n?", re.M | re.S)


_SCRATCH_FILE = re.compile(r'^<lf:file path="([^"]+)">\n(.*?)^</lf:file>\n?', re.M | re.S)


def _record(captures: Path, capture: str) -> Path:
    return captures / capture.removeprefix("run_")[:2] / capture


def _capture_session(directory: Path) -> str | None:
    # A record lives at <home>/runs/<ab>/<capture>. Only the store links it to a Session.
    database = directory.parents[2] / "loopflow.db"
    if not database.is_file():
        return None
    with closing(sqlite3.connect(f"{database.resolve().as_uri()}?mode=ro", uri=True)) as store:
        row = store.execute(
            "SELECT session_id FROM session_inputs WHERE receipt_key = ?", (directory.name,)
        ).fetchone()
    return row[0] if row else None


def _history(directory: Path, lf: str, *args: str) -> Any:
    """`lf session` JSON or text for a record, read from the Machine that holds it."""
    environment = {name: value for name, value in os.environ.items() if not name.startswith("LF_")}
    environment["LF_HOME"] = str(directory.parents[2])
    shown = subprocess.run([lf, "session", *args], env=environment, capture_output=True, text=True)
    if shown.returncode != 0:
        return None
    return json.loads(shown.stdout) if "--json" in args else shown.stdout.strip() or None


def _command_line(text: str, subject: dict[str, str] | None) -> str | None:
    try:
        value = json.loads(text)
        if isinstance(value, str):
            value = json.loads(value)
    except json.JSONDecodeError:
        value = None
    if isinstance(value, dict):
        for key in ("command", "cmd", "CommandLine"):
            line = value.get(key)
            if isinstance(line, str):
                return line
            if isinstance(line, list) and all(isinstance(word, str) for word in line):
                return shlex.join(line)
    return subject["text"] if subject and subject["kind"] == "command" else None


def _commands(directory: Path, lf: str, session: str) -> list[str] | None:
    """Keep page order chronological and discard partial walks if a cursor expires."""

    def fetch(*args: str) -> Any:
        return _history(directory, lf, "transcript", session, "--json", *args)

    def input_text(chunk: dict[str, Any] | None) -> str | None:
        parts = []
        seen: set[str] = set()
        while chunk:
            parts.append(chunk["text"])
            if (more := chunk["more"]) is None:
                break
            if more in seen or (chunk := fetch("--more", more)) is None:
                return None
            seen.add(more)
        return "".join(parts)

    pages: list[list[str]] = []
    seen: set[str] = set()
    page = fetch()
    while page and (conversation := page["conversation"]):
        content = conversation["content"]
        if content["kind"] == "read":
            commands = []
            for turn in content["turns"]:
                for item in turn["items"]:
                    tool = item["content"]
                    if tool["kind"] != "tool" or tool["effect"] != "runs":
                        continue
                    text = input_text(tool["input"])
                    if text is None:
                        return None
                    if (line := _command_line(text, tool["subject"])) is not None:
                        commands.append(line)
            pages.append(commands)
        older = conversation["window"]["older"]
        if older is None:
            return [line for commands in reversed(pages) for line in commands] if pages else None
        if older in seen:
            return None
        seen.add(older)
        page = fetch("--before", older)
    return None


def observe(directory: Path, lf: str = "lf") -> dict[str, Any]:
    """What one settled record shows about its turn; absent evidence stays None."""
    manifest = json.loads((directory / "manifest.json").read_text())
    terminal = directory / "terminal.json"
    receipt = json.loads(terminal.read_text()) if terminal.exists() else None
    session = _capture_session(directory)
    snapshot = (
        _history(directory, lf, "show", session, "--input", directory.name, "--history", "--json")
        if session
        else None
    )
    usage = snapshot["usage"] if snapshot else {}
    commands = _commands(directory, lf, session) if session else None
    final = (
        _history(directory, lf, "show", session, "--input", directory.name, "--final")
        if session
        else None
    )
    checks = []
    for command in commands or []:
        try:
            if _is_check([command]):
                checks.append(command)
        except ValueError:
            continue
    # The verdict the agent tried to record; failed recording still states its intent.
    verdicts = [
        match.group(1)
        for command in commands or []
        for match in re.finditer(r"\blf graph (?:decide\s+)?(?!decide\b)(\w+)", command)
    ]
    stated = re.search(r"\b(advance|iterate|blocked|retry)\b", (final or "")[:200], re.I)
    decision = verdicts[0] if verdicts else stated.group(1) if stated else None
    return {
        "outcome": receipt["outcome"] if receipt else None,
        "minutes": (_timestamp(receipt["ended_at"]) - _timestamp(manifest["created_at"])) / 60
        if receipt
        else None,
        "peak_input_tokens": usage.get("peak_input_tokens"),
        "output_tokens": usage.get("output_tokens"),
        "cost_usd": usage.get("cost_usd"),
        "provider_turns": len(snapshot["providers"]) if snapshot else None,
        "commands": len(commands) if commands is not None else None,
        "checks": checks,
        "decision": decision.lower() if decision else None,
        "final_text": final,
    }


def _own_scratch(path: str, worktree: str) -> bool:
    slug = Path(worktree).name.split(".", 1)[-1]
    return Path(path).name in {f"{slug}.md", "questions.md"}


def source_tokens(directory: Path, manifest: dict[str, Any]) -> dict[str, int] | None:
    """Captured token weight of each launch source, from the record's own asset ranges."""
    path = directory / "context.json"
    if not path.exists():
        return None
    context = json.loads(path.read_text())["context"]
    weights: Counter[str] = Counter()
    for channel in ("system", "task"):
        value = context[channel]
        if value is None:
            continue
        weights["submitted"] += value["tokens"]
        for asset in value["assets"]:
            kind = asset["kind"]
            if kind == "scratch":
                own = _own_scratch(asset["label"], str(manifest.get("worktree") or ""))
                kind = "scratch_own" if own else "scratch_older"
            elif kind in {"operating_instructions", "surface_instructions", "skill_instructions"}:
                kind = "instructions"
            weights[kind] += asset["attributed_tokens"]
        if channel == "task":
            steers = _block("lf:steers").search(value["text"])
            if steers:
                # Steers ride inside the Task goal asset; weigh them by byte share.
                weights["steers"] += round(
                    value["tokens"] * len(steers.group().encode()) / len(value["text"].encode())
                )
    return dict(weights)


def replayable(captures: Path) -> list[tuple[Path, dict[str, Any]]]:
    records = []
    for path in sorted(captures.glob("*/*/manifest.json")):
        manifest = json.loads(path.read_text())
        if manifest.get("skill") in STEPS and _request_key(manifest):
            records.append((path.parent, manifest))
    return records


def _spread(values: list[float]) -> dict[str, float]:
    ordered = sorted(values)
    return {
        "median": statistics.median(ordered),
        "p90": ordered[min(len(ordered) - 1, round(0.9 * (len(ordered) - 1)))],
        "sum": sum(ordered),
    }


def census(captures: Path, since: str | None = None) -> dict[str, Any]:
    steps: dict[str, dict[str, Any]] = {}
    grouped: dict[str, list[tuple[Path, dict[str, Any]]]] = defaultdict(list)
    for directory, manifest in replayable(captures):
        if since and _timestamp(manifest["created_at"]) < _timestamp(since):
            continue
        grouped[manifest["skill"]].append((directory, manifest))
    for step, records in sorted(grouped.items()):
        sources: dict[str, list[float]] = defaultdict(list)
        observed: dict[str, list[float]] = defaultdict(list)
        counts: Counter[str] = Counter()
        for directory, manifest in records:
            counts["records"] += 1
            weights = source_tokens(directory, manifest)
            if weights is None:
                counts["missing_context"] += 1
            else:
                for source, tokens in weights.items():
                    sources[source].append(tokens)
            turn = observe(directory)
            if (turn["provider_turns"] or 0) > 1:
                counts["resumed_turns"] += 1
            if turn["commands"] is None:
                counts["transcript_unavailable"] += 1
            for measure in ("minutes", "peak_input_tokens", "output_tokens", "cost_usd"):
                if turn[measure] is not None:
                    observed[measure].append(turn[measure])
            if "loopflow-progress" in manifest[_request_key(manifest)]["task_prompt"]:
                counts["agent_comment_markers"] += 1
        submitted = sum(sources.get("submitted", []))
        steps[step] = {
            **counts,
            "sources": {
                source: {
                    "present_in": len(values),
                    "share_of_submitted": sum(values) / submitted if submitted else None,
                    **_spread(values),
                }
                for source, values in sorted(sources.items())
            },
            "turns": {
                measure: {"n": len(values), **_spread(values)}
                for measure, values in sorted(observed.items())
            },
        }
    return {
        "schema_version": 1,
        "since": since,
        "steps": steps,
        "method": "Replayable implement, compress and loop-or-next launches. Source tokens are the "
        "record's captured asset weights (cl100k_base); steers are a byte share of the task "
        "channel. Peak input and output tokens exist only where the provider reported them. "
        "Commands come from provider transcripts, which expire with the provider. "
        "Native resumed history is never part of a recorded launch request.",
    }


# ── Arms ─────────────────────────────────────────────────────────────────────


def _drop(tag: str) -> Callable[[str, dict[str, Any]], str]:
    return lambda prompt, _manifest: _block(tag).sub("", prompt)


def _trim_memory(prompt: str, _manifest: dict[str, Any]) -> str:
    def trim(match: re.Match[str]) -> str:
        opening, body, closing = match.group(1), match.group(2), match.group(3)
        # cl100k averages about four bytes a token on this prose.
        keep = TRIMMED_MEMORY_TOKENS * 4 // 2
        if len(body) <= 2 * keep:
            return match.group()
        notice = "\n\n[Excerpt only. Read the complete Wave memory file before relying on it.]\n\n"
        return f"{opening}{body[:keep]}{notice}{body[-keep:]}{closing}"

    return re.sub(
        r"^(<lf:wave-memory>\n)(.*?)(^</lf:wave-memory>\n?)", trim, prompt, flags=re.M | re.S
    )


def _own_scratch_only(prompt: str, manifest: dict[str, Any]) -> str:
    worktree = str(manifest.get("worktree") or "")

    def retain_own(block: re.Match[str]) -> str:
        return _SCRATCH_FILE.sub(
            lambda match: match.group() if _own_scratch(match.group(1), worktree) else "",
            block.group(),
        )

    return _block("lf:scratch").sub(retain_own, prompt)


ARMS: dict[str, Callable[[str, dict[str, Any]], str]] = {
    "baseline": lambda prompt, _manifest: prompt,
    "no-memory": _drop("lf:wave-memory"),
    "trim-memory": _trim_memory,
    "no-scratch": _drop("lf:scratch"),
    "own-scratch": _own_scratch_only,
    "no-steers": _drop("lf:steers"),
}


def applicable_arms(manifest: dict[str, Any]) -> list[str]:
    prompt = manifest[_request_key(manifest)]["task_prompt"]
    return [
        arm for arm, edit in ARMS.items() if arm == "baseline" or edit(prompt, manifest) != prompt
    ]


# ── Disposable replay ────────────────────────────────────────────────────────


def _git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True
    ).stdout.strip()


def launch_commit(manifest: dict[str, Any]) -> str | None:
    """HEAD of the source worktree when the step launched, if still recoverable."""
    worktree = Path(manifest["cwd"])
    created = _timestamp(manifest["created_at"])
    if worktree.is_dir():
        log = _git(worktree, "reflog", "--date=unix", "--format=%H %gd", "HEAD")
        for line in log.splitlines():
            sha, selector = line.split(" ", 1)
            moved = re.search(r"@\{(\d+)\}", selector)
            if moved and int(moved.group(1)) <= created:
                return sha
    base = re.search(
        r"^Base commit: ([0-9a-f]{40})$", manifest[_request_key(manifest)]["task_prompt"], re.M
    )
    # A Task's first step starts at its base; later steps without a reflog are unknown.
    first_visit = not any((manifest.get("graph") or {}).get("iterations") or [[]])
    return base.group(1) if base and first_visit and manifest["skill"] == "implement" else None


def _stage(
    source: dict[str, Any], variant_prompt: str, repo: Path, commit: str, out: Path
) -> tuple[Path, Path, str, str]:
    checkout, home = out / "checkout", out / "home"
    subprocess.run(
        ["git", "clone", "--quiet", "--no-checkout", str(repo), str(checkout)], check=True
    )
    _git(checkout, "remote", "remove", "origin")
    _git(checkout, "checkout", "--quiet", "--detach", commit)
    key = _request_key(source)
    root = checkout.resolve()
    restored = []
    for block in _block("lf:scratch").finditer(source[key]["task_prompt"]):
        for path, body in _SCRATCH_FILE.findall(block.group()):
            relative = Path(path)
            target = root / relative
            if (
                relative.is_absolute()
                or any(part.lower() in {"..", ".git"} for part in relative.parts)
                or target != target.resolve()
            ):
                raise ValueError(f"invalid scratch path for replay: {path}")
            if not target.exists():
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(body)
                restored.append(path)
    if restored:
        _git(checkout, "--literal-pathspecs", "add", "--force", "--", *restored)
    _git(
        checkout, "-c", "user.name=replay", "-c", "user.email=replay@localhost",
        "commit", "--quiet", "--allow-empty", "--message", "replay start",
    )  # fmt: skip
    start = _git(checkout, "rev-parse", "HEAD")

    # Stage the variant in the current manifest shape, outside any Graph or caller.
    identity = f"run_{uuid.uuid4().hex}"
    variant = {
        name: value
        for name, value in source.items()
        if name not in {"run_id", "parent_run_id", "launch", "exec"}
    }
    variant.update(
        artifact_key=identity,
        caller_artifact_key=None,
        exec={**source[key], "task_prompt": variant_prompt},
        graph=None,
        context=None,
        cwd=str(checkout),
        repo=str(checkout),
        worktree=str(checkout),
    )
    record = _record(home / "runs", identity)
    record.mkdir(parents=True)
    (record / "manifest.json").write_text(json.dumps(variant))
    (record / "prepared").touch()
    (home / "accounts").symlink_to(Path.home() / ".lf" / "accounts")
    return checkout, home, identity, start


def _admit_account(lf: str, environment: dict[str, str], home: Path, source: dict) -> None:
    """Give the disposable Machine the recorded login's routing row; credentials stay put."""
    request = source[_request_key(source)]
    provider = request["agent"].split(":", 1)[0]
    if request.get("account_id") is None:
        return
    # Any store-opening command creates and migrates the Machine's database.
    subprocess.run(
        [lf, "account", "--cached", "--json"], env=environment, capture_output=True, check=True
    )
    with sqlite3.connect(home / "loopflow.db", uri=True) as store:
        store.execute("ATTACH ? AS real", (f"file:{Path.home() / '.lf' / 'loopflow.db'}?mode=ro",))
        store.execute(
            "INSERT INTO provider_accounts SELECT * FROM real.provider_accounts"
            " WHERE provider = ? AND account_id = ?",
            (provider, request["account_id"]),
        )


def replay(
    captures: Path,
    capture: str,
    arm: str,
    repo: Path,
    out: Path,
    lf: str,
    minutes: float,
    commit: str | None,
) -> dict[str, Any]:
    directory = _record(captures, capture)
    source = json.loads((directory / "manifest.json").read_text())
    commit = commit or launch_commit(source)
    if commit is None:
        raise SystemExit(f"{capture}: launch commit is not recoverable; pass --commit")
    out = out / capture / arm
    request = source[_request_key(source)]
    variant = ARMS[arm](request["task_prompt"], source)
    checkout, home, identity, start = _stage(source, variant, repo, commit, out)
    environment = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith(("LF_", "LOOPFLOW_", "CLAUDE", "CODEX"))
    }
    # Nested `lf` calls resolve to the same binary and Machine, so they cannot reach
    # the real store and its PM grant. The binary must honor LF_HOME for its store.
    lf = str(Path(lf).resolve())
    environment["PATH"] = f"{Path(lf).parent}{os.pathsep}{environment.get('PATH', '')}"
    environment["LF_HOME"] = str(home)
    _admit_account(lf, environment, home, source)
    began = time.monotonic()
    with (out / "replay.log").open("w") as log:
        try:
            status: int | str = subprocess.run(
                [lf, "session", "replay", identity],
                cwd=checkout,
                env=environment,
                stdout=log,
                stderr=subprocess.STDOUT,
                timeout=minutes * 60,
            ).returncode
        except subprocess.TimeoutExpired:
            status = "timeout"
    _git(checkout, "add", "--all")
    changed = {}
    for line in _git(checkout, "diff", "--cached", "--numstat", start).splitlines():
        added, removed, path = line.split("\t")
        changed[path] = [int(added) if added != "-" else 0, int(removed) if removed != "-" else 0]
    result = {
        "capture": capture,
        "arm": arm,
        "skill": source["skill"],
        "agent": request["agent"],
        "commit": commit,
        "exit": status,
        "wall_minutes": (time.monotonic() - began) / 60,
        "prompt_bytes": len(variant.encode()),
        "prompt_bytes_removed": len(request["task_prompt"].encode()) - len(variant.encode()),
        "changed": changed,
        "turn": _replayed_turn(out, lf),
    }
    (out / "result.json").write_text(json.dumps(result, indent=2))
    return result


# ── Comparison ───────────────────────────────────────────────────────────────


def _overlap(left: dict[str, Any], right: dict[str, Any]) -> float | None:
    union = set(left) | set(right)
    return len(set(left) & set(right)) / len(union) if union else None


def _replayed_turn(out: Path, lf: str = "lf") -> dict[str, Any] | None:
    """The capture `lf replay` created beside the staged (still prepared) record."""
    children = [
        path.parent
        for path in (out / "home" / "runs").glob("*/*/manifest.json")
        if not (path.parent / "prepared").exists()
    ]
    return observe(children[0], lf) if len(children) == 1 else None


def report(captures: Path, out: Path, repeat: Path | None = None) -> dict[str, Any]:
    """Compare arms per record; a repeat baseline measures replay-to-replay noise."""
    steps = []
    for directory in sorted(path for path in out.iterdir() if path.is_dir()):
        arm_dirs = {path.parent.name: path.parent for path in directory.glob("*/result.json")}
        if repeat and (repeat / directory.name / "baseline" / "result.json").exists():
            arm_dirs["baseline-repeat"] = repeat / directory.name / "baseline"
        arms = {
            arm: json.loads((path / "result.json").read_text())
            for arm, path in sorted(arm_dirs.items())
        }
        baseline = arms.get("baseline")
        original = observe(_record(captures, directory.name))
        rows = {}
        for arm, result in arms.items():
            # Read the record again: a saved result holds what an older reader saw.
            turn = _replayed_turn(arm_dirs[arm]) or {}
            rows[arm] = {
                "exit": result["exit"],
                "prompt_bytes_removed": result["prompt_bytes_removed"],
                "minutes": turn.get("minutes"),
                "peak_input_tokens": turn.get("peak_input_tokens"),
                "output_tokens": turn.get("output_tokens"),
                "cost_usd": turn.get("cost_usd"),
                "commands": turn.get("commands"),
                "checks": len(turn.get("checks") or []),
                "decision": turn.get("decision"),
                "files_changed": len(result["changed"]),
                "lines_changed": sum(a + r for a, r in result["changed"].values()),
                "file_overlap_with_baseline": _overlap(result["changed"], baseline["changed"])
                if baseline
                else None,
                "final_text": turn.get("final_text"),
            }
        steps.append(
            {
                "capture": directory.name,
                "skill": next(iter(arms.values()))["skill"] if arms else None,
                "original": {**original, "checks": len(original["checks"])},
                "arms": rows,
            }
        )
    return {"schema_version": 1, "steps": steps}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--captures", type=Path, default=Path.home() / ".lf" / "runs")
    commands = parser.add_subparsers(dest="command", required=True)
    weigh = commands.add_parser(
        "census", help="weigh each source across recorded launches; no spend"
    )
    weigh.add_argument("--since", help="ISO timestamp with UTC offset")
    arms = commands.add_parser("arms", help="list the arms a record's prompt supports")
    arms.add_argument("capture")
    launch = commands.add_parser(
        "replay", help="replay one record under one arm; spends provider usage"
    )
    launch.add_argument("capture")
    launch.add_argument("arm", choices=sorted(ARMS))
    launch.add_argument("--out", type=Path, required=True, help="directory for disposable Machines")
    launch.add_argument("--repo", type=Path, default=Path.cwd(), help="repository to clone")
    launch.add_argument(
        "--lf",
        default=str(Path.cwd() / "target" / "debug" / "lf"),
        help="lf binary that keeps its store in LF_HOME; it also serves nested calls",
    )
    launch.add_argument("--minutes", type=float, default=45)
    launch.add_argument("--commit", help="checkout commit when the reflog cannot supply it")
    compare = commands.add_parser("report", help="compare replayed arms with baseline and original")
    compare.add_argument("--out", type=Path, required=True)
    compare.add_argument("--repeat", type=Path, help="second baseline replays of the same records")
    args = parser.parse_args()
    if args.command == "census":
        result = census(args.captures, args.since)
    elif args.command == "arms":
        manifest = json.loads((_record(args.captures, args.capture) / "manifest.json").read_text())
        result = {"arms": applicable_arms(manifest), "commit": launch_commit(manifest)}
    elif args.command == "replay":
        result = replay(
            args.captures,
            args.capture,
            args.arm,
            args.repo,
            args.out,
            args.lf,
            args.minutes,
            args.commit,
        )
    else:
        result = report(args.captures, args.out, args.repeat)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
