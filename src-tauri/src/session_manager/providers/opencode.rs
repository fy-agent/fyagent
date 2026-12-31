use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;

use crate::session_manager::terminal::session_resume_argument;
use crate::session_manager::{SessionMessage, SessionMeta};

use super::blocks::assign_turn_ids;
use super::opencode_blocks::{message_from_parts, PartLocator};
use super::utils::{parse_timestamp_to_ms, path_basename, truncate_summary};

const PROVIDER_ID: &str = "opencode";

/// Return the OpenCode base directory selected by the shared runtime resolver.
pub(crate) fn get_opencode_base_dir() -> PathBuf {
    crate::opencode_config::get_opencode_data_dir()
}

/// Return the OpenCode JSON storage directory (legacy flat-file layout).
pub(crate) fn get_opencode_data_dir() -> PathBuf {
    get_opencode_base_dir().join("storage")
}

/// OpenCode SQLite schema layout.
///
/// V1 uses `session` / `message` / `part` tables; V2 (OpenCode 2.x) migrates
/// sessions into `session_v2` / `session_message` and stops writing V1 tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCodeSchema {
    V1,
    V2,
}

fn detect_schema(conn: &Connection) -> OpenCodeSchema {
    if sqlite_table_exists(conn, "session_v2") && sqlite_table_exists(conn, "session_message") {
        OpenCodeSchema::V2
    } else {
        OpenCodeSchema::V1
    }
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// Read the V1→V2 migration marker timestamp (`migration.v1-v2`) from the `kv` table.
fn get_v2_migration_marker_ts(conn: &Connection) -> Option<i64> {
    if !sqlite_table_exists(conn, "kv") {
        return None;
    }
    conn.query_row(
        "SELECT max(coalesce(time_created, 0), coalesce(time_updated, 0)) \
         FROM kv WHERE key = 'migration.v1-v2'",
        [],
        |row| row.get(0),
    )
    .ok()
    .filter(|&ts| ts > 0)
}

/// Scan sessions from both the legacy JSON files and the newer SQLite database,
/// merging results with SQLite taking precedence on ID conflicts.
pub fn scan_sessions() -> Vec<SessionMeta> {
    let json_sessions = scan_sessions_json();
    let sqlite_sessions = scan_sessions_sqlite();

    if sqlite_sessions.is_empty() {
        return json_sessions;
    }
    if json_sessions.is_empty() {
        return sqlite_sessions;
    }

    // Deduplicate: keep SQLite version when the same session_id exists in both
    let sqlite_ids: std::collections::HashSet<String> = sqlite_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();

    let mut merged = sqlite_sessions;
    for s in json_sessions {
        if !sqlite_ids.contains(&s.session_id) {
            merged.push(s);
        }
    }
    merged
}

fn scan_sessions_json() -> Vec<SessionMeta> {
    let storage = get_opencode_data_dir();
    let storage = match validate_storage_root(&storage) {
        Ok(storage) => storage,
        Err(_) => return Vec::new(),
    };
    let session_dir = match validate_directory_root(&storage, "session", "OpenCode session") {
        Ok(Some(session_dir)) => session_dir,
        Ok(None) | Err(_) => return Vec::new(),
    };

    let mut json_files = Vec::new();
    if collect_json_files_checked(&session_dir, &mut json_files).is_err() {
        return Vec::new();
    }

    let mut sessions = Vec::new();
    for path in json_files {
        if let Some(meta) = parse_session(&storage, &path) {
            sessions.push(meta);
        }
    }
    sessions
}

/// Parse a SQLite source reference in the format `sqlite:<db_path>:<session_id>`.
///
/// Uses `rfind(":ses_")` to split the path from the session ID because the
/// db path itself may contain colons (e.g. `C:\Users\...` on Windows).
/// This relies on the OpenCode convention that session IDs start with `ses_`.
pub(crate) fn parse_sqlite_source(source: &str) -> Option<(PathBuf, String)> {
    let rest = source.strip_prefix("sqlite:")?;
    let sep = rest.rfind(":ses_")?;
    let db_path = PathBuf::from(&rest[..sep]);
    let session_id = rest[sep + 1..].to_string();
    Some((db_path, session_id))
}

fn scan_sessions_sqlite() -> Vec<SessionMeta> {
    let db_path = crate::opencode_config::get_opencode_db_path();
    scan_sessions_sqlite_at(&db_path)
}

fn scan_sessions_sqlite_at(db_path: &Path) -> Vec<SessionMeta> {
    if !db_path.exists() {
        return Vec::new();
    }

    let conn = match Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let schema = detect_schema(&conn);
    let db_display = db_path.display().to_string();

    match schema {
        OpenCodeSchema::V1 => scan_sessions_sqlite_v1(&conn, &db_display),
        OpenCodeSchema::V2 => scan_sessions_sqlite_v2(&conn, &db_display),
    }
}

fn parse_sqlite_session_row(
    row: &rusqlite::Row<'_>,
    db_display: &str,
) -> rusqlite::Result<SessionMeta> {
    let session_id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let directory: String = row.get(2)?;
    let created: i64 = row.get(3)?;
    let updated: i64 = row.get(4)?;

    let display_title = if title.trim().is_empty() {
        path_basename(&directory)
    } else {
        Some(title)
    };
    Ok(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title: display_title.clone(),
        summary: display_title,
        project_dir: if directory.is_empty() {
            None
        } else {
            Some(directory)
        },
        created_at: Some(created),
        last_active_at: Some(updated),
        source_path: Some(format!("sqlite:{db_display}:{session_id}")),
        resume_command: session_resume_argument(&session_id)
            .map(|argument| format!("opencode -s {argument}")),
    })
}

fn scan_sessions_sqlite_v1(conn: &Connection, db_display: &str) -> Vec<SessionMeta> {
    let sql = "SELECT id, COALESCE(title, ''), directory, time_created, time_updated \
               FROM session ORDER BY time_updated DESC";

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let iter = match stmt.query_map([], |row| parse_sqlite_session_row(row, db_display)) {
        Ok(rows) => rows,
        Err(_) => return Vec::new(),
    };

    iter.flatten().collect()
}

fn scan_sessions_sqlite_v2(conn: &Connection, db_display: &str) -> Vec<SessionMeta> {
    let sql = "SELECT s.id, \
                      COALESCE(s.title, ''), \
                      s.directory, \
                      s.time_created, \
                      MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS last_active_at \
               FROM session_v2 s \
               LEFT JOIN session_message m ON m.session_id = s.id \
               GROUP BY s.id \
               ORDER BY last_active_at DESC";

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let iter = match stmt.query_map([], |row| parse_sqlite_session_row(row, db_display)) {
        Ok(rows) => rows,
        Err(_) => return Vec::new(),
    };

    let mut sessions: Vec<SessionMeta> = iter.flatten().collect();

    // Include V1 sessions for mixed V1/V2 databases (e.g. user tested 2.x beta then continued on 1.x)
    if sqlite_table_exists(conn, "session") {
        if let Some(marker_ts) = get_v2_migration_marker_ts(conn) {
            let v1_sql = "SELECT id, COALESCE(title, ''), directory, time_created, time_updated \
                          FROM session \
                          WHERE NOT EXISTS (SELECT 1 FROM session_v2 WHERE session_v2.id = session.id) \
                            AND time_updated > ?1 \
                          ORDER BY time_updated DESC";
            if let Ok(mut v1_stmt) = conn.prepare(v1_sql) {
                if let Ok(rows) =
                    v1_stmt.query_map([marker_ts], |row| parse_sqlite_session_row(row, db_display))
                {
                    sessions.extend(rows.flatten());
                    sessions.sort_by_key(|s| std::cmp::Reverse(s.last_active_at));
                }
            }
        }
    }

    sessions
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    // `path` is the message directory: storage/message/{sessionID}/
    if !path.is_dir() {
        return Err(format!("Message directory not found: {}", path.display()));
    }

    let storage = path
        .parent()
        .and_then(|p| p.parent())
        .ok_or_else(|| "Cannot determine storage root from message path".to_string())?;
    let storage = validate_storage_root(storage)?;
    let session_id = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "OpenCode message directory has no UTF-8 session ID".to_string())?;
    if !is_safe_storage_id(session_id) {
        return Err(format!("Invalid OpenCode session ID: {session_id:?}"));
    }
    let path = validate_message_source(&storage, path, session_id)?;

    let mut msg_files = Vec::new();
    collect_json_files_checked(&path, &mut msg_files)?;

    // (created_ts, message_id, message)
    let mut entries: Vec<(i64, String, SessionMessage)> = Vec::new();

    for msg_path in &msg_files {
        let Some(value) = read_json(msg_path) else {
            continue;
        };
        let Some(msg_id) = value.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !is_safe_storage_id(msg_id) {
            return Err(format!("Invalid OpenCode message ID: {msg_id:?}"));
        }
        let role = value
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let created_ts = value
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(parse_timestamp_to_ms)
            .unwrap_or(0);

        // storage/part/{messageID}/ 下的 part 文件；part id 按时间递增，按文件名排序即生成顺序
        let mut part_files = Vec::new();
        if let Some(part_dir) = validate_part_targets(&storage, &[msg_id.to_string()])?
            .into_iter()
            .next()
        {
            collect_json_files_checked(&part_dir, &mut part_files)?;
        }
        part_files.sort();
        let parts: Vec<(PartLocator, Value)> = part_files
            .iter()
            .filter_map(|part_path| {
                let part = read_json(part_path)?;
                let rel_path = part_path
                    .strip_prefix(&storage)
                    .ok()?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                Some((PartLocator::File { rel_path }, part))
            })
            .collect();

        let ts = (created_ts > 0).then_some(created_ts);
        let message = message_from_parts(role, Some(msg_id.to_string()), ts, &value, &parts);
        if message.is_empty() {
            continue;
        }
        entries.push((created_ts, msg_id.to_string(), message));
    }

    // Sort by created timestamp, then by (time-ordered) message id
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));

    let mut messages: Vec<SessionMessage> = entries.into_iter().map(|(_, _, m)| m).collect();
    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn read_json(path: &Path) -> Option<Value> {
    let data = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

/// Load messages from the OpenCode SQLite database for a given source reference.
///
/// Supports both V1 (`message` + `part` tables) and V2 (`session_message` table).
pub fn load_messages_sqlite(source: &str) -> Result<Vec<SessionMessage>, String> {
    let (db_path, session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid SQLite source reference: {source}"))?;

    let conn = Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Failed to open OpenCode database: {e}"))?;

    let schema = detect_schema(&conn);

    match schema {
        OpenCodeSchema::V1 => load_messages_sqlite_v1(&conn, &session_id),
        OpenCodeSchema::V2 => {
            // In a mixed V1/V2 database, load messages from whichever table the session actually lives in.
            let in_session_v2 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id = ?1)",
                    [&session_id],
                    |row| row.get(0),
                )
                .unwrap_or(false);

            if in_session_v2 {
                load_messages_sqlite_v2(&conn, &session_id)
            } else if sqlite_table_exists(&conn, "message") {
                load_messages_sqlite_v1(&conn, &session_id)
            } else {
                load_messages_sqlite_v2(&conn, &session_id)
            }
        }
    }
}

fn load_messages_sqlite_v1(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionMessage>, String> {
    let mut msg_stmt = conn
        .prepare(
            "SELECT id, time_created, data FROM message WHERE session_id = ?1 \
             ORDER BY time_created ASC, id ASC",
        )
        .map_err(|e| format!("Failed to prepare message query: {e}"))?;

    let msg_rows = msg_stmt
        .query_map([session_id], |row| {
            let id: String = row.get(0)?;
            let ts: i64 = row.get(1)?;
            let data: String = row.get(2)?;
            Ok((id, ts, data))
        })
        .map_err(|e| format!("Failed to query messages: {e}"))?;

    let mut part_stmt = conn
        .prepare(
            "SELECT id, message_id, data FROM part WHERE session_id = ?1 \
             ORDER BY time_created ASC, id ASC",
        )
        .map_err(|e| format!("Failed to prepare part query: {e}"))?;

    let part_rows = part_stmt
        .query_map([session_id], |row| {
            let part_id: String = row.get(0)?;
            let message_id: String = row.get(1)?;
            let data: String = row.get(2)?;
            Ok((part_id, message_id, data))
        })
        .map_err(|e| format!("Failed to query parts: {e}"))?;

    let mut parts_map: HashMap<String, Vec<(PartLocator, Value)>> = HashMap::new();
    for (part_id, message_id, data) in part_rows.flatten() {
        let Ok(part) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let locator = PartLocator::Sqlite {
            table: "part",
            id: part_id,
            base: String::new(),
        };
        parts_map
            .entry(message_id)
            .or_default()
            .push((locator, part));
    }

    let mut messages = Vec::new();
    for (msg_id, ts, data) in msg_rows.flatten() {
        let Ok(msg_value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = msg_value
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let parts = parts_map.remove(&msg_id).unwrap_or_default();
        let message = message_from_parts(role, Some(msg_id), Some(ts), &msg_value, &parts);
        if !message.is_empty() {
            messages.push(message);
        }
    }

    assign_turn_ids(&mut messages);
    Ok(messages)
}

type LocatedParts = Vec<(PartLocator, Value)>;

/// OpenCode 2.4 stores assistant parts under (message_id, ordinal). The table
/// can coexist with inline messages when the writer's part_rows flag changes.
fn load_v2_part_rows(
    conn: &Connection,
    session_id: &str,
) -> rusqlite::Result<HashMap<String, LocatedParts>> {
    let mut by_message = HashMap::<String, Vec<_>>::new();
    if !sqlite_table_exists(conn, "session_part") {
        return Ok(by_message);
    }

    let mut stmt = conn.prepare(
        "SELECT message_id, ordinal, type, call_id, data FROM session_part
         WHERE session_id = ?1 ORDER BY message_id, ordinal",
    )?;
    let mut rows = stmt.query([session_id])?;
    while let Some(row) = rows.next()? {
        let message_id: String = row.get(0)?;
        let ordinal: i64 = row.get(1)?;
        let data: String = row.get(4)?;
        let Ok(Value::Object(mut part)) = serde_json::from_str(&data) else {
            continue;
        };
        let part_type: String = row.get(2)?;
        if part_type == "tool" && !part.contains_key("id") {
            if let Some(call_id) = row.get::<_, Option<String>>(3)? {
                part.insert("id".into(), call_id.into());
            }
        }
        part.insert("type".into(), part_type.into());
        let locator = PartLocator::Sqlite {
            table: "session_part",
            id: format!("{message_id}:{ordinal}"),
            base: String::new(),
        };
        by_message
            .entry(message_id)
            .or_default()
            .push((locator, Value::Object(part)));
    }
    Ok(by_message)
}

/// OpenCode reads ordered rows before the inline tail. Discount copies across
/// the two stores one for one so repeated parts within either store survive.
fn merge_v2_parts(rows: &mut LocatedParts, mut inline: LocatedParts) {
    if inline.is_empty() {
        return;
    }
    let mut copies = HashMap::new();
    for (_, part) in rows.iter() {
        *copies.entry(part).or_insert(0usize) += 1;
    }
    inline.retain(|(_, part)| match copies.get_mut(part) {
        Some(remaining) if *remaining > 0 => {
            *remaining -= 1;
            false
        }
        _ => true,
    });
    rows.append(&mut inline);
}

fn load_messages_sqlite_v2(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionMessage>, String> {
    // Read both tables at one snapshot while OpenCode is moving inline parts to rows.
    let conn = conn
        .unchecked_transaction()
        .map_err(|e| format!("Failed to start V2 message read: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, type, time_created, data \
             FROM session_message \
             WHERE session_id = ?1 \
             ORDER BY seq ASC, rowid ASC",
        )
        .map_err(|e| format!("Failed to prepare V2 message query: {e}"))?;

    let rows = stmt
        .query_map([session_id], |row| {
            let id: String = row.get(0)?;
            let msg_type: String = row.get(1)?;
            let ts: i64 = row.get(2)?;
            let data: String = row.get(3)?;
            Ok((id, msg_type, ts, data))
        })
        .map_err(|e| format!("Failed to query V2 messages: {e}"))?;

    let mut part_rows = load_v2_part_rows(&conn, session_id)
        .map_err(|e| format!("Failed to read V2 session parts: {e}"))?;
    let mut messages = Vec::new();
    for (row_id, msg_type, ts, data) in rows.flatten() {
        let Ok(msg_value) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if !matches!(msg_type.as_str(), "user" | "assistant" | "system") {
            continue;
        }

        // user 优先取 `text`；其余取 `content[]`（结构同 v1 parts），最后退回 `text`
        let text_part = |text: &str| {
            (
                PartLocator::Sqlite {
                    table: "session_message",
                    id: row_id.clone(),
                    base: String::new(),
                },
                serde_json::json!({ "type": "text", "text": text }),
            )
        };
        let parts: Vec<(PartLocator, Value)> = match (
            msg_type.as_str(),
            msg_value.get("text").and_then(Value::as_str),
            msg_value.get("content"),
        ) {
            ("user" | "system", Some(text), _) => vec![text_part(text)],
            (_, _, Some(Value::Array(items))) if msg_type != "system" => items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    (
                        PartLocator::Sqlite {
                            table: "session_message",
                            id: row_id.clone(),
                            base: format!("/content/{i}"),
                        },
                        item.clone(),
                    )
                })
                .collect(),
            (_, _, Some(Value::String(text))) if msg_type == "user" => vec![text_part(text)],
            (_, Some(text), _) => vec![text_part(text)],
            _ => Vec::new(),
        };

        let parts = if let Some(mut rows) = part_rows.remove(&row_id) {
            merge_v2_parts(&mut rows, parts);
            rows
        } else {
            parts
        };

        let message = message_from_parts(
            &msg_type,
            Some(row_id.clone()),
            Some(ts),
            &msg_value,
            &parts,
        );
        if !message.is_empty() {
            messages.push(message);
        }
    }

    assign_turn_ids(&mut messages);
    Ok(messages)
}

pub fn delete_session(storage: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    if !is_safe_storage_id(session_id) {
        return Err(format!(
            "Invalid OpenCode session ID for deletion: {session_id:?}"
        ));
    }

    let storage = validate_storage_root(storage)?;
    let path = validate_message_source(&storage, path, session_id)?;

    if path.file_name().and_then(|name| name.to_str()) != Some(session_id) {
        return Err(format!(
            "OpenCode session path does not match session ID: expected {session_id}, found {}",
            path.display()
        ));
    }

    let mut message_files = Vec::new();
    collect_json_files_checked(&path, &mut message_files)?;

    let mut message_ids = HashSet::new();
    for message_path in &message_files {
        let data = match std::fs::read_to_string(message_path) {
            Ok(data) => data,
            Err(_) => continue,
        };
        let value: Value = match serde_json::from_str(&data) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if let Some(message_id) = value.get("id").and_then(Value::as_str) {
            if !is_safe_storage_id(message_id) {
                return Err(format!(
                    "Invalid OpenCode message ID for deletion: {message_id:?}"
                ));
            }
            message_ids.insert(message_id.to_string());
        }
    }

    let mut message_ids = message_ids.into_iter().collect::<Vec<_>>();
    message_ids.sort_unstable();

    // Resolve and validate every derived target before the first mutation. A
    // malformed later message must not turn deletion into a partial operation.
    let part_dirs = validate_part_targets(&storage, &message_ids)?;
    let session_diff_path = validate_optional_file_target(
        &storage,
        "session_diff",
        &format!("{session_id}.json"),
        "OpenCode session diff",
    )?;
    let session_file = find_session_file(&storage, session_id)?;

    for part_dir in &part_dirs {
        remove_dir_all_if_exists(part_dir).map_err(|e| {
            format!(
                "Failed to delete OpenCode part directory {}: {e}",
                part_dir.display()
            )
        })?;
    }

    if let Some(session_diff_path) = session_diff_path {
        remove_file_if_exists(&session_diff_path).map_err(|e| {
            format!(
                "Failed to delete OpenCode session diff {}: {e}",
                session_diff_path.display()
            )
        })?;
    }

    remove_dir_all_if_exists(&path).map_err(|e| {
        format!(
            "Failed to delete OpenCode message directory {}: {e}",
            path.display()
        )
    })?;

    if let Some(session_file) = session_file {
        remove_file_if_exists(&session_file).map_err(|e| {
            format!(
                "Failed to delete OpenCode session file {}: {e}",
                session_file.display()
            )
        })?;
    }

    Ok(true)
}

/// Delete a session from the OpenCode SQLite database.
pub fn delete_session_sqlite(session_id: &str, source: &str) -> Result<bool, String> {
    delete_session_sqlite_at(
        session_id,
        source,
        &crate::opencode_config::get_opencode_db_path(),
    )
}

fn delete_session_sqlite_at(
    session_id: &str,
    source: &str,
    expected_db_path: &Path,
) -> Result<bool, String> {
    let (db_path, ref_session_id) = parse_sqlite_source(source)
        .ok_or_else(|| format!("Invalid SQLite source reference: {source}"))?;
    let db_path = db_path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize SQLite database path: {e}"))?;
    let expected_db_path = expected_db_path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize expected OpenCode database path: {e}"))?;

    if ref_session_id != session_id {
        return Err(format!(
            "OpenCode SQLite session ID mismatch: expected {session_id}, found {ref_session_id}"
        ));
    }
    if db_path != expected_db_path {
        return Err("SQLite path does not match expected OpenCode database".to_string());
    }

    let conn =
        Connection::open(&db_path).map_err(|e| format!("Failed to open OpenCode database: {e}"))?;

    let schema = detect_schema(&conn);

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("Failed to begin transaction: {e}"))?;

    let deleted = match schema {
        OpenCodeSchema::V2 => {
            if sqlite_table_exists(&tx, "session_part") {
                tx.execute(
                    "DELETE FROM session_part WHERE session_id = ?1",
                    [session_id],
                )
                .map_err(|e| format!("Failed to delete OpenCode V2 parts: {e}"))?;
            }
            tx.execute(
                "DELETE FROM session_message WHERE session_id = ?1",
                [session_id],
            )
            .map_err(|e| format!("Failed to delete OpenCode V2 messages: {e}"))?;

            // Best-effort cleanup of auxiliary V2 tables whose schema may evolve
            for child in [
                "session_pending",
                "session_inbox",
                "instruction_entry",
                "instruction_state",
            ] {
                if sqlite_table_exists(&tx, child) {
                    let _ = tx.execute(
                        &format!("DELETE FROM {child} WHERE session_id = ?1"),
                        [session_id],
                    );
                }
            }
            if sqlite_table_exists(&tx, "event_sequence") {
                let _ = tx.execute(
                    "DELETE FROM event_sequence WHERE aggregate_id = ?1",
                    [session_id],
                );
            }
            let mut deleted_count = tx
                .execute("DELETE FROM session_v2 WHERE id = ?1", [session_id])
                .map_err(|e| format!("Failed to delete OpenCode V2 session: {e}"))?;

            // Also clean up legacy V1 tables if present (for mixed databases or migrated sessions)
            if sqlite_table_exists(&tx, "session") {
                if sqlite_table_exists(&tx, "part") {
                    tx.execute("DELETE FROM part WHERE session_id = ?1", [session_id])
                        .map_err(|e| format!("Failed to delete OpenCode parts: {e}"))?;
                }
                if sqlite_table_exists(&tx, "message") {
                    tx.execute("DELETE FROM message WHERE session_id = ?1", [session_id])
                        .map_err(|e| format!("Failed to delete OpenCode messages: {e}"))?;
                }
                let v1_deleted = tx
                    .execute("DELETE FROM session WHERE id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode legacy session: {e}"))?;
                deleted_count += v1_deleted;
            }

            deleted_count
        }
        OpenCodeSchema::V1 => {
            if sqlite_table_exists(&tx, "part") {
                tx.execute("DELETE FROM part WHERE session_id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode parts: {e}"))?;
            }
            if sqlite_table_exists(&tx, "message") {
                tx.execute("DELETE FROM message WHERE session_id = ?1", [session_id])
                    .map_err(|e| format!("Failed to delete OpenCode messages: {e}"))?;
            }
            tx.execute("DELETE FROM session WHERE id = ?1", [session_id])
                .map_err(|e| format!("Failed to delete OpenCode session: {e}"))?
        }
    };

    tx.commit()
        .map_err(|e| format!("Failed to commit session deletion: {e}"))?;

    Ok(deleted > 0)
}

fn parse_session(storage: &Path, path: &Path) -> Option<SessionMeta> {
    let data = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&data).ok()?;

    let session_id = value.get("id").and_then(Value::as_str)?.to_string();
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let directory = value
        .get("directory")
        .and_then(Value::as_str)
        .map(|s| s.to_string());

    let created_at = value
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(parse_timestamp_to_ms);
    let updated_at = value
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(parse_timestamp_to_ms);

    // Derive title from directory basename if no explicit title
    let has_title = title.is_some();
    let display_title = title.or_else(|| {
        directory
            .as_deref()
            .and_then(path_basename)
            .map(|s| s.to_string())
    });

    let safe_session_id = is_safe_storage_id(&session_id);
    let source_path = safe_session_id.then(|| {
        storage
            .join("message")
            .join(&session_id)
            .to_string_lossy()
            .to_string()
    });

    // Skip expensive I/O if title already available from session JSON
    let summary = if has_title {
        display_title.clone()
    } else if !safe_session_id {
        None
    } else {
        get_first_user_summary(storage, &session_id)
    };

    Some(SessionMeta {
        provider_id: PROVIDER_ID.to_string(),
        session_id: session_id.clone(),
        title: display_title,
        summary,
        project_dir: directory,
        created_at,
        last_active_at: updated_at.or(created_at),
        source_path,
        resume_command: session_resume_argument(&session_id)
            .map(|argument| format!("opencode -s {argument}")),
    })
}

/// Read the first user message's first text part to use as summary.
fn get_first_user_summary(storage: &Path, session_id: &str) -> Option<String> {
    if !is_safe_storage_id(session_id) {
        return None;
    }
    let msg_dir = storage.join("message").join(session_id);
    let messages = load_messages(&msg_dir).ok()?;
    let first_user = messages
        .iter()
        .find(|message| message.role == "user" && !message.content.trim().is_empty())?;
    Some(truncate_summary(&first_user.content, 160))
}

fn is_safe_storage_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn validate_storage_root(storage: &Path) -> Result<PathBuf, String> {
    let canonical = storage
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize OpenCode storage root: {e}"))?;
    let metadata = std::fs::metadata(&canonical)
        .map_err(|e| format!("Failed to inspect OpenCode storage root: {e}"))?;
    if !metadata.is_dir() {
        return Err("OpenCode storage root is not a directory".to_string());
    }
    Ok(canonical)
}

fn validate_directory_root(
    storage: &Path,
    name: &str,
    label: &str,
) -> Result<Option<PathBuf>, String> {
    let path = storage.join(name);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Failed to inspect {label} root: {error}")),
    };
    if metadata.file_type().is_symlink() {
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("Failed to resolve {label} root {}: {e}", path.display()))?;
        if canonical != storage && !canonical.starts_with(storage) {
            return Err(format!("{label} root is outside OpenCode storage"));
        }
        return Ok(Some(canonical));
    }
    if !metadata.is_dir() {
        return Err(format!("{label} root is not a directory"));
    }

    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize {label} root: {e}"))?;
    if canonical == storage || !canonical.starts_with(storage) {
        return Err(format!("{label} root is outside OpenCode storage"));
    }
    Ok(Some(canonical))
}

fn validate_message_source(
    storage: &Path,
    path: &Path,
    session_id: &str,
) -> Result<PathBuf, String> {
    let message_root = validate_directory_root(storage, "message", "OpenCode message")?
        .ok_or_else(|| "OpenCode message root does not exist".to_string())?;
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Failed to inspect OpenCode message directory: {e}"))?;
    if metadata.file_type().is_symlink() {
        let canonical = path.canonicalize().map_err(|e| {
            format!(
                "Failed to resolve OpenCode message directory {}: {e}",
                path.display()
            )
        })?;
        if !canonical.starts_with(&message_root) {
            return Err(format!(
                "OpenCode message directory is outside its session slot: {}",
                path.display()
            ));
        }
        return Ok(canonical);
    }
    if !metadata.is_dir() {
        return Err("OpenCode message source is not a directory".to_string());
    }

    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize OpenCode message directory: {e}"))?;
    if canonical.parent() != Some(message_root.as_path())
        || canonical.file_name().and_then(|name| name.to_str()) != Some(session_id)
    {
        return Err(format!(
            "OpenCode message directory is outside its session slot: {}",
            path.display()
        ));
    }
    Ok(canonical)
}

fn collect_json_files_checked(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(root).map_err(|e| {
        format!(
            "Failed to read OpenCode storage directory {}: {e}",
            root.display()
        )
    })?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to inspect OpenCode message entry: {e}"))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| {
            format!(
                "Failed to inspect OpenCode message entry {}: {e}",
                path.display()
            )
        })?;
        if file_type.is_symlink() {
            let canonical = path.canonicalize().map_err(|e| {
                format!(
                    "Failed to resolve OpenCode message entry {}: {e}",
                    path.display()
                )
            })?;
            if !canonical.starts_with(root) {
                return Err(format!(
                    "OpenCode message entry is outside its storage root: {}",
                    path.display()
                ));
            }
            let resolved = std::fs::metadata(&canonical).map_err(|e| {
                format!(
                    "Failed to inspect OpenCode message entry {}: {e}",
                    canonical.display()
                )
            })?;
            if resolved.is_dir() {
                collect_json_files_checked(&canonical, files)?;
            } else if resolved.is_file()
                && canonical
                    .extension()
                    .and_then(|extension| extension.to_str())
                    == Some("json")
            {
                files.push(canonical);
            }
            continue;
        }
        if file_type.is_dir() {
            collect_json_files_checked(&path, files)?;
        } else if file_type.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("json")
        {
            files.push(path);
        }
    }
    Ok(())
}

fn validate_part_targets(storage: &Path, message_ids: &[String]) -> Result<Vec<PathBuf>, String> {
    let Some(part_root) = validate_directory_root(storage, "part", "OpenCode part")? else {
        return Ok(Vec::new());
    };
    let mut targets = Vec::new();

    for message_id in message_ids {
        let target = part_root.join(message_id);
        let metadata = match std::fs::symlink_metadata(&target) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!(
                    "Failed to inspect OpenCode part directory {}: {error}",
                    target.display()
                ));
            }
        };
        if metadata.file_type().is_symlink() {
            let canonical = target.canonicalize().map_err(|e| {
                format!(
                    "Failed to resolve OpenCode part directory {}: {e}",
                    target.display()
                )
            })?;
            if !canonical.starts_with(&part_root) {
                return Err(format!(
                    "OpenCode part directory is outside the part root: {}",
                    target.display()
                ));
            }
            targets.push(canonical);
            continue;
        }
        if !metadata.is_dir() {
            return Err(format!(
                "OpenCode part target is not a directory: {}",
                target.display()
            ));
        }

        let canonical = target.canonicalize().map_err(|e| {
            format!(
                "Failed to canonicalize OpenCode part directory {}: {e}",
                target.display()
            )
        })?;
        if !canonical.starts_with(&part_root) || canonical.parent() != Some(part_root.as_path()) {
            return Err(format!(
                "OpenCode part directory is outside the part root: {}",
                target.display()
            ));
        }
        targets.push(canonical);
    }
    Ok(targets)
}

fn validate_optional_file_target(
    storage: &Path,
    root_name: &str,
    filename: &str,
    label: &str,
) -> Result<Option<PathBuf>, String> {
    let Some(root) = validate_directory_root(storage, root_name, label)? else {
        return Ok(None);
    };
    let target = root.join(filename);
    let metadata = match std::fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Failed to inspect {label} target: {error}")),
    };
    if metadata.file_type().is_symlink() {
        let canonical = target
            .canonicalize()
            .map_err(|e| format!("Failed to resolve {label} target {}: {e}", target.display()))?;
        if canonical.parent() != Some(root.as_path()) {
            return Err(format!("{label} target is outside its storage root"));
        }
        return Ok(Some(canonical));
    }
    if !metadata.is_file() {
        return Err(format!("{label} target is not a file"));
    }
    let canonical = target
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize {label} target: {e}"))?;
    if canonical.parent() != Some(root.as_path()) {
        return Err(format!("{label} target is outside its storage root"));
    }
    Ok(Some(canonical))
}

fn find_session_file(storage: &Path, session_id: &str) -> Result<Option<PathBuf>, String> {
    let Some(session_root) = validate_directory_root(storage, "session", "OpenCode session")?
    else {
        return Ok(None);
    };
    let expected = format!("{session_id}.json");
    find_session_file_in_root(&session_root, &session_root, &expected)
}

fn find_session_file_in_root(
    root: &Path,
    current: &Path,
    expected: &str,
) -> Result<Option<PathBuf>, String> {
    let entries = std::fs::read_dir(current).map_err(|e| {
        format!(
            "Failed to read OpenCode session directory {}: {e}",
            current.display()
        )
    })?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to inspect OpenCode session entry: {e}"))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| {
            format!(
                "Failed to inspect OpenCode session entry {}: {e}",
                path.display()
            )
        })?;
        if file_type.is_symlink() {
            let canonical = path.canonicalize().map_err(|e| {
                format!(
                    "Failed to resolve OpenCode session entry {}: {e}",
                    path.display()
                )
            })?;
            if !canonical.starts_with(root) {
                return Err(format!(
                    "OpenCode session entry is outside its storage root: {}",
                    path.display()
                ));
            }
            if canonical.is_dir() {
                if let Some(found) = find_session_file_in_root(root, &canonical, expected)? {
                    return Ok(Some(found));
                }
            } else if canonical.is_file()
                && canonical.file_name().and_then(|name| name.to_str()) == Some(expected)
            {
                return Ok(Some(canonical));
            }
            continue;
        }
        if file_type.is_dir() {
            if let Some(found) = find_session_file_in_root(root, &path, expected)? {
                return Ok(Some(found));
            }
        } else if file_type.is_file()
            && path.file_name().and_then(|name| name.to_str()) == Some(expected)
        {
            let canonical = path.canonicalize().map_err(|e| {
                format!(
                    "Failed to canonicalize OpenCode session file {}: {e}",
                    path.display()
                )
            })?;
            if !canonical.starts_with(root) {
                return Err(format!(
                    "OpenCode session file is outside its storage root: {}",
                    path.display()
                ));
            }
            return Ok(Some(canonical));
        }
    }
    Ok(None)
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn remove_dir_all_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests;
