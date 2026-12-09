//! Recover abandoned entries only after acquiring the previous writer's OS lease.
//!
//! `history.published` records the durable state of a snapshot:
//! 0 is a private captured preimage; 2 is an undo-ready stage written before mutation.
//! 1 is a published timeline entry (`undone` records completed reversals).
//! -1 retains private evidence after incomplete compensation; -3 exposes an
//! interrupted legacy stage whose preimage alone cannot authorize automatic undo.
use super::*;
use rusqlite::Connection;

pub(super) fn has_staged(db: &Connection) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM history WHERE published IN (0,2))",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn trim_history(db: &Connection) -> Result<(), AppError> {
    db.execute(
        "DELETE FROM history WHERE published IN (1,-3) AND seq NOT IN
        (SELECT seq FROM history WHERE published IN (1,-3) ORDER BY seq DESC LIMIT 30)",
        [],
    )?;
    Ok(())
}

pub(super) fn recover_orphans(db: &Connection) -> Result<(), AppError> {
    if !has_staged(db)? {
        return Ok(());
    }
    let mut stmt = db.prepare("SELECT id,domain FROM history WHERE published=0")?;
    let stages: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    for (id, document) in stages {
        let mut domain: Value =
            serde_json::from_str(&document).map_err(|_| error("snapshot_invalid_domain"))?;
        let mut files = db.prepare("SELECT path,preimage FROM files WHERE id=?")?;
        let mut rows = files.query([&id])?;
        let mut paths = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let before = Zeroizing::new(row.get::<_, Option<Vec<u8>>>(1)?);
            // Legacy stages lack writer checkpoints. Compare against the
            // captured baseline so that every changed resource needs confirmation.
            db.execute(
                "UPDATE files SET posthash=? WHERE id=? AND path=?",
                params![digest(before.as_deref()), id, path],
            )?;
            paths.push(config::display_user_path(Path::new(&path)));
        }
        drop(rows);
        drop(files);
        if domain.is_null() && paths.is_empty() {
            db.execute("DELETE FROM history WHERE id=?", [&id])?;
            continue;
        }
        let kind = domain.get("kind").and_then(Value::as_str);
        let recoverable = match kind {
            Some("mcpAssignment") => {
                domain["assignment"]["after"] = domain["assignment"]["before"].clone();
                paths.push(config::display_user_path(
                    &config::get_app_config_dir().join("fyagent.db"),
                ));
                true
            }
            None if domain.is_null() => true,
            _ => false,
        };
        let published = if recoverable { 2 } else { -3 };
        db.execute(
            "UPDATE history SET domain=?,paths=?,published=?,title=CASE WHEN ?=-3
            THEN '操作中断，已保留恢复资料：' || title ELSE title END WHERE id=?",
            params![
                domain.to_string(),
                serde_json::json!(paths).to_string(),
                published,
                published,
                id
            ],
        )?;
    }
    db.execute(
        "UPDATE history SET published=1,title='恢复中断操作：' || title WHERE published=2",
        [],
    )?;
    trim_history(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::parallel]
    fn successful_commit_lists_only_its_actual_paths() {
        let (_temp, root, ledger) = super::super::tests::fixture();
        let mut draft =
            SnapshotDraft::capture_at(ledger, "provider", "保存模型", vec![], vec![]).unwrap();
        let db = root.join("fyagent.db");
        let settings = root.join("settings.json");
        let domain = serde_json::json!({"kind":"provider"});
        draft
            .stage_recovery_with_paths(&domain, &[db.clone(), settings])
            .unwrap();
        let id = draft.staged_id();
        draft.add_affected_paths(std::slice::from_ref(&db));
        let entry = draft.commit(domain).unwrap().unwrap();
        assert_eq!(entry.snapshot_id, id);
        assert_eq!(entry.affected_paths, vec![config::display_user_path(&db)]);
    }

    #[test]
    #[serial_test::parallel]
    fn legacy_mcp_stage_recovers_against_baseline_after_an_uncheckpointed_write() {
        let (_temp, root, ledger) = super::super::tests::fixture();
        let path = root.join("servers.json");
        std::fs::write(&path, b"original").unwrap();
        let mut draft = SnapshotDraft::capture_at(
            ledger.clone(),
            "mcp_batch_assign",
            "分配 MCP",
            vec!["codex".into()],
            vec![path.clone()],
        )
        .unwrap();
        draft
            .stage_domain(&serde_json::json!({"kind":"mcpAssignment","assignment":{
                "target":"codex","before":{"a":false,"b":false},"after":{"a":true,"b":true}
            }}))
            .unwrap();
        let id = draft.info.snapshot_id.clone();
        std::fs::write(&path, b"first server only").unwrap();
        draft.preserve_staged();
        drop(draft);

        let next = SnapshotDraft::capture_at(ledger.clone(), "other", "另一笔保存", vec![], vec![])
            .unwrap();
        drop(next);
        let entry = list_at(&ledger, None).unwrap().pop().unwrap();
        assert_eq!(entry.snapshot_id, id);
        assert!(entry.can_undo);
        assert!(entry
            .affected_paths
            .contains(&config::display_user_path(&path)));
        let db = storage::reader(&ledger).unwrap().unwrap();
        let (preimage, hash, domain): (Vec<u8>, String, String) = db
            .query_row(
                "SELECT preimage,posthash,domain FROM files JOIN history USING(id) WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(preimage, b"original");
        assert_eq!(Some(hash), digest(Some(b"original")));
        let domain: Value = serde_json::from_str(&domain).unwrap();
        assert_eq!(
            domain["assignment"]["before"],
            domain["assignment"]["after"]
        );
        assert_eq!(std::fs::read(path).unwrap(), b"first server only");
    }
}
