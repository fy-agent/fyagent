//! Secret-free OpenCode provider snapshot and revisioned model writes.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};

use super::change_snapshot::{
    receipts::{execute_once, Outcome, Stage, TargetReceipt, WriteRequest},
    transaction_lock, SnapshotDraft,
};
use super::proxy::ProxyService;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::opencode_config::{
    lock_opencode_config, read_opencode_config_bytes, try_get_opencode_config_path,
    write_opencode_config_value_at_path,
};

const MAX_MODELS: usize = 1_000;
const DEFAULT_NPM: &str = "@ai-sdk/openai-compatible";
const OVERWRITE_TOKEN_TTL: Duration = Duration::from_secs(3 * 60);
const OVERWRITE_TOKEN_EXPIRED_RETENTION: Duration = Duration::from_secs(3 * 60);
type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OpenCodeModelsErrorCode {
    #[serde(rename = "OPENCODE_CONFIG_UNAVAILABLE")]
    ConfigUnavailable,
    #[serde(rename = "OPENCODE_WRITE_FAILED")]
    WriteFailed,
    #[serde(rename = "OPENCODE_BACKUP_FAILED")]
    BackupFailed,
    #[serde(rename = "OPENCODE_NO_TARGET")]
    NoTarget,
    #[serde(rename = "OPENCODE_OVERWRITE_TOKEN_INVALID")]
    OverwriteTokenInvalid,
    #[serde(rename = "OPENCODE_OVERWRITE_TOKEN_EXPIRED")]
    OverwriteTokenExpired,
    #[serde(rename = "OPENCODE_CREDENTIAL_COLLISION")]
    CredentialCollision,
    #[serde(rename = "OPENCODE_INVALID_REQUEST")]
    InvalidRequest,
    #[serde(rename = "OPENCODE_FETCH_FAILED")]
    FetchFailed,
    #[serde(rename = "OPENCODE_CONCURRENT_MODIFICATION")]
    ConcurrentModification,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenCodeModelsErrorDto {
    pub code: OpenCodeModelsErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Box<TargetReceipt>>,
}

impl OpenCodeModelsErrorDto {
    const fn new(code: OpenCodeModelsErrorCode) -> Self {
        Self {
            code,
            receipt: None,
        }
    }

    fn with_receipt(code: OpenCodeModelsErrorCode, receipt: TargetReceipt) -> Self {
        Self {
            code,
            receipt: Some(Box::new(receipt)),
        }
    }

    fn at(
        code: OpenCodeModelsErrorCode,
        stage: Stage,
        error: &crate::error::AppError,
        outcome: Outcome,
    ) -> Self {
        Self::with_receipt(
            code,
            TargetReceipt::from_error("opencode", stage, error, outcome),
        )
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchOpenCodeModelsRequest {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<String>,
    pub base_url: String,
    pub api_key: String,
    pub allow_no_api_key: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveOpenCodeModelsRequest {
    pub provider_id: Option<String>,
    pub provider_name: String,
    pub base_url: String,
    pub api_key: String,
    #[serde(default)]
    pub selected_model_ids: Vec<String>,
    #[serde(default)]
    pub removed_model_ids: Vec<String>,
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub overwrite_token: Option<String>,
}

impl fmt::Debug for FetchOpenCodeModelsRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FetchOpenCodeModelsRequest")
            .field("provider_id", &"[REDACTED]")
            .field("expected_revision", &"[REDACTED]")
            .field("base_url", &"[REDACTED]")
            .field("api_key", &"[REDACTED]")
            .field("allow_no_api_key", &self.allow_no_api_key)
            .finish()
    }
}

impl fmt::Debug for SaveOpenCodeModelsRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SaveOpenCodeModelsRequest")
            .field("provider_name", &self.provider_name)
            .field("base_url", &"[REDACTED]")
            .field("api_key", &"[REDACTED]")
            .field("selected_model_id_count", &self.selected_model_ids.len())
            .field("removed_model_id_count", &self.removed_model_ids.len())
            .field("expected_revision", &"[REDACTED]")
            .field("overwrite_token", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchedModelRef {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchedModelList {
    pub models: Vec<FetchedModelRef>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeProviderSnapshot {
    pub id: String,
    pub name: String,
    pub model_ids: Vec<String>,
    pub editable: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeModelSnapshot {
    pub can_edit_providers: bool,
    pub providers: Vec<OpenCodeProviderSnapshot>,
    pub selected_model: Option<String>,
    pub revision: Option<String>,
    pub path: String,
    pub backup_path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state")]
pub enum SaveOpenCodeModelsOutcome {
    #[serde(rename = "saved")]
    Saved {
        #[serde(rename = "snapshotId")]
        snapshot_id: Option<String>,
        revision: String,
        #[serde(rename = "modelCount")]
        model_count: usize,
        #[serde(rename = "createdEntries")]
        created_entries: usize,
        #[serde(rename = "updatedEntries")]
        updated_entries: usize,
    },
    #[serde(rename = "overwrite_confirmation_required")]
    OverwriteConfirmationRequired {
        token: String,
        #[serde(rename = "existingIds")]
        existing_ids: Vec<String>,
    },
    #[serde(rename = "concurrent_modification")]
    ConcurrentModification,
}

struct PendingOverwrite {
    request_digest: [u8; 32],
    expected_revision: Option<String>,
    expires_at: Instant,
}

fn pending_overwrites() -> &'static StdMutex<HashMap<String, PendingOverwrite>> {
    static PENDING: OnceLock<StdMutex<HashMap<String, PendingOverwrite>>> = OnceLock::new();
    PENDING.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// Caller holds the shared OpenCode config lock for the whole transaction.
pub(crate) fn current_revision_locked() -> Result<Option<String>, OpenCodeModelsErrorDto> {
    let bytes = read_opencode_config_bytes()
        .map_err(|_| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::ConfigUnavailable))?;
    if let Some(bytes) = &bytes {
        let config = parse_config_object(bytes)?;
        project_providers(&config)?;
    }
    Ok(bytes.as_deref().map(revision_for))
}

pub(crate) fn get_opencode_model_snapshot() -> Result<OpenCodeModelSnapshot, OpenCodeModelsErrorDto>
{
    snapshot_for_editor(None)
}

pub(crate) fn snapshot_for_editor(
    proxy: Option<&ProxyService>,
) -> Result<OpenCodeModelSnapshot, OpenCodeModelsErrorDto> {
    let _guard = lock_opencode_config();
    let config_path = try_get_opencode_config_path()
        .map_err(|_| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::ConfigUnavailable))?;
    let backup_path = config_path.with_file_name("opencode.json.backup");
    let bytes = crate::config::read_user_file(&config_path)
        .map_err(|_| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::ConfigUnavailable))?;
    let Some(bytes) = bytes else {
        return Ok(OpenCodeModelSnapshot {
            can_edit_providers: validate_edit_scope(&json!({}), proxy).is_ok(),
            providers: Vec::new(),
            selected_model: None,
            revision: None,
            path: crate::config::display_user_path(&config_path),
            backup_path: crate::config::display_user_path(&backup_path),
            exists: false,
        });
    };
    let config = parse_config_object(&bytes)?;
    let mut providers = project_providers(&config)?;
    let can_edit_providers = validate_edit_scope(&config, proxy).is_ok();
    if !can_edit_providers {
        for provider in &mut providers {
            provider.editable = false;
        }
    }
    let selected_model = config
        .get("model")
        .and_then(Value::as_str)
        .filter(|selected| {
            providers.iter().any(|provider| {
                provider
                    .model_ids
                    .iter()
                    .any(|model| selected == &format!("{}/{model}", provider.id))
            })
        })
        .map(str::to_owned);
    Ok(OpenCodeModelSnapshot {
        can_edit_providers,
        providers,
        selected_model,
        revision: Some(revision_for(&bytes)),
        path: crate::config::display_user_path(&config_path),
        backup_path: crate::config::display_user_path(&backup_path),
        exists: true,
    })
}

#[cfg(test)]
async fn fetch_opencode_provider_models(
    request: FetchOpenCodeModelsRequest,
) -> Result<FetchedModelList, OpenCodeModelsErrorDto> {
    fetch_for_editor(None, request).await
}

pub(crate) async fn fetch_for_editor(
    proxy: Option<&ProxyService>,
    request: FetchOpenCodeModelsRequest,
) -> Result<FetchedModelList, OpenCodeModelsErrorDto> {
    // Resolve under the same native lock as snapshots and writes. Do not hold
    // the synchronous config lock across the network await or expose secrets.
    let connection = {
        let _guard = lock_opencode_config();
        if let Some(id) = request.provider_id.as_deref() {
            let bytes = read_opencode_config_bytes()
                .map_err(|_| error(OpenCodeModelsErrorCode::ConfigUnavailable))?
                .ok_or_else(|| error(OpenCodeModelsErrorCode::ConfigUnavailable))?;
            if request.expected_revision.as_deref() != Some(revision_for(&bytes).as_str()) {
                return Err(error(OpenCodeModelsErrorCode::ConcurrentModification));
            }
            let config = parse_config_object(&bytes)?;
            validate_edit_scope(&config, proxy)?;
            let provider = editable_provider(&config, id)?;
            resolve_connection(Some(provider), &request.base_url, &request.api_key)?
        } else {
            resolve_connection(None, &request.base_url, &request.api_key)?
        }
    };
    if is_native_reference(&connection.api_key)
        || (connection.api_key.is_empty() && !request.allow_no_api_key)
    {
        return Err(error(OpenCodeModelsErrorCode::InvalidRequest));
    }
    let fetched = if request.provider_id.is_some() {
        super::model_fetch::fetch_models_without_redirects(
            &connection.base_url,
            &connection.api_key,
            request.allow_no_api_key,
        )
        .await
    } else {
        super::model_fetch::fetch_models_optional_auth(
            &connection.base_url,
            &connection.api_key,
            false,
            request.allow_no_api_key,
        )
        .await
    };
    let models = fetched.map_err(|_| error(OpenCodeModelsErrorCode::FetchFailed))?;
    project_fetched_models(models, &connection.api_key)
}

fn error(code: OpenCodeModelsErrorCode) -> OpenCodeModelsErrorDto {
    OpenCodeModelsErrorDto::new(code)
}

pub(crate) fn resolve_saved_opencode_probe_connection(
    provider_id: &str,
) -> Result<(String, String), String> {
    if is_managed_proxy_provider_id(provider_id) {
        return Err("受管订阅连接请在「账号与来源」页查看状态".to_string());
    }
    let _guard = lock_opencode_config();
    let bytes = read_opencode_config_bytes()
        .map_err(|_| "无法读取 OpenCode 配置文件".to_string())?
        .ok_or_else(|| "OpenCode 配置文件尚不存在".to_string())?;
    let config =
        parse_config_object(&bytes).map_err(|_| "OpenCode 配置文件格式无效".to_string())?;
    let providers =
        providers_object(&config).map_err(|_| "OpenCode 配置文件格式无效".to_string())?;
    let provider = providers
        .get(provider_id)
        .ok_or_else(|| format!("未找到 OpenCode 供应商 '{provider_id}'"))?;
    let conn = resolve_connection(Some(provider), "", "")
        .map_err(|_| "该 OpenCode 供应商未包含可直接探测的接口地址".to_string())?;
    if is_native_reference(&conn.api_key) {
        return Err("该供应商使用 {env:...}/{file:...} 引用，请在 OpenCode 内验证".to_string());
    }
    Ok((conn.base_url, conn.api_key))
}

// Kept native and deliberately without Debug/Serialize: only the fetched IDs
// cross the command boundary. Native reference strings are never bearer keys.
struct ProviderConnection {
    base_url: String,
    api_key: String,
}

fn is_native_reference(value: &str) -> bool {
    value.contains("{env:") || value.contains("{file:")
}

fn connection_url(value: &str) -> Result<url::Url, OpenCodeModelsErrorDto> {
    let parsed =
        url::Url::parse(value).map_err(|_| error(OpenCodeModelsErrorCode::InvalidRequest))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || is_native_reference(value)
    {
        return Err(error(OpenCodeModelsErrorCode::InvalidRequest));
    }
    Ok(parsed)
}

fn resolve_connection(
    provider: Option<&Value>,
    supplied_url: &str,
    supplied_key: &str,
) -> Result<ProviderConnection, OpenCodeModelsErrorDto> {
    let supplied_url = supplied_url.trim();
    let supplied_key = supplied_key.trim();
    let saved_url = provider
        .and_then(|provider| provider.pointer("/options/baseURL"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let saved_key = provider
        .and_then(|provider| provider.pointer("/options/apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let base_url = if supplied_url.is_empty() {
        saved_url
    } else {
        supplied_url
    };
    let parsed = connection_url(base_url)?;
    // A draft endpoint is a new credential destination. An empty key can reuse
    // a saved key only when the endpoint still denotes the saved connection.
    if provider.is_some() && !supplied_url.is_empty() && supplied_key.is_empty() {
        let unchanged = connection_url(saved_url).is_ok_and(|saved| {
            saved.as_str().trim_end_matches('/') == parsed.as_str().trim_end_matches('/')
        });
        if !unchanged {
            return Err(error(OpenCodeModelsErrorCode::InvalidRequest));
        }
    }
    Ok(ProviderConnection {
        base_url: base_url.to_owned(),
        api_key: if supplied_key.is_empty() {
            saved_key
        } else {
            supplied_key
        }
        .to_owned(),
    })
}

fn editable_provider<'a>(config: &'a Value, id: &str) -> Result<&'a Value, OpenCodeModelsErrorDto> {
    let providers = providers_object(config)?;
    // A native v2 declaration may supersede the legacy entry. This editor
    // cannot guess its transport or fall back to a different saved identity.
    if is_managed_proxy_provider_id(id)
        || config
            .get("providers")
            .is_some_and(|native| !native.is_object() || native.get(id).is_some())
    {
        return Err(error(OpenCodeModelsErrorCode::ConfigUnavailable));
    }
    providers
        .get(id)
        .filter(|provider| !id.trim().is_empty() && provider_is_editable(provider))
        .ok_or_else(|| error(OpenCodeModelsErrorCode::ConfigUnavailable))
}

#[derive(Clone, Debug, Serialize)]
pub struct SaveReply {
    #[serde(flatten)]
    pub value: SaveOpenCodeModelsOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<TargetReceipt>,
}

pub(crate) fn save_with_receipt(
    request: SaveOpenCodeModelsRequest,
    write: Option<&WriteRequest>,
    save: impl FnOnce(
        SaveOpenCodeModelsRequest,
    ) -> Result<SaveOpenCodeModelsOutcome, OpenCodeModelsErrorDto>,
) -> Result<SaveReply, OpenCodeModelsErrorDto> {
    let before = request
        .expected_revision
        .clone()
        .unwrap_or_else(|| "missing".to_owned());
    // The overwrite HMAC rotates with the process. A durable operation
    // binds the original typed payload using the local history key.
    let digest = zeroize::Zeroizing::new(
        serde_json::to_vec(&(
            &request.provider_id,
            &request.provider_name,
            &request.base_url,
            &request.api_key,
            &request.selected_model_ids,
            &request.removed_model_ids,
            &request.expected_revision,
        ))
        .map_err(|_| error(OpenCodeModelsErrorCode::InvalidRequest))?,
    );
    let token = request.overwrite_token.clone();
    execute_once(
        write,
        "opencode",
        (digest.as_slice(), token.as_deref()),
        || {
            if write.is_some_and(|w| {
                w.expected_revision != before
                    || w.preview_id != token.as_deref().unwrap_or(&w.operation_id)
            }) {
                return Err(OpenCodeModelsErrorDto::with_receipt(
                    OpenCodeModelsErrorCode::InvalidRequest,
                    TargetReceipt::failure(
                        "opencode",
                        Stage::PathPolicy,
                        "invalid_request",
                        Outcome::NotWritten,
                    ),
                ));
            }
            match save(request) {
                Ok(value) => {
                    let receipt = match &value {
                        SaveOpenCodeModelsOutcome::Saved {
                            revision,
                            snapshot_id,
                            ..
                        } => Some(
                            TargetReceipt::confirmed("opencode", snapshot_id.clone())
                                .revisions(before, Some(revision.clone())),
                        ),
                        _ => None,
                    };
                    Ok(SaveReply { value, receipt })
                }
                Err(mut failure) => {
                    let receipt = failure.receipt.get_or_insert_with(|| {
                        Box::new(TargetReceipt::failure(
                            "opencode",
                            Stage::PathPolicy,
                            "invalid_request",
                            Outcome::NotWritten,
                        ))
                    });
                    receipt.before_revision = before;
                    if receipt.outcome == Outcome::RollbackVerified {
                        receipt.after_revision = Some(receipt.before_revision.clone());
                    }
                    Err(failure)
                }
            }
        },
    )
    .map_err(|receipt| {
        OpenCodeModelsErrorDto::with_receipt(OpenCodeModelsErrorCode::InvalidRequest, receipt)
    })?
}

// Only the native service can verify the live binding. Batch setup has
// no ownership evidence, so it must keep refusing a managed document.
fn validate_edit_scope(
    config: &Value,
    proxy: Option<&ProxyService>,
) -> Result<(), OpenCodeModelsErrorDto> {
    if let Some(proxy) = proxy {
        return proxy
            .validate_opencode_model_edit(config)
            .map_err(|_| error(OpenCodeModelsErrorCode::ConfigUnavailable));
    }
    if providers_object(config)?
        .keys()
        .any(|id| is_managed_proxy_provider_id(id))
    {
        return Err(error(OpenCodeModelsErrorCode::ConfigUnavailable));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn save_opencode_models(
    request: SaveOpenCodeModelsRequest,
) -> Result<SaveOpenCodeModelsOutcome, OpenCodeModelsErrorDto> {
    save_opencode_models_with_preferred_id(request, None)
}

pub(crate) fn save_opencode_models_with_preferred_id(
    request: SaveOpenCodeModelsRequest,
    preferred_new_id: Option<&str>,
) -> Result<SaveOpenCodeModelsOutcome, OpenCodeModelsErrorDto> {
    save_for_editor(None, request, preferred_new_id)
}

pub(crate) fn save_for_editor(
    proxy: Option<&ProxyService>,
    request: SaveOpenCodeModelsRequest,
    preferred_new_id: Option<&str>,
) -> Result<SaveOpenCodeModelsOutcome, OpenCodeModelsErrorDto> {
    let _transaction = transaction_lock().map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::BackupFailed,
            Stage::Lock,
            &e,
            Outcome::NotWritten,
        )
    })?;
    let _guard = lock_opencode_config();
    save_opencode_models_locked(proxy, &request, preferred_new_id)
}

fn save_opencode_models_locked(
    proxy: Option<&ProxyService>,
    request: &SaveOpenCodeModelsRequest,
    preferred_new_id: Option<&str>,
) -> Result<SaveOpenCodeModelsOutcome, OpenCodeModelsErrorDto> {
    let selected = normalize_ids(&request.selected_model_ids);
    let removed = normalize_ids(&request.removed_model_ids);
    if selected
        .iter()
        .any(|id| removed.iter().any(|other| other == id))
    {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::InvalidRequest,
        ));
    }
    if selected.is_empty() && removed.is_empty() {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::NoTarget,
        ));
    }
    let credential = request.api_key.trim();
    if selected
        .iter()
        .any(|id| credential_matches_model_id(credential, id))
    {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::CredentialCollision,
        ));
    }
    let pending = request
        .overwrite_token
        .as_deref()
        .map(|token| consume_overwrite_token(token, request, &selected, &removed))
        .transpose()?;

    let config_path = try_get_opencode_config_path().map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::ConfigUnavailable,
            Stage::PathPolicy,
            &e,
            Outcome::NotWritten,
        )
    })?;
    let previous_bytes = crate::config::read_user_file(&config_path).map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::ConfigUnavailable,
            Stage::Readback,
            &e,
            Outcome::NotWritten,
        )
    })?;
    let current_revision = previous_bytes.as_deref().map(revision_for);
    if request.expected_revision != current_revision {
        return Ok(SaveOpenCodeModelsOutcome::ConcurrentModification);
    }

    let mut config = match previous_bytes.as_deref() {
        Some(bytes) if !bytes.is_empty() => parse_config_object(bytes)?,
        _ => json!({}),
    };
    validate_edit_scope(&config, proxy)?;
    if is_managed_proxy_provider_id(&slugify(request.provider_name.trim())) {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::InvalidRequest,
        ));
    }
    let provider_id = resolve_provider_id(&config, request, preferred_new_id)?;
    let provider = if request.provider_id.is_some() {
        Some(editable_provider(&config, &provider_id)?)
    } else {
        None
    };
    // Removing entries needs no connection; adding entries must have a valid
    // effective URL. Blank drafts preserve existing credential/reference values.
    let connection =
        if !selected.is_empty() || !request.base_url.trim().is_empty() || !credential.is_empty() {
            Some(resolve_connection(provider, &request.base_url, credential)?)
        } else {
            None
        };
    if let Some(connection) = &connection {
        if selected
            .iter()
            .any(|id| credential_matches_model_id(&connection.api_key, id))
        {
            return Err(error(OpenCodeModelsErrorCode::CredentialCollision));
        }
    }
    let existing = existing_model_ids(&config, &provider_id)?;
    let confirmation = existing_targets(&existing, &selected, &removed);
    if let Some(pending) = pending {
        if pending.expected_revision != current_revision {
            return Ok(SaveOpenCodeModelsOutcome::ConcurrentModification);
        }
    } else if !confirmation.is_empty() {
        let token = issue_overwrite_token(request, &selected, &removed);
        return Ok(SaveOpenCodeModelsOutcome::OverwriteConfirmationRequired {
            token,
            existing_ids: confirmation,
        });
    }

    let (created, updated) = apply_provider_mutations(
        &mut config,
        &provider_id,
        request.provider_name.trim(),
        request.base_url.trim(),
        credential,
        &selected,
        &removed,
    )?;
    validate_edit_scope(&config, proxy)?;
    reject_secret_model_ids(&config, credential)?;

    let backup_path = config_path.with_file_name("opencode.json.backup");
    let previous_hash = previous_bytes
        .as_deref()
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
    let mut paths = vec![config_path.clone()];
    if previous_bytes.is_some() {
        paths.push(backup_path.clone());
    }
    let draft = SnapshotDraft::capture(
        "model_save",
        "保存 OpenCode 模型配置",
        vec!["opencode".into()],
        paths,
    )
    .map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::BackupFailed,
            Stage::Snapshot,
            &e,
            Outcome::NotWritten,
        )
    })?;
    if crate::config::read_user_file(&config_path).map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::ConfigUnavailable,
            Stage::Readback,
            &e,
            Outcome::NotWritten,
        )
    })? != previous_bytes
    {
        return Ok(SaveOpenCodeModelsOutcome::ConcurrentModification);
    }
    let _scope =
        crate::config::file_restore_scope(vec![(config_path.clone(), previous_hash.clone())])
            .map_err(|e| {
                OpenCodeModelsErrorDto::at(
                    OpenCodeModelsErrorCode::ConfigUnavailable,
                    Stage::Lock,
                    &e,
                    Outcome::NotWritten,
                )
            })?;
    let mut expected = Vec::new();
    if previous_bytes.is_some() {
        crate::config::backup_existing_file_to(&config_path, &backup_path).map_err(|e| {
            OpenCodeModelsErrorDto::at(
                OpenCodeModelsErrorCode::BackupFailed,
                Stage::Backup,
                &e,
                Outcome::NotWritten,
            )
        })?;
        expected.push((backup_path, previous_hash));
    }
    let written = match write_opencode_config_value_at_path(&config_path, &config) {
        Ok(bytes) => bytes,
        Err(primary) => {
            draft.rollback_expected(&expected).map_err(|e| {
                OpenCodeModelsErrorDto::at(
                    OpenCodeModelsErrorCode::BackupFailed,
                    Stage::Rollback,
                    &e,
                    Outcome::RollbackFailed,
                )
            })?;
            let outcome = if crate::config::read_user_file(&config_path)
                .is_ok_and(|bytes| bytes == previous_bytes)
            {
                if expected.is_empty() {
                    Outcome::NotWritten
                } else {
                    Outcome::RollbackVerified
                }
            } else {
                Outcome::Unknown
            };
            return Err(OpenCodeModelsErrorDto::at(
                OpenCodeModelsErrorCode::WriteFailed,
                Stage::Write,
                &primary,
                outcome,
            ));
        }
    };
    expected.push((
        config_path.clone(),
        Some(format!("{:x}", Sha256::digest(&written))),
    ));
    let snapshot = draft.commit_expected(Value::Null, &expected).map_err(|e| {
        OpenCodeModelsErrorDto::at(
            OpenCodeModelsErrorCode::BackupFailed,
            Stage::Snapshot,
            &e,
            Outcome::Unknown,
        )
    })?;
    let reread = crate::config::read_user_file(&config_path)
        .map_err(|e| {
            OpenCodeModelsErrorDto::at(
                OpenCodeModelsErrorCode::WriteFailed,
                Stage::Readback,
                &e,
                Outcome::Unknown,
            )
        })?
        .filter(|bytes| bytes == &written)
        .ok_or_else(|| {
            OpenCodeModelsErrorDto::with_receipt(
                OpenCodeModelsErrorCode::WriteFailed,
                TargetReceipt::failure(
                    "opencode",
                    Stage::Readback,
                    "external_change",
                    Outcome::Unknown,
                ),
            )
        })?;
    let model_count = existing_model_ids(&parse_config_object(&reread)?, &provider_id)?.len();
    Ok(SaveOpenCodeModelsOutcome::Saved {
        snapshot_id: snapshot.map(|entry| entry.snapshot_id),
        revision: revision_for(&reread),
        model_count,
        created_entries: created,
        updated_entries: updated,
    })
}

fn parse_config_object(bytes: &[u8]) -> Result<Value, OpenCodeModelsErrorDto> {
    let source = std::str::from_utf8(bytes)
        .map_err(|_| error(OpenCodeModelsErrorCode::ConfigUnavailable))?;
    crate::jsonc_document::JsoncDocument::parse(source)
        .map(|document| document.value().clone())
        .map_err(|_| error(OpenCodeModelsErrorCode::ConfigUnavailable))
}

fn providers_object(config: &Value) -> Result<&Map<String, Value>, OpenCodeModelsErrorDto> {
    match config.get("provider") {
        None => Ok(EMPTY_PROVIDERS.get_or_init(Map::new)),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::ConfigUnavailable,
        )),
    }
}

static EMPTY_PROVIDERS: OnceLock<Map<String, Value>> = OnceLock::new();

fn providers_object_mut(
    config: &mut Value,
) -> Result<&mut Map<String, Value>, OpenCodeModelsErrorDto> {
    let object = config
        .as_object_mut()
        .ok_or_else(|| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::ConfigUnavailable))?;
    if !object.get("provider").is_some_and(Value::is_object) {
        object.insert("provider".into(), json!({}));
    }
    object
        .get_mut("provider")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::ConfigUnavailable))
}

fn project_providers(
    config: &Value,
) -> Result<Vec<OpenCodeProviderSnapshot>, OpenCodeModelsErrorDto> {
    reject_secret_model_ids(config, "")?;
    let mut providers = Vec::new();
    for (id, value) in providers_object(config)? {
        if id.trim().is_empty() {
            continue;
        }
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(id)
            .to_string();
        providers.push(OpenCodeProviderSnapshot {
            id: id.clone(),
            name,
            model_ids: model_ids_from_provider(value)?,
            editable: editable_provider(config, id).is_ok(),
        });
    }
    Ok(providers)
}

// Missing npm may denote a builtin. Do not guess its transport or credentials.
fn provider_is_editable(provider: &Value) -> bool {
    provider.as_object().is_some_and(|provider| {
        provider
            .get("npm")
            .and_then(Value::as_str)
            .is_some_and(|npm| !npm.trim().is_empty())
            && provider.get("options").is_none_or(|options| {
                options.as_object().is_some_and(|options| {
                    ["baseURL", "apiKey"]
                        .iter()
                        .all(|key| options.get(*key).is_none_or(Value::is_string))
                })
            })
            && provider.get("models").is_none_or(Value::is_object)
    })
}

fn model_ids_from_provider(provider: &Value) -> Result<Vec<String>, OpenCodeModelsErrorDto> {
    let Some(models) = provider.get("models") else {
        return Ok(Vec::new());
    };
    let Some(object) = models.as_object() else {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::ConfigUnavailable,
        ));
    };
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for key in object.keys() {
        let id = key.trim();
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        ids.push(id.to_string());
    }
    Ok(ids)
}

fn existing_model_ids(
    config: &Value,
    provider_id: &str,
) -> Result<HashSet<String>, OpenCodeModelsErrorDto> {
    let Some(provider) = providers_object(config)?.get(provider_id) else {
        return Ok(HashSet::new());
    };
    Ok(model_ids_from_provider(provider)?.into_iter().collect())
}

fn existing_targets(
    existing: &HashSet<String>,
    selected: &[String],
    removed: &[String],
) -> Vec<String> {
    let mut confirmation = Vec::new();
    let mut seen = HashSet::new();
    for id in selected.iter().chain(removed) {
        if existing.contains(id) && seen.insert(id.clone()) {
            confirmation.push(id.clone());
        }
    }
    confirmation
}

fn resolve_provider_id(
    config: &Value,
    request: &SaveOpenCodeModelsRequest,
    preferred_new_id: Option<&str>,
) -> Result<String, OpenCodeModelsErrorDto> {
    let providers = providers_object(config)?;
    if let Some(id) = &request.provider_id {
        if id.trim().is_empty() || !providers.contains_key(id) {
            return Err(OpenCodeModelsErrorDto::new(
                OpenCodeModelsErrorCode::ConfigUnavailable,
            ));
        }
        return Ok(id.clone());
    }
    // A missing target is an explicit creation request, never a fallback to
    // whichever provider happens to be the only/first provider in the file.
    if request.provider_name.trim().is_empty() || !request.removed_model_ids.is_empty() {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::InvalidRequest,
        ));
    }
    let id = preferred_new_id
        .map(slugify)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slugify(request.provider_name.trim()));
    if is_managed_proxy_provider_id(&id)
        || providers.contains_key(&id)
        || config
            .get("providers")
            .is_some_and(|native| !native.is_object() || native.get(&id).is_some())
    {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::InvalidRequest,
        ));
    }
    Ok(id)
}

pub(crate) fn is_managed_proxy_provider_id(id: &str) -> bool {
    id.starts_with("fyagent-openai-opencode-") || id.starts_with("fyagent-xai-opencode-")
}

fn slugify(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "fyagent".into()
    } else {
        slug
    }
}

fn apply_provider_mutations(
    config: &mut Value,
    provider_id: &str,
    provider_name: &str,
    base_url: &str,
    api_key: &str,
    selected: &[String],
    removed: &[String],
) -> Result<(usize, usize), OpenCodeModelsErrorDto> {
    let existing = existing_model_ids(config, provider_id)?;
    let providers = providers_object_mut(config)?;
    let provider = providers
        .entry(provider_id.to_string())
        .or_insert_with(default_provider);
    if !provider_is_editable(provider) {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::ConfigUnavailable,
        ));
    }
    let object = provider
        .as_object_mut()
        .ok_or_else(|| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::WriteFailed))?;
    let display_name = if provider_name.is_empty() {
        provider_id
    } else {
        provider_name
    };
    object.insert("name".into(), json!(display_name));
    if !object.get("options").is_some_and(Value::is_object) {
        object.insert("options".into(), json!({}));
    }
    if let Some(options) = object.get_mut("options").and_then(Value::as_object_mut) {
        if !base_url.is_empty() {
            options.insert("baseURL".into(), json!(base_url));
        }
        if !api_key.is_empty() {
            options.insert("apiKey".into(), json!(api_key));
        }
    }
    if !object.get("models").is_some_and(Value::is_object) {
        object.insert("models".into(), json!({}));
    }
    let models = object
        .get_mut("models")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::WriteFailed))?;
    for id in removed {
        models.remove(id);
    }
    let mut created = 0usize;
    let mut updated = 0usize;
    for id in selected {
        if existing.contains(id) {
            updated += 1;
            if let Some(model) = models.get_mut(id) {
                if let Some(model_object) = model.as_object_mut() {
                    if !model_object.contains_key("name") {
                        model_object.insert("name".into(), json!(id));
                    }
                }
            } else {
                models.insert(id.clone(), json!({ "name": id }));
            }
        } else {
            created += 1;
            models.insert(id.clone(), json!({ "name": id }));
        }
    }
    Ok((created, updated))
}

fn default_provider() -> Value {
    json!({
        "npm": DEFAULT_NPM,
        "name": "",
        "options": {},
        "models": {}
    })
}

fn reject_secret_model_ids(
    config: &Value,
    submitted_key: &str,
) -> Result<(), OpenCodeModelsErrorDto> {
    let mut secrets = Vec::new();
    if !submitted_key.trim().is_empty() {
        secrets.push(submitted_key.trim().to_string());
    }
    for provider in providers_object(config)?.values() {
        if let Some(secret) = provider
            .pointer("/options/apiKey")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            secrets.push(secret.to_string());
        }
        for model_id in model_ids_from_provider(provider)? {
            if secrets
                .iter()
                .any(|secret| credential_matches_model_id(secret, &model_id))
            {
                return Err(OpenCodeModelsErrorDto::new(
                    OpenCodeModelsErrorCode::CredentialCollision,
                ));
            }
        }
    }
    Ok(())
}

fn project_fetched_models(
    models: Vec<super::model_fetch::FetchedModel>,
    api_key: &str,
) -> Result<FetchedModelList, OpenCodeModelsErrorDto> {
    let mut seen = HashSet::new();
    let mut projected = Vec::new();
    let mut truncated = false;
    for model in models {
        let id = model.id.trim().to_string();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        if credential_matches_model_id(api_key, &id)
            || model
                .owned_by
                .as_deref()
                .is_some_and(|owner| credential_matches_model_id(api_key, owner))
        {
            return Err(OpenCodeModelsErrorDto::new(
                OpenCodeModelsErrorCode::CredentialCollision,
            ));
        }
        if projected.len() >= MAX_MODELS {
            truncated = true;
            continue;
        }
        projected.push(FetchedModelRef {
            id,
            owned_by: model.owned_by,
        });
    }
    Ok(FetchedModelList {
        models: projected,
        truncated,
    })
}

fn normalize_ids(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for raw in ids {
        let id = raw.trim();
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        result.push(id.to_string());
    }
    result
}

fn credential_matches_model_id(credential: &str, model_id: &str) -> bool {
    let credential = credential.trim();
    !credential.is_empty() && model_id.trim().contains(credential)
}

fn issue_overwrite_token(
    request: &SaveOpenCodeModelsRequest,
    selected: &[String],
    removed: &[String],
) -> String {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let pending = PendingOverwrite {
        request_digest: request_digest(request, selected, removed),
        expected_revision: request.expected_revision.clone(),
        expires_at: Instant::now() + OVERWRITE_TOKEN_TTL,
    };
    let mut pending_overwrites = lock_pending();
    let now = Instant::now();
    pending_overwrites.retain(|_, item| item.expires_at + OVERWRITE_TOKEN_EXPIRED_RETENTION > now);
    pending_overwrites.insert(token.clone(), pending);
    token
}

fn consume_overwrite_token(
    token: &str,
    request: &SaveOpenCodeModelsRequest,
    selected: &[String],
    removed: &[String],
) -> Result<PendingOverwrite, OpenCodeModelsErrorDto> {
    let pending = lock_pending().remove(token).ok_or_else(|| {
        OpenCodeModelsErrorDto::new(OpenCodeModelsErrorCode::OverwriteTokenInvalid)
    })?;
    if pending.expires_at <= Instant::now() {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::OverwriteTokenExpired,
        ));
    }
    if !constant_time_equals(
        &pending.request_digest,
        &request_digest(request, selected, removed),
    ) {
        return Err(OpenCodeModelsErrorDto::new(
            OpenCodeModelsErrorCode::OverwriteTokenInvalid,
        ));
    }
    Ok(pending)
}

fn lock_pending() -> std::sync::MutexGuard<'static, HashMap<String, PendingOverwrite>> {
    pending_overwrites()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn request_digest(
    request: &SaveOpenCodeModelsRequest,
    selected: &[String],
    removed: &[String],
) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(overwrite_mac_key())
        .expect("the fixed-size overwrite MAC key is always valid");
    mac.update(b"fyagent-opencode-overwrite-v2");
    update_optional_string(&mut mac, request.provider_id.as_deref());
    update_length_prefixed(&mut mac, request.provider_name.trim().as_bytes());
    update_length_prefixed(&mut mac, request.base_url.trim().as_bytes());
    update_optional_string(&mut mac, request.expected_revision.as_deref());
    for id in selected {
        update_length_prefixed(&mut mac, id.as_bytes());
    }
    mac.update(&(selected.len() as u64).to_be_bytes());
    for id in removed {
        update_length_prefixed(&mut mac, id.as_bytes());
    }
    mac.update(&(removed.len() as u64).to_be_bytes());
    let api_key_digest = mac_bytes(api_key_mac_key(), request.api_key.as_bytes());
    update_length_prefixed(&mut mac, &api_key_digest);
    mac_bytes_from_mac(mac)
}

fn update_length_prefixed(mac: &mut HmacSha256, bytes: &[u8]) {
    mac.update(&(bytes.len() as u64).to_be_bytes());
    mac.update(bytes);
}

fn update_optional_string(mac: &mut HmacSha256, value: Option<&str>) {
    match value {
        Some(value) => {
            mac.update(&[1]);
            update_length_prefixed(mac, value.as_bytes());
        }
        None => mac.update(&[0]),
    }
}

fn mac_bytes(key: &[u8; 32], bytes: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("the fixed-size MAC key is always valid");
    mac.update(bytes);
    mac_bytes_from_mac(mac)
}

fn mac_bytes_from_mac(mac: HmacSha256) -> [u8; 32] {
    let bytes = mac.finalize().into_bytes();
    let mut output = [0u8; 32];
    output.copy_from_slice(&bytes);
    output
}

fn constant_time_equals(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn revision_for(bytes: &[u8]) -> String {
    mac_bytes(revision_mac_key(), bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn revision_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

fn overwrite_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

fn api_key_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

fn random_mac_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    key[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    key[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    key
}

#[cfg(test)]
mod tests;
