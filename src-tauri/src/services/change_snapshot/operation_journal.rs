//! Reserve before invoking the native writer. Losing the in-memory reply
//! never authorizes another mutation. After a restart the caller must
//! re-read the target; the journal carries no request, token or file contents.
use super::{as_user, private_image::Cipher, receipts::OperationReceipt, storage};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

#[path = "assignment_inbox.rs"]
pub(super) mod inbox;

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
        // A different assignment can briefly hold the journal writer while
        // persisting its own receipt. Only wait for the lock, before any SQL.
        let dir = storage::directory();
        let mut queued = false;
        let lease = loop {
            match storage::lease(&dir) {
                Err(AppError::Io { source, .. })
                    if pending.is_some_and(|r| r.assignment.is_some())
                        && storage::lease_busy(&source) =>
                {
                    // Do not admit a delayed mutation. Wait only to durably
                    // record its refusal, without holding the journal writer.
                    queued = true;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                result => break result?,
            }
        };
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
                let refused;
                let pending = if queued {
                    use super::receipts::ItemState;
                    let mut receipt = pending
                        .cloned()
                        .ok_or_else(|| super::error("snapshot_receipt_missing"))?;
                    receipt.state = ItemState::Failed;
                    receipt.failed_count = receipt.submitted_count;
                    receipt.pending_verification_count = 0;
                    for item in &mut receipt.items {
                        item.state = ItemState::Failed;
                    }
                    refused = receipt;
                    Some(&refused)
                } else {
                    pending
                };
                let state = match pending {
                    None => "pending".to_owned(),
                    Some(receipt) => seal(&cipher, &binding, receipt)?,
                };
                db.execute(
                    "INSERT INTO write_operations(operation,binding,state) VALUES(?,?,?)",
                    params![operation.as_slice(), binding, state],
                )?;
                if pending.is_some_and(|r| r.assignment.is_some()) {
                    inbox::enqueue(&db, &cipher, id, &binding)?;
                }
                if queued {
                    Admission::Reconcile
                } else {
                    Admission::Accepted
                }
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
        let prior: String = db.query_row(
            "SELECT state FROM write_operations WHERE operation=? AND binding=?",
            params![
                Sha256::digest(receipt.operation_id.as_bytes()).as_slice(),
                binding
            ],
            |row| row.get(0),
        )?;
        let observed = decode(&cipher, &receipt.operation_id, &binding, &prior)?;
        if observed == *receipt {
            db.execute_batch("COMMIT")?;
            return Ok(());
        }
        if observed.state != super::receipts::ItemState::PendingVerification
            || observed.assignment != receipt.assignment
        {
            return Err(super::error("snapshot_receipt_invalid"));
        }
        let encoded = seal(&cipher, &binding, receipt)?;
        let changed = db.execute(
            "UPDATE write_operations SET state=? WHERE operation=? AND binding=? AND state=?",
            params![
                encoded,
                Sha256::digest(receipt.operation_id.as_bytes()).as_slice(),
                binding,
                prior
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
        decode(&Cipher::load(&db)?, id, &binding, &encoded).map(Some)
    })
}

fn decode(
    cipher: &Cipher,
    id: &str,
    binding: &[u8],
    encoded: &str,
) -> Result<OperationReceipt, AppError> {
    let mut value = cipher.open_domain(&scope(id, binding), encoded)?;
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
    Ok(receipt)
}

/// Persist only the proof and change mask in the history transaction. A crash
/// before the final result is written still requires fresh live verification.
pub(super) fn publish_assignment(
    db: &rusqlite::Connection,
    cipher: &Cipher,
    id: &str,
    changes: &[bool],
    snapshot: &str,
) -> Result<(), AppError> {
    let key = Sha256::digest(id.as_bytes());
    let (binding, encoded): (Vec<u8>, String) = db.query_row(
        "SELECT binding,state FROM write_operations WHERE operation=?",
        [key.as_slice()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut pending = decode(cipher, id, &binding, &encoded)?;
    let invalid = || super::error("snapshot_receipt_invalid");
    if pending.pending_verification_count != changes.len()
        || changes.len() != pending.items.len()
        || !changes.contains(&true)
        || pending.snapshot_id.is_some()
    {
        return Err(invalid());
    }
    let proof = pending.assignment.as_mut().ok_or_else(invalid)?;
    proof.mark_published(snapshot)?;
    for (item, changed) in pending.items.iter_mut().zip(changes) {
        item.committed = *changed;
    }
    let sealed = seal(cipher, &binding, &pending)?;
    if db.execute(
        "UPDATE write_operations SET state=? WHERE operation=? AND binding=? AND state=?",
        params![sealed, key.as_slice(), binding, encoded],
    )? != 1
    {
        return Err(invalid());
    }
    Ok(())
}

fn config_row(
    db: &rusqlite::Connection,
    cipher: &Cipher,
    id: &str,
) -> Result<(Vec<u8>, String, OperationReceipt), AppError> {
    let (binding, encoded): (Vec<u8>, String) = db.query_row(
        "SELECT binding,state FROM write_operations WHERE operation=?",
        [Sha256::digest(id.as_bytes()).as_slice()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let receipt = decode(cipher, id, &binding, &encoded)?;
    if receipt.assignment.is_some()
        || receipt.submitted_count != 1
        || receipt.items.len() != 1
        || !matches!(
            receipt.target_id.as_str(),
            "mcp.upsert" | "mcp.delete" | "prompt.upsert" | "prompt.delete" | "prompt.enable"
        )
    {
        return Err(super::error("snapshot_receipt_invalid"));
    }
    Ok((binding, encoded, receipt))
}

pub(super) fn check_config(
    db: &rusqlite::Connection,
    cipher: &Cipher,
    id: &str,
    snapshot: &str,
) -> Result<(), AppError> {
    use super::receipts::ItemState::Confirmed;
    let (_, _, receipt) = config_row(db, cipher, id)?;
    if receipt.state != Confirmed
        || receipt.items[0].state != Confirmed
        || !receipt.items[0].committed
        || receipt.items[0].snapshot_id != receipt.snapshot_id
        || receipt
            .snapshot_id
            .as_deref()
            .is_some_and(|saved| saved != snapshot)
    {
        return Err(super::error("snapshot_receipt_invalid"));
    }
    Ok(())
}

pub(super) fn finish_config(
    db: &rusqlite::Connection,
    cipher: &Cipher,
    id: &str,
    state: super::receipts::ItemState,
    snapshot: Option<&str>,
) -> Result<(), AppError> {
    use super::receipts::ItemState::{Confirmed, Conflict, Failed, PendingVerification};
    if !matches!(state, Confirmed | Conflict | Failed) || (state != Confirmed && snapshot.is_some())
    {
        return Err(super::error("snapshot_receipt_invalid"));
    }
    let (binding, encoded, mut receipt) = config_row(db, cipher, id)?;
    if receipt.state != PendingVerification
        || receipt.pending_verification_count != 1
        || receipt.items[0].state != PendingVerification
        || receipt.items[0].committed
    {
        return Err(super::error("snapshot_receipt_invalid"));
    }
    receipt.state = state;
    receipt.failed_count = usize::from(state == Failed);
    receipt.conflict_count = usize::from(state == Conflict);
    receipt.confirmed_net_changed_count = usize::from(state == Confirmed);
    receipt.pending_verification_count = 0;
    receipt.snapshot_id = snapshot.map(str::to_owned);
    receipt.items[0].state = state;
    receipt.items[0].committed = state == Confirmed;
    receipt.items[0]
        .snapshot_id
        .clone_from(&receipt.snapshot_id);
    let next = seal(cipher, &binding, &receipt)?;
    if db.execute(
        "UPDATE write_operations SET state=? WHERE operation=? AND binding=? AND state=?",
        params![
            next,
            Sha256::digest(id.as_bytes()).as_slice(),
            binding,
            encoded
        ],
    )? != 1
    {
        return Err(super::error("snapshot_receipt_invalid"));
    }
    Ok(())
}

/// Called after all preview checks, under the same assignment lease as the
/// reservation. A lost response here may leave an unknown, never a false
/// "not started". Do not change the in-memory proof until the commit succeeds.
pub(crate) fn begin_assignment(
    id: &str,
    proof: &mut crate::services::batch_toggle::recorded::Proof,
) -> Result<(), AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        let cipher = Cipher::load(&db)?;
        let key = Sha256::digest(id.as_bytes());
        let (binding, encoded): (Vec<u8>, String) = db.query_row(
            "SELECT binding,state FROM write_operations WHERE operation=?",
            [key.as_slice()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut pending = decode(&cipher, id, &binding, &encoded)?;
        let invalid = || super::error("snapshot_receipt_invalid");
        if !proof.unstarted
            || pending.assignment.as_ref() != Some(proof)
            || pending.pending_verification_count != pending.submitted_count
            || pending.items.iter().any(|item| item.committed)
        {
            return Err(invalid());
        }
        pending.assignment.as_mut().ok_or_else(invalid)?.unstarted = false;
        let sealed = seal(&cipher, &binding, &pending)?;
        if db.execute(
            "UPDATE write_operations SET state=? WHERE operation=? AND binding=? AND state=?",
            params![sealed, key.as_slice(), binding, encoded],
        )? != 1
        {
            return Err(invalid());
        }
        db.execute_batch("COMMIT")?;
        proof.unstarted = false;
        Ok(())
    })
}
