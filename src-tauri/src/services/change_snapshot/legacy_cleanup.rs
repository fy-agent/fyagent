//! Explicit cleanup is scoped to legacy preimages in this device's history
//! database. A renderer receives only aggregate counts and an opaque nonce.
use super::*;
use rusqlite::Connection;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyCleanupPreview {
    pub preview_id: String,
    pub legacy_snapshots: u64,
    pub affected_files: u64,
    pub bytes: u64,
    pub pending_cleanup: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyCleanupReceipt {
    pub status: &'static str,
    pub removed_snapshots: u64,
    pub removed_files: u64,
}

impl LegacyCleanupReceipt {
    fn no_change(status: &'static str) -> Self {
        Self {
            status,
            removed_snapshots: 0,
            removed_files: 0,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Binding {
    store: config::Identity,
    fingerprint: [u8; 32],
    count: u64,
    files: u64,
    bytes: u64,
    pending: bool,
}

struct Ticket {
    id: String,
    issued: Instant,
    binding: Binding,
}

static TICKETS: Mutex<VecDeque<Ticket>> = Mutex::new(VecDeque::new());
const TTL: Duration = Duration::from_secs(300);

fn pending(db: &Connection) -> Result<Option<(u64, u64)>, AppError> {
    let present: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='cleanup_pending')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT snapshots,files FROM cleanup_pending WHERE slot=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn binding(db: &Connection, directory: &Path) -> Result<Binding, AppError> {
    let parent = config::Parent::open(directory, false)?;
    let store = parent
        .identity(&directory.join("history.sqlite3"))?
        .ok_or_else(|| error("snapshot_store_missing"))?;
    let mut fingerprint = Sha256::new();
    let mut count = 0;
    let mut files = 0;
    let mut bytes = 0;
    let mut statement=db.prepare("SELECT h.id,h.domain,h.published,f.path,f.preimage,f.posthash
        FROM history h LEFT JOIN files f ON h.id=f.id WHERE (h.published=-4 OR CASE WHEN json_valid(h.domain) THEN
        COALESCE(json_extract(h.domain,'$.snapshotVersion'),0)<>2 ELSE 1 END) ORDER BY h.seq,f.path")?;
    let mut rows = statement.query([])?;
    let mut previous = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if previous.as_ref() != Some(&id) {
            count += 1;
            bytes += row
                .get_ref(1)?
                .as_bytes()
                .map_err(|_| error("snapshot_invalid_legacy_row"))?
                .len() as u64;
            previous = Some(id);
        }
        if !matches!(row.get_ref(3)?, rusqlite::types::ValueRef::Null) {
            files += 1;
        }
        for i in 0..6 {
            use rusqlite::types::ValueRef;
            match row.get_ref(i)? {
                ValueRef::Null => fingerprint.update([0]),
                ValueRef::Integer(n) => {
                    fingerprint.update([1]);
                    fingerprint.update(n.to_le_bytes());
                }
                ValueRef::Blob(v) | ValueRef::Text(v) => {
                    if i == 4 {
                        bytes += v.len() as u64;
                    }
                    fingerprint.update([2]);
                    fingerprint.update((v.len() as u64).to_le_bytes());
                    fingerprint.update(v);
                }
                _ => return Err(error("snapshot_invalid_legacy_row")),
            }
        }
    }
    let interrupted = pending(db)?;
    if let Some((snapshots, affected)) = interrupted {
        count = snapshots;
        files = affected;
        bytes = 0;
        fingerprint.update(count.to_le_bytes());
        fingerprint.update(files.to_le_bytes());
    }
    Ok(Binding {
        store,
        fingerprint: fingerprint.finalize().into(),
        count,
        files,
        bytes,
        pending: interrupted.is_some(),
    })
}

pub(crate) fn preview_legacy_cleanup() -> Result<LegacyCleanupPreview, AppError> {
    let _guard = transaction_lock()?;
    as_user(|| preview_at(&storage::directory()))
}

fn preview_at(directory: &Path) -> Result<LegacyCleanupPreview, AppError> {
    let id = uuid::Uuid::new_v4().to_string();
    let Some(mut db) = storage::reader(directory)? else {
        return Ok(LegacyCleanupPreview {
            preview_id: id,
            legacy_snapshots: 0,
            affected_files: 0,
            bytes: 0,
            pending_cleanup: false,
        });
    };
    let tx = db.transaction()?;
    let candidate = binding(&tx, directory)?;
    tx.commit()?;
    let preview = LegacyCleanupPreview {
        preview_id: id.clone(),
        legacy_snapshots: candidate.count,
        affected_files: candidate.files,
        bytes: candidate.bytes,
        pending_cleanup: candidate.pending,
    };
    let mut tickets = TICKETS
        .lock()
        .map_err(|_| error("snapshot_lock_unavailable"))?;
    tickets.retain(|ticket| ticket.issued.elapsed() < TTL);
    if tickets.len() >= 32 {
        tickets.pop_front();
    }
    tickets.push_back(Ticket {
        id,
        issued: Instant::now(),
        binding: candidate,
    });
    Ok(preview)
}

pub(crate) fn confirm_legacy_cleanup(preview_id: &str) -> Result<LegacyCleanupReceipt, AppError> {
    let _guard = transaction_lock()?;
    as_user(|| confirm_at(&storage::directory(), preview_id, compact))
}

fn confirm_at(
    directory: &Path,
    preview_id: &str,
    finish: impl FnOnce(&Connection) -> Result<(), AppError>,
) -> Result<LegacyCleanupReceipt, AppError> {
    let ticket = {
        let mut tickets = TICKETS
            .lock()
            .map_err(|_| error("snapshot_lock_unavailable"))?;
        tickets.retain(|ticket| ticket.issued.elapsed() < TTL);
        tickets
            .iter()
            .position(|ticket| ticket.id == preview_id)
            .and_then(|index| tickets.remove(index))
    };
    let Some(ticket) = ticket else {
        return Ok(LegacyCleanupReceipt::no_change("stale"));
    };
    if ticket.binding.count == 0 && !ticket.binding.pending {
        return Ok(LegacyCleanupReceipt::no_change("empty"));
    }
    if storage::reader(directory)?.is_none() {
        return Ok(LegacyCleanupReceipt::no_change("stale"));
    }
    let lease = storage::lease(directory)?;
    let db = storage::writer(&lease)?;
    let current = binding(&db, directory)?;
    if current != ticket.binding {
        return Ok(LegacyCleanupReceipt::no_change("stale"));
    }
    if !current.pending {
        db.execute_batch("CREATE TABLE IF NOT EXISTS cleanup_pending(
            slot INTEGER PRIMARY KEY CHECK(slot=1),snapshots INTEGER NOT NULL,files INTEGER NOT NULL)")?;
        db.execute(
            "INSERT INTO cleanup_pending VALUES(1,?1,?2)",
            params![current.count, current.files],
        )?;
        let removed = db.execute(
            "DELETE FROM history WHERE published=-4 OR CASE WHEN json_valid(domain)
            THEN COALESCE(json_extract(domain,'$.snapshotVersion'),0)<>2 ELSE 1 END",
            [],
        )?;
        if removed as u64 != current.count {
            return Err(error("snapshot_cleanup_changed"));
        }
    }
    // Deletion and the durable resume marker commit together. A failed
    // compaction may only retry compaction, never a second deletion.
    db.execute_batch("COMMIT")?;
    let cleaned = finish(&db).and_then(|()| {
        if db.execute("DELETE FROM cleanup_pending WHERE slot=1", [])? != 1 {
            return Err(error("snapshot_cleanup_changed"));
        }
        Ok(())
    });
    Ok(LegacyCleanupReceipt {
        status: if cleaned.is_ok() {
            "cleaned"
        } else {
            "pending"
        },
        removed_snapshots: current.count,
        removed_files: current.files,
    })
}

fn compact(db: &Connection) -> Result<(), AppError> {
    db.execute_batch("VACUUM")?;
    let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    let check: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if busy != 0 || check != "ok" {
        return Err(error("snapshot_cleanup_unverified"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let (temp, root, dir) = super::super::tests::fixture();
        let path = root.join("live");
        std::fs::write(&path, b"external").unwrap();
        let lease = storage::lease(&dir).unwrap();
        let db = storage::writer(&lease).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        db.execute("INSERT INTO history(id,created,action,title,apps,paths,domain,published) VALUES(?1,'2026','save','test','[]','[]','null',1)",[&id]).unwrap();
        db.execute(
            "INSERT INTO files(id,path,preimage) VALUES(?,?,?)",
            params![id, path.to_str(), b"synthetic-legacy-value".as_slice()],
        )
        .unwrap();
        db.execute_batch("COMMIT").unwrap();
        (temp, dir, path, id)
    }

    #[test]
    fn preview_binds_every_legacy_byte_and_consumes_confirmation() {
        let (_temp, dir, path, id) = fixture();
        let preview = preview_at(&dir).unwrap();
        assert_eq!(preview.legacy_snapshots, 1);
        assert_eq!(preview.affected_files, 1);
        assert!(!serde_json::to_string(&preview)
            .unwrap()
            .contains("synthetic"));
        {
            let guard = storage::lease(&dir).unwrap();
            let db = storage::writer(&guard).unwrap();
            db.execute(
                "UPDATE files SET preimage=? WHERE id=?",
                params![b"synthetic-legacy-other".as_slice(), id],
            )
            .unwrap();
            db.execute_batch("COMMIT").unwrap();
        }
        for _ in 0..2 {
            assert_eq!(
                confirm_at(&dir, &preview.preview_id, compact)
                    .unwrap()
                    .status,
                "stale"
            );
        }
        assert_eq!(preview_at(&dir).unwrap().legacy_snapshots, 1);
        assert_eq!(std::fs::read(path).unwrap(), b"external");
    }

    #[test]
    fn interrupted_cleanup_resumes_compaction_without_redeleting_or_touching_live_config() {
        let (_temp, dir, path, _) = fixture();
        let draft =
            SnapshotDraft::capture_at(dir.clone(), "save", "safe", vec![], vec![path.clone()])
                .unwrap();
        std::fs::write(&path, b"after").unwrap();
        let saved = draft
            .commit_expected(Value::Null, &[(path.clone(), digest(Some(b"after")))])
            .unwrap()
            .unwrap();
        let preview = preview_at(&dir).unwrap();
        let pending = confirm_at(&dir, &preview.preview_id, |_| {
            Err(error("injected_disk_full"))
        })
        .unwrap();
        assert_eq!(pending.status, "pending");
        let resume = preview_at(&dir).unwrap();
        assert!(resume.pending_cleanup);
        let receipt = confirm_at(&dir, &resume.preview_id, compact).unwrap();
        assert_eq!(receipt.status, "cleaned");
        assert_eq!(receipt.removed_snapshots, 1);
        assert_eq!(receipt.removed_files, 1);
        assert_eq!(preview_at(&dir).unwrap().legacy_snapshots, 0);
        assert_eq!(
            list_at(&dir, None).unwrap()[0].snapshot_id,
            saved.snapshot_id
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"after");
        let db = std::fs::read(dir.join("history.sqlite3")).unwrap();
        let sentinel = b"synthetic-legacy-value";
        assert!(!db.windows(sentinel.len()).any(|bytes| bytes == sentinel));
    }
}
