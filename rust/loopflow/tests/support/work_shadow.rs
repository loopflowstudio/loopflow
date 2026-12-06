use loopflow_execution::store::migrations;
use rusqlite::Connection;
use std::path::Path;

pub(crate) const ROOT: &str = "repo_11111111111111111111111111111111";
pub(crate) const WAVE: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
pub(crate) const QUEUED: &str = "task_11111111111111111111111111111111";
pub(crate) const REPO: &str = "/repo";

pub(crate) fn seed(path: &Path, shadows: bool) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    migrations::apply_before_migration(&conn, "unify_work_tree");
    conn.execute_batch(include_str!(
        "../../../loopflow-storage/tests/fixtures/migrations/unify_work_tree_seed.sql"
    ))
    .unwrap();
    if shadows {
        conn.execute_batch(include_str!(
            "../../../loopflow-storage/tests/fixtures/migrations/work_shadow_seed.sql"
        ))
        .unwrap();
    }
    // The SQL migration fixtures omit timestamps that actual Task writes set.
    conn.execute(
        "UPDATE tasks SET updated_at=created_at WHERE updated_at IS NULL",
        [],
    )
    .unwrap();
    conn
}
