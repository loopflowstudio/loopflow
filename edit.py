from pathlib import Path
import re,subprocess
for name in subprocess.check_output(['rg','-l',r'\bis_settled\b|\bsettle_task_pr\b','rust']).decode().splitlines()+['rust/loopflow-execution/src/ops/workspace.rs']:
 p=Path(name)
 s=p.read_text()
 s=re.sub(r'\n    pub (?:async )?fn (?:is_settled|settle_task_pr)\(.*?\n    }\n','\n',s,flags=re.S)
 s=s.replace('    } else if pr.is_settled() {\n        store.settle_task_pr(&pr).await.map_err(task_error)?;\n','')
 s=s.replace('.settle_task_pr(','.update_task_pr(')
 s=s.replace('.filter(|active| !active.is_settled())','.filter(TaskPr::is_active)')
 s=re.sub(r'(super::)?TaskPr::is_settled','|pr| !pr.is_active()',s)
 for v in ['pr','recorded','prs[0]']:
  s=s.replace('!'+v+'.is_settled()',v+'.is_active()')
 for v in ['pr','previous','parent','store.task_pr(&first.id).unwrap().unwrap()']:
  s=s.replace(v+'.is_settled()','!'+v+'.is_active()')
 s=s.replace('!pr.settled','pr.active').replace('current.settled','!current.active')
 if name.endswith('/sqlite/workspaces.rs'):
  s=s.replace('pub settled: bool','pub active: bool').replace('settled: row.get(6)','active: row.get(6)').replace('merge_commit IS NOT NULL OR abandoned_at IS NOT NULL\n     FROM','merge_commit IS NULL AND abandoned_at IS NULL\n     FROM').replace('assert!(store.workspace_pr(id).unwrap().unwrap().settled);','assert!(!store.workspace_pr(id).unwrap().unwrap().active);')
  s=s[:s.index('fn settle_task_pr_on(')]+s[s.index('fn settle_task_pr_merged_in('):]
  s=s.replace('validate_task_pr_settlement(settled)?;','''validate_task_pr(settled)?;
        if settled.phase() != PrPhase::Merged {
            return Err(StoreError::InvalidData(
                "Task PR merge transition requires a merged PR".into(),
            ));
        }''').replace('settle_task_pr_on(conn, settled)?;', 'update_task_pr(conn, settled)?;')
  s=s.replace('    )?;\n    let observed_at = merged_at','    ).optional()?.ok_or(StoreError::NotFound)?;\n    let observed_at = merged_at')
  s=s.replace('''let changed = update_task_pr(&tx, pr)?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }''','update_task_pr(&tx, pr)?;')
  s=s.replace('fn update_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<usize>', 'fn update_task_pr(conn: &Connection, pr: &TaskPr) -> StoreResult<()>')
  s=s.replace('let publication_changed = conn','let (already_merged, publication_changed) = conn').replace('"SELECT historical=0 AND (','"SELECT merge_commit IS NOT NULL, historical=0 AND (').replace(') FROM pull_requests WHERE id=?1",',') FROM pull_requests WHERE id=?1 AND task_id IS NOT NULL",')
  s=s.replace('''|row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    let changed = conn.execute(''','''|row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    // GitHub can reopen a closed PR. Only a merge is final.
    if already_merged {
        let current = task_pr_on(conn, &pr.id)?.ok_or(StoreError::NotFound)?;
        if same_task_pr(&current, pr) {
            return Ok(());
        }
        return Err(StoreError::InvalidData(format!("Task PR {} is already merged", pr.id)));
    }
    let changed = conn.execute(''')
  s=s.replace('if changed != 0 && publication_changed {','if changed == 0 {\n        return Err(StoreError::NotFound);\n    }\n    if publication_changed {').replace('Ok(changed)\n}\n\n/// Serialize','Ok(())\n}\n\n/// Serialize')
  a=s.index('        let mut closed =',s.index('fn abandoned_pr_can'))
  b=s.index('        let (number, _, detail)',a)
  s=s[:a]+'''        let open = store.active_task_pr(&task.id).unwrap().unwrap();
        let mut closed = open.clone();
        closed.abandoned_at = Some(now);
        store.update_task_pr(&closed).unwrap();
        store.update_task_pr(&open).expect("reopen");
        assert_eq!(store.task_pr(&open.id).unwrap().unwrap().phase(), PrPhase::Open);
        store.update_task_pr(&closed).unwrap();

        let mut merged = open.clone();
        merged.merge_commit = Some("abc".into());
        store.update_task_pr(&merged).unwrap();
        store.update_task_pr(&merged).expect("repeat merge");
        let mut different_commit = merged.clone();
        different_commit.merge_commit = Some("def".into());
        let mut different_publication = merged.clone();
        different_publication.publication.as_mut().unwrap().github.as_mut().unwrap().number += 1;
        for rejected in [open, closed, different_commit, different_publication] {
            assert!(matches!(
                store.update_task_pr(&rejected),
                Err(StoreError::InvalidData(_))
            ));
        }

        let saved = store.task_pr(&merged.id).unwrap().unwrap();
        assert!(same_task_pr(&saved, &merged));
        assert_eq!(saved.abandoned_at, None);
        store.settle_task_pr_merged(&merged, Some(now)).unwrap();
        store
            .settle_task_pr_merged(&merged, Some(now))
            .expect("repeat merge evidence");
'''+s[b:]
  a=s.index('    #[test]\n    fn late_merge_time')
  s=s[:a]+'''    #[test]
    fn merge_evidence_requires_an_existing_pr_and_a_merge_commit() {
        let (_dir, store, task, placement) = crate::test_fixture::task();
        store.seed_unplaced_task(&task);
        let row = place(&store, &task, &placement, task.worktree().unwrap());
        let now = OffsetDateTime::now_utc();
        store.reserve_workspace_pr(&row.id, now).unwrap();
        store.attach_workspace_pr(&row.id, &github(), false, now).unwrap();
        let mut pr = store.active_task_pr(&task.id).unwrap().unwrap();
        for abandoned_at in [None, Some(now)] {
            pr.abandoned_at = abandoned_at;
            assert!(matches!(
                store.settle_task_pr_merged(&pr, Some(now)),
                Err(StoreError::InvalidData(_))
            ));
        }
        pr.id = TaskPrId::new();
        pr.abandoned_at = None;
        pr.merge_commit = Some("abc".into());
        assert!(matches!(
            store.settle_task_pr_merged(&pr, Some(now)),
            Err(StoreError::NotFound)
        ));
    }

'''+s[a:]
 p.write_text(s)
