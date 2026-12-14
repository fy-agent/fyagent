//! The index is encrypted and authenticated separately from the receipt.
//! Removing an acknowledged entry never removes the write-once reservation.
use super::{as_user, storage, AppError, Cipher};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

fn invalid() -> AppError {
    super::super::error("snapshot_receipt_invalid")
}

fn scope(key: &[u8], binding: &[u8]) -> String {
    format!(
        "assignment-index/{:x}/{:x}",
        Sha256::digest(key),
        Sha256::digest(binding)
    )
}

pub(super) fn enqueue(
    db: &Connection,
    cipher: &Cipher,
    id: &str,
    binding: &[u8],
) -> Result<(), AppError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS assignment_inbox(
       operation BLOB PRIMARY KEY REFERENCES write_operations(operation) ON DELETE CASCADE,
       reference TEXT NOT NULL)",
    )?;
    let key = Sha256::digest(id.as_bytes());
    let sealed = cipher.domain(&scope(&key, binding), &serde_json::json!(id), true)?;
    db.execute(
        "INSERT INTO assignment_inbox(operation,reference) VALUES(?,?)",
        params![key.as_slice(), sealed],
    )?;
    Ok(())
}

pub(crate) fn pending_ids() -> Result<Vec<String>, AppError> {
    as_user(|| {
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(vec![]);
        };
        let present:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='assignment_inbox')",[],|r|r.get(0))?;
        if !present {
            return Ok(vec![]);
        };
        let cipher = Cipher::load(&db)?;
        let mut stmt=db.prepare("SELECT i.operation,o.binding,i.reference FROM assignment_inbox i JOIN write_operations o USING(operation) ORDER BY i.rowid")?;
        let mut rows = stmt.query([])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let key: Vec<u8> = row.get(0)?;
            let binding: Vec<u8> = row.get(1)?;
            let encoded: String = row.get(2)?;
            let reference = cipher.open_domain(&scope(&key, &binding), &encoded)?;
            let id = reference.as_str().ok_or_else(invalid)?;
            if Sha256::digest(id.as_bytes()).as_slice() != key.as_slice() {
                return Err(invalid());
            }
            ids.push(id.to_owned());
        }
        Ok(ids)
    })
}

pub(crate) fn acknowledge(id: &str) -> Result<(), AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        db.execute(
            "DELETE FROM assignment_inbox WHERE operation=?",
            [Sha256::digest(id.as_bytes()).as_slice()],
        )?;
        db.execute_batch("COMMIT")?;
        Ok(())
    })
}
