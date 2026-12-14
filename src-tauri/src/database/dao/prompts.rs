//! 提示词数据访问对象
//!
//! 提供提示词（Prompt）的 CRUD 操作。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::prompt::Prompt;
use indexmap::IndexMap;
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

impl Database {
    #[cfg(test)]
    pub(crate) fn reject_prompt_state_for_test(&self, id: &str, enabled: bool, reject: bool) {
        let conn = self.conn.lock().expect("database lock");
        if reject {
            conn.execute_batch(&format!(
                "CREATE TEMP TRIGGER reject_prompt_enable BEFORE INSERT ON prompts
                 WHEN NEW.id = '{}' AND NEW.enabled = {}
                 BEGIN SELECT RAISE(ABORT, 'injected prompt DAO refusal'); END;",
                id.replace('\'', "''"),
                if enabled { 1 } else { 0 }
            ))
            .unwrap();
        } else {
            conn.execute_batch("DROP TRIGGER IF EXISTS reject_prompt_enable")
                .unwrap();
        }
    }

    /// 获取指定应用类型的所有提示词
    pub fn get_prompts(&self, app_type: &str) -> Result<IndexMap<String, Prompt>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::prompts_on(&conn, app_type)
    }

    fn prompts_on(conn: &Connection, app_type: &str) -> Result<IndexMap<String, Prompt>, AppError> {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, content, description, enabled, created_at, updated_at
             FROM prompts WHERE app_type = ?1
             ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let prompt_iter = stmt
            .query_map(params![app_type], |row| {
                let id: String = row.get(0)?;
                let name: String = row.get(1)?;
                let content: String = row.get(2)?;
                let description: Option<String> = row.get(3)?;
                let enabled: bool = row.get(4)?;
                let created_at: Option<i64> = row.get(5)?;
                let updated_at: Option<i64> = row.get(6)?;

                Ok((
                    id.clone(),
                    Prompt {
                        id,
                        name,
                        content,
                        description,
                        enabled,
                        created_at,
                        updated_at,
                    },
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut prompts = IndexMap::new();
        for prompt_res in prompt_iter {
            let (id, prompt) = prompt_res.map_err(|e| AppError::Database(e.to_string()))?;
            prompts.insert(id, prompt);
        }
        Ok(prompts)
    }

    /// 保存提示词
    pub fn save_prompt(&self, app_type: &str, prompt: &Prompt) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        Self::save_prompt_on(&conn, app_type, prompt)
    }

    fn save_prompt_on(conn: &Connection, app_type: &str, prompt: &Prompt) -> Result<(), AppError> {
        conn.execute(
            "INSERT OR REPLACE INTO prompts (
                id, app_type, name, content, description, enabled, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                prompt.id,
                app_type,
                prompt.name,
                prompt.content,
                prompt.description,
                prompt.enabled,
                prompt.created_at,
                prompt.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Save a prompt state transition atomically so a rejected row cannot leave
    /// the library with multiple enabled entries or a partially switched set.
    pub fn save_prompts(&self, app_type: &str, prompts: &[Prompt]) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for prompt in prompts {
            Self::save_prompt_on(&tx, app_type, prompt)?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    // Guard only owned rows. When activating or deactivating a prompt we also
    // own the app's enabled set, never its unrelated disabled templates.
    pub(crate) fn swap_prompt_rows(
        &self,
        app: &str,
        enabled_set: bool,
        before: &BTreeMap<String, Option<Prompt>>,
        after: &BTreeMap<String, Option<Prompt>>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let verify = |images: &BTreeMap<String, Option<Prompt>>| -> Result<(), AppError> {
            let rows = Self::prompts_on(&tx, app)?;
            if enabled_set
                && rows
                    .values()
                    .any(|p| p.enabled && !images.contains_key(&p.id))
            {
                return Err(AppError::Conflict("提示词库".into()));
            }
            for (id, row) in images {
                if serde_json::json!(row) != serde_json::json!(rows.get(id)) {
                    return Err(AppError::Conflict("提示词库".into()));
                }
            }
            Ok(())
        };
        verify(before)?;
        if !before.keys().eq(after.keys()) {
            return Err(AppError::Config("snapshot_image_invalid".into()));
        }
        for (id, row) in after {
            match row {
                Some(prompt) if prompt.id == *id => Self::save_prompt_on(&tx, app, prompt)?,
                None => {
                    tx.execute(
                        "DELETE FROM prompts WHERE id=?1 AND app_type=?2",
                        params![id, app],
                    )?;
                }
                _ => return Err(AppError::Config("snapshot_image_invalid".into())),
            }
        }
        verify(after)?;
        tx.commit()?;
        Ok(())
    }

    /// 删除提示词
    pub fn delete_prompt(&self, app_type: &str, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM prompts WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}
