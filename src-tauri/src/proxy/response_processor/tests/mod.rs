#![cfg(test)]
use super::*;

use crate::database::Database;

use crate::error::AppError;

use crate::provider::ProviderMeta;

use rust_decimal::Decimal;

use std::str::FromStr;

use std::sync::Arc;

fn response_with_content_type(
    status: http::StatusCode,
    content_type: Option<&'static str>,
) -> ProxyResponse {
    let mut headers = HeaderMap::new();
    if let Some(content_type) = content_type {
        headers.insert("content-type", content_type.parse().unwrap());
    }
    ProxyResponse::buffered(status, headers, Bytes::new())
}

fn build_state(db: Arc<Database>) -> ProxyState {
    ProxyState::for_test(db)
}

fn seed_pricing(db: &Database) -> Result<(), AppError> {
    let conn = crate::database::lock_conn!(db.conn);
    conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["resp-model", "Resp Model", "1.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["req-model", "Req Model", "2.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

fn insert_provider(
    db: &Database,
    id: &str,
    app_type: &str,
    meta: ProviderMeta,
) -> Result<(), AppError> {
    let meta_json = serde_json::to_string(&meta).map_err(|e| AppError::Database(e.to_string()))?;
    let conn = crate::database::lock_conn!(db.conn);
    conn.execute(
        "INSERT INTO providers (id, app_type, name, settings_config, meta)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, app_type, "Test Provider", "{}", meta_json],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

mod collect;
mod strip;
