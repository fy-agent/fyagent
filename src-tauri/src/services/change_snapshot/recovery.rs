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
        "SELECT EXISTS(SELECT 1 FROM history WHERE published IN (0,2,-4)
          OR (published IN (1,-3) AND CASE WHEN json_valid(domain) THEN COALESCE(json_extract(domain,'$.snapshotVersion'),0)<>2 ELSE 1 END))",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn trim_history(db: &Connection) -> Result<(), AppError> {
    db.execute(
        "DELETE FROM history WHERE published IN (1,-3)
         AND id NOT IN (SELECT value FROM json_each(?1))
         AND seq NOT IN (SELECT seq FROM history WHERE published IN (1,-3) ORDER BY seq DESC LIMIT 30)",
         [config_head::review_ids(db)?],
    )?;
    Ok(())
}

pub(super) fn recover_orphans(db: &Connection) -> Result<(), AppError> {
    if !has_staged(db)? {
        return Ok(());
    }
    // V1 was raw, unauthenticated data. Quarantine before any recovery.
    // Keep these rows outside ordinary retention until explicitly inspected.
    db.execute("UPDATE history SET published=-4 WHERE published IN (0,1,2,-3)
        AND CASE WHEN json_valid(domain) THEN COALESCE(json_extract(domain,'$.snapshotVersion'),0)<>2 ELSE 1 END",[])?;
    legacy_inspection::inspect_batch(db)?;
    // These five writers cannot mutate before the checkpoint moves the
    // capture to state 2. A crash during validation owns no user bytes.
    db.execute(
        "DELETE FROM history WHERE published=0 AND action IN
         ('mcp.upsert','mcp.delete','prompt.upsert','prompt.enable','prompt.delete')",
        [],
    )?;
    let mut stmt = db.prepare("SELECT id,domain FROM history WHERE published=0")?;
    let stages: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    for (id, document) in stages {
        if !private_image::available(&document) {
            db.execute("UPDATE history SET published=-3 WHERE id=?", [&id])?;
            continue;
        }
        let cipher = private_image::Cipher::load(db)?;
        let mut domain = cipher.open_domain(&id, &document)?;
        let mut files = db.prepare("SELECT path,preimage FROM files WHERE id=?")?;
        let mut rows = files.query([&id])?;
        let mut paths = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let encoded: Vec<u8> = row.get(1)?;
            let before = cipher.open_file(&id, &path, &encoded)?;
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
                if let Some(database) = domain["database_path"]
                    .as_str()
                    .map(Path::new)
                    .filter(|p| p.is_absolute())
                {
                    paths.push(config::display_user_path(database));
                    domain["assignment"]["after"] = domain["assignment"]["before"].clone();
                    true
                } else {
                    false
                }
            }
            None if domain.is_null() => true,
            _ => false,
        };
        let published = if recoverable { 2 } else { -3 };
        db.execute(
            "UPDATE history SET domain=?,paths=?,published=?,title=CASE WHEN ?=-3
            THEN '操作中断，已保留恢复资料：' || title ELSE title END WHERE id=?",
            params![
                cipher.domain(&id, &domain, true)?,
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
    fn orphan_mcp_stage_without_database_identity_is_evidence_only() {
        let (_temp, _, ledger) = super::super::tests::fixture();
        let mut draft = SnapshotDraft::capture_at(
            ledger.clone(),
            "mcp_batch_assign",
            "分配 MCP",
            vec!["codex".into()],
            vec![],
        )
        .unwrap();
        draft
            .stage_domain(&serde_json::json!({"kind":"mcpAssignment","assignment":{
                "target":"codex","before":{"a":false},"after":{"a":true}
            }}))
            .unwrap();
        let id = draft.staged_id();
        draft.preserve_staged();
        drop(draft);
        let entry = list_at(&ledger, None).unwrap().pop().unwrap();
        assert_eq!(entry.snapshot_id, id);
        assert!(!entry.can_undo);
        assert!(entry.affected_paths.is_empty());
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
        let database = root.join("recorded.db");
        draft
            .stage_domain(
                &serde_json::json!({"kind":"mcpAssignment","database_path":database,"assignment":{
                    "target":"codex","before":{"a":false,"b":false},"after":{"a":true,"b":true}
                }}),
            )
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
            .contains(&config::display_user_path(&database)));
        assert!(entry
            .affected_paths
            .contains(&config::display_user_path(&path)));
        let db = storage::reader(&ledger).unwrap().unwrap();
        let (preimage, hash, domain): (Vec<u8>, String, String) = db
            .query_row(
                "SELECT preimage,posthash,domain FROM files JOIN history USING(id) WHERE id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let cipher = private_image::Cipher::load(&db).unwrap();
        assert_ne!(preimage, b"original");
        assert_eq!(
            cipher
                .open_file(&id, path.to_str().unwrap(), &preimage)
                .unwrap()
                .as_deref(),
            Some(b"original".as_slice())
        );
        assert_eq!(Some(hash), digest(Some(b"original")));
        let domain = cipher.open_domain(&id, &domain).unwrap();
        assert_eq!(
            domain["assignment"]["before"],
            domain["assignment"]["after"]
        );
        assert_eq!(std::fs::read(path).unwrap(), b"first server only");
    }
}
