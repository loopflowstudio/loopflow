//! Public commands must acquire only the repository context they actually use.

mod support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use loopflow_execution::installation::{self, ArtifactRole, InstallationState};
use loopflow_test_support::TestRepo;

fn command(home: &Path, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lf"));
    command
        .env_clear()
        .env("HOME", home)
        .env("LF_HOME", home.join(".lf"))
        .env("LF_BIN", env!("CARGO_BIN_EXE_lf"))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("NO_COLOR", "1")
        .current_dir(cwd)
        .args(args);
    // In-process fixtures claim Tasks as this test process's person; `lf` acts
    // as the same person, whatever Git identity the test repository carries.
    if let Some(person) = loopflow_execution::config::participant_name().unwrap() {
        command.env("LF_USER_NAME", person);
    }
    command
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn global_skill_sync_exports_loopflow_and_prunes_native_copies() {
    let home = tempfile::tempdir().unwrap();
    let originals = [
        ".claude/skills/synced/acct1/pdf/SKILL.md",
        ".claude/skills/synced/acct2/pdf/SKILL.md",
        ".codex/skills/.system/openai-docs/SKILL.md",
        ".claude/skills/workos/SKILL.md",
        ".codex/skills/advance/SKILL.md",
    ];
    let stale = [
        ".claude/skills/pdf-0ba5634c/SKILL.md",
        ".agents/skills/pdf-0ba5634c/SKILL.md",
        ".claude/skills/system-openai-docs/SKILL.md",
        ".agents/skills/system-openai-docs/SKILL.md",
        ".agents/skills/workos/SKILL.md",
    ];
    for (paths, text) in [
        (originals.as_slice(), "Native instructions."),
        (stale.as_slice(), "---\nloopflow: true\n---\nStale."),
        (&[".lf/skills/mine.md"][..], "Personal helper."),
    ] {
        for path in paths {
            let path = home.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }
    let run = |args: &[&str]| {
        let output = command(home.path(), home.path(), args).output().unwrap();
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        success(output)
    };

    let summary = run(&["self", "sync-skills", "--yes"]);
    assert!(summary.starts_with("synced skills ("));
    assert!(
        summary.ends_with(" written, 5 pruned, 0 skipped)\n"),
        "{summary}"
    );
    for path in stale {
        assert!(!home.path().join(path).exists(), "{path}");
    }
    for path in originals {
        assert_eq!(
            fs::read_to_string(home.path().join(path)).unwrap(),
            "Native instructions."
        );
    }
    for root in [".claude/skills", ".agents/skills"] {
        let root = home.path().join(root);
        let exported = |name: &str| fs::read_to_string(root.join(name).join("SKILL.md")).unwrap();
        assert!(exported("mine").contains("Personal helper."));
        let builtin = loopflow_definitions::builtins::get_builtin_skill("advance").unwrap();
        let (_, body) = loopflow_definitions::text::split_frontmatter(builtin).unwrap();
        assert!(exported("advance").ends_with(body));
        assert!(exported("code").contains("loopflow-kind: graph"));
        assert!(exported("research").contains("loopflow-kind: skill"));
    }

    let skills = run(&["skill", "ls", "--json"]);
    let skills: Vec<serde_json::Value> = serde_json::from_str(&skills).unwrap();
    let find = |name: &str| skills.iter().find(|entry| entry["name"] == name);
    assert!(find("mine").is_some());
    assert!(find("workos").is_some());
    assert_eq!(find("advance").unwrap()["source"], "builtin");
    assert!(skills.iter().all(|entry| {
        let name = entry["name"].as_str().unwrap();
        !name.starts_with("synced/") && !name.starts_with(".system/")
    }));
    assert!(run(&["help", "workos"]).contains("Native instructions."));

    assert_eq!(
        run(&["self", "sync-skills", "--yes"]),
        "synced skills (0 written, 0 pruned, 0 skipped)\n",
    );
}

#[test]
fn context_targets_measure_checkout_wave_and_refresh_local_edits() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    fs::create_dir_all(home.path().join(".lf")).unwrap();
    fs::create_dir_all(repo.path().join(".lf")).unwrap();
    fs::create_dir_all(repo.path().join(".lf/wave/local")).unwrap();
    fs::create_dir_all(repo.path().join("scratch")).unwrap();
    fs::write(
        home.path().join(".lf/config.yaml"),
        "context_budgets:\n  memory_tokens: 500\n  scratch_tokens: 600\n",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/config.yaml"),
        "agent: not-a-launchable-harness\ndocs: [missing.md]\ncontext:\n  budgets:\n    memory_tokens: 700\n    scratch_bytes: 10000\n",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/wave/local/GOAL.md"),
        "---\ncontext_budgets:\n  memory_tokens: 400\n---\nLocal objective.\n",
    )
    .unwrap();
    let scratch = repo.path().join(".lf/scratch/plan.md");
    fs::create_dir_all(scratch.parent().unwrap()).unwrap();
    fs::write(&scratch, "Pending work. ".repeat(500)).unwrap();
    let wave = loopflow_execution::work::wave::bootstrap::ensure_wave(
        &loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap(),
        repo.path().canonicalize().unwrap().to_str().unwrap(),
        "local",
    )
    .unwrap();
    let save = |body: &str| {
        success(
            command(
                home.path(),
                repo.path(),
                &["memory", "add", "--wave", "local", body],
            )
            .output()
            .unwrap(),
        )
    };
    save(&"Live decision and unresolved evidence. ".repeat(500));
    let query = || -> serde_json::Value {
        serde_json::from_str(&success(
            command(
                home.path(),
                repo.path(),
                &["memory", "budget", "--work", "local", "--json"],
            )
            .output()
            .unwrap(),
        ))
        .unwrap()
    };
    let report = query();
    assert_eq!(report["wave"], "local");
    assert!(report.get("goal_status").is_none());
    let budgets = &report["context"]["budgets"];
    assert_eq!(budgets["memory_tokens"]["value"], 400);
    assert_eq!(
        budgets["memory_tokens"]["source"],
        format!("work_settings/{wave}")
    );
    // Both files still set the retired scratch targets: they load and report none.
    for retired in ["scratch_tokens", "scratch_bytes", "input_tokens"] {
        assert!(budgets.get(retired).is_none(), "{retired}");
    }
    let usage = report["context"]["usage"].as_array().unwrap();
    assert_eq!(usage.len(), 1, "{usage:?}");
    assert!(usage[0]["tokens"].as_u64().unwrap() > usage[0]["token_limit"].as_u64().unwrap());
    let added = save("Live decision retained.");
    fs::write(scratch, "Pending work retained.").unwrap();
    let refreshed = query();
    assert!(refreshed["memory"]
        .as_array()
        .unwrap()
        .iter()
        .any(|note| note["id"] == added.trim()));
}

#[test]
fn explicit_home_ignores_retired_control_home_pins() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let source = tempfile::tempdir().unwrap();
    let store_path = home.path().join(".lf/loopflow.db");
    let store = loopflow_execution::store::open_sqlite(&store_path).unwrap();
    let source_db = source.path().join("loopflow.db");
    fs::write(&source_db, b"source must not be opened").unwrap();
    let marker = loopflow_execution::durable::MachineId::new();
    loopflow_execution::store::machines::add_machine(
        &store,
        &marker,
        "ssh://proof@example.invalid",
        "proof",
    )
    .unwrap();
    let output = command(
        home.path(),
        home.path(),
        &["machine", "add", "proof", "--label", "renamed"],
    )
    .env("LF_RUN_DIR", source.path().join("runs/parent"))
    .env("LF_CAPTURE_KEY", "run_parent")
    .output()
    .unwrap();
    success(output);
    let config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&fs::read_to_string(home.path().join(".lf/config.yaml")).unwrap())
            .unwrap();
    assert_eq!(config["machines"]["renamed"]["id"], marker.as_str());
    assert!(config["machines"].get("proof").is_none());
    assert_eq!(fs::read(source_db).unwrap(), b"source must not be opened");
    assert_eq!(fs::read_dir(source.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires disposable OS installation: scripts/test_task_installation.py"]
fn installation_uses_candidate_authority_from_any_checkout() {
    let account = installation::account_home().unwrap();
    assert!(Path::new("/.dockerenv").is_file());
    assert_eq!(account, Path::new("/home/lf-task-proof"));
    let _env = support::EnvGuard::with_home(&[], Some(&account));
    let outside = tempfile::tempdir().unwrap();
    let repo = TestRepo::new_in(&account);
    repo.create_branch("install-task");
    let task = support::register_task_with_pr(
        &account.join(".lf"),
        repo.path(),
        "install-task",
        &repo.head_sha(),
    );
    let root = installation::root().unwrap();
    for (index, (cwd, declaration)) in [
        (repo.path(), None),
        (outside.path(), Some(format!("task:{}", task.task.id))),
        (outside.path(), None),
    ]
    .into_iter()
    .enumerate()
    {
        // The first promotion retains the CLI that already serves the store.
        let target = outside.path().join(format!("lf-{index}"));
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lf"), &target).unwrap();
        let mut cmd = command(
            &account,
            cwd,
            &[
                "self",
                "install",
                "promote",
                "--cli-target",
                target.to_str().unwrap(),
            ],
        );
        if let Some(value) = declaration {
            cmd.env("LF_AS", value);
        }
        success(cmd.output().unwrap());
        let InstallationState::Settled(active) = installation::read_state(&root).unwrap() else {
            panic!("expected a settled installation");
        };
        let cli = active
            .selection
            .artifact_set
            .artifact(&ArtifactRole::Cli)
            .unwrap();
        assert_eq!(fs::read_link(&target).unwrap(), cli.path);
    }
}

#[test]
#[ignore = "requires disposable OS installation: scripts/test_task_installation.py"]
fn private_install_leaves_an_unreadable_task_registry_untouched() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let database = home.path().join(".lf/loopflow.db");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, b"not a compatible Task registry").unwrap();
    let target = home.path().join("lf");
    let output = command(
        home.path(),
        repo.path(),
        &[
            "self",
            "install",
            "promote",
            "--cli-target",
            target.to_str().unwrap(),
        ],
    )
    .output()
    .unwrap();
    success(output);
    assert_eq!(
        fs::read(database).unwrap(),
        b"not a compatible Task registry"
    );
    assert!(fs::symlink_metadata(&target).unwrap().is_file());
}

#[test]
fn work_ls_all_set_aside() {
    use loopflow_execution::store::machines;
    use loopflow_model::{durable::MachineId, id::WorkId, plan::PlanField};

    let Some(checkout_parent) = loopflow_storage::test_fixture::persistent_home() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    let missing = checkout_parent.path().join("missing-checkout");
    let id = loopflow_storage::test_fixture::repository(&store, missing.to_str().unwrap());
    let repository = WorkId::from(&id);
    store
        .save_work(
            &WorkId::new(),
            &[
                PlanField::Parent(Some(repository.clone())),
                PlanField::Title(Some("Retained child".into())),
            ],
            None,
        )
        .unwrap();
    let read = |args: &[&str]| success(command(home.path(), home.path(), args).output().unwrap());
    let fleet: loopflow_model::contract::FleetState =
        serde_json::from_str(&read(&["machine", "state", "--json"])).unwrap();
    let plain = read(&["work", "ls", "--all"]);
    assert_eq!(
        plain,
        format!(
            "My Work · saved plan\n\nSet aside (1)\n  {repository} — Checkout missing at {}. ({})\n",
            missing.display(),
            fleet.machines[0].display_name()
        )
    );
    assert_eq!(read(&["work", "ls"]), plain);
    let scoped = read(&["work", "ls", "--all", "--work", repository.as_str()]);
    assert!(
        scoped.contains("Retained child") && !scoped.contains("Set aside"),
        "{scoped}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&read(&["work", "ls", "--all", "--json"])).unwrap();
    assert_eq!(json["works"][2]["title"], "Retained child");

    machines::add_machine(&store, &MachineId::new(), "offline.invalid", "Mini").unwrap();
    let unread = success(
        command(home.path(), home.path(), &["work", "ls", "--all"])
            .env("PATH", home.path())
            .output()
            .unwrap(),
    );
    assert!(
        unread.contains("Retained child\n\nNothing set aside. No reading from Mini (unreachable: "),
        "{unread}"
    );

    // A broken socket must not make the saved plan unavailable.
    let socket = loopflow_execution::machine::socket_path_at(&home.path().join(".lf")).unwrap();
    std::os::unix::fs::symlink(&socket, &socket).unwrap();
    let unavailable = read(&["work", "ls", "--all"]);
    fs::remove_file(socket).unwrap();
    assert!(
        unavailable.contains("Retained child\n\nSet-aside standing unavailable: "),
        "{unavailable}"
    );
}

#[test]
fn unnamed_peers_keep_their_identity_only_in_machine_data() {
    use loopflow_model::durable::MachineId;

    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let registry = home.path().join(".lf");
    let _store = loopflow_execution::store::open_sqlite(&registry.join("loopflow.db")).unwrap();
    let read = |args: &[&str]| {
        success(
            command(home.path(), home.path(), args)
                .env("PATH", home.path()) // No ssh.
                .output()
                .unwrap(),
        )
    };
    let peer = MachineId::new();
    fs::write(
        registry.join("config.yaml"),
        format!("machines:\n  '': {{id: {peer}}}\nconnections:\n  {peer}: offline.invalid\n"),
    )
    .unwrap();
    let fleet: loopflow_model::contract::FleetState =
        serde_json::from_str(&read(&["machine", "state", "--json"])).unwrap();
    assert_eq!(fleet.machines[1].machine, peer);
    assert_eq!(fleet.machines[1].label, None);
    for output in [read(&["machine", "state"]), read(&["ready"])] {
        assert!(
            output.contains("another Machine: unreachable (could not start ssh)"),
            "{output}"
        );
        assert!(!output.contains("home_"), "{output}");
    }
    let work = read(&["work", "ls", "--all"]);
    assert!(
        work.ends_with("Nothing set aside. No reading from another Machine (unreachable: could not start ssh)\n"),
        "{work}"
    );
}

#[test]
fn machine_commands_and_catalog_work_without_git_or_a_repository() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let cwd = tempfile::tempdir().unwrap();
    let no_tools = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/bin/ps", no_tools.path().join("ps")).unwrap();
    for args in [
        vec!["skill", "ls"],
        vec!["flow", "show", "pursue"],
        vec!["help", "flow", "pursue"],
        vec!["machine", "auth", "ls"],
        vec!["work", "ls", "--all", "--json"],
    ] {
        let output = command(home.path(), cwd.path(), &args)
            .env("PATH", no_tools.path())
            .output()
            .unwrap();
        let stdout = success(output);
        if args == ["skill", "ls"] {
            assert!(stdout.contains("debug"));
            assert!(stdout.contains("unbreak"));
        }
        assert!(
            !cwd.path().join(".lf").exists(),
            "{args:?} wrote repository state"
        );
    }
}

#[test]
fn machine_hub_sync_exchanges_the_checkout_plan() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    success(
        command(home.path(), repo.path(), &["work", "create", "Plan me"])
            .output()
            .unwrap(),
    );
    let exchanged = success(
        command(home.path(), repo.path(), &["machine", "hub", "sync"])
            .output()
            .unwrap(),
    );
    assert!(!exchanged.trim().is_empty());
}

#[test]
fn machine_state_and_work_show_name_the_running_step_agent() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let run = |args: &[&str]| success(command(home.path(), repo.path(), args).output().unwrap());
    let created = run(&["work", "create", "--name", "viewer", "--json"]);
    let created: serde_json::Value = serde_json::from_str(&created).unwrap();
    let task = loopflow_model::id::WorkId::parse(created["task"]["id"].as_str().unwrap()).unwrap();
    run(&["work", "attend", "viewer"]);
    let idle = run(&["machine", "state"]);
    assert!(
        idle.lines()
            .any(|line| line == "  viewer (attended): Attending here with nothing running."),
        "{idle}"
    );

    run(&["work", "update", "viewer", "--auto", "on"]);
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    loopflow_execution::test_support::task_graph::live_codex_step(&store, &task, repo.path());
    let detail: serde_json::Value =
        serde_json::from_str(&run(&["work", "show", "viewer", "--json"])).unwrap();
    let sentence = detail["execution"]["sentence"].as_str().unwrap();
    let active = format!("{sentence} · Codex · gpt-6.2-sol");
    let state = run(&["machine", "state"]);
    let expected = format!("  viewer (attended): {active}");
    assert!(state.lines().any(|line| line == expected), "{state}");
    let shown = run(&["work", "show", "viewer"]);
    assert!(shown.contains(&format!("{active} · auto: on")), "{shown}");
}

#[test]
fn work_show_prints_the_auto_mark() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let run = |args: &[&str]| success(command(home.path(), repo.path(), args).output().unwrap());
    let created = run(&["work", "create", "Hold me", "--json"]);
    let created: serde_json::Value = serde_json::from_str(&created).unwrap();
    let id = created["task"]["id"].as_str().unwrap();
    assert!(!run(&["work", "show", id]).contains("auto:"));
    for state in ["on", "off"] {
        let answered = run(&["work", "update", id, "--auto", state, "--json"]);
        let answered: serde_json::Value = serde_json::from_str(&answered).unwrap();
        assert_eq!(answered["task"]["id"], id);
    }
    let shown = run(&["work", "show", id]);
    assert!(shown.contains(" · auto: off"), "{shown}");
}

#[test]
fn repository_errors_do_not_prevent_home_command_admission() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let cwd = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".lf")).unwrap();
    loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    let parent = loopflow_test_support::RunningParent::insert(&home.path().join(".lf/loopflow.db"));
    let child = |args: &[&str]| {
        parent
            .adopt(&mut command(home.path(), cwd.path(), args))
            .output()
            .unwrap()
    };
    let output = child(&["sync", "--plan"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Workspace commands need a Git checkout")
    );
    let identity = success(child(&["machine", "id"]));
    assert!(!identity.trim().is_empty());
    let output = command(home.path(), cwd.path(), &["set", "agent", "claude"])
        .output()
        .unwrap();
    success(output);
    let preferences: loopflow_execution::config::Config = serde_yaml_ng::from_str(
        &fs::read_to_string(cwd.path().join(".lf/config.local.yaml")).unwrap(),
    )
    .unwrap();
    assert_eq!(preferences.agent().unwrap(), "claude");
    // Your settings are the only thing a bare directory gains.
    let made: Vec<_> = fs::read_dir(cwd.path().join(".lf"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| !name.to_string_lossy().ends_with(".lock"))
        .collect();
    assert_eq!(made, ["config.local.yaml"]);
}

#[test]
fn named_work_and_repository_catalog_use_real_checkout_scope() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let outside = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let other = TestRepo::new();
    let linked = repo.create_named_worktree("list");
    let nested = repo.path().join("nested");
    fs::create_dir_all(&nested).unwrap();
    for root in [repo.path(), linked.as_path()] {
        fs::create_dir_all(root.join(".lf/skills")).unwrap();
        fs::write(
            root.join(".lf/skills/checkout-marker.md"),
            "A repository-specific skill.",
        )
        .unwrap();
    }
    for (name, root) in [("first", repo.path()), ("second", other.path())] {
        success(
            command(home.path(), root, &["work", "create", "--name", name])
                .output()
                .unwrap(),
        );
    }
    let all: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            outside.path(),
            &["work", "ls", "--all", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    let mut names: Vec<_> = all["works"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["short_name"].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["first", "second"]);
    let catalog = |cwd: &Path| {
        success(
            command(home.path(), cwd, &["skill", "ls"])
                .output()
                .unwrap(),
        )
    };
    assert!(!catalog(outside.path()).contains("checkout-marker"));
    for cwd in [repo.path(), nested.as_path(), linked.as_path()] {
        let output = success(
            command(home.path(), cwd, &["work", "list", "--named", "--json"])
                .output()
                .unwrap(),
        );
        let work: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(work.as_array().unwrap().len(), 1, "cwd: {}", cwd.display());
        assert_eq!(work[0]["task"]["short_name"], "first");
        assert!(catalog(cwd).contains("checkout-marker"));
    }
    assert!(!outside.path().join(".lf").exists());
}

#[test]
fn broken_git_metadata_is_not_treated_as_an_ordinary_folder() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let cwd = tempfile::tempdir().unwrap();
    fs::write(
        cwd.path().join(".git"),
        "gitdir: /nonexistent/loopflow-test-repository",
    )
    .unwrap();
    let output = command(home.path(), cwd.path(), &["skill", "ls"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot discover Git repository"));
}

#[test]
fn scheduled_install_preserves_the_account_schedule_from_a_private_home() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let cwd = tempfile::tempdir().unwrap();
    for frequency in [
        None,
        Some("daily"),
        Some("weekly"),
        Some("hourly"),
        Some("5min"),
    ] {
        let mut args = vec!["self", "install", "schedule"];
        args.extend(frequency);
        let output = success(command(home.path(), cwd.path(), &args).output().unwrap());
        assert!(
            output.contains("Not scheduling installation or cleanup for private Home"),
            "{output}"
        );
        assert!(!home.path().join("Library/LaunchAgents").exists());
        assert!(!home.path().join(".lf/logs").exists());
    }
    let output = command(
        home.path(),
        cwd.path(),
        &["self", "install", "schedule", "monthly"],
    )
    .output()
    .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value"));
}

#[test]
fn context_explanation_works_outside_git_and_preserves_unavailable_registry() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let output = success(
        command(home.path(), home.path(), &["--explain", "--json"])
            .output()
            .unwrap(),
    );
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["machine"]["state"], "unavailable");
    assert_eq!(report["task"]["state"], "unavailable");
    assert!(!home.path().join(".lf").exists());
}

#[test]
fn repo_selection_uses_machine_root_or_explicit_checkout_without_registration() {
    use std::os::unix::fs::symlink;
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let outside = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    fs::create_dir_all(home.path().join("src")).unwrap();
    symlink(repo.path(), home.path().join("src/example")).unwrap();
    fs::create_dir_all(repo.path().join(".lf/skills")).unwrap();
    fs::write(
        repo.path().join(".lf/skills/selected-marker.md"),
        "Selected checkout",
    )
    .unwrap();
    // A repository cannot change the root that selected it.
    fs::write(
        repo.path().join(".lf/config.yaml"),
        "repo_root: /unavailable\n",
    )
    .unwrap();
    for (cwd, selector) in [
        (outside.path(), "example"),
        (outside.path(), repo.path().to_str().unwrap()),
        (home.path(), "./src/example"),
        (outside.path(), "~/src/example"),
    ] {
        let output = success(
            command(home.path(), cwd, &["skill", "ls"])
                .env("LF_REMOTE_REPO", selector)
                .output()
                .unwrap(),
        );
        assert!(output.contains("selected-marker"), "{selector}: {output}");
    }
    assert!(!home.path().join(".lf/loopflow.db").exists());
    fs::create_dir_all(home.path().join(".lf")).unwrap();
    fs::create_dir_all(home.path().join("custom")).unwrap();
    symlink(repo.path(), home.path().join("custom/override")).unwrap();
    fs::write(home.path().join(".lf/config.yaml"), "repo_root: ~/custom\n").unwrap();
    let output = success(
        command(home.path(), outside.path(), &["skill", "ls"])
            .env("LF_REMOTE_REPO", "override")
            .output()
            .unwrap(),
    );
    assert!(output.contains("selected-marker"));
    assert!(!home.path().join(".lf/loopflow.db").exists());
}

#[test]
fn repo_selection_reports_resolved_missing_or_non_git_path_before_effects() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join("src/empty")).unwrap();
    for name in ["absent", "empty"] {
        let output = command(
            home.path(),
            outside.path(),
            &["task", "create", "--title", "Must not create"],
        )
        .env("LF_REMOTE_REPO", name)
        .output()
        .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr)
            .contains(home.path().join("src").join(name).to_str().unwrap()));
        assert!(!home.path().join(".lf/loopflow.db").exists());
    }
}

#[test]
fn repo_selection_rejects_another_tasks_identity_before_edit_or_checkout() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let selected = TestRepo::new();
    let other = TestRepo::new();
    let created: serde_json::Value = serde_json::from_str::<serde_json::Value>(&success(
        command(
            home.path(),
            other.path(),
            &["task", "create", "--title", "Keep original", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap()["task"]
        .clone();
    let id = created["id"].as_str().unwrap();
    for args in [
        vec!["work", "update", id, "--title", "Wrong repository"],
        vec!["task", "checkout", id],
        vec!["--work", id, ":", "Must not launch"],
    ] {
        let output = command(home.path(), other.path(), &args)
            .env("LF_REMOTE_REPO", selected.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("does not belong to selected repository"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let status = success(
        command(home.path(), other.path(), &["work", "pane", id, "--json"])
            .output()
            .unwrap(),
    );
    assert!(status.contains("Keep original"));
    assert!(!status.contains("Wrong repository"));
}

#[test]
fn repo_selection_carries_scoped_task_prefix_through_reads_and_writes() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let selected = TestRepo::new();
    success(
        command(
            home.path(),
            selected.path(),
            &["set", "--global", "default_agent", "codex"],
        )
        .output()
        .unwrap(),
    );
    let other = TestRepo::new();
    let first = "task_abcd1234400080000000000000000001";
    let second = "task_abcd1235400080000000000000000002";
    for (repo, id, title) in [
        (selected.path(), first, "Selected"),
        (other.path(), second, "Other"),
    ] {
        success(
            command(
                home.path(),
                repo,
                &["work", "create", "--name", "inbox", "--json"],
            )
            .output()
            .unwrap(),
        );
        let path = home.path().join(".lf/loopflow.db");
        let store = loopflow_execution::store::open_sqlite(&path).unwrap();
        let conn = rusqlite::Connection::open(path).unwrap();
        let wave: loopflow_model::id::WaveId = conn
            .query_row(
                "SELECT id FROM waves WHERE repo=?1 AND name='inbox'",
                [repo.canonicalize().unwrap().to_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let project = store.seed_project(&wave).unwrap().id;
        store
            .create_task(&loopflow_execution::work::task::NewTask {
                parent_task_id: None,
                repository_id: loopflow_execution::repository::location::ensure_repository(
                    &store,
                    repo.canonicalize().unwrap().to_str().unwrap(),
                )
                .unwrap(),
                due_date: None,
                id: loopflow_model::id::WorkId::parse(id).unwrap(),
                project_id: Some(project),
                title: title.into(),
                description: String::new(),
            })
            .unwrap();
    }
    // Checkout inference and explicit repository selection resolve the same Task.
    let inferred: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            selected.path(),
            &["work", "pane", "abcd", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(inferred["execution"]["task_id"], first);
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    assert!(store
        .task_by_issue("abcd")
        .unwrap_err()
        .to_string()
        .contains("multiple stable Tasks"));
    let repository = loopflow_execution::repository::location::ensure_repository(
        &store,
        selected.path().canonicalize().unwrap().to_str().unwrap(),
    )
    .unwrap();
    for (flag, value) in [
        ("LF_REMOTE_REPO", selected.path().to_str().unwrap()),
        ("LF_REPO_ID", repository.as_str()),
    ] {
        let status: serde_json::Value = serde_json::from_str(&success(
            command(
                home.path(),
                other.path(),
                &["work", "pane", "abcd", "--json"],
            )
            .env(flag, value)
            .output()
            .unwrap(),
        ))
        .unwrap();
        assert_eq!(status["execution"]["task_id"], first);
        success(
            command(
                home.path(),
                other.path(),
                &["work", "update", "abcd", "--title", "Changed selected"],
            )
            .env(flag, value)
            .output()
            .unwrap(),
        );
        // The launch front door must resolve the same ID before discovering the
        // missing checkout, rather than failing global prefix resolution.
        let launch = command(
            home.path(),
            other.path(),
            &["--work", "abcd", ":", "Do not launch"],
        )
        .env(flag, value)
        .output()
        .unwrap();
        assert!(!launch.status.success());
        let error = String::from_utf8_lossy(&launch.stderr);
        assert!(error.contains("has no checkout"), "{error}");
        assert!(!error.contains("multiple stable Tasks"), "{error}");
    }
    assert_eq!(
        store.task_by_issue(first).unwrap().unwrap().title,
        "Changed selected"
    );
    let untouched = store.task_by_issue(second).unwrap().unwrap();
    assert_eq!(untouched.title, "Other");
    assert!(untouched.worktree.is_none());
    success(
        command(
            home.path(),
            other.path(),
            &["task", "checkout", "abcd", "--json"],
        )
        .env("LF_REMOTE_REPO", selected.path())
        .output()
        .unwrap(),
    );
    let path = home.path().join(".lf/loopflow.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    let before = fs::read(&path).unwrap();
    let output = success(
        command(
            home.path(),
            other.path(),
            &[
                "--work",
                "abcd",
                "--explain",
                "--json",
                ":",
                "Preview seed only",
            ],
        )
        .env("LF_REMOTE_REPO", selected.path())
        .output()
        .unwrap(),
    );
    let preview: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(preview["task"]["value"], first);
    assert!(
        fs::read(path).unwrap() == before,
        "preview changed database bytes"
    );
}

#[test]
fn task_run_explain_reads_unstarted_work_without_preparing_it() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let created: serde_json::Value = serde_json::from_str::<serde_json::Value>(&success(
        command(
            home.path(),
            repo.path(),
            &[
                "task",
                "create",
                "--title",
                "Explain without starting",
                "--json",
            ],
        )
        .output()
        .unwrap(),
    ))
    .unwrap()["task"]
        .clone();
    let id = created["id"].as_str().unwrap();
    let path = home.path().join(".lf/loopflow.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(conn);
    let before = fs::read(&path).unwrap();
    let output = success(
        command(
            home.path(),
            repo.path(),
            &["task", "run", id, "--explain", "--json"],
        )
        .output()
        .unwrap(),
    );
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["resolution"]["task"]["value"], id);
    let inherited: serde_json::Value = serde_json::from_str(&success(
        command(home.path(), repo.path(), &["--explain", "--json"])
            .env("LF_AS", format!("task:{id}"))
            .output()
            .unwrap(),
    ))
    .unwrap();
    assert_eq!(inherited["task"]["value"], id);
    assert_eq!(inherited["task"]["source"], "inherited_declaration");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    assert!(
        fs::read(path).unwrap() == before,
        "preview changed database bytes"
    );
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    assert!(store.task_by_issue(id).unwrap().unwrap().worktree.is_none());
}

#[test]
fn open_explain_reads_a_plain_repository_without_initializing_or_launching() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let run = |args: &[&str]| command(home.path(), repo.path(), args).output().unwrap();
    let plain: serde_json::Value =
        serde_json::from_str(&success(run(&["open", "--explain", "--json"]))).unwrap();
    let folder = repo.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(plain["links"][0]["url"], format!("loopflow://{folder}"));
    assert!(plain["links"][0]["target"]["repo_id"].is_null());
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/example file.rs"), "fn main() {}\n").unwrap();
    let file_url = format!("loopflow://{folder}?path=src%2Fexample%20file.rs&line=1");
    let links: serde_json::Value =
        serde_json::from_str(&success(run(&["open", &file_url, "--link", "--json"]))).unwrap();
    assert_eq!(links[0]["url"], file_url);
    assert_eq!(links[0]["target"]["path"], "src/example file.rs");
    assert_eq!(links[0]["target"]["line"], 1);
    assert_eq!(links[0]["fallback_argv"][2], file_url);
    #[cfg(unix)]
    {
        let outside = home.path().join("outside.txt");
        fs::write(&outside, "outside checkout").unwrap();
        std::os::unix::fs::symlink(outside, repo.path().join("outside-link")).unwrap();
        let outside_url = format!("loopflow://{folder}?path=outside-link");
        assert!(!run(&["open", &outside_url, "--link", "--json"])
            .status
            .success());
    }
    assert!(success(run(&["open", "--explain"])).contains("Nothing was executed"));
    assert!(!home.path().join(".lf").exists());
    assert!(!repo.path().join(".lf/tmp").exists());

    // An unreadable registry is not an unregistered repository to initialize.
    fs::create_dir(home.path().join(".lf")).unwrap();
    let database = home.path().join(".lf/loopflow.db");
    fs::write(&database, "not SQLite").unwrap();
    assert!(!run(&["open", "--explain", "--json"]).status.success());
    assert_eq!(fs::read_to_string(database).unwrap(), "not SQLite");
}

#[test]
fn open_explain_preserves_state_and_matches_explicit_and_inferred_work() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("open-explain");
    support::register_task_with_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "open-explain",
        &repo.head_sha(),
    );
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let run = |args: &[&str]| command(home.path(), repo.path(), args).output().unwrap();
    let url = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&success(run(args))).unwrap()["links"][0]["url"]
            .clone()
    };
    let explicit = url(&["--work", "INF-123", "open", "--explain", "--json"]);
    let inferred = url(&["open", "--explain", "--json"]);
    assert_eq!(explicit, inferred);
    let folder = repo.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(explicit, format!("loopflow://{folder}/task/INF-123"));
    repo.create_file("tracked.rs", "fn main() {}\n");
    let file_url = format!("loopflow://{folder}/task/INF-123?path=tracked.rs&line=1");
    let links: serde_json::Value =
        serde_json::from_str(&success(run(&["open", &file_url, "--link", "--json"]))).unwrap();
    assert_eq!(links[0]["target"]["task"], "INF-123");
    assert_eq!(links[0]["target"]["path"], "tracked.rs");
    assert_eq!(links[0]["target"]["line"], 1);
    assert!(
        !run(&["open", "--session", "missing", "--explain", "--json"])
            .status
            .success()
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_eq!(
        fs::read(path).unwrap(),
        before,
        "explanation changed the registry"
    );
    assert!(!repo.path().join(".lf/tmp").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn open_delivers_exact_task_to_desktop_without_preparing_its_execution() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let created: serde_json::Value = serde_json::from_str::<serde_json::Value>(&success(
        command(
            home.path(),
            repo.path(),
            &["task", "create", "--title", "Open only", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap()["task"]
        .clone();
    let id = created["id"].as_str().unwrap();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let received = home.path().join("opening");
    fs::write(
        bin.join("open"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/opening\"\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("open"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // A caller inside a Desktop reaches that Desktop; nothing here is installed.
    let run = |args: &[&str]| {
        let output = command(home.path(), repo.path(), args)
            .env("PATH", &path)
            .env("LF_DESKTOP", "com.loopflow.mac.test")
            .output()
            .unwrap();
        serde_json::from_str::<serde_json::Value>(&success(output)).unwrap()
    };
    let preview = run(&["--work", id, "open", "--explain", "--json"]);
    assert!(!received.exists(), "preview launched the app");
    let report = run(&["--work", id, "open", "--host", "desktop", "--json"]);
    let receipt = &report["receipts"][0];
    assert_eq!(receipt["status"], "opening");
    assert_eq!(receipt["host"], "desktop");
    assert_eq!(preview["links"][0]["url"], receipt["url"]);
    let url = receipt["url"].as_str().unwrap();
    assert!(url.ends_with(&format!(
        "/task/{}",
        created["identifier"].as_str().unwrap()
    )));
    let received = fs::read_to_string(received).unwrap();
    assert!(
        received.starts_with("-b\ncom.loopflow.mac.test\n"),
        "{received}"
    );
    assert!(received.ends_with(&format!("{url}\n")));
    let conn = rusqlite::Connection::open(home.path().join(".lf/loopflow.db")).unwrap();
    let worktree: Option<String> = conn
        .query_row(
            "SELECT (SELECT path FROM workspaces WHERE work_id=?1)",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(worktree.is_none());
}

#[test]
fn task_run_explain_explicit_and_checkout_inferred_actions_preserve_all_state() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("explain-proof");
    let registered = support::register_task_with_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "explain-proof",
        &repo.head_sha(),
    );
    // A captured graph wins over the Project's feature selection.
    let graph = serde_json::json!({"name": "captured", "steps": [
        {"Skill":{"skill":{"name":"demo"},"id":"review","sources":[]}},
        {"Breakpoint":{"name":"after-review","sources":[]}}
    ]});
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO runs(task_id,graph,step,run_start,lf_process_id,updated_at) VALUES(?1,?2,'review','{\"index\":0}',?3,1)",
        rusqlite::params![registered.task.id.as_str(), graph.to_string(), loopflow_model::id::LfProcessId::new()],
    )
    .unwrap();
    support::record_graph(
        &home.path().join(".lf"),
        repo.path(),
        "prior",
        "prior-step",
        "succeeded",
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), repo.path(), args).output().unwrap(),
        ))
        .unwrap()
    };
    let explicit = read(&["task", "run", "INF-123", "--explain", "--json"]);
    let inferred = read(&["task", "run", "--explain", "--json"]);
    let scoped = read(&["--work", "INF-123", "task", "run", "--explain", "--json"]);
    assert_eq!(
        explicit["resolution"]["task"]["value"],
        registered.task.id.as_str()
    );
    assert_eq!(
        explicit["action"],
        serde_json::json!({"kind":"run","graph":"captured","take_up":false,"from":"review","stops_at":"after-review"})
    );
    for other in [&inferred, &scoped] {
        assert_eq!(explicit["action"], other["action"]);
        assert_eq!(explicit["impediments"], other["impediments"]);
        assert_eq!(
            explicit["resolution"]["execution_machine"],
            other["resolution"]["execution_machine"]
        );
    }
    let output = command(
        home.path(),
        repo.path(),
        &["--work", "UNKNOWN-1", "--explain", "task", "run", "INF-123"],
    )
    .output()
    .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("conflicting Work selections"));
    let text = success(
        command(home.path(), repo.path(), &["task", "run", "--explain"])
            .output()
            .unwrap(),
    );
    assert!(text.contains("Nothing was executed"), "{text}");
    let options = [
        ("--directive", " ", "directive cannot be empty"),
        ("--directive", "new direction", "already exists"),
        ("--name", "other-workspace", "already uses workspace name"),
        ("--name", "invalid/name", "workspace name"),
    ];
    let mut impediments = Vec::new();
    for (flag, value, expected) in options {
        let report = read(&["task", "run", "INF-123", flag, value, "--explain", "--json"]);
        let reason = report["impediments"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|reason| reason.as_str())
            .find(|reason| reason.contains(expected))
            .unwrap_or_else(|| panic!("missing {expected}: {report}"));
        impediments.push(reason.to_owned());
    }
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(
        fs::read(path).unwrap() == before,
        "preview changed database bytes"
    );
    // Launch rejects the same options before checkout/graph preparation.
    // Its ordinary Process observation is allowed, unlike the previews above.
    for ((flag, value, _), reason) in options.into_iter().zip(impediments) {
        let output = command(
            home.path(),
            repo.path(),
            &["task", "run", "INF-123", flag, value],
        )
        .output()
        .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&reason),
            "preview: {reason}; launch: {error}"
        );
    }
}

fn connection_session(home: &Path, cwd: &Path) -> loopflow_execution::session::LfSession {
    let store = loopflow_execution::store::open_sqlite(&home.join(".lf/loopflow.db")).unwrap();
    loopflow_execution::store::sessions::create_session(
        &store,
        loopflow_execution::session::LfSession {
            captured: None,
            caller_artifact_key: None,
            task_id: None,
            wave_id: None,
            graph_lf_process_id: None,
            bound_at: None,
            id: "connection-proof".into(),
            artifact_key: Some(uuid::Uuid::new_v4().simple().to_string()),
            input_published: true,
            cwd: cwd.to_path_buf(),
            skill: None,
            provider: Some("opencode".into()),
            model: None,
            node: None,
            iterations: None,
            interactive: true,
            repo: None,
            title: "Connection proof".into(),
            title_source: loopflow_execution::session::TitleSource::Human,
            request: None,
            completed_at: None,
            created_at: 1,
        },
        None,
    )
    .unwrap()
}

fn connection_history(db: &rusqlite::Connection, session: &loopflow_execution::session::LfSession) {
    // The input resumes the native conversation its captured row names.
    let named = db
        .execute(
            "UPDATE session_inputs SET provider_thread='native-proof',provider_account=NULL
             WHERE session_id=?1 AND receipt_key=?2",
            rusqlite::params![session.id, session.artifact_key.as_ref().unwrap()],
        )
        .unwrap();
    assert_eq!(named, 1);
}

#[test]
fn resume_rollover_explains_the_decision_and_opens_a_waiting_thread() {
    use loopflow_harness::HarnessKind;
    let repo = TestRepo::new();
    for harness in HarnessKind::ALL {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let _env = support::EnvGuard::with_home(&[], Some(home));
        let session = connection_session(home, repo.path());
        let native = uuid::Uuid::new_v4().to_string();
        let mut thread = native.clone();
        let earlier = "Earlier request in the old thread";
        let (source, row) = match harness {
            HarnessKind::Codex => (
                home.join(format!(
                    ".codex/sessions/2026/12/08/rollout-2026-12-08T10-00-00-{native}.jsonl"
                )),
                serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":earlier}}),
            ),
            HarnessKind::Claude => (
                loopflow_harness::transcript::live::claude_project(
                    &home.join(".claude"),
                    repo.path(),
                )
                .join(format!("{native}.jsonl")),
                serde_json::json!({"type":"user","userType":"external","message":{"content":earlier}}),
            ),
            HarnessKind::Pi => {
                let file = home.join("old-pi.jsonl");
                thread = file.to_str().unwrap().to_owned();
                (
                    file,
                    serde_json::json!({"type":"message","id":"request","message":{"role":"user","content":earlier}}),
                )
            }
            HarnessKind::Antigravity => (
                loopflow_harness::transcript::antigravity::file(
                    &home.join(".gemini/antigravity-cli"),
                    &native,
                ),
                serde_json::json!({"step_index":0,"type":"USER_INPUT","userInput":{"userResponse":earlier}}),
            ),
            HarnessKind::OpenCode => {
                thread = format!("ses_{}", native.replace('-', ""));
                (
                    home.join(".local/share/opencode/opencode.db"),
                    serde_json::json!({"text":earlier}),
                )
            }
        };
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        if harness == HarnessKind::OpenCode {
            let transcript = rusqlite::Connection::open(&source).unwrap();
            transcript
                .execute_batch("CREATE TABLE session_message(id,session_id,type,seq,data); CREATE TABLE session_v2(id TEXT PRIMARY KEY)")
                .unwrap();
            transcript
                .execute("INSERT INTO session_v2 VALUES(?1)", [&thread])
                .unwrap();
            transcript
                .execute(
                    "INSERT INTO session_message VALUES('request',?1,'user',1,?2)",
                    rusqlite::params![thread, row.to_string()],
                )
                .unwrap();
        } else {
            fs::write(&source, format!("{row}\n")).unwrap();
        }
        let db = rusqlite::Connection::open(home.join(".lf/loopflow.db")).unwrap();
        db.execute(
            "UPDATE agent_sessions SET provider=?2,provider_thread=?3,skill='default' WHERE id=?1",
            rusqlite::params![session.id, harness.as_str(), thread],
        )
        .unwrap();
        db.execute(
            "UPDATE session_inputs SET provider_thread=?2 WHERE session_id=?1",
            rusqlite::params![session.id, thread],
        )
        .unwrap();
        let history = loopflow_storage::history::fixture_writer(&home.join(".lf/loopflow.db"));
        let turn = |seconds: Option<i64>, peak: Option<i64>| {
            history
                .execute(
                    "INSERT OR REPLACE INTO turns(session_id,provider_thread,provider_turn,
                     started_at,ended_at,peak_request_tokens,tool_results)
                     VALUES(?1,?2,'last',unixepoch()-4201,unixepoch()-?3,?4,0)",
                    rusqlite::params![session.id, thread, seconds, peak],
                )
                .unwrap();
        };
        let explain = || -> serde_json::Value {
            serde_json::from_str(&success(
                command(
                    home,
                    repo.path(),
                    &["resume", &session.id, "--explain", "--json"],
                )
                .output()
                .unwrap(),
            ))
            .unwrap()
        };
        turn(Some(4200), Some(210000));
        let report = explain();
        assert_eq!(
            report["action"]["intent"], "new_thread",
            "{harness:?}: {report}"
        );
        assert_eq!(report["opening"]["label"], "Open here");
        let help = report["opening"]["help"].as_str().unwrap();
        assert!(
            help.contains("conversation log") && help.contains("210000 tokens"),
            "{help}"
        );
        let log = loopflow_execution::ops::session::local_capture_dir(session.input_key().unwrap())
            .unwrap()
            .join("conversation.md");
        assert!(!log.exists(), "explanation wrote {}", log.display());
        if harness != HarnessKind::OpenCode {
            continue;
        }

        for (age, peak) in [
            (Some(300), Some(210000)),
            (Some(4200), Some(60000)),
            (Some(4200), None),
            (None, Some(210000)),
        ] {
            turn(age, peak);
            assert_eq!(explain()["action"]["intent"], "resume", "{age:?} {peak:?}");
        }
        let set = |key, value| {
            success(
                command(home, repo.path(), &["set", "--global", key, value])
                    .output()
                    .unwrap(),
            );
        };
        turn(Some(1000), Some(210000));
        assert_eq!(explain()["action"]["intent"], "resume");
        set("rollover_idle_seconds", "900");
        assert_eq!(explain()["action"]["intent"], "new_thread");
        set("rollover_tokens", "0");
        assert_eq!(explain()["action"]["intent"], "resume");
        set("rollover_tokens", "150000");
        let hidden = source.with_extension("away");
        fs::rename(&source, &hidden).unwrap();
        let unavailable = explain();
        assert_eq!(unavailable["action"]["intent"], "resume", "{unavailable}");

        let bin = home.join("bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join("opencode");
        fs::write(
            &program,
            r#"#!/usr/bin/env python3
import os
from pathlib import Path
import sqlite3
import sys

args = sys.argv[1:]
if args == ["--version"]:
    print("1.0.0")
    sys.exit()
home = Path(os.environ["HOME"])
(home / "opening-argv").write_text("\n".join(args) + "\n")
database = home / ".local/share/opencode/opencode.db"
if database.is_file():
    with sqlite3.connect(database) as connection:
        connection.execute(
            "INSERT OR IGNORE INTO session_v2 VALUES(?)",
            (args[args.index("--session") + 1],),
        )
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        let open = || {
            let output = command(home, repo.path(), &["resume", &session.id])
                .env("PATH", &path)
                .output()
                .unwrap();
            let notice = String::from_utf8_lossy(&output.stderr)
                .contains("thread set aside: 210k tokens at its largest, idle 16m.");
            success(output);
            (
                fs::read_to_string(home.join("opening-argv")).unwrap(),
                notice,
            )
        };
        let current = || -> (String, String) {
            db.query_row(
                "SELECT i.receipt_key,i.provider_thread FROM session_inputs i
                 JOIN agent_sessions s ON s.current_capture=i.seq WHERE s.id=?1",
                [&session.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        let old = current();
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let (argv, notice) = open();
        assert!(argv.lines().any(|arg| arg == thread));
        assert!(!notice, "no notice when the native thread continues");
        assert_eq!(current(), old, "unreadable log should retain the input");
        fs::rename(hidden, &source).unwrap();

        let (argv, notice) = open();
        assert!(notice, "rollover should say what it did");
        let new = current();
        assert_ne!(new, old);
        assert!(argv.lines().any(|arg| arg == new.1));
        for expected in [
            earlier,
            "210000 tokens",
            "wait for the next message",
            log.to_str().unwrap(),
        ] {
            assert!(argv.contains(expected), "missing {expected:?}: {argv}");
        }
        assert!(fs::read_to_string(log).unwrap().contains(earlier));
        assert_eq!(explain()["action"]["intent"], "resume");
        let (argv, notice) = open();
        assert!(argv.lines().any(|arg| arg == new.1) && !notice);
        assert_eq!(current(), new, "the new thread has no completed turns yet");
        let (title, skill): (String, String) = db
            .query_row(
                "SELECT title,skill FROM agent_sessions WHERE id=?1",
                [&session.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, session.title);
        assert_eq!(skill, "default");
    }
}

#[test]
fn session_resume_explain_shares_explicit_native_and_inferred_selection_without_effects() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let session = connection_session(home.path(), repo.path());
    let db_path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    connection_history(&db, &session);
    db.execute(
        "UPDATE agent_sessions SET primary_scope='repository' WHERE id=?1",
        [&session.id],
    )
    .unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&db_path).unwrap();
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), repo.path(), args).output().unwrap(),
        ))
        .unwrap()
    };
    let explicit = read(&[
        "session",
        "resume",
        &session.id,
        "--explain",
        "--prepare",
        "--json",
    ]);
    let native = read(&[
        "session",
        "resume",
        "native-proof",
        "--explain",
        "--prepare",
        "--json",
    ]);
    let inferred = read(&["--json", "session", "resume", "--explain"]);
    assert_eq!(
        explicit["resolution"]["session"]["value"],
        session.id.as_str()
    );
    assert_eq!(
        explicit["resolution"]["session"],
        native["resolution"]["session"]
    );
    assert_eq!(
        inferred["resolution"]["session"]["value"],
        session.id.as_str()
    );
    assert_eq!(
        inferred["resolution"]["session"]["source"],
        "contextual_session"
    );
    assert_eq!(explicit["action"]["intent"], "resume");
    assert_eq!(explicit["action"]["prepare_only"], true);
    assert_eq!(inferred["action"]["prepare_only"], false);
    assert!(explicit["impediments"].as_array().unwrap().is_empty());
    // Explaining client state does not prepare launch argv or require a usable
    // child executable. Actual opening still owns that launch validation.
    let missing_bin: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            repo.path(),
            &[
                "session",
                "resume",
                &session.id,
                "--explain",
                "--prepare",
                "--json",
            ],
        )
        .env("LF_BIN", home.path().join("missing-lf"))
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(missing_bin["state"], explicit["state"]);
    assert_eq!(missing_bin["opening"], explicit["opening"]);
    assert_eq!(missing_bin["unavailable"], explicit["unavailable"]);
    let forked = read(&[
        "session",
        "resume",
        &session.id,
        "--fork",
        "--explain",
        "--prepare",
        "--json",
    ]);
    assert_eq!(explicit["action"]["fork"], false);
    assert_eq!(forked["action"]["fork"], true);
    // Another agent starts a new thread from the log instead of resuming.
    let other = read(&[
        "-a",
        "codex",
        "--json",
        "session",
        "resume",
        &session.id,
        "--explain",
    ]);
    assert_eq!(other["action"]["intent"], "new_thread", "{other}");
    assert_eq!(other["action"]["agent"], "codex");
    let text = success(
        command(
            home.path(),
            repo.path(),
            &["session", "resume", &session.id, "--explain"],
        )
        .output()
        .unwrap(),
    );
    assert!(text.contains("Resume saved provider history"), "{text}");
    assert!(text.contains("Nothing was executed"));
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_eq!(before, fs::read(db_path).unwrap());
    assert!(!home.path().join(".lf/runs").exists());
    assert!(!home.path().join(".lf/human-sessions").exists());
    let prepared = read(&["session", "resume", "native-proof", "--prepare", "--json"]);
    assert_eq!(prepared["id"], explicit["resolution"]["session"]["value"]);
    assert_eq!(prepared["state"], explicit["state"]);
    assert_eq!(prepared["action"], explicit["opening"]);
}

#[test]
fn session_resume_explain_preserves_missing_and_stale_evidence() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let read = |id: &str| -> serde_json::Value {
        serde_json::from_str(&success(
            command(
                home.path(),
                repo.path(),
                &["session", "resume", id, "--explain", "--prepare", "--json"],
            )
            .output()
            .unwrap(),
        ))
        .unwrap()
    };
    assert!(read("missing")["action"].is_null());
    assert!(!home.path().join(".lf/loopflow.db").exists());
    let session = connection_session(home.path(), repo.path());
    let db_path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&db_path).unwrap();
    let missing = read("unrecorded-native-conversation");
    assert!(missing["action"].is_null());
    assert_eq!(missing["resolution"]["session"]["state"], "unavailable");
    assert!(missing["unavailable"][0]
        .as_str()
        .unwrap()
        .contains("admission"));
    assert_eq!(read(&session.id)["action"]["intent"], "start");
    let clients = home
        .path()
        .join(".lf/runs")
        .join(&session.artifact_key.as_deref().unwrap()[..2])
        .join(session.artifact_key.as_ref().unwrap())
        .join("provider-clients");
    fs::create_dir_all(&clients).unwrap();
    let receipt = clients.join("stale.json");
    fs::write(&receipt, serde_json::json!({"schema_version":1,"pid":std::process::id(),"terminal_id":"stale","started_at":"2000-01-01T00:00:00Z"}).to_string()).unwrap();
    let stale = read(&session.id);
    assert_eq!(stale["state"], "unknown");
    assert_eq!(stale["opening"]["label"], "Try again");
    fs::write(&receipt, "unreadable receipt").unwrap();
    let invalid = read(&session.id);
    // Native receipt corruption does not replace recorded Process evidence.
    assert_eq!(invalid["state"], "unknown");
    assert_eq!(invalid["opening"], stale["opening"]);
    assert_eq!(fs::read_to_string(&receipt).unwrap(), "unreadable receipt");
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_eq!(before, fs::read(db_path).unwrap());
}

#[test]
fn session_resume_explain_observes_takeover_without_signaling_owned_client() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let session = connection_session(home.path(), repo.path());
    let script = home.path().join("opencode");
    fs::write(&script, "#!/bin/sh\nread line\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(&script)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let clients = home
            .path()
            .join(".lf/runs")
            .join(&session.artifact_key.as_deref().unwrap()[..2])
            .join(session.artifact_key.as_ref().unwrap())
            .join("provider-clients");
        fs::create_dir_all(&clients).unwrap();
        let receipt = clients.join("client.json");
        let bytes = serde_json::json!({"schema_version":1,"pid":child.id(),"terminal_id":"owned","started_at":time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap()}).to_string();
        fs::write(&receipt, &bytes).unwrap();
        let db_path = home.path().join(".lf/loopflow.db");
        let db = rusqlite::Connection::open(&db_path).unwrap();
        connection_history(&db, &session);
        db.execute("INSERT INTO processes(id,kind,trace_id,agent_session_id,pid,os_started_at,started_at) VALUES('00000000000040008000000000000001','agent','fixture',?1,?2,?3,?3)", rusqlite::params![session.id,child.id(),time::OffsetDateTime::now_utc().unix_timestamp()]).unwrap();
        db.execute(
            "UPDATE agent_sessions SET agent_process_id='00000000000040008000000000000001' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        let before = fs::read(&db_path).unwrap();
        for flag in [None, Some("--fork")] {
            let mut args = vec![
                "session",
                "resume",
                &session.id,
                "--explain",
                "--prepare",
                "--json",
            ];
            args.extend(flag);
            let report: serde_json::Value = serde_json::from_str(&success(
                command(home.path(), repo.path(), &args).output().unwrap(),
            ))
            .unwrap();
            assert_eq!(report["state"], "active", "{report}");
            assert!(
                report["impediments"].as_array().unwrap().is_empty(),
                "{report}"
            );
            assert_eq!(report["opening"]["label"], "Take over");
            assert!(child.try_wait().unwrap().is_none());
            assert_eq!(fs::read_to_string(&receipt).unwrap(), bytes);
        }
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        assert_eq!(before, fs::read(db_path).unwrap());
        assert_eq!(fs::read_dir(clients.parent().unwrap()).unwrap().count(), 1);
    }));
    let _ = child.kill();
    let _ = child.wait();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn session_resume_explain_never_probes_or_claims_a_live_endpoint() {
    use std::os::unix::net::UnixListener;
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let session = connection_session(home.path(), repo.path());
    let db_path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    connection_history(&db, &session);
    let socket_dir = tempfile::tempdir_in("/tmp").unwrap();
    let endpoint = socket_dir.path().join("live.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut child = Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // A held terminal with a retained driver: no provider or account is started.
    db.execute(
        "INSERT INTO processes(id,trace_id,started_at) VALUES('00000000000040008000000000000003','fixture',1)",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO processes(id,kind,trace_id,parent_lf_process_id,agent_session_id,attached_lf_process_id,attachment_token,endpoint,started_at) VALUES('00000000000040008000000000000002','agent','fixture','00000000000040008000000000000003',?1,'00000000000040008000000000000003','claim',?2,1)",
        rusqlite::params![session.id, endpoint.to_str().unwrap()]).unwrap();
    db.execute(
        "INSERT INTO held_terminals(id,holder_build,created_at) VALUES('00000000-0000-4000-8000-000000000004','fixture',1)",
        [],
    )
    .unwrap();
    db.execute("UPDATE agent_sessions SET provider='codex',agent_process_id='00000000000040008000000000000002',held_terminal_id='00000000-0000-4000-8000-000000000004',provider_thread='native-proof' WHERE id=?1", [&session.id]).unwrap();
    db.execute(
        "UPDATE processes SET pid=?1,os_started_at=?2 WHERE id='00000000000040008000000000000002'",
        rusqlite::params![child.id(), time::OffsetDateTime::now_utc().unix_timestamp()],
    )
    .unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&db_path).unwrap();
    let report: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            repo.path(),
            &["--json", "session", "resume", &session.id, "--explain"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(report["action"]["intent"], "view");
    assert_eq!(report["action"]["prepare_only"], false);
    assert!(report["unavailable"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap().contains("not probed")));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_eq!(before, fs::read(db_path).unwrap());
    assert!(!home.path().join(".lf/runs").exists());
    assert!(!home.path().join(".lf/human-sessions").exists());
    drop(child.stdin.take());
    child.wait().unwrap();
}

#[test]
fn repository_move_keeps_identity_work_and_sibling_checkouts() {
    let source = TestRepo::new();
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let old = root.join("before");
    success(
        Command::new("git")
            .args([
                "clone",
                source.path().to_str().unwrap(),
                old.to_str().unwrap(),
            ])
            .output()
            .unwrap(),
    );
    let sibling = root.join("before.work");
    success(
        Command::new("git")
            .current_dir(&old)
            .args(["worktree", "add", "-b", "work", sibling.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    fs::write(sibling.join("unfinished.txt"), "preserve me").unwrap();
    let nested = old.join("nested");
    success(
        Command::new("git")
            .current_dir(&old)
            .args(["worktree", "add", "-b", "nested", nested.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    fs::write(nested.join("unfinished.txt"), "nested edits").unwrap();
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    let wave = loopflow_execution::work::wave::bootstrap::ensure_wave(
        &store,
        old.to_str().unwrap(),
        "retained",
    )
    .unwrap();
    let identity = |path: &Path| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), path, &["repo", "--json"])
                .output()
                .unwrap(),
        ))
        .unwrap()
    };
    let before = identity(&old);
    let session: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            &old,
            &["-a", "codex", "resume", "--prepare", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    let moved = root.join("after");
    fs::rename(&old, &moved).unwrap();
    let after = identity(&moved);
    assert_eq!(before, after);
    assert_eq!(
        store.get_wave(&wave).unwrap().unwrap().repo(),
        moved.to_str().unwrap()
    );
    assert_eq!(identity(&sibling), after);
    assert_eq!(identity(&moved.join("nested")), after);
    assert_eq!(
        fs::read_to_string(moved.join("nested/unfinished.txt")).unwrap(),
        "nested edits"
    );
    assert_eq!(identity(&moved), after);
    let resumed: serde_json::Value = serde_json::from_str(&success(
        command(home.path(), &moved, &["resume", "--prepare", "--json"])
            .output()
            .unwrap(),
    ))
    .unwrap();
    assert_eq!(session["id"], resumed["id"]);
    assert!(session["id"].as_str().is_some());
    assert_eq!(resumed["cwd"], session["cwd"]);
    assert_eq!(
        fs::read_to_string(sibling.join("unfinished.txt")).unwrap(),
        "preserve me"
    );

    // Reusing the old name and remote creates a distinct repository.
    success(
        Command::new("git")
            .args([
                "clone",
                source.path().to_str().unwrap(),
                old.to_str().unwrap(),
            ])
            .output()
            .unwrap(),
    );
    assert_ne!(identity(&old)["id"], after["id"]);
    assert_eq!(identity(&moved), after);
    assert_eq!(
        store.list_waves(Some(old.to_str().unwrap())).unwrap().len(),
        0
    );
}

#[test]
fn repository_recovery_refuses_copies_and_reuses_verified_legacy_identity() {
    let original = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let store =
        loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    let old = original.path().canonicalize().unwrap();
    let id =
        loopflow_execution::repository::location::ensure_repository(&store, old.to_str().unwrap())
            .unwrap();
    let root = tempfile::tempdir().unwrap();
    let copy = root.path().join("copy");
    success(
        Command::new("cp")
            .args(["-R", old.to_str().unwrap(), copy.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    let rejected = command(home.path(), &copy, &["repo", "--json"])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert_eq!(store.repository_path(&id).unwrap().as_deref(), old.to_str());

    // A legacy registration has no physical locator. Recovery is explicit;
    // basename or remote equality cannot silently merge it with another clone.
    fs::remove_file(
        old.join(".git/loopflow")
            .join(
                loopflow_execution::store::machines::local_machine(&store)
                    .unwrap()
                    .id
                    .as_str(),
            )
            .join("loopflow-repository"),
    )
    .unwrap();
    let moved = root.path().join("moved");
    fs::rename(&old, &moved).unwrap();
    let recovered: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            &moved,
            &["repo", "--relocate", id.as_str(), "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(recovered["id"], id.as_str());
    let repeated = success(
        command(home.path(), &moved, &["repo", "--relocate", id.as_str()])
            .output()
            .unwrap(),
    );
    assert_eq!(repeated.trim(), id.as_str());
}

#[test]
fn repository_identity_binding_is_explicit_and_does_not_select_planning() {
    let source = TestRepo::new();
    let target = TestRepo::new();
    let source_home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(source_home.path()));
    let target_home = tempfile::tempdir().unwrap();
    for home in [source_home.path(), target_home.path()] {
        fs::create_dir_all(home.join(".lf")).unwrap();
        loopflow_execution::store::open_sqlite(&home.join(".lf/loopflow.db")).unwrap();
    }
    let identity: loopflow_execution::durable::RepositoryIdentity = serde_json::from_str(&success(
        command(source_home.path(), source.path(), &["repo", "--json"])
            .output()
            .unwrap(),
    ))
    .unwrap();
    let id = identity.id.to_string();
    assert_eq!(identity.locators, vec![identity.id.clone()]);
    let bound: loopflow_execution::durable::RepositoryIdentity = serde_json::from_str(&success(
        command(
            target_home.path(),
            target.path(),
            &["repo", "--bind", &id, "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(bound.id, identity.id);
    assert_eq!(bound.locators, vec![identity.id]);
    let store = loopflow_execution::store::open_sqlite(&target_home.path().join(".lf/loopflow.db"))
        .unwrap();
    let repo = target
        .path()
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(store.plan_carrier(&repo).unwrap().is_none());
    assert!(store.list_waves(None).unwrap().is_empty());
    let task: serde_json::Value = serde_json::from_str::<serde_json::Value>(&success(
        command(
            target_home.path(),
            target.path(),
            &[
                "task",
                "create",
                "--title",
                "Retain through association",
                "--json",
            ],
        )
        .output()
        .unwrap(),
    ))
    .unwrap()["task"]
        .clone();
    let task_id = task["id"].as_str().unwrap();
    let task_list = || {
        success(
            command(
                target_home.path(),
                target.path(),
                &["task", "list", "--json"],
            )
            .output()
            .unwrap(),
        )
    };
    assert!(task_list().contains(task_id));
    let other = loopflow_execution::durable::RepositoryId::new();
    let rebound = command(
        target_home.path(),
        target.path(),
        &["repo", "--bind", other.as_str()],
    )
    .output()
    .unwrap();
    assert_eq!(success(rebound).trim(), other.as_str());
    assert_eq!(store.repository_id(&repo).unwrap(), Some(other));
    assert!(task_list().contains(task_id));
    let prior = loopflow_execution::durable::RepositoryId::parse(&id).unwrap();
    assert_eq!(store.repository_path(&prior).unwrap(), Some(repo.clone()));
    let prior_path = success(
        command(target_home.path(), source.path(), &["repo", "path", &id])
            .output()
            .unwrap(),
    );
    assert_eq!(prior_path.trim(), repo);
    let through_prior: loopflow_execution::durable::RepositoryIdentity =
        serde_json::from_str(&success(
            command(
                target_home.path(),
                target.path(),
                &["--cwd", prior_path.trim(), "repo", "--json"],
            )
            .output()
            .unwrap(),
        ))
        .unwrap();
    assert_eq!(
        through_prior.id.as_str(),
        store.repository_id(&repo).unwrap().unwrap().as_str()
    );
    assert!(through_prior.locators.contains(&prior));
    assert!(through_prior.locators.contains(&through_prior.id));
    assert_eq!(through_prior.locators.len(), 2);
    let explained = success(
        command(
            target_home.path(),
            source.path(),
            &[
                "--cwd",
                prior_path.trim(),
                "task",
                "run",
                task_id,
                "--explain",
                "--json",
            ],
        )
        .output()
        .unwrap(),
    );
    assert!(explained.contains(task_id));
    assert!(
        explained.contains(prior.as_str()) && explained.contains("earlier_id"),
        "{explained}"
    );
    assert!(
        explained.contains(&format!("lf repo --bind {prior}")),
        "{explained}"
    );
    assert!(store.plan_carrier(&repo).unwrap().is_none());
}

#[test]
fn rebound_checkout_keeps_earlier_work_visible_and_explains_edits() {
    use serde_json::Value;
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let invoke = |args: &[&str]| command(home.path(), repo.path(), args).output().unwrap();
    let run = |args: &[&str]| success(invoke(args));
    let json = |args: &[&str]| serde_json::from_str::<Value>(&run(args)).unwrap();
    let old = run(&["repo"]);
    let old = old.trim();
    let area = json(&["work", "create", "--name", "billing", "--json"]);
    let area_id = area["task"]["id"].as_str().unwrap();
    let child = json(&[
        "work",
        "create",
        "Earlier invoice fix",
        "--parent",
        "billing",
        "--json",
    ]);
    let child_id = child["task"]["id"].as_str().unwrap();
    run(&["memory", "add", "--work", "billing", "Invoice rule"]);
    let idle = json(&["work", "create", "Never started", "--json"]);
    let idle_id = idle["task"]["id"].as_str().unwrap();
    let started = json(&["work", "create", "Started earlier", "--json"]);
    let started_id = started["task"]["id"].as_str().unwrap();
    let db = rusqlite::Connection::open(home.path().join(".lf/loopflow.db")).unwrap();
    db.execute(
        "INSERT INTO workspaces(work_id,repo_id,path) VALUES(?1,?2,?3)",
        rusqlite::params![started_id, old, repo.path().to_string_lossy()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,interactive,task_id,cwd,repo)
         VALUES('invoice-session','Invoice chat','human',unixepoch(),1,1,?1,?2,?2)",
        rusqlite::params![child_id, repo.path().canonicalize().unwrap().to_string_lossy()],
    )
    .unwrap();
    let other = loopflow_execution::durable::RepositoryId::new();
    run(&["repo", "--bind", other.as_str()]);
    run(&["work", "create", "New channel task"]);
    for args in [
        &["work", "ls", "--json"][..],
        &["task", "list", "--json"],
        &["work", "ls", "--all", "--json"],
    ] {
        let listed = run(args);
        assert!(
            listed.contains(child_id)
                && listed.contains(started_id)
                && listed.contains(area_id)
                && listed.contains("New channel task"),
            "{listed}"
        );
    }
    for args in [
        ["work", "ls", "--work", "billing", "--json"],
        ["task", "list", "--wave", "billing", "--json"],
    ] {
        let scoped = run(&args);
        assert!(
            scoped.contains(child_id) && !scoped.contains("New channel task"),
            "{scoped}"
        );
    }
    assert!(run(&["work", "show", "billing", "--json"]).contains(area_id));
    for address in ["billing", child_id] {
        let sessions = run(&["session", "ls", "--work", address, "--json"]);
        assert!(sessions.contains("invoice-session"), "{sessions}");
        run(&["session", "ls", "--finished", "--work", address]);
        assert!(run(&["memory", "ls", "--work", address]).contains("Invoice rule"));
    }
    let context = json(&["--work", child_id, "--explain", "--json"]);
    assert_eq!(context["repository"]["value"], old);
    assert_eq!(context["repository"]["source"], "earlier_id");
    let earlier_repository = format!("Repository: {old} (earlier_id)");
    let bind = format!("lf repo --bind {old}");
    let resume = run(&["session", "resume", "--work", child_id, "--explain"]);
    assert!(
        resume.contains(&earlier_repository)
            && resume.contains("invoice-session")
            && !resume.contains("Impediment:"),
        "{resume}"
    );
    let prepared = run(&[
        "session",
        "resume",
        "--work",
        child_id,
        "--prepare",
        "--json",
    ]);
    assert!(prepared.contains("invoice-session"), "{prepared}");
    run(&["work", "link", "ls", "billing"]);
    for args in [
        &["run", "billing", "--explain"][..],
        &["run", child_id, "--explain"],
        &["session", "resume", "--work", "billing", "--explain"],
        &["task", "checkout", idle_id, "--explain"],
        &["work", "update", child_id, "--title", "X", "--explain"],
    ] {
        let preview = run(args);
        assert!(
            preview.contains(&earlier_repository)
                && preview.contains(&bind)
                && preview.matches("Impediment:").count() == 1
                && !preview.contains("is not selected at"),
            "{args:?}: {preview}"
        );
    }
    let heading = format!("Earlier ID {old}");
    let plain = run(&["work", "ls"]);
    let (selected, earlier) = plain.split_once(&heading).unwrap();
    assert!(
        selected.contains("New channel task") && earlier.contains("Earlier invoice fix"),
        "{plain}"
    );
    assert!(run(&["work", "ls", "--work", "billing"]).contains(&heading));
    for args in [
        &["work", "update", "billing", "--title", "X"][..],
        &["run", child_id],
        &["task", "checkout", idle_id],
        &["session", "resume", "--work", "billing"],
        &["work", "link", "sync", "billing"],
        &["memory", "add", "--work", "billing", "note"],
        &["memory", "add", "--work", child_id, "note"],
        &["work", "create", "Child", "--parent", "billing"],
    ] {
        let output = invoke(args);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success()
                && error.contains(&format!(
                    "belongs to earlier ID {old}. Run `lf repo --bind {old}` to work on it here."
                )),
            "{args:?}: {error}"
        );
    }
    let set_aside = || {
        let fleet = json(&["machine", "state", "--json"]);
        assert!(
            fleet["machines"][0]["reading"]["value"]["repositories"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["repository_id"] == old && row["standing"] == "earlier_id"),
            "{fleet}"
        );
        fleet["set_aside"]["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == old)
    };
    assert!(!set_aside());
    db.execute(
        "UPDATE agent_sessions SET completed_at=unixepoch() WHERE id='invoice-session'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
        [started_id],
    )
    .unwrap();
    assert!(set_aside());
    run(&["work", "abandon", idle_id]);
    run(&["work", "complete", child_id]);
    run(&["work", "reopen", child_id]);
    run(&["work", "complete", child_id]);
    run(&["work", "complete", "billing"]);
    assert!(run(&["work", "ls", "--closed"]).contains(&heading));
    assert!(run(&["work", "ls", "--closed", "--json"]).contains(child_id));
    run(&["repo", "--bind", old]);
    run(&["work", "reopen", "billing"]);
    run(&["work", "update", "billing", "--title", "Billing v2"]);
    let preview = run(&["run", started_id, "--explain"]);
    assert!(
        preview.contains(&format!("Repository: {old} (selected_plan)")) && !preview.contains(&bind),
        "{preview}"
    );
    assert!(run(&["work", "ls", "--closed", "--json"]).contains(child_id));
}

#[test]
fn task_planning_explain_validates_mutations_without_changing_checkpointed_storage() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("planning-proof");
    let registered = support::register_task_with_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "planning-proof",
        &repo.head_sha(),
    );
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), repo.path(), args).output().unwrap(),
        ))
        .unwrap()
    };
    let edit = read(&[
        "work",
        "update",
        "INF-123",
        "--title",
        "New title",
        "--rank",
        "2",
        "--explain",
        "--json",
    ]);
    assert_eq!(
        edit["resolution"]["task"]["value"],
        registered.task.id.as_str()
    );
    assert_eq!(edit["action"]["kind"], "edit");
    assert_eq!(
        edit["action"]["fields"],
        serde_json::json!(["title", "rank"])
    );
    assert_eq!(edit["impediments"], serde_json::json!([]));
    let text = success(
        command(
            home.path(),
            repo.path(),
            &["work", "update", "INF-123", "--notes", "", "--explain"],
        )
        .output()
        .unwrap(),
    );
    assert!(text.contains("Intended action: edit description"));
    assert!(text.contains("Effect: Save changed fields"));
    assert!(text.contains("Nothing was saved, fetched or synchronized."));
    for (args, expected) in [
        (
            vec!["work", "update", "INF-123", "--explain", "--json"],
            "an update needs a title",
        ),
        (
            vec![
                "work",
                "update",
                "INF-123",
                "--title",
                "  ",
                "--explain",
                "--json",
            ],
            "title cannot be empty",
        ),
    ] {
        let refused = read(&args);
        assert!(refused["action"].is_null());
        assert!(
            refused["impediments"][0]
                .as_str()
                .unwrap()
                .contains(expected),
            "{refused}"
        );
    }
    let comment = read(&[
        "steer",
        "INF-123",
        "  Keep the draft  ",
        "--explain",
        "--json",
    ]);
    assert_eq!(
        comment["action"],
        serde_json::json!({"kind":"comment", "message":"Keep the draft", "steer":true, "refresh":false})
    );
    let created = read(&[
        "task",
        "create",
        "--wave",
        "task-pr-tests",
        "--title",
        "  A new Task  ",
        "--explain",
        "--json",
    ]);
    assert_eq!(created["action"]["kind"], "create", "{created}");
    assert_eq!(created["action"]["title"], "A new Task");
    assert_eq!(created["action"]["description"], "");
    assert_eq!(
        created["action"]["project"],
        registered.task.project_id.as_ref().unwrap().as_str()
    );
    assert_eq!(created["resolution"]["task"]["state"], "unbound");
    assert_eq!(created["impediments"], serde_json::json!([]));
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(
        fs::read(&path).unwrap() == before,
        "preview changed checkpointed storage"
    );
    assert!(!repo.path().join(".lf/tmp").exists());
}

#[test]
fn task_planning_explain_retains_deletion_and_missing_evidence() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), repo.path(), args).output().unwrap(),
        ))
        .unwrap()
    };
    let absent = read(&["task", "create", "--title", "New", "--explain", "--json"]);
    assert!(absent["action"].is_null());
    assert!(absent["unavailable"][0]
        .as_str()
        .unwrap()
        .contains("absent"));
    assert!(!home.path().join(".lf/loopflow.db").exists());
    support::bind_task_planning(&repo);
    repo.create_branch("planning-proof");
    let registered = support::register_task_with_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "planning-proof",
        &repo.head_sha(),
    );
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE tasks SET planning_deleted_at=1 WHERE id=?1",
        [registered.task.id.as_str()],
    )
    .unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    for args in [
        vec![
            "work",
            "update",
            "INF-123",
            "--title",
            "Changed",
            "--explain",
            "--json",
        ],
        vec!["steer", "INF-123", "Hello", "--explain", "--json"],
    ] {
        let refused = read(&args);
        assert!(refused["action"].is_null());
        assert!(
            refused["impediments"][0]
                .as_str()
                .unwrap()
                .contains("was deleted"),
            "{refused}"
        );
    }
    let missing = read(&[
        "work",
        "update",
        "INF-999",
        "--title",
        "Changed",
        "--explain",
        "--json",
    ]);
    assert!(missing["action"].is_null());
    assert!(missing["unavailable"][0]
        .as_str()
        .unwrap()
        .contains("nothing was fetched from the tracker"));
    let unregistered = read(&[
        "task",
        "create",
        "--wave",
        "not-registered",
        "--title",
        "New",
        "--explain",
        "--json",
    ]);
    assert_eq!(unregistered["resolution"]["wave"]["state"], "unavailable");
    assert!(unregistered["unavailable"][0]
        .as_str()
        .unwrap()
        .contains("the Wave was not registered and nothing was fetched from the tracker"));
    let report: loopflow_execution::ops::task::TaskPlanningExplanation =
        serde_json::from_value(unregistered).unwrap();
    assert!(report.render().contains("Project selection unavailable"));
    let standalone = read(&[
        "task",
        "create",
        "--title",
        "Standalone Task",
        "--explain",
        "--json",
    ]);
    assert_eq!(standalone["action"]["kind"], "create");
    assert!(standalone["action"]["project"].is_null());
    assert_eq!(standalone["resolution"]["wave"]["state"], "unbound");
    assert_eq!(standalone["impediments"], serde_json::json!([]));
    let invalid = read(&[
        "task",
        "create",
        "--wave",
        "task-pr-tests",
        "--explain",
        "--json",
    ]);
    assert!(invalid["action"].is_null());
    // Invalid creation input must not inherit the deleted Task in this checkout.
    assert_eq!(invalid["resolution"]["wave"]["state"], "unavailable");
    assert!(invalid["resolution"]["wave"]["reason"]
        .as_str()
        .unwrap()
        .contains("not been validated"));
    assert_eq!(invalid["resolution"]["task"]["state"], "unbound");
    assert!(invalid["impediments"][0]
        .as_str()
        .unwrap()
        .contains("title or piped text"));
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(fs::read(&path).unwrap() == before);
}

#[test]
fn task_planning_explain_create_uses_piped_input_and_previews_the_project_joined() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("creation-proof");
    let registered = support::register_task_with_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "creation-proof",
        &repo.head_sha(),
    );
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let notes = tempfile::NamedTempFile::new().unwrap();
    fs::write(notes.path(), "  First line\n\nA useful description.\n").unwrap();
    let mut invocation = command(
        home.path(),
        repo.path(),
        &[
            "task",
            "create",
            "--wave",
            "task-pr-tests",
            "--explain",
            "--json",
        ],
    );
    invocation.stdin(fs::File::open(notes.path()).unwrap());
    let preview: serde_json::Value =
        serde_json::from_str(&success(invocation.output().unwrap())).unwrap();
    assert_eq!(preview["action"]["title"], "First line");
    assert_eq!(
        preview["action"]["description"],
        "First line\n\nA useful description."
    );
    assert_eq!(preview["resolution"]["checkout"]["state"], "unbound");
    assert_eq!(
        preview["resolution"]["execution_machine"]["state"],
        "unbound"
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(fs::read(&path).unwrap() == before);

    db.execute(
        "UPDATE projects SET status='completed' WHERE id=?1",
        [registered.task.project_id.as_ref().unwrap().as_str()],
    )
    .unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let preview: serde_json::Value = serde_json::from_str(&success(
        command(
            home.path(),
            repo.path(),
            &[
                "task",
                "create",
                "--wave",
                "task-pr-tests",
                "--title",
                "Not admitted",
                "--explain",
                "--json",
            ],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    // Its Project ended: the Task still joins the Wave's one Project.
    assert_eq!(preview["impediments"], serde_json::json!([]));
    assert_eq!(
        preview["action"]["project"],
        registered.task.project_id.as_ref().unwrap().as_str(),
        "{preview}"
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(fs::read(&path).unwrap() == before);
    success(
        command(
            home.path(),
            repo.path(),
            &[
                "task",
                "create",
                "--wave",
                "task-pr-tests",
                "--title",
                "After the Project ended",
            ],
        )
        .output()
        .unwrap(),
    );
    let (tasks, projects): (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM tasks WHERE project_id=?1),
                    (SELECT count(*) FROM projects)",
            [registered.task.project_id.as_ref().unwrap().as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((tasks, projects), (2, 1));
}

#[test]
fn task_planning_explain_creation_provenance_follows_resolved_selection() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let path = home.path().join(".lf/loopflow.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let store = loopflow_execution::store::open_sqlite(&path).unwrap();
    let canonical = repo.path().canonicalize().unwrap();
    let selected = loopflow_execution::test_support::seed_wave_project(
        &store,
        canonical.to_str().unwrap(),
        "selected",
    )
    .unwrap();
    loopflow_execution::test_support::seed_wave_project(
        &store,
        canonical.to_str().unwrap(),
        "inbox",
    )
    .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    for (explicit, no_wave, declaration) in [
        (true, false, "unknown"),
        (false, false, selected.wave_id.as_str()),
        (false, false, "unknown"),
        (false, false, ""),
        (false, false, "  "),
        (false, true, selected.wave_id.as_str()),
        (false, true, "unknown"),
    ] {
        let mut invocation = command(
            home.path(),
            repo.path(),
            &["task", "create", "--title", "New", "--explain", "--json"],
        );
        invocation.env("LF_WAVE_ID", declaration);
        if !declaration.trim().is_empty() {
            invocation.env("LF_AS", format!("wave:{declaration}"));
        }
        if explicit {
            invocation.args(["--wave", "selected"]);
        }
        if no_wave {
            invocation.arg("--no-wave");
        }
        let preview: serde_json::Value =
            serde_json::from_str(&success(invocation.output().unwrap())).unwrap();
        if explicit {
            assert_eq!(
                preview["resolution"]["wave"]["value"],
                selected.wave_id.as_str()
            );
            assert_eq!(preview["resolution"]["wave"]["source"], "explicit");
            assert_eq!(preview["action"]["project"], selected.id.as_str());
        } else {
            assert_eq!(preview["resolution"]["wave"]["state"], "unbound");
            assert!(preview["action"]["project"].is_null());
            let report: loopflow_execution::ops::task::TaskPlanningExplanation =
                serde_json::from_value(preview.clone()).unwrap();
            assert!(report
                .render()
                .contains("create Task \"New\" without a Wave"));
        }
        assert_eq!(preview["resolution"]["task"]["state"], "unbound");
        assert_eq!(preview["impediments"], serde_json::json!([]));
        assert_eq!(
            preview["unavailable"],
            serde_json::json!(["Tracker freshness, queued tracker actions and concurrent saves are not read or reserved"])
        );
        assert_eq!(preview["resolution"]["repository"]["state"], "bound");
        assert_eq!(
            preview["resolution"]["repository_path"]["value"],
            canonical.to_str().unwrap()
        );
    }
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert!(fs::read(&path).unwrap() == before);
}

#[test]
fn task_checkout_explain_reuses_explicit_and_inferred_work_without_effects() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    support::bind_task_planning(&repo);
    repo.create_branch("checkout-proof");
    let registered = support::register_task_without_pr(
        &home.path().join(".lf"),
        &repo.path().canonicalize().unwrap(),
        "checkout-proof",
        &repo.head_sha(),
    );
    repo.create_file("draft.txt", "unfinished draft");
    let path = home.path().join(".lf/loopflow.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let before = fs::read(&path).unwrap();
    let git_before = checkout_snapshot(&repo.path().join(".git"));
    let read = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&success(
            command(home.path(), repo.path(), args).output().unwrap(),
        ))
        .unwrap()
    };
    let explicit = read(&["task", "checkout", "INF-123", "--explain", "--json"]);
    assert_eq!(
        explicit["resolution"]["task"]["value"],
        registered.task.id.as_str()
    );
    assert!(!explicit["action"].is_null(), "{explicit}");
    for args in [
        vec!["task", "checkout", "--explain", "--json"],
        vec![
            "--work",
            "INF-123",
            "task",
            "checkout",
            "--explain",
            "--json",
        ],
    ] {
        let report = read(&args);
        assert_eq!(report["action"], explicit["action"]);
        assert_eq!(report["impediments"], explicit["impediments"]);
        assert_eq!(
            report["resolution"]["task"]["value"],
            explicit["resolution"]["task"]["value"]
        );
    }
    let text = success(
        command(home.path(), repo.path(), &["task", "checkout", "--explain"])
            .output()
            .unwrap(),
    );
    assert!(text.contains("Observation only"), "{text}");
    let report = read(&[
        "task",
        "checkout",
        "INF-123",
        "--stack-on",
        "UNKNOWN-1",
        "--explain",
        "--json",
    ]);
    assert!(
        report["impediments"].to_string().contains("has no Task"),
        "{report}"
    );
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(checkout_snapshot(&repo.path().join(".git")), git_before);
    assert_eq!(
        fs::read_to_string(repo.path().join("draft.txt")).unwrap(),
        "unfinished draft"
    );
    // Execution consumes the same inferred target, without launching a Graph.
    for args in [
        vec!["task", "checkout", "--json"],
        vec!["--work", "INF-123", "task", "checkout", "--json"],
    ] {
        let checkout = read(&args);
        assert_eq!(
            checkout["task_id"],
            registered.task.id.as_str(),
            "{checkout}"
        );
    }
    // A placed parent whose branch is local only and which has no PR record.
    repo.create_branch("parent-proof");
    repo.checkout("checkout-proof");
    db.execute_batch(
        "CREATE TEMP TABLE parent AS SELECT * FROM tasks WHERE issue_identifier='INF-123';
         UPDATE parent SET id='task_00000000000040008000000000000124', issue_identifier='INF-124', external_issue_id='issue-parent';
         INSERT INTO tasks SELECT * FROM parent;
         DROP TABLE parent;
         INSERT INTO workspaces(work_id,repo_id,path,branch,base_commit,slug)
           SELECT 'task_00000000000040008000000000000124', repo_id, path || '.parent', 'parent-proof', base_commit, 'parent-proof'
           FROM workspaces;",
    )
    .unwrap();
    let stacked = read(&[
        "task",
        "checkout",
        "INF-123",
        "--stack-on",
        "INF-124",
        "--explain",
        "--json",
    ]);
    assert_eq!(stacked["impediments"], serde_json::json!([]), "{stacked}");
    let unavailable = stacked["unavailable"].to_string();
    for effect in [
        "stacking pushes INF-124's branch parent-proof to origin",
        "records an unpublished PR for INF-124",
    ] {
        assert!(unavailable.contains(effect), "{stacked}");
    }
    let parent_prs: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM pull_requests WHERE task_id='task_00000000000040008000000000000124'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parent_prs, 0);
    let pushed = std::process::Command::new("git")
        .current_dir(repo.bare_path())
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/heads/parent-proof",
        ])
        .status()
        .unwrap();
    assert!(!pushed.success());
}

fn checkout_snapshot(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(checkout_snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

#[test]
fn scoped_first_task_run_prepares_with_its_own_options() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    fs::create_dir_all(repo.path().join(".lf/graphs")).unwrap();
    fs::write(
        repo.path().join(".lf/graphs/first-start.yaml"),
        "- cmd: flow ls\n",
    )
    .unwrap();
    repo.stage_all();
    repo.commit("Fixture Graph");
    repo.push();
    let created: serde_json::Value = serde_json::from_str::<serde_json::Value>(&success(
        command(
            home.path(),
            repo.path(),
            &["task", "create", "--title", "First run", "--json"],
        )
        .output()
        .unwrap(),
    ))
    .unwrap()["task"]
        .clone();
    let id = created["id"].as_str().unwrap();
    success(
        command(
            home.path(),
            repo.path(),
            &[
                "-b",
                "--work",
                id,
                "task",
                "run",
                id,
                "first-start",
                "--name",
                "selected-first-checkout",
                "-a",
                "codex",
            ],
        )
        .output()
        .unwrap(),
    );
    let db = loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
    let task = db.task_by_issue(id).unwrap().unwrap();
    assert_eq!(task.workspace_slug, "selected-first-checkout");
    assert!(serde_json::to_value(&task).unwrap().get("agent").is_none());
    assert!(task.worktree.unwrap().join(".git").exists());
}

#[test]
fn repository_upgrade_enrolls_retained_linked_work_without_manual_binding() {
    for condition in ["retained", "alias", "branch-changed", "offline", "reused"] {
        let enrolls = matches!(condition, "retained" | "alias");
        let repo = TestRepo::new();
        let home = tempfile::tempdir().unwrap();
        let _env = support::EnvGuard::with_home(&[], Some(home.path()));
        let root = tempfile::tempdir().unwrap();
        let main = repo.path().canonicalize().unwrap();
        let checkout = root.path().canonicalize().unwrap().join("task");
        success(
            Command::new("git")
                .current_dir(&main)
                .args(["worktree", "add", "-b", "continuity"])
                .arg(&checkout)
                .output()
                .unwrap(),
        );
        let registered = support::register_task_with_pr(
            &home.path().join(".lf"),
            &main,
            "continuity",
            &repo.head_sha(),
        );
        let db = rusqlite::Connection::open(home.path().join(".lf/loopflow.db")).unwrap();
        db.execute(
            "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?2,?1,(SELECT repository_id FROM tasks WHERE id=?2))
             ON CONFLICT(work_id,repo_id) WHERE ended_at IS NULL AND work_id IS NOT NULL DO UPDATE SET path=excluded.path",
            rusqlite::params![checkout.to_str().unwrap(), registered.task.id.as_str()],
        )
        .unwrap();
        let store =
            loopflow_execution::store::open_sqlite(&home.path().join(".lf/loopflow.db")).unwrap();
        let id = store
            .repository_id(main.to_str().unwrap())
            .unwrap()
            .unwrap();
        let locator = main
            .join(".git/loopflow")
            .join(
                loopflow_execution::store::machines::local_machine(&store)
                    .unwrap()
                    .id
                    .as_str(),
            )
            .join("loopflow-repository");
        fs::remove_file(&locator).unwrap();
        fs::write(checkout.join("unpublished.txt"), "keep me").unwrap();
        match condition {
            "alias" => {
                let alias = root.path().join("alias");
                std::os::unix::fs::symlink(&checkout, &alias).unwrap();
                db.execute(
                    "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?2,?1,(SELECT repository_id FROM tasks WHERE id=?2))
                     ON CONFLICT(work_id,repo_id) WHERE ended_at IS NULL AND work_id IS NOT NULL DO UPDATE SET path=excluded.path",
                    rusqlite::params![alias.to_str().unwrap(), registered.task.id.as_str()],
                )
                .unwrap();
            }
            "branch-changed" => {
                success(
                    Command::new("git")
                        .current_dir(&checkout)
                        .args(["checkout", "-b", "unrelated"])
                        .output()
                        .unwrap(),
                );
            }
            "offline" => {
                fs::rename(&checkout, root.path().join("offline")).unwrap();
            }
            "reused" => {
                fs::rename(&main, root.path().join("original")).unwrap();
                success(
                    Command::new("git")
                        .args(["init", "-q"])
                        .arg(&main)
                        .output()
                        .unwrap(),
                );
            }
            _ => {}
        }
        let reads: Vec<_> = (0..3)
            .map(|_| {
                command(home.path(), &main, &["session", "list", "--json"])
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for read in reads {
            let result = read.wait_with_output().unwrap();
            if enrolls {
                success(result);
            } else {
                assert!(!result.status.success());
                assert!(String::from_utf8_lossy(&result.stderr).contains("--bind"));
            }
        }
        assert_eq!(locator.exists(), enrolls);
        assert_eq!(
            store.repository_id(main.to_str().unwrap()).unwrap(),
            Some(id.clone())
        );
        if enrolls {
            assert_eq!(fs::read_to_string(&locator).unwrap().trim(), id.as_str());
            assert_eq!(
                fs::read_to_string(checkout.join("unpublished.txt")).unwrap(),
                "keep me"
            );
            assert_eq!(
                success(command(home.path(), &checkout, &["repo"]).output().unwrap()).trim(),
                id.as_str()
            );
        }
    }
}

#[test]
fn repository_reuse_before_reopening_cannot_steal_work() {
    let original = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let old = original.path().canonicalize().unwrap();
    let before = success(command(home.path(), &old, &["repo"]).output().unwrap());
    let root = tempfile::tempdir().unwrap();
    let moved = root.path().join("moved");
    fs::rename(&old, &moved).unwrap();
    fs::create_dir(&old).unwrap();
    success(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&old)
            .output()
            .unwrap(),
    );
    let rejected = command(home.path(), &old, &["repo"]).output().unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--relocate"));
    let read = command(home.path(), &old, &["session", "list", "--json"])
        .output()
        .unwrap();
    assert!(!read.status.success());
    assert!(String::from_utf8_lossy(&read.stderr).contains("--relocate"));
    // Explicit recovery resolves the ambiguous reuse without enrolling it.
    assert_eq!(
        success(
            command(home.path(), &moved, &["repo", "--relocate", before.trim()])
                .output()
                .unwrap()
        ),
        before
    );
    assert_ne!(
        success(command(home.path(), &old, &["repo"]).output().unwrap()),
        before
    );
}

#[test]
fn repository_locators_isolate_machines_and_collapse_symlink_aliases() {
    let repo = TestRepo::new();
    let production = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(production.path()));
    let experiment = tempfile::tempdir().unwrap();
    let identify =
        |home: &Path, cwd: &Path| success(command(home, cwd, &["repo"]).output().unwrap());
    let original = identify(production.path(), repo.path());
    let experimental = identify(experiment.path(), repo.path());
    assert_ne!(original, experimental);
    let root = tempfile::tempdir().unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(repo.path(), &alias).unwrap();
    assert_eq!(identify(production.path(), &alias), original);
    let moved = root.path().join("moved");
    fs::rename(repo.path(), &moved).unwrap();
    assert_eq!(identify(experiment.path(), &moved), experimental);
    assert_eq!(identify(production.path(), &moved), original);
}

#[test]
fn repository_concurrent_reconciliation_retains_one_identity() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let original = success(
        command(home.path(), repo.path(), &["repo"])
            .output()
            .unwrap(),
    );
    let root = tempfile::tempdir().unwrap();
    let moved = root.path().join("moved");
    fs::rename(repo.path(), &moved).unwrap();
    let children: Vec<_> = (0..4)
        .map(|_| {
            command(home.path(), &moved, &["repo"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        assert_eq!(success(child.wait_with_output().unwrap()), original);
    }
}

#[test]
fn repository_move_with_a_separate_git_directory_keeps_work_readable() {
    let root = tempfile::tempdir().unwrap();
    let before = root.path().join("before");
    let git = root.path().join("git");
    success(
        Command::new("git")
            .args(["init", "-q", "--separate-git-dir"])
            .arg(&git)
            .arg(&before)
            .output()
            .unwrap(),
    );
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let identity = success(command(home.path(), &before, &["repo"]).output().unwrap());
    let after = root.path().join("after");
    fs::rename(&before, &after).unwrap();
    success(
        command(home.path(), &after, &["session", "list", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        success(command(home.path(), &after, &["repo"]).output().unwrap()),
        identity
    );
}

#[test]
fn a_missing_skill_still_fails() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let output = command(home.path(), repo.path(), &["no-such-skill"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn the_public_machine_name_follows_the_global_setting_into_ownership_records() {
    let home = tempfile::tempdir().unwrap();
    let _env = support::EnvGuard::with_home(&[], Some(home.path()));
    let repo = TestRepo::new();
    let run = |args: &[&str]| success(command(home.path(), repo.path(), args).output().unwrap());
    run(&[
        "work",
        "create",
        "--title",
        "Initialize the store",
        "--json",
    ]);
    let saved = || {
        rusqlite::Connection::open(home.path().join(".lf/loopflow.db"))
            .unwrap()
            .query_row(
                "SELECT public_name FROM machines WHERE is_local=1",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
    };
    run(&["config", "set", "machine.public", "studio", "--global"]);
    assert_eq!(saved().as_deref(), Some("studio"));
    run(&["config", "unset", "machine.public", "--global"]);
    assert_eq!(saved(), None);
}
