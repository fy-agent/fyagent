//! Local-only encrypted workbench state. The record key is a native document
//! identifier. No renderer-chosen paths, reusable credentials or backup export.
use super::{as_user, error, private_image::Cipher, storage};
use crate::error::AppError;
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use uuid::Uuid;

pub(crate) struct Document<T> {
    pub stamp: Option<Uuid>,
    pub value: T,
}

fn stored(conn: &Connection, key: &str) -> Result<Option<(String, String)>, AppError> {
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='private_workbench')",[],|r|r.get::<_,bool>(0))?{
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT stamp, encrypted FROM private_workbench WHERE item=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn ad(key: &str, stamp: &str) -> String {
    format!("workbench/v1/{key}/{stamp}")
}
fn damaged() -> AppError {
    error("workbench_record_invalid")
}

pub(crate) fn read<T: DeserializeOwned + Default>(key: &str) -> Result<Document<T>, AppError> {
    as_user(|| {
        let empty = || Document {
            stamp: None,
            value: T::default(),
        };
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(empty());
        };
        let Some((stamp, encrypted)) = stored(&db, key)? else {
            return Ok(empty());
        };
        let value = Cipher::load(&db)?.open_domain(&ad(key, &stamp), &encrypted)?;
        Ok(Document {
            stamp: Some(Uuid::parse_str(&stamp).map_err(|_| damaged())?),
            value: serde_json::from_value(value).map_err(|_| damaged())?,
        })
    })
}

/// A partial restore must not turn an existing organization (including
/// retired publications) into a profile that never had a policy.
pub(crate) fn has_organization(tenant: Uuid) -> Result<bool, AppError> {
    as_user(|| {
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(false);
        };
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='private_workbench')",[],|r|r.get::<_,bool>(0))? {return Ok(false);}
        let prefix = format!("{tenant}/org/");
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM private_workbench WHERE substr(item,1,length(?1))=?1)",
            [prefix],
            |r| r.get(0),
        )?)
    })
}

/// Enumerate only records in a native project namespace. All rows come
/// from one read snapshot. A malformed item cannot silently become a
/// different project's result or disappear from an export.
pub(crate) fn scan<T: DeserializeOwned>(prefix: &str) -> Result<Vec<(Uuid, Uuid, T)>, AppError> {
    as_user(|| {
        let Some(db) = storage::reader(&storage::directory())? else {
            return Ok(Vec::new());
        };
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='private_workbench')",[],|r|r.get::<_,bool>(0))?{return Ok(Vec::new())}
        let mut stmt=db.prepare("SELECT item,stamp,encrypted FROM private_workbench WHERE substr(item,1,length(?1))=?1 ORDER BY item")?;
        let mut rows = stmt.query([prefix])?;
        let mut cipher = None;
        let mut values = Vec::new();
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let stamp: String = row.get(1)?;
            let ciphertext: String = row.get(2)?;
            let item = key.strip_prefix(prefix).ok_or_else(damaged)?;
            let id = Uuid::parse_str(item).map_err(|_| damaged())?;
            if id.to_string() != item || id.is_nil() {
                return Err(damaged());
            }
            if cipher.is_none() {
                cipher = Some(Cipher::load(&db)?)
            }
            let data = cipher
                .as_ref()
                .ok_or_else(damaged)?
                .open_domain(&ad(&key, &stamp), &ciphertext)?;
            let rev = Uuid::parse_str(&stamp).map_err(|_| damaged())?;
            values.push((
                id,
                rev,
                serde_json::from_value(data).map_err(|_| damaged())?,
            ));
        }
        Ok(values)
    })
}

// Fail an out-of-date window before changing any bytes. A new stamp also
// survives an explicit clear so an old delayed write cannot recreate a draft.
pub(crate) fn write<T: Serialize>(
    key: &str,
    expected: Option<Uuid>,
    value: &T,
    still_valid: impl Fn() -> bool,
) -> Result<Uuid, AppError> {
    transaction(still_valid, |db, cipher| {
        replace(db, cipher, key, expected, value)
    })
}

// A dispatch and its resumable head must become durable together. The same
// primitive couples an explicit review to the matching editor checkpoint.
pub(crate) fn write_pair<A: Serialize, B: Serialize>(
    first: (&str, Option<Uuid>, &A),
    second: (&str, Option<Uuid>, &B),
    still_valid: impl Fn() -> bool,
) -> Result<Uuid, AppError> {
    if first.0 == second.0 {
        return Err(damaged());
    }
    transaction(still_valid, |db, cipher| {
        let stamp = replace(db, cipher, first.0, first.1, first.2)?;
        replace(db, cipher, second.0, second.1, second.2)?;
        Ok(stamp)
    })
}

/// Commit a receipt and its optional projections under one lease. A stale
/// projection rolls back the receipt and every other affected document.
pub(crate) fn write_with_related<A: Serialize, B: Serialize, C: Serialize>(
    primary: (&str, Option<Uuid>, &A),
    second: Option<(&str, Option<Uuid>, &B)>,
    third: Option<(&str, Option<Uuid>, &C)>,
    still_valid: impl Fn() -> bool,
) -> Result<Uuid, AppError> {
    transaction(still_valid, |db, cipher| {
        let stamp = replace(db, cipher, primary.0, primary.1, primary.2)?;
        if let Some((key, expected, value)) = second {
            replace(db, cipher, key, expected, value)?;
        }
        if let Some((key, expected, value)) = third {
            replace(db, cipher, key, expected, value)?;
        }
        Ok(stamp)
    })
}

fn transaction<T>(
    still_valid: impl Fn() -> bool,
    apply: impl FnOnce(&Connection, &Cipher) -> Result<T, AppError>,
) -> Result<T, AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;

        let stale = || AppError::Conflict("内容已变化，请重新读取。".into());
        if !still_valid() {
            return Err(stale());
        }
        let cipher = Cipher::create_or_load(&db)?;
        let result = apply(&db, &cipher)?;
        if !still_valid() {
            return Err(stale());
        }
        db.execute_batch("COMMIT")?;
        Ok(result)
    })
}
fn replace<T: Serialize>(
    db: &Connection,
    cipher: &Cipher,
    key: &str,
    expected: Option<Uuid>,
    value: &T,
) -> Result<Uuid, AppError> {
    let current = stored(db, key)?;
    let stale = || AppError::Conflict("内容已变化，请重新读取。".into());
    if current.as_ref().map(|(s, _)| s) != expected.as_ref().map(ToString::to_string).as_ref() {
        return Err(stale());
    }
    let stamp = Uuid::new_v4();
    if let Some((prior, bytes)) = current {
        cipher.open_domain(&ad(key, &prior), &bytes)?;
    }
    let value = serde_json::to_value(value).map_err(|_| damaged())?;
    let encrypted = cipher.domain(&ad(key, &stamp.to_string()), &value, true)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS private_workbench(item TEXT PRIMARY KEY, stamp TEXT NOT NULL, encrypted TEXT NOT NULL)")?;
    db.execute("INSERT INTO private_workbench VALUES(?1,?2,?3) ON CONFLICT(item) DO UPDATE SET stamp=excluded.stamp,encrypted=excluded.encrypted",
          rusqlite::params![key,stamp.to_string(),encrypted])?;
    if stored(db, key)?.as_ref() != Some(&(stamp.to_string(), encrypted)) {
        return Err(stale());
    }
    Ok(stamp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[serial_test::serial]
    fn task510_stale_first_use_rolls_back_receipt_and_method() {
        let receipt = Uuid::new_v4().to_string();
        let method = Uuid::new_v4().to_string();
        let sample = Uuid::new_v4().to_string();
        let stamp = write(&sample, None, &1_u64, || true).unwrap();
        let save = |rev| {
            write_with_related(
                (&receipt, None, &true),
                Some((&method, None, &2_u64)),
                Some((&sample, rev, &3_u64)),
                || true,
            )
        };
        assert!(save(None).is_err());
        assert!(read::<bool>(&receipt).unwrap().stamp.is_none());
        assert!(read::<u64>(&method).unwrap().stamp.is_none());
        assert_eq!(read::<u64>(&sample).unwrap().value, 1);
        save(Some(stamp)).unwrap();
        assert!(read::<bool>(&receipt).unwrap().value);
        assert_eq!(read::<u64>(&method).unwrap().value, 2);
        assert_eq!(read::<u64>(&sample).unwrap().value, 3);
    }

    #[test]
    #[serial_test::serial]
    fn task510_stale_review_rolls_back_the_related_task() {
        let key = Uuid::new_v4().to_string();
        let head = Uuid::new_v4().to_string();
        let stamp = write(&head, None, &Some(1_u64), || true).unwrap();
        assert!(write_pair((&key, None, &true), (&head, None, &Some(2_u64)), || true).is_err());
        assert!(read::<bool>(&key).unwrap().stamp.is_none());
        assert_eq!(read::<Option<u64>>(&head).unwrap().stamp, Some(stamp));
        assert_eq!(read::<Option<u64>>(&head).unwrap().value, Some(1));
    }
    #[test]
    #[serial_test::serial]
    fn task510_local_draft_survives_restart_without_plaintext_and_rejects_stale_write() {
        let key = Uuid::new_v4().to_string();
        let canary = "fixture text not for export";
        let initial = read::<Option<String>>(&key).unwrap();
        let next = write(&key, initial.stamp, &Some(canary), || true).unwrap();
        let after = read::<Option<String>>(&key).unwrap();
        assert_eq!(after.value.as_deref(), Some(canary));
        assert_eq!(after.stamp, Some(next));
        let db = storage::reader(&storage::directory()).unwrap().unwrap();
        let (_, ciphertext) = stored(&db, &key).unwrap().unwrap();
        assert!(!ciphertext.contains(canary));
        drop(db);
        let count = std::cell::Cell::new(0);
        assert!(write(&key, after.stamp, &Some("lost focus"), || {
            count.set(count.get() + 1);
            count.get() == 1
        })
        .is_err());
        assert_eq!(
            read::<Option<String>>(&key).unwrap().value.as_deref(),
            Some(canary)
        );
        write(&key, after.stamp, &None::<String>, || true).unwrap();
        assert!(write(&key, after.stamp, &Some("old"), || true).is_err());
        assert!(write(&key, None, &Some("reset"), || true).is_err());
        assert!(read::<Option<String>>(&key).unwrap().value.is_none());
    }
}
