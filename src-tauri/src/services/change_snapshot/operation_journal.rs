//! Reserve before invoking the native writer. Losing the in-memory reply
//! never authorizes another mutation. After a restart the caller must
//! re-read the target; the journal carries no request, token or file contents.
use super::{as_user, private_image::Cipher, receipts::OperationReceipt, storage};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

pub(super) enum Admission {
    Accepted,
    Conflict,
    Reconcile,
}

pub(super) fn reserve(id: &str, digest: &[u8; 32]) -> Result<Admission, AppError> {
    reserve_with_record(id, digest, None)
}

pub(super) fn reserve_with_record(
    id: &str,
    digest: &[u8; 32],
    pending: Option<&OperationReceipt>,
) -> Result<Admission, AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        let cipher = Cipher::create_or_load(&db)?;
        let operation = Sha256::digest(id.as_bytes());
        let binding = cipher.operation_binding(digest);
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS write_operations(
            operation BLOB PRIMARY KEY, binding BLOB NOT NULL, state TEXT NOT NULL
        )",
        )?;
        let prior: Option<Vec<u8>> = db
            .query_row(
                "SELECT binding FROM write_operations WHERE operation=?",
                [operation.as_slice()],
                |row| row.get(0),
            )
            .optional()?;
        let decision = match prior {
            Some(existing) if existing == binding => Admission::Reconcile,
            Some(_) => Admission::Conflict,
            None => {
                let state = match pending {
                    None => "pending".to_owned(),
                    Some(receipt) => seal(&cipher, &binding, receipt)?,
                };
                db.execute(
                    "INSERT INTO write_operations(operation,binding,state) VALUES(?,?,?)",
                    params![operation.as_slice(), binding, state],
                )?;
                Admission::Accepted
            }
        };
        db.execute_batch("COMMIT")?;
        Ok(decision)
    })
}

pub(super) fn complete(id: &str, digest: &[u8; 32]) -> Result<(), AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        let cipher = Cipher::load(&db)?;
        let changed=db.execute("UPDATE write_operations SET state='observed' WHERE operation=? AND binding=? AND state='pending'",
            params![Sha256::digest(id.as_bytes()).as_slice(),cipher.operation_binding(digest)])?;
        if changed != 1 {
            return Err(super::error("snapshot_receipt_missing"));
        }
        db.execute_batch("COMMIT")?;
        Ok(())
    })
}

// Keep legacy markers readable. New operations reserve a typed, encrypted
// pending result in the same transaction as their input binding. A process
// loss at any later point leaves a result that cannot authorize another write.
fn scope(id: &str, binding: &[u8]) -> String {
    format!("operation/{id}/{:x}", Sha256::digest(binding))
}

fn seal(cipher: &Cipher, binding: &[u8], receipt: &OperationReceipt) -> Result<String, AppError> {
    let mut value =
        serde_json::to_value(receipt).map_err(|_| super::error("snapshot_receipt_invalid"))?;
    if let Some(proof) = &receipt.assignment {
        value["assignmentProof"] =
            serde_json::to_value(proof).map_err(|_| super::error("snapshot_receipt_invalid"))?;
    }
    cipher.domain(&scope(&receipt.operation_id, binding), &value, true)
}

pub(super) fn persist(receipt: &OperationReceipt, digest: &[u8; 32]) -> Result<(), AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        let cipher = Cipher::load(&db)?;
        let binding = cipher.operation_binding(digest);
        let encoded = seal(&cipher, &binding, receipt)?;
        let changed = db.execute(
            "UPDATE write_operations SET state=? WHERE operation=? AND binding=?",
            params![
                encoded,
                Sha256::digest(receipt.operation_id.as_bytes()).as_slice(),
                binding
            ],
        )?;
        if changed != 1 {
            return Err(super::error("snapshot_receipt_missing"));
        }
        db.execute_batch("COMMIT")?;
        Ok(())
    })
}

pub(super) fn lookup(id: &str) -> Result<Option<OperationReceipt>, AppError> {
    as_user(|| {
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(None);
        };
        let exists:bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='write_operations')",
            [], |row| row.get(0)
        )?;
        if !exists {
            return Ok(None);
        }
        let row: Option<(Vec<u8>, String)> = db
            .query_row(
                "SELECT binding,state FROM write_operations WHERE operation=?",
                [Sha256::digest(id.as_bytes()).as_slice()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((binding, encoded)) = row else {
            return Ok(None);
        };
        if matches!(encoded.as_str(), "observed" | "pending") {
            return Err(super::error("snapshot_receipt_legacy"));
        }
        let mut value = Cipher::load(&db)?.open_domain(&scope(id, &binding), &encoded)?;
        let proof = value
            .as_object_mut()
            .and_then(|fields| fields.remove("assignmentProof"))
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| super::error("snapshot_receipt_invalid"))?;
        let mut receipt: OperationReceipt =
            serde_json::from_value(value).map_err(|_| super::error("snapshot_receipt_invalid"))?;
        receipt.assignment = proof;
        if receipt.operation_id != id {
            return Err(super::error("snapshot_receipt_invalid"));
        }
        Ok(Some(receipt))
    })
}
