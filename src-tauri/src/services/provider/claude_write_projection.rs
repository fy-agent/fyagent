//! Claude-only consent. Paths, credentials, inputs and bytes never cross IPC.
use std::{
    cell::Cell,
    collections::VecDeque,
    fs,
    io::Read,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use super::{live, ProviderService, QuickSetupApplyFailureCode, QUICK_SETUP_CLAUDE_PROVIDER_ID};
use crate::{
    app_config::AppType,
    config::{self, FileWriteTarget},
    error::AppError,
    provider::Provider,
    services::mcp::McpService,
    store::AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const TTL: Duration = Duration::from_secs(180);
const CAPACITY: usize = 16;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const STORE_BYTES: usize = 128 * 1024 * 1024;
static PREVIEWS: OnceLock<Mutex<VecDeque<Draft>>> = OnceLock::new();

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeFileTarget {
    ClaudeSettings,
    ClaudeMcp,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeQuickSetupPreview {
    contract_version: u8,
    pub(crate) preview_id: String,
    pub(crate) write_targets: Vec<FileWriteTarget>,
    preserved_paths: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeQuickSetupApplyRequest {
    pub preview_id: String,
}
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeOverall {
    Applied,
    Partial,
    Stale,
    RolledBack,
    Unknown,
}
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeProviderState {
    Applied,
    RolledBack,
    Unchanged,
    Unknown,
}
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeFileState {
    Applied,
    Unchanged,
    /// An attempted write failed; exact preimage is retained or restored.
    /// This says nothing about Provider or the other file.
    RolledBack,
    Conflict,
    NotAttempted,
    Unknown,
}
#[derive(Serialize)]
pub struct ClaudeFileOutcome {
    target: ClaudeFileTarget,
    state: ClaudeFileState,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeQuickSetupOutcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) snapshot_id: Option<String>,
    contract_version: u8,
    pub(crate) overall: ClaudeOverall,
    provider_state: ClaudeProviderState,
    files: Vec<ClaudeFileOutcome>,
}
impl ClaudeQuickSetupOutcome {
    pub fn unknown() -> Self {
        Self::empty(
            ClaudeOverall::Unknown,
            ClaudeProviderState::Unknown,
            ClaudeFileState::Unknown,
        )
    }
    fn stale() -> Self {
        Self::empty(
            ClaudeOverall::Stale,
            ClaudeProviderState::Unchanged,
            ClaudeFileState::NotAttempted,
        )
    }
    fn empty(
        overall: ClaudeOverall,
        provider_state: ClaudeProviderState,
        state: ClaudeFileState,
    ) -> Self {
        Self {
            snapshot_id: None,
            contract_version: 1,
            overall,
            provider_state,
            files: [
                ClaudeFileTarget::ClaudeSettings,
                ClaudeFileTarget::ClaudeMcp,
            ]
            .into_iter()
            .map(|target| ClaudeFileOutcome { target, state })
            .collect(),
        }
    }
}

// Batch presets receive the user's key only at apply. Bind the independent
// MCP projection at review time, including assignments which can change the
// projection even when neither of Claude's files has changed yet.
pub(super) fn batch_mcp(
    state: &AppState,
    takeover: bool,
) -> Result<([u8; 32], Option<String>), AppError> {
    let servers = McpService::get_all_servers(state)?;
    let path = config::get_claude_mcp_path();
    let before = ProjectedFile::read(&path)?;
    let after = root_projection(&before, &servers, takeover)?;
    let mut digest = Sha256::new();
    digest.update(Sha256::digest(path.as_os_str().as_encoded_bytes()));
    digest.update(Sha256::digest(
        zeroize::Zeroizing::new(
            serde_json::to_vec(&servers)
                .map_err(|_| AppError::Config("claude_preview_json_invalid".into()))?,
        )
        .as_slice(),
    ));
    for v in [&before, &after] {
        digest.update([u8::from(v.is_some())]);
        digest.update(Sha256::digest(v.as_deref().unwrap_or_default()));
    }
    let destination = if before != after {
        Some(config::file_write_target(&path)?.path)
    } else {
        None
    };
    Ok((digest.finalize().into(), destination))
}

fn root_projection(
    before: &Option<Vec<u8>>,
    servers: &indexmap::IndexMap<String, crate::app_config::McpServer>,
    takeover: bool,
) -> Result<Option<Vec<u8>>, AppError> {
    if takeover || servers.is_empty() {
        return Ok(before.clone());
    }
    let root = before
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| AppError::Config("claude_preview_json_invalid".into()))?
        .unwrap_or_else(|| json!({}));
    Ok(Some(config::json_file_contents(
        &crate::claude_mcp::build_collection_projection(&root, servers)?,
    )?))
}

struct ProjectedFile {
    target: ClaudeFileTarget,
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    attempted: Cell<bool>,
    write_failed: Cell<bool>,
}
impl ProjectedFile {
    fn read(path: &PathBuf) -> Result<Option<Vec<u8>>, AppError> {
        config::file_write_target(path)?;
        match fs::File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| AppError::io(path, e))?;
                if bytes.len() > MAX_BYTES {
                    return Err(AppError::Config("claude_preview_too_large".into()));
                }
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AppError::io(path, e)),
        }
    }
    fn changed(&self) -> bool {
        self.before != self.after
    }
    fn write(&self) -> Result<(), AppError> {
        if !self.changed() {
            return Ok(());
        }
        // The existing writer checks ownership under its own mutex. Keep this
        // scope around one file only: DB/local-settings writes have other owners.
        let hash = self
            .before
            .as_ref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        let _owned = config::file_restore_scope(vec![(self.path.clone(), hash)])?;
        let bytes = self
            .after
            .as_deref()
            .ok_or_else(|| AppError::Config("claude_projection_missing".into()))?;
        self.attempted.set(true);
        let result = config::atomic_write(&self.path, bytes);
        self.write_failed.set(result.is_err());
        result
    }
    fn outcome(&self, transaction_failed: bool) -> ClaudeFileOutcome {
        let failed = transaction_failed || self.write_failed.get();
        let state = match Self::read(&self.path) {
            Err(_) => ClaudeFileState::Unknown,
            Ok(current) if current == self.after && !failed => {
                if self.changed() {
                    ClaudeFileState::Applied
                } else {
                    ClaudeFileState::Unchanged
                }
            }
            Ok(current) if current == self.before => {
                if failed && self.changed() && self.attempted.get() {
                    ClaudeFileState::RolledBack
                } else if self.changed() && self.attempted.get() {
                    ClaudeFileState::Unknown
                } else if self.changed() {
                    ClaudeFileState::NotAttempted
                } else {
                    ClaudeFileState::Unchanged
                }
            }
            Ok(current) if current == self.after => ClaudeFileState::Unknown,
            Ok(_) => ClaudeFileState::Conflict,
        };
        ClaudeFileOutcome {
            target: self.target,
            state,
        }
    }
}
pub(super) struct ClaudeWriteProjection {
    provider: Provider,
    inputs: Value,
    files: Vec<ProjectedFile>,
}
impl ClaudeWriteProjection {
    fn capture(state: &AppState, request: &Provider) -> Result<Self, AppError> {
        if request.id != QUICK_SETUP_CLAUDE_PROVIDER_ID || request.uses_subscription_proxy() {
            return Err(AppError::Config("claude_preview_request_invalid".into()));
        }
        ProviderService::reject_quick_setup_secret_collisions(&AppType::Claude, request)?;
        ProviderService::validate_quick_setup_base_url(&AppType::Claude, request)?;
        let mut provider = super::ProviderCredentials::merge_edit(&state.db, "claude", request)?;
        let existing = state.db.get_provider_by_id(&provider.id, "claude")?;
        ProviderService::normalize_provider_if_claude(&AppType::Claude, &mut provider);
        ProviderService::validate_provider_settings(&AppType::Claude, &provider)?;
        live::normalize_provider_common_config_for_storage(
            &state.db,
            &AppType::Claude,
            &mut provider,
        )?;
        ProviderService::normalize_usage_script_credential_overrides(
            &AppType::Claude,
            &mut provider,
        );
        if let Some(existing) = &existing {
            provider.in_failover_queue = existing.in_failover_queue;
        }
        let backup = futures::executor::block_on(state.db.get_live_backup("claude"))?;
        let takeover = backup.is_some()
            || state
                .proxy_service
                .detect_takeover_in_live_config_for_app(&AppType::Claude);
        let servers = McpService::get_all_servers(state)?;
        let settings_path = config::get_claude_settings_path();
        let root_path = config::get_claude_mcp_path();
        let settings_before = ProjectedFile::read(&settings_path)?;
        let root_before = ProjectedFile::read(&root_path)?;
        let parse = |bytes: &Option<Vec<u8>>| -> Result<Value, AppError> {
            bytes
                .as_ref()
                .map(|bytes| {
                    serde_json::from_slice(bytes)
                        .map_err(|_| AppError::Config("claude_preview_json_invalid".into()))
                })
                .unwrap_or_else(|| Ok(json!({})))
        };
        let settings = if takeover {
            let projected = futures::executor::block_on(
                state
                    .proxy_service
                    .build_claude_live_from_provider_while_proxy_active(&provider),
            )
            .map_err(AppError::Message)?;
            live::sanitize_claude_settings_for_live(&projected)
        } else {
            let mut effective = provider.clone();
            effective.settings_config = live::build_effective_settings_with_common_config(
                &state.db,
                &AppType::Claude,
                &provider,
            )?;
            live::build_claude_quick_setup_live_projection(&parse(&settings_before)?, &effective)?
        };
        let root_after = root_projection(&root_before, &servers, takeover)?;
        let inputs = json!({
            "provider": provider, "existing": existing,
            "localCurrent": crate::settings::get_current_provider(&AppType::Claude),
            "dbCurrent": state.db.get_current_provider("claude")?,
            "snippet": state.db.get_config_snippet("claude")?, "servers": servers,
            "backup": backup.as_ref().map(|b| (&b.app_type, &b.original_config, &b.backed_up_at)),
            "takeover": takeover,
        });
        Ok(Self {
            provider,
            inputs,
            files: vec![
                ProjectedFile {
                    target: ClaudeFileTarget::ClaudeSettings,
                    path: settings_path,
                    before: settings_before,
                    after: Some(config::json_file_contents(&settings)?),
                    attempted: Cell::new(false),
                    write_failed: Cell::new(false),
                },
                ProjectedFile {
                    target: ClaudeFileTarget::ClaudeMcp,
                    path: root_path,
                    before: root_before,
                    after: root_after,
                    attempted: Cell::new(false),
                    write_failed: Cell::new(false),
                },
            ],
        })
    }
    fn matches(&self, current: &Self) -> bool {
        self.inputs == current.inputs
            && self
                .files
                .iter()
                .zip(&current.files)
                .all(|(a, b)| a.path == b.path && a.before == b.before && a.after == b.after)
    }
    pub(super) fn write_settings(&self) -> Result<(), AppError> {
        self.files[0].write()
    }
    pub(super) fn write_root(&self) -> Result<(), AppError> {
        self.files[1].write()
    }
    pub(super) fn snapshots(&self) -> Vec<super::QuickSetupFileSnapshot> {
        self.files
            .iter()
            .filter(|file| file.changed())
            .map(|file| super::QuickSetupFileSnapshot {
                path: file.path.clone(),
                bytes: file.before.clone(),
            })
            .collect()
    }
    fn size(&self) -> usize {
        self.files
            .iter()
            .map(|file| {
                file.before.as_ref().map_or(0, Vec::len) + file.after.as_ref().map_or(0, Vec::len)
            })
            .sum::<usize>()
            + self.inputs.to_string().len()
    }
}
struct Draft {
    id: String,
    created: Instant,
    projection: ClaudeWriteProjection,
}
fn store() -> &'static Mutex<VecDeque<Draft>> {
    PREVIEWS.get_or_init(|| Mutex::new(VecDeque::new()))
}

impl ProviderService {
    pub fn preview_claude_quick_setup(
        state: &AppState,
        provider: Provider,
    ) -> Result<ClaudeQuickSetupPreview, AppError> {
        let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("claude"));
        let projection = ClaudeWriteProjection::capture(state, &provider)?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut dto = ClaudeQuickSetupPreview {
            contract_version: 1,
            preview_id: id.clone(),
            write_targets: Vec::new(),
            preserved_paths: Vec::new(),
        };
        for file in &projection.files {
            let target = config::file_write_target(&file.path)?;
            if file.changed() {
                dto.write_targets.push(target);
            } else {
                dto.preserved_paths.push(target.path);
            }
        }
        let size = projection.size();
        if size > STORE_BYTES {
            return Err(AppError::Config("claude_preview_too_large".into()));
        }
        let mut drafts = store()
            .lock()
            .map_err(|_| AppError::Config("claude_preview_unavailable".into()))?;
        drafts.retain(|draft| draft.created.elapsed() < TTL);
        while drafts.len() >= CAPACITY
            || drafts
                .iter()
                .map(|draft| draft.projection.size())
                .sum::<usize>()
                + size
                > STORE_BYTES
        {
            drafts.pop_front();
        }
        drafts.push_back(Draft {
            id,
            created: Instant::now(),
            projection,
        });
        Ok(dto)
    }
    pub fn apply_claude_quick_setup_preview(
        state: &AppState,
        request: ClaudeQuickSetupApplyRequest,
    ) -> ClaudeQuickSetupOutcome {
        Self::apply_claude_preview_checked(state, request, || true)
    }
    pub(super) fn apply_claude_preview_checked(
        state: &AppState,
        request: ClaudeQuickSetupApplyRequest,
        admitted: impl FnOnce() -> bool,
    ) -> ClaudeQuickSetupOutcome {
        if uuid::Uuid::parse_str(&request.preview_id)
            .ok()
            .filter(|id| {
                id.get_version() == Some(uuid::Version::Random)
                    && id.to_string() == request.preview_id
            })
            .is_none()
        {
            return ClaudeQuickSetupOutcome::stale();
        }
        let draft = store().lock().ok().and_then(|mut drafts| {
            drafts.retain(|draft| draft.created.elapsed() < TTL);
            let index = drafts
                .iter()
                .position(|draft| draft.id == request.preview_id)?;
            drafts.remove(index)
        });
        let Some(draft) = draft else {
            return ClaudeQuickSetupOutcome::stale();
        };
        let Ok(_transaction) = crate::services::change_snapshot::transaction_lock() else {
            return ClaudeQuickSetupOutcome::unknown();
        };
        let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("claude"));
        if draft.created.elapsed() >= TTL || !admitted() {
            return ClaudeQuickSetupOutcome::stale();
        }
        let projected = draft.projection;
        match ClaudeWriteProjection::capture(state, &projected.provider) {
            Ok(current) if projected.matches(&current) => {}
            _ => return ClaudeQuickSetupOutcome::stale(),
        }
        let _scope = crate::config::file_mutation_scope();
        let Ok(mut snapshot) = super::snapshot::Capture::start(
            state,
            "claude",
            "model_save",
            projected.provider.uses_subscription_proxy(),
            Some(&projected.provider.name),
            &[&projected.provider.id],
            false,
        ) else {
            return ClaudeQuickSetupOutcome::unknown();
        };
        let result = Self::apply_provider_activation_with_claude_projection_locked(
            state,
            AppType::Claude,
            projected.provider.clone(),
            Some(&projected),
        );
        let failed = result.is_err();
        let files: Vec<_> = projected
            .files
            .iter()
            .map(|file| file.outcome(failed))
            .collect();
        let verified_files = files.iter().all(|file| {
            matches!(
                file.state,
                ClaudeFileState::Applied | ClaudeFileState::Unchanged
            )
        });
        let (overall, provider_state) = match result {
            Ok(_) => (
                if verified_files {
                    ClaudeOverall::Applied
                } else {
                    ClaudeOverall::Partial
                },
                ClaudeProviderState::Applied,
            ),
            Err(error)
                if error.code == QuickSetupApplyFailureCode::ApplyFailedRolledBack
                    && files.iter().all(|file| {
                        matches!(
                            file.state,
                            ClaudeFileState::RolledBack
                                | ClaudeFileState::Unchanged
                                | ClaudeFileState::NotAttempted
                        )
                    }) =>
            {
                (ClaudeOverall::RolledBack, ClaudeProviderState::RolledBack)
            }
            Err(_) => (ClaudeOverall::Unknown, ClaudeProviderState::Unknown),
        };
        let snapshot_id = if matches!(overall, ClaudeOverall::Applied | ClaudeOverall::Partial) {
            match snapshot.finish(state) {
                Ok(id) => id,
                Err(_) => return ClaudeQuickSetupOutcome::unknown(),
            }
        } else {
            if overall == ClaudeOverall::Unknown {
                snapshot.preserve_staged();
            }
            None
        };
        ClaudeQuickSetupOutcome {
            snapshot_id,
            contract_version: 1,
            overall,
            provider_state,
            files,
        }
    }
}

#[cfg(test)]
mod tests;
