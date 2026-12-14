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
    let value = serde_json::to_value(&head).map_err(|_| invalid())?;
    let sealed = cipher.domain(&scope(slot), &value, true)?;
    if !has_index(db)? {
        db.execute_batch("ALTER TABLE config_heads ADD COLUMN pending TEXT")?;
    }
    db.execute(
        "INSERT INTO config_heads(slot,state,pending) VALUES(?,?,?)
         ON CONFLICT(slot) DO UPDATE SET state=excluded.state, pending=excluded.pending",
        params![
            slot,
            sealed,
            if head.staged {
                head.snapshot.as_str()
            } else {
                ""
            }
        ],
    )?;
    Ok(())
}

fn slot(database: &str, domain: &str, key: &str) -> Result<[u8; 32], AppError> {
    let input =
        serde_json::to_vec(&("config-slot/v1", database, domain, key)).map_err(|_| invalid())?;
    Ok(Sha256::digest(input).into())
}

pub(super) fn with_heads<T: Default>(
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

// Bind assignment tickets to the same per-server generation as the editor.
// A retained interruption consumes a generation even if no bytes changed.
pub(crate) fn mcp_revisions<'a>(
    database: &str,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<std::collections::BTreeMap<&'a str, String>, AppError> {
    with_heads(|db, cipher| {
        let mut revisions = std::collections::BTreeMap::new();
        for id in ids.into_iter().collect::<std::collections::BTreeSet<_>>() {
            let key = cipher.operation_binding(&slot(database, "mcp", id)?);
            if let Some(previous) = current(db, cipher, &key)? {
                revisions.insert(id, previous);
            }
        }
        Ok(revisions)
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
        let sealed = seal_review(cipher, snapshot, &slot, &self.evidence)?;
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
        if published == Some(false) {
            remember_owner(db, cipher, snapshot, &slot, &self.evidence)?;
        }
        if clear_review(db, snapshot, &slot)? != 1 {
            return Err(invalid());
        }
        save(db, cipher, &slot, head)
    }
}

fn review_scope(snapshot: &str, slot: &[u8]) -> String {
    format!("config-review/v1/{snapshot}/{:x}", Sha256::digest(slot))
}

fn seal_review(
    cipher: &Cipher,
    snapshot: &str,
    slot: &[u8],
    value: &serde_json::Value,
) -> Result<String, AppError> {
    let scope = review_scope(snapshot, slot);
    let sealed = cipher.domain(&scope, value, true)?;
    if cipher.open_domain(&scope, &sealed)? != *value {
        return Err(invalid());
    }
    Ok(sealed)
}

fn has_table(db: &Connection, name: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )?)
}

fn has_index(db: &Connection) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('config_heads') WHERE name='pending')",
        [],
        |r| r.get(0),
    )?)
}

// The signed head is authoritative even if a review row is missing. Older
// heads have no search hint. Read those once per scan, never treat an absent
// hint as a completed operation. New settled heads use the empty string.
pub(super) fn pending(
    db: &Connection,
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, AppError> {
    let mut found = std::collections::BTreeMap::new();
    if !has_table(db, "config_heads")? {
        return Ok(found);
    }
    let mut query = db.prepare(if has_index(db)? {
        "SELECT slot FROM config_heads WHERE pending IS NOT ''"
    } else {
        "SELECT slot FROM config_heads"
    })?;
    let mut slots = query.query([])?;
    let mut cipher = None;
    while let Some(row) = slots.next()? {
        let slot: Vec<u8> = row.get(0)?;
        let cipher = match &cipher {
            Some(cipher) => cipher,
            None => cipher.insert(Cipher::load(db)?),
        };
        let head = read(db, cipher, &slot)?.ok_or_else(invalid)?;
        if head.staged && found.insert(head.snapshot, slot).is_some() {
            return Err(invalid());
        }
    }
    Ok(found)
}

pub(super) fn review_ids(db: &Connection) -> Result<String, AppError> {
    let mut ids = pending(db)?
        .into_keys()
        .collect::<std::collections::BTreeSet<_>>();
    if has_table(db, "config_reviews")? {
        let mut stmt = db.prepare("SELECT snapshot FROM config_reviews")?;
        for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
            ids.insert(row?);
        }
    }
    serde_json::to_string(&ids).map_err(|_| invalid())
}

pub(super) fn requires_review(db: &Connection, snapshot: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM json_each(?1) WHERE value=?2)",
        params![review_ids(db)?, snapshot],
        |r| r.get(0),
    )?)
}

fn clear_review(db: &Connection, snapshot: &str, slot: &[u8]) -> Result<usize, AppError> {
    if !has_table(db, "config_reviews")? {
        return Ok(0);
    }
    Ok(db.execute(
        "DELETE FROM config_reviews WHERE snapshot=? AND slot=?",
        params![snapshot, slot],
    )?)
}

fn remember_owner(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
    slot: &[u8],
    evidence: &serde_json::Value,
) -> Result<(), AppError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS config_ownership(
        snapshot TEXT PRIMARY KEY REFERENCES history(id) ON DELETE CASCADE,
        slot BLOB NOT NULL, evidence TEXT NOT NULL)",
    )?;
    db.execute(
        "INSERT INTO config_ownership(snapshot,slot,evidence) VALUES(?,?,?)",
        params![
            snapshot,
            slot,
            seal_review(cipher, snapshot, slot, evidence)?
        ],
    )?;
    Ok(())
}

pub(super) fn owner_data(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
) -> Result<Option<serde_json::Value>, AppError> {
    if !has_table(db, "config_ownership")? {
        return Ok(None);
    }
    let data: Option<(Vec<u8>, String)> = db
        .query_row(
            "SELECT slot,evidence FROM config_ownership WHERE snapshot=?",
            [snapshot],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    data.map(|(slot, encoded)| cipher.open_domain(&review_scope(snapshot, &slot), &encoded))
        .transpose()
}

// Only promoted orphan records are reviewable. A live writer keeps its
// published=2 checkpoint private while holding the exclusive history lease.
pub(super) fn review_data(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
) -> Result<Option<serde_json::Value>, AppError> {
    let slot = pending(db)?.remove(snapshot).ok_or_else(invalid)?;
    let live: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM history WHERE id=? AND published=1 AND undone IS NULL)",
        [snapshot],
        |r| r.get(0),
    )?;
    if !live {
        return Err(invalid());
    }
    if !has_table(db, "config_reviews")? {
        return Ok(None);
    }
    let encoded: Option<String> = db
        .query_row(
            "SELECT evidence FROM config_reviews WHERE snapshot=? AND slot=?",
            params![snapshot, slot],
            |r| r.get(0),
        )
        .optional()?;
    encoded
        .map(|value| cipher.open_domain(&review_scope(snapshot, &slot), &value))
        .transpose()
}

pub(super) fn matches_slot(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
    database: &str,
    domain: &str,
    key: &str,
) -> Result<bool, AppError> {
    let expected = cipher.operation_binding(&slot(database, domain, key)?);
    Ok(pending(db)?.get(snapshot) == Some(&expected))
}

pub(super) fn keep(
    db: &Connection,
    cipher: &Cipher,
    snapshot: &str,
    evidence: &serde_json::Value,
) -> Result<(), AppError> {
    let slot = pending(db)?.remove(snapshot).ok_or_else(invalid)?;
    remember_owner(db, cipher, snapshot, &slot, evidence)?;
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
