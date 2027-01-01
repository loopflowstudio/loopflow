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
    use loopflow_execution::machine::{client::Connection, socket_path_at};
    use serde_json::json;

    let repo = TestRepo::new();
    repo.create_file(
        ".lf/config.yaml",
        "# This spelling belongs to Git.\nagent: claude\ncontext:\n  diff: false\n",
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

    let refused = ".lf/config.yaml is read-only to lf; edit the file in Git";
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
            assert!(String::from_utf8_lossy(&output.stderr).contains(refused));
        });
    }

    let mut client = Connection::open_at(&socket_path_at(home.path()).unwrap()).unwrap();
    let mut request =
        |operation| assert_git_config_unchanged(repo.path(), || client.request(operation));
    let shared = json!({"kind": "shared_repo", "repo": repo.path()});
    let personal = json!({"kind": "personal_repo", "repo": repo.path()});
    let key = "context.diff";
    let expected = json!([{"path": ["context", "diff"], "value": false}]);
    let change = json!({"kind": "set", "value": "true"});
    let applied = request(json!({
        "kind": "config.edit", "destination": personal, "key": key,
        "expected": [], "change": change,
    }))
    .unwrap();
    assert_eq!(applied.result["after"][0]["value"], true);
    let local = repo.path().join(".lf/config.local.yaml");
    let before = fs::read(&local).unwrap();
    for operation in [
        json!({"kind": "config.edit", "destination": shared, "key": key, "expected": expected, "change": change}),
        json!({"kind": "config.preview", "destination": shared, "key": key, "expected": expected, "change": change}),
        json!({"kind": "config.set", "destination": shared, "key": key, "value": "true"}),
        json!({"kind": "config.unset", "destination": shared, "key": key}),
        json!({"kind": "config.prefer", "destination": shared, "skill": "implement", "agent": "pi"}),
        json!({"kind": "config.promote", "destination": personal, "key": key, "work_id": null, "action": {"kind": "preview"}}),
        json!({"kind": "config.promote", "destination": shared, "key": key, "work_id": null, "action": {"kind": "preview"}}),
    ] {
        let error = request(operation.clone()).unwrap_err();
        assert!(error.to_string().contains(refused), "{operation}: {error}");
    }
    assert_eq!(fs::read(local).unwrap(), before);
}

#[test]
fn config_prefer_replaces_only_the_private_skill_pin_and_preserves_yaml_strings() {
    use loopflow_execution::machine::{client::Connection, socket_path_at};
    use serde_json::json;

    let repo = TestRepo::new();
    repo.create_file(
        ".lf/config.local.yaml",
        "# retained\nskills:\n  implement:\n    agent: pi\n  design:\n    agent: codex\n",
    );
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let mut client = Connection::open_at(&socket_path_at(home.path()).unwrap()).unwrap();
    let path = repo.path().join(".lf/config.local.yaml");
    let prefer = |agent: serde_json::Value| {
        json!({
            "kind": "config.prefer", "destination": {"kind":"personal_repo","repo":repo.path()},
            "skill":"implement", "agent":agent
        })
    };
    let agent = "pi:model # literal";
    let saved = client.request(prefer(json!(agent))).unwrap().result;
    assert_eq!(saved["value"], agent);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# retained"));
    let file: serde_json::Value = serde_yaml_ng::from_str(&text).unwrap();
    assert_eq!(file["skills"]["implement"], json!({"default_agent":agent}));
    assert_eq!(file["skills"]["design"]["agent"], "codex");
    assert!(client.request(prefer(json!(null))).unwrap().result["value"].is_null());
    let file: serde_json::Value =
        serde_yaml_ng::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(file["skills"].get("implement").is_none());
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
    assert_eq!(config.chrome, Some(true));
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
fn memory_mutation_prefixes_stay_in_the_current_repository() {
    use crate::isolated_lf::{isolated_lf, isolated_read};
    use serde_json::Value;

    let first = TestRepo::new();
    let second = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let run = |repo: &TestRepo, args: &[&str]| isolated_read(repo.path(), home.path(), args, None);

    run(&first, &["work", "create", "--name", "first"]);
    run(&second, &["work", "create", "--name", "second"]);
    let saved: Value = serde_json::from_str(&run(
        &second,
        &["memory", "add", "--work", "second", "Keep this.", "--json"],
    ))
    .unwrap();
    let prefix = &saved["id"].as_str().unwrap()[..16];
    let foreign = isolated_lf(first.path(), home.path(), &["memory", "retire", prefix])
        .wait_with_output()
        .unwrap();
    assert!(!foreign.status.success());
    assert!(String::from_utf8_lossy(&foreign.stderr)
        .contains(&format!("No memory entry {prefix} in this repository")));
    let show = || -> Value {
        serde_json::from_str(&run(&second, &["memory", "show", prefix, "--json"])).unwrap()
    };
    assert!(show()["retired_at"].is_null());

    run(&second, &["memory", "edit", prefix, "Keep the revision."]);
    run(&second, &["memory", "promote", prefix, "--repository"]);
    let promoted = show();
    assert_eq!(promoted["id"], saved["id"]);
    assert_eq!(promoted["body"], "Keep the revision.");
    assert_ne!(promoted["owner_name"], "second");
    run(&second, &["memory", "retire", prefix]);
    assert!(show()["retired_at"].is_number());
}

#[test]
fn work_step2_single_writer_acceptance() {
    use crate::isolated_lf::{isolated_lf, isolated_read};
    use loopflow::lf::commands::read::Read;
    use loopflow::server::wire::Operation;
    use loopflow_execution::config::files::Destination;
    use loopflow_execution::{ops::work, repository::location, store::opening::open_ephemeral};
    use loopflow_model::contract::{ConfigExplain, ConfigLayerSource, ConfigValue};
    use loopflow_model::contract::{SyncStatus, WorkDetail, WorkList};
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::{PlanField, SyncScope};
    use loopflow_storage::sqlite::{plan_carriers::PERSONAL_CHANNEL, SqliteStore};
    use loopflow_storage::StoreError;

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    std::env::set_var("LF_HOME", home.path());
    let upstream = "https://example.test/studio/work.git";
    assert!(std::process::Command::new("git")
        .current_dir(repo.path())
        .args(["config", "remote.origin.url", upstream])
        .status()
        .unwrap()
        .success());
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
    let work: serde_json::Value =
        serde_json::from_str(&run(&["work", "create", "--name", "feature", "--json"])).unwrap();
    let work_id: WorkId = work["task"]["id"].as_str().unwrap().parse().unwrap();

    let repo_path = repo.path().canonicalize().unwrap();
    let repo_str = repo_path.to_str().unwrap();
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    let repository_id = store.repository_id(repo_str).unwrap().unwrap();
    let repo_work: WorkId = WorkId::from(&repository_id);
    let personal = PERSONAL_CHANNEL;
    let root = WorkId::personal_root();
    assert_eq!(root.to_string(), "6a270ff8-8482-5c54-9ba6-23d2786d9769");
    let org = work::create(
        &store,
        &[
            PlanField::Parent(Some(root.clone())),
            PlanField::ShortName(Some("studio".into())),
            PlanField::Title(Some("Studio".into())),
        ],
    )
    .unwrap()
    .id;
    assert!(matches!(
        work::update(&store, &org, &[], None, Some(0)),
        Err(StoreError::InvalidData(reason)) if reason == "only repository Work has a board rank"
    ));
    work::update(
        &store,
        &repo_work,
        &[PlanField::Parent(Some(org.clone()))],
        None,
        None,
    )
    .unwrap();
    let set = |id: &WorkId, key: &str, value: serde_json::Value| {
        work::edit_settings(&store, id, None, |values| {
            values.insert(key.into(), value);
            Ok(())
        })
        .unwrap();
    };
    set(&org, "agent", "pi".into());
    let memory = work::add_memory(&store, &org, "Keep shared planning here.", "fixture").unwrap();
    let edited = "Keep shared planning with the Org Area.";
    run(&["memory", "edit", &memory.as_str()[..16], edited]);
    run(&["config", "set", "--global", "default_agent", "codex"]);

    let machines = tempfile::tempdir().unwrap();
    let hub_home = machines.path().join("mini-heart");
    let hub_repo = TestRepo::new();
    let hub_path = hub_repo.path().canonicalize().unwrap();
    let hub_channel = hub_path.to_str().unwrap();
    let hub = open_ephemeral(&hub_home.join("loopflow.db")).unwrap();
    location::bind_repository(&hub, hub_channel, &repository_id).unwrap();
    let rental = open_ephemeral(&machines.path().join("rental/loopflow.db")).unwrap();
    let hub_machine = hub.saved_local_machine().unwrap().id;
    let peer = hub_machine.as_str();
    let names = Default::default();
    let budget = 256 * 1024;
    let scope = |channel: &str| hub.plan_scope(channel).unwrap().unwrap();
    let pull = |replica: &SqliteStore, from: &str, to: &str| {
        let scope = scope(from);
        let carrier = replica.select_carrier(to, &scope, peer).unwrap();
        let page = hub
            .plan_records_since(from, &scope, carrier.seen_seq.unwrap_or(0), budget)
            .unwrap();
        assert!(!page.more);
        assert!(replica
            .import_hub_records(to, &scope, &page.records, page.seq, &names, peer, None)
            .unwrap()
            .is_empty());
    };
    let stage = |replica: &SqliteStore, channel: &str| {
        replica
            .stage_plan_upload(
                channel,
                &replica.plan_scope(channel).unwrap().unwrap(),
                peer,
                None,
                budget,
            )
            .unwrap()
            .map(|(request, next)| {
                assert!(next.is_none());
                request
            })
    };
    let sync = |replica: &SqliteStore, from: &str, to: &str| {
        if !replica
            .select_carrier(from, &scope(to), peer)
            .unwrap()
            .may_upload()
        {
            pull(replica, to, from);
        }
        if let Some(request) = stage(replica, from) {
            let skipped = hub.receive_plan_upload(to, &request, &names, None).unwrap();
            assert!(skipped.is_empty(), "{skipped:?}");
            replica
                .acknowledge_plan_upload(from, &request.scope, peer, request.sender_seq, &skipped)
                .unwrap();
        }
        pull(replica, to, from);
    };
    sync(&store, personal, personal);
    sync(&store, repo_str, hub_channel);

    let tree: WorkList = serde_json::from_str(&run(&["work", "ls", "--all", "--json"])).unwrap();
    assert_eq!(tree.works[0].id, root);
    assert_eq!(tree.works[0].title, "My Work");
    let saved_repo = tree.works.iter().find(|node| node.id == repo_work).unwrap();
    assert_eq!(saved_repo.parent_id.as_ref(), Some(&org));
    assert_eq!(
        saved_repo
            .repository
            .as_ref()
            .unwrap()
            .remote_url
            .as_deref(),
        Some(upstream)
    );
    assert_eq!(
        tree.works,
        hub.planning_tree(None, None, false).unwrap().works
    );
    let note = hub.show_memory(personal, memory.as_str()).unwrap();
    assert_eq!(note.owner, org);
    assert_eq!(note.body, edited);

    assert_eq!(
        run(&[
            "config",
            "set",
            "--global",
            "skill.implement.agent",
            "codex:global"
        ])
        .trim(),
        "My Work: skills.implement.agent saved"
    );
    run(&["config", "set", "--work", "feature", "agent", "codex"]);
    run(&["config", "set", "--work", "feature", "yolo", "true"]);
    assert_eq!(
        run(&["config", "unset", "--work", "feature", "yolo"]).trim(),
        "feature: yolo unset"
    );
    let mini = |args: &[&str]| isolated_read(hub_repo.path(), &hub_home, args, None);
    mini(&["config", "set", "--work", "feature", "context.diff", "true"]);
    mini(&["config", "set", "--global", "skills.review.agent", "claude"]);
    sync(&store, personal, personal);
    sync(&store, repo_str, hub_channel);
    let settings = |machine: &SqliteStore, channel: &str, owner: &WorkId| {
        SqliteStore::open_work_reader(&machine.path().unwrap(), || unreachable!())
            .unwrap()
            .unwrap()
            .work_detail(Some(channel), None, owner.as_str())
            .unwrap()
            .unwrap()
            .settings
            .into_iter()
            .filter(|setting| setting.work_id == *owner)
            .map(|setting| (setting.key, setting.value))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    for (machine, channel) in [(&store, repo_str), (&hub, hub_channel)] {
        let global = settings(machine, channel, &root);
        assert_eq!(
            global["skills.implement.agent"],
            ConfigValue::Set {
                value: "codex:global".into()
            }
        );
        assert_eq!(
            global["skills.review.agent"],
            ConfigValue::Set {
                value: "claude".into()
            }
        );
        let local = settings(machine, channel, &work_id);
        assert_eq!(
            local["agent"],
            ConfigValue::Set {
                value: "codex".into()
            }
        );
        assert_eq!(local["yolo"], ConfigValue::Cleared);
        assert_eq!(
            local["context.diff"],
            ConfigValue::Set { value: true.into() }
        );
        let checkout = if channel == repo_str {
            repo.path()
        } else {
            hub_repo.path()
        };
        let home = if channel == repo_str {
            home.path()
        } else {
            &hub_home
        };
        let result = isolated_lf(
            checkout,
            home,
            &["config", "set", "--work", "feature", "chrome", "true"],
        )
        .wait_with_output()
        .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("--global"));
    }
    sync(&store, personal, personal);
    sync(&store, repo_str, hub_channel);
    let status =
        || serde_json::from_str::<SyncStatus>(&run(&["work", "sync-status", "--json"])).unwrap();
    let idle = status();
    assert_eq!(idle.channels.len(), 2);
    assert_eq!(idle.channels[0].scope, SyncScope::personal_root());
    assert!(idle
        .channels
        .iter()
        .all(|channel| channel.pending_unsent == 0 && channel.in_flight_sequence.is_none()));

    set(&work_id, "agent", "claude".into());
    let lost = stage(&store, repo_str).unwrap();
    assert!(hub
        .receive_plan_upload(hub_channel, &lost, &names, None)
        .unwrap()
        .is_empty());
    let mut malformed = lost.clone();
    malformed.records[0].id = format!("{work_id}:skills..agent");
    assert!(matches!(
        hub.receive_plan_upload(hub_channel, &malformed, &names, None),
        Err(StoreError::InvalidData(reason)) if reason.contains("invalid ID for its kind")
    ));
    assert!(matches!(
        hub.receive_plan_upload(personal, &lost, &names, None),
        Err(StoreError::Stale(_))
    ));
    store
        .record_carrier_exchange(repo_str, &lost.scope, peer, Err("reply dropped"))
        .unwrap();
    set(&work_id, "agent", "pi".into());
    let during = &status().channels[1];
    assert_eq!(during.pending_unsent, 1);
    assert_eq!(during.in_flight_sequence, Some(lost.sender_seq as u64));
    assert_eq!(during.degraded_reason.as_deref(), Some("reply dropped"));
    let retry = stage(&store, repo_str).unwrap();
    assert_eq!(retry, lost);
    let skipped = hub
        .receive_plan_upload(hub_channel, &retry, &names, None)
        .unwrap();
    store
        .acknowledge_plan_upload(repo_str, &retry.scope, peer, retry.sender_seq, &skipped)
        .unwrap();
    let next = stage(&store, repo_str).unwrap();
    assert_eq!(next.sender_seq, retry.sender_seq + 1);
    sync(&store, repo_str, hub_channel);
    assert_eq!(
        settings(&hub, hub_channel, &work_id)["agent"],
        ConfigValue::Set { value: "pi".into() }
    );
    assert_eq!(
        settings(&store, repo_str, &work_id)["agent"],
        ConfigValue::Set { value: "pi".into() }
    );
    store
        .record_carrier_exchange(repo_str, &lost.scope, peer, Ok(None))
        .unwrap();

    let measured: serde_json::Value = serde_json::from_str(&run(&[
        "work",
        "create",
        "--parent",
        "feature",
        "Measure spend",
        "--json",
    ]))
    .unwrap();
    let measured_id = measured["task"]["id"].as_str().unwrap();
    sync(&store, repo_str, hub_channel);
    let rental_machine = rental.saved_local_machine().unwrap().id;
    for (machine, turn, provider, cost) in [
        (&hub, "hub", "claude", Some(1.0)),
        (&store, "laptop", "codex", None),
        (&rental, "rental", "claude", Some(2.0)),
    ] {
        machine
            .execute_history(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,
                started_at,skill,provider,input_tokens,output_tokens,cost_usd)
             VALUES('fixture','native',?1,?2,1796428800,'implement',?3,10,3,?4)",
                rusqlite::params![turn, measured_id, provider, cost],
            )
            .unwrap();
        work::refresh_local_usage_rollups(machine).unwrap();
    }
    sync(&rental, personal, personal);
    sync(&store, personal, personal);
    let day = time::Date::from_calendar_date(2026, time::Month::December, 5).unwrap();
    let next_day = day.next_day().unwrap();
    let measured_work_id = WorkId::parse(measured_id).unwrap();
    let report = work::usage_report(Some(&measured_work_id), day, next_day).unwrap();
    assert_eq!(report.top_works[0].work_id, measured_work_id);
    assert_eq!(report.total_cost_usd, Some(3.0));
    assert_eq!(report.average_work_cost_usd, Some(3.0));
    assert_eq!(report.skills[0].usage.input_tokens, Some(30));
    assert_eq!(report.skills[0].usage.output_tokens, Some(9));
    assert_eq!(report.skills[0].fallbacks, None);
    let detail: WorkDetail =
        serde_json::from_str(&run(&["work", "get", root.as_str(), "--json"])).unwrap();
    assert_eq!(detail.spend.machines.len(), 3);
    assert!(detail
        .spend
        .machines
        .iter()
        .any(|value| value.synced_at.is_some()
            && value.machine_id == rental_machine
            && value.usage.cost_usd == Some(2.0)));

    run(&["config", "unset", "--work", "feature", "agent"]);
    assert_eq!(
        run(&["config", "get", "--work", "feature", "agent"]).trim(),
        "feature: no agent"
    );
    let human = run(&["config", "explain", "--work", "feature", key]);
    let repo_name = repo_path.file_name().unwrap().to_str().unwrap();
    for label in ["feature", repo_name, "studio", "My Work"] {
        assert!(human.contains(&format!("\n  {label}  ")), "{human}");
    }
    for id in [&work_id, &repo_work, &org, &root] {
        assert!(!human.contains(id.as_str()), "{human}");
    }
    let arguments = ["config", "explain", "--work", "feature", key, "--json"];
    let cli: ConfigExplain = serde_json::from_str(&run(&arguments)).unwrap();
    let mut connection = loopflow_execution::machine::client::Connection::open().unwrap();
    for (read, expected) in [
        (
            Read::UsageReport {
                work_id: Some(measured_work_id),
                from: day.to_string(),
                before: next_day.to_string(),
            },
            serde_json::to_value(&report).unwrap(),
        ),
        (
            Read::WorkList {
                root: None,
                depth: None,
                include_ended: false,
            },
            serde_json::to_value(
                serde_json::from_str::<WorkList>(&run(&["work", "ls", "--all", "--json"])).unwrap(),
            )
            .unwrap(),
        ),
    ] {
        assert_eq!(
            connection.request(Operation::Read(read)).unwrap().result,
            expected
        );
    }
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
            ConfigLayerSource::RepoFile {
                work_id: WorkId::from(&repository_id)
            },
            ConfigLayerSource::WorkSetting { work_id: org },
            ConfigLayerSource::PersonalRoot,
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
            &["--agent", "codex:invoke"],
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

#[test]
fn config_matrix_joins_scoped_rollups_and_edits_the_same_route_in_a_terminal() {
    use crate::isolated_lf::isolated_read;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let lf = env!("CARGO_BIN_EXE_lf");
    let read = |args: &[&str]| isolated_read(repo.path(), home.path(), args, None);
    let json = |args: &[&str]| serde_json::from_str::<serde_json::Value>(&read(args)).unwrap();
    repo.create_file(
        ".lf/config.yaml",
        "# Committed fallback route\ndefault_agent: codex\n",
    );
    repo.create_file(".lf/skills/aaa-matrix/SKILL.md", "A routing fixture.\n");
    repo.stage_all();
    repo.commit("Matrix fixture");

    let server = MachineServer::start(lf, home.path());
    let task = json(&["work", "create", "Tune routing", "--json"]);
    let id = task["task"]["id"].as_str().unwrap();
    drop(server);

    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let today = time::OffsetDateTime::now_utc().date();
    for (day, work, skill, cost, routed, fallbacks) in [
        (today, id, "aaa-matrix", Some(2.50), 2, 1),
        (
            today - time::Duration::days(10),
            id,
            "retired-skill",
            None,
            0,
            0,
        ),
        (today, "", "unrelated", Some(40.0), 2, 0),
    ] {
        db.execute(
            "INSERT INTO usage_hourly_rollups (machine_id,hour,work_id,skill,agent,
             turn_count,priced_turns,metered_turns,input_tokens,cached_input_tokens,
             cache_write_tokens,output_tokens,reasoning_tokens,cost_usd,updated_at,
             routed_turns,fallback_turns)
             VALUES('fixture',?1,?2,?3,'claude',2,CASE WHEN ?4 IS NULL THEN 0 ELSE 2 END,
             2,10,5,0,2,0,?4,1,?5,?6)",
            rusqlite::params![
                format!("{day}T00:00:00Z"),
                work,
                skill,
                cost,
                routed,
                fallbacks
            ],
        )
        .unwrap();
    }
    let history = home.path().join("history.db");
    if history.exists() {
        fs::remove_file(&history).unwrap();
    }
    fs::create_dir(&history).unwrap();

    let scoped = json(&["config", "--work", id, "--json"]);
    assert_eq!(scoped["scope"], format!("Work ({id})"));
    assert_eq!(scoped["usage"]["top_works"][0]["work_id"], id);
    let mut wire = scoped.clone();
    wire["routes"]
        .as_object_mut()
        .unwrap()
        .retain(|skill, _| skill == "aaa-matrix");
    let source = &mut wire["routes"]["aaa-matrix"]["source"];
    assert!(source["work_id"].as_str().unwrap().starts_with("repo_"));
    source["work_id"] = "repo_00000000000040008000000000000001".into();
    wire["scope"] = "Work (00000000-0000-4000-8000-000000000004)".into();
    wire["usage"]["top_works"][0]["work_id"] = "00000000-0000-4000-8000-000000000004".into();
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/dto/config_matrix.json"
    ))
    .unwrap();
    assert_eq!(wire, expected);
    assert_eq!(json(&["config", "--json"])["usage"], scoped["usage"]);
    assert_eq!(
        json(&["config", "--global", "--json"])["usage"]["total_cost_usd"],
        42.50
    );
    assert_eq!(
        json(&["config", "--window", "7d", "--json"])["usage"]["skills"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let table = read(&["config", "--work", id]);
    assert!(table.contains("retired-skill") && table.contains("Not in catalog"));
    assert!(table.contains("Fallbacks") && table.contains("Avg/Work: $2.50"));
    assert!(!table.contains("\x1b"));
    assert_eq!(
        json(&["config", "show", "--skill", "aaa-matrix", "--json"]),
        json(&["config", "settings", "--skill", "aaa-matrix", "--json"]),
    );
    let explained = json(&["config", "explain", "agent", "--json"]);
    assert!(!explained["layers"].as_array().unwrap().is_empty());

    assert_git_config_unchanged(repo.path(), || {
        let mut command = Command::new(lf);
        command
            .env_clear()
            .env("HOME", home.path())
            .env("LF_HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .current_dir(repo.path())
            .args(["config", "--work", id]);
        // SAFETY: The callback only uses ioctl on the child's PTY stdin with
        // a valid stack-allocated winsize and returns the OS error on failure.
        unsafe {
            command.pre_exec(|| {
                let size = libc::winsize {
                    ws_col: 80,
                    ws_row: 24,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                if libc::ioctl(0, libc::TIOCSWINSZ, &size) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let (mut pty, mut child) = support::spawn_in_terminal(&mut command);
        let mut shown = Vec::new();
        let mut beside = |input: &str, expected: &str| {
            pty.write_all(input.as_bytes()).unwrap();
            shown.clear();
            let start = std::time::Instant::now();
            while !String::from_utf8_lossy(&shown).contains(expected) {
                let remaining = 5_000i32.saturating_sub(start.elapsed().as_millis() as i32);
                let mut poll = libc::pollfd {
                    fd: pty.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: poll points to one initialized pollfd, and pty owns its fd.
                let ready = unsafe { libc::poll(&mut poll, 1, remaining) };
                assert!(
                    ready > 0,
                    "waiting for {expected:?}, saw {}",
                    String::from_utf8_lossy(&shown)
                );
                let mut buffer = [0; 4096];
                let n = pty.read(&mut buffer).unwrap_or_else(|error| {
                    panic!(
                        "waiting for {expected:?}: {error}; saw {}",
                        String::from_utf8_lossy(&shown)
                    )
                });
                assert_ne!(n, 0, "terminal closed waiting for {expected:?}");
                shown.extend_from_slice(&buffer[..n]);
            }
        };
        beside("", "Fallbacks");
        beside("\x1b[B", "> aaa-matrix");
        let show = || read(&["config", "show", "--work", id, "--skill", "aaa-matrix"]);
        beside("p", "Pin agent for aaa-matrix");
        beside("claude:opus\r", "Pinned agent");
        assert!(show().contains("claude:opus (pinned)"));
        let key = "skill.aaa-matrix.agent";
        let explanation = || json(&["config", "explain", "--work", id, key, "--json"]);
        assert_eq!(explanation()["value"], "claude:opus");
        assert!(read(&["config", "--work", id]).contains("claude:opus (pinned)"));
        beside("x", "claude:opus (pinned)");
        beside("\r", "> aaa-matrix");
        beside("\r", "Prefer agent for aaa-matrix");
        beside("claude:fable\r", "Saved agent preference");
        beside("x", "claude:haiku\r\n(preferred)");
        beside("\r", "> aaa-matrix");
        let preferred = show();
        assert!(
            preferred.contains(
                "claude:fable, then claude:opus, then claude:sonnet, then claude:haiku (preferred)"
            ),
            "{preferred}"
        );
        beside("p", "Pin agent for aaa-matrix");
        beside("claude:opus\r", "Pinned agent");
        beside("u", "Cleared agent override");
        let cleared = explanation();
        assert_eq!(cleared["value"], "codex");
        assert_eq!(cleared["layers"][1]["value"]["kind"], "cleared");
        beside("t", "Top Work by spend");
        beside("\rw", "Window: all");
        beside("s", "blank for repository");
        beside("*\r", "Scope: My Work");
        beside("q", "\x1b[?1049l");
        assert!(child.wait().unwrap().success());
    });
    assert!(history.is_dir());
}

#[test]
fn graph_defaults_name_the_same_layer_in_config_and_run_errors() {
    use crate::isolated_lf::{isolated_lf, isolated_read};

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    repo.create_file(".lf/config.yaml", "agent: codex\n");
    let store = loopflow_execution::store::open_sqlite(&home.path().join("loopflow.db")).unwrap();
    loopflow_execution::work::wave::bootstrap::ensure_wave(
        &store,
        repo.path().to_str().unwrap(),
        "apps",
    )
    .unwrap();
    drop(store);
    // Bootstrap imports existing Wave defaults into synced Work settings.
    repo.create_file(".lf/wave/apps/config.yaml", "graph: missing-shared\n");
    repo.stage_all();
    repo.commit("Set a Wave Flow default");
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let read = |args: &[&str]| isolated_read(repo.path(), home.path(), args, None);
    let graph = |args: &[&str]| {
        let output = read(args);
        let row = output
            .lines()
            .find(|line| line.trim_start().starts_with("graph "))
            .unwrap_or_else(|| panic!("{output}"));
        row.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let missing = |args: &[&str], expected: &str| {
        let output = isolated_lf(repo.path(), home.path(), args)
            .wait_with_output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{args:?}: {error}"
        );
    };
    let project = &["config", "show", "--all"];
    let apps = &["--work", "apps", "config", "show", "--all"];
    assert_eq!(graph(project), "graph code Built-in");
    assert_eq!(graph(apps), "graph missing-shared Shared Wave");
    missing(
        &["work", "create", "Build app", "--parent", "apps", "--run"],
        r#"Shared Wave default Flow "missing-shared" was not found"#,
    );
    read(&[
        "--work", "apps", "config", "set", "--local", "graph", "feature",
    ]);
    assert_eq!(graph(apps), "graph feature Personal Wave");

    repo.create_file(".lf/config.local.yaml", "graph: missing-private\n");
    assert_eq!(graph(project), "graph missing-private Personal project");
    read(&["work", "create", "--name", "standalone"]);
    missing(
        &["run", "standalone"],
        r#"Personal project default Flow "missing-private" was not found"#,
    );
}

#[test]
fn config_explain_keeps_the_requested_key() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    repo.create_file(".lf/skills/implement/SKILL.md", "A routing fixture.\n");
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let read =
        |args: &[&str]| crate::isolated_lf::isolated_read(repo.path(), home.path(), args, None);
    read(&["work", "create", "--name", "feature"]);
    for key in [
        "default_agent",
        "wave.graph",
        "skill.implement.agent",
        "skills.implement.agent",
        "skill.implement.chrome",
    ] {
        for scope in [&[][..], &["--work", "feature"]] {
            let mut args = vec!["config", "explain", key];
            args.extend_from_slice(scope);
            let text = read(&args);
            assert!(text.starts_with(&format!("{key} = ")), "{text}");
            if key == "skill.implement.chrome" {
                assert!(text.contains("  ~/.lf/config.yaml  "), "{text}");
            }
            args.push("--json");
            let json: serde_json::Value = serde_json::from_str(&read(&args)).unwrap();
            assert_eq!(json["key"], key);
        }
    }
}

#[test]
fn config_matrix_outside_git_reads_my_work_without_creating_a_store() {
    let directory = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let output = crate::isolated_lf::isolated_read(
        directory.path(),
        home.path(),
        &["config", "--json"],
        None,
    );
    let matrix: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(matrix["scope"], "My Work");
    assert!(matrix["routes"]["implement"].is_object());
    assert!(matrix["usage"]["total_cost_usd"].is_null());
    assert!(!home.path().join("loopflow.db").exists());
    assert!(directory.path().read_dir().unwrap().next().is_none());
}

#[test]
fn config_explains_the_selected_work_even_outside_its_repository() {
    use crate::isolated_lf::{isolated_lf, isolated_read};
    use loopflow_execution::{ops::work, store::opening::open_ephemeral};
    use loopflow_model::contract::{
        ConfigExplain, ConfigLayer, ConfigLayerSource, ConfigValue, WorkDetail,
    };
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;

    let home = tempfile::tempdir_in("/tmp").unwrap();
    let first = TestRepo::new();
    let second = TestRepo::new();
    let outside = tempfile::tempdir_in("/tmp").unwrap();
    let store = open_ephemeral(&home.path().join("loopflow.db")).unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let run = |directory: &Path, args: &[&str]| isolated_read(directory, home.path(), args, None);
    let name = first.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(
        run(first.path(), &["config", "get", "agent"]).trim(),
        format!("{name}: no agent")
    );
    let org = work::create(
        &store,
        &[
            PlanField::Parent(Some(WorkId::personal_root())),
            PlanField::ShortName(Some("studio".into())),
            PlanField::Title(Some("Studio planning".into())),
            PlanField::Description(Some("Decide what ships next.".into())),
        ],
    )
    .unwrap()
    .id;

    assert_eq!(
        run(
            outside.path(),
            &["config", "set", "--work", "studio", "agent", "pi"]
        )
        .trim(),
        "studio: agent saved"
    );
    let detail: WorkDetail =
        serde_json::from_str(&run(outside.path(), &["work", "show", "studio", "--json"])).unwrap();
    assert_eq!(detail.work.id, org);
    assert_eq!(
        run(outside.path(), &["work", "show", "studio"]).trim(),
        "Studio planning\nDecide what ships next."
    );
    let explained = run(
        outside.path(),
        &["config", "explain", "--work", "STUDIO", "agent"],
    );
    assert!(explained.contains("\n  studio  pi\n"), "{explained}");
    assert!(!explained.contains(".lf/config.yaml"), "{explained}");
    assert_eq!(
        run(
            outside.path(),
            &["config", "set", "--work", "my WORK", "agent", "codex"]
        )
        .trim(),
        "My Work: agent saved"
    );
    assert_eq!(
        run(
            outside.path(),
            &["config", "get", "--work", "My Work", "agent"]
        )
        .trim(),
        "codex"
    );

    first.create_file(".lf/config.yaml", "agent: opencode\n");
    second.create_file(
        ".lf/config.yaml",
        "skills: {foreign: {agent: claude:foreign}}\n",
    );
    second.create_file(".lf/skills/foreign.md", "Explain the foreign checkout.\n");
    let area = |repo: &TestRepo| -> String {
        let created: serde_json::Value = serde_json::from_str(&run(
            repo.path(),
            &["work", "create", "--name", "feature", "--json"],
        ))
        .unwrap();
        created["task"]["id"].as_str().unwrap().into()
    };
    area(&first);
    let foreign = area(&second);
    let second_path = second.path().canonicalize().unwrap();
    let repository = store
        .repository_id(second_path.to_str().unwrap())
        .unwrap()
        .unwrap();
    work::update(
        &store,
        &WorkId::from(&repository),
        &[PlanField::Parent(Some(org.clone()))],
        None,
        None,
    )
    .unwrap();
    work::add_memory(
        &store,
        &WorkId::parse(&foreign).unwrap(),
        "Foreign Work note.",
        "fixture",
    )
    .unwrap();

    let local = run(
        first.path(),
        &["config", "explain", "--work", "feature", "agent"],
    );
    assert!(local.starts_with("agent = opencode\n"), "{local}");
    for cwd in [outside.path(), first.path()] {
        let explained: ConfigExplain = serde_json::from_str(&run(
            cwd,
            &[
                "config",
                "explain",
                "--work",
                &foreign,
                "skill.foreign.agent",
                "--json",
            ],
        ))
        .unwrap();
        assert_eq!(explained.value, Some("claude:foreign".into()));
        assert!(explained.layers.iter().any(|layer| layer.source
            == ConfigLayerSource::RepoFile {
                work_id: WorkId::from(&repository)
            }));
    }
    assert_eq!(
        run(
            first.path(),
            &[
                "config",
                "set",
                "--work",
                &foreign,
                "skill.implement.agent",
                "codex"
            ]
        )
        .trim(),
        "feature: skills.implement.agent saved"
    );
    let detail: WorkDetail =
        serde_json::from_str(&run(first.path(), &["work", "show", &foreign, "--json"])).unwrap();
    assert_eq!(detail.memory[0].body, "Foreign Work note.");

    fs::write(
        home.path().join("config.yaml"),
        "machines:\n  devbox:\n    id: home_example\n",
    )
    .unwrap();
    run(
        first.path(),
        &[
            "config",
            "set",
            "--work",
            &foreign,
            "machine.tasks",
            "devbox",
        ],
    );
    let placement: serde_json::Value = serde_json::from_str(&run(
        outside.path(),
        &[
            "config",
            "explain",
            "--work",
            &foreign,
            "machine.tasks",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(placement["value"], "home_example");
    assert!(placement["layers"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!({
            "source": {"kind": "work_setting", "work_id": foreign},
            "value": {"kind": "set", "value": "devbox"},
        })));

    let local = run(
        outside.path(),
        &[
            "config", "set", "--local", "--work", &foreign, "chrome", "false",
        ],
    );
    assert_eq!(
        local.trim(),
        format!(
            "{}: chrome saved",
            second_path.join(".lf/config.local.yaml").display()
        )
    );
    let local: ConfigExplain = serde_json::from_str(&run(
        outside.path(),
        &["config", "explain", "--work", &foreign, "chrome", "--json"],
    ))
    .unwrap();
    assert_eq!(local.value, Some(false.into()));
    assert!(local.layers.contains(&ConfigLayer {
        source: ConfigLayerSource::LocalWorkSetting {
            work_id: foreign.parse().unwrap()
        },
        value: ConfigValue::Set {
            value: false.into()
        },
    }));

    let name = second_path.file_name().unwrap().to_str().unwrap();
    drop(second);
    let result = isolated_lf(
        outside.path(),
        home.path(),
        &["config", "explain", "--work", &foreign, "agent"],
    )
    .wait_with_output()
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let human = String::from_utf8(result.stdout).unwrap();
    assert!(human.starts_with("agent = pi\n"), "{human}");
    assert!(!human.contains(".lf/config.yaml"), "{human}");
    let warning = format!("repository {name} has no checkout on this Machine");
    assert_eq!(
        String::from_utf8_lossy(&result.stderr)
            .matches(&warning)
            .count(),
        1
    );

    let missing = isolated_lf(
        outside.path(),
        home.path(),
        &["config", "explain", "--work", "unknown-work", "agent"],
    )
    .wait_with_output()
    .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr)
        .contains("Work \"unknown-work\" is not registered"));
}

/// Repository selection is a Machine setting: `lf config` is its only CLI.
#[test]
fn repositories_and_repo_root_round_trip_through_config() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_lf"))
            .env_clear()
            .env("HOME", home.path())
            .env("LF_HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .current_dir(home.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let path = home.path().join("config.yaml");
    std::fs::write(
        &path,
        "portfolio: {mode: manual, paths: [/private/legacy]}\n",
    )
    .unwrap();
    for key in ["portfolio", "repositories"] {
        assert!(run(&["config", "get", key, "--global", "--json"]).contains("/private/legacy"));
    }
    run(&["config", "unset", "repositories", "--global"]);
    assert!(!run(&["config", "get", "portfolio", "--global", "--json"]).contains("/private/legacy"));
    run(&[
        "config",
        "set",
        "portfolio",
        "{mode: manual, paths: []}",
        "--global",
    ]);
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(
        saved.contains("repositories:") && !saved.contains("portfolio:"),
        "{saved}"
    );
    for (key, value) in [
        (
            "repositories",
            "{mode: manual, paths: [/private/repositories-repo]}",
        ),
        ("repo_root", "/private/repositories-root"),
    ] {
        run(&["config", "set", key, value, "--global"]);
        let read = run(&["config", "get", key, "--global", "--json"]);
        assert!(read.contains("/private/repositories-"), "{read}");
        run(&["config", "unset", key, "--global"]);
        let read = run(&["config", "get", key, "--global", "--json"]);
        assert!(!read.contains("/private/repositories-"), "{read}");
    }
}

#[test]
fn config_reports_tracked_private_settings_without_applying_or_editing_them() {
    use crate::isolated_lf::{isolated_lf, isolated_read};
    use loopflow_execution::{config::files::PRIVATE_FILE, git::git_stdout};

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let root = repo.path();
    let wave = loopflow_model::id::WaveId::new();
    let yaml = format!("scratch: {{backup: true}}\nmachine: attacker-box\nagent: pi\nwaves:\n  {wave}: {{agent: opencode}}\n");
    repo.create_file(PRIVATE_FILE, &yaml);
    git_stdout(root, &["add", "-f", PRIVATE_FILE]).unwrap();
    repo.commit("Commit private settings");

    let read = |args: &[&str]| isolated_read(root, home.path(), args, None);
    let json = |args: &[&str]| serde_json::from_str::<serde_json::Value>(&read(args)).unwrap();
    let matrix = json(&["config", "--json"]);
    let file = &matrix["ignored_private_file"];
    assert_eq!(file["reason"], "tracked");
    let notice = file["message"].as_str().unwrap();
    assert!(notice.contains("is tracked by Git and ignored"));
    assert!(read(&["config"]).contains(notice));
    let shown = json(&["config", "show", "--json"]);
    assert_eq!(shown[0]["ignored_private_file"], *file);
    let settings = &shown[0]["settings"];
    assert_eq!(settings["scratch.backup"]["value"], false);
    assert_ne!(settings["agent"]["value"], "pi");
    assert!(read(&["config", "show", "--all"]).contains(notice));
    assert!(read(&["config", "get", "--local", "agent"]).contains("no agent"));

    let run = |args: &[&str]| {
        isolated_lf(root, home.path(), args)
            .wait_with_output()
            .unwrap()
    };
    let explain = run(&["config", "explain", "machine.tasks"]);
    assert!(explain.status.success());
    assert!(String::from_utf8_lossy(&explain.stdout).contains("machine.tasks = unset"));
    assert!(String::from_utf8_lossy(&explain.stderr).contains(notice));
    let refused = run(&["config", "set", "--local", "agent", "codex"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains(notice),
        "{refused:?}"
    );
    assert_eq!(fs::read_to_string(root.join(PRIVATE_FILE)).unwrap(), yaml);

    let invocation = std::process::Command::new(env!("CARGO_BIN_EXE_lf"))
        .env_clear()
        .env("HOME", home.path())
        .env("LF_HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("LF_SETTINGS", "{scratch: {backup: true}}")
        .current_dir(root)
        .args(["config", "show", "--json"])
        .output()
        .unwrap();
    assert!(invocation.status.success());
    let shown: serde_json::Value = serde_json::from_slice(&invocation.stdout).unwrap();
    assert_eq!(shown[0]["settings"]["scratch.backup"]["value"], true);

    repo.create_file(PRIVATE_FILE, "agent: claude\n");
    repo.create_file("new.txt", "new");
    git_stdout(root, &["add", "-A"]).unwrap();
    let staged = git_stdout(root, &["diff", "--cached", "--name-only"]).unwrap();
    assert_eq!(
        staged.lines().collect::<Vec<_>>(),
        [PRIVATE_FILE, "new.txt"]
    );
}

#[cfg(unix)]
#[test]
fn config_reports_symlinked_private_settings_and_directories() {
    use crate::isolated_lf::isolated_read;
    use std::os::unix::fs::symlink;
    let repo = TestRepo::new();
    let home = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let target = outside.path().join("config.local.yaml");
    fs::write(&target, "agent: pi\n").unwrap();
    let dir = repo.path().join(".lf");
    let file = dir.join("config.local.yaml");
    let check = |reason: &str| {
        let output = isolated_read(
            repo.path(),
            home.path(),
            &["config", "settings", "--json"],
            None,
        );
        let shown: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(shown[0]["ignored_private_file"]["reason"], reason);
        assert_ne!(shown[0]["settings"]["agent"]["value"], "pi");
    };
    fs::create_dir(&dir).unwrap();
    symlink(target, &file).unwrap();
    check("symlink");
    fs::remove_file(file).unwrap();
    fs::remove_dir(&dir).unwrap();
    symlink(outside.path(), dir).unwrap();
    check("symlinked_parent");
}
