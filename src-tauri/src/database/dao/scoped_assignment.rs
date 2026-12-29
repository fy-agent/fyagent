//! One native assignment per settings row. The installation binding changes on
//! SQL import and binary restore. Neither can later confer ownership of a file.
use crate::database::{lock_conn, to_json_string, Database};
use crate::error::AppError;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) type Fingerprint = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Phase {
    Assigning,
    Withdrawing { file: Fingerprint },
    Owned { file: Fingerprint, effective: bool },
    NotWritten,
    Withdrawn,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub source: Fingerprint,
    pub revision: Fingerprint,
    pub phase: Phase,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    binding: Fingerprint,
    version: u64,
    record: Record,
}

// The original bytes are also the optimistic write condition. In particular a
// revoke leaves a versioned tombstone, never an empty slot reusable by a preview.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Slot {
    incarnation: String,
    binding: Fingerprint,
    raw: Option<String>,
    row: Option<Row>,
}

impl Slot {
    pub(crate) fn record(&self) -> Option<Record> {
        self.row.as_ref().map(|row| row.record)
    }

    pub(crate) fn version(&self) -> u64 {
        self.row.as_ref().map_or(0, |row| row.version)
    }
}

fn key(binding: Fingerprint) -> String {
    format!("scoped_assignment_v1:{:x}", Sha256::digest(binding))
}

fn conflict() -> AppError {
    AppError::Conflict("工具或技能的分配已变化，请重新核对。".into())
}

impl Database {
    pub(crate) fn scoped_assignment(&self, target: Fingerprint) -> Result<Slot, AppError> {
        let incarnation = self.route_incarnation()?;
        let binding: Fingerprint = Sha256::new()
            .chain_update(b"fyagent/scoped-assignment/v1")
            .chain_update(incarnation.as_bytes())
            .chain_update(target)
            .finalize()
            .into();
        let conn = lock_conn!(self.conn);
        let raw: Option<String> = conn.query_row(
            "SELECT (SELECT value FROM settings WHERE key=?1)
             FROM settings WHERE key=?2 AND value=?3",
            params![key(binding), Self::ROUTE_INCARNATION, incarnation],
            |row| row.get(0),
        )?;
        let row = raw
            .as_deref()
            .map(|text| {
                let row: Row = serde_json::from_str(text).map_err(|_| conflict())?;
                if row.version == 0 || row.binding != binding {
                    return Err(conflict());
                }
                Ok(row)
            })
            .transpose()?;
        Ok(Slot {
            incarnation,
            binding,
            raw,
            row,
        })
    }

    pub(crate) fn advance_scoped_assignment(
        &self,
        expected: &Slot,
        record: Record,
    ) -> Result<Slot, AppError> {
        let row = Row {
            binding: expected.binding,
            version: expected.version().checked_add(1).ok_or_else(conflict)?,
            record,
        };
        let raw = to_json_string(&row)?;
        let name = key(expected.binding);
        let conn = lock_conn!(self.conn);
        // Both the route and the individual receipt must still match. Do not
        // hold the database lock while the native adapter touches its files.
        let changed = if let Some(prior) = &expected.raw {
            conn.execute(
                "UPDATE settings SET value=?1 WHERE key=?2 AND value=?3
                 AND EXISTS(SELECT 1 FROM settings WHERE key=?4 AND value=?5)",
                params![
                    raw,
                    name,
                    prior,
                    Self::ROUTE_INCARNATION,
                    expected.incarnation
                ],
            )?
        } else {
            conn.execute(
                "INSERT INTO settings(key,value) SELECT ?1,?2 FROM settings
                 WHERE key=?3 AND value=?4 ON CONFLICT(key) DO NOTHING",
                params![name, raw, Self::ROUTE_INCARNATION, expected.incarnation],
            )?
        };
        if changed != 1 {
            return Err(conflict());
        }
        Ok(Slot {
            incarnation: expected.incarnation.clone(),
            binding: expected.binding,
            raw: Some(raw),
            row: Some(row),
        })
    }
}
