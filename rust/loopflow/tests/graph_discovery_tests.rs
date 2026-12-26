use crate::support;

use std::process::Command;

use loopflow_execution::durable::{GraphProcessFilter, GraphProcessPage};
use loopflow_execution::store::{open_ephemeral_store, open_store, StorageConfig};

#[test]
fn graph_inventory_wire_keeps_unknowns_and_requires_metadata() {
    let json = include_str!("../../../tests/fixtures/dto/graph_page.json");
    let page: GraphProcessPage = serde_json::from_str(json).unwrap();
    assert_eq!(page.entries[0].summary.name, "feature");
    assert_eq!(page.entries[0].repo, None);
    assert_eq!(
        serde_json::to_value(page).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    let mut missing: serde_json::Value = serde_json::from_str(json).unwrap();
    missing["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("continued_by");
    assert!(serde_json::from_value::<GraphProcessPage>(missing).is_err());
}

fn command(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
    for (name, _) in std::env::vars_os() {
        let key = name.to_string_lossy();
        if key.starts_with("LF_") || key.starts_with("LOOPFLOW_") {
            cmd.env_remove(name);
        }
    }
    cmd.current_dir(home)
        .args(args)
        .env("LF_HOME", home)
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("RUST_LOG", "off")
        .output()
        .unwrap()
}

#[test]
fn flow_definitions_read_one_directory_and_customize_only_after_migration() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    repo.create_file(
        ".lf/flows/probe.yaml",
        "- flow: flow-child-proof\n- checkpoint: approve\n",
    );
    repo.create_file(".lf/flows/flow-child-proof.yaml", "- implement\n");
    repo.stage_all();
    repo.commit("Commit canonical Flow definitions");
    repo.create_file(".lf/graphs/probe.yaml", "- interactive: explore\n");

    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
        for (name, _) in std::env::vars_os() {
            let key = name.to_string_lossy();
            if key.starts_with("LF_") || key.starts_with("LOOPFLOW_") {
                cmd.env_remove(name);
            }
        }
        cmd.current_dir(repo.path())
            .args(args)
            .env("LF_HOME", home.path())
            .output()
            .unwrap()
    };
    let stdout = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let listed = stdout(&["flow", "ls"]);
    assert!(listed.starts_with("# reading .lf/graphs/\n"), "{listed}");
    assert!(!listed.contains("flow-child-proof"), "{listed}");
    assert_eq!(
        stdout(&["flow", "show", "probe"]),
        "explore\ncheckpoint: after-explore\n"
    );
    let rejected = run(&["flow", "customize", "feature"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("git mv .lf/graphs .lf/flows"));
    assert!(!repo.path().join(".lf/flows/feature.yaml").exists());

    std::fs::remove_dir_all(repo.path().join(".lf/graphs")).unwrap();
    assert!(stdout(&["flow", "ls"]).starts_with("# reading .lf/flows/\n"));
    let show = stdout(&["flow", "show", "probe"]);
    assert_eq!(show, "implement\ncheckpoint: approve\n");
    assert_eq!(stdout(&["flow", "show", "probe"]), show);
    let entry: serde_json::Value =
        serde_json::from_str(&stdout(&["flow", "show", "probe", "--json"])).unwrap();
    assert_eq!(entry["source"], ".lf/flows/probe.yaml");
    let missing = run(&["flow", "show", "unknown-flow-proof"]);
    assert!(!missing.status.success());
    let why = String::from_utf8_lossy(&missing.stderr);
    assert!(
        why.contains(".lf/flows/") && why.contains("builtins"),
        "{why}"
    );
    assert!(stdout(&["flow", "customize", "feature"])
        .trim_end()
        .ends_with(".lf/flows/feature.yaml"));
    assert!(!home.path().join("loopflow.db").exists());

    repo.create_file(
        ".lf/flows/probe.yaml",
        "- flow: flow-child-proof\n- checkpoint: edited\n",
    );
    assert!(Command::new("git")
        .current_dir(repo.path())
        .args(["add", "-A"])
        .status()
        .unwrap()
        .success());
    let staged = Command::new("git")
        .current_dir(repo.path())
        .args(["diff", "--cached", "--name-status"])
        .output()
        .unwrap();
    assert!(staged.status.success());
    assert_eq!(
        String::from_utf8(staged.stdout).unwrap(),
        "A\t.lf/flows/feature.yaml\nM\t.lf/flows/probe.yaml\n"
    );
}

#[test]
fn flow_delivery_follows_composition_and_all_paths() {
    let repo = tempfile::tempdir().unwrap();
    let flows = repo.path().join(".lf/flows");
    std::fs::create_dir_all(&flows).unwrap();
    std::fs::write(
        flows.join("experiment.yaml"),
        r#"
- flow: pursue
- xor:
    paths:
      review:
        description: Publish for review
        flow: share
      stop:
        description: Keep the result local
"#,
    )
    .unwrap();
    std::fs::write(flows.join("draft.yaml"), "- cmd: publish --draft\n").unwrap();
    std::fs::write(flows.join("share.yaml"), "- cmd: submit\n").unwrap();
    std::fs::write(flows.join("post.yaml"), "- cmd: publish\n").unwrap();
    let json = command(repo.path(), &["flow", "ls", "--json"]);
    assert!(json.status.success(), "{json:?}");
    let catalog: Vec<loopflow_execution::graph::compiled::GraphCatalogEntry> =
        serde_json::from_slice(&json.stdout).unwrap();
    let listing = command(repo.path(), &["flow", "ls"]);
    assert!(listing.status.success());
    let lines = String::from_utf8(listing.stdout).unwrap();
    use loopflow_execution::task_graph::GraphDelivery::{Land, Publish};
    for (name, expected) in [
        ("plan", None),
        ("build", None),
        ("pursue", None),
        ("refresh", None),
        ("optimize", None),
        ("draft", None),
        ("redesign", Some(Publish)),
        ("deep-clean", Some(Publish)),
        ("experiment", Some(Publish)),
        ("share", Some(Publish)),
        ("post", Some(Publish)),
        ("code", Some(Land)),
        ("feature", Some(Land)),
        ("quick", Some(Land)),
        ("deliver", Some(Land)),
    ] {
        let entry = catalog.iter().find(|entry| entry.name == name).unwrap();
        let workflow = entry
            .workflow
            .as_ref()
            .unwrap_or_else(|| panic!("{name} failed to load: {:?}", entry.unavailable));
        assert_eq!(workflow.delivery, expected, "{name}");
        if expected.is_none() {
            assert!(workflow.breakpoints.is_empty(), "{name}");
        }
    }
    let line = |name: &str| {
        lines
            .lines()
            .find(|line| line.split_whitespace().next() == Some(name))
            .unwrap()
    };
    assert_eq!(
        line("experiment").split_whitespace().collect::<Vec<_>>(),
        ["experiment", "publishes"]
    );
    assert_eq!(line("code").split_whitespace().nth(1), Some("lands"));
    assert_eq!(line("draft"), "draft");
}

#[test]
fn graph_catalog_and_work_selection_read_the_same_graphs() {
    let repo = loopflow_test_support::TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_lf"));
        for (name, _) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
        {
            cmd.env_remove(name);
        }
        cmd.current_dir(repo.path())
            .env("LF_HOME", home.path())
            .args(args)
            .output()
            .unwrap()
    };
    std::fs::create_dir_all(repo.path().join(".lf/flows")).unwrap();
    std::fs::write(repo.path().join(".lf/flows/feature.yaml"), "- cmd: help\n").unwrap();
    let graphs = run(&["flow", "ls", "--json"]);
    assert!(graphs.status.success());
    let entry = |output: &std::process::Output| {
        serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout)
            .unwrap()
            .into_iter()
            .find(|entry| entry["name"] == "feature")
            .unwrap()
    };
    assert_eq!(entry(&graphs)["source"], ".lf/flows/feature.yaml");
    let shown = run(&["flow", "show", "feature", "--json"]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&shown.stdout).unwrap(),
        entry(&graphs)
    );
    let customized = run(&["flow", "customize", "feature"]);
    assert!(customized.status.success());
    let default = |address: Option<&str>| {
        let mut args = Vec::new();
        if let Some(address) = address {
            args.extend(["--work", address]);
        }
        args.extend(["config", "explain", "graph", "--json"]);
        let output = run(&args);
        assert!(output.status.success(), "{output:?}");
        let scope: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        scope["value"].clone()
    };
    assert_eq!(default(None), "code");
    let created = run(&["work", "create", "--name", "proof"]);
    assert!(created.status.success(), "{created:?}");
    let definition = repo.path().join(".lf/flows/feature.yaml");
    let selected = run(&["--work", "proof", "config", "set", "graph", "feature"]);
    assert!(selected.status.success(), "{selected:?}");
    assert_eq!(default(Some("proof")), "feature");
    assert_eq!(default(None), "code");
    std::fs::write(&definition, "invalid: true\n").unwrap();
    assert!(
        !run(&["--work", "proof", "config", "set", "graph", "feature"])
            .status
            .success()
    );
    assert!(entry(&run(&["flow", "ls", "--json"]))["unavailable"].is_string());
}

#[test]
fn showing_one_definition_survives_an_unreadable_graphs_directory() {
    let repo = tempfile::tempdir().unwrap();
    let run = |name: &str| command(repo.path(), &["flow", "show", name, "--json"]);
    std::fs::create_dir(repo.path().join(".lf")).unwrap();
    std::fs::write(repo.path().join(".lf/graphs"), "not a directory").unwrap();
    let shown = run("pursue");
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let entry: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(entry["name"], "pursue");
    assert!(entry["compiled"].is_object());
    assert!(!run("no-such-graph").status.success());
    assert!(
        !run("implement").status.success(),
        "skills are not Graph definitions"
    );

    std::fs::remove_file(repo.path().join(".lf/graphs")).unwrap();
    std::fs::create_dir(repo.path().join(".lf/graphs")).unwrap();
    std::fs::write(
        repo.path().join(".lf/graphs/pursue.yaml"),
        "invalid: true\n",
    )
    .unwrap();
    let invalid = run("pursue");
    assert!(invalid.status.success());
    let entry: serde_json::Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert!(entry["compiled"].is_null());
    assert!(entry["unavailable"].is_string());
}

/// A Graph run whose lf was SIGKILLed never wrote its end; the inventory
/// reads it ended from its own pid, before any liveness pass records it.
#[tokio::test]
async fn a_killed_graph_run_lists_as_stopped_and_a_live_one_as_current() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Command::new("git")
        .args(["init", "--quiet"])
        .arg(dir.path())
        .status()
        .unwrap()
        .success());
    open_ephemeral_store(&StorageConfig::sqlite(dir.path().join("loopflow.db")))
        .await
        .unwrap();
    let repo = loopflow_execution::repository::discover(dir.path())
        .unwrap()
        .to_string();
    let db = rusqlite::Connection::open(dir.path().join("loopflow.db")).unwrap();
    let running = |name: &str, child: &std::process::Child| {
        let id = support::record_graph(
            dir.path(),
            std::path::Path::new(&repo),
            name,
            "implement",
            "succeeded",
        );
        let birth = loopflow_execution::process::os_process::process_started_at(child.id())
            .unwrap()
            .unwrap();
        db.execute(
            "UPDATE run_attempts SET ended_at=NULL,exit_code=NULL,error=NULL,pid=?2,
                os_started_at=?3 WHERE lf_process_id=?1",
            rusqlite::params![id, child.id(), birth],
        )
        .unwrap();
        id
    };
    let mut killed_lf = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let mut live_lf = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let killed = running("killed", &killed_lf);
    let live = running("live", &live_lf);
    killed_lf.kill().unwrap();
    killed_lf.wait().unwrap();

    let store = open_store(&StorageConfig::sqlite(dir.path().join("loopflow.db")))
        .await
        .unwrap();
    let page = store
        .graph_inventory(
            &GraphProcessFilter {
                task_id: None,
                wave_id: None,
                state: None,
                repo: Some(repo.clone()),
                taskless: false,
                search: None,
            },
            None,
            std::num::NonZeroU32::new(100).unwrap(),
        )
        .await;
    live_lf.kill().unwrap();
    live_lf.wait().unwrap();
    let page = page.unwrap();
    let state = |id: &str| {
        page.entries
            .iter()
            .find(|entry| entry.summary.id == id)
            .unwrap()
            .summary
            .state
    };
    use loopflow_execution::session::GraphProcessSummaryState;
    assert_eq!(state(&killed), GraphProcessSummaryState::Stopped);
    assert_eq!(state(&live), GraphProcessSummaryState::Current);
}
