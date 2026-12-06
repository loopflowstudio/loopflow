use crate::support;

use std::fs;
use std::path::Path;

use loopflow_execution::config::catalog::LandMethod;
use loopflow_execution::config::load_config;
use loopflow_execution::config::load_config_or_default;
use loopflow_test_support::{MachineServer, TestRepo};
use support::{assert_git_config_unchanged, with_clean_home};
use tempfile::TempDir;

fn write_config(dir: &Path, content: &str) {
    let lf_dir = dir.join(".lf");
    fs::create_dir_all(&lf_dir).unwrap();
    fs::write(lf_dir.join("config.yaml"), content).unwrap();
}

#[test]
fn git_config_stays_byte_unchanged_across_mutating_cli() {
    let repo = TestRepo::new();
    repo.create_file(
        ".lf/config.yaml",
        "# This spelling belongs to Git.\nagent: claude\n",
    );
    repo.stage_all();
    repo.commit("Config fixture");
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let lf = env!("CARGO_BIN_EXE_lf");
    let _server = MachineServer::start(lf, home.path());
    let run = |args: &[&str]| {
        let output = std::process::Command::new(lf)
            .current_dir(repo.path())
            .args(args)
            .env_clear()
            .env("HOME", home.path())
            .env("LF_HOME", home.path())
            .env("LF_BIN", lf)
            .env("PATH", "/usr/bin:/bin")
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let guarded = |args: &[&str]| assert_git_config_unchanged(repo.path(), || run(args));
    let created = guarded(&["task", "create", "Protect the shared config", "--json"]);
    let created: serde_json::Value = serde_json::from_slice(&created).unwrap();
    let task = created["task"]["id"].as_str().unwrap();
    for args in [
        &["work", "status", task, "--json"][..],
        &["config", "set", "--local", "agent", "codex"],
        &["config", "set", "--global", "default_agent", "codex"],
        &["memory", "add", "--work", task, "Keep the original bytes"],
        &["steer", task, "Leave the Git config alone", "--json"],
    ] {
        guarded(args);
    }

    // The explicit shared destination still writes until Step 5B.
    let changed = std::panic::catch_unwind(|| {
        guarded(&[
            "config",
            "set",
            "--shared",
            "repo.tracker.linear.team",
            "fixture-team",
        ])
    })
    .expect_err("the explicit write must trip the byte guard");
    let message = changed.downcast_ref::<String>().unwrap();
    assert!(
        message.starts_with(".lf/config.yaml changed at byte "),
        "{message}"
    );
}

// =============================================================================
// Config file loading
// =============================================================================

#[test]
fn load_config_or_default_handles_missing_file() {
    let temp = TempDir::new().unwrap();
    let config = with_clean_home(|| load_config_or_default(Some(temp.path())));
    assert!(config.agent.is_none());
}

#[test]
fn load_config_or_default_handles_empty_file() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "");
    let config = with_clean_home(|| load_config_or_default(Some(temp.path())));
    assert!(config.agent.is_none());
}

#[test]
fn load_config_or_default_handles_whitespace_only() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "   \n\n  ");
    let config = with_clean_home(|| load_config_or_default(Some(temp.path())));
    assert!(config.agent.is_none());
}

#[test]
fn load_config_parses_basic_yaml() {
    let temp = TempDir::new().unwrap();
    write_config(
        temp.path(),
        r#"
agent: claude:sonnet
yolo: false
"#,
    );

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .expect("config should load")
        .expect("config should exist");
    assert_eq!(config.agent.as_deref(), Some("claude:sonnet"));
    assert!(!config.yolo);
}

#[test]
fn load_config_or_default_returns_defaults() {
    let temp = TempDir::new().unwrap();
    let config = with_clean_home(|| load_config_or_default(Some(temp.path())));

    assert!(config.agent.is_none());
    assert!(config.yolo);
    assert_eq!(config.chrome, None);
}

// =============================================================================
// Model configuration
// =============================================================================

#[test]
fn config_model_with_variant() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "agent: claude:opus");

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.agent.as_deref(), Some("claude:opus"));
}

#[test]
fn config_model_without_variant() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "agent: codex");

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.agent.as_deref(), Some("codex"));
}

// =============================================================================
// Feature flags
// =============================================================================

#[test]
fn config_feature_flags() {
    let temp = TempDir::new().unwrap();
    write_config(
        temp.path(),
        r#"
yolo: false
chrome: true
pr: true
"#,
    );

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert!(!config.yolo);
    assert_eq!(config.chrome, Some(true));
    assert!(config.pr);
}

// =============================================================================
// Context and exclude patterns
// =============================================================================

#[test]
fn config_context_as_list() {
    let temp = TempDir::new().unwrap();
    write_config(
        temp.path(),
        r#"
context:
  - src/
  - lib/
"#,
    );

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.context.docs, vec!["src/", "lib/"]);
}

#[test]
fn config_exclude_as_list() {
    let temp = TempDir::new().unwrap();
    write_config(
        temp.path(),
        r#"
exclude:
  - "*.log"
  - node_modules/
"#,
    );

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.context.exclude, vec!["*.log", "node_modules/"]);
}

// =============================================================================
// Summaries configuration
// =============================================================================

#[test]
fn config_summaries() {
    let temp = TempDir::new().unwrap();
    write_config(
        temp.path(),
        r#"
summaries:
  - path: src/
    tokens: 500
  - path: lib/
    tokens: 300
"#,
    );

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.summaries.len(), 2);
}

// =============================================================================
// Land strategy
// =============================================================================

#[test]
fn config_land_strategy() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "land: local");

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.land, LandMethod::Local);
}

#[test]
fn config_land_defaults_to_gh() {
    let temp = TempDir::new().unwrap();
    write_config(temp.path(), "yolo: false");

    let config = with_clean_home(|| load_config(Some(temp.path())))
        .unwrap()
        .unwrap();
    assert_eq!(config.land, LandMethod::Gh);
}
