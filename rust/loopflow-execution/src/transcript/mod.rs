//! A Session's conversation: which provider home holds it, what it answered
//! and how long it is kept. `loopflow_harness::transcript` reads the text;
//! collected rental transcripts come from machine records.

pub mod answer;
pub mod facts;
pub mod live;
mod page;
pub mod proof;
pub mod raw;
pub mod summary;
pub mod watch;

pub use loopflow_storage::transcript::{ThreadFacts, TurnFacts};
pub use page::{session_running_turn, session_transcript_chunk, session_transcript_page};
pub use summary::RetentionState;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use loopflow_harness::transcript::{copy_between, transcript, Source};
use loopflow_harness::HarnessKind;
use loopflow_model::id::AgentSessionId;
use loopflow_storage::sqlite::SqliteStore;

use crate::provider_auth::Provider;

/// The provider's shared home on this Machine.
pub(crate) fn native_home(provider: Provider) -> PathBuf {
    let harness = crate::harness::from_provider(provider).expect("native provider has a harness");
    harness.harness().transcript_home()
}

/// The home the prepared Claude or Codex command will search for its thread.
pub(crate) fn native_home_in(
    provider: Provider,
    env: &BTreeMap<String, String>,
    cwd: &Path,
) -> PathBuf {
    let (variable, fallback) = match provider {
        Provider::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        Provider::Codex => ("CODEX_HOME", ".codex"),
        _ => return native_home(provider),
    };
    let location = |name| {
        env.get(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    location(variable)
        .or_else(|| location("HOME").map(|home| home.join(fallback)))
        .or_else(|| {
            crate::installation::account_home()
                .ok()
                .map(|home| home.join(fallback))
        })
        .map_or_else(|| cwd.join(fallback), |home| cwd.join(home))
}

/// Bring an older isolated transcript into the native home without touching auth.
pub(crate) fn adopt_native(provider: Provider, id: &AgentSessionId) -> Result<()> {
    let store = crate::store::open_sqlite(&crate::store::database_path_from_env()?)?;
    adopt_native_at(&store, provider, id, &native_home(provider))
}

pub(crate) fn adopt_native_at(
    store: &SqliteStore,
    provider: Provider,
    id: &AgentSessionId,
    to: &Path,
) -> Result<()> {
    let from = conversation_home(store, provider, id)?;
    if from.as_deref() == Some(to) {
        return Ok(());
    }
    let harness = crate::harness::from_provider(provider).expect("native provider has a harness");
    if transcript(harness, to, id.as_str()).is_none() {
        let copied = from
            .as_ref()
            .map(|from| copy_between(harness, id.as_str(), from, to))
            .transpose()?
            .flatten();
        anyhow::ensure!(
            copied.is_some(),
            "cannot resume {provider} conversation {id}: its transcript is missing"
        );
    }
    store.record_native_conversation_home(provider, id)?;
    Ok(())
}

/// Resume a recorded input or a native conversation with a transcript.
/// A live selection alone can predate the first turn.
pub(crate) fn saved_thread(
    store: &SqliteStore,
    session: &crate::session::LfSession,
    launch: Option<(&BTreeMap<String, String>, &Path)>,
    progress: &dyn Fn(String),
) -> Result<Option<AgentSessionId>> {
    let Some(key) = session.artifact_key.as_deref() else {
        return Ok(None);
    };
    let provider = session
        .provider
        .as_deref()
        .and_then(HarnessKind::parse)
        .and_then(|kind| crate::harness::launcher(kind).provider());
    let thread = match store.input_provider_session(key)? {
        Some(reference) => reference.agent_session,
        None if provider.is_some() => match store.session_thread(&session.id)? {
            Some(selected) => selected,
            // Claude can save the launch's assigned ID without a hook.
            None if provider == Some(Provider::Claude) => crate::harness::assigned_thread(key)?,
            None => return Ok(None),
        },
        None => return Ok(None),
    };
    // Only Claude and Codex recover missing transcripts by starting over.
    // Pi must still refuse a missing saved file.
    if let Some(provider) = provider {
        if !native_thread_exists(store, provider, &thread, launch)? {
            progress(format!(
                "This conversation has no saved {provider} transcript; starting it again from its first request."
            ));
            return Ok(None);
        }
    }
    Ok(Some(thread))
}

/// Check both the launch home and the account home used by older launches.
pub(crate) fn native_thread_exists(
    store: &SqliteStore,
    provider: Provider,
    id: &AgentSessionId,
    launch: Option<(&BTreeMap<String, String>, &Path)>,
) -> Result<bool> {
    let harness = crate::harness::from_provider(provider).expect("native provider has a harness");
    let home = launch.map_or_else(
        || native_home(provider),
        |(env, cwd)| native_home_in(provider, env, cwd),
    );
    if transcript(harness, &home, id.as_str()).is_some() {
        return Ok(true);
    }
    Ok(conversation_home(store, provider, id)?
        .filter(|previous| previous != &home)
        .and_then(|home| transcript(harness, &home, id.as_str()))
        .is_some())
}

/// Why a recorded conversation has no readable transcript here.
#[derive(Debug, Clone, PartialEq)]
pub enum Gap {
    /// The account home it ran in, before every launch shared one, no longer
    /// exists.
    AccountHomeRemoved,
    /// The home is here and the file is not.
    FileMissing { home: PathBuf },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Located {
    /// `home` is the provider home whose settings decide how long it stays.
    Found {
        source: Source,
        home: Option<PathBuf>,
    },
    Gone(Gap),
}

/// The home that holds a recorded conversation: the provider's shared one,
/// unless it ran in an account's own home and has not resumed since. `None`
/// when that account is gone.
pub(crate) fn conversation_home(
    store: &SqliteStore,
    provider: Provider,
    id: &AgentSessionId,
) -> Result<Option<PathBuf>> {
    let Some(account) = store.provider_session_account_home(provider, id)? else {
        return Ok(Some(native_home(provider)));
    };
    Ok(store
        .provider_account_row(provider.as_str(), &account)?
        .and_then(|account| account.home))
}

/// Find the transcript of conversation `id`, which ran in `cwd`.
pub fn locate(
    store: &SqliteStore,
    harness: HarnessKind,
    id: &AgentSessionId,
    cwd: &Path,
) -> Result<Located> {
    crate::harness::launcher(harness).locate_transcript(store, id, cwd)
}

/// One provider conversation a Session used, and where its transcript is.
pub struct Thread {
    pub facts: ThreadFacts,
    pub located: Result<(HarnessKind, Located)>,
}

/// Every provider conversation `session` used, oldest first.
pub fn threads(store: &SqliteStore, session: &str) -> Result<Vec<Thread>> {
    let cwd = store
        .session(session)?
        .map(|session| session.cwd)
        .unwrap_or_default();
    Ok(store
        .session_turn_facts(session)?
        .into_iter()
        .map(|facts| {
            let located = locate_thread(store, &facts, &cwd);
            Thread { facts, located }
        })
        .collect())
}

fn locate_thread(
    store: &SqliteStore,
    facts: &ThreadFacts,
    cwd: &Path,
) -> Result<(HarnessKind, Located)> {
    let name = facts.harness.as_deref().unwrap_or_default();
    let harness = HarnessKind::parse(name).ok_or_else(|| anyhow!("no reader for {name:?}"))?;
    let located = locate(store, harness, &facts.thread, cwd)?;
    Ok((harness, located))
}

/// Why a transcript is gone, claiming expiry only when the policy explains it.
fn gone(harness: HarnessKind, gap: &Gap, expired_at: Option<i64>) -> String {
    match gap {
        Gap::AccountHomeRemoved => "account home removed".into(),
        Gap::FileMissing { .. } => match expired_at {
            Some(after) => format!(
                "gone at {}; removed after {}",
                harness.as_str(),
                loopflow_harness::transcript::date(after)
            ),
            None => format!("missing at {}", harness.as_str()),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const ID: &str = "0199a213-81c0-7800-8aa1-bbab2a035a53";

    #[test]
    fn old_account_transcripts_resume_with_native_auth_without_copying_credentials() {
        let ledger = crate::journal::TestLedgerGuard::new();
        let store = crate::store::open_sqlite(&ledger.home().join("loopflow.db")).unwrap();
        for provider in [Provider::Claude, Provider::Codex] {
            let native = ledger.home().join(format!("native-{provider}"));
            let old = ledger.home().join(format!("old-{provider}"));
            fs::create_dir_all(&native).unwrap();
            fs::create_dir_all(&old).unwrap();
            let _env = crate::config::environment::EnvVarGuard::set(
                if provider == Provider::Claude {
                    "CLAUDE_CONFIG_DIR"
                } else {
                    "CODEX_HOME"
                },
                native.to_str().unwrap(),
            );
            let credential = if provider == Provider::Claude {
                ".credentials.json"
            } else {
                "auth.json"
            };
            fs::write(native.join(credential), "native-A").unwrap();
            fs::write(old.join(credential), "saved-B").unwrap();
            let db = rusqlite::Connection::open(ledger.home().join("loopflow.db")).unwrap();
            db.execute("INSERT INTO provider_accounts(provider,account_id,home,credential_state,created_at,updated_at) VALUES(?1,'old',?2,'missing',1,1)",
                rusqlite::params![provider.as_str(), old.to_str().unwrap()]).unwrap();
            store.record_account_home_conversation(provider, ID, "old");
            let relative = if provider == Provider::Claude {
                format!("projects/-work-repo/{ID}.jsonl")
            } else {
                format!("sessions/2026/11/15/rollout-2026-11-15T10-00-00-{ID}.jsonl")
            };
            let exists =
                |id: &str| native_thread_exists(&store, provider, &id.into(), None).unwrap();
            assert!(!exists(ID), "no home holds it yet");
            let source = old.join(&relative);
            fs::create_dir_all(source.parent().unwrap()).unwrap();
            fs::write(
                &source,
                format!(r#"{{"type":"session_meta","payload":{{"id":"{ID}"}}}}"#),
            )
            .unwrap();
            assert!(exists(ID), "the home it ran in holds it");
            adopt_native(provider, &ID.into()).unwrap();
            assert!(exists(ID), "the native home holds it");
            assert_eq!(
                fs::read(native.join(&relative)).unwrap(),
                fs::read(&source).unwrap()
            );
            assert_eq!(
                fs::read_to_string(native.join(credential)).unwrap(),
                "native-A"
            );
            assert_eq!(fs::read_to_string(old.join(credential)).unwrap(), "saved-B");
            assert_eq!(
                conversation_home(&store, provider, &ID.into()).unwrap(),
                Some(native.clone())
            );
            assert_eq!(
                store
                    .provider_session_account(provider, &ID.into())
                    .unwrap()
                    .unwrap()
                    .as_str(),
                "old"
            );
            // Existing native history wins even when the old copy changes later.
            db.execute("UPDATE provider_session_accounts SET isolated=1 WHERE provider=?1 AND provider_session_id=?2", rusqlite::params![provider.as_str(), ID]).unwrap();
            fs::write(&source, "older-home-change").unwrap();
            let retained = fs::read(native.join(&relative)).unwrap();
            adopt_native(provider, &ID.into()).unwrap();
            assert_eq!(fs::read(native.join(&relative)).unwrap(), retained);
            let missing = "0199a213-81c0-7800-8aa1-bbab2a035a54";
            store.record_account_home_conversation(provider, missing, "old");
            assert!(!exists(missing));
            assert!(adopt_native(provider, &missing.into())
                .unwrap_err()
                .to_string()
                .contains("transcript is missing"));
        }
    }
}
