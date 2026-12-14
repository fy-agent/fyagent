//! Durable dispatch claims are deliberately outside restorable application
//! snapshots. The ledger contains only opaque keys, SHA-256 and closed states.
use crate::database::{create_database_file, open_existing_database};
use crate::services::delivery_contract::{Action, DeliveryError, Receipt};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::{io::Write, path::Path};

const UNAVAILABLE: DeliveryError = DeliveryError::Unavailable;
const APPLICATION_ID: i32 = 0x4659444c;
const VERSION: i32 = 1;

pub(crate) struct Journal(Connection);

fn available<T>(result: rusqlite::Result<T>) -> Result<T, DeliveryError> {
    result.map_err(|_| UNAVAILABLE)
}

fn lookup(db: &Connection, action: &Action) -> Result<Option<Receipt>, DeliveryError> {
    let row = available(
        db.query_row(
            "SELECT binding, receipt FROM action_receipts WHERE action_key = ?1",
            [action.idempotency_key.as_bytes().as_slice()],
            |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?)),
        )
        .optional(),
    )?;
    let Some((digest, receipt)) = row else {
        return Ok(None);
    };
    if digest != action.fingerprint()? {
        return Err(DeliveryError::Conflict);
    }
    serde_json::from_str(&receipt)
        .map(Some)
        .map_err(|_| UNAVAILABLE)
}

impl Journal {
    pub(crate) fn open(root: &Path) -> Result<Self, DeliveryError> {
        let path = root
            .canonicalize()
            .map_err(|_| UNAVAILABLE)?
            .join("delivery-v1.sqlite3");
        // Opening a truncated DB can itself unlink an orphaned WAL. Refuse
        // before invoking SQLite, and never follow links at a sidecar leaf.
        let mut has_sidecar = false;
        for suffix in ["-journal", "-wal", "-shm"] {
            let leaf = path.with_file_name(format!("delivery-v1.sqlite3{suffix}"));
            match std::fs::symlink_metadata(leaf) {
                Ok(info) if info.is_file() => has_sidecar = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(UNAVAILABLE),
            }
        }
        // This independent marker prevents treating a missing or replaced
        // database as permission to execute an old request again.
        let marker = path.with_file_name("delivery-v1.installed");
        let installed = match std::fs::symlink_metadata(&marker) {
            Ok(meta) if meta.is_file() && meta.len() == 16 => {
                Some(std::fs::read(&marker).map_err(|_| UNAVAILABLE)?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            _ => return Err(UNAVAILABLE),
        };
        let created = match std::fs::symlink_metadata(&path) {
            Ok(info) if info.is_file() && info.len() >= 100 && installed.is_some() => false,
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && !has_sidecar
                    && installed.is_none() =>
            {
                create_database_file(&path).map_err(|_| UNAVAILABLE)?;
                true
            }
            _ => return Err(UNAVAILABLE),
        };
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            if path.symlink_metadata().map_err(|_| UNAVAILABLE)?.nlink() != 1 {
                return Err(UNAVAILABLE);
            }
            crate::database::restrict_database_file(&path).map_err(|_| UNAVAILABLE)?;
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            if path
                .symlink_metadata()
                .map_err(|_| UNAVAILABLE)?
                .file_attributes()
                & 0x400
                != 0
            {
                return Err(UNAVAILABLE);
            }
        }
        let mut db = open_existing_database(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| UNAVAILABLE)?;
        available(db.busy_timeout(std::time::Duration::from_millis(400)))?;
        available(db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA synchronous = FULL;"))?;
        if created {
            let install = uuid::Uuid::new_v4();
            let mut f = std::fs::File::create_new(&marker).map_err(|_| UNAVAILABLE)?;
            f.write_all(install.as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(|_| UNAVAILABLE)?;
            let tx = available(db.transaction_with_behavior(TransactionBehavior::Immediate))?;
            available(tx.execute_batch(
                "CREATE TABLE action_receipts (
                action_key BLOB PRIMARY KEY CHECK(length(action_key)=16),
                binding BLOB NOT NULL CHECK(length(binding)=32),
                receipt TEXT NOT NULL,
                can_query INTEGER NOT NULL CHECK(can_query IN(0,1))
            ) STRICT, WITHOUT ROWID;
            CREATE TABLE installation(slot INTEGER PRIMARY KEY CHECK(slot=1),nonce BLOB NOT NULL CHECK(length(nonce)=16)) STRICT;",
            ))?;
            available(tx.execute(
                "INSERT INTO installation VALUES(1,?1)",
                [install.as_bytes().as_slice()],
            ))?;
            available(tx.pragma_update(None, "application_id", APPLICATION_ID))?;
            available(tx.pragma_update(None, "user_version", VERSION))?;
            available(tx.commit())?;
        }
        let app: i32 = available(db.pragma_query_value(None, "application_id", |r| r.get(0)))?;
        let version: i32 = available(db.pragma_query_value(None, "user_version", |r| r.get(0)))?;
        if version != VERSION || app != APPLICATION_ID {
            return Err(UNAVAILABLE);
        }
        let valid: bool = available(db.query_row(
            "SELECT count(*) = 2 AND min(type)='table' AND max(type)='table' AND min(name)='action_receipts' AND max(name)='installation'
             FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        ))?;
        if !valid {
            return Err(UNAVAILABLE);
        }
        let nonce: Vec<u8> = available(db.query_row(
            "SELECT nonce FROM installation WHERE slot=1",
            [],
            |r| r.get(0),
        ))?;
        if nonce.len() != 16 || std::fs::read(&marker).map_err(|_| UNAVAILABLE)? != nonce {
            return Err(UNAVAILABLE);
        }
        Ok(Self(db))
    }

    pub(crate) fn read(&self, action: &Action) -> Result<Option<Receipt>, DeliveryError> {
        lookup(&self.0, action)
    }

    pub(crate) fn can_query(&self, action: &Action) -> Result<bool, DeliveryError> {
        available(self.0.query_row(
            "SELECT can_query FROM action_receipts WHERE action_key=?1 AND binding=?2",
            params![
                action.idempotency_key.as_bytes().as_slice(),
                action.fingerprint()?.as_slice()
            ],
            |r| r.get(0),
        ))
    }
    /// Commit the unknown outcome before crossing the side-effect boundary.
    /// Parallel callers cannot both win, even across processes.
    pub(crate) fn claim(
        &mut self,
        action: &Action,
        can_query: bool,
    ) -> Result<bool, DeliveryError> {
        let tx = available(
            self.0
                .transaction_with_behavior(TransactionBehavior::Immediate),
        )?;
        if lookup(&tx, action)?.is_some() {
            return Ok(false);
        }
        let pending = serde_json::to_string(&Receipt::OutcomeUnknown).map_err(|_| UNAVAILABLE)?;
        available(tx.execute(
            "INSERT INTO action_receipts (action_key, binding, receipt,can_query) VALUES (?1, ?2, ?3,?4)",
            params![
                action.idempotency_key.as_bytes().as_slice(),
                action.fingerprint()?.as_slice(),
                pending,can_query
            ],
        ))?;
        available(tx.commit())?;
        if self.read(action)?.is_none() {
            return Err(UNAVAILABLE);
        }
        Ok(true)
    }

    pub(crate) fn record(
        &mut self,
        action: &Action,
        next: Receipt,
    ) -> Result<Receipt, DeliveryError> {
        let tx = available(
            self.0
                .transaction_with_behavior(TransactionBehavior::Immediate),
        )?;
        let old = lookup(&tx, action)?.ok_or(DeliveryError::NotFound)?;
        if next == old
            || !matches!(
                (old, next),
                (Receipt::OutcomeUnknown, _)
                    | (Receipt::Saved, Receipt::Adopted)
                    | (Receipt::Delivered, Receipt::Completed)
            )
        {
            return Ok(old);
        }
        let value = serde_json::to_string(&next).map_err(|_| UNAVAILABLE)?;
        if available(tx.execute(
            "UPDATE action_receipts SET receipt=?1 WHERE action_key=?2 AND binding=?3",
            params![
                value,
                action.idempotency_key.as_bytes().as_slice(),
                action.fingerprint()?.as_slice()
            ],
        ))? != 1
            || lookup(&tx, action)? != Some(next)
        {
            return Err(UNAVAILABLE);
        }
        available(tx.commit())?;
        Ok(next)
    }
}
