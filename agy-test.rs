    #[test]
    fn server_hooks_and_tools_recover_only_the_live_launch() -> anyhow::Result<()> {
        use crate::harness::{native_session::prepare_held_provider, provider_launch::LaunchContext};
        use crate::process::AGENT_CALLER_ENV;
        use crate::test_ambient::EnvGuard;
        use loopflow_model::id::TerminalId;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let ledger = crate::journal::TestLedgerGuard::new();
        let home = ledger.home();
        let _path = stand_in(home);
        let _env = EnvGuard::clear(&crate::agent::caller_session_env().chain([
            crate::transport::WITHIN_ENV, crate::config::USER_NAME_ENV, "LOOPFLOW_DIRECTIVE_FILE",
        ]).collect::<Vec<_>>());
        fs::write(home.join("agy-server-mode"), "")?;
        let lf = home.join("bin/lf");
        fs::write(&lf, r#"#!/bin/sh
test -n "$LF_AGENT_CALLER" && test -n "$LF_HELD_TERMINAL" &&
test -f "$LF_CONTEXT_DELIVERY" && test -n "$LF_PROVIDER_CONTEXT" &&
test -n "$LF_CAPTURE_KEY" && test -n "$LF_STEER_SEEN" &&
test -z "${LF_BARE_STEER+x}${LF_STEER_TASK+x}${LF_LAUNCH_STEERS+x}" &&
printf '{"restored":true}'
"#)?;
        fs::set_permissions(&lf, fs::Permissions::from_mode(0o755))?;
        std::env::set_var("LF_BIN", lf);
        let store = crate::store::opening::open_ephemeral(&home.join("loopflow.db"))?;
        let session = store.test_session("fixture", &crate::session_record::new_artifact_key());
        let terminal = TerminalId::new();
        store.create_terminal(&terminal, "fixture")?;
        let mut context = LaunchContext::current(home);
        context.env.insert("LOOPFLOW_DIRECTIVE_FILE".into(), "outer".into());
        context.env.insert("OUTER_SECRET".into(), "outer".into());
        let config = AgentConfig {
            agent: crate::config::Agent::parse("agy:gemini-fixture")?,
            cwd: Some(home.into()),
            task_prompt: "hello".into(),
            conversation_context: Some(crate::context_block::ContextDelivery {
                capture_key: None, identity: None, repository: None, repo: home.into(),
                home: home.into(), wave: None, skill_file: None, submitted_docs: None,
                references: Vec::new(),
            }),
            ..Default::default()
        };
        let held = prepare_held_provider(&store, &session, &terminal, config, None, None, &context)?;
        let agent = &held.exit.attachment.agent_process_id;
        let env = super::server::environment_path(home, agent);
        assert_eq!(fs::metadata(&env)?.permissions().mode() & 0o777, 0o600);
        let daemon: Vec<String> = serde_json::from_slice(&fs::read(home.join("agy-server-env.json"))?)?;
        assert!(!daemon.iter().any(|key| key.starts_with("LF_") ||
            matches!(key.as_str(), "LOOPFLOW_DIRECTIVE_FILE" | "OUTER_SECRET")));
        let launch = &held.client.launch;
        assert_eq!(&launch.argv[..2], ["agy", "--server"]);
        let at = launch.argv.iter().position(|arg| arg == "--add-dir").unwrap();
        let folder = home.join(format!(".lf/prompts/session-{}-agy", session.id));
        assert_eq!(std::path::Path::new(&launch.argv[at+1]), folder);
        let script = folder.join("hook.sh");
        assert!(!fs::read_to_string(&script)?.contains(&launch.env[crate::steer::PROVIDER_CONTEXT_ENV]));
        let output = std::process::Command::new("/bin/sh")
            .arg(script).arg("tool").env_clear()
            .env("LF_BARE_STEER", "old").env("LF_STEER_TASK", "old")
            .env("LF_LAUNCH_STEERS", "old").output()?;
        assert_eq!(String::from_utf8(output.stdout)?.trim(), r#"{"restored":true}"#);

        let command = launch.clone().into_command()?;
        store.record_agent_process_launch(&held.exit.session, &held.exit.attachment, &command, true)?;
        let sql = rusqlite::Connection::open(home.join("loopflow.db"))?;
        sql.execute("UPDATE agent_sessions SET provider='agy',provider_thread='root' WHERE id=?1", [&session.id])?;
        let plan: String = sql.query_row("EXPLAIN QUERY PLAN SELECT agent_process_id FROM agent_sessions WHERE provider_thread='root' AND agent_ended_at IS NULL LIMIT 2", [], |row| row.get(3))?;
        assert!(plan.contains("agent_sessions_provider_thread"), "{plan}");
        std::env::set_var("ANTIGRAVITY_ROOT_CONVERSATION_ID", "root");
        std::env::set_var(AGENT_CALLER_ENV, "nested");
        super::server::restore_tool_environment()?;
        assert_eq!(std::env::var(AGENT_CALLER_ENV)?, "nested");
        std::env::remove_var(AGENT_CALLER_ENV);
        super::server::restore_tool_environment()?;
        assert_eq!(crate::journal::agent_caller(), Some(held.exit.attachment.caller(session.id.clone(), None)));
        assert_eq!(crate::transport::held_in(), Some(terminal));
        assert_eq!(std::env::var(crate::session_record::CAPTURE_KEY_ENV)?, session.input_key()?);
        store.record_agent_process_exit(&held.exit.session, &held.exit.attachment, true)?;
        std::env::remove_var(AGENT_CALLER_ENV);
        std::env::set_var("ANTIGRAVITY_ROOT_CONVERSATION_ID", "root");
        super::server::restore_tool_environment()?;
        assert!(crate::journal::agent_caller().is_none());
        held.exit.remove_launch_environment();
        assert!(!env.exists());
        Ok(())
    }

