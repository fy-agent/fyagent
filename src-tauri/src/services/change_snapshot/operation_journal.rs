//! Reserve before invoking the native writer. Losing the in-memory reply
//! never authorizes another mutation. After a restart the caller must
//! re-read the target; the journal carries no request, token or file contents.
use super::{as_user, private_image::Cipher, storage};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

pub(super) enum Admission {
    Accepted,
    Conflict,
    Reconcile,
}

pub(super) fn reserve(id: &str, digest: &[u8; 32]) -> Result<Admission, AppError> {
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
                db.execute(
                    "INSERT INTO write_operations(operation,binding,state) VALUES(?,?,'pending')",
                    params![operation.as_slice(), binding],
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
