//! Launch and resume policy as table rows.
//! Native argv comes from the harness; real launches run in the launch matrix.
//! Owners, PTYs, provider processes, native conversation identity and the
//! handler's own refusals stay with the full-Machine tests in `tests/README.md`.

use std::path::Path;

use clap::Parser;

use crate::lf::Cli;
use crate::test_ambient::EnvGuard;
use loopflow_execution::agent::{resolve_session_config, AgentConfig};
use loopflow_execution::session::LfSession;
use loopflow_execution::session_record::{
    SessionCaptureSpec, SessionGraphMembership, SessionRecorder,
};
use loopflow_execution::store::SharedStore;
use loopflow_execution::test_support::session::SessionHome;

struct Table {
    repo: loopflow_test_support::TestRepo,
    store: SharedStore,
    home: SessionHome,
    _settings: EnvGuard,
    _lock: loopflow_test_support::EnvLockGuard,
}

/// What reached the provider: the resolved config and its argv.
struct Launch {
    config: AgentConfig,
    args: Vec<String>,
}

impl Launch {
    fn bypass(&self) -> bool {
        self.args.contains(&"--dangerously-skip-permissions".into())
    }

    fn chrome(&self) -> Vec<&str> {
        self.args
            .iter()
            .map(String::as_str)
            .filter(|arg| *arg == "--chrome" || *arg == "--no-chrome")
            .collect()
    }

    fn pair(&self, flag: &str) -> Option<&str> {
        self.args
            .windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    }
}

impl Table {
    fn new() -> Self {
        let lock = loopflow_execution::journal::test_env_lock();
        let settings = EnvGuard::clear(&["LF_SETTINGS"]);
        let home = SessionHome::new();
        let store = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(home.store());
        Self {
            repo: loopflow_test_support::TestRepo::new(),
            store,
            home,
            _settings: settings,
            _lock: lock,
        }
    }

    /// Personal config lives in `LF_HOME`; `None` removes it.
    fn config(&self, personal: Option<&str>, repository: &str) {
        let path = self.home.path().join("config.yaml");
        match personal {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => drop(std::fs::remove_file(path)),
        }
        self.repo.create_file(
            ".lf/config.yaml",
            &format!("{repository}\ndiff: false\ndiff_files: false\npaste: false\n"),
        );
    }

    /// `lf FLAGS : hello` in the checkout.
    fn launch(&self, flags: &[&str]) -> anyhow::Result<Launch> {
        let cli = Cli::try_parse_from(std::iter::once("lf").chain(flags.iter().copied()))?;
        let mode = loopflow_execution::transport::LaunchInput {
            batch: cli.batch,
            interactive: cli.interactive,
            has_prompt: true,
        }
        .mode();
        let built = super::build_prompt(mode, self.repo.path(), None, Some("hello"), &cli)?;
        let args = self.args(
            &built.agent_config,
            mode,
            loopflow_execution::harness::Start::New,
        )?;
        Ok(Launch {
            config: built.agent_config,
            args,
        })
    }

    /// A conversation recorded by the writer a launch uses.
    fn conversation(&self, harness: &str, model: Option<&str>) -> LfSession {
        let recorder = SessionRecorder::begin_at(
            self.home.path(),
            SessionCaptureSpec {
                harness: harness.into(),
                model: model.map(Into::into),
                surface: "tui".into(),
                cwd: self.repo.path().canonicalize().unwrap(),
                repo: None,
                worktree: None,
                skill: None,
                subjects: vec![],
                graph: SessionGraphMembership::Independent,
                work: None,
            },
        )
        .unwrap();
        self.store
            .sqlite
            .session_for_artifact(&recorder.artifact_key())
            .unwrap()
            .unwrap()
    }

    /// `lf FLAGS session resume ID`.
    fn resume(&self, session: &LfSession, flags: &[&str]) -> anyhow::Result<Launch> {
        let cli = Cli::try_parse_from(std::iter::once("lf").chain(flags.iter().copied()))?;
        let config = resolve_session_config(session, cli.setting_values()?, None)?;
        let args = self.args(
            &config,
            loopflow_execution::harness::Mode::Interactive,
            loopflow_execution::harness::Start::Resume {
                thread: &"saved".into(),
            },
        )?;
        Ok(Launch { config, args })
    }

    fn args(
        &self,
        config: &AgentConfig,
        mode: loopflow_execution::harness::Mode,
        start: loopflow_execution::harness::Start<'_>,
    ) -> anyhow::Result<Vec<String>> {
        use loopflow_execution::harness::{Launch, Mode};
        let kind = config.agent.harness;
        if loopflow_execution::harness::launcher(kind)
            .capabilities()
            .turn_limit
            && mode == Mode::Headless
        {
            return loopflow_execution::harness::claude::stream_args(
                config,
                start.thread().as_ref(),
                None,
            );
        }
        if !loopflow_execution::harness::launcher(kind)
            .capabilities()
            .turn_limit
        {
            return Ok(Vec::new());
        }
        let admitted =
            loopflow_execution::harness::admit_for_test(tempfile::tempdir().unwrap().path());
        let launch = Launch {
            start,
            kind: loopflow_execution::harness::LaunchKind::Chat,
            ..loopflow_execution::harness::launch_for_test(kind, config, &admitted)
        };
        Ok(loopflow_execution::harness::launcher(kind)
            .open(
                &launch,
                &loopflow_execution::harness::provider_launch::LaunchContext::current(
                    config.cwd.as_deref().unwrap_or(self.repo.path()),
                ),
            )?
            .launch
            .argv
            .iter()
            .skip(1)
            .cloned()
            .collect())
    }
}

fn assert_path_eq(left: &Path, right: &Path) {
    assert_eq!(left.canonicalize().unwrap(), right.canonicalize().unwrap());
}

#[test]
fn only_a_headless_prompt_build_streams() {
    use loopflow_execution::harness::Mode;
    let table = Table::new();
    table.config(None, "agent: claude");
    for mode in [Mode::Interactive, Mode::Headless] {
        let cli = Cli::parse_from(["lf", "-i"]);
        let built = super::build_prompt(
            mode,
            table.repo.path(),
            None,
            Some("hello"),
            &cli.process_options(),
        )
        .unwrap();
        assert_eq!(built.process.stream, mode == Mode::Headless);
    }
}

#[test]
fn launch_bypass_and_chrome_take_the_command_line_then_repository_then_personal_global() {
    let table = Table::new();
    const OFF: &str = "agent: claude\nyolo: false\nchrome: false";
    for (personal, repository, flags, bypass, chrome) in [
        (
            Some("yolo: true\nchrome: true\n"),
            OFF,
            &["-i"][..],
            false,
            "--no-chrome",
        ),
        (None, OFF, &["-i"], false, "--no-chrome"),
        // Unset is on.
        (None, "agent: claude", &["-i"], true, "--chrome"),
        (
            None,
            "agent: claude\nchrome: false",
            &["-i"],
            true,
            "--no-chrome",
        ),
        (
            None,
            "agent: claude\nyolo: false\nchrome: true",
            &["-i", "--yolo"],
            true,
            "--chrome",
        ),
        (
            None,
            "agent: claude\nyolo: true\nchrome: true",
            &["-i"],
            true,
            "--chrome",
        ),
    ] {
        table.config(personal, repository);
        let launch = table.launch(flags).unwrap();
        let row = format!("{personal:?} {repository:?} {flags:?}");
        assert_eq!(launch.bypass(), bypass, "{row}");
        assert_eq!(launch.chrome(), [chrome], "{row}");
        assert_path_eq(launch.config.cwd.as_deref().unwrap(), table.repo.path());
    }
    // Every harness reads the same setting; its argv mapping is a row in
    // `agent::session::tests`.
    for harness in ["codex", "opencode", "pi", "agy"] {
        for (repository_yolo, flags, invocation, expected) in [
            (None, &[][..], None, true),
            (Some(false), &[], None, false),
            (Some(true), &[], None, true),
            (Some(false), &["--yolo"], None, true),
            (Some(true), &[], Some("yolo: false"), false),
        ] {
            let yolo = repository_yolo
                .map(|yolo| format!("\nyolo: {yolo}"))
                .unwrap_or_default();
            table.config(None, &format!("agent: {harness}{yolo}"));
            let flags = [&["-i"][..], flags].concat();
            let _invocation = EnvGuard::clear(&["LF_SETTINGS"]);
            if let Some(settings) = invocation {
                std::env::set_var("LF_SETTINGS", settings);
            }
            let launch = table.launch(&flags).unwrap();
            assert_eq!(launch.config.agent.to_string(), harness);
            assert_eq!(
                launch.config.yolo, expected,
                "{harness} yolo: {repository_yolo:?} {flags:?}"
            );
        }
    }
}

#[test]
fn chrome_is_on_unless_a_layer_turns_it_off() {
    let table = Table::new();
    for (repository, flags, expected) in [
        ("agent: claude", &["-i"][..], &["--chrome"][..]),
        ("agent: claude", &["-b"], &["--chrome"]),
        ("agent: claude\nchrome: null", &["-i"], &["--chrome"]),
        ("agent: claude\nchrome: false", &["-i"], &["--no-chrome"]),
        ("agent: claude\nchrome: true", &["-b"], &["--chrome"]),
    ] {
        table.config(None, repository);
        let launch = table.launch(flags).unwrap();
        assert_eq!(launch.chrome(), expected, "{repository:?} {flags:?}");
    }
    table.config(None, "agent: claude");
    let session = table.conversation("claude", None);
    assert_eq!(table.resume(&session, &[]).unwrap().chrome(), ["--chrome"]);
}

#[test]
fn resume_keeps_the_provider_unless_an_explicit_agent_is_chosen() {
    let table = Table::new();
    table.config(None, "");
    let session = table.conversation("claude", Some("sonnet"));
    for (settings, expected) in [
        ("{}", "sonnet"),
        ("agent: claude:haiku", "haiku"),
        ("agents: [codex, claude:haiku]", "sonnet"),
        ("agents: [claude:haiku, codex]", "haiku"),
    ] {
        let _invocation = EnvGuard::clear(&["LF_SETTINGS"]);
        std::env::set_var("LF_SETTINGS", settings);
        let resumed = table.resume(&session, &[]).unwrap();
        assert_eq!(
            resumed.config.agent.to_string(),
            format!("claude:{expected}").as_str(),
            "{settings}"
        );
        assert_eq!(resumed.pair("--model"), Some(expected), "{settings}");
        assert_path_eq(resumed.config.cwd.as_deref().unwrap(), table.repo.path());
    }
    {
        let _invocation = EnvGuard::clear(&["LF_SETTINGS"]);
        std::env::set_var("LF_SETTINGS", "agent: codex");
        let resumed = table.resume(&session, &[]).unwrap();
        assert_eq!(resumed.config.agent.to_string(), "codex");
    }
    table.config(None, "agent: claude:opus");
    for (flags, model) in [(&[][..], "sonnet"), (&["-a", "claude:haiku"], "haiku")] {
        let resumed = table.resume(&session, flags).unwrap();
        assert_eq!(resumed.pair("--model"), Some(model));
    }
}

#[test]
fn resume_applies_current_policy_and_command_line_overrides() {
    let table = Table::new();
    for (provider, model) in [
        ("claude", "current-model"),
        ("codex", "current-model"),
        ("opencode", "opencode/current-model"),
    ] {
        let session = table.conversation(provider, None);
        table.config(
            None,
            &format!("agent: {provider}:{model}\nyolo: false\nchrome: false"),
        );
        for (flags, bypass, chrome) in [
            (&[][..], false, "--no-chrome"),
            (&["--yolo"], true, "--no-chrome"),
        ] {
            let resumed = table.resume(&session, flags).unwrap();
            let row = format!("{provider} {flags:?}: {:?}", resumed.args);
            assert_eq!(
                resumed.config.agent.to_string(),
                format!("{provider}:{model}").as_str(),
                "{row}"
            );
            assert_eq!(resumed.config.yolo, bypass, "{row}");
            if provider == "claude" {
                assert_eq!(resumed.bypass(), bypass, "{row}");
                assert_eq!(resumed.chrome(), [chrome], "{row}");
                assert_eq!(resumed.pair("--model"), Some("current-model"), "{row}");
            }
        }
    }
}
