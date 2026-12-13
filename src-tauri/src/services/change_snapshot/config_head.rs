//! A config write can touch both the business database and user files. The
//! durable boundary is the recovery checkpoint, before the first mutation.
//! Earlier reservations alone cannot authorize a mutation on restart.
use super::{as_user, error, operation_journal, private_image::Cipher, storage, AppError};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Head {
    snapshot: String,
    operation: Option<String>,
    staged: bool,
}

pub(super) struct Baseline {
    slot: [u8; 32],
    pub(super) previous: Option<String>,
}

pub(super) struct Checkpoint {
    slot: [u8; 32],
    previous: Option<String>,
    evidence: serde_json::Value,
    operation: Option<String>,
}

fn invalid() -> AppError {
    error("snapshot_receipt_invalid")
}

fn scope(slot: &[u8]) -> String {
    format!("config-head/v1/{:x}", Sha256::digest(slot))
}

fn read(db: &Connection, cipher: &Cipher, slot: &[u8]) -> Result<Option<Head>, AppError> {
    let encoded: Option<String> = db
        .query_row(
            "SELECT state FROM config_heads WHERE slot=?",
            [slot],
            |row| row.get(0),
        )
        .optional()?;
    encoded
        .map(|raw| {
            serde_json::from_value(cipher.open_domain(&scope(slot), &raw)?).map_err(|_| invalid())
        })
        .transpose()
}

fn current(db: &Connection, cipher: &Cipher, slot: &[u8]) -> Result<Option<String>, AppError> {
    let Some(head) = read(db, cipher, slot)? else {
        return Ok(None);
    };
    if head.staged {
        return Err(AppError::Conflict(
            "上次更改尚未核对，请先检查变更历史。".into(),
        ));
    }
    if let Some(id) = head.operation {
        operation_journal::check_config(db, cipher, &id, &head.snapshot)?;
    }
    Ok(Some(head.snapshot))
}

fn save(db: &Connection, cipher: &Cipher, slot: &[u8], head: Head) -> Result<(), AppError> {
    let value = serde_json::to_value(head).map_err(|_| invalid())?;
    let sealed = cipher.domain(&scope(slot), &value, true)?;
    db.execute(
        "INSERT INTO config_heads(slot,state) VALUES(?,?) ON CONFLICT(slot) DO UPDATE SET state=excluded.state",
        params![slot, sealed],
    )?;
    Ok(())
}

fn slot(database: &str, domain: &str, key: &str) -> Result<[u8; 32], AppError> {
    let input =
        serde_json::to_vec(&("config-slot/v1", database, domain, key)).map_err(|_| invalid())?;
    Ok(Sha256::digest(input).into())
}

fn with_heads<T: Default>(
    run: impl FnOnce(&Connection, &Cipher) -> Result<T, AppError>,
) -> Result<T, AppError> {
    as_user(|| {
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(T::default());
        };
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='config_heads')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(T::default());
        }
        run(&db, &Cipher::load(&db)?)
    })
}

// Read a complete target with one local history connection. Only an
// authenticated unresolved head can be skipped individually. Store errors
// fail the entire projection before any file is opened for writing.
pub(crate) fn pending_mcp_heads<'a>(
    db: &crate::database::Database,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<std::collections::HashSet<&'a str>, AppError> {
    let database = super::business_database_identity(db)?;
    with_heads(|conn, cipher| {
        let mut blocked = std::collections::HashSet::new();
        for id in ids {
            let key = cipher.operation_binding(&slot(&database, "mcp", id)?);
            match current(conn, cipher, &key) {
                Ok(_) => (),
                Err(AppError::Conflict(_)) => {
                    blocked.insert(id);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(blocked)
    })
}

impl Baseline {
    pub(super) fn load(database: &str, domain: &str, key: &str) -> Result<Self, AppError> {
        // A restore or first generation allocation must not hide an unresolved
        // file mutation. The ticket also binds the current DB incarnation.
        let slot = slot(database, domain, key)?;
        let previous =
            with_heads(|db, cipher| current(db, cipher, &cipher.operation_binding(&slot)))?;
        Ok(Self { slot, previous })
    }

    pub(super) fn checkpoint(
        &self,
        operation: Option<&str>,
        evidence: serde_json::Value,
    ) -> Checkpoint {
        Checkpoint {
            slot: self.slot,
            previous: self.previous.clone(),
            evidence,
            operation: operation.map(str::to_owned),
        }
    }
}

impl Checkpoint {
    pub(super) fn recorded(&self) -> bool {
        self.operation.is_some()
    }

    fn head(&self, snapshot: &str, staged: bool) -> Head {
        Head {
            snapshot: snapshot.to_owned(),
            operation: self.operation.clone(),
            staged,
        }
    }

    pub(super) fn stage(
        &self,
        db: &Connection,
        cipher: &Cipher,
        snapshot: &str,
    ) -> Result<(), AppError> {
        let slot = cipher.operation_binding(&self.slot);
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS config_heads(slot BLOB PRIMARY KEY, state TEXT NOT NULL)",
        )?;
        if current(db, cipher, &slot)? != self.previous {
            return Err(AppError::Conflict("预览已失效，请刷新后重试。".into()));
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS config_reviews(
                snapshot TEXT PRIMARY KEY REFERENCES history(id) ON DELETE CASCADE,
                slot BLOB NOT NULL UNIQUE, evidence TEXT NOT NULL)",
        )?;
        let sealed = cipher.domain(&review_scope(snapshot, &slot), &self.evidence, true)?;
        db.execute(
            "INSERT INTO config_reviews(snapshot,slot,evidence) VALUES(?,?,?)",
            params![snapshot, slot, sealed],
        )?;
        save(db, cipher, &slot, self.head(snapshot, true))
    }

    pub(super) fn finish(
        &self,
        db: &Connection,
        cipher: &Cipher,
        snapshot: &str,
        published: Option<bool>,
    ) -> Result<(), AppError> {
        let slot = cipher.operation_binding(&self.slot);
        if read(db, cipher, &slot)? != Some(self.head(snapshot, true)) {
            return Err(invalid());
        }
        let mut head = self.head(snapshot, false);
        match published {
            Some(can_undo) => {
                if let Some(id) = &self.operation {
                    operation_journal::finish_config(
                        db,
                        cipher,
                        id,
                        super::receipts::ItemState::Confirmed,
                        can_undo.then_some(snapshot),
                    )?;
                }
            }
            None => head.operation = None,
        }
        clear_review(db, snapshot, &slot)?;
        save(db, cipher, &slot, head)
    }
}

fn review_scope(snapshot: &str, slot: &[u8]) -> String {
    format!("config-review/v1/{snapshot}/{:x}", Sha256::digest(slot))
}

pub(super) fn review_predicate(db: &Connection) -> Result<&'static str, AppError> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='config_reviews')",
        [],
        |r| r.get(0),
    )?;
    Ok(if exists {
        "EXISTS(SELECT 1 FROM config_reviews r WHERE r.snapshot=history.id)"
    } else {
        "0"
    })
}

pub(super) fn requires_review(db: &Connection, snapshot: &str) -> Result<bool, AppError> {
    let query = format!("SELECT {} FROM history WHERE id=?", review_predicate(db)?);
    Ok(db.query_row(&query, [snapshot], |r| r.get(0))?)
}

fn clear_review(db: &Connection, snapshot: &str, slot: &[u8]) -> Result<(), AppError> {
    if db.execute(
        "DELETE FROM config_reviews WHERE snapshot=? AND slot=?",
        params![snapshot, slot],
    )? != 1
    {
        return Err(invalid());
    }
    Ok(())
}

// Only promoted orphan records are reviewable. A live writer keeps its
// published=2 checkpoint private while holding the exclusive history lease.
pub(super) fn review_data(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
) -> Result<serde_json::Value, AppError> {
    let (slot, encoded): (Vec<u8>, String) = db.query_row(
        "SELECT r.slot,r.evidence FROM config_reviews r JOIN history h ON r.snapshot=h.id
         WHERE r.snapshot=? AND h.published=1 AND h.undone IS NULL",
        [snapshot],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let head = read(db, cipher, &slot)?.ok_or_else(invalid)?;
    if !head.staged || head.snapshot != snapshot {
        return Err(invalid());
    }
    cipher.open_domain(&review_scope(snapshot, &slot), &encoded)
}

pub(super) fn keep(db: &Connection, cipher: &Cipher, snapshot: &str) -> Result<(), AppError> {
    let slot: Vec<u8> = db.query_row(
        "SELECT slot FROM config_reviews WHERE snapshot=?",
        [snapshot],
        |r| r.get(0),
    )?;
    let mut head = read(db, cipher, &slot)?.ok_or_else(invalid)?;
    if !head.staged || head.snapshot != snapshot {
        return Err(invalid());
    }
    head.staged = false;
    head.operation = None;
    clear_review(db, snapshot, &slot)?;
    // Preserve the original indeterminate receipt. This decision cannot
    // authorize an undo or convert a missing result into a successful write.
    if db.execute(
        "UPDATE history SET title=?,domain=? WHERE id=? AND published=1 AND undone IS NULL",
        params![
            "操作中断，结果未知。已保留核对时的配置。",
            cipher.domain(snapshot, &serde_json::Value::Null, false)?,
            snapshot
        ],
    )? != 1
    {
        return Err(invalid());
    }
    save(db, cipher, &slot, head)
}
