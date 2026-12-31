//! Frozen conversion of released primary captures. Attempt snapshots and
//! closed steps retain the numbering in which they were recorded.
use std::collections::{BTreeMap, HashSet};

use loopflow_model::id::LfProcessId;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::{StoreError, StoreResult};

pub(super) fn upgrade(conn: &Connection) -> StoreResult<()> {
    // Finish the scan before updating runs or changing the trigger schema.
    let ids = conn
        .prepare(
            r#"SELECT run_id FROM primary_runs
           WHERE instr(graph, '"interactive"') OR instr(graph, '"human"')"#,
        )?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for id in ids {
        let (raw, mut step, start): (String, String, Option<String>) = conn.query_row(
            "SELECT graph,step,run_start FROM runs WHERE run_id=?",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let mut graph: Value = serde_json::from_str(&raw)?;
        let mut used = HashSet::from(["start".into(), "end".into()]);
        if !inspect(&graph["steps"], &mut used) {
            continue;
        }
        let stop: Option<(String, String)> = conn
            .query_row(
                "SELECT stop_kind,stop_payload FROM run_steps
                 WHERE run_id=? AND stop_kind IS NOT NULL AND ended_at IS NULL",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let body = Body::expand(&mut graph["steps"], &mut used, &step)?;
        let mut cursor: Option<Value> = start.as_deref().map(serde_json::from_str).transpose()?;
        if let Some(cursor) = &mut cursor {
            body.translate(cursor)?;
        }
        if let Some((kind, payload)) = &stop {
            if kind == "checkpoint" {
                body.translate_checkpoint(conn, &id, payload)?;
            }
        }
        let graph = graph.to_string();
        if let Some((name, pending)) = body.pending {
            step = name;
            if cursor.is_none() && stop.is_none() {
                // A pending worker resumes like a moved Run with no live carrier.
                conn.execute(
                    "UPDATE runs SET graph=?,step=?,run_start=?,lf_process_id=?,
                     run_pid=NULL,run_os_started_at=NULL,run_died_at=NULL WHERE run_id=?",
                    params![graph, step, pending.to_string(), LfProcessId::new(), id],
                )?;
                continue;
            }
        }
        conn.execute(
            "UPDATE runs SET graph=?,step=?,run_start=? WHERE run_id=?",
            params![graph, step, cursor.map(|c| c.to_string()), id],
        )?;
    }
    Ok(())
}

fn interactive(skill: &Value) -> bool {
    skill["interactive"] == true || skill["human"] == true
}

// Reserve all navigation names before naming the first checkpoint.
fn inspect(steps: &Value, used: &mut HashSet<String>) -> bool {
    let mut found = false;
    for step in steps.as_array().into_iter().flatten() {
        let skill = &step["Skill"];
        found |= interactive(skill);
        for name in [
            &skill["skill"]["name"],
            &skill["interactive_name"],
            &skill["id"],
            &step["Breakpoint"]["name"],
            &step["Xor"]["router"]["name"],
        ] {
            if let Some(name) = name.as_str() {
                used.insert(name.into());
            }
        }
        for node in step.as_object().into_iter().flat_map(|o| o.values()) {
            if let Some(source) = node["sources"][1].as_str() {
                used.insert(source.into());
            }
        }
        let item = &step["Command"]["item"];
        if let Some(command) = item["command"].as_str() {
            used.insert(command.into());
            let args = item["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str);
            used.insert(
                std::iter::once(command)
                    .chain(args)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        if let Some(paths) = step["Xor"]["paths"].as_object() {
            for path in paths.values() {
                found |= inspect(&path["steps"], used);
            }
        }
    }
    found
}

fn checkpoint(worker: &str, used: &mut HashSet<String>) -> String {
    let words = worker
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    let base = format!("after-{}", words.join("-"));
    let mut name = base.clone();
    let mut suffix = 2;
    while !used.insert(name.clone()) {
        name = format!("{base}#{suffix}");
        suffix += 1;
    }
    name
}

fn invalid() -> StoreError {
    StoreError::InvalidData("invalid legacy interactive graph or cursor".into())
}

struct Body {
    // Old entry boundaries including the end. Decisions move to the last
    // node before the next boundary, while restarts stay at the first.
    starts: Vec<usize>,
    paths: BTreeMap<(usize, String), Body>,
    pending: Option<(String, Value)>,
}

impl Body {
    fn expand(steps: &mut Value, used: &mut HashSet<String>, wait: &str) -> StoreResult<Self> {
        let steps = steps.as_array_mut().ok_or_else(invalid)?;
        let mut starts = Vec::with_capacity(steps.len() + 1);
        let mut paths = BTreeMap::new();
        let mut pending = None;
        for (i, mut step) in std::mem::take(steps).into_iter().enumerate() {
            let entry = steps.len();
            starts.push(entry);
            if let Some(xor) = step.get_mut("Xor") {
                let branches = xor["paths"].as_object_mut().ok_or_else(invalid)?;
                for (name, path) in branches.iter_mut().collect::<BTreeMap<_, _>>() {
                    let mut body = Self::expand(&mut path["steps"], used, wait)?;
                    if pending.is_none() {
                        pending = body.pending.take().map(|(worker,cursor)| (worker,json!({
                            "index":entry,"child":{"type":"xor","selected":name,"cursor":cursor}
                        })));
                    }
                    paths.insert((i, name.clone()), body);
                }
            }
            let mut stop = None;
            if let Some(skill) = step.get_mut("Skill") {
                let expand = interactive(skill);
                let fields = skill.as_object_mut().ok_or_else(invalid)?;
                fields.remove("interactive");
                fields.remove("human");
                let alias = fields.remove("interactive_name");
                let worker = skill["id"]
                    .as_str()
                    .or_else(|| skill["skill"]["name"].as_str())
                    .ok_or_else(invalid)?;
                if expand {
                    if pending.is_none()
                        && alias.as_ref().and_then(Value::as_str).unwrap_or(worker) == wait
                    {
                        pending = Some((worker.to_owned(), json!({"index":entry})));
                    }
                    stop = Some(json!({"Breakpoint":{"name":checkpoint(worker,used),
                        "sources":skill["sources"],"returns":skill["returns"]}}));
                    skill["returns"] = Value::Null;
                }
            }
            steps.push(step);
            steps.extend(stop);
            let exit = steps.len() - 1;
            for kind in ["Skill", "Breakpoint"] {
                if let Some(back) = steps[exit][kind]["returns"].as_u64() {
                    let target = i.checked_sub(back as usize).ok_or_else(invalid)?;
                    steps[exit][kind]["returns"] = json!(exit - starts[target]);
                }
            }
        }
        starts.push(steps.len());
        Ok(Self {
            starts,
            paths,
            pending,
        })
    }

    fn translate_checkpoint(&self, conn: &Connection, id: &str, payload: &str) -> StoreResult<()> {
        let mut arrival: Value = serde_json::from_str(payload)?;
        self.translate(&mut arrival["cursor"])?;

        // Only the migration may change a launch. Rollback restores the trigger on error.
        let trigger: String = conn.query_row(
            "SELECT sql FROM sqlite_master WHERE name='run_steps_launch_is_immutable' AND type='trigger'",
            [],
            |row| row.get(0),
        )?;
        conn.execute_batch("DROP TRIGGER run_steps_launch_is_immutable")?;
        conn.execute(
            "UPDATE run_steps SET stop_payload=?
             WHERE run_id=? AND stop_kind='checkpoint' AND ended_at IS NULL",
            params![arrival.to_string(), id],
        )?;
        conn.execute_batch(&trigger)?;
        Ok(())
    }

    fn translate(&self, cursor: &mut Value) -> StoreResult<()> {
        let old = cursor["index"].as_u64().ok_or_else(invalid)? as usize;
        cursor["index"] = json!(self.starts.get(old).ok_or_else(invalid)?);
        if cursor["child"]["type"] == "xor" {
            let child = &mut cursor["child"];
            let selected = child["selected"].as_str().ok_or_else(invalid)?;
            self.paths
                .get(&(old, selected.into()))
                .ok_or_else(invalid)?
                .translate(&mut child["cursor"])?;
        }
        if let Some(counts) = cursor
            .pointer_mut("/progress/repeats")
            .and_then(Value::as_object_mut)
        {
            let mut old = std::mem::take(counts);
            self.translate_counts("", "", &mut old, counts);
            counts.extend(old);
        }
        Ok(())
    }

    fn translate_counts(
        &self,
        old: &str,
        new: &str,
        counts: &mut serde_json::Map<String, Value>,
        translated: &mut serde_json::Map<String, Value>,
    ) {
        for (i, bounds) in self.starts.windows(2).enumerate() {
            if let Some(count) = counts.remove(&format!("{old}{i}")) {
                translated.insert(format!("{new}{}", bounds[1] - 1), count);
            }
        }
        for ((i, name), path) in &self.paths {
            path.translate_counts(
                &format!("{old}xor:{i}:{name}/"),
                &format!("{new}xor:{}:{name}/", self.starts[*i]),
                counts,
                translated,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration_runner::fixtures::{apply_before_migration, apply_migration_section};
    use crate::test_fixture::{build, observers};

    const MIGRATION: &str = "retire_legacy_interactive_graphs";

    #[test]
    fn upgrade_primary_captures_in_place() {
        let conn = Connection::open_in_memory().unwrap();
        apply_before_migration(&observers(), &build(), &conn, MIGRATION);
        conn.execute_batch("PRAGMA foreign_keys=OFF; BEGIN EXCLUSIVE")
            .unwrap();
        no_writes_to_history_side_runs_or_canonical_captures(&conn);
        idle_wait_keeps_the_pending_occurrence_without_an_alias(&conn);
        nested_restarts_keep_routes_loop_counts_and_verdicts(&conn);
        open_checkpoint_moves_but_history_and_launch_protection_stay_intact(&conn);
    }

    fn seed(conn: &Connection, id: &str, step: &str, steps: Value) {
        conn.execute(
            "INSERT INTO runs(run_id,task_id,step,graph,updated_at) VALUES(?1,?1,?2,?3,1)",
            params![
                id,
                step,
                json!({"name":"saved","steps":steps,"extra":7}).to_string()
            ],
        )
        .unwrap();
    }

    fn worker(name: &str, interactive: bool) -> Value {
        json!({"Skill":{"skill":{"name":name},"interactive":interactive,"sources":["saved"]}})
    }

    fn read(conn: &Connection, id: &str) -> Value {
        let raw: String = conn.query_row(
            "SELECT json_object('graph',json(graph),'step',step,'start',json(run_start),
                    'carrier',lf_process_id,'stop',json(checkpoint)) FROM primary_runs WHERE run_id=?",
            [id], |r| r.get(0),
        ).unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    fn idle_wait_keeps_the_pending_occurrence_without_an_alias(conn: &Connection) {
        for wait in ["explore", "explore#2", "start", "end", "land"] {
            let alias = (wait == "explore#2").then_some(wait);
            seed(
                conn,
                wait,
                wait,
                json!([worker("explore",false),
                {"Skill":{"skill":{"name":"explore"},"interactive_name":alias,"human":true,"sources":["saved"]}},
                {"Command":{"item":{"command":"land","args":[]},"extra":8}}]),
            );
        }
        seed(
            conn,
            "external",
            "explore",
            json!([worker("explore", true)]),
        );
        conn.execute_batch(
            "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             VALUES('external',1,'external_wait',1,'{}')",
        )
        .unwrap();
        apply_migration_section(conn, MIGRATION);
        assert!(read(conn, "external")["carrier"].is_null());
        for wait in ["explore", "explore#2"] {
            let row = read(conn, wait);
            assert_eq!(row["step"], "explore");
            assert_eq!(row["start"], json!({"index":1}));
            assert!(row["carrier"].is_string());
            assert_eq!(row["graph"]["extra"], 7);
            let steps = &row["graph"]["steps"];
            assert_eq!(steps[2]["Breakpoint"]["name"], "after-explore");
            assert_eq!(steps[3]["Command"]["extra"], 8);
            assert!(!steps.to_string().contains("interactive"));
            assert!(!steps.to_string().contains("human"));
        }
        for wait in ["start", "end", "land"] {
            let row = read(conn, wait);
            assert_eq!(row["step"], wait);
            assert!(row["start"].is_null() && row["carrier"].is_null());
        }
        let changes = conn.total_changes();
        apply_migration_section(conn, MIGRATION);
        assert_eq!(changes, conn.total_changes());
    }

    fn nested_restarts_keep_routes_loop_counts_and_verdicts(conn: &Connection) {
        let mut review = worker("review", true);
        review["Skill"]["returns"] = json!(1);
        let mut verify = worker("verify", false);
        verify["Skill"]["returns"] = json!(2);
        let steps = json!([worker("explore",true),
            {"Xor":{"router":{"name":"xor-route"},"paths":{
                "a/b":{"steps":[worker("build",true),review]}
            }}},verify]);
        seed(conn, "restart", "review", steps.clone());
        seed(conn, "finished", "end", steps.clone());
        conn.execute_batch(r#"UPDATE runs SET run_start='{"index":3}',lf_process_id='finished' WHERE run_id='finished'"#).unwrap();
        seed(conn, "pending", "review", steps);
        let start = json!({"index":1,"progress":{"repeats":{"2":2,"xor:1:a/b/1":3}},
            "child":{"type":"xor","selected":"a/b","cursor":{"index":1,"iteration":3,
                "progress":{"repeats":{"1":3},"verdict":{"decision":"iterate","summary":"again"}}}}});
        conn.execute(
            "UPDATE runs SET run_start=?,lf_process_id='old' WHERE run_id='restart'",
            [start.to_string()],
        )
        .unwrap();
        apply_migration_section(conn, MIGRATION);
        assert_eq!(read(conn, "finished")["start"]["index"], 4);
        let row = read(conn, "restart");
        assert_eq!(row["carrier"], "old");
        assert_eq!(row["start"]["index"], 2);
        assert_eq!(
            row["start"]["progress"]["repeats"],
            json!({"3":2,"xor:2:a/b/3":3})
        );
        let child = &row["start"]["child"]["cursor"];
        assert_eq!(child["index"], 2);
        assert_eq!(child["progress"]["repeats"], json!({"3":3}));
        assert_eq!(child["progress"]["verdict"]["summary"], "again");
        let steps = &row["graph"]["steps"];
        assert_eq!(steps[3]["Skill"]["returns"], 3);
        let path = &steps[2]["Xor"]["paths"]["a/b"]["steps"];
        assert_eq!(path[3]["Breakpoint"]["returns"], 3);
        assert!(path[2]["Skill"]["returns"].is_null());
        assert_eq!(
            read(conn, "pending")["start"],
            json!({"index":2,"child":{"type":"xor","selected":"a/b","cursor":{"index":2}}})
        );
    }

    fn open_checkpoint_moves_but_history_and_launch_protection_stay_intact(conn: &Connection) {
        seed(
            conn,
            "open",
            "after-build",
            json!([worker("build",true),
            {"Breakpoint":{"name":"after-build","extra":5}},worker("review",true)]),
        );
        conn.execute_batch(
            r#"INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
            VALUES('open',1,'checkpoint',1,'{"cursor":{"index":1},"position":{"node":1}}');"#,
        )
        .unwrap();
        let trigger = || {
            conn.query_row(
                "SELECT sql FROM sqlite_master WHERE name='run_steps_launch_is_immutable'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
        };
        let before = trigger();
        apply_migration_section(conn, MIGRATION);
        assert_eq!(trigger(), before);
        let row = read(conn, "open");
        assert_eq!(
            row["stop"],
            json!({"cursor":{"index":2},"position":{"node":1}})
        );
        assert!(row["carrier"].is_null());
        assert_eq!(
            row["graph"]["steps"][1]["Breakpoint"]["name"],
            "after-build#2"
        );
        assert_eq!(row["graph"]["steps"][2]["Breakpoint"]["extra"], 5);
    }

    fn no_writes_to_history_side_runs_or_canonical_captures(conn: &Connection) {
        seed(conn, "canonical", "start", json!([worker("build", false)]));
        for id in ["side", "replaced"] {
            seed(conn, id, "build", json!([worker("build", true)]));
        }
        conn.execute_batch(
            r#"UPDATE runs SET is_primary=0 WHERE run_id='side';
            UPDATE runs SET replaced_at=2 WHERE run_id='replaced';
            INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled)
            VALUES('old','replaced','saved','[{"node":1,"interactive":true}]');"#,
        )
        .unwrap();
        let changes = conn.total_changes();
        apply_migration_section(conn, MIGRATION);
        assert_eq!(changes, conn.total_changes());
    }
}
