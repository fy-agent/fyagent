//! Optional, display-only metadata. Neither the history reader nor undo
//! infers a committed change from an interrupted writer's checkpoint.
use super::{config, BTreeSet, ChangeSnapshotSummary, Path, Serialize};
use rusqlite::{params, Connection, Statement};

#[derive(Clone, Debug, Serialize)]
pub(super) struct FileChange {
    path: String,
    kind: Kind,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Created,
    Updated,
    Removed,
}

pub(super) fn record<'a>(
    db: &Connection,
    id: &str,
    changes: impl ExactSizeIterator<Item = (&'a Path, bool, bool)>,
) -> rusqlite::Result<()> {
    if changes.len() == 0 {
        return Ok(());
    }
    db.execute_batch("CREATE TABLE IF NOT EXISTS snapshot_file_changes(
        id TEXT NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('created','updated','removed')),
        PRIMARY KEY(id,path), FOREIGN KEY(id,path) REFERENCES files(id,path) ON DELETE CASCADE
    ) WITHOUT ROWID;")?;
    let mut stmt = db.prepare("INSERT INTO snapshot_file_changes(id,path,kind) VALUES(?,?,?)")?;
    for (path, before, after) in changes {
        let kind = match (before, after) {
            (false, true) => "created",
            (true, true) => "updated",
            (true, false) => "removed",
            (false, false) => continue,
        };
        stmt.execute(params![id, path.to_str(), kind])?;
    }
    Ok(())
}

pub(super) fn reader(db: &Connection) -> rusqlite::Result<Option<Statement<'_>>> {
    // Read old histories without migrating them or opening any file images.
    let present: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='snapshot_file_changes')",
        [], |row| row.get(0)
    )?;
    if !present {
        return Ok(None);
    }
    db.prepare("SELECT path,kind FROM snapshot_file_changes WHERE id=? ORDER BY path")
        .map(Some)
}

pub(super) fn list(
    files: &mut Statement<'_>,
    item: &ChangeSnapshotSummary,
) -> rusqlite::Result<Vec<FileChange>> {
    let mut paths: BTreeSet<_> = item.affected_paths.iter().map(String::as_str).collect();
    let mut rows = files.query([&item.snapshot_id])?;
    let mut changes = Vec::new();
    while let Some(row) = rows.next()? {
        let Ok(raw) = row.get_ref(0)?.as_str() else {
            return Ok(vec![]);
        };
        let path = config::display_user_path(Path::new(raw));
        if !paths.remove(path.as_str()) {
            return Ok(vec![]);
        }
        let kind = match row.get_ref(1)?.as_str() {
            Ok("created") => Kind::Created,
            Ok("updated") => Kind::Updated,
            Ok("removed") => Kind::Removed,
            _ => return Ok(vec![]),
        };
        changes.push(FileChange { path, kind });
    }
    Ok(changes)
}
