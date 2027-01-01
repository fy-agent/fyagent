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
mod tests;
