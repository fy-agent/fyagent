//! Cross-app batch preset assembly service.
//!
//! Previews and applies a single user-pasted API key across multiple selected
//! configurable clients (`workbuddy`, `codex`, `claude`, `opencode`, `omp`,
//! `grokbuild`). Each target executes through its authoritative atomic writer
//! with pre-write backup, readback verification, and independent per-target
//! rollback. A failed batch compensates already published targets in reverse order.

use super::headers::distribution as header_plan;
use super::model_overview::{inspect_target, NativeTargetDetails};
use crate::services::change_snapshot::receipts::{Outcome, Stage, TargetReceipt};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod distribution;
pub(crate) use distribution::{
    plan_distribution_target, DistributionBlocker, DistributionTargetPlan,
};

use super::{
    claude_write_projection::ClaudeOverall, ClaudeQuickSetupApplyRequest, ProviderService,
};
use crate::{
    app_config::AppType,
    omp_config::{self, OmpFileStatus, OmpModelInput, OmpProviderPatch},
    provider::{Provider, ProviderMeta},
    services::{
        opencode_models::{
            get_opencode_model_snapshot, save_opencode_models_with_preferred_id,
            SaveOpenCodeModelsOutcome, SaveOpenCodeModelsRequest,
        },
        provider_api::{validate_credential_scope, ApiProtocol},
        workbuddy::{
            get_workbuddy_model_ids, get_workbuddy_status, save_workbuddy_models,
            SaveWorkBuddyModelsOutcome, SaveWorkBuddyModelsRequest,
        },
    },
    store::AppState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BatchSetupTargetId {
    Workbuddy,
    Codex,
    Claude,
    Opencode,
    Omp,
    Grokbuild,
}

impl BatchSetupTargetId {
    fn installed(self, state: &AppState) -> bool {
        use crate::services::external_agents::AgentCatalogId;
        let agent = match self {
            Self::Workbuddy => AgentCatalogId::WorkBuddy,
            Self::Codex => AgentCatalogId::Codex,
            Self::Claude => AgentCatalogId::ClaudeCode,
            Self::Opencode => AgentCatalogId::OpenCode,
            Self::Omp => AgentCatalogId::Omp,
            Self::Grokbuild => AgentCatalogId::GrokBuild,
        };
        crate::agent_install::configuration_target_installed(agent, state)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Omp => "omp",
            Self::Grokbuild => "grokbuild",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchSetupTargetSpec {
    pub target: BatchSetupTargetId,
    pub provider_id: String,
    pub provider_name: String,
    pub base_url: String,
    pub model_id: String,
    #[serde(default)]
    pub extra_model_ids: Vec<String>,
    #[serde(default)]
    pub protocol: Option<ApiProtocol>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchProviderPreviewRequest {
    pub targets: Vec<BatchSetupTargetSpec>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProviderPreviewItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) headers: Option<header_plan::HeaderProjectionSummary>,
    pub target: BatchSetupTargetId,
    pub paths: Vec<String>,
    pub base_url: String,
    pub model_id: String,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProviderPreviewResult {
    pub items: Vec<BatchProviderPreviewItem>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchProviderApplyRequest {
    pub api_key: String,
    pub targets: Vec<BatchSetupTargetSpec>,
}

impl fmt::Debug for BatchProviderApplyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatchProviderApplyRequest")
            .field("api_key", &"[REDACTED]")
            .field("target_count", &self.targets.len())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BatchTargetStatus {
    Applied,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTargetOutcome {
    pub target: BatchSetupTargetId,
    pub status: BatchTargetStatus,
    pub receipt: TargetReceipt,
    pub message: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProviderApplyResult {
    pub outcomes: Vec<BatchTargetOutcome>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchPreview {
    pub preview_id: String,
    #[serde(flatten)]
    pub preview: BatchProviderPreviewResult,
}

#[derive(PartialEq, Eq)]
struct Baseline {
    header_evidence: (String, String),
    destination: String,
    revision: String,
    overwrite: bool,
    paths: Vec<String>,
}

struct PreviewTicket {
    id: String,
    issued: std::time::Instant,
    request: [u8; 32],
    source: Option<CloneOrigin>,
    targets: Vec<Baseline>,
}

static PREVIEWS: std::sync::Mutex<std::collections::VecDeque<PreviewTicket>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

fn spec_digest(targets: &[BatchSetupTargetSpec]) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    let json = serde_json::to_vec(targets).map_err(|_| "invalid_request")?;
    Ok(Sha256::digest(json).into())
}

// The raw saved source and secret stay native. A ticket can only compare
// the evidence for this process, never serve as portable credential material.
#[derive(PartialEq, Eq)]
pub(super) struct CloneOrigin {
    target: BatchSetupTargetId,
    provider_id: String,
    fingerprint: [u8; 32],
}
impl CloneOrigin {
    pub(super) fn bind(details: &NativeTargetDetails) -> Result<Self, String> {
        let key = details
            .api_key
            .as_deref()
            .ok_or("来源当前不可用，请重新选择")?;
        static SALT: std::sync::LazyLock<uuid::Uuid> = std::sync::LazyLock::new(uuid::Uuid::new_v4);
        let mut mac =
            Hmac::<Sha256>::new_from_slice(SALT.as_bytes()).map_err(|_| "无法核对来源")?;
        let evidence = serde_json::to_vec(&(&details.snapshot, &details.extra_model_ids))
            .map_err(|_| "无法核对来源")?;
        mac.update(&(evidence.len() as u64).to_be_bytes());
        mac.update(&evidence);
        mac.update(key.as_bytes());
        Ok(Self {
            target: details.snapshot.target,
            provider_id: details.snapshot.provider_id.clone().unwrap_or_default(),
            fingerprint: mac.finalize().into_bytes().into(),
        })
    }
    fn current(&self, state: &AppState) -> bool {
        Self::bind(&inspect_target(state, self.target)).is_ok_and(|value| value == *self)
    }
}

fn baseline(
    state: &AppState,
    spec: &BatchSetupTargetSpec,
    source: Option<&CloneOrigin>,
) -> Option<(Baseline, header_plan::HeaderProjection)> {
    let ids = collect_model_ids(spec);
    let raw = spec.provider_id.trim();
    let prefixed = format!("fyagent-{raw}");
    let mut destination = match spec.target {
        BatchSetupTargetId::Codex => super::QUICK_SETUP_CODEX_PROVIDER_ID,
        BatchSetupTargetId::Claude => super::QUICK_SETUP_CLAUDE_PROVIDER_ID,
        BatchSetupTargetId::Grokbuild => super::QUICK_SETUP_GROKBUILD_PROVIDER_ID,
        _ => raw,
    }
    .to_owned();
    let (revision, overwrite, paths) = match spec.target {
        BatchSetupTargetId::Workbuddy => {
            let status = futures::executor::block_on(get_workbuddy_status()).ok()?;
            let models = futures::executor::block_on(get_workbuddy_model_ids()).ok()?;
            if models.revision != status.revision {
                return None;
            }
            (
                status.revision.unwrap_or_else(|| "missing".into()),
                ids.iter().any(|id| models.ids.contains(id)),
                vec![status.path],
            )
        }
        BatchSetupTargetId::Opencode => {
            let snapshot = get_opencode_model_snapshot().ok()?;
            destination = snapshot
                .providers
                .iter()
                .find(|p| p.editable && (p.id == raw || p.id == prefixed))
                .map(|p| p.id.clone())
                .unwrap_or_else(|| {
                    if snapshot.providers.iter().any(|p| p.id == raw) {
                        prefixed.clone()
                    } else {
                        raw.to_owned()
                    }
                });
            let collision = snapshot.providers.iter().any(|p| {
                p.id == raw || p.id == prefixed || p.model_ids.iter().any(|id| ids.contains(id))
            });
            (
                snapshot.revision.unwrap_or_else(|| "missing".into()),
                collision,
                vec![snapshot.path],
            )
        }
        BatchSetupTargetId::Omp => {
            let config = omp_config::read_omp_config().ok()?;
            if !raw.starts_with("fyagent-") && !config.providers.iter().any(|p| p.id == raw) {
                destination = prefixed.clone();
            }
            let collision = config
                .providers
                .iter()
                .any(|p| p.id == raw || p.id == prefixed);
            (
                format!("{}|{}", config.models_revision, config.config_revision),
                collision,
                vec![config.models_path, config.config_path],
            )
        }
        target => {
            use sha2::{Digest, Sha256};
            let app = match target {
                BatchSetupTargetId::Codex => AppType::Codex,
                BatchSetupTargetId::Claude => AppType::Claude,
                BatchSetupTargetId::Grokbuild => AppType::GrokBuild,
                _ => return None,
            };
            let mut digest = Sha256::new();
            let name = app.as_str();
            let current = state.db.get_current_provider(name).ok()?;
            let existing = state.db.get_provider_by_id(&destination, name).ok()?;
            let backup = futures::executor::block_on(state.db.get_live_backup(name)).ok()?;
            let takeover = backup.is_some()
                || state
                    .proxy_service
                    .detect_takeover_in_live_config_for_app(&app);
            let inputs = Zeroizing::new(
                serde_json::to_vec(&(
                    current,
                    existing,
                    crate::settings::snapshot_current_provider(&app).ok()?,
                    state.db.get_config_snippet(name).ok()?,
                    takeover,
                    backup
                        .as_ref()
                        .map(|b| (&b.app_type, &b.original_config, &b.backed_up_at)),
                ))
                .ok()?,
            );
            digest.update(Sha256::digest(inputs.as_slice()));
            let files = super::snapshot_quick_setup_live(&app).ok()?;
            let overwrite = files.iter().any(|file| file.bytes.is_some());
            for file in files {
                digest.update(Sha256::digest(file.path.as_os_str().as_encoded_bytes()));
                digest.update([u8::from(file.bytes.is_some())]);
                digest.update(Sha256::digest(
                    Zeroizing::new(file.bytes.unwrap_or_default()).as_slice(),
                ));
            }
            let mut paths: Vec<_> = ProviderService::quick_setup_write_targets(&app)
                .ok()?
                .into_iter()
                .map(|t| t.path)
                .collect();
            if app == AppType::Claude {
                let (evidence, root) =
                    super::claude_write_projection::batch_mcp(state, takeover).ok()?;
                digest.update(evidence);
                paths.extend(root);
            }
            (format!("{:x}", digest.finalize()), overwrite, paths)
        }
    };
    let headers = if let Some(from) = source {
        let provider = state
            .db
            .get_provider_by_id(&from.provider_id, from.target.as_str())
            .ok()?;
        if provider.is_none()
            && matches!(
                from.target,
                BatchSetupTargetId::Codex
                    | BatchSetupTargetId::Claude
                    | BatchSetupTargetId::Grokbuild
            )
        {
            return None;
        }
        header_plan::inspect_origin(
            &state.db,
            Some((from.target, &from.provider_id, provider.as_ref())),
            spec.target,
            &destination,
            &spec.base_url,
        )
    } else {
        header_plan::inspect(&state.db, None, spec.target, &destination, &spec.base_url)
    };
    Some((
        Baseline {
            header_evidence: (
                headers.source_fingerprint.clone(),
                headers.target_fingerprint.clone(),
            ),
            destination,
            revision,
            overwrite,
            paths,
        },
        headers,
    ))
}

pub(super) fn check_rotation_target(
    state: &AppState,
    spec: &BatchSetupTargetSpec,
    item: &mut BatchProviderPreviewItem,
) {
    if !item.ready {
        return;
    }
    match baseline(state, spec, None) {
        Some((b, headers)) if b.paths == item.paths && headers.can_write_direct() => return,
        Some((_, headers)) if !headers.can_write_direct() => {
            item.headers = Some(headers.summary);
            item.warning = Some("需先核对请求头。请在原软件中更新密钥，或检查后重新预览。".into());
        }
        _ => item.warning = Some("无法核对当前配置，请重新预览。".into()),
    }
    item.ready = false;
}

pub(crate) fn issue_preview(
    state: &AppState,
    request: BatchProviderPreviewRequest,
) -> Result<BatchPreview, String> {
    issue_bound_preview(state, request, None)
}
pub(super) fn issue_bound_preview(
    state: &AppState,
    request: BatchProviderPreviewRequest,
    source: Option<CloneOrigin>,
) -> Result<BatchPreview, String> {
    let mut preview = preview_batch_provider_setup(state, request.clone())?;
    let mut targets = Vec::with_capacity(request.targets.len());
    for (item, spec) in preview.items.iter_mut().zip(&request.targets) {
        if !item.ready {
            continue;
        }
        if !spec.target.installed(state) {
            item.ready = false;
            item.paths.clear();
            item.warning = Some(INSTALL_WARNING.into());
            continue;
        }
        if let Some((current, headers)) =
            baseline(state, spec, source.as_ref()).filter(|(b, _)| b.paths.starts_with(&item.paths))
        {
            item.paths.clone_from(&current.paths);
            if !headers.can_write_direct() {
                item.ready = false;
                item.warning =
                    Some("请求头需要单独核对。请先检查来源和目标的设置，再重新预览。".into());
                item.headers = Some(headers.summary);
                continue;
            }
            if current.overwrite {
                item.warning = Some("已有同名模型或配置，确认后会更新服务地址和密钥".into());
            }
            targets.push(current);
        } else {
            item.ready = false;
            item.warning
                .get_or_insert_with(|| "无法核对当前配置，请重新预览".into());
        }
    }
    let preview_id = uuid::Uuid::new_v4().to_string();
    if targets.len() == request.targets.len() {
        let ticket = PreviewTicket {
            source,
            id: preview_id.clone(),
            issued: std::time::Instant::now(),
            request: spec_digest(&request.targets)?,
            targets,
        };
        let mut cache = PREVIEWS.lock().map_err(|_| "lock_unavailable")?;
        if cache.len() >= 128 {
            cache.pop_front();
        }
        cache.push_back(ticket);
    }
    Ok(BatchPreview {
        preview_id,
        preview,
    })
}

fn stale_target(spec: &BatchSetupTargetSpec) -> BatchTargetOutcome {
    BatchTargetOutcome {
        target: spec.target,
        paths: Vec::new(),
        status: BatchTargetStatus::Failed,
        receipt: TargetReceipt::failure(
            spec.target.as_str(),
            Stage::Readback,
            "preview_stale",
            Outcome::NotWritten,
        ),
        message: "配置或预览已变化，本次未写入，请重新预览".into(),
    }
}

pub(crate) fn apply_preview(
    state: &AppState,
    request: BatchProviderApplyRequest,
    id: &str,
) -> Result<BatchProviderApplyResult, String> {
    apply_bound_preview(state, request, id, None)
}
pub(super) fn apply_bound_preview(
    state: &AppState,
    request: BatchProviderApplyRequest,
    id: &str,
    source: Option<CloneOrigin>,
) -> Result<BatchProviderApplyResult, String> {
    if request.targets.is_empty() || request.targets.len() > 8 {
        return Err("invalid_request".into());
    }
    let ticket = {
        let mut cache = PREVIEWS.lock().map_err(|_| "lock_unavailable")?;
        cache
            .iter()
            .position(|p| p.id == id)
            .and_then(|i| cache.remove(i))
    };
    let digest = spec_digest(&request.targets)?;
    let Some(ticket) = ticket.filter(|ticket| {
        ticket.issued.elapsed().as_secs() < 300
            && ticket.request == digest
            && ticket.source == source
            && ticket.targets.len() == request.targets.len()
            // Clones are independent. Each destination is revalidated
            // just before its write. A preset stays all-or-nothing.
            && (source.is_some() || request
                .targets
                .iter()
                .zip(&ticket.targets)
                .all(|(spec, expected)| {
                    spec.target.installed(state)
                        && baseline(state, spec, source.as_ref()).is_some_and(|(observed, h)| {
                            observed == *expected && h.can_write_direct()
                        })
                }))
    }) else {
        return Ok(BatchProviderApplyResult {
            outcomes: request.targets.iter().map(stale_target).collect(),
        });
    };
    apply_checked(
        state,
        request,
        Some(&ticket.targets),
        ticket.source.as_ref(),
    )
}

pub fn preview_batch_provider_setup(
    state: &AppState,
    request: BatchProviderPreviewRequest,
) -> Result<BatchProviderPreviewResult, String> {
    if request.targets.is_empty() || request.targets.len() > 8 {
        return Err("请选择至少 1 个目标应用".to_string());
    }
    let mut items = Vec::with_capacity(request.targets.len());
    for spec in request.targets {
        items.push(preview_single_target(state, &spec));
    }
    Ok(BatchProviderPreviewResult { items })
}

const INSTALL_WARNING: &str = "无法确认目标软件是否已安装。请检查安装状态后重新预览。";

// A preset specifies the user's final per-client selection. It cannot authorize
// an additional protocol change or accept a partial list on their behalf.
fn selection_warning(spec: &BatchSetupTargetSpec) -> Option<&'static str> {
    let Some(protocol) = spec
        .protocol
        .or_else(|| distribution::default_protocol(spec.target))
    else {
        return Some("无法确认目标软件支持的协议，请重新选择");
    };
    let requested = std::iter::once(&spec.model_id)
        .chain(&spec.extra_model_ids)
        .cloned()
        .collect::<Vec<_>>();
    let plan: DistributionTargetPlan =
        plan_distribution_target(spec.target, protocol, &requested, false);
    if plan.ready() {
        return None;
    }
    Some(match plan.blockers.first() {
        Some(DistributionBlocker::InvalidModels) => "模型标识无效，请重新选择模型",
        Some(DistributionBlocker::UnsupportedProtocol) if plan.conversion.is_some() => {
            "所选协议不适用，请确认服务商提供对应协议的地址后重新选择"
        }
        Some(DistributionBlocker::UnsupportedProtocol) => {
            "目标软件不支持所选协议，请更换服务或目标软件"
        }
        Some(DistributionBlocker::UnsupportedHeaders) => {
            "目标软件无法保留自定义请求头，请更换目标软件"
        }
        None => "此处只能设置一个模型，请选定一个模型后重新预览",
    })
}

fn preview_single_target(
    state: &AppState,
    spec: &BatchSetupTargetSpec,
) -> BatchProviderPreviewItem {
    let base_url = spec.base_url.trim().to_string();
    let model_id = spec.model_id.trim().to_string();
    let warning = if spec.target.installed(state) {
        selection_warning(spec)
    } else {
        Some(INSTALL_WARNING)
    };
    if let Some(warning) = warning {
        return BatchProviderPreviewItem {
            headers: None,
            target: spec.target,
            paths: Vec::new(),
            base_url,
            model_id,
            ready: false,
            warning: Some(warning.into()),
        };
    }
    match spec.target {
        BatchSetupTargetId::Workbuddy => {
            match futures::executor::block_on(get_workbuddy_status()) {
                Ok(status) => BatchProviderPreviewItem {
                    headers: None,
                    target: spec.target,
                    paths: vec![status.path],
                    base_url,
                    model_id,
                    ready: true,
                    warning: None,
                },
                Err(_) => BatchProviderPreviewItem {
                    headers: None,
                    target: spec.target,
                    paths: Vec::new(),
                    base_url,
                    model_id,
                    ready: false,
                    warning: Some("无法读取 WorkBuddy 配置文件，请检查权限".to_string()),
                },
            }
        }
        BatchSetupTargetId::Codex | BatchSetupTargetId::Claude | BatchSetupTargetId::Grokbuild => {
            let app_type = match spec.target {
                BatchSetupTargetId::Codex => AppType::Codex,
                BatchSetupTargetId::Claude => AppType::Claude,
                BatchSetupTargetId::Grokbuild => AppType::GrokBuild,
                _ => unreachable!(),
            };
            match ProviderService::quick_setup_write_targets(&app_type) {
                Ok(targets) => BatchProviderPreviewItem {
                    headers: None,
                    target: spec.target,
                    paths: targets.into_iter().map(|t| t.path).collect(),
                    base_url,
                    model_id,
                    ready: true,
                    warning: None,
                },
                Err(_) => BatchProviderPreviewItem {
                    headers: None,
                    target: spec.target,
                    paths: Vec::new(),
                    base_url,
                    model_id,
                    ready: false,
                    warning: Some("无法解析目标配置文件路径".to_string()),
                },
            }
        }
        BatchSetupTargetId::Opencode => match get_opencode_model_snapshot() {
            Ok(snapshot) => BatchProviderPreviewItem {
                headers: None,
                target: spec.target,
                paths: vec![snapshot.path],
                base_url,
                model_id,
                ready: true,
                warning: None,
            },
            Err(_) => BatchProviderPreviewItem {
                headers: None,
                target: spec.target,
                paths: Vec::new(),
                base_url,
                model_id,
                ready: false,
                warning: Some("无法读取 OpenCode 配置文件（可能存在语法错误）".to_string()),
            },
        },
        BatchSetupTargetId::Omp => match omp_config::read_omp_config() {
            Ok(read) => {
                let warning = if matches!(read.models_file_status, OmpFileStatus::LegacyJsonOnly) {
                    Some("检测到旧版 models.json，请先运行一次 omp 迁移为 models.yml".to_string())
                } else if matches!(read.models_file_status, OmpFileStatus::InvalidYaml)
                    || matches!(read.config_file_status, OmpFileStatus::InvalidYaml)
                {
                    Some("检测到无效 YAML 语法，已跳过以保护原文件".to_string())
                } else {
                    None
                };
                BatchProviderPreviewItem {
                    headers: None,
                    target: spec.target,
                    paths: vec![read.models_path, read.config_path],
                    base_url,
                    model_id,
                    ready: warning.is_none(),
                    warning,
                }
            }
            Err(_) => BatchProviderPreviewItem {
                headers: None,
                target: spec.target,
                paths: Vec::new(),
                base_url,
                model_id,
                ready: false,
                warning: Some("无法读取 omp 配置目录".to_string()),
            },
        },
    }
}

pub fn normalize_batch_api_key(raw: &str) -> Result<Zeroizing<String>, String> {
    let trimmed = Zeroizing::new(raw.trim().to_string());
    if trimmed.is_empty() {
        return Err("请输入有效的 API Key".to_string());
    }
    if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err("API Key 包含非法控制字符或超出长度限制".to_string());
    }
    Ok(trimmed)
}

pub fn apply_batch_provider_setup(
    state: &AppState,
    request: BatchProviderApplyRequest,
) -> Result<BatchProviderApplyResult, String> {
    apply_checked(state, request, None, None)
}

fn apply_checked(
    state: &AppState,
    request: BatchProviderApplyRequest,
    targets: Option<&[Baseline]>,
    source: Option<&CloneOrigin>,
) -> Result<BatchProviderApplyResult, String> {
    if request.targets.is_empty() || request.targets.len() > 8 {
        return Err("请选择至少 1 个目标应用".to_string());
    }
    let api_key = normalize_batch_api_key(&request.api_key)?;
    let mut outcomes = Vec::with_capacity(request.targets.len());
    let mut failed = false;
    for (index, spec) in request.targets.iter().enumerate() {
        if failed {
            outcomes.push(BatchTargetOutcome {
                target: spec.target,
                status: BatchTargetStatus::Failed,
                receipt: TargetReceipt::failure(
                    spec.target.as_str(),
                    Stage::Write,
                    "batch_stopped",
                    Outcome::NotWritten,
                ),
                message: "上一项未完成，本次未写入".to_string(),
                paths: Vec::new(),
            });
            continue;
        }
        let mut outcome = apply_single_target(
            state,
            spec,
            api_key.as_str(),
            source,
            targets.map(|t| &t[index]),
        );
        if outcome.status == BatchTargetStatus::Failed {
            failed = source.is_none();
            if matches!(
                spec.target,
                BatchSetupTargetId::Workbuddy | BatchSetupTargetId::Opencode
            ) && outcome.receipt.stage == Stage::Readback
                && outcome.receipt.snapshot_id.is_some()
            {
                compensate_target(state, &mut outcome);
            }
            // The undo service takes the domain lock and checks every current
            // postimage. Never authorize a forced overwrite during compensation.
            // A clone has an independent result and undo handle per target.
            // Keep successful destinations if another client fails later.
            if source.is_none() {
                for previous in outcomes.iter_mut().rev() {
                    compensate_target(state, previous);
                }
            }
        }
        outcomes.push(outcome);
    }
    Ok(BatchProviderApplyResult { outcomes })
}

fn compensate_target(state: &AppState, item: &mut BatchTargetOutcome) {
    use crate::services::{change_snapshot, snapshot_domains::ManagedSnapshotDomain};
    let receipt = &mut item.receipt;
    item.status = BatchTargetStatus::Failed;
    receipt.stage = Stage::Rollback;
    let Some(id) = receipt.snapshot_id.as_deref() else {
        if receipt
            .after_revision
            .as_ref()
            .is_some_and(|after| after == &receipt.before_revision)
        {
            receipt.outcome = Outcome::NotWritten;
            receipt.reason = "no_change";
            item.message = "配置已是目标值，无需恢复".into();
        } else {
            receipt.outcome = Outcome::Unknown;
            receipt.reason = "readback_failed";
            item.message = "未取得恢复记录，请重新检查配置".into();
        }
        return;
    };
    match change_snapshot::undo(id, false, None, &ManagedSnapshotDomain(state)) {
        Ok(result) if result.status == "undone" => {
            receipt.outcome = Outcome::RollbackVerified;
            receipt.reason = "batch_stopped";
            receipt.after_revision = Some(receipt.before_revision.clone());
            item.message = "其他目标未完成，已验证恢复原配置".into();
        }
        result => {
            receipt.outcome = Outcome::RollbackFailed;
            receipt.reason = if result.is_ok_and(|result| result.status == "conflict") {
                "external_change"
            } else {
                "rollback_failed"
            };
            receipt.after_revision = None;
            item.message = "无法安全恢复，请检查配置和变更历史".into();
        }
    }
}

fn collect_model_ids(spec: &BatchSetupTargetSpec) -> Vec<String> {
    let mut ids = vec![spec.model_id.trim().to_string()];
    for extra in &spec.extra_model_ids {
        let trimmed = extra.trim();
        if !trimmed.is_empty() && !ids.iter().any(|existing| existing == trimmed) {
            ids.push(trimmed.to_string());
        }
    }
    ids
}

fn build_provider_for_app(
    app_type: &AppType,
    spec: &BatchSetupTargetSpec,
    api_key: &str,
) -> Result<Provider, String> {
    let protocol = ApiProtocol::for_target(app_type.as_str(), spec.protocol)
        .map_err(|_| "当前目标不支持所选 API 协议".to_string())?;
    let name = spec.provider_name.trim().to_string();
    let base_url = spec.base_url.trim().to_string();
    let model_id = spec.model_id.trim().to_string();
    if name.is_empty() || base_url.is_empty() || model_id.is_empty() {
        return Err("供应商名称、服务地址与模型 ID 不能为空".to_string());
    }
    validate_credential_scope(&base_url, api_key, protocol)
        .map_err(|_| "当前服务地址不符合安全传输要求".to_string())?;

    let (id, settings_config) = match app_type {
        AppType::Claude => (
            "fyagent-v2-quick-setup-claude",
            serde_json::json!({
                "env": {
                    "ANTHROPIC_BASE_URL": base_url,
                    "ANTHROPIC_AUTH_TOKEN": api_key,
                    "ANTHROPIC_MODEL": model_id,
                }
            }),
        ),
        AppType::Codex => {
            let quote = |v: &str| serde_json::to_string(v).unwrap_or_else(|_| "\"\"".to_string());
            let config = format!(
                "model_provider = \"custom\"\nmodel = {}\n\n[model_providers.custom]\nname = {}\nbase_url = {}\nwire_api = {}\nrequires_openai_auth = true",
                quote(&model_id),
                quote(&name),
                quote(&base_url),
                quote(protocol.wire_name()),
            );
            (
                "fyagent-v2-quick-setup-codex",
                serde_json::json!({
                    "auth": { "OPENAI_API_KEY": api_key },
                    "config": config,
                }),
            )
        }
        AppType::GrokBuild => {
            let model_v = toml_edit::Value::from(model_id.as_str()).to_string();
            let name_v = toml_edit::Value::from(name.as_str()).to_string();
            let endpoint_v = toml_edit::Value::from(base_url.as_str()).to_string();
            let key_v = toml_edit::Value::from(api_key).to_string();
            (
                "fyagent-v2-quick-setup-grokbuild",
                serde_json::json!({
                    "config": format!(
                        "[models]\ndefault = {model_v}\n\n[model.{model_v}]\nmodel = {model_v}\nbase_url = {endpoint_v}\nname = {name_v}\napi_key = {key_v}\napi_backend = \"{}\"\ncontext_window = {}\n",
                        crate::grok_config::DEFAULT_API_BACKEND,
                        crate::grok_config::DEFAULT_CONTEXT_WINDOW,
                    )
                }),
            )
        }
        _ => return Err("不支持的目标应用".to_string()),
    };

    let mut provider = Provider::with_id(id.to_string(), name, settings_config, None);
    provider.category = Some("custom".to_string());
    provider.notes = Some("Configured via FyAgent Batch Preset Setup".to_string());
    if protocol == ApiProtocol::Chat {
        provider
            .meta
            .get_or_insert_with(ProviderMeta::default)
            .image_extension_configured = Some(true);
    }
    Ok(provider)
}

fn apply_single_target(
    state: &AppState,
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    source: Option<&CloneOrigin>,
    expected: Option<&Baseline>,
) -> BatchTargetOutcome {
    if !spec.target.installed(state) {
        return BatchTargetOutcome {
            message: INSTALL_WARNING.into(),
            ..stale_target(spec)
        };
    }
    if let Some(warning) = selection_warning(spec) {
        return BatchTargetOutcome {
            target: spec.target,
            status: BatchTargetStatus::Failed,
            receipt: TargetReceipt::failure(
                spec.target.as_str(),
                Stage::PathPolicy,
                "invalid_request",
                Outcome::NotWritten,
            ),
            message: warning.into(),
            paths: Vec::new(),
        };
    }
    let admitted = || {
        spec.target.installed(state)
            && source.is_none_or(|s| s.current(state))
            && baseline(state, spec, source).is_some_and(|(current, headers)| {
                headers.can_write_direct() && expected.is_none_or(|v| *v == current)
            })
    };
    if !admitted() {
        return stale_target(spec);
    }
    match spec.target {
        BatchSetupTargetId::Workbuddy => apply_workbuddy_checked(spec, api_key, expected),
        BatchSetupTargetId::Codex => {
            apply_codex_or_grok(state, AppType::Codex, spec, api_key, admitted)
        }
        BatchSetupTargetId::Grokbuild => {
            apply_codex_or_grok(state, AppType::GrokBuild, spec, api_key, admitted)
        }
        BatchSetupTargetId::Claude => apply_claude(state, spec, api_key, expected, admitted),
        BatchSetupTargetId::Opencode => apply_opencode_checked(spec, api_key, expected),
        BatchSetupTargetId::Omp => apply_omp_checked(spec, api_key, expected),
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EDIT_WAITING_TARGET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EDIT_WORKBUDDY_AFTER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn apply_workbuddy(spec: &BatchSetupTargetSpec, api_key: &str) -> BatchTargetOutcome {
    apply_workbuddy_checked(spec, api_key, None)
}

fn apply_workbuddy_checked(
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    expected: Option<&Baseline>,
) -> BatchTargetOutcome {
    let status = match futures::executor::block_on(get_workbuddy_status()) {
        Ok(s) => s,
        Err(error) => {
            let mut receipt = error.into_save_receipt();
            receipt.outcome = Outcome::NotWritten;
            return BatchTargetOutcome {
                target: BatchSetupTargetId::Workbuddy,
                status: BatchTargetStatus::Failed,
                receipt,
                message: "无法读取 WorkBuddy 当前状态，本次未写入".to_string(),
                paths: Vec::new(),
            };
        }
    };
    let paths = vec![status.path.clone()];
    let before = status.revision.clone().unwrap_or_else(|| "missing".into());
    if expected.is_some_and(|b| b.revision != before || b.paths != paths) {
        return stale_target(spec);
    }
    let mut req = SaveWorkBuddyModelsRequest {
        base_url: spec.base_url.trim().to_string(),
        api_key: api_key.to_string(),
        allow_no_api_key: false,
        selected_model_ids: collect_model_ids(spec),
        manual_model_ids: Vec::new(),
        removed_model_ids: Vec::new(),
        clear_existing_api_keys: false,
        expected_revision: status.revision,
        overwrite_token: None,
    };
    let outcome = match futures::executor::block_on(save_workbuddy_models(req.clone())) {
        Ok(SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired { token, .. }) => {
            if expected.is_some_and(|b| !b.overwrite) {
                return stale_target(spec);
            }
            req.overwrite_token = Some(token);
            futures::executor::block_on(save_workbuddy_models(req))
        }
        other => other,
    };
    match outcome {
        Ok(SaveWorkBuddyModelsOutcome::Saved {
            revision,
            snapshot_id,
            ..
        }) => {
            #[cfg(test)]
            if EDIT_WORKBUDDY_AFTER_WRITE.replace(false) {
                let file = crate::services::workbuddy::current_paths().models;
                let raw = std::fs::read_to_string(&file).unwrap();
                std::fs::write(
                    file,
                    raw.replace("synthetic-original-key", "synthetic-editor-key"),
                )
                .unwrap();
            }
            let readback = futures::executor::block_on(get_workbuddy_model_ids());
            if readback.as_ref().is_ok_and(|actual| {
                actual.revision.as_ref() == Some(&revision)
                    && collect_model_ids(spec)
                        .iter()
                        .all(|id| actual.ids.contains(id))
            }) {
                BatchTargetOutcome {
                    target: BatchSetupTargetId::Workbuddy,
                    status: BatchTargetStatus::Applied,
                    receipt: TargetReceipt::confirmed("workbuddy", snapshot_id)
                        .revisions(before, Some(revision)),
                    message: "已写入并生效".to_string(),
                    paths,
                }
            } else {
                BatchTargetOutcome {
                    target: BatchSetupTargetId::Workbuddy,
                    status: BatchTargetStatus::Failed,
                    receipt: TargetReceipt {
                        snapshot_id,
                        ..TargetReceipt::failure(
                            "workbuddy",
                            Stage::Readback,
                            readback.err().map_or("readback_failed", |error| {
                                error.into_save_receipt().reason
                            }),
                            Outcome::Unknown,
                        )
                        .revisions(before, None)
                    },
                    message: "写入后配置未通过核对，请重新检查".to_string(),
                    paths,
                }
            }
        }
        Ok(
            SaveWorkBuddyModelsOutcome::ConcurrentModification
            | SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired { .. },
        ) => BatchTargetOutcome {
            target: BatchSetupTargetId::Workbuddy,
            status: BatchTargetStatus::Failed,
            receipt: TargetReceipt::failure(
                spec.target.as_str(),
                Stage::Write,
                "external_change",
                Outcome::NotWritten,
            )
            .revisions(before, None),
            message: "检测到外部并发修改，已放弃覆盖以保护原文件".to_string(),
            paths,
        },
        Err(error) => {
            let mut receipt = error.into_save_receipt().revisions(before, None);
            let message = match receipt.outcome {
                Outcome::NotWritten if receipt.stage == Stage::Lock => {
                    "配置文件正被占用，未写入 WorkBuddy 配置。请稍后重试。"
                }
                Outcome::NotWritten => "未写入 WorkBuddy 配置。请检查配置和文件权限后再试。",
                Outcome::RollbackVerified => {
                    receipt.after_revision = Some(receipt.before_revision.clone());
                    "WorkBuddy 配置保存失败，已恢复原配置。"
                }
                Outcome::RollbackFailed => "WorkBuddy 配置恢复失败，请检查当前配置和备份。",
                _ => "无法确认 WorkBuddy 配置是否已保存。请检查当前配置后再试。",
            };
            BatchTargetOutcome {
                target: BatchSetupTargetId::Workbuddy,
                status: BatchTargetStatus::Failed,
                receipt,
                message: message.into(),
                paths,
            }
        }
    }
}

fn apply_codex_or_grok(
    state: &AppState,
    app_type: AppType,
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    admitted: impl FnOnce() -> bool,
) -> BatchTargetOutcome {
    let paths = ProviderService::quick_setup_write_targets(&app_type)
        .map(|list| list.into_iter().map(|t| t.path).collect::<Vec<_>>())
        .unwrap_or_default();
    let provider = match build_provider_for_app(&app_type, spec, api_key) {
        Ok(p) => p,
        Err(msg) => {
            return BatchTargetOutcome {
                target: spec.target,
                status: BatchTargetStatus::Failed,
                receipt: TargetReceipt::failure(
                    spec.target.as_str(),
                    Stage::PathPolicy,
                    "invalid_request",
                    Outcome::NotWritten,
                ),
                message: msg,
                paths,
            };
        }
    };
    match ProviderService::apply_quick_setup_checked(state, app_type, provider, admitted) {
        Ok(saved) => BatchTargetOutcome {
            target: spec.target,
            status: BatchTargetStatus::Applied,
            receipt: TargetReceipt::confirmed(spec.target.as_str(), saved.snapshot_id),
            message: if saved.value.warnings.iter().any(|v| v == "mcp_sync_failed") {
                "模型已写入，工具服务尚未同步。请检查工具设置并重新同步。".into()
            } else {
                "已写入本地配置，请在目标软件中核对。".into()
            },
            paths,
        },
        Err(error) => BatchTargetOutcome {
            target: spec.target,
            status: BatchTargetStatus::Failed,
            receipt: error.receipt(spec.target.as_str()),
            message: "本次配置未完成，请查看保存结果".to_string(),
            paths,
        },
    }
}

fn apply_claude(
    state: &AppState,
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    expected: Option<&Baseline>,
    admitted: impl FnOnce() -> bool,
) -> BatchTargetOutcome {
    let paths = ProviderService::quick_setup_write_targets(&AppType::Claude)
        .map(|list| list.into_iter().map(|t| t.path).collect::<Vec<_>>())
        .unwrap_or_default();
    let paths = expected.map(|b| b.paths.clone()).unwrap_or(paths);
    let provider = match build_provider_for_app(&AppType::Claude, spec, api_key) {
        Ok(p) => p,
        Err(msg) => {
            return BatchTargetOutcome {
                target: BatchSetupTargetId::Claude,
                status: BatchTargetStatus::Failed,
                receipt: TargetReceipt::failure(
                    spec.target.as_str(),
                    Stage::PathPolicy,
                    "invalid_request",
                    Outcome::NotWritten,
                ),
                message: msg,
                paths,
            };
        }
    };
    let preview = match ProviderService::preview_claude_quick_setup(state, provider) {
        Ok(p) => p,
        Err(_) => {
            return BatchTargetOutcome {
                target: BatchSetupTargetId::Claude,
                status: BatchTargetStatus::Failed,
                receipt: TargetReceipt::failure(
                    spec.target.as_str(),
                    Stage::Readback,
                    "readback_failed",
                    Outcome::NotWritten,
                ),
                message: "无法预览 Claude 配置，本次未修改原文件。请检查配置后重试。".to_string(),
                paths,
            };
        }
    };
    let outcome = ProviderService::apply_claude_preview_checked(
        state,
        ClaudeQuickSetupApplyRequest {
            preview_id: preview.preview_id,
        },
        admitted,
    );
    if outcome.overall == ClaudeOverall::Applied {
        BatchTargetOutcome {
            target: BatchSetupTargetId::Claude,
            status: BatchTargetStatus::Applied,
            receipt: TargetReceipt::confirmed("claude", outcome.snapshot_id),
            message: "已写入 Claude 配置，请在 Claude 中核对。".into(),
            paths,
        }
    } else {
        BatchTargetOutcome {
            target: BatchSetupTargetId::Claude,
            status: BatchTargetStatus::Failed,
            receipt: match outcome.overall {
                ClaudeOverall::Stale => TargetReceipt::failure(
                    "claude",
                    Stage::Write,
                    "external_change",
                    Outcome::NotWritten,
                ),
                ClaudeOverall::RolledBack => TargetReceipt::failure(
                    "claude",
                    Stage::Write,
                    "write_failed",
                    Outcome::RollbackVerified,
                ),
                ClaudeOverall::Partial => TargetReceipt::failure(
                    "claude",
                    Stage::Rollback,
                    "rollback_failed",
                    Outcome::RollbackFailed,
                ),
                _ => TargetReceipt::failure(
                    "claude",
                    Stage::Readback,
                    "readback_failed",
                    Outcome::Unknown,
                ),
            },
            message: "Claude 配置未完成，请查看保存结果".to_string(),
            paths,
        }
    }
}

#[cfg(test)]
fn apply_opencode(spec: &BatchSetupTargetSpec, api_key: &str) -> BatchTargetOutcome {
    apply_opencode_checked(spec, api_key, None)
}

fn apply_opencode_checked(
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    expected: Option<&Baseline>,
) -> BatchTargetOutcome {
    let snapshot = match get_opencode_model_snapshot() {
        Ok(s) => s,
        Err(_) => {
            return BatchTargetOutcome {
                target: BatchSetupTargetId::Opencode,
                status: BatchTargetStatus::Failed,
                receipt: TargetReceipt::failure(
                    spec.target.as_str(),
                    Stage::Readback,
                    "readback_failed",
                    Outcome::NotWritten,
                ),
                message: "无法读取 OpenCode 配置文件，已跳过写入".to_string(),
                paths: Vec::new(),
            };
        }
    };
    let paths = vec![snapshot.path.clone()];
    let preferred_slug = spec.provider_id.trim();
    let fyagent_prefixed = format!("fyagent-{preferred_slug}");
    let existing_editable_id = snapshot
        .providers
        .iter()
        .find(|p| p.editable && (p.id == preferred_slug || p.id == fyagent_prefixed))
        .map(|p| p.id.clone());
    let preferred_new_id = if existing_editable_id.is_some() {
        None
    } else if snapshot.providers.iter().any(|p| p.id == preferred_slug) {
        Some(fyagent_prefixed)
    } else {
        Some(preferred_slug.to_string())
    };
    let before = snapshot
        .revision
        .clone()
        .unwrap_or_else(|| "missing".into());
    if expected.is_some_and(|b| b.revision != before || b.paths != paths) {
        return stale_target(spec);
    }
    let mut req = SaveOpenCodeModelsRequest {
        provider_id: existing_editable_id,
        provider_name: spec.provider_name.trim().to_string(),
        base_url: spec.base_url.trim().to_string(),
        api_key: api_key.to_string(),
        selected_model_ids: collect_model_ids(spec),
        removed_model_ids: Vec::new(),
        expected_revision: snapshot.revision,
        overwrite_token: None,
    };
    let outcome =
        match save_opencode_models_with_preferred_id(req.clone(), preferred_new_id.as_deref()) {
            Ok(SaveOpenCodeModelsOutcome::OverwriteConfirmationRequired { token, .. }) => {
                if expected.is_some_and(|b| !b.overwrite) {
                    return stale_target(spec);
                }
                req.overwrite_token = Some(token);
                save_opencode_models_with_preferred_id(req, preferred_new_id.as_deref())
            }
            other => other,
        };
    match outcome {
        Ok(SaveOpenCodeModelsOutcome::Saved {
            revision,
            snapshot_id,
            ..
        }) => {
            if !get_opencode_model_snapshot()
                .is_ok_and(|actual| actual.revision.as_ref() == Some(&revision))
            {
                return BatchTargetOutcome {
                    target: spec.target,
                    status: BatchTargetStatus::Failed,
                    paths,
                    message: "写入后配置未通过核对，请重新检查".into(),
                    receipt: TargetReceipt {
                        snapshot_id,
                        ..TargetReceipt::failure(
                            "opencode",
                            Stage::Readback,
                            "readback_failed",
                            Outcome::Unknown,
                        )
                        .revisions(before, None)
                    },
                };
            }
            BatchTargetOutcome {
                target: BatchSetupTargetId::Opencode,
                status: BatchTargetStatus::Applied,
                receipt: TargetReceipt::confirmed("opencode", snapshot_id)
                    .revisions(before, Some(revision)),
                message: "已写入 OpenCode 配置并同步密钥".to_string(),
                paths,
            }
        }
        Ok(SaveOpenCodeModelsOutcome::ConcurrentModification) => BatchTargetOutcome {
            target: BatchSetupTargetId::Opencode,
            status: BatchTargetStatus::Failed,
            receipt: TargetReceipt::failure(
                spec.target.as_str(),
                Stage::Write,
                "external_change",
                Outcome::NotWritten,
            ),
            message: "检测到外部并发修改，未覆盖文件".to_string(),
            paths,
        },
        _ => BatchTargetOutcome {
            target: BatchSetupTargetId::Opencode,
            status: BatchTargetStatus::Failed,
            receipt: outcome
                .err()
                .and_then(|error| error.receipt.map(|r| *r))
                .unwrap_or_else(|| {
                    TargetReceipt::failure(
                        spec.target.as_str(),
                        Stage::Write,
                        "write_failed",
                        Outcome::Unknown,
                    )
                }),
            message: "OpenCode 配置未完成，请查看保存结果".to_string(),
            paths,
        },
    }
}

#[cfg(test)]
pub(crate) fn apply_omp(spec: &BatchSetupTargetSpec, api_key: &str) -> BatchTargetOutcome {
    apply_omp_checked(spec, api_key, None)
}

fn apply_omp_checked(
    spec: &BatchSetupTargetSpec,
    api_key: &str,
    expected: Option<&Baseline>,
) -> BatchTargetOutcome {
    let read_before = omp_config::read_omp_config().ok();
    let paths = read_before
        .as_ref()
        .map(|r| vec![r.models_path.clone(), r.config_path.clone()])
        .unwrap_or_default();
    let Some(current) = read_before else {
        return BatchTargetOutcome {
            target: spec.target,
            status: BatchTargetStatus::Failed,
            receipt: TargetReceipt::failure(
                spec.target.as_str(),
                Stage::Readback,
                "readback_failed",
                Outcome::NotWritten,
            ),
            message: "无法读取 omp 配置，请检查文件权限".into(),
            paths,
        };
    };
    let before = format!("{}|{}", current.models_revision, current.config_revision);
    if expected.is_some_and(|b| b.revision != before || b.paths != paths) {
        return stale_target(spec);
    }
    let omp_api = match spec.protocol {
        Some(ApiProtocol::Responses) => "openai-responses",
        _ => "openai-completions",
    };
    let models = collect_model_ids(spec)
        .into_iter()
        .map(|id| OmpModelInput { id, name: None })
        .collect::<Vec<_>>();
    let raw_id = spec.provider_id.trim();
    let already_exists = current.providers.iter().any(|p| p.id == raw_id);
    let omp_id = if raw_id.starts_with("fyagent-") || already_exists {
        raw_id.to_string()
    } else {
        format!("fyagent-{raw_id}")
    };
    let patch = OmpProviderPatch {
        id: omp_id,
        base_url: spec.base_url.trim().to_string(),
        api: omp_api.to_string(),
        api_key: Some(api_key.to_string()),
        auth: Some("apiKey".to_string()),
        models,
    };
    let default_selector = format!("{}/{}", patch.id, spec.model_id.trim());
    match omp_config::apply_omp_provider_direct(
        patch.clone(),
        Some(default_selector.clone()),
        Some((current.models_revision, current.config_revision)),
    ) {
        Ok((saved, checkpoint)) => {
            let verified = omp_config::read_omp_config()
                .map(|after| {
                    after.models_revision == saved.models_revision
                        && after.config_revision == saved.config_revision
                        && after.default_model.as_deref() == Some(default_selector.as_str())
                        && after.providers.iter().any(|p| p.id == patch.id)
                })
                .unwrap_or(false);
            if verified {
                BatchTargetOutcome {
                    target: BatchSetupTargetId::Omp,
                    status: BatchTargetStatus::Applied,
                    receipt: TargetReceipt::confirmed("omp", saved.snapshot_id).revisions(
                        before,
                        Some(format!(
                            "{}|{}",
                            saved.models_revision, saved.config_revision
                        )),
                    ),
                    message: "已更新 omp 模型与默认配置".to_string(),
                    paths: vec![saved.models_path, saved.config_path],
                }
            } else {
                let restored = checkpoint.rollback().is_ok();
                BatchTargetOutcome {
                    target: BatchSetupTargetId::Omp,
                    status: BatchTargetStatus::Failed,
                    receipt: TargetReceipt {
                        snapshot_id: saved.snapshot_id,
                        ..TargetReceipt::failure(
                            "omp",
                            Stage::Rollback,
                            if restored {
                                "readback_failed"
                            } else {
                                "rollback_failed"
                            },
                            if restored {
                                Outcome::RollbackVerified
                            } else {
                                Outcome::RollbackFailed
                            },
                        )
                        .revisions(before.clone(), restored.then_some(before))
                    },
                    message: "omp 配置校验未通过，请检查恢复结果".to_string(),
                    paths,
                }
            }
        }
        Err(receipt) => BatchTargetOutcome {
            target: BatchSetupTargetId::Omp,
            status: BatchTargetStatus::Failed,
            receipt: *receipt,
            message: "无法确认 omp 配置是否已保存。请检查当前配置后再试。".to_string(),
            paths,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod distribution_preview;
    mod targets;

    fn review_spec() -> BatchSetupTargetSpec {
        BatchSetupTargetSpec {
            target: BatchSetupTargetId::Omp,
            provider_id: "example".into(),
            provider_name: "example".into(),
            base_url: "https://gateway.example.test/v1".into(),
            model_id: "test-model".into(),
            extra_model_ids: Vec::new(),
            protocol: Some(ApiProtocol::Chat),
        }
    }
    #[test]
    #[serial_test::serial]
    fn source512_batch_rejects_foreign_live_headers_and_never_returns_values() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(temp.path());
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Codex;
        spec.protocol = Some(ApiProtocol::Responses);
        let path = crate::codex_config::get_codex_config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let live="model_provider='other'\n[model_providers.custom]\nhttp_headers={ 'X-Route'='private-value' }";
        std::fs::write(&path, live).unwrap();
        let preview = issue_preview(
            &state,
            BatchProviderPreviewRequest {
                targets: vec![spec.clone()],
            },
        )
        .unwrap();
        let wire = serde_json::to_value(&preview).unwrap();
        assert!(
            !preview.preview.items[0].ready,
            "must not approve foreign headers"
        );
        assert!(!wire.to_string().contains("private-value"));
        assert!(wire["items"][0]["headers"]["rows"].is_array());
        let out = apply_preview(
            &state,
            BatchProviderApplyRequest {
                targets: vec![spec],
                api_key: "synthetic-example-key".into(),
            },
            &preview.preview_id,
        )
        .unwrap();
        assert_eq!(out.outcomes[0].receipt.outcome, Outcome::NotWritten);
        assert_eq!(std::fs::read_to_string(path).unwrap(), live);
    }
    #[test]
    #[serial_test::serial]
    fn source512_file_changed_waiting_for_writer_is_not_overwritten() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        super::super::tests::with_test_home(|state, _| {
            let mut spec = review_spec();
            spec.target = BatchSetupTargetId::Codex;
            spec.protocol = Some(ApiProtocol::Responses);
            let path = crate::codex_config::get_codex_config_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let first = issue_preview(
                state,
                BatchProviderPreviewRequest {
                    targets: vec![spec.clone()],
                },
            )
            .unwrap();
            assert!(first.preview.items[0].ready);
            EDIT_WAITING_TARGET.set(true);
            let result = apply_preview(
                state,
                BatchProviderApplyRequest {
                    targets: vec![spec],
                    api_key: "synthetic-test-key".into(),
                },
                &first.preview_id,
            )
            .unwrap();
            assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
            assert_eq!(
                std::fs::read_to_string(path).unwrap(),
                "model='later-change'"
            );
        });
    }

    #[test]
    #[serial_test::serial]
    fn review_batch_omp_rollback_receipt() {
        let _env = crate::omp_config::test_support::TestOmpEnv::new();
        crate::omp_config::test_support::arm_config_write_fault();
        let failed = apply_omp(&review_spec(), "synthetic-test");
        assert_eq!(failed.receipt.outcome, Outcome::RollbackVerified);
        assert_eq!(failed.receipt.reason, "permission_denied");
        crate::omp_config::test_support::arm_config_write_fault_with_external_models(
            b"providers: {}\n".to_vec(),
        );
        let failed = apply_omp(&review_spec(), "synthetic-test");
        assert_eq!(failed.receipt.outcome, Outcome::RollbackFailed);
    }

    #[test]
    #[serial_test::serial]
    fn review_postwrite_rows_unavailable_keeps_snapshot() {
        let result = super::super::tests::with_test_home(|state, _| {
            let mut spec = review_spec();
            spec.target = BatchSetupTargetId::Codex;
            spec.protocol = Some(ApiProtocol::Responses);
            super::super::snapshot::FAIL_ROWS_AFTER_WRITE.set(true);
            apply_codex_or_grok(
                state,
                AppType::Codex,
                &spec,
                "synthetic-example-key",
                || true,
            )
        });
        assert_eq!(result.receipt.outcome, Outcome::Unknown);
        assert!(result.receipt.snapshot_id.is_some());
    }

    #[test]
    #[serial_test::serial]
    fn review_preview_before_same_name_creation_is_stale() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(temp.path());
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Opencode;
        let preview = issue_preview(
            &state,
            BatchProviderPreviewRequest {
                targets: vec![spec.clone()],
            },
        )
        .unwrap();
        assert!(preview.preview.items[0].ready);
        assert_eq!(
            apply_opencode(&spec, "synthetic-external-key").status,
            BatchTargetStatus::Applied
        );
        let current = get_opencode_model_snapshot().unwrap().revision;
        let result = apply_preview(
            &state,
            BatchProviderApplyRequest {
                targets: vec![spec],
                api_key: "synthetic-replacement".into(),
            },
            &preview.preview_id,
        )
        .unwrap();
        assert_eq!(result.outcomes[0].receipt.outcome, Outcome::NotWritten);
        assert_eq!(result.outcomes[0].receipt.reason, "preview_stale");
        assert_eq!(get_opencode_model_snapshot().unwrap().revision, current);
    }

    #[test]
    #[serial_test::serial]
    fn review_native_ticket_is_single_use_and_binds_the_ordered_request() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        let _env = crate::omp_config::test_support::TestOmpEnv::new();
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let request = BatchProviderPreviewRequest {
            targets: vec![review_spec()],
        };
        let apply = BatchProviderApplyRequest {
            targets: request.targets.clone(),
            api_key: "synthetic-test-credential".into(),
        };
        let first = issue_preview(&state, request.clone()).unwrap();
        let json = serde_json::to_value(&first).unwrap();
        assert_eq!(json["previewId"], first.preview_id);
        assert_eq!(json["items"][0]["ready"], true);
        assert_eq!(
            apply_preview(&state, apply.clone(), &first.preview_id)
                .unwrap()
                .outcomes[0]
                .receipt
                .outcome,
            Outcome::Confirmed
        );
        let next = issue_preview(&state, request.clone()).unwrap();
        assert!(next.preview.items[0].warning.is_some());
        let mut changed = apply.clone();
        changed.targets[0].base_url = "https://other.example.test/v1".into();
        assert_eq!(
            apply_preview(&state, changed, &next.preview_id)
                .unwrap()
                .outcomes[0]
                .receipt
                .reason,
            "preview_stale"
        );
        assert_eq!(
            apply_preview(&state, apply.clone(), &next.preview_id)
                .unwrap()
                .outcomes[0]
                .receipt
                .reason,
            "preview_stale"
        );
        let expired = issue_preview(&state, request).unwrap();
        PREVIEWS
            .lock()
            .unwrap()
            .iter_mut()
            .find(|ticket| ticket.id == expired.preview_id)
            .unwrap()
            .issued -= std::time::Duration::from_secs(301);
        assert_eq!(
            apply_preview(&state, apply, &expired.preview_id)
                .unwrap()
                .outcomes[0]
                .receipt
                .reason,
            "preview_stale"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn workbuddy_batch_reports_snapshot_contention_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(temp.path());
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Workbuddy;
        let paths = crate::services::workbuddy::current_paths();
        let _held = crate::services::change_snapshot::SnapshotDraft::capture(
            "model_save",
            "WorkBuddy",
            vec!["workbuddy".into()],
            vec![paths.models.clone()],
        )
        .unwrap();
        let result = apply_workbuddy(&spec, "synthetic-private-key");
        assert_eq!(
            result.receipt,
            TargetReceipt::failure(
                "workbuddy",
                Stage::Lock,
                "lock_unavailable",
                Outcome::NotWritten
            )
            .revisions("missing", None)
        );
        assert!(!paths.models.exists());
        assert!(!paths.backup.exists());
        assert!(!serde_json::to_string(&result)
            .unwrap()
            .contains("synthetic-private-key"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn workbuddy_batch_reports_invalid_request_without_exposing_the_input() {
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(temp.path());
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Workbuddy;
        spec.base_url = "not-a-url".into();
        let result = apply_workbuddy(&spec, "synthetic-private-key");
        assert_eq!(result.receipt.stage, Stage::PathPolicy);
        assert_eq!(result.receipt.reason, "invalid_request");
        assert_eq!(result.receipt.outcome, Outcome::NotWritten);
        assert_eq!(result.receipt.before_revision, "missing");
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(!serialized.contains("synthetic-private-key"));
        assert!(!serialized.contains(&spec.base_url));
        assert!(!crate::services::workbuddy::current_paths().models.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn review_workbuddy_same_id_changed_key_is_not_confirmed() {
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(temp.path());
        let mut spec = review_spec();
        spec.target = BatchSetupTargetId::Workbuddy;
        EDIT_WORKBUDDY_AFTER_WRITE.set(true);
        let result = apply_workbuddy(&spec, "synthetic-original-key");
        assert_ne!(result.receipt.outcome, Outcome::Confirmed);
        assert!(result.receipt.snapshot_id.is_some());
    }

    #[test]
    fn normalizes_and_trims_pasted_api_key_with_zeroizing() {
        let key = normalize_batch_api_key("  \n sk-batch-example-123 \t\r\n ").unwrap();
        assert_eq!(key.as_str(), "sk-batch-example-123");
        assert!(normalize_batch_api_key("   \n\t ").is_err());
        assert!(normalize_batch_api_key("sk-bad\0key").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn batch_failure_compensates_prior_omp_target() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        let _env = crate::omp_config::test_support::TestOmpEnv::new();
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let first = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Omp,
            provider_id: "example".into(),
            provider_name: "example".into(),
            base_url: "https://gateway.example.test/v1".into(),
            model_id: "test-model".into(),
            extra_model_ids: Vec::new(),
            protocol: Some(ApiProtocol::Chat),
        };
        let mut invalid = first.clone();
        invalid.target = BatchSetupTargetId::Grokbuild;
        invalid.base_url.clear();
        let result = apply_batch_provider_setup(
            &state,
            BatchProviderApplyRequest {
                api_key: "test-synthetic".into(),
                targets: vec![first, invalid],
            },
        )
        .unwrap();
        assert_eq!(result.outcomes[1].receipt.outcome, Outcome::NotWritten);
        assert_eq!(
            result.outcomes[0].receipt.outcome,
            Outcome::RollbackVerified
        );
        let now = omp_config::read_omp_config().unwrap();
        assert_eq!(now.models_revision, "missing");
        assert_eq!(now.config_revision, "missing");
    }

    #[test]
    #[serial_test::serial]
    fn omp_target_applies_and_rolls_back_cleanly_in_isolation() {
        let _installed = crate::agent_install::mock_configuration_targets(|_| {
            crate::agent_install::InstallationInventoryState::Single
        });
        let home = tempfile::tempdir().unwrap();
        let models_path = home.path().join(".omp").join("agent").join("models.yml");
        let _env = crate::omp_config::test_support::TestOmpEnv::with_input(
            home, None, None, None, None, None,
        );
        let spec = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Omp,
            provider_id: "deepseek".to_string(),
            provider_name: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            model_id: "deepseek-v4-pro".to_string(),
            extra_model_ids: vec!["deepseek-flash".to_string()],
            protocol: Some(ApiProtocol::Chat),
        };
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        let preview = preview_batch_provider_setup(
            &state,
            BatchProviderPreviewRequest {
                targets: vec![spec.clone()],
            },
        )
        .unwrap();
        assert!(preview.items[0].ready);

        let outcome = apply_omp(&spec, "sk-test-omp-batch");
        assert_eq!(outcome.status, BatchTargetStatus::Applied);

        let readback = omp_config::read_omp_config().unwrap();
        assert_eq!(
            readback.default_model.as_deref(),
            Some("fyagent-deepseek/deepseek-v4-pro")
        );
        assert_eq!(readback.providers[0].models.len(), 2);

        // Passing the already-prefixed provider_id (e.g. from model_overview rotation/clone)
        // must update in place without creating `fyagent-fyagent-deepseek` or leaking the old key.
        let rotate_spec = BatchSetupTargetSpec {
            provider_id: "fyagent-deepseek".to_string(),
            ..spec.clone()
        };
        let rotated = apply_omp(&rotate_spec, "sk-test-omp-rotated");
        assert_eq!(rotated.status, BatchTargetStatus::Applied);
        let after_rotate = omp_config::read_omp_config().unwrap();
        assert_eq!(after_rotate.providers.len(), 1);
        assert_eq!(after_rotate.providers[0].id, "fyagent-deepseek");
        assert_eq!(
            after_rotate.default_model.as_deref(),
            Some("fyagent-deepseek/deepseek-v4-pro")
        );
        let raw_models = std::fs::read_to_string(models_path).unwrap();
        assert!(!raw_models.contains("fyagent-fyagent-"));
        assert!(!raw_models.contains("sk-test-omp-batch"));
        assert!(raw_models.contains("sk-test-omp-rotated"));

        // Fault inject config write on a second update: omp must fail cleanly and preserve the first write!
        crate::omp_config::test_support::arm_config_write_fault();
        let second_spec = BatchSetupTargetSpec {
            model_id: "deepseek-flash".to_string(),
            ..spec
        };
        let failed = apply_omp(&second_spec, "sk-test-omp-batch-2");
        assert_eq!(failed.status, BatchTargetStatus::Failed);

        let after_fail = omp_config::read_omp_config().unwrap();
        assert_eq!(
            after_fail.default_model.as_deref(),
            Some("fyagent-deepseek/deepseek-v4-pro")
        );
    }

    #[test]
    #[serial_test::serial]
    fn opencode_target_creates_fresh_provider_and_updates_idempotently() {
        let temp = tempfile::tempdir().unwrap();
        let prev_home = std::env::var_os("FYAGENT_TEST_HOME");
        let prev_settings = crate::settings::get_settings();
        std::env::set_var("FYAGENT_TEST_HOME", temp.path());
        crate::settings::replace_settings_in_memory_for_test(Default::default());

        let spec = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Opencode,
            provider_id: "zhipu".to_string(),
            provider_name: "智谱 GLM (BigModel)".to_string(),
            base_url: "https://open.bigmodel.cn/api/paas/v4".to_string(),
            model_id: "glm-5".to_string(),
            extra_model_ids: vec!["glm-5-turbo".to_string()],
            protocol: Some(ApiProtocol::Chat),
        };

        // First run on fresh empty OpenCode home -> must create "zhipu" cleanly
        let first = apply_opencode(&spec, "sk-zhipu-first-key");
        assert_eq!(first.status, BatchTargetStatus::Applied);
        let snap1 = get_opencode_model_snapshot().unwrap();
        assert_eq!(snap1.providers.len(), 1);
        assert_eq!(snap1.providers[0].id, "zhipu");
        assert_eq!(snap1.providers[0].name, "智谱 GLM (BigModel)");
        assert_eq!(snap1.providers[0].model_ids.len(), 2);

        // Second run with same preset -> must update existing "zhipu" provider idempotently
        let second = apply_opencode(&spec, "sk-zhipu-rotated-key");
        assert_eq!(second.status, BatchTargetStatus::Applied);
        let snap2 = get_opencode_model_snapshot().unwrap();
        assert_eq!(snap2.providers.len(), 1);
        assert_eq!(snap2.providers[0].id, "zhipu");

        crate::settings::replace_settings_in_memory_for_test(prev_settings);
        match prev_home {
            Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }

    #[test]
    #[serial_test::serial]
    fn batch_setup_preserves_unrelated_user_fields_in_opencode_and_omp() {
        // 1) OpenCode: pre-existing custom fields and an unrelated user provider must survive batch sync.
        let temp = tempfile::tempdir().unwrap();
        let prev_home = std::env::var_os("FYAGENT_TEST_HOME");
        let prev_settings = crate::settings::get_settings();
        std::env::set_var("FYAGENT_TEST_HOME", temp.path());
        crate::settings::replace_settings_in_memory_for_test(Default::default());

        let opencode_dir = temp.path().join(".config").join("opencode");
        std::fs::create_dir_all(&opencode_dir).unwrap();
        let opencode_path = opencode_dir.join("opencode.json");
        std::fs::write(
            &opencode_path,
            serde_json::json!({
                "$schema": "https://opencode.ai/config.json",
                "theme": "ocean-custom",
                "userManualFlag": true,
                "provider": {
                    "my-local-ollama": {
                        "npm": "@ai-sdk/openai-compatible",
                        "name": "Local Ollama",
                        "options": { "baseURL": "http://127.0.0.1:11434/v1" },
                        "models": { "qwen-local": { "name": "qwen-local" } }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let oc_spec = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Opencode,
            provider_id: "deepseek".to_string(),
            provider_name: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            model_id: "deepseek-v4-pro".to_string(),
            extra_model_ids: vec![],
            protocol: Some(ApiProtocol::Chat),
        };
        let oc_outcome = apply_opencode(&oc_spec, "sk-preserve-fields-oc");
        assert_eq!(oc_outcome.status, BatchTargetStatus::Applied);

        let oc_after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&opencode_path).unwrap()).unwrap();
        assert_eq!(oc_after["theme"], "ocean-custom");
        assert_eq!(oc_after["userManualFlag"], true);
        assert_eq!(
            oc_after["provider"]["my-local-ollama"]["name"],
            "Local Ollama"
        );
        assert!(oc_after["provider"]["deepseek"].is_object());

        crate::settings::replace_settings_in_memory_for_test(prev_settings);
        match prev_home {
            Some(v) => std::env::set_var("FYAGENT_TEST_HOME", v),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }

        // 2) omp: pre-existing comments, unrelated provider, and custom config keys must survive batch sync.
        let home = tempfile::tempdir().unwrap();
        let agent_dir = home.path().join(".omp").join("agent");
        let models_path = agent_dir.join("models.yml");
        let config_path = agent_dir.join("config.yml");
        let _env = crate::omp_config::test_support::TestOmpEnv::with_input(
            home, None, None, None, None, None,
        );
        std::fs::create_dir_all(models_path.parent().unwrap()).unwrap();
        std::fs::write(
            &models_path,
            "# keep-my-custom-comment\nproviders:\n  hand-edited:\n    baseUrl: https://hand.example/v1\n    api: openai-completions\n    models:\n      - id: custom-hand-model\n",
        )
        .unwrap();
        std::fs::write(
            &config_path,
            "# keep-config-comment\ntelemetry: false\nmodelRoles:\n  default: hand-edited/custom-hand-model\n",
        )
        .unwrap();

        let omp_spec = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Omp,
            provider_id: "deepseek".to_string(),
            provider_name: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            model_id: "deepseek-v4-pro".to_string(),
            extra_model_ids: vec![],
            protocol: Some(ApiProtocol::Chat),
        };
        let omp_outcome = apply_omp(&omp_spec, "sk-preserve-fields-omp");
        assert_eq!(omp_outcome.status, BatchTargetStatus::Applied);

        let models_raw = std::fs::read_to_string(&models_path).unwrap();
        let config_raw = std::fs::read_to_string(&config_path).unwrap();
        assert!(models_raw.contains("# keep-my-custom-comment"));
        assert!(models_raw.contains("hand-edited"));
        assert!(models_raw.contains("custom-hand-model"));
        assert!(config_raw.contains("# keep-config-comment"));
        assert!(config_raw.contains("telemetry: false"));
    }
}

#[test]
#[serial_test::serial]
fn source512_codex_wizard_creates_an_eligible_native_key_source() {
    use crate::services::secret::{MemorySecretBackend, SecretService};
    let tmp = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(tmp.path());
    let mut db = crate::database::Database::memory().unwrap();
    db.provider_secrets = SecretService::new(Box::new(MemorySecretBackend::new()));
    db.ensure_route_incarnation().unwrap();
    for base in ["https://gateway.invalid/v1", "https://gateway.invalid"] {
        let spec = BatchSetupTargetSpec {
            target: BatchSetupTargetId::Codex,
            provider_id: "custom".into(),
            provider_name: "Fixture".into(),
            base_url: base.into(),
            model_id: "text-model".into(),
            extra_model_ids: vec![],
            protocol: Some(ApiProtocol::Responses),
        };
        let provider = build_provider_for_app(&AppType::Codex, &spec, "fixture-only-key").unwrap();
        db.save_provider("codex", &provider).unwrap();
        let view = crate::services::change_snapshot::byok::read(&db).unwrap();
        let view = serde_json::to_value(view).unwrap();
        assert_eq!(view["sources"][0]["id"], provider.id);
    }
}
