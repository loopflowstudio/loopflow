//! Desktop Wave lifecycle, saved Work identity, and legacy area import.

use std::cell::OnceCell;
use std::path::Path;

use loopflow::lf::commands::write::Write;
use loopflow::server::wire::Operation;
use loopflow_test_support::MachineServer;
use std::process::{Command, Output};

use loopflow_test_support::TestRepo;
use serde_json::Value;

/// One repository and one `LF_HOME`, so every command shares a planning store.
struct Lab {
    server: OnceCell<MachineServer>,
    repo: TestRepo,
    home: tempfile::TempDir,
}

impl Lab {
    fn new() -> Self {
        Self {
            server: OnceCell::new(),
            repo: TestRepo::new(),
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> &Path {
        self.repo.path()
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(loopflow_test_support::lf_binary());
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("LF_")
                || name.starts_with("LOOPFLOW_")
                || name.starts_with("LINEAR_")
            {
                command.env_remove(name.as_ref());
            }
        }
        command
            .current_dir(cwd)
            .env("HOME", self.home.path())
            .env("LF_HOME", self.home.path())
            .env("LF_BIN", loopflow_test_support::lf_binary())
            .env("LF_USER_NAME", "Fixture Person")
            .stdin(std::process::Stdio::null())
            .args(args);
        command
    }

    /// `lf <args>` in `cwd`, which must succeed; its JSON when it prints any.
    fn lf_in(&self, cwd: &Path, args: &[&str]) -> Value {
        let output = self.command(cwd, args).output().unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
    }

    fn lf(&self, args: &[&str]) -> Value {
        self.lf_in(self.path(), args)
    }

    /// Add a repository to the app's list, as Desktop does.
    fn join_portfolio(&self, repo: &Path) {
        self.write(Write::DesktopPortfolioSet {
            change: loopflow_execution::portfolio::PortfolioCommand::Add {
                paths: vec![repo.to_path_buf()],
            },
        })
        .unwrap();
    }

    fn write(&self, change: Write) -> anyhow::Result<Value> {
        self.server.get_or_init(|| {
            MachineServer::start(loopflow_test_support::lf_binary(), self.home.path())
        });
        crate::support::request_on_machine(self.home.path(), Operation::Write(change))
    }

    fn create_wave(&self, name: &str) -> Value {
        self.write(Write::WaveCreate {
            directory: self.path().into(),
            wave: name.into(),
            objective: None,
        })
        .unwrap()
    }

    fn remove_wave(&self, wave: &str, preview: bool) -> Value {
        self.write(Write::WaveRemove {
            directory: self.path().into(),
            wave: wave.into(),
            preview,
        })
        .unwrap()
    }

    fn task(&self, wave: &str, title: &str) -> String {
        self.lf(&[
            "work", "create", "--parent", wave, "--title", title, "--json",
        ])["task"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn live_waves_in(&self, cwd: &Path) -> Vec<String> {
        let listing = self.lf_in(cwd, &["work", "list", "--named", "--json"]);
        let mut names: Vec<String> = listing
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["task"]["identifier"].as_str().map(str::to_string))
            .collect();
        names.sort();
        names
    }

    fn live_waves(&self) -> Vec<String> {
        self.live_waves_in(self.path())
    }

    fn wave_of(&self, task: &str) -> Value {
        self.lf(&["work", "pane", task, "--json"])["row"]["task"]["area_id"].clone()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn removing_an_empty_wave_keeps_its_legacy_files_and_history() {
    let lab = Lab::new();
    let goal = ".lf/wave/research/GOAL.md";
    lab.repo
        .create_file(goal, "## Objective\n\nResearch notes\n");
    lab.repo.stage_all();
    lab.repo.commit("Legacy goal");
    let added = lab.create_wave("research");
    let head = git(&lab, &["rev-parse", "HEAD"]);
    let preview = lab.remove_wave("research", true);
    assert_eq!(preview["summary"][0], "research has no Tasks or Sessions.");
    assert_eq!(preview["summary"][1], "Work memory follows the repository.");

    let removed = lab.remove_wave("research", false);
    assert_eq!(removed["id"], added["id"]);
    assert_eq!(removed["files"]["state"], "unchanged");
    assert!(lab.path().join(goal).is_file());
    assert_eq!(git(&lab, &["rev-parse", "HEAD"]), head);
    assert!(git(&lab, &["status", "--porcelain"]).is_empty());
    assert!(lab.live_waves().is_empty());
    let history = lab.lf(&["work", "status", "research", "--json"]);
    assert_eq!(history["task"]["id"], added["id"]);
    assert_eq!(history["task"]["status"], "canceled");
    assert!(history["task"]["ended_at"].is_number());

    let again = lab.remove_wave("research", false);
    assert_eq!(again["already_removed"], true);
    assert_eq!(again["summary"][0], "research was already removed.");

    let fresh = lab.create_wave("research");
    assert_eq!(fresh["created"], true);
    assert_ne!(fresh["id"], added["id"], "re-adding mints a fresh Wave");

    // Desktop retries by id; the old id never reaches the new Wave at its address.
    let by_old_id = lab.remove_wave(added["id"].as_str().unwrap(), false);
    assert_eq!(by_old_id["already_removed"], true);
    assert_eq!(lab.live_waves(), ["research"]);
    assert!(lab.path().join(".lf/wave/research").exists());
}

#[test]
fn removing_a_wave_with_work_moves_open_tasks_and_keeps_history() {
    let lab = Lab::new();
    let desktop = lab.create_wave("desktop");
    let unstarted = lab.task("desktop", "Backlog idea");
    let started = lab.task("desktop", "Started work");
    let placed = lab.lf(&["checkout", &started, "--json"]);
    let closed = lab.task("desktop", "Closed work");
    lab.lf(&["task", "abandon", &closed, "--json"]);

    let preview = lab.remove_wave("desktop", true);
    assert_eq!(preview["moved"].as_array().unwrap().len(), 2);
    assert_eq!(preview["completed_tasks"], 1);
    let summary = preview["summary"].to_string();
    assert!(
        summary.contains("2 open Tasks move to the repository (1 started keeps its worktree"),
        "{summary}"
    );
    assert!(
        summary.contains("1 completed Task stays readable"),
        "{summary}"
    );

    // An interrupted removal: one Task already moved by hand.
    lab.lf(&["work", "update", &unstarted, "--parent", "none"]);
    let removed = lab.remove_wave("desktop", false);
    assert_eq!(removed["moved"].as_array().unwrap().len(), 1);
    assert_eq!(
        lab.wave_of(&closed),
        desktop["id"],
        "closed work keeps its history"
    );
    for task in [&unstarted, &started] {
        assert!(lab.wave_of(task).is_null(), "{task} left the Wave");
    }
    let after = lab.lf(&["work", "pane", &started, "--json"]);
    assert_eq!(after["execution"]["worktree"], placed["worktree"]);
    assert!(lab.live_waves().is_empty());

    let show = lab.lf(&["work", "status", removed["id"].as_str().unwrap(), "--json"]);
    assert_eq!(show["task"]["id"], removed["id"]);
}

#[test]
fn removing_a_child_wave_moves_tasks_and_memory_to_its_parent() {
    let lab = Lab::new();
    let product = lab.create_wave("product");
    lab.create_wave("product/desktop");
    lab.create_wave("product/cli");
    let saved = lab.lf(&[
        "memory",
        "add",
        "--wave",
        "product/desktop",
        "Keep sidebars narrow.",
        "--json",
    ]);
    let task = lab.task("product/desktop", "Sidebar");

    let preview = lab.remove_wave("product/desktop", true);
    assert_eq!(preview["destination"], "product");
    assert!(preview["summary"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("Work memory follows product.")));
    let removed = lab.remove_wave("product/desktop", false);
    assert_eq!(removed["destination"], "product");
    assert_eq!(lab.wave_of(&task), product["id"]);
    let memory = lab.lf(&["memory", "list", "--wave", "product", "--local", "--json"]);
    assert_eq!(memory["entries"][0]["id"], saved["id"]);
    assert_eq!(memory["entries"][0]["body"], "Keep sidebars narrow.");
    assert_eq!(lab.live_waves(), ["product", "product/cli"]);
    assert!(!lab.path().join(".lf/wave").exists());
}

#[test]
fn rename_keeps_identity_and_store_settings_and_refuses_a_taken_name() {
    let lab = Lab::new();
    let goal = ".lf/wave/product/GOAL.md";
    let config = ".lf/wave/product/config.yaml";
    lab.repo.create_file(goal, "Keep the product working.\n");
    lab.repo.create_file(config, "agent: codex\n");
    lab.repo.stage_all();
    lab.repo.commit("Legacy Wave");
    let head = git(&lab, &["rev-parse", "HEAD"]);
    let added = lab.create_wave("product");
    lab.create_wave("ops");
    let task = lab.task("product", "Keep me");

    let taken = lab
        .command(lab.path(), &["work", "update", "product", "--name", "ops"])
        .output()
        .unwrap();
    assert!(!taken.status.success());
    assert_eq!(lab.live_waves(), ["ops", "product"]);

    let renamed = lab.lf(&["work", "update", "product", "--name", "prod", "--json"]);
    assert_eq!(renamed["task"]["id"], added["id"]);
    assert_eq!(renamed["task"]["short_name"], "prod");
    assert_eq!(lab.wave_of(&task), added["id"]);
    assert_eq!(
        lab.lf(&["work", "status", "prod", "--json"])["task"]["description"],
        "Keep the product working.\n"
    );
    assert_eq!(
        lab.lf(&["--work", "prod", "config", "get", "agent", "--json"])["value"],
        "codex"
    );
    assert!(lab.path().join(goal).is_file());
    assert!(!lab.path().join(".lf/wave/prod").exists());
    assert_eq!(git(&lab, &["rev-parse", "HEAD"]), head);
    assert!(git(&lab, &["status", "--porcelain"]).is_empty());
}

#[test]
fn a_repository_joining_the_portfolio_registers_its_authored_waves_but_not_removed_ones() {
    let lab = Lab::new();
    let archive_id = "8ae21a68-8940-4553-a3ab-135133925e35";
    lab.repo.create_file(
        ".lf/wave/archive/config.yaml",
        &format!("id: {archive_id}\n"),
    );
    lab.repo
        .create_file(".lf/wave/archive/GOAL.md", "Keep the archive.\n");
    lab.repo.stage_all();
    lab.repo.commit("Legacy archived Wave");
    let archive = lab.create_wave("archive");
    assert_eq!(archive["id"], archive_id);
    let clone_root = tempfile::tempdir().unwrap();
    let clone = clone_root.path().join("clone");
    let cloned = Command::new("git")
        .args(["clone", "-q"])
        .arg(lab.path())
        .arg(&clone)
        .output()
        .unwrap();
    assert!(cloned.status.success());
    // The clone still has .lf/wave/archive; the store retires that id.
    lab.remove_wave("archive", false);
    let research = clone.join(".lf/wave/research");
    std::fs::create_dir_all(&research).unwrap();
    std::fs::write(research.join("GOAL.md"), "## Objective\n\nResearch\n").unwrap();
    assert!(
        lab.live_waves_in(&clone).is_empty(),
        "a read registers nothing"
    );

    lab.join_portfolio(&clone);
    assert_eq!(lab.live_waves_in(&clone), ["research"]);
    let listing = lab.lf_in(&clone, &["work", "list", "--named", "--json"]);
    assert!(
        !listing
            .to_string()
            .contains(archive["id"].as_str().unwrap()),
        "the removed Wave's directory stays removed"
    );
    assert!(lab.path().join(".lf/wave/archive/GOAL.md").is_file());
    assert!(clone.join(".lf/wave/archive/GOAL.md").is_file());
}

#[test]
fn legacy_wave_import_preserves_nested_identity_and_does_not_restore_unset_values() {
    let lab = Lab::new();
    let parent = "8ae21a68-8940-4553-a3ab-135133925e35";
    let child = "9ae21a68-8940-4553-a3ab-135133925e35";
    let initiative = "8410c7ad-6206-4ce4-95ee-77bd2230c084";
    lab.repo.create_file(
        ".lf/wave/platform/config.yaml",
        &format!("id: {parent}\nagent: codex\nlinear: {{initiative: {initiative}}}\n"),
    );
    lab.repo.create_file(
        ".lf/wave/platform/GOAL.md",
        "## Objective\n\nOperate the platform.\n",
    );
    lab.repo.create_file(
        ".lf/wave/platform/sync/GOAL.md",
        &format!("---\nid: {child}\nauto: false\n---\nKeep the sync reliable.\n"),
    );
    lab.repo.stage_all();
    lab.repo.commit("Legacy Wave hierarchy");
    let start = git(&lab, &["rev-parse", "HEAD"]);
    lab.lf(&["config", "set", "agent", "claude"]);
    let before = lab.lf(&["config", "explain", "agent", "--json"]);
    assert_eq!(before["value"], "claude");
    assert!(lab.live_waves().is_empty());

    lab.join_portfolio(lab.path());
    let platform = lab.lf(&["work", "status", "platform", "--json"]);
    let sync = lab.lf(&["work", "status", "platform/sync", "--json"]);
    assert_eq!(platform["task"]["id"], parent);
    assert_eq!(
        platform["task"]["description"],
        "## Objective\n\nOperate the platform.\n"
    );
    assert_eq!(sync["task"]["id"], child);
    assert_eq!(sync["task"]["parent_id"], parent);
    assert_eq!(sync["task"]["description"], "Keep the sync reliable.\n");
    let conn = rusqlite::Connection::open(lab.home.path().join("loopflow.db")).unwrap();
    let binding: String = conn
        .query_row(
            "SELECT external_id FROM work_links WHERE work_id=?1 AND domain='tracker'
         AND provider='linear' AND external_kind='initiative'",
            [parent],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(binding, initiative);
    let explain = || {
        lab.lf(&[
            "--work",
            "platform/sync",
            "config",
            "explain",
            "agent",
            "--json",
        ])["value"]
            .clone()
    };
    assert_eq!(explain(), "codex");
    lab.lf(&["--work", "platform", "config", "unset", "agent"]);
    lab.join_portfolio(lab.path());
    assert_eq!(explain(), "claude");
    assert_eq!(git(&lab, &["rev-parse", "HEAD"]), start);
    assert!(git(&lab, &["status", "--porcelain"]).is_empty());
}

fn git(lab: &Lab, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(lab.path())
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {}", stderr(&output));
    String::from_utf8(output.stdout).unwrap()
}
