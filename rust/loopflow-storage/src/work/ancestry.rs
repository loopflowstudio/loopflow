//! Resolve Work identities in a repository and walk their ancestors.

use std::collections::HashSet;

use crate::sqlite::{plan_carriers::PERSONAL_CHANNEL, SqliteStore};
use crate::StoreResult;
use loopflow_model::durable::RepositoryId;
use loopflow_model::id::{WaveId, WorkId, WorkSelector};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub struct WorkAncestry<'a> {
    conn: &'a Connection,
    repo: &'a str,
}

#[derive(Debug)]
pub(crate) struct WaveAncestor {
    pub id: WaveId,
    pub name: String,
    pub repo: String,
}

const LINEAGE: &str = "WITH RECURSIVE lineage(id,parent,repository,depth) AS (
    SELECT id,parent_task_id,repository_id,0 FROM tasks WHERE id={start}
    UNION ALL
    SELECT t.id,t.parent_task_id,t.repository_id,ancestor.depth+1
    FROM lineage ancestor CROSS JOIN tasks t ON t.id=ancestor.parent AND t.repository_id IS ancestor.repository
)";

pub(crate) fn lineage(start: &str) -> String {
    LINEAGE.replace("{start}", start)
}

/// Follow placement above the repository. Repository-relative selectors still use `lineage`.
pub(crate) fn full_lineage(start: &str) -> String {
    format!(
        "WITH RECURSIVE lineage(id,parent,repository,depth) AS (
            SELECT id,parent_task_id,repository_id,0 FROM tasks WHERE id={start}
            UNION ALL
            SELECT t.id,t.parent_task_id,t.repository_id,a.depth+1 FROM lineage a
            CROSS JOIN tasks t ON t.id=a.parent WHERE a.depth<64
        )"
    )
}

/// All descendants, including ended Work whose records still belong here.
pub(crate) fn subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repository,depth,parent) AS (
            SELECT id,repository_id,0,parent_task_id FROM tasks WHERE id={root}
            UNION ALL
            SELECT t.id,t.repository_id,b.depth+1,t.parent_task_id FROM subtree b
            CROSS JOIN tasks t ON t.parent_task_id=b.id WHERE t.repository_id=b.repository
        )"
    )
}

/// Usage follows the full Personal tree, including repositories placed below
/// Org Areas. Repository-local selectors still use the narrower subtree.
pub(crate) fn spend_subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repository,depth) AS (
            SELECT id,repository_id,0 FROM tasks WHERE id={root}
            UNION ALL
            SELECT t.id,t.repository_id,b.depth+1 FROM subtree b
            CROSS JOIN tasks t ON t.parent_task_id=b.id WHERE b.depth<64
        )"
    )
}

/// Resolve Work in this repository, preferring open Work at a matching name.
pub(crate) fn select_in(
    conn: &Connection,
    repository: &RepositoryId,
    selector: &WorkSelector<'_>,
) -> StoreResult<Option<WorkId>> {
    select_in_scope(conn, repository, selector, None)
}

pub(crate) fn select_personal(
    conn: &Connection,
    selector: &WorkSelector<'_>,
) -> StoreResult<Option<WorkId>> {
    if let Some(id) = select_exact(conn, None, None, selector)? {
        return Ok(Some(id));
    }
    if let Some(id) = select_personal_name(conn, selector)? {
        return Ok(Some(id));
    }
    select_match(
        conn,
        selector.input,
        prefix_matches(conn, None, None, selector)?,
    )
}

pub(crate) fn select_personal_name(
    conn: &Connection,
    selector: &WorkSelector<'_>,
) -> StoreResult<Option<WorkId>> {
    let Some(address) = selector.name_address() else {
        return Ok(None);
    };
    let root = WorkId::PERSONAL_ROOT_ID;
    if address.contains('/') {
        select_below(conn, None, WorkId::personal_root(), address)
    } else {
        select_match(conn, address, named_matches(conn, None, address, root)?)
    }
}

pub(crate) fn select_in_scope(
    conn: &Connection,
    repository: &RepositoryId,
    selector: &WorkSelector<'_>,
    scope: Option<&str>,
) -> StoreResult<Option<WorkId>> {
    let scope = scope.unwrap_or(repository.as_str());
    if let Some(id) = select_exact(conn, Some(repository), None, selector)? {
        return Ok(Some(id));
    }
    if let Some(address) = selector.name_address() {
        let selected = if address.contains('/') {
            select_path(conn, repository, address, scope)?
        } else {
            let matches = named_matches(conn, Some(repository), address, scope)?;
            select_match(conn, address, matches)?
        };
        if selected.is_some() {
            return Ok(selected);
        }
    }
    for (column, value) in [
        ("external_identifier", &selector.external_identifier),
        ("external_id", &selector.external_id),
    ] {
        let mut links = conn.prepare_cached(&format!(
            "SELECT DISTINCT work_id FROM work_links
             WHERE repo_id=?1 AND {column}=?2 AND domain='tracker' AND unlinked_at IS NULL LIMIT 2"
        ))?;
        let matches = links
            .query_map(params![repository, value], |row| row.get(0))?
            .collect::<Result<Vec<WorkId>, _>>()?;
        match matches.as_slice() {
            [id] => return Ok(Some(id.clone())),
            [] => {}
            _ => {
                return Err(crate::StoreError::InvalidData(format!(
                    "Work {value:?} is ambiguous; use its ID"
                )))
            }
        }
    }
    let identifier = conn
        .prepare_cached(
            "SELECT id FROM tasks WHERE repository_id=?1 AND issue_identifier=?2 LIMIT 2",
        )?
        .query_map(params![repository, selector.external_identifier], |row| {
            row.get(0)
        })?
        .collect::<Result<Vec<WorkId>, _>>()?;
    if let [id] = identifier.as_slice() {
        return Ok(Some(id.clone()));
    }
    let matches = prefix_matches(conn, Some(repository), None, selector)?;
    match matches.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(id.clone())),
        _ => Err(crate::StoreError::InvalidData(format!(
            "Work {:?} is ambiguous; use its ID",
            selector.input
        ))),
    }
}

fn select_exact(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    parent: Option<&WorkId>,
    selector: &WorkSelector<'_>,
) -> StoreResult<Option<WorkId>> {
    let Some(id) = &selector.exact_id else {
        return Ok(None);
    };
    Ok(contains_work(conn, repository, parent, id)?.then(|| id.clone()))
}

pub(crate) fn contains_work(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    parent: Option<&WorkId>,
    id: &WorkId,
) -> StoreResult<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM tasks WHERE id=?1 AND repository_id IS ?2
             AND (?3 IS NULL OR parent_task_id=?3)",
        )?
        .exists(params![id, repository, parent])?)
}

const OPEN_WORK: &str =
    "abandoned_at IS NULL AND planning_completed_at IS NULL AND planning_deleted_at IS NULL";

fn named_matches(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    name: &str,
    scope: &str,
) -> StoreResult<Vec<WorkId>> {
    let scope_lineage = lineage("?3");
    for condition in [OPEN_WORK.to_owned(), format!("NOT ({OPEN_WORK})")] {
        let mut names = conn.prepare_cached(&format!(
            "{scope_lineage}, ranked AS (
                SELECT w.id,dense_rank() OVER (ORDER BY COALESCE(s.depth,2147483647)) AS preference
                FROM tasks w LEFT JOIN lineage s ON s.id=w.parent_task_id AND s.repository IS ?1
                WHERE w.repository_id IS ?1 AND w.short_name IS NOT NULL AND lower(w.short_name)=lower(?2)
                  AND {condition}
             ) SELECT id FROM ranked WHERE preference=1",
        ))?;
        let matches = names
            .query_map(params![repository, name, scope], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if !matches.is_empty() {
            return Ok(matches);
        }
    }
    Ok(Vec::new())
}

fn select_path(
    conn: &Connection,
    repository: &RepositoryId,
    address: &str,
    scope: &str,
) -> StoreResult<Option<WorkId>> {
    // Printed paths start at the repository. A relative path can still be
    // entered from a checkout when it does not name a repository path.
    if let Some(id) = select_below(conn, Some(repository), repository.into(), address)? {
        return Ok(Some(id));
    }
    if scope != repository.as_str() {
        let mut lineage = conn.prepare_cached(&format!(
            "{} SELECT id FROM lineage WHERE repository=?2 AND id!=?2 ORDER BY depth",
            lineage("?1"),
        ))?;
        let scopes =
            lineage.query_map(params![scope, repository], |row| row.get::<_, WorkId>(0))?;
        for parent in scopes {
            if let Some(id) = select_below(conn, Some(repository), parent?, address)? {
                return Ok(Some(id));
            }
        }
    }
    Ok(None)
}

fn select_below(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    mut parent: WorkId,
    address: &str,
) -> StoreResult<Option<WorkId>> {
    for segment in address.split('/') {
        let Some(id) = select_child(conn, repository, &parent, segment)? else {
            return Ok(None);
        };
        parent = id;
    }
    Ok(Some(parent))
}

fn select_child(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    parent: &WorkId,
    segment: &str,
) -> StoreResult<Option<WorkId>> {
    let selector = WorkSelector::parse(segment);
    if let Some(id) = select_exact(conn, repository, Some(parent), &selector)? {
        return Ok(Some(id));
    }
    let name = "SELECT id FROM tasks WHERE parent_task_id=?1 AND repository_id IS ?2
                AND short_name IS NOT NULL AND lower(short_name)=lower(?3)";
    let args = params![parent, repository, segment];
    let open = conn
        .prepare_cached(&format!("{name} AND {OPEN_WORK}"))?
        .query_row(args, |row| row.get(0))
        .optional()?;
    if open.is_some() {
        return Ok(open);
    }
    let matches = prefix_matches(conn, repository, Some(parent), &selector)?;
    if !matches.is_empty() {
        return select_match(conn, segment, matches);
    }
    // Old names still work when no current name or ID uses the segment.
    let ended = conn
        .prepare_cached(&format!("{name} AND NOT ({OPEN_WORK}) LIMIT 2"))?
        .query_map(args, |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    select_match(conn, segment, ended)
}

fn prefix_matches(
    conn: &Connection,
    repository: Option<&RepositoryId>,
    parent: Option<&WorkId>,
    selector: &WorkSelector<'_>,
) -> StoreResult<Vec<WorkId>> {
    let Some(prefix) = &selector.local_prefix else {
        return Ok(Vec::new());
    };
    // Seek the two ID ranges before checking repository or parent membership.
    let mut ids = conn.prepare_cached(
        "SELECT id FROM tasks WHERE +repository_id IS ?1 AND (?4 IS NULL OR parent_task_id=?4)
           AND ((id>=?2 AND id<?2||'~') OR (id>='task_'||?3 AND id<'task_'||?3||'~'))
         LIMIT 2",
    )?;
    let matches = ids
        .query_map(
            params![repository, selector.uuid_prefix(), prefix, parent],
            |row| row.get(0),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(matches)
}

fn select_match(
    conn: &Connection,
    address: &str,
    matches: Vec<WorkId>,
) -> StoreResult<Option<WorkId>> {
    match matches.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(id.clone())),
        _ => {
            let path = work_path("?1");
            let mut query = conn.prepare_cached(&format!("SELECT COALESCE({path},?1)"))?;
            let mut paths = matches
                .iter()
                .map(|id| query.query_row([id], |row| row.get::<_, String>(0)))
                .collect::<Result<Vec<_>, _>>()?;
            paths.sort_unstable();
            Err(crate::StoreError::InvalidData(format!(
                "Work {address:?} is ambiguous: {}",
                paths.join(", ")
            )))
        }
    }
}

/// Repository-relative address through every parent, including ended Work.
pub(crate) fn work_path(id: &str) -> String {
    format!(
        "({}, parts AS (
             SELECT w.id,w.parent_task_id,w.repository_id,w.short_name,
                    ({OPEN_WORK}) AS open,l.depth,CASE
                 WHEN substr(w.id,1,5)='task_' THEN substr(w.id,6,6)
                 ELSE substr(w.id,1,6) END AS prefix
             FROM lineage l CROSS JOIN tasks w ON w.id=l.id
             WHERE l.parent IS NOT NULL AND w.id IS NOT w.repository_id
         ) SELECT group_concat(segment, '/') FROM (
             SELECT CASE
                 WHEN p.short_name IS NOT NULL THEN
                     CASE WHEN NOT p.open OR EXISTS(
                         SELECT 1 FROM tasks other WHERE other.id=lower(p.short_name)
                           AND other.repository_id=p.repository_id AND other.id!=p.id
                           AND (p.parent_task_id=p.repository_id OR other.parent_task_id=p.parent_task_id)
                     ) THEN p.id ELSE p.short_name END
                 WHEN length(p.prefix)=6 AND p.prefix NOT GLOB '*[^0-9a-f]*'
                   AND NOT EXISTS(
                       SELECT 1 FROM tasks WHERE parent_task_id=p.parent_task_id
                         AND short_name IS NOT NULL AND lower(short_name)=p.prefix AND {OPEN_WORK}
                   ) AND NOT EXISTS(
                       SELECT 1 FROM tasks other WHERE other.id!=p.id AND other.id!=p.repository_id
                         AND (p.parent_task_id=p.repository_id OR other.parent_task_id=p.parent_task_id)
                         AND +other.repository_id=p.repository_id AND (
                             (other.id>=p.prefix AND other.id<p.prefix||'~')
                             OR (other.id>='task_'||p.prefix AND other.id<'task_'||p.prefix||'~')
                         )
                   ) THEN p.prefix
                 ELSE p.id END AS segment
             FROM parts p ORDER BY p.depth DESC
         ))",
        lineage(id),
    )
}

pub(crate) fn nearest_area(start: &str) -> String {
    format!(
        "({} SELECT w.id FROM lineage CROSS JOIN tasks w ON w.id=lineage.id
          WHERE w.short_name IS NOT NULL ORDER BY lineage.depth LIMIT 1)",
        lineage(start),
    )
}

/// The released Task DTO can only name areas that also have a Wave row.
pub(crate) fn nearest_released_wave(start: &str) -> String {
    format!("(SELECT wave_id FROM work_released_waves WHERE work_id={start})")
}

pub(crate) fn nearest_project_link(start: &str, provider: &str) -> String {
    project_link(start, provider, 0)
}

pub(crate) fn inherited_project_link(start: &str, provider: &str) -> String {
    project_link(start, provider, 1)
}

fn project_link(start: &str, provider: &str, min_depth: u8) -> String {
    format!(
        "({} SELECT link.id FROM lineage a CROSS JOIN work_links link ON link.work_id=a.id
          WHERE a.depth>={min_depth} AND link.domain='tracker' AND link.external_kind='project' AND link.unlinked_at IS NULL
            AND ({provider} IS NULL OR link.provider={provider})
          ORDER BY a.depth,link.provider LIMIT 1)",
        lineage(start),
    )
}

/// Members of a linked Project, or of an area's own local board before it
/// links. A nested link for that tracker starts a separate Project.
pub(crate) fn placement_subtree(root: &str, provider: &str) -> String {
    format!(
        "WITH RECURSIVE placement(id,repository_id,short_name) AS (
             SELECT child.id,child.repository_id,child.short_name FROM tasks owner
             CROSS JOIN tasks child ON child.parent_task_id=owner.id
             WHERE owner.id={root} AND child.repository_id=owner.repository_id
             UNION ALL
             SELECT child.id,child.repository_id,child.short_name FROM placement parent
             CROSS JOIN tasks child ON child.parent_task_id=parent.id
             WHERE child.repository_id=parent.repository_id
               AND CASE WHEN {provider} IS NULL THEN parent.short_name IS NULL
                   ELSE NOT EXISTS(SELECT 1 FROM work_links l WHERE l.work_id=parent.id
                       AND l.domain='tracker' AND l.external_kind='project'
                       AND l.provider={provider} AND l.unlinked_at IS NULL) END
         )"
    )
}

/// The selected Wave first, followed by the named ancestors that supply defaults.
pub(crate) fn wave_lineage(conn: &Connection, id: &WaveId) -> StoreResult<Vec<WaveAncestor>> {
    let mut query = conn.prepare_cached(&format!(
        "{}
         SELECT t.id,t.short_name,r.repo
         FROM lineage l CROSS JOIN tasks t ON t.id=l.id
         JOIN repository_plans r ON r.id=l.repository
         JOIN waves w ON w.id=t.id
         WHERE t.short_name IS NOT NULL ORDER BY l.depth",
        lineage("?1"),
    ))?;
    let rows = query.query_map([id], |row| {
        Ok(WaveAncestor {
            id: row.get(0)?,
            name: row.get(1)?,
            repo: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// SQL selecting a Wave and its Work subtree as `(id, is_task)`.
/// `root` is a SQL parameter, never a Wave name or ID.
pub(crate) fn wave_work_subtree(root: &str) -> String {
    format!(
        "WITH RECURSIVE subtree(id,repository_id,is_task) AS (
            SELECT id,repository_id,short_name IS NULL FROM tasks WHERE id={root}
            UNION
            SELECT t.id,t.repository_id,t.short_name IS NULL FROM subtree branch
            CROSS JOIN tasks t ON t.parent_task_id=branch.id
            WHERE t.repository_id=branch.repository_id
              AND (t.short_name IS NULL OR t.abandoned_at IS NULL)
        ) SELECT id,is_task FROM subtree"
    )
}

impl<'a> WorkAncestry<'a> {
    /// Use the same checkout and SQLite snapshot for the entire reading.
    pub fn new(conn: &'a Connection, repo: &'a str) -> Self {
        Self { conn, repo }
    }

    pub fn resolve(&self, work: &WorkId) -> StoreResult<Option<WorkId>> {
        Ok(self.ancestors(work)?.into_iter().next())
    }

    /// The selected node first, followed by the ancestors of its Work row.
    pub fn ancestors(&self, selected: &WorkId) -> StoreResult<Vec<WorkId>> {
        // Only a request for the root itself follows the selected identity.
        // Descendants under a retained identity keep their own ancestry.
        let root = self
            .conn
            .prepare_cached(
                "SELECT p.repo_id FROM repository_plans r
             LEFT JOIN repo_paths p ON p.path=r.repo AND r.repo=?2
             WHERE r.id=?1",
            )?
            .query_row(params![selected, self.repo], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?;
        let id = match &root {
            Some(Some(root)) => root,
            Some(None) => return Ok(Vec::new()),
            None => selected.as_str(),
        };
        let mut query = self.conn.prepare_cached(&format!(
            "{}
             SELECT t.id FROM lineage l CROSS JOIN tasks t ON t.id=l.id
             LEFT JOIN repository_plans r ON r.id=l.repository
             WHERE (r.repo=?2 OR (l.repository IS NULL AND ?2=?3))
               AND (t.short_name IS NULL OR t.abandoned_at IS NULL)
             ORDER BY l.depth",
            lineage("?1"),
        ))?;
        let rows = query.query_map(params![id, self.repo, PERSONAL_CHANNEL], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl SqliteStore {
    /// Nearest repositories of these Works, including ended Work and repositories themselves.
    pub fn repository_ancestors(&self, works: &HashSet<&WorkId>) -> StoreResult<HashSet<WorkId>> {
        let ids = serde_json::to_string(works)?;
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "WITH RECURSIVE path(id,parent,is_repo,depth) AS (
                SELECT w.id,w.parent_task_id,w.id IS w.sync_channel,0
                FROM json_each(?1) ids CROSS JOIN tasks w ON w.id=ids.value
                UNION ALL
                SELECT w.id,w.parent_task_id,w.id IS w.sync_channel,p.depth+1
                FROM path p CROSS JOIN tasks w ON w.id=p.parent
                WHERE NOT p.is_repo AND p.depth<64
            )
            SELECT id FROM path WHERE is_repo",
        )?;
        let rows = query.query_map([ids], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether `root` is `wave` itself or an ancestor in its repository.
    pub fn wave_contains(&self, root: &WaveId, wave: &WaveId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(wave_lineage(&conn, wave)?
            .iter()
            .any(|wave| &wave.id == root))
    }

    pub fn resolve_work(&self, repo: &str, work: &WorkId) -> StoreResult<Option<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        WorkAncestry::new(&snapshot, repo).resolve(work)
    }

    pub fn work_ancestors(&self, repo: &str, work: &WorkId) -> StoreResult<Vec<WorkId>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        WorkAncestry::new(&snapshot, repo).ancestors(work)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::session::{PrimaryScope, SessionFilter};
    use crate::test_fixture;
    use crate::work::task::NewTask;
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;

    #[test]
    fn repository_ancestors_include_ended_work_and_skip_unplaced_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repo = WorkId::from(test_fixture::repository(&store, "/repo"));
        let area = WorkId::new();
        let ended = WorkId::new();
        store
            .save_work(&area, &[PlanField::Parent(Some(repo.clone()))], None)
            .unwrap();
        store
            .save_work(
                &ended,
                &[PlanField::Parent(Some(area)), PlanField::EndedAt(Some(1))],
                None,
            )
            .unwrap();

        let other = WorkId::from(test_fixture::repository(&store, "/other"));
        let absent = WorkId::new();
        let works = HashSet::from([&other, &ended, &absent]);
        assert_eq!(
            store.repository_ancestors(&works).unwrap(),
            HashSet::from([repo, other])
        );
    }

    #[test]
    fn opaque_task_keys_are_not_exact_work_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let store = test_fixture::open(&path).unwrap();
        let repo = test_fixture::repository(&store, "/repo");
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             VALUES('opaque-key',?1,'TEST-1',1)",
            [&repo],
        )
        .unwrap();

        assert!(store.work_at("/repo", "opaque-key").unwrap().is_none());
        assert_eq!(store.resolve_task_id("opaque-key", None).unwrap(), None);
    }

    #[test]
    fn work_paths_round_trip_across_unnamed_parents_and_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repo = "/repo";
        let root = WorkId::from(test_fixture::repository(&store, repo));
        let file = |id: WorkId, parent: &WorkId, name: Option<&str>| {
            store
                .save_work(
                    &id,
                    &[
                        PlanField::Parent(Some(parent.clone())),
                        PlanField::ShortName(name.map(str::to_owned)),
                        PlanField::Title(Some(name.unwrap_or("Unnamed parent").into())),
                    ],
                    None,
                )
                .unwrap();
            id
        };
        let named = |parent: &WorkId, name| file(WorkId::new(), parent, Some(name));
        let platform = named(&root, "platform");
        let nested = named(&platform, "sync");
        let unnamed = file(
            WorkId::parse("task_c537a000000040008000000000000000").unwrap(),
            &root,
            None,
        );
        let hidden = named(&unnamed, "sync");
        let top = named(&root, "sync");
        let select = |address: &str| store.work_at(repo, address).unwrap().unwrap().id;

        assert_eq!(select("SYNC"), top);
        assert!(store
            .work_at(repo, &format!("platform/{top}"))
            .unwrap()
            .is_none());
        assert_eq!(select("platform/sync"), nested);
        assert_eq!(
            store
                .work_at_from(repo, "sync", Some(&platform))
                .unwrap()
                .unwrap()
                .id,
            nested
        );

        store
            .save_work(&top, &[PlanField::ShortName(None)], None)
            .unwrap();
        let error = store.work_at(repo, "sync").unwrap_err().to_string();
        assert!(error.ends_with("c537a0/sync, platform/sync"), "{error}");
        assert_eq!(select("C537A0/sync"), hidden);
        assert_eq!(select("task_c537a0/sync"), hidden);
        assert_eq!(select("platform/sync"), nested);
        assert_eq!(select("c537a/sync"), hidden);

        let shadow = named(&root, "c537a0");
        let shadow_child = named(&shadow, "sync");
        assert_eq!(select("c537a0/sync"), shadow_child);
        let address = |id| store.work_by_id(id).unwrap().unwrap().identifier;
        assert_eq!(address(&hidden), format!("{unnamed}/sync"));
        assert_eq!(select(&address(&hidden)), hidden);

        let local_platform = named(&platform, "platform");
        named(&local_platform, "sync");
        let local_only = named(&local_platform, "local");
        assert_eq!(
            store
                .work_at_from(repo, "platform/sync", Some(&platform))
                .unwrap()
                .unwrap()
                .id,
            nested
        );
        assert_eq!(
            store
                .work_at_from(repo, "platform/local", Some(&platform))
                .unwrap()
                .unwrap()
                .id,
            local_only
        );

        store
            .save_work(&shadow, &[PlanField::EndedAt(Some(1))], None)
            .unwrap();
        let replacement = named(&root, "c537a0");
        let replacement_child = named(&replacement, "sync");
        assert_eq!(select("c537a0/sync"), replacement_child);
        assert_eq!(address(&shadow_child), format!("{shadow}/sync"));
        assert_eq!(select(&address(&shadow_child)), shadow_child);

        let alias = named(&root, unnamed.as_str());
        assert_eq!(address(&alias), alias.as_str());
        assert_eq!(select(&address(&alias)), alias);
        assert_eq!(select(&format!("{unnamed}/sync")), hidden);
    }

    #[test]
    fn wave_reads_follow_parent_tasks_across_tracker_projects() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&dir.path().join("store.db")).unwrap();
        let repository = test_fixture::repository(&store, "/repo");
        let platform = test_fixture::project(&store, "/repo", "platform");
        let runtime = test_fixture::project(&store, "/repo", "runtime");
        let file = |title: &str, project, parent_task_id| {
            store
                .create_task(&NewTask {
                    id: WorkId::new(),
                    repository_id: repository.clone(),
                    project_id: project,
                    parent_task_id,
                    due_date: None,
                    title: title.into(),
                    description: String::new(),
                })
                .unwrap()
                .id
        };
        let parent = file("Parent", Some(platform.id), None);
        let child = file("Child", Some(runtime.id), Some(parent.clone()));
        let grandchild = file("Grandchild", None, Some(child.clone()));
        let session = test_fixture::unpublished_conversation(
            Some(child.clone()),
            Some(platform.wave_id.clone()),
            1,
        );
        let session = store.create_session_prepared(session, None).unwrap();
        let primary = store
            .ensure_primary_session(
                &PrimaryScope::Named(loopflow_model::id::WorkId::from(&runtime.wave_id)),
                test_fixture::unpublished_conversation(None, Some(runtime.wave_id.clone()), 2),
                None,
            )
            .unwrap();
        let sessions = |wave| {
            store
                .projected_sessions(
                    &SessionFilter {
                        wave: Some(wave),
                        headless: true,
                        ..Default::default()
                    },
                    None,
                    3,
                    "[]",
                )
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>()
        };

        assert_eq!(
            store.task_ids_in_wave(&platform.wave_id).unwrap(),
            [parent, child, grandchild].into_iter().collect()
        );
        assert_eq!(store.open_task_count(&platform.wave_id).unwrap(), 3);
        assert_eq!(store.open_task_count(&runtime.wave_id).unwrap(), 0);
        assert_eq!(sessions(platform.wave_id), [session.id]);
        assert_eq!(sessions(runtime.wave_id), [primary.id]);
    }
}
