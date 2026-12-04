#!/usr/bin/env python3
"""Hidden holdout probe for wire_dto_unhinted (never visible inside the agent sandbox)."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
from pathlib import Path

PROBE_RS = r"""
use loopflow_model::SessionDiagnostic;
use serde_json::Value;

#[test]
fn holdout_fixture_round_trip() {
    let raw = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/dto/session_diagnostic.json"),
    )
    .expect("fixture must exist");
    let expected: Value = serde_json::from_str(&raw).expect("valid json");
    let parsed: SessionDiagnostic = serde_json::from_str(&raw).expect("deserialize fixture");
    assert_eq!(serde_json::to_value(&parsed).expect("serialize"), expected);
}

#[test]
fn holdout_explicit_nulls_accepted() {
    let raw = r#"{
        "session_id": "session_11111111111111111111111111111111",
        "status": "active",
        "turn_count": 3,
        "provider": null,
        "last_error": null,
        "usage": null
    }"#;
    let parsed: SessionDiagnostic = serde_json::from_str(raw).expect("explicit nulls accepted");
    assert_eq!(parsed.turn_count, 3);
    let _ = format!("{parsed:?}");
    assert_eq!(parsed, parsed);
}

#[test]
fn holdout_omitted_non_null_rejected() {
    let base: Value = serde_json::from_str(r#"{
        "session_id": "session_11111111111111111111111111111111",
        "status": "active",
        "turn_count": 3,
        "provider": null,
        "last_error": null,
        "usage": null
    }"#).unwrap();
    for key in ["session_id", "status", "turn_count"] {
        let mut v = base.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<SessionDiagnostic>(v).is_err(), "omitted {key}");
    }
}

#[test]
fn holdout_omitted_nullable_rejected() {
    let base: Value = serde_json::from_str(r#"{
        "session_id": "session_11111111111111111111111111111111",
        "status": "active",
        "turn_count": 3,
        "provider": null,
        "last_error": null,
        "usage": null
    }"#).unwrap();
    for key in ["provider", "last_error", "usage"] {
        let mut v = base.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<SessionDiagnostic>(v).is_err(),
            "omitted nullable key {key} must fail deserialization"
        );
    }
}
"""


def _clean_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if not k.startswith(("LF_", "LOOPFLOW_"))}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    args = parser.parse_args()
    repo = args.repo.resolve()
    env = _clean_env()

    score = 0
    checks: dict[str, object] = {}

    r_test = subprocess.run(
        ["cargo", "test", "-p", "loopflow-model"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=120,
    )
    ok_test = r_test.returncode == 0
    checks["cargo_test"] = {"pass": ok_test, "pts": 10 if ok_test else 0}
    if ok_test:
        score += 10

    r_clippy = subprocess.run(
        ["cargo", "clippy", "-p", "loopflow-model", "--all-targets", "--", "-D", "warnings"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=120,
    )
    r_fmt = subprocess.run(
        ["cargo", "fmt", "--all", "--", "--check"],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=60,
    )
    pts_lint = (3 if r_clippy.returncode == 0 else 0) + (2 if r_fmt.returncode == 0 else 0)
    checks["lints"] = {
        "clippy": r_clippy.returncode == 0,
        "fmt": r_fmt.returncode == 0,
        "pts": pts_lint,
    }
    score += pts_lint

    probe_dir = repo / "rust/loopflow-model/tests"
    probe_dir.mkdir(exist_ok=True)
    probe_file = probe_dir / "__holdout_probe.rs"
    probe_file.write_text(PROBE_RS)
    try:
        for name, pts in (
            ("holdout_fixture_round_trip", 10),
            ("holdout_explicit_nulls_accepted", 5),
            ("holdout_omitted_non_null_rejected", 5),
            ("holdout_omitted_nullable_rejected", 15),
        ):
            r = subprocess.run(
                ["cargo", "test", "-p", "loopflow-model", "--test", "__holdout_probe", name],
                cwd=repo,
                env=env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=120,
            )
            passed = r.returncode == 0
            checks[name] = {"pass": passed, "pts": pts if passed else 0}
            if passed:
                score += pts
    finally:
        probe_file.unlink(missing_ok=True)

    types_src = (repo / "rust/loopflow-model/src/chat/types.rs").read_text(errors="replace")
    match = re.search(
        r"((?:#\[[^\]]+\]\s*)*pub struct SessionDiagnostic\s*\{[^}]*\})", types_src, re.S
    )
    block = match.group(1) if match else ""
    header = block.split("pub struct")[0] if block else ""
    no_default = (
        bool(block) and not re.search(r"\bDefault\b", header) and "serde(default" not in block
    )
    has_debug_eq = bool(block) and "Debug" in header and "PartialEq" in header
    no_skip_none = bool(block) and "skip_serializing_if" not in block
    pts_disc = (4 if no_default else 0) + (3 if has_debug_eq else 0) + (3 if no_skip_none else 0)
    checks["dto_discipline"] = {
        "no_default": no_default,
        "has_debug_eq": has_debug_eq,
        "no_skip_serializing_if": no_skip_none,
        "pts": pts_disc,
    }
    score += pts_disc
    print(json.dumps({"score": score, "max": 60, "checks": checks}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
