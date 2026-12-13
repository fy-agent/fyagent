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

    pub(super) fn checkpoint(&self, operation: Option<&str>) -> Checkpoint {
        Checkpoint {
            slot: self.slot,
            previous: self.previous.clone(),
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
        save(db, cipher, &slot, head)
    }
}
