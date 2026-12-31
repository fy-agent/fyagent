#![cfg(test)]
use super::*;

use rusqlite::Connection;

use tempfile::tempdir;

fn create_sqlite_schema(conn: &Connection) {
    conn.execute_batch(
        "
            PRAGMA foreign_keys = ON;
            CREATE TABLE session (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                directory TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session(id) ON DELETE CASCADE
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session(id) ON DELETE CASCADE,
                FOREIGN KEY(message_id) REFERENCES message(id) ON DELETE CASCADE
            );
            ",
    )
    .expect("create sqlite schema");
}

fn write_file_session_message(
    storage: &Path,
    session_id: &str,
    filename: &str,
    message_id: &str,
) -> PathBuf {
    let message_dir = storage.join("message").join(session_id);
    std::fs::create_dir_all(&message_dir).expect("create message dir");
    std::fs::write(
        message_dir.join(filename),
        serde_json::json!({ "id": message_id, "role": "user" }).to_string(),
    )
    .expect("write message");
    message_dir
}

fn create_sqlite_schema_v2(conn: &Connection) {
    conn.execute_batch(
        "
            PRAGMA foreign_keys = ON;
            CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                title TEXT,
                directory TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE session_message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                type TEXT NOT NULL,
                seq INTEGER NOT NULL,
                data TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL,
                FOREIGN KEY(session_id) REFERENCES session_v2(id) ON DELETE CASCADE
            );
            ",
    )
    .expect("create v2 sqlite schema");
}

mod delete;
mod delete_cases;
