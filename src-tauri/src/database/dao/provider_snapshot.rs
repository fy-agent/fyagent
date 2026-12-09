//! Native-only preimages for provider mutations. Capture complete persisted rows
//! (including credential references and current flags), then keep only the rows
//! that changed. Table and column names are fixed here, never supplied by IPC.
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Rows = BTreeMap<String, String>;
pub(crate) type Image = BTreeMap<String, Rows>;

struct Table {
    name: &'static str,
    columns: &'static str,
    key: &'static str,
    filter: &'static str,
}

const TABLES: &[Table] = &[
    Table { name: "providers", columns: "id,app_type,name,settings_config,website_url,category,created_at,sort_index,notes,icon,icon_color,meta,is_current,in_failover_queue", key: "id,app_type", filter: "app_type=?1" },
    Table { name: "provider_endpoints", columns: "id,provider_id,app_type,url,added_at", key: "id", filter: "app_type=?1" },
    Table { name: "provider_health", columns: "provider_id,app_type,is_healthy,consecutive_failures,last_success_at,last_failure_at,last_error,updated_at", key: "provider_id,app_type", filter: "app_type=?1" },
    Table { name: "proxy_live_backup", columns: "app_type,original_config,backed_up_at", key: "app_type", filter: "app_type=?1" },
    Table { name: "settings", columns: "key,value", key: "key", filter: "key IN ('common_config_'||?1,'common_config_'||?1||'_cleared') OR (?1='workbuddy' AND key='workbuddy_subscription_binding_v1')" },
];

fn db_error(_: rusqlite::Error) -> AppError {
    AppError::Database("provider_snapshot_database_failed".into())
}

fn columns(conn: &Connection, t: &Table) -> Result<String, AppError> {
    let mut columns = t.columns.to_owned();
    if t.name == "providers" {
        // Older installations retain these optional pricing columns.
        let mut stmt=conn.prepare("SELECT name FROM pragma_table_info('providers') WHERE name IN ('cost_multiplier','limit_daily_usd','limit_monthly_usd','provider_type') ORDER BY name").map_err(db_error)?;
        for name in stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_error)?
        {
            columns.push(',');
            columns.push_str(&name.map_err(db_error)?);
        }
    }
    Ok(columns)
}

fn read(
    conn: &Connection,
    app: &str,
    scope: Option<&CaptureScope>,
    recovery_baseline: Option<&Image>,
) -> Result<Image, AppError> {
    let mut image = Image::new();
    for t in TABLES {
        let mut dependent_ids = Vec::new();
        if let Some(scope) = scope.filter(|scope| scope.database_only) {
            match t.name {
                "settings" | "proxy_live_backup" => continue,
                // Saving a draft never writes health. During recovery a newly
                // created parent can still have later children that require consent.
                "provider_health" => {
                    let Some(baseline) = recovery_baseline else {
                        continue;
                    };
                    for id in &scope.targets {
                        let key = serde_json::json!([id, app]).to_string();
                        if !baseline
                            .get("providers")
                            .is_some_and(|rows| rows.contains_key(&key))
                        {
                            dependent_ids.push(id.clone());
                        }
                    }
                    if dependent_ids.is_empty() {
                        continue;
                    }
                }
                _ => {}
            }
        }
        let scoped = scope.and_then(|scope| match t.name {
            "provider_health" if scope.database_only => Some(("provider_id", &dependent_ids)),
            "providers" => Some(("id", &scope.providers)),
            "provider_endpoints" | "provider_health" => Some(("provider_id", &scope.targets)),
            _ => None,
        });
        let mut sql = format!(
            "SELECT json_array({}),json_array({}) FROM {} WHERE ({})",
            t.key,
            columns(conn, t)?,
            t.name,
            t.filter
        );
        let owners = scoped.map(|(column, ids)| {
            sql.push_str(&format!(
                " AND {column} IN (SELECT value FROM json_each(?2))"
            ));
            serde_json::json!(ids).to_string()
        });
        let mut bindings = vec![app];
        bindings.extend(owners.as_deref());
        let mut stmt = conn.prepare(&sql).map_err(db_error)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bindings), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(db_error)?
            .collect::<rusqlite::Result<Rows>>()
            .map_err(db_error)?;
        image.insert(t.name.into(), rows);
    }
    Ok(image)
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct CaptureScope {
    pub(crate) targets: Vec<String>,
    pub(crate) providers: Vec<String>,
    #[serde(default)]
    pub(crate) database_only: bool,
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct RowChanges {
    pub(crate) before: Image,
    pub(crate) after: Image,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<CaptureScope>,
}

impl RowChanges {
    pub(crate) fn between(mut before: Image, mut after: Image) -> Self {
        for (name, rows) in &mut before {
            let Some(new) = after.get_mut(name) else {
                continue;
            };
            rows.retain(|key, value| {
                if new.get(key) == Some(value) {
                    new.remove(key);
                    false
                } else {
                    true
                }
            });
        }
        before.retain(|_, rows| !rows.is_empty());
        after.retain(|_, rows| !rows.is_empty());
        Self {
            before,
            after,
            scope: None,
        }
    }

    // A crash or failed row read has no authoritative postimage. Compare the
    // entire bounded write set to its baseline and ask before changing drift.
    pub(crate) fn unverified(mut baseline: Image, scope: CaptureScope) -> Self {
        baseline.retain(|_, rows| !rows.is_empty());
        Self {
            before: baseline.clone(),
            after: baseline,
            scope: Some(scope),
        }
    }

    fn observe(&self, conn: &Connection, app: &str) -> Result<Image, AppError> {
        let mut rows = read(conn, app, self.scope.as_ref(), Some(&self.before))?;
        if self.scope.is_some() {
            rows.retain(|_, rows| !rows.is_empty());
            return Ok(rows);
        }
        Ok(self.current(rows))
    }

    pub(crate) fn current(&self, mut all: Image) -> Image {
        for (name, rows) in &mut all {
            rows.retain(|key, value| {
                // A provider created by this operation owns its foreign-key children.
                // Include later children in the observed conflict and CAS postimage.
                let parent_index = match name.as_str() {
                    "provider_endpoints" => Some(1),
                    "provider_health" => Some(0),
                    _ => None,
                };
                if let Some(index) = parent_index {
                    if let Ok(row) = serde_json::from_str::<Vec<serde_json::Value>>(value) {
                        if let Some(pair) = row.get(index..index + 2) {
                            let parent = serde_json::json!(pair).to_string();
                            if self
                                .after
                                .get("providers")
                                .is_some_and(|r| r.contains_key(&parent))
                                && !self
                                    .before
                                    .get("providers")
                                    .is_some_and(|r| r.contains_key(&parent))
                            {
                                return true;
                            }
                        }
                    }
                }
                [&self.before, &self.after]
                    .iter()
                    .any(|image| image.get(name).is_some_and(|items| items.contains_key(key)))
            });
        }
        all.retain(|_, rows| !rows.is_empty());
        all
    }

    pub(crate) fn pins_from(image: &Image) -> Vec<String> {
        image
            .get("providers")
            .into_iter()
            .flat_map(|rows| rows.values())
            .filter_map(|row| {
                let row: Vec<serde_json::Value> = serde_json::from_str(row).ok()?;
                let config: serde_json::Value = serde_json::from_str(row.get(3)?.as_str()?).ok()?;
                Some(config.get("credentialRef")?.as_str()?.to_owned())
            })
            .collect()
    }
}

impl Database {
    pub(crate) fn observed_provider_rows(
        &self,
        app: &str,
        changes: &RowChanges,
    ) -> Result<Image, AppError> {
        let conn = lock_conn!(self.conn);
        changes.observe(&conn, app)
    }

    pub(crate) fn capture_provider_rows(
        &self,
        app: &str,
        scope: &CaptureScope,
    ) -> Result<Image, AppError> {
        let conn = lock_conn!(self.conn);
        read(&conn, app, Some(scope), None)
    }

    pub(crate) fn apply_provider_snapshot_rows(
        &self,
        app: &str,
        changes: &RowChanges,
        expected: &Image,
        target: &Image,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction().map_err(db_error)?;
        if changes.observe(&tx, app)? != *expected {
            return Err(AppError::Conflict("供应商配置".into()));
        }
        // Remove child rows first. A parent deletion with fresh, unowned
        // dependent rows must never cascade over an external write.
        for t in TABLES.iter().rev() {
            for key in expected
                .get(t.name)
                .into_iter()
                .flat_map(|rows| rows.keys())
            {
                if target
                    .get(t.name)
                    .is_some_and(|rows| rows.contains_key(key))
                {
                    continue;
                }
                if t.name == "providers" {
                    for child in ["provider_endpoints", "provider_health"] {
                        let sql = format!("SELECT EXISTS(SELECT 1 FROM {child} WHERE json_array(provider_id,app_type)=?1)");
                        if tx
                            .query_row(&sql, [key], |row| row.get::<_, bool>(0))
                            .map_err(db_error)?
                        {
                            return Err(AppError::Conflict("供应商关联记录".into()));
                        }
                    }
                }
                let sql = format!(
                    "DELETE FROM {} WHERE json_array({})=?1 AND ({})",
                    t.name,
                    t.key,
                    t.filter.replace("?1", "?2")
                );
                tx.execute(&sql, params![key, app]).map_err(db_error)?;
            }
        }
        for t in TABLES {
            let columns = columns(&tx, t)?;
            let select = columns
                .split(',')
                .enumerate()
                .map(|(i, _)| format!("json_extract(?1,'$[{i}]')"))
                .collect::<Vec<_>>()
                .join(",");
            let assignments = columns
                .split(',')
                .filter(|col| !t.key.split(',').any(|key| key == *col))
                .map(|col| format!("{col}=excluded.{col}"))
                .collect::<Vec<_>>()
                .join(",");
            let owner_predicate = if t.name == "provider_endpoints" {
                " WHERE provider_endpoints.app_type=excluded.app_type AND provider_endpoints.provider_id=excluded.provider_id"
            } else {
                ""
            };
            let sql = format!("INSERT INTO {} ({}) VALUES ({select}) ON CONFLICT ({}) DO UPDATE SET {assignments}{owner_predicate}",t.name,columns,t.key);
            for row in target
                .get(t.name)
                .into_iter()
                .flat_map(|rows| rows.values())
            {
                if tx.execute(&sql, [row]).map_err(db_error)? != 1 {
                    return Err(AppError::Conflict("供应商关联记录".into()));
                }
            }
        }
        if target.contains_key("providers")
            && tx
                .query_row(
                    "SELECT count(*)>1 FROM providers WHERE app_type=?1 AND is_current=1",
                    [app],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(db_error)?
        {
            return Err(AppError::Conflict("当前供应商".into()));
        }
        if changes.observe(&tx, app)? != *target {
            return Err(AppError::Database(
                "provider_snapshot_readback_failed".into(),
            ));
        }
        tx.commit().map_err(db_error)
    }
}
