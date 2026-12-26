use loopflow_execution::process::attachment;
use std::{path::Path, process::Command};

/// Seed an interactive conversation whose provider is alive, with the given activity.
pub(crate) fn live_conversation(
    home: &Path,
    provider: &std::process::Child,
    started: i64,
    cwd: &Path,
    title: &str,
    open_tools: i64,
    yielded: i64,
) -> String {
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    let input = format!("run_{}", uuid::Uuid::new_v4().simple());
    let id = format!("session_{input}");
    loopflow_execution::store::sessions::create_session(
        &store,
        loopflow_execution::session::LfSession {
            captured: None,
            id: id.clone().into(),
            artifact_key: Some(input),
            caller_artifact_key: None,
            input_published: false,
            cwd: cwd.into(),
            skill: None,
            provider: Some("codex".into()),
            model: None,
            node: None,
            iterations: None,
            task_id: None,
            wave_id: None,
            graph_lf_process_id: None,
            work_source: None,
            bound_at: None,
            interactive: true,
            repo: Some(cwd.display().to_string()),
            title: title.into(),
            title_source: loopflow_execution::session::TitleSource::Generated,
            request: None,
            completed_at: None,
            created_at: 1,
        },
        None,
    )
    .unwrap();
    let db = rusqlite::Connection::open(home.join("loopflow.db")).unwrap();
    let parent = loopflow_model::id::LfProcessId::new();
    db.execute(
        "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
        [&parent],
    )
    .unwrap();
    let attachment = attachment::claim_session_attachment(&store, &id, None, &parent).unwrap();
    db.execute(
        "UPDATE processes SET pid=?2,os_started_at=?3 WHERE id=?1",
        rusqlite::params![attachment.agent_process_id, provider.id(), started],
    )
    .unwrap();
    db.execute(
        "INSERT INTO session_activity(session_id,attachment_token,agent_process_id,observed_at,open_tools,pending_input,yielded)
         SELECT s.id,p.attachment_token,p.id,unixepoch(),?2,0,?3 FROM agent_sessions s JOIN processes p ON p.id=s.agent_process_id WHERE s.id=?1",
        rusqlite::params![id, open_tools, yielded],
    )
    .unwrap();
    id
}

/// A stand-in provider process, gone with its test.
pub(crate) struct Provider(pub(crate) std::process::Child);

impl Provider {
    pub(crate) fn start() -> Self {
        Self(Command::new("/bin/sleep").arg("3600").spawn().unwrap())
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
