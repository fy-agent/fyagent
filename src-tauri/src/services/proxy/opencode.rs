//! OpenCode projection under the existing provider transaction and config lock.
//! Only the reserved provider and root model selector belong to the binding.

use super::*;
use crate::jsonc_document::JsoncDocument;
use crate::opencode_config::{
    get_opencode_config_path, read_opencode_config_bytes, write_opencode_config_value,
};
use delta::{Delta, Legacy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

mod delta;
#[cfg(test)]
mod tests;

const CONFLICT: &str = "OpenCode 订阅配置已变化。请核对默认模型和订阅提供商后重试。";
const UNAVAILABLE: &str = "无法读取 OpenCode 配置，请检查文件内容和访问权限后重试。";
const RECOVERY: &str = "无法确认 OpenCode 订阅配置的归属，请先在代理设置中解除订阅并恢复配置。";

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn parse_document(bytes: &[u8]) -> Result<JsoncDocument, String> {
    let source = std::str::from_utf8(bytes).map_err(|_| UNAVAILABLE)?;
    let document = JsoncDocument::parse(source).map_err(|_| UNAVAILABLE)?;
    for key in ["provider", "providers", "model"] {
        if document.root_key_count(key).map_err(|_| UNAVAILABLE)? > 1 {
            return Err(CONFLICT.into());
        }
    }
    Ok(document)
}

fn parse_config(bytes: Option<&[u8]>) -> Result<Value, String> {
    let Some(bytes) = bytes else {
        return Ok(json!({}));
    };
    let mut document = parse_document(bytes)?;
    let config = document.value().clone();
    if delta::taken_over(&config) {
        // JSON5 resolves duplicate keys to the last value. JsoncDocument
        // rejects duplicates on modification, but deletion would remove all
        // copies. Probe each owned leaf on a disposable document first.
        let mut probe = config.clone();
        if let Some(providers) = probe.get_mut("provider").and_then(Value::as_object_mut) {
            for (id, entry) in providers {
                if crate::services::opencode_models::is_managed_proxy_provider_id(id) {
                    change_leaves(entry);
                }
            }
        }
        document.apply(&probe).map_err(|_| CONFLICT)?;
    }
    Ok(config)
}

fn change_leaves(value: &mut Value) {
    match value {
        Value::Object(map) if !map.is_empty() => map.values_mut().for_each(change_leaves),
        Value::Array(array) if !array.is_empty() => array.iter_mut().for_each(change_leaves),
        Value::Null => *value = Value::Bool(false),
        _ => *value = Value::Null,
    }
}

fn read_config() -> Result<Value, String> {
    parse_config(
        read_opencode_config_bytes()
            .map_err(|_| UNAVAILABLE)?
            .as_deref(),
    )
}

fn selected_model(provider: &Provider) -> Result<&str, String> {
    let models = provider
        .settings_config
        .get("models")
        .and_then(Value::as_object)
        .filter(|models| models.len() == 1)
        .ok_or(CONFLICT)?;
    models
        .keys()
        .next()
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| CONFLICT.into())
}

fn projected_provider(provider: &Provider, proxy_url: &str) -> Result<Value, String> {
    if !provider.uses_subscription_proxy()
        || provider.settings_config.get("npm").and_then(Value::as_str) != Some("@ai-sdk/openai")
    {
        return Err(CONFLICT.into());
    }
    selected_model(provider)?;
    let mut projected = provider.settings_config.clone();
    let options = projected
        .get_mut("options")
        .and_then(Value::as_object_mut)
        .ok_or(CONFLICT)?;
    options.insert(
        "baseURL".into(),
        json!(format!("{}/opencode/v1", proxy_url.trim_end_matches('/'))),
    );
    options.insert("apiKey".into(), json!(PROXY_TOKEN_PLACEHOLDER));
    Ok(projected)
}

impl ProxyService {
    fn opencode_backup(&self) -> Result<Option<String>, String> {
        self.db
            .get_live_backup_sync("opencode")
            .map(|entry| entry.map(|record| record.original_config))
            .map_err(|_| RECOVERY.into())
    }

    fn opencode_delta(&self) -> Result<Option<Delta>, String> {
        self.opencode_backup()?
            .map(|raw| {
                let delta: Delta = serde_json::from_str(&raw).map_err(|_| RECOVERY)?;
                delta.validate_path(&get_opencode_config_path().map_err(|_| UNAVAILABLE)?)?;
                Ok(delta)
            })
            .transpose()
    }

    fn persist_opencode_delta(&self, delta: &Delta) -> Result<(), String> {
        let raw = serde_json::to_string(delta).map_err(|_| RECOVERY)?;
        self.db
            .save_live_backup_sync("opencode", &raw)
            .map_err(|_| RECOVERY)?;
        if self.opencode_backup()?.as_deref() != Some(&raw) {
            return Err(RECOVERY.into());
        }
        Ok(())
    }

    /// Caller holds lock_opencode_config and validates both the original
    /// document and the proposed edit before publishing any native model.
    pub(crate) fn validate_opencode_model_edit(&self, config: &Value) -> Result<(), String> {
        match self.opencode_delta()? {
            Some(delta) => {
                delta.admit(config)?;
                // The caller's Value may have discarded ambiguous JSONC keys.
                delta.admit(&read_config()?)
            }
            None => delta::validate_slots(config, None),
        }
    }

    pub(crate) fn validate_opencode_managed_projection(
        &self,
        provider: &Provider,
    ) -> Result<(), String> {
        selected_model(provider)?;
        if !crate::services::opencode_models::is_managed_proxy_provider_id(&provider.id) {
            return Err(CONFLICT.into());
        }
        self.validate_opencode_model_edit(&read_config()?)
    }

    pub(super) fn project_opencode_managed_locked(
        &self,
        provider: &Provider,
        proxy_url: &str,
    ) -> Result<(), String> {
        let path = get_opencode_config_path().map_err(|_| UNAVAILABLE)?;
        let before = crate::config::read_user_file(&path).map_err(|_| UNAVAILABLE)?;
        let mut config = parse_config(before.as_deref())?;
        let previous = self.opencode_delta()?;
        let first = previous.is_none();
        let mut delta = Delta::project(
            previous,
            &path,
            before.as_deref(),
            &mut config,
            provider,
            proxy_url,
        )?;
        self.persist_opencode_delta(&delta)?;
        // Keep the original private sidecar across account changes. Native
        // model saves can rotate it, in which case recovery uses the delta.
        if let Some(bytes) = before.as_ref().filter(|_| first) {
            crate::config::atomic_write_private(
                &path.with_file_name("opencode.json.backup"),
                bytes,
            )
            .map_err(|_| "无法备份 OpenCode 配置，请检查目录权限后重试。")?;
        }
        if get_opencode_config_path().map_err(|_| UNAVAILABLE)? != path
            || crate::config::read_user_file(&path).map_err(|_| UNAVAILABLE)? != before
        {
            return Err(CONFLICT.into());
        }
        let _expected =
            crate::config::file_restore_scope(vec![(path.clone(), before.as_deref().map(hash))])
                .map_err(|_| CONFLICT)?;
        let written = write_opencode_config_value(&config)
            .map_err(|_| "未能保存 OpenCode 订阅配置，请重新读取配置后重试。")?;
        if get_opencode_config_path().map_err(|_| UNAVAILABLE)? != path
            || crate::config::read_user_file(&path)
                .map_err(|_| UNAVAILABLE)?
                .as_deref()
                != Some(&written)
            || parse_config(Some(&written))? != config
        {
            return Err(CONFLICT.into());
        }
        delta.activate(&written)?;
        self.persist_opencode_delta(&delta)
    }

    pub(super) fn restore_opencode_managed(&self) -> Result<(), String> {
        let _config = crate::opencode_config::lock_opencode_config();
        let path = get_opencode_config_path().map_err(|_| UNAVAILABLE)?;
        let current = crate::config::read_user_file(&path).map_err(|_| UNAVAILABLE)?;
        let config = parse_config(current.as_deref())?;
        let Some(backup) = self.opencode_backup()? else {
            return delta::validate_slots(&config, None);
        };
        let restored = match serde_json::from_str::<Delta>(&backup) {
            Ok(mut delta) => {
                let next = delta.restore(&path, current.as_deref(), config)?;
                if next != current {
                    self.persist_opencode_delta(&delta)?;
                }
                next
            }
            Err(_) => serde_json::from_str::<Legacy>(&backup)
                .map_err(|_| RECOVERY)?
                .restore(&path, current.as_deref(), config)?,
        };
        if get_opencode_config_path().map_err(|_| UNAVAILABLE)? != path {
            return Err(CONFLICT.into());
        }
        if current != restored {
            crate::config::restore_file_preimage_if_owned(
                &path,
                restored.as_deref(),
                current.as_deref().map(hash).as_deref(),
            )
            .map_err(|_| CONFLICT)?;
        }
        if get_opencode_config_path().map_err(|_| UNAVAILABLE)? != path
            || crate::config::read_user_file(&path).map_err(|_| UNAVAILABLE)? != restored
        {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    pub(super) fn is_opencode_live_taken_over(config: &Value) -> bool {
        delta::taken_over(config)
    }

    pub(super) fn opencode_matches_provider(
        &self,
        provider: &Provider,
        proxy_url: &str,
    ) -> Result<bool, String> {
        let config = read_config()?;
        self.validate_opencode_model_edit(&config)?;
        let expected = projected_provider(provider, proxy_url)?;
        let model = selected_model(provider)?;
        Ok(config
            .get("provider")
            .and_then(|providers| providers.get(&provider.id))
            == Some(&expected)
            && config.get("model").and_then(Value::as_str)
                == Some(format!("{}/{model}", provider.id).as_str()))
    }
}
