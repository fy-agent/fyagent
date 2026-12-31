//! MCP 服务器数据访问对象
//!
//! 提供 MCP 服务器的 CRUD 操作。

use crate::app_config::{AppType, McpApps, McpServer, McpTargetId};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::mcp::McpImportCounts;
use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{BTreeMap, HashSet};

// Stable, credential-free provenance fits the existing portable settings store.
// It is written in the same source transaction as the row/assignment changes.
const MCP_SOURCE_PREFIX: &str = "mcp_import_sources_v1:";

fn decode_import_sources(value: &str) -> Result<Vec<McpTargetId>, AppError> {
    let sources: Vec<McpTargetId> =
        serde_json::from_str(value).map_err(|_| AppError::Database("MCP 来源记录无效".into()))?;
    if sources
        .iter()
        .enumerate()
        .any(|(index, source)| sources[..index].contains(source))
    {
        return Err(AppError::Database("MCP 来源记录无效".into()));
    }
    Ok(sources)
}

fn record_import_source_on(
    conn: &Connection,
    id: &str,
    target: McpTargetId,
) -> Result<(), AppError> {
    let key = format!("{MCP_SOURCE_PREFIX}{id}");
    let stored: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|error| AppError::Database(error.to_string()))?;
    let mut sources: Vec<McpTargetId> = match stored {
        Some(value) => decode_import_sources(&value)?,
        None => Vec::new(),
    };
    if !sources.contains(&target) {
        sources.push(target);
        let value = serde_json::to_string(&sources)
            .map_err(|_| AppError::Database("无法保存 MCP 来源记录".into()))?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(|error| AppError::Database(error.to_string()))?;
    }
    Ok(())
}

const MCP_SERVER_SELECT: &str =
    "SELECT id, name, server_config, description, homepage, docs, tags, enabled_claude, enabled_codex, enabled_gemini, enabled_grokbuild, enabled_opencode, enabled_hermes, enabled_workbuddy, enabled_qoderwork, enabled_trae_work FROM mcp_servers";
const MCP_SERVER_UPSERT: &str = "INSERT OR REPLACE INTO mcp_servers (
    id, name, server_config, description, homepage, docs, tags,
    enabled_claude, enabled_codex, enabled_gemini, enabled_grokbuild, enabled_opencode, enabled_hermes, enabled_workbuddy, enabled_qoderwork, enabled_trae_work
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)";

fn mcp_target_column(target: &McpTargetId) -> &'static str {
    match target {
        McpTargetId::Claude => "enabled_claude",
        McpTargetId::Codex => "enabled_codex",
        McpTargetId::Gemini => "enabled_gemini",
        McpTargetId::GrokBuild => "enabled_grokbuild",
        McpTargetId::OpenCode => "enabled_opencode",
        McpTargetId::Hermes => "enabled_hermes",
        McpTargetId::WorkBuddy => "enabled_workbuddy",
        McpTargetId::QoderWork => "enabled_qoderwork",
        McpTargetId::TraeWork => "enabled_trae_work",
    }
}

pub(in crate::database) fn save_mcp_server_on(
    conn: &Connection,
    server: &McpServer,
) -> Result<(), AppError> {
    let server_config = serde_json::to_string(&server.server)
        .map_err(|e| AppError::Database(format!("Failed to serialize server config: {e}")))?;
    let tags = serde_json::to_string(&server.tags)
        .map_err(|e| AppError::Database(format!("Failed to serialize tags: {e}")))?;

    conn.execute(
        MCP_SERVER_UPSERT,
        params![
            server.id,
            server.name,
            server_config,
            server.description,
            server.homepage,
            server.docs,
            tags,
            server.apps.claude,
            server.apps.codex,
            server.apps.gemini,
            server.apps.grokbuild,
            server.apps.opencode,
            server.apps.hermes,
            server.apps.workbuddy,
            server.apps.qoderwork,
            server.apps.trae_work,
        ],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

// Serde data errors can contain credentials; retain only safe diagnostics.
#[derive(Debug)]
struct McpJsonError {
    column: &'static str,
    line: usize,
    offset: usize,
    category: serde_json::error::Category,
}

impl std::fmt::Display for McpJsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {:?} JSON error at line {} column {}",
            self.column, self.category, self.line, self.offset
        )
    }
}
impl std::error::Error for McpJsonError {}

fn mcp_json_error(index: usize, column: &'static str, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        Box::new(McpJsonError {
            column,
            line: error.line(),
            offset: error.column(),
            category: error.classify(),
        }),
    )
}

fn row_to_mcp_server(row: &Row<'_>) -> rusqlite::Result<(String, McpServer)> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let server_config_str: String = row.get(2)?;
    let description: Option<String> = row.get(3)?;
    let homepage: Option<String> = row.get(4)?;
    let docs: Option<String> = row.get(5)?;
    let tags_str: String = row.get(6)?;
    let enabled_claude: bool = row.get(7)?;
    let enabled_codex: bool = row.get(8)?;
    let enabled_gemini: bool = row.get(9)?;
    let enabled_grokbuild: bool = row.get(10)?;
    let enabled_opencode: bool = row.get(11)?;
    let enabled_hermes: bool = row.get(12)?;
    let enabled_workbuddy: bool = row.get(13)?;
    let enabled_qoderwork: bool = row.get(14)?;
    let enabled_trae_work: bool = row.get(15)?;

    let server = serde_json::from_str(&server_config_str)
        .map_err(|error| mcp_json_error(2, "server_config", error))?;
    let tags = serde_json::from_str(&tags_str).map_err(|error| mcp_json_error(6, "tags", error))?;

    Ok((
        id.clone(),
        McpServer {
            id,
            name,
            server,
            apps: McpApps {
                claude: enabled_claude,
                codex: enabled_codex,
                gemini: enabled_gemini,
                grokbuild: enabled_grokbuild,
                opencode: enabled_opencode,
                hermes: enabled_hermes,
                workbuddy: enabled_workbuddy,
                qoderwork: enabled_qoderwork,
                trae_work: enabled_trae_work,
            },
            description,
            homepage,
            docs,
            tags,
        },
    ))
}

pub(crate) struct McpCatalogue {
    pub servers: IndexMap<String, McpServer>,
    pub sources: IndexMap<String, Vec<McpTargetId>>,
    pub preferences: BTreeMap<String, String>,
}

// Keep the original pair byte-compatible when there are no preferences.
// The optional third member includes disabled markers as well as selected targets.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct McpImage(
    pub Option<McpServer>,
    pub Option<Vec<McpTargetId>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub BTreeMap<String, String>,
);

fn check_new_mcp_server(conn: &Connection, server: &McpServer) -> Result<(), AppError> {
    let normalized = |s: &str| s.trim().to_lowercase();
    let id = normalized(&server.id);
    let name = normalized(&server.name);
    let mut read = conn.prepare("SELECT id, name FROM mcp_servers")?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        if normalized(&row.get::<_, String>(0)?) == id
            || normalized(&row.get::<_, String>(1)?) == name
        {
            return Err(AppError::Conflict("同名服务已存在，请重新选择".into()));
        }
    }
    Ok(())
}

fn read_mcp_image(conn: &Connection, id: &str) -> Result<McpImage, AppError> {
    let server = conn
        .query_row(&format!("{MCP_SERVER_SELECT} WHERE id=?1"), [id], |row| {
            row_to_mcp_server(row).map(|v| v.1)
        })
        .optional()?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [format!("{MCP_SOURCE_PREFIX}{id}")],
            |row| row.get(0),
        )
        .optional()?;
    Ok(McpImage(
        server,
        raw.as_deref().map(decode_import_sources).transpose()?,
        Database::read_assignment_preferences_on(conn, false, id)?,
    ))
}

impl Database {
    pub(crate) fn check_new_mcp_server(&self, server: &McpServer) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        check_new_mcp_server(&conn, server)
    }

    pub(crate) fn mcp_image(&self, id: &str) -> Result<McpImage, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let image = read_mcp_image(&tx, id)?;
        tx.commit()?;
        Ok(image)
    }

    // Resolve only the sealed locator under one read transaction. Missing
    // servers can still have source metadata or disabled target preferences.
    pub(crate) fn review_mcp_image(
        &self,
        matches: impl Fn(&str) -> bool,
        preferences: &[String],
    ) -> Result<McpImage, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let mut find = tx.prepare(
            "SELECT id FROM mcp_servers UNION SELECT substr(key,length(?1)+1) FROM settings
             WHERE substr(key,1,length(?1))=?1",
        )?;
        let mut ids = find.query([MCP_SOURCE_PREFIX])?;
        while let Some(row) = ids.next()? {
            let id: String = row.get(0)?;
            if matches(&id) {
                return read_mcp_image(&tx, &id);
            }
        }
        let mut orphaned = BTreeMap::new();
        let mut read = tx.prepare("SELECT value FROM settings WHERE key=?1")?;
        for key in preferences {
            if !key.starts_with("assignment_pref_v1:") {
                return Err(AppError::Config("snapshot_image_invalid".into()));
            }
            if let Some(value) = read.query_row([key], |r| r.get(0)).optional()? {
                orphaned.insert(key.clone(), value);
            }
        }
        Ok(McpImage(None, None, orphaned))
    }

    // A delete also removes import provenance. Restore both under one
    // compare-and-swap, so a same-ID reimport cannot inherit a stale source.
    pub(crate) fn swap_mcp_image(
        &self,
        id: &str,
        before: &McpImage,
        after: &McpImage,
        create_only: bool,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let verify = |expected: &McpImage| -> Result<(), AppError> {
            if serde_json::json!(read_mcp_image(&tx, id)?) != serde_json::json!(expected) {
                return Err(AppError::Conflict("MCP 服务库".into()));
            }
            Ok(())
        };
        verify(before)?;
        if create_only {
            let server = after
                .0
                .as_ref()
                .ok_or_else(|| AppError::Config("snapshot_image_invalid".into()))?;
            check_new_mcp_server(&tx, server)?;
        }
        match &after.0 {
            Some(server) if server.id == id => save_mcp_server_on(&tx, server)?,
            None => {
                tx.execute("DELETE FROM mcp_servers WHERE id=?1", [id])?;
            }
            _ => return Err(AppError::Config("snapshot_image_invalid".into())),
        }
        if before.1 != after.1 {
            let key = format!("{MCP_SOURCE_PREFIX}{id}");
            if let Some(sources) = &after.1 {
                tx.execute(
                    "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
                    params![key, serde_json::json!(sources).to_string()],
                )?;
            } else {
                tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
            }
        }
        if before.2 != after.2 {
            Self::replace_assignment_preferences_on(&tx, false, id, &after.2)?;
        }
        verify(after)?;
        tx.commit()?;
        Ok(())
    }

    // Hold a single SQLite snapshot even if another connection replaces an
    // ID between reading its provenance, pending preferences and definition.
    pub(crate) fn mcp_catalogue(&self) -> Result<McpCatalogue, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let sources = Self::mcp_import_sources_on(&tx)?;
        let preferences = Self::all_assignment_preferences_on(&tx)?;
        let servers = Self::all_mcp_servers_on(&tx)?;
        tx.commit()?;
        Ok(McpCatalogue {
            servers,
            sources,
            preferences,
        })
    }

    #[cfg(test)]
    pub(crate) fn get_mcp_import_sources(
        &self,
    ) -> Result<IndexMap<String, Vec<McpTargetId>>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::mcp_import_sources_on(&conn)
    }

    fn mcp_import_sources_on(
        conn: &Connection,
    ) -> Result<IndexMap<String, Vec<McpTargetId>>, AppError> {
        let mut statement = conn
            .prepare("SELECT key, value FROM settings WHERE key GLOB 'mcp_import_sources_v1:*' ORDER BY key")
            .map_err(|error| AppError::Database(error.to_string()))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| AppError::Database(error.to_string()))?;
        let mut result = IndexMap::new();
        for row in rows {
            let (key, value) = row.map_err(|error| AppError::Database(error.to_string()))?;
            let sources = match decode_import_sources(&value) {
                Ok(sources) => sources,
                Err(_) => {
                    // Unknown/corrupt provenance is not authority to invent a
                    // source. Keep the original bytes; a later import refuses it.
                    log::warn!("MCP provenance is unreadable; source remains unrecorded");
                    continue;
                }
            };
            if let Some(id) = key.strip_prefix(MCP_SOURCE_PREFIX) {
                result.insert(id.to_string(), sources);
            }
        }
        Ok(result)
    }

    pub(crate) fn get_mcp_server(&self, id: &str) -> Result<Option<McpServer>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            &format!("{MCP_SERVER_SELECT} WHERE id = ?1"),
            params![id],
            |row| row_to_mcp_server(row).map(|(_, server)| server),
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 获取所有 MCP 服务器
    pub fn get_all_mcp_servers(&self) -> Result<IndexMap<String, McpServer>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::all_mcp_servers_on(&conn)
    }

    fn all_mcp_servers_on(conn: &Connection) -> Result<IndexMap<String, McpServer>, AppError> {
        let mut stmt = conn
            .prepare(&format!("{MCP_SERVER_SELECT} ORDER BY name ASC, id ASC"))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let server_iter = stmt
            .query_map([], row_to_mcp_server)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut servers = IndexMap::new();
        for server_res in server_iter {
            let (id, server) = server_res.map_err(|e| AppError::Database(e.to_string()))?;
            servers.insert(id, server);
        }
        Ok(servers)
    }

    /// Atomically update one application's flag and return the authoritative row.
    ///
    /// The update and read share the same connection lock, so concurrent toggles
    /// for different applications cannot overwrite one another through a stale
    /// whole-row snapshot.
    pub fn update_mcp_server_app_enabled(
        &self,
        id: &str,
        app: &AppType,
        enabled: bool,
    ) -> Result<Option<McpServer>, AppError> {
        match McpTargetId::try_from(app) {
            Ok(target) => self.update_mcp_server_target_enabled(id, &target, enabled),
            Err(_) => self.get_mcp_server(id),
        }
    }

    pub fn update_mcp_server_target_enabled(
        &self,
        id: &str,
        target: &McpTargetId,
        enabled: bool,
    ) -> Result<Option<McpServer>, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let column = mcp_target_column(target);
        let sql = format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2");
        let affected = tx
            .execute(&sql, params![enabled, id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        if affected == 0 {
            return Ok(None);
        }

        let server = tx
            .query_row(
                &format!("{MCP_SERVER_SELECT} WHERE id = ?1"),
                params![id],
                |row| row_to_mcp_server(row).map(|(_, server)| server),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(server)
    }

    /// Compare and change only the selected target flags, all or none.
    pub(crate) fn change_mcp_assignment_flags(
        &self,
        changes: &[(McpTargetId, &str, bool, bool)],
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        for &(target, id, before, after) in changes {
            let column = mcp_target_column(&target);
            let sql =
                format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2 AND {column} = ?3");
            if tx.execute(&sql, params![after, id, before])? != 1 {
                return Err(AppError::Conflict(format!("MCP {id}")));
            }
        }
        for &(target, id, _, after) in changes {
            let column = mcp_target_column(&target);
            let read = format!("SELECT {column} FROM mcp_servers WHERE id=?1");
            let actual: Option<bool> = tx.query_row(&read, [id], |row| row.get(0)).optional()?;
            if actual != Some(after) {
                return Err(AppError::Conflict(format!("MCP {id}")));
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 保存 MCP 服务器
    pub fn save_mcp_server(&self, server: &McpServer) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        save_mcp_server_on(&conn, server)
    }

    /// Import one application's complete MCP snapshot in one transaction.
    /// Existing equivalent rows keep their metadata and receive only the app
    /// flag; conflicting specs abort before any row is changed.
    pub fn import_mcp_servers_atomically(
        &self,
        servers: &[McpServer],
        app: &AppType,
    ) -> Result<usize, AppError> {
        let target = McpTargetId::try_from(app)
            .map_err(|_| AppError::McpValidation(format!("{} 不支持 MCP 分配", app.as_str())))?;
        self.import_mcp_servers_atomically_for_target(servers, &target)
    }

    pub fn import_mcp_servers_atomically_for_target(
        &self,
        servers: &[McpServer],
        target: &McpTargetId,
    ) -> Result<usize, AppError> {
        self.import_mcp_servers_with_report(servers, target)
            .map(|counts| counts.added)
    }

    pub(crate) fn import_mcp_servers_with_report(
        &self,
        servers: &[McpServer],
        target: &McpTargetId,
    ) -> Result<McpImportCounts, AppError> {
        self.import_mcp_servers_with_implicit_http(servers, target, &HashSet::new())
    }

    pub(crate) fn import_mcp_servers_with_implicit_http(
        &self,
        servers: &[McpServer],
        target: &McpTargetId,
        implicit_http: &HashSet<String>,
    ) -> Result<McpImportCounts, AppError> {
        let column = mcp_target_column(target);
        let mut conn = lock_conn!(self.conn);
        let transaction = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut ordered = servers.iter().collect::<Vec<_>>();
        ordered.sort_by(|left, right| left.id.cmp(&right.id));
        let mut existing_updates = Vec::new();
        let mut new_servers = Vec::new();
        let mut counts = McpImportCounts::default();

        for server in ordered {
            let source_enabled = server.apps.is_enabled_for_target(target);
            let existing = transaction
                .query_row(
                    &format!("{MCP_SERVER_SELECT} WHERE id = ?1"),
                    params![server.id],
                    |row| row_to_mcp_server(row).map(|(_, server)| server),
                )
                .optional()
                .map_err(|e| AppError::Database(e.to_string()))?;

            if let Some(existing) = existing {
                let mut comparable = existing.server;
                // An unmarked URL can represent a stored SSE server on these targets.
                // Compare only that inferred type as HTTP; retain the durable spec.
                if implicit_http.contains(&server.id) && comparable["type"] == "sse" {
                    comparable["type"] = "http".into();
                }
                let equivalent = if *target == McpTargetId::Codex {
                    crate::mcp::codex_import_matches(&comparable, &server.server)
                } else {
                    crate::mcp::server_specs_are_equivalent(&comparable, &server.server)
                };
                if !equivalent {
                    return Err(AppError::McpValidation(format!(
                        "MCP 服务器 '{}' 在多个应用中的配置冲突；未合并 {} 分配",
                        server.id,
                        target.as_str()
                    )));
                }
                if existing.apps.is_enabled_for_target(target) != source_enabled {
                    counts.assignment_changed += 1;
                } else {
                    counts.unchanged += 1;
                }
                existing_updates.push((server.id.clone(), source_enabled));
            } else if source_enabled {
                let mut imported = server.clone();
                imported.apps.set_enabled_for_target(target, true);
                new_servers.push(imported);
            } else {
                counts.disabled_skipped += 1;
            }
        }

        for (id, enabled) in existing_updates {
            transaction
                .execute(
                    &format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2"),
                    params![enabled, id],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            record_import_source_on(&transaction, &id, *target)?;
        }
        for server in &new_servers {
            save_mcp_server_on(&transaction, server)?;
            record_import_source_on(&transaction, &server.id, *target)?;
        }

        counts.added = new_servers.len();
        transaction
            .commit()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(counts)
    }

    /// 删除 MCP 服务器
    pub fn delete_mcp_server(&self, id: &str) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        transaction
            .execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Self::replace_assignment_preferences_on(&transaction, false, id, &Default::default())?;
        transaction
            .execute(
                "DELETE FROM settings WHERE key = ?1",
                [format!("{MCP_SOURCE_PREFIX}{id}")],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        transaction
            .commit()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
