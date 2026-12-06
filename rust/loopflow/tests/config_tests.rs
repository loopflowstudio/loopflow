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

    for args in [
        &[
            "config",
            "set",
            "--shared",
            "repo.tracker.linear.team",
            "fixture-team",
        ][..],
        &["config", "unset", "--shared", "agent"],
    ] {
        assert_git_config_unchanged(repo.path(), || {
            let output = std::process::Command::new(lf)
                .current_dir(repo.path())
                .args(args)
                .env("HOME", home.path())
                .env("LF_HOME", home.path())
                .output()
                .unwrap();
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("read-only"));
        });
    }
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

#[test]
fn positional_config_explain_matches_launch_and_server() {
    use crate::isolated_lf::{isolated_lf, isolated_read};
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;
    use loopflow_execution::config::files::Destination;
    use loopflow_model::contract::{ConfigExplain, ConfigLayerSource, ConfigValue};
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let git_config = "# Agent belongs to the repo.\nagent: claude:repo\n";
    repo.create_file(".lf/config.yaml", git_config);
    repo.create_file(".lf/skills/implement.md", "Implement the fixture.\n");
    fs::write(
        home.path().join("config.yaml"),
        "skills: {implement: {agent: opencode}}\n",
    )
    .unwrap();
    let run = |args: &[&str]| isolated_read(repo.path(), home.path(), args, None);
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let key = "skills.implement.agent";
    run(&["config", "set", "--global", key, "codex:global"]);
    let work: serde_json::Value =
        serde_json::from_str(&run(&["work", "create", "--name", "feature", "--json"])).unwrap();
    let work_id: WorkId = work["task"]["id"].as_str().unwrap().parse().unwrap();

    let repo_path = repo.path().canonicalize().unwrap();
    let repo_str = repo_path.to_str().unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let repository_id = store.repository_id(repo_str).unwrap().unwrap();
    let repo_work: WorkId = repository_id.as_str().parse().unwrap();
    let org = WorkId::new();
    store
        .save_work(
            "personal",
            &org,
            &[
                PlanField::Parent(Some(WorkId::personal_root())),
                PlanField::ShortName(Some("studio".into())),
            ],
            None,
        )
        .unwrap();
    store
        .save_work(
            repo_str,
            &repo_work,
            &[PlanField::Parent(Some(org.clone()))],
            None,
        )
        .unwrap();
    store
        .edit_work_settings("personal", &org, None, |values| {
            values.insert("agent".into(), "pi".into());
            Ok(())
        })
        .unwrap();

    run(&["config", "unset", "--work", "feature", "agent"]);
    let arguments = ["config", "explain", "--work", "feature", key, "--json"];
    let cli: ConfigExplain = serde_json::from_str(&run(&arguments)).unwrap();
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    let served = |connection: &mut loopflow_execution::machine::client::Connection| {
        connection.request(Operation::Read(Read::ConfigExplain {
            destination: Destination::PersonalWave {
                repository: repo_path.clone(),
                wave: work_id.to_string(),
            },
            key: key.to_owned(),
        }))
    };
    let rpc: ConfigExplain =
        serde_json::from_value(served(&mut connection).unwrap().result).unwrap();
    assert_eq!(rpc, cli);
    assert_eq!(cli.value, Some("claude:repo".into()));
    assert_eq!(
        cli.layers
            .iter()
            .map(|layer| layer.source.clone())
            .collect::<Vec<_>>(),
        [
            ConfigLayerSource::Invocation,
            ConfigLayerSource::WorkSetting {
                work_id: work_id.clone()
            },
            ConfigLayerSource::WorkSetting { work_id: repo_work },
            ConfigLayerSource::RepoGitConfig { repository_id },
            ConfigLayerSource::WorkSetting { work_id: org },
            ConfigLayerSource::PersonalGlobal {
                work_id: WorkId::personal_root()
            },
            ConfigLayerSource::Builtin,
        ]
    );
    assert_eq!(cli.layers[1].value, ConfigValue::Cleared);
    assert_eq!(cli.layers[4].value, ConfigValue::Set { value: "pi".into() });
    assert_eq!(
        cli.layers[5].value,
        ConfigValue::Set {
            value: "codex:global".into()
        }
    );
    let skill = loopflow_execution::graph::load_skill("implement", &repo_path).unwrap();
    let launch =
        loopflow_execution::config::resolved(Some(&repo_path), Some(work_id.as_str())).unwrap();
    let launch =
        loopflow_execution::config::settings::resolve(&launch.config, Some(&skill)).unwrap();
    assert_eq!(launch.config.agent().unwrap(), "claude:repo");
    assert_eq!(
        serde_json::from_str::<ConfigExplain>(&run(&[
            &["--setting", "agent=codex:invoke"],
            &arguments[..]
        ]
        .concat()))
        .unwrap()
        .value,
        Some("codex:invoke".into())
    );
    assert_eq!(
        fs::read_to_string(repo.path().join(".lf/config.yaml")).unwrap(),
        git_config
    );

    let local_only = isolated_lf(
        repo.path(),
        home.path(),
        &["config", "set", "--work", "feature", "chrome", "true"],
    )
    .wait_with_output()
    .unwrap();
    assert!(!local_only.status.success());
    assert!(String::from_utf8_lossy(&local_only.stderr).contains("--global"));
    for malformed in ["agent: [broken\n", "agent: codex\nagent: claude\n"] {
        repo.create_file(".lf/config.yaml", malformed);
        let failed = isolated_lf(repo.path(), home.path(), &arguments)
            .wait_with_output()
            .unwrap();
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains(".lf/config.yaml"));
        assert!(served(&mut connection)
            .unwrap_err()
            .to_string()
            .contains(".lf/config.yaml"));
        assert_eq!(
            fs::read_to_string(repo.path().join(".lf/config.yaml")).unwrap(),
            malformed
        );
    }
}
