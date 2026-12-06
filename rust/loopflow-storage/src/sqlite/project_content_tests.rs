use crate::work::wave::Wave;
use loopflow_model::durable::ProjectId;
use loopflow_model::id::WaveId;
use loopflow_model::plan::WorkValue::{ProjectDescription, ProjectName, ProjectSummary};

#[test]
fn the_held_project_saves_work_content_and_keeps_its_tracker_name_separate() {
    use crate::planning_sync::TrackerKind;
    use loopflow_model::plan::{ProjectStatus, WorkValue};

    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("store.db");
    let store = crate::test_fixture::open(&database).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let observed = crate::planning::TrackerProject {
        id: "1234567801234567".into(),
        revision: None,
        slug: "tracker-product".into(),
        name: "Tracker Product".into(),
        summary: "Initial outcome".into(),
        description: Some("Initial brief".into()),
        status: ProjectStatus::Started,
        url: Some("https://app.asana.com/0/1234567801234567".into()),
        team_ids: vec![],
    };
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        17,
        TrackerKind::Asana,
    )
    .unwrap();
    let project = store.project_of_wave(wave.id()).unwrap().unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute("DELETE FROM tracker_projects WHERE id=?1", [&observed.id])
        .unwrap();
    store
        .edit_project_fields(
            &project.id,
            &[
                ProjectSummary("Updated outcome".into()),
                ProjectDescription(Some("Updated brief".into())),
                WorkValue::ProjectRank(7),
                WorkValue::ProjectStatus(ProjectStatus::Completed),
                ProjectName(Some("Renamed tracker Project".into())),
            ],
        )
        .unwrap();
    let pending = store.pending_project_fields(&project.id).unwrap();
    assert!(pending.iter().any(|action| {
        action.tracker == TrackerKind::Asana && action.subject.as_deref() == Some("project_name")
    }));
    drop(store);

    let store = crate::test_fixture::open(&database).unwrap();
    assert_eq!(store.list_waves(Some("/repo")).unwrap()[0].id(), wave.id());
    let conn = store.conn.lock().unwrap();
    let content: (String, String, String, String, u32) = conn
        .query_row(
            "SELECT short_name,issue_title,issue_description,planning_state,planning_rank
             FROM tasks WHERE id=?1",
            [wave.id()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        content,
        (
            "product".into(),
            "Updated outcome".into(),
            "Updated brief".into(),
            "completed".into(),
            7,
        )
    );
    let link: (String, String, String, String, i64) = conn
        .query_row(
            "SELECT provider,external_id,external_identifier,json_extract(config_json,'$.name'),synced_at
             FROM work_links WHERE work_id=?1 AND external_kind='project' AND unlinked_at IS NULL",
            [wave.id()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        link,
        (
            "asana".into(),
            observed.id,
            observed.slug,
            "Renamed tracker Project".into(),
            17,
        )
    );
    drop(conn);
    assert_eq!(store.project_url(&project.id).unwrap(), observed.url);
}

#[test]
fn a_project_rename_keeps_the_observation_it_was_based_on() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let linear = wave.id().to_string();
    let observed = serde_json::from_value(serde_json::json!({
        "id":linear, "revision":"2026-10-10T12:00:00Z", "slug":"product", "name":"Product", "summary":"",
        "workflow":"", "status":"started", "team_ids":["team"]
    })).unwrap();
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        17,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    let project = store.project_of_wave(wave.id()).unwrap().unwrap();
    store
        .edit_project_fields(&project.id, &[ProjectName(Some("Renamed".into()))])
        .unwrap();
    let change = store.pending_project_fields(&project.id).unwrap().remove(0);
    assert_eq!(
        change.base.as_ref().unwrap(),
        &serde_json::json!({"revision":"2026-10-10T12:00:00Z", "value":{"field":"project_name","value":"Product"}})
    );
    assert!(store.attempt_tracker_action(&change).unwrap());
    assert_eq!(store.project(&project.id).unwrap().unwrap().name, "Renamed");
    let retained: i64 = store
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT observed_at FROM tracker_projects WHERE id=?1",
            [&linear],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, 17);
}

#[test]
fn project_prose_unobserved_baseline_stays_unknown_at_the_same_revision() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let linear = wave.id().to_string();
    let mut observed: crate::planning::TrackerProject = serde_json::from_value(serde_json::json!({
        "id":linear, "revision":"2026-10-10T12:00:00Z", "slug":"product", "name":"Product", "summary":"",
        "workflow":"", "status":"started", "team_ids":["team"]
    })).unwrap();
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        1,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    let project = store.project_of_wave(wave.id()).unwrap().unwrap();
    store
        .edit_project_fields(
            &project.id,
            &[ProjectDescription(Some("Saved without a baseline".into()))],
        )
        .unwrap();
    let change = store.pending_project_fields(&project.id).unwrap().remove(0);
    assert_eq!(change.base, None);
    observed.description = Some(String::new());
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        2,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    // The unsent save is sent after the observed prose, so it wins and
    // rebases onto the value it will replace.
    assert_eq!(
        store.project(&project.id).unwrap().unwrap().description,
        "Saved without a baseline"
    );
    let conn = store.conn.lock().unwrap();
    let base: String = conn
        .query_row(
            "SELECT base_json FROM tracker_actions WHERE id=?1",
            [&change.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&base).unwrap()["value"]["value"],
        ""
    );
}

#[test]
fn project_prose_partial_observation_retains_its_original_baseline_and_age() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let linear = wave.id().to_string();
    let mut observed: crate::planning::TrackerProject = serde_json::from_value(serde_json::json!({
        "id":linear, "revision":"2026-10-10T12:00:00Z", "slug":"product", "name":"Product", "summary":"", "description":"Baseline",
        "workflow":"", "status":"started", "team_ids":["team"]
    })).unwrap();
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        17,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    let project = store.project_of_wave(wave.id()).unwrap().unwrap();
    observed.description = None;
    observed.revision = Some("2026-10-10T12:01:00Z".into());
    observed.summary = "New summary".into();
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        29,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    let saved = store.project(&project.id).unwrap().unwrap();
    assert_eq!(saved.description, "Baseline");
    assert_eq!(saved.summary, "New summary");
    store
        .edit_project_fields(&project.id, &[ProjectDescription(Some("Next save".into()))])
        .unwrap();
    let change = store.pending_project_fields(&project.id).unwrap().remove(0);
    assert_eq!(
        change.base.as_ref().unwrap(),
        &serde_json::json!({"value":{"field":"project_description","value":"Baseline"}, "revision":"2026-10-10T12:00:00Z"})
    );
    let prose: String = store
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT json_object('value',description,'revision',description_revision,'observed_at',description_observed_at) FROM tracker_projects WHERE id=?1",
            [&linear],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&prose).unwrap(),
        serde_json::json!({"value":"Baseline", "revision":"2026-10-10T12:00:00Z", "observed_at":17})
    );
    observed.description = Some("Baseline".into());
    crate::sqlite::linear_events::accept_linear_project_in(
        &store,
        wave.id(),
        &observed,
        30,
        crate::planning_sync::TrackerKind::Linear,
    )
    .unwrap();
    assert_eq!(
        store.project(&project.id).unwrap().unwrap().description,
        "Next save"
    );
    assert_eq!(
        store.pending_project_fields(&project.id).unwrap(),
        vec![change]
    );
}

#[test]
fn project_edit_failure_rolls_back_fields_and_receipts() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let project = ProjectId::new();
    let conn = store.conn.lock().unwrap();
    conn.execute("INSERT OR REPLACE INTO projects(id,wave_id,created_at,updated_at,project_slug,project_name,description)
        VALUES(?1,?2,1,1,'product','Original','')",rusqlite::params![project.as_str(),wave.id()]).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_project_save BEFORE UPDATE ON projects
        BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
    )
    .unwrap();
    drop(conn);
    let before = store.revisions().unwrap();
    assert!(store
        .edit_project_fields(
            &project,
            &[
                ProjectName(Some("Changed".into())),
                ProjectSummary("New summary".into())
            ]
        )
        .is_err());
    let read = store.project(&project).unwrap().unwrap();
    assert_eq!(read.name, "Original");
    assert_eq!(read.summary, "");
    assert!(store.pending_project_fields(&project).unwrap().is_empty());
    assert_eq!(store.revisions().unwrap(), before);
}

#[test]
fn unchanged_project_content_saves_nothing_with_and_without_linear_mapping() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("store.db");
    let store = crate::test_fixture::open(&database).unwrap();
    for (name, mapping) in [("offline", None), ("connected", Some("linear-project"))] {
        let wave = Wave::new(WaveId::new(), name.into(), "/repo".into());
        crate::test_fixture::wave(&store, &wave);
        let project = ProjectId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO projects(id,wave_id,external_project_id,created_at,updated_at,
             project_slug,project_name,description) VALUES(?1,?2,?3,1,1,?4,?4,'')",
                rusqlite::params![project.as_str(), wave.id(), mapping, name],
            )
            .unwrap();
        let before = store.revisions().unwrap();
        let changes = store.pending_project_fields(&project).unwrap();
        store
            .edit_project_fields(
                &project,
                &[ProjectName(Some(name.into())), ProjectSummary("".into())],
            )
            .unwrap();
        assert_eq!(store.revisions().unwrap(), before);
        assert_eq!(store.pending_project_fields(&project).unwrap(), changes);
    }
}

#[test]
fn a_linked_projects_url_is_kept_from_the_tracker_read() {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let wave = Wave::new(WaveId::new(), "product".into(), "/repo".into());
    crate::test_fixture::wave(&store, &wave);
    let read = |revision: &str, url: serde_json::Value| {
        let observed = serde_json::from_value(serde_json::json!({
            "id":wave.id().to_string(), "revision":revision, "slug":"product", "name":"Product",
            "summary":"", "status":"started", "team_ids":["team"], "url":url
        }))
        .unwrap();
        crate::sqlite::linear_events::accept_linear_project_in(
            &store,
            wave.id(),
            &observed,
            17,
            crate::planning_sync::TrackerKind::Linear,
        )
        .unwrap();
    };
    let url = "https://linear.app/loopflow/project/product-1a2b3c4d5e6f";
    read("2026-10-10T12:00:00Z", url.into());
    let project = store.project_of_wave(wave.id()).unwrap().unwrap();
    assert_eq!(
        store.project_url(&project.id).unwrap().as_deref(),
        Some(url)
    );
    // A read from a peer on released lf carries no URL; the known one stays.
    read("2026-10-11T12:00:00Z", serde_json::Value::Null);
    assert_eq!(
        store.project_url(&project.id).unwrap().as_deref(),
        Some(url)
    );
}
