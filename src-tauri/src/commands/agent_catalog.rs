mod registry;
use registry::{Auth, Distribution, Guide, MatrixTier};

use serde::{Deserialize, Serialize};

use crate::services::external_agents::{
    AgentCapabilityId, AgentCapabilityMode, AgentCapabilityReasonCode, AgentCatalogId,
    AgentEvidenceId, AgentVariantId, ExternalAgentLaunchDestination, ExternalAgentLaunchResult,
    ExternalAgentRuntimeService, ExternalAgentRuntimeStatus,
};

const AGENT_CATALOG_CONTRACT_VERSION: u16 = 6;
const AGENT_CATALOG_REVIEWED_AT: &str = "2026-10-22";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOfficialLinkId {
    Product,
    Cli,
    Desktop,
    Download,
    License,
    Terms,
    Docs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOfficialLink {
    pub id: AgentOfficialLinkId,
    pub label: &'static str,
    pub url: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclaredAgentCapability {
    pub id: AgentCapabilityId,
    pub mode: AgentCapabilityMode,
    pub reason_code: AgentCapabilityReasonCode,
    pub evidence_ids: &'static [AgentEvidenceId],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCatalogEntry {
    #[serde(skip)]
    distribution: Distribution,
    pub id: AgentCatalogId,
    pub variant_id: AgentVariantId,
    pub display_name: &'static str,
    pub description: &'static str,
    pub official_links: &'static [AgentOfficialLink],
    pub capabilities: &'static [DeclaredAgentCapability],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCatalogResult {
    pub contract_version: u16,
    pub reviewed_at: &'static str,
    pub agents: Vec<AgentCatalogEntry>,
}

const fn official_link(
    id: AgentOfficialLinkId,
    label: &'static str,
    url: &'static str,
) -> AgentOfficialLink {
    AgentOfficialLink { id, label, url }
}

const fn capability(
    id: AgentCapabilityId,
    mode: AgentCapabilityMode,
    reason_code: AgentCapabilityReasonCode,
    evidence_ids: &'static [AgentEvidenceId],
) -> DeclaredAgentCapability {
    DeclaredAgentCapability {
        id,
        mode,
        reason_code,
        evidence_ids,
    }
}

const QODERWORK_OFFICIAL_LINKS: [AgentOfficialLink; 3] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 QoderWork 官方页面",
        "https://qoder.com.cn/qoderwork",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "打开 QoderWork 官方下载页",
        "https://qoder.com.cn/download",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "Qoder 产品服务协议",
        "https://qoder.com.cn/product-service",
    ),
];

const TRAE_WORK_OFFICIAL_LINKS: [AgentOfficialLink; 3] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 TRAE Work CN 官方页面",
        "https://www.trae.cn/work",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "打开 TRAE Work CN 官方下载页",
        "https://www.trae.cn/download",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "TRAE 用户服务协议",
        "https://www.trae.cn/terms-of-service/cn",
    ),
];

const WORKBUDDY_OFFICIAL_LINKS: [AgentOfficialLink; 3] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 WorkBuddy 官方页面",
        "https://www.workbuddy.cn/home",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "打开 WorkBuddy 官方下载页",
        "https://www.workbuddy.cn/home",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "WorkBuddy 软件许可及服务协议",
        "https://www.workbuddy.cn/document/term",
    ),
];

const GROKBUILD_OFFICIAL_LINKS: [AgentOfficialLink; 4] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 Grok Build 官方页面",
        "https://x.ai/build",
    ),
    official_link(
        AgentOfficialLinkId::Docs,
        "打开 Grok Build 官方文档",
        "https://docs.x.ai/build/overview",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "Grok Build 源码与安装说明",
        "https://github.com/xai-org/grok-build/blob/main/README.md",
    ),
    official_link(
        AgentOfficialLinkId::License,
        "开源许可证 (Apache-2.0)",
        "https://github.com/xai-org/grok-build/blob/main/LICENSE",
    ),
];

const CODEX_OFFICIAL_LINKS: [AgentOfficialLink; 4] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 OpenAI Codex 官方主页",
        "https://openai.com/codex/",
    ),
    official_link(
        AgentOfficialLinkId::Desktop,
        "Codex Desktop 官方页面",
        "https://openai.com/codex/",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "Codex CLI 安装与使用说明",
        "https://help.openai.com/en/articles/11096431",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "OpenAI 使用条款",
        "https://openai.com/policies/terms-of-use/",
    ),
];

const CLAUDE_OFFICIAL_LINKS: [AgentOfficialLink; 3] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 Claude Code 官方页面",
        "https://code.claude.com/docs/en/setup",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "Claude Code CLI 安装说明",
        "https://code.claude.com/docs/en/setup",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "Anthropic 消费者服务条款",
        "https://www.anthropic.com/legal/consumer-terms",
    ),
];

const OPENCODE_OFFICIAL_LINKS: [AgentOfficialLink; 4] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 OpenCode 官方页面",
        "https://opencode.ai",
    ),
    official_link(
        AgentOfficialLinkId::Desktop,
        "打开 OpenCode 官方下载页",
        "https://opencode.ai/download",
    ),
    official_link(
        AgentOfficialLinkId::License,
        "开源许可证 (MIT)",
        "https://github.com/anomalyco/opencode/blob/dev/LICENSE",
    ),
    official_link(
        AgentOfficialLinkId::Terms,
        "OpenCode 服务条款",
        "https://opencode.ai/legal/terms-of-service",
    ),
];

const OMP_OFFICIAL_LINKS: [AgentOfficialLink; 4] = [
    official_link(
        AgentOfficialLinkId::Product,
        "打开 Oh My Pi 官方页面",
        "https://omp.sh/",
    ),
    official_link(
        AgentOfficialLinkId::Docs,
        "打开 Oh My Pi 模型配置文档",
        "https://github.com/can1357/oh-my-pi/blob/main/docs/models.md",
    ),
    official_link(
        AgentOfficialLinkId::Download,
        "打开 Oh My Pi 发布页面",
        "https://github.com/can1357/oh-my-pi/releases",
    ),
    official_link(
        AgentOfficialLinkId::License,
        "Oh My Pi 源码与许可证",
        "https://github.com/can1357/oh-my-pi/blob/main/LICENSE",
    ),
];

const QODER_PRODUCT_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::QoderworkProduct];
const QODER_RUNTIME_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::QoderworkInstall];
const QODER_SKILLS_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::QoderworkSkills,
    AgentEvidenceId::SkillServiceContract,
];
const QODER_HOOKS_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::QoderworkHooks,
    AgentEvidenceId::QoderworkHooksNativeContract,
];
const QODER_MCP_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::QoderworkConnectors,
    AgentEvidenceId::ExternalMcpValidationContract,
];
const TRAE_PRODUCT_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::TraeWorkProduct];
const TRAE_SKILLS_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::TraeWorkSkills,
    AgentEvidenceId::SkillServiceContract,
];
const TRAE_MODELS_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::TraeWorkModels,
    AgentEvidenceId::TraeWorkModelValidationContract,
];
const TRAE_MCP_EVIDENCE: &[AgentEvidenceId] = &[
    AgentEvidenceId::TraeWorkMcp,
    AgentEvidenceId::ExternalMcpValidationContract,
];
const WORKBUDDY_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::WorkbuddyNativeContract];
const CODEX_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::CodexDesktopInstallerContract];
const PROVIDER_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::ProviderQuickSetupContract];
const SKILL_SERVICE_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::SkillServiceContract];
const MCP_SERVICE_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::McpServiceContract];
const CLAUDE_LINK_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::ClaudeOfficialLinks];
const OPENCODE_PRODUCT_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::OpencodeProduct];
const OPENCODE_MODELS_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::OpencodeModels];
const GROKBUILD_PRODUCT_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::GrokbuildProduct];
const OMP_PRODUCT_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::OmpProduct];
const OMP_MODELS_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::OmpModels];
const P0_SCOPE_EVIDENCE: &[AgentEvidenceId] = &[AgentEvidenceId::P0Scope];

const QODERWORK_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        QODER_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        QODER_RUNTIME_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        QODER_RUNTIME_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        QODER_SKILLS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        QODER_SKILLS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentHookManagement,
        QODER_HOOKS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentHookManagement,
        QODER_HOOKS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::VendorPrivateStorageUnsupported,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        QODER_MCP_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        QODER_MCP_EVIDENCE,
    ),
];

const TRAE_WORK_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        TRAE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        TRAE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        TRAE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        TRAE_SKILLS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        TRAE_SKILLS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Assisted,
        AgentCapabilityReasonCode::VendorUiRequired,
        TRAE_MODELS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Assisted,
        AgentCapabilityReasonCode::VendorUiRequired,
        TRAE_MODELS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        TRAE_MCP_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        TRAE_MCP_EVIDENCE,
    ),
];

const WORKBUDDY_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        WORKBUDDY_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        WORKBUDDY_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        WORKBUDDY_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentModelValidation,
        WORKBUDDY_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        WORKBUDDY_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        MCP_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        MCP_SERVICE_EVIDENCE,
    ),
];

const GROKBUILD_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        GROKBUILD_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        GROKBUILD_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        GROKBUILD_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentModelValidation,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        MCP_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        MCP_SERVICE_EVIDENCE,
    ),
];

const CODEX_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        CODEX_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        CODEX_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        CODEX_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentModelValidation,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        MCP_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        MCP_SERVICE_EVIDENCE,
    ),
];

const CLAUDE_CODE_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        CLAUDE_LINK_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        CLAUDE_LINK_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        CLAUDE_LINK_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentModelValidation,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        PROVIDER_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        MCP_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        MCP_SERVICE_EVIDENCE,
    ),
];

const OPENCODE_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        OPENCODE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        OPENCODE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        OPENCODE_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentSkillSynchronization,
        SKILL_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        OPENCODE_MODELS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentMcpValidation,
        MCP_SERVICE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        MCP_SERVICE_EVIDENCE,
    ),
];

const OMP_CAPABILITIES: [DeclaredAgentCapability; 11] = [
    capability(
        AgentCapabilityId::ProductOpen,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::OfficialLinkReviewed,
        OMP_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppDetect,
        AgentCapabilityMode::Unverified,
        AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
        OMP_PRODUCT_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::AppLaunch,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksRead,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::HooksWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::FyagentModelValidation,
        OMP_MODELS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityMode::Direct,
        AgentCapabilityReasonCode::DedicatedNativeContract,
        OMP_MODELS_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpValidate,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
    capability(
        AgentCapabilityId::McpWrite,
        AgentCapabilityMode::Unsupported,
        AgentCapabilityReasonCode::CapabilityNotApplicable,
        P0_SCOPE_EVIDENCE,
    ),
];

const AGENT_REGISTRY: &[AgentCatalogEntry] = &[
    AgentCatalogEntry {
        id: AgentCatalogId::QoderWork,
        variant_id: AgentVariantId::QoderWorkCn,
        distribution: Distribution {
            assignment_id: Some("qoderwork"),
            model_target: "qoderwork",
            prompt_app_id: None,
            display_rank: 6,
            matrix_tier: MatrixTier::Primary,
            domestic: true,
            auth: Auth::OfficialDesktop,
            guide: &[],
            session: false,
            usage: false,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "QoderWork CN",
        description: "支持 Skills 同步与 MCP 直接分配。",
        official_links: &QODERWORK_OFFICIAL_LINKS,
        capabilities: &QODERWORK_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::TraeWork,
        variant_id: AgentVariantId::TraeWorkCn,
        distribution: Distribution {
            assignment_id: Some("trae-work"),
            model_target: "trae",
            prompt_app_id: None,
            display_rank: 7,
            matrix_tier: MatrixTier::Primary,
            domestic: true,
            auth: Auth::OfficialDesktop,
            guide: &[],
            session: false,
            usage: false,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "TRAE Work CN",
        description: "支持 Skills 同步与 MCP 直接分配；自定义模型可在 TRAE Work CN 中添加。",
        official_links: &TRAE_WORK_OFFICIAL_LINKS,
        capabilities: &TRAE_WORK_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::WorkBuddy,
        variant_id: AgentVariantId::WorkBuddy,
        distribution: Distribution {
            assignment_id: Some("workbuddy"),
            model_target: "workbuddy",
            prompt_app_id: None,
            display_rank: 0,
            matrix_tier: MatrixTier::Primary,
            domestic: true,
            auth: Auth::OfficialDesktop,
            guide: &[Guide::Office, Guide::Both],
            session: false,
            usage: false,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "WorkBuddy",
        description: "支持 Skills 同步、模型配置与 MCP 直接分配。",
        official_links: &WORKBUDDY_OFFICIAL_LINKS,
        capabilities: &WORKBUDDY_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::GrokBuild,
        variant_id: AgentVariantId::GrokBuild,
        distribution: Distribution {
            assignment_id: Some("grokbuild"),
            model_target: "grokbuild",
            prompt_app_id: Some("grokbuild"),
            display_rank: 5,
            matrix_tier: MatrixTier::Primary,
            domestic: false,
            auth: Auth::Managed,
            guide: &[Guide::Coding],
            session: true,
            usage: true,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "Grok Build",
        description: "支持 Skills 同步、模型配置与 MCP 直接分配。",
        official_links: &GROKBUILD_OFFICIAL_LINKS,
        capabilities: &GROKBUILD_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::Codex,
        variant_id: AgentVariantId::Codex,
        distribution: Distribution {
            assignment_id: Some("codex"),
            model_target: "codex",
            prompt_app_id: Some("codex"),
            display_rank: 1,
            matrix_tier: MatrixTier::Primary,
            domestic: false,
            auth: Auth::Managed,
            guide: &[Guide::Coding, Guide::Both],
            session: true,
            usage: true,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "Codex",
        description: "支持桌面安装、Skills、模型配置与 MCP。",
        official_links: &CODEX_OFFICIAL_LINKS,
        capabilities: &CODEX_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::ClaudeCode,
        variant_id: AgentVariantId::ClaudeCode,
        distribution: Distribution {
            assignment_id: Some("claude"),
            model_target: "claude",
            prompt_app_id: Some("claude"),
            display_rank: 2,
            matrix_tier: MatrixTier::Primary,
            domestic: false,
            auth: Auth::OfficialCli,
            guide: &[Guide::Coding],
            session: true,
            usage: true,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "Claude Code",
        description: "支持 Claude Code CLI 安装、官方登录、Skills、模型配置与 MCP。",
        official_links: &CLAUDE_OFFICIAL_LINKS,
        capabilities: &CLAUDE_CODE_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::OpenCode,
        variant_id: AgentVariantId::OpenCode,
        distribution: Distribution {
            assignment_id: Some("opencode"),
            model_target: "opencode",
            prompt_app_id: Some("opencode"),
            display_rank: 3,
            matrix_tier: MatrixTier::Primary,
            domestic: false,
            auth: Auth::Managed,
            guide: &[Guide::Coding],
            session: true,
            usage: true,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "OpenCode",
        description: "支持 Skills、模型配置与 MCP。",
        official_links: &OPENCODE_OFFICIAL_LINKS,
        capabilities: &OPENCODE_CAPABILITIES,
    },
    AgentCatalogEntry {
        id: AgentCatalogId::Omp,
        variant_id: AgentVariantId::Omp,
        distribution: Distribution {
            assignment_id: None,
            model_target: "omp",
            prompt_app_id: None,
            display_rank: 4,
            matrix_tier: MatrixTier::Extended,
            domestic: false,
            auth: Auth::Unavailable,
            guide: &[Guide::Coding],
            session: false,
            usage: false,
            custom_headers: false,
            project_rules: false,
        },
        display_name: "Oh My Pi (omp)",
        description: "支持自定义 API Provider 的模型配置。",
        official_links: &OMP_OFFICIAL_LINKS,
        capabilities: &OMP_CAPABILITIES,
    },
];

#[tauri::command]
pub fn get_agent_catalog() -> AgentCatalogResult {
    AgentCatalogResult {
        contract_version: AGENT_CATALOG_CONTRACT_VERSION,
        reviewed_at: AGENT_CATALOG_REVIEWED_AT,
        agents: AGENT_REGISTRY.to_vec(),
    }
}

/// Return only privacy-safe runtime facts. Unknown observations remain `null`;
/// they are never converted to a negative installation or running claim.
#[tauri::command]
pub fn get_external_agent_status(agent_id: AgentCatalogId) -> ExternalAgentRuntimeStatus {
    ExternalAgentRuntimeService::get_status(agent_id)
}

/// Resolve a launch request from closed semantic IDs only. The P0 QoderWork
/// and TRAE Work adapters intentionally return `unverified` until a trusted
/// executable/bundle identity is separately reviewed and registered.
#[tauri::command]
pub fn launch_external_agent(
    agent_id: AgentCatalogId,
    destination: ExternalAgentLaunchDestination,
) -> ExternalAgentLaunchResult {
    ExternalAgentRuntimeService::launch(agent_id, destination)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const CAPABILITY_ORDER: [AgentCapabilityId; 11] = [
        AgentCapabilityId::ProductOpen,
        AgentCapabilityId::AppDetect,
        AgentCapabilityId::AppLaunch,
        AgentCapabilityId::SkillsRead,
        AgentCapabilityId::SkillsWrite,
        AgentCapabilityId::HooksRead,
        AgentCapabilityId::HooksWrite,
        AgentCapabilityId::ModelsValidate,
        AgentCapabilityId::ModelsWrite,
        AgentCapabilityId::McpValidate,
        AgentCapabilityId::McpWrite,
    ];

    fn sorted_object_keys(value: &serde_json::Value) -> Vec<&str> {
        let mut keys = value
            .as_object()
            .expect("catalog wire node must be an object")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn agent_catalog_freezes_v6_order_variants_links_and_capability_matrix() {
        let catalog = get_agent_catalog();

        assert_eq!(catalog.contract_version, 6);
        assert_eq!(catalog.reviewed_at, "2026-10-22");
        assert_eq!(
            catalog
                .agents
                .iter()
                .map(|entry| (entry.id, entry.variant_id, entry.display_name))
                .collect::<Vec<_>>(),
            [
                (
                    AgentCatalogId::QoderWork,
                    AgentVariantId::QoderWorkCn,
                    "QoderWork CN",
                ),
                (
                    AgentCatalogId::TraeWork,
                    AgentVariantId::TraeWorkCn,
                    "TRAE Work CN",
                ),
                (
                    AgentCatalogId::WorkBuddy,
                    AgentVariantId::WorkBuddy,
                    "WorkBuddy",
                ),
                (
                    AgentCatalogId::GrokBuild,
                    AgentVariantId::GrokBuild,
                    "Grok Build",
                ),
                (AgentCatalogId::Codex, AgentVariantId::Codex, "Codex"),
                (
                    AgentCatalogId::ClaudeCode,
                    AgentVariantId::ClaudeCode,
                    "Claude Code",
                ),
                (
                    AgentCatalogId::OpenCode,
                    AgentVariantId::OpenCode,
                    "OpenCode",
                ),
                (AgentCatalogId::Omp, AgentVariantId::Omp, "Oh My Pi (omp)"),
            ]
        );

        for entry in &catalog.agents {
            assert_eq!(
                entry
                    .capabilities
                    .iter()
                    .map(|capability| capability.id)
                    .collect::<Vec<_>>(),
                CAPABILITY_ORDER
            );
        }

        let qoder = &catalog.agents[0];
        let trae = &catalog.agents[1];
        let grok = &catalog.agents[3];
        let codex = &catalog.agents[4];
        let opencode = &catalog.agents[6];
        let omp = &catalog.agents[7];
        assert_eq!(
            qoder
                .capabilities
                .iter()
                .map(|capability| capability.mode)
                .collect::<Vec<_>>(),
            [
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
            ]
        );
        assert_eq!(
            trae.capabilities
                .iter()
                .map(|capability| capability.mode)
                .collect::<Vec<_>>(),
            [
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Assisted,
                AgentCapabilityMode::Assisted,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
            ]
        );
        assert_eq!(
            qoder
                .capabilities
                .iter()
                .map(|capability| (capability.reason_code, capability.evidence_ids))
                .collect::<Vec<_>>(),
            [
                (
                    AgentCapabilityReasonCode::OfficialLinkReviewed,
                    QODER_PRODUCT_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
                    QODER_RUNTIME_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
                    QODER_RUNTIME_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentSkillSynchronization,
                    QODER_SKILLS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentSkillSynchronization,
                    QODER_SKILLS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentHookManagement,
                    QODER_HOOKS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentHookManagement,
                    QODER_HOOKS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::CapabilityNotApplicable,
                    P0_SCOPE_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::VendorPrivateStorageUnsupported,
                    P0_SCOPE_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentMcpValidation,
                    QODER_MCP_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::DedicatedNativeContract,
                    QODER_MCP_EVIDENCE,
                ),
            ]
        );
        assert_eq!(
            trae.capabilities
                .iter()
                .map(|capability| (capability.reason_code, capability.evidence_ids))
                .collect::<Vec<_>>(),
            [
                (
                    AgentCapabilityReasonCode::OfficialLinkReviewed,
                    TRAE_PRODUCT_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
                    TRAE_PRODUCT_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::TrustedRuntimeIdentityUnavailable,
                    TRAE_PRODUCT_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentSkillSynchronization,
                    TRAE_SKILLS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentSkillSynchronization,
                    TRAE_SKILLS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::CapabilityNotApplicable,
                    P0_SCOPE_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::CapabilityNotApplicable,
                    P0_SCOPE_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::VendorUiRequired,
                    TRAE_MODELS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::VendorUiRequired,
                    TRAE_MODELS_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::FyagentMcpValidation,
                    TRAE_MCP_EVIDENCE,
                ),
                (
                    AgentCapabilityReasonCode::DedicatedNativeContract,
                    TRAE_MCP_EVIDENCE,
                ),
            ]
        );
        let workbuddy = &catalog.agents[2];
        assert_eq!(
            workbuddy
                .capabilities
                .iter()
                .map(|capability| capability.mode)
                .collect::<Vec<_>>(),
            [
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
            ]
        );
        assert_eq!(workbuddy.capabilities[3].id, AgentCapabilityId::SkillsRead);
        assert_eq!(workbuddy.capabilities[4].id, AgentCapabilityId::SkillsWrite);
        assert_eq!(workbuddy.capabilities[9].id, AgentCapabilityId::McpValidate);
        assert_eq!(workbuddy.capabilities[10].id, AgentCapabilityId::McpWrite);
        assert!(workbuddy.description.contains("支持 Skills 同步"));
        assert!(workbuddy.description.contains("MCP 直接分配"));
        assert!(!qoder.description.contains("本机识别和启动暂无法确认"));
        assert!(!trae.description.contains("本机识别和启动暂无法确认"));
        assert!(!workbuddy.description.contains("本机识别和启动暂无法确认"));
        assert!(!opencode.description.contains("本机识别和启动暂无法确认"));
        assert!(!grok.description.contains("本机识别和启动暂无法确认"));
        assert_eq!(grok.display_name, "Grok Build");
        assert_eq!(grok.official_links[0].label, "打开 Grok Build 官方页面");
        assert_eq!(grok.official_links[0].url, "https://x.ai/build");
        assert!(grok.description.contains("支持 Skills 同步"));
        assert!(grok.description.contains("MCP 直接分配"));
        assert_eq!(trae.display_name, "TRAE Work CN");
        assert_eq!(trae.official_links[0].label, "打开 TRAE Work CN 官方页面");
        assert_eq!(trae.official_links[0].url, "https://www.trae.cn/work");
        assert!(!qoder.description.contains("第三方模型配置"));
        assert!(qoder.description.contains("MCP 直接分配"));
        assert!(
            !qoder.description.contains("Hooks") && !qoder.description.contains("hooks"),
            "QoderWork CN description must not mention Hooks"
        );
        assert!(trae.description.contains("MCP 直接分配"));
        assert!(trae
            .description
            .contains("自定义模型可在 TRAE Work CN 中添加"));
        for entry in &catalog.agents {
            for retired in ["不支持", "不安装", "暂无法确认"] {
                assert!(
                    !entry.description.contains(retired),
                    "{}: {retired}",
                    entry.display_name
                );
            }
            assert!(
                !entry.description.contains("可通过 FyAgent"),
                "{} must not use 可通过 FyAgent",
                entry.display_name
            );
            assert!(
                !entry.description.contains("可在 FyAgent"),
                "{} must not use 可在 FyAgent",
                entry.display_name
            );
        }
        assert_eq!(
            catalog.agents[6].capabilities[8],
            capability(
                AgentCapabilityId::ModelsWrite,
                AgentCapabilityMode::Direct,
                AgentCapabilityReasonCode::DedicatedNativeContract,
                OPENCODE_MODELS_EVIDENCE,
            )
        );
        assert_eq!(
            codex.official_links[0],
            AgentOfficialLink {
                id: AgentOfficialLinkId::Product,
                label: "打开 OpenAI Codex 官方主页",
                url: "https://openai.com/codex/",
            }
        );
        assert_eq!(
            codex.capabilities[0],
            capability(
                AgentCapabilityId::ProductOpen,
                AgentCapabilityMode::Direct,
                AgentCapabilityReasonCode::OfficialLinkReviewed,
                CODEX_EVIDENCE,
            )
        );
        let claude = &catalog.agents[5];
        assert_eq!(claude.display_name, "Claude Code");
        assert_eq!(
            claude
                .official_links
                .iter()
                .map(|link| (link.id, link.label, link.url))
                .collect::<Vec<_>>(),
            [
                (
                    AgentOfficialLinkId::Product,
                    "打开 Claude Code 官方页面",
                    "https://code.claude.com/docs/en/setup",
                ),
                (
                    AgentOfficialLinkId::Download,
                    "Claude Code CLI 安装说明",
                    "https://code.claude.com/docs/en/setup",
                ),
                (
                    AgentOfficialLinkId::Terms,
                    "Anthropic 消费者服务条款",
                    "https://www.anthropic.com/legal/consumer-terms",
                ),
            ]
        );
        assert_eq!(
            opencode
                .official_links
                .iter()
                .map(|link| (link.id, link.label, link.url))
                .collect::<Vec<_>>(),
            [
                (
                    AgentOfficialLinkId::Product,
                    "打开 OpenCode 官方页面",
                    "https://opencode.ai",
                ),
                (
                    AgentOfficialLinkId::Desktop,
                    "打开 OpenCode 官方下载页",
                    "https://opencode.ai/download",
                ),
                (
                    AgentOfficialLinkId::License,
                    "开源许可证 (MIT)",
                    "https://github.com/anomalyco/opencode/blob/dev/LICENSE",
                ),
                (
                    AgentOfficialLinkId::Terms,
                    "OpenCode 服务条款",
                    "https://opencode.ai/legal/terms-of-service",
                ),
            ]
        );
        assert_eq!(omp.id, AgentCatalogId::Omp);
        assert_eq!(omp.variant_id, AgentVariantId::Omp);
        assert_eq!(omp.display_name, "Oh My Pi (omp)");
        assert!(omp.description.contains("自定义 API Provider"));
        assert_eq!(
            omp.official_links
                .iter()
                .map(|link| (link.id, link.label, link.url))
                .collect::<Vec<_>>(),
            [
                (
                    AgentOfficialLinkId::Product,
                    "打开 Oh My Pi 官方页面",
                    "https://omp.sh/",
                ),
                (
                    AgentOfficialLinkId::Docs,
                    "打开 Oh My Pi 模型配置文档",
                    "https://github.com/can1357/oh-my-pi/blob/main/docs/models.md",
                ),
                (
                    AgentOfficialLinkId::Download,
                    "打开 Oh My Pi 发布页面",
                    "https://github.com/can1357/oh-my-pi/releases",
                ),
                (
                    AgentOfficialLinkId::License,
                    "Oh My Pi 源码与许可证",
                    "https://github.com/can1357/oh-my-pi/blob/main/LICENSE",
                ),
            ]
        );
        assert_eq!(
            omp.capabilities
                .iter()
                .map(|capability| capability.mode)
                .collect::<Vec<_>>(),
            [
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unverified,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Direct,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityMode::Unsupported,
            ]
        );
        assert_eq!(
            omp.capabilities[7],
            capability(
                AgentCapabilityId::ModelsValidate,
                AgentCapabilityMode::Direct,
                AgentCapabilityReasonCode::FyagentModelValidation,
                OMP_MODELS_EVIDENCE,
            )
        );
        assert_eq!(
            omp.capabilities[8],
            capability(
                AgentCapabilityId::ModelsWrite,
                AgentCapabilityMode::Direct,
                AgentCapabilityReasonCode::DedicatedNativeContract,
                OMP_MODELS_EVIDENCE,
            )
        );
        assert_eq!(
            omp.capabilities[9],
            capability(
                AgentCapabilityId::McpValidate,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityReasonCode::CapabilityNotApplicable,
                P0_SCOPE_EVIDENCE,
            )
        );
        assert_eq!(
            omp.capabilities[10],
            capability(
                AgentCapabilityId::McpWrite,
                AgentCapabilityMode::Unsupported,
                AgentCapabilityReasonCode::CapabilityNotApplicable,
                P0_SCOPE_EVIDENCE,
            )
        );
        for entry in &catalog.agents {
            assert!(
                entry
                    .official_links
                    .iter()
                    .all(|link| link.id != AgentOfficialLinkId::Cli),
                "{} must not advertise an Agent Catalog CLI install link",
                entry.display_name
            );
        }
    }

    #[test]
    fn agent_catalog_rejects_duplicate_ids_and_invalid_official_links_by_contract() {
        let catalog = get_agent_catalog();
        let mut agent_ids = HashSet::new();

        for entry in &catalog.agents {
            assert!(agent_ids.insert(entry.id));

            let mut capability_ids = HashSet::new();
            for capability in entry.capabilities {
                assert!(capability_ids.insert(capability.id));
                let mut evidence_ids = HashSet::new();
                for evidence_id in capability.evidence_ids {
                    assert!(evidence_ids.insert(*evidence_id));
                }
            }

            let mut link_ids = HashSet::new();
            for link in entry.official_links {
                assert!(link_ids.insert(link.id));
                assert!(!link.label.trim().is_empty());
                let url = url::Url::parse(link.url).expect("official URL must parse");
                assert_eq!(url.scheme(), "https");
                assert!(url.host_str().is_some());
                assert!(url.username().is_empty());
                assert!(url.password().is_none());
                assert!(url.query().is_none());
                assert!(url.fragment().is_none());
            }
        }
    }

    #[test]
    fn agent_catalog_wire_is_exact_v6_and_contains_no_legacy_or_sensitive_fields() {
        let value = serde_json::to_value(get_agent_catalog()).expect("catalog serializes");

        assert_eq!(value["contractVersion"], 6);
        assert_eq!(value["reviewedAt"], "2026-10-22");
        assert_eq!(
            sorted_object_keys(&value),
            ["agents", "contractVersion", "reviewedAt"]
        );
        for entry in value["agents"].as_array().expect("agents must be an array") {
            assert_eq!(
                sorted_object_keys(entry),
                [
                    "capabilities",
                    "description",
                    "displayName",
                    "id",
                    "officialLinks",
                    "variantId",
                ]
            );
            for link in entry["officialLinks"]
                .as_array()
                .expect("officialLinks must be an array")
            {
                assert_eq!(sorted_object_keys(link), ["id", "label", "url"]);
            }
            for capability in entry["capabilities"]
                .as_array()
                .expect("capabilities must be an array")
            {
                assert_eq!(
                    sorted_object_keys(capability),
                    ["evidenceIds", "id", "mode", "reasonCode"]
                );
            }
            for legacy in ["status", "actions", "evidenceLabel", "officialUrl"] {
                assert!(entry.get(legacy).is_none());
            }
        }

        let serialized = serde_json::to_string(&value)
            .expect("catalog wire value serializes")
            .to_ascii_lowercase();
        for prohibited in [
            "apikey",
            "api_key",
            "access_token",
            "password",
            "processid",
            "process_id",
            "executable",
            "c:\\\\",
            "/users/",
            "~/.",
            "docs/cli",
            "claude-code/getting-started",
            "opencode cli",
        ] {
            assert!(!serialized.contains(prohibited));
        }
    }

    #[test]
    fn agent_catalog_closed_enums_reject_legacy_and_unknown_values() {
        for invalid in [r#""trae""#, r#""qoder""#, r#""legacy""#, r#""unknown""#] {
            assert!(serde_json::from_str::<AgentCatalogId>(invalid).is_err());
            assert!(serde_json::from_str::<AgentVariantId>(invalid).is_err());
            assert!(serde_json::from_str::<AgentCapabilityId>(invalid).is_err());
            assert!(serde_json::from_str::<AgentCapabilityMode>(invalid).is_err());
            assert!(serde_json::from_str::<AgentCapabilityReasonCode>(invalid).is_err());
            assert!(serde_json::from_str::<AgentEvidenceId>(invalid).is_err());
            assert!(serde_json::from_str::<AgentOfficialLinkId>(invalid).is_err());
            assert!(serde_json::from_str::<ExternalAgentLaunchDestination>(invalid).is_err());
        }
    }

    #[test]
    fn agent_catalog_runtime_commands_are_exported_without_expanding_their_input_boundary() {
        let commands_index = include_str!("mod.rs").replace("\r\n", "\n");
        assert_eq!(commands_index.matches("mod agent_catalog;").count(), 1);
        assert_eq!(
            commands_index.matches("pub use agent_catalog::*;").count(),
            1
        );

        let _: fn(AgentCatalogId) -> ExternalAgentRuntimeStatus = get_external_agent_status;
        let _: fn(AgentCatalogId, ExternalAgentLaunchDestination) -> ExternalAgentLaunchResult =
            launch_external_agent;
    }

    #[test]
    fn application_acl_covers_every_registered_command_without_remote_access() {
        use std::collections::BTreeSet;

        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/default.json"))
                .expect("default capability parses");
        let permissions = capability["permissions"]
            .as_array()
            .expect("default capability has permissions");
        for expected in [
            "allow-legacy-application-commands",
            "allow-external-agent-observe",
            "allow-external-agent-launch",
            "allow-qoderwork-hooks-write",
            "allow-external-agent-endpoint-probe",
            "allow-change-plan",
            "allow-change-snapshots",
            "allow-batch-assignment",
            "allow-mcp-runtime-check",
            "allow-experimental-subscriptions",
            "allow-agent-install-readiness",
            "allow-session-migration",
            "allow-model-management-loop",
            "allow-workspace-transfer",
            "allow-usage-quota-dashboard",
            "allow-mcp-remote-probe",
            "allow-skill-discovery-preview",
            "allow-app-updater",
        ] {
            assert_eq!(
                permissions
                    .iter()
                    .filter(|permission| permission.as_str() == Some(expected))
                    .count(),
                1,
                "permission {expected} must be attached exactly once"
            );
        }
        assert!(capability.get("remote").is_none());

        fn allowed_commands(manifest: &str) -> BTreeSet<String> {
            let value: toml::Value = toml::from_str(manifest).expect("permission TOML parses");
            value["permission"]
                .as_array()
                .expect("permission manifest contains permission entries")
                .iter()
                .flat_map(|permission| {
                    permission["commands"]["allow"]
                        .as_array()
                        .expect("permission contains commands.allow")
                })
                .map(|command| {
                    command
                        .as_str()
                        .expect("allowed command is a string")
                        .to_owned()
                })
                .collect()
        }

        let legacy_manifest = include_str!("../../permissions/legacy-application-commands.toml");
        let external_manifest = include_str!("../../permissions/external-agent-p0.toml");
        let change_plan_manifest = include_str!("../../permissions/change-plan-readiness.toml");
        let legacy_commands = allowed_commands(legacy_manifest);
        let external_commands = allowed_commands(external_manifest);
        let change_plan_commands = allowed_commands(change_plan_manifest);
        assert!(legacy_commands.is_disjoint(&external_commands));
        assert!(legacy_commands.is_disjoint(&change_plan_commands));
        assert!(external_commands.is_disjoint(&change_plan_commands));

        let mut allowed = legacy_commands;
        allowed.extend(external_commands);
        allowed.extend(change_plan_commands);
        let recovery_commands =
            allowed_commands(include_str!("../../permissions/user-config-recovery.toml"));
        assert!(allowed.is_disjoint(&recovery_commands));
        allowed.extend(recovery_commands);
        for manifest in [
            include_str!("../../permissions/change-snapshots.toml"),
            include_str!("../../permissions/batch-assignment.toml"),
            include_str!("../../permissions/mcp-runtime-check.toml"),
            include_str!("../../permissions/experimental-subscriptions.toml"),
            include_str!("../../permissions/config-pack.toml"),
            include_str!("../../permissions/session-migration.toml"),
            include_str!("../../permissions/model-management-loop.toml"),
            include_str!("../../permissions/workspace-transfer.toml"),
            include_str!("../../permissions/usage-quota-dashboard.toml"),
            include_str!("../../permissions/skill-discovery-preview.toml"),
            include_str!("../../permissions/allow-app-updater.toml"),
            include_str!("../../permissions/workbench-project.toml"),
            include_str!("../../permissions/workbench-task.toml"),
        ] {
            let commands = allowed_commands(manifest);
            assert!(allowed.is_disjoint(&commands));
            allowed.extend(commands);
        }

        let probe_commands =
            allowed_commands(include_str!("../../permissions/mcp-remote-probe.toml"));
        assert_eq!(
            probe_commands,
            BTreeSet::from(["probe_remote_mcp_server".to_owned()])
        );
        assert!(allowed.is_disjoint(&probe_commands));
        allowed.extend(probe_commands);

        let handler = include_str!("../lib.rs");
        let registered = handler
            .lines()
            .skip_while(|line| !line.contains(".invoke_handler(tauri::generate_handler!["))
            .filter_map(|line| {
                let line = line.trim();
                line.strip_prefix("commands::")
                    .and_then(|command| command.strip_suffix(','))
                    .or_else(|| (line == "update_tray_menu,").then_some("update_tray_menu"))
                    .map(str::to_owned)
            })
            .collect::<BTreeSet<_>>();

        assert!(registered.contains("bind_xai_managed_provider"));
        assert!(registered.contains("bind_managed_proxy_provider"));
        assert!(registered.contains("bind_opencode_managed_proxy"));
        assert!(!registered.contains("get_agent_health"));
        for retired in [
            "get_global_proxy_config",
            "update_global_proxy_config",
            "get_proxy_access_key",
            "regenerate_proxy_access_key",
        ] {
            assert!(!registered.contains(retired));
        }
        assert!(registered.contains("get_first_use_guide_state"));
        assert!(registered.contains("dismiss_first_use_guide"));
        for command in [
            "get_app_update_state",
            "check_app_update",
            "skip_app_update_version",
            "download_app_update",
            "cancel_app_update_download",
            "apply_app_update",
            "get_updater_cache_info",
            "clear_updater_cache",
            "read_omp_config",
            "preview_omp_save",
            "apply_omp_save",
            "discover_omp_cli",
            "get_model_health_overview",
            "preview_clone_model_config",
            "apply_clone_model_config",
            "preview_api_key_rotation",
            "apply_api_key_rotation",
            "list_custom_gateway_templates",
            "save_custom_gateway_template",
            "delete_custom_gateway_template",
            "pick_workspace_pack_export_path",
            "pick_workspace_pack_file",
            "preview_workspace_pack_export",
            "export_workspace_pack",
            "inspect_workspace_pack",
            "apply_workspace_pack_import",
            "list_ssh_hosts",
            "test_ssh_target",
            "preview_ssh_config_push",
            "apply_ssh_config_push",
            "list_ssh_push_profiles",
            "save_ssh_push_profile",
            "delete_ssh_push_profile",
            "list_wsl_distros",
            "preview_wsl_config_sync",
            "apply_wsl_config_sync",
            "probe_remote_mcp_server",
            "get_usage_dashboard",
            "get_usage_day_breakdown",
            "list_usage_quota_channels",
            "get_usage_quota_channel",
            "get_curated_skill_scenes",
            "preview_discoverable_skill",
            "managed_auth_confirm_login",
            "read_change_plan_receipts",
            "preview_legacy_snapshot_cleanup",
            "confirm_legacy_snapshot_cleanup",
            "preview_user_config_write",
            "get_write_operation_receipt",
            "get_experimental_subscriptions",
            "set_experimental_subscriptions_visible",
            "accept_experimental_subscription",
            "disconnect_experimental_subscription",
            "list_experimental_subscription_bindings",
            "pause_experimental_subscription",
            "list_change_snapshots",
            "undo_change_snapshot",
            "preview_interrupted_config",
            "keep_interrupted_config",
            "preview_assignment_write",
            "apply_assignment_write",
            "list_pending_assignments",
            "acknowledge_assignment",
            "probe_mcp_runtimes",
            "batch_toggle_skill_app",
            "batch_toggle_mcp_app",
            "get_provider_header_summary",
            "retry_provider_headers",
            "probe_codex_draft",
            "get_credential_vault_status",
            "manage_credential_vault",
            "read_tool_catalog_drift",
            "observe_workbench_first_use",
            "read_workbench_first_use_sample",
        ] {
            assert!(registered.contains(command));
        }
        assert_eq!(registered.len(), 526, "review intentional handler changes");
        assert_eq!(
            allowed, registered,
            "every registered application command must be granted exactly once while an app ACL manifest exists"
        );
    }
}
