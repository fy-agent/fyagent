/* eslint-disable react-refresh/only-export-components */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";

import {
  BATCH_CONFIGURABLE_TARGETS,
  BATCH_SETUP_TARGET_IDS,
  type BatchSetupTargetId,
  type BatchSetupTargetSpec,
} from "../../domain/configuration/presets/desktopPresetTemplates";
import {
  API_PROTOCOL_LABELS,
  isToolOnlyApi,
  providerApiCredentialError,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";
import { softwareDestinationFromReturn } from "../../shared/config/navigation";
import type { AgentInstallReadiness } from "../../shared/features/agent-install-readiness";
import { getUndoEpochSnapshot } from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import {
  PRODUCT_DIRECTORY,
  type AgentCatalogId,
  type ProductDirectoryEntry,
} from "../../shared/features/directory";
import type {
  ManagedAuthConsumer,
  ManagedAuthProvider,
} from "../../shared/features/managed-auth";
import { classifyBatchSetupCommandError } from "../../shared/features/models";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  markFirstUseGuideCompleted,
} from "../../shared/features/queries";
import type {
  BatchProviderPreviewItem,
  BatchTargetOutcome,
} from "../../shared/features/types";
import { isValidWriteMetadataValue } from "../../shared/features/write-receipts";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import {
  Badge,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import {
  CLAUDE_EXPLICIT_V1_WARNING,
  claudeBaseUrlHasExplicitV1Path,
  isHttpUrl,
  type ModelTarget,
} from "./quickSetup";
import {
  buildBatchSetupWriteRequest,
  describeBatchCommandError,
  describeBatchTargetOutcome,
  reconcileBatchOutcomes,
  type BatchCommandErrorView,
  type BlockedWriteMap,
  type BlockedWriteRecord,
} from "./writeReceipts";
import "./SourceSetupDialog.css";

export type SourceSetupKind =
  | "official_account"
  | "personal_api_key"
  | "custom_gateway";

export type SourceSetupHandoff =
  | {
      readonly kind: "official-login";
      readonly consumer: ManagedAuthConsumer | null;
      readonly provider: ManagedAuthProvider | null;
    }
  | {
      readonly kind: "api-key-batch";
    }
  | {
      readonly kind: "gateway-template";
    };

interface PendingSourceSetupHandoff {
  readonly token: number;
  readonly intent: SourceSetupHandoff;
}

let nextHandoffToken = 1;
let pendingHandoff: PendingSourceSetupHandoff | null = null;

/**
 * In-memory one-shot cross-page handoff between #509 source subpages.
 * Stores only closed semantic enum choices—never API keys, URLs, or drafts—and
 * naturally resets on page reload or after its single consumption.
 */
export function enqueueSourceSetupHandoff(intent: SourceSetupHandoff): number {
  const token = nextHandoffToken++;
  pendingHandoff = { token, intent };
  return token;
}

export function readSourceSetupToken(state: unknown): number | null {
  if (!state || typeof state !== "object") return null;
  const candidate = (state as { sourceSetupToken?: unknown }).sourceSetupToken;
  return typeof candidate === "number" && Number.isInteger(candidate)
    ? candidate
    : null;
}

export function consumeSourceSetupHandoff<K extends SourceSetupHandoff["kind"]>(
  token: unknown,
  allowedKinds: readonly K[],
): Extract<SourceSetupHandoff, { kind: K }> | null {
  if (
    typeof token !== "number" ||
    !pendingHandoff ||
    pendingHandoff.token !== token
  ) {
    return null;
  }
  if (!allowedKinds.includes(pendingHandoff.intent.kind as K)) {
    return null;
  }
  const matched = pendingHandoff.intent as Extract<
    SourceSetupHandoff,
    { kind: K }
  >;
  pendingHandoff = null;
  return matched;
}

export function clearPendingSourceSetupHandoff(): void {
  pendingHandoff = null;
}

export const ORDERED_DIRECTORY_ENTRIES: readonly ProductDirectoryEntry[] = [
  ...PRODUCT_DIRECTORY,
].sort((a, b) => a.displayRank - b.displayRank);

export const CONFIGURABLE_DIRECTORY_TARGETS: readonly ProductDirectoryEntry[] =
  ORDERED_DIRECTORY_ENTRIES.filter(
    (entry) => entry.modelCapability === "configurable",
  );

export const OFFICIAL_ONLY_DIRECTORY_TARGETS: readonly ProductDirectoryEntry[] =
  ORDERED_DIRECTORY_ENTRIES.filter(
    (entry) => entry.modelCapability === "official-only",
  );

export const MANAGED_LOGIN_DIRECTORY_TARGETS: readonly ProductDirectoryEntry[] =
  ORDERED_DIRECTORY_ENTRIES.filter((entry) => entry.auth === "managed");

export const IN_APP_LOGIN_DIRECTORY_TARGETS: readonly ProductDirectoryEntry[] =
  ORDERED_DIRECTORY_ENTRIES.filter((entry) => entry.auth !== "managed");

export const BATCH_TARGET_AGENT_ID: Readonly<
  Record<BatchSetupTargetId, AgentCatalogId>
> = Object.fromEntries(
  PRODUCT_DIRECTORY.filter((entry) =>
    BATCH_SETUP_TARGET_IDS.includes(entry.modelTarget as BatchSetupTargetId),
  ).map((entry) => [entry.modelTarget, entry.agentId]),
) as Record<BatchSetupTargetId, AgentCatalogId>;

export type TargetReadinessStatus =
  | "checking"
  | "eligible"
  | "not_installed"
  | "not_runnable"
  | "not_configurable"
  | "unavailable"
  | "unknown";

export interface TargetInstallReadinessView {
  readonly status: TargetReadinessStatus;
  readonly eligible: boolean;
  readonly badgeLabel: string;
  readonly badgeTone: "neutral" | "accent" | "warning";
  readonly hint: string | null;
}

export function evaluateTargetInstallReadiness(
  expectedAgentId: AgentCatalogId,
  state: {
    readonly isPending: boolean;
    readonly isError: boolean;
    readonly data?: AgentInstallReadiness;
  },
): TargetInstallReadinessView {
  if (state.isPending && state.data === undefined) {
    return {
      status: "checking",
      eligible: false,
      badgeLabel: "检测中",
      badgeTone: "neutral",
      hint: "正在检测本机安装状态，确认安装前不可勾选或写入。",
    };
  }
  if (state.isError || !state.data || state.data.agentId !== expectedAgentId) {
    return {
      status: "unknown",
      eligible: false,
      badgeLabel: "状态未知",
      badgeTone: "warning",
      hint: "无法确认本机安装状态，为避免为未安装软件预配配置，暂不可勾选或写入。",
    };
  }
  switch (state.data.installState) {
    case "not_installed":
      return {
        status: "not_installed",
        eligible: false,
        badgeLabel: "未安装",
        badgeTone: "neutral",
        hint: "未检测到本机安装，不可写入（不会自动预配配置）。",
      };
    case "installed_not_runnable":
      return {
        status: "not_runnable",
        eligible: false,
        badgeLabel: "未就绪",
        badgeTone: "warning",
        hint: "已检测到安装但当前未就绪，暂不可写入。",
      };
    case "unavailable":
      return {
        status: "unavailable",
        eligible: false,
        badgeLabel: "检测不可用",
        badgeTone: "warning",
        hint: "本机安装检测暂不可用，确认安装前不可写入。",
      };
    case "unknown":
      return {
        status: "unknown",
        eligible: false,
        badgeLabel: "状态未知",
        badgeTone: "warning",
        hint: "无法确认本机安装状态，为避免为未安装软件预配配置，暂不可勾选或写入。",
      };
    case "installed":
      if (state.data.configurationEligibility?.state === "eligible") {
        return {
          status: "eligible",
          eligible: true,
          badgeLabel: "已安装可配置",
          badgeTone: "accent",
          hint: null,
        };
      }
      return {
        status: "not_configurable",
        eligible: false,
        badgeLabel: "暂不可配置",
        badgeTone: "warning",
        hint: "已检测到安装，但暂未满足可配置条件，不可写入。",
      };
  }
}

export function isBatchSetupTargetId(
  target: ModelTarget,
): target is BatchSetupTargetId {
  return BATCH_SETUP_TARGET_IDS.includes(target as BatchSetupTargetId);
}

export function officialOnlyReasonCopy(entry: ProductDirectoryEntry): string {
  if (entry.modelTarget === "trae") {
    return "由该软件内官方登录管理；自定义模型需在 TRAE Work CN 内添加，FyAgent 仅只读查看。";
  }
  return "由该软件内官方登录管理，官方不支持第三方 API Key 或自定义网关。";
}

function inAppLoginReasonCopy(entry: ProductDirectoryEntry): string {
  if (entry.modelCapability === "official-only") {
    return officialOnlyReasonCopy(entry);
  }
  if (entry.auth === "official_cli") {
    return "官方账号登录需在命令行内完成；如需使用 API Key 或网关，可改选另外两项。";
  }
  if (entry.auth === "official_desktop") {
    return "官方账号需在该软件客户端内登录；如需使用第三方 API 或网关，可改选另外两项。";
  }
  return "暂不支持在 FyAgent 内发起官方登录，请在该软件内登录或改用 API Key / 网关。";
}

export function officialOnlySoftwareDestination(
  entry: ProductDirectoryEntry,
): string {
  return softwareDestinationFromReturn(entry.agentId, "models");
}

function toManagedAuthConsumer(
  entry: ProductDirectoryEntry,
): ManagedAuthConsumer | null {
  switch (entry.agentId) {
    case "codex":
      return "codex";
    case "opencode":
      return "opencode";
    case "grokbuild":
      return "grokbuild";
    default:
      return null;
  }
}

function managedConsumerFromModelTarget(
  target: ModelTarget | null | undefined,
): ManagedAuthConsumer | null {
  if (!target) return null;
  const entry = MANAGED_LOGIN_DIRECTORY_TARGETS.find(
    (item) => item.modelTarget === target,
  );
  return entry ? toManagedAuthConsumer(entry) : null;
}

function initialConfigurableTarget(
  currentModelTarget: ModelTarget | null | undefined,
): ModelTarget {
  if (
    currentModelTarget &&
    CONFIGURABLE_DIRECTORY_TARGETS.some(
      (entry) => entry.modelTarget === currentModelTarget,
    )
  ) {
    return currentModelTarget;
  }
  return CONFIGURABLE_DIRECTORY_TARGETS[0]?.modelTarget ?? "claude";
}

const SOURCE_KIND_OPTIONS: ReadonlyArray<{
  readonly id: SourceSetupKind;
  readonly label: string;
  readonly summary: string;
}> = [
  {
    id: "official_account",
    label: "登录官方账号",
    summary: "使用软件对应的官方订阅或 OAuth 账号登录，无需粘贴第三方密钥。",
  },
  {
    id: "personal_api_key",
    label: "填自己的 API Key",
    summary: "使用你在主流模型平台申请的个人 API Key，为兼容软件填写配置。",
  },
  {
    id: "custom_gateway",
    label: "接公司或第三方网关",
    summary: "接入公司内部代理、中转站或自定义兼容接口，支持自定义地址与协议。",
  },
];

type ApiKeyFlowMode = "batch" | "single";
type GatewayFlowMode = "template" | "single";

interface ManagedLoginOption {
  readonly id: ManagedAuthConsumer | "save_only";
  readonly consumer: ManagedAuthConsumer | null;
  readonly label: string;
  readonly hint: string;
}

const MANAGED_LOGIN_OPTIONS: readonly ManagedLoginOption[] = [
  {
    id: "save_only",
    consumer: null,
    label: "仅保存官方账号（稍后分配）",
    hint: "先在登录表单中选择服务商并保存账号，之后再按需分配给软件。",
  },
  ...MANAGED_LOGIN_DIRECTORY_TARGETS.flatMap((entry) => {
    const consumer = toManagedAuthConsumer(entry);
    if (!consumer) return [];
    return [
      {
        id: consumer,
        consumer,
        label: entry.displayName,
        hint: `打开 ${entry.displayName} 对应的官方登录引导，完成后由你确认是否连接。`,
      },
    ];
  }),
];

function handleRovingRadioKeyDown<T extends string>(
  event: KeyboardEvent<HTMLElement>,
  values: readonly T[],
  current: T,
  onSelect: (next: T) => void,
  focusOption: (next: T) => void,
) {
  const index = values.indexOf(current);
  if (index < 0 || values.length === 0) return;
  let nextIndex: number | null = null;
  if (event.key === "ArrowRight" || event.key === "ArrowDown") {
    nextIndex = (index + 1) % values.length;
  } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
    nextIndex = (index - 1 + values.length) % values.length;
  } else if (event.key === "Home") {
    nextIndex = 0;
  } else if (event.key === "End") {
    nextIndex = values.length - 1;
  }
  if (nextIndex === null) return;
  event.preventDefault();
  const nextValue = values[nextIndex];
  if (!nextValue) return;
  onSelect(nextValue);
  focusOption(nextValue);
}

export interface SourceSetupDialogProps {
  open: boolean;
  originRef: DialogOriginRef | undefined;
  onOpenChange: (open: boolean) => void;
  currentModelTarget?: ModelTarget | null;
  currentManagedConsumer?: ManagedAuthConsumer | null;
  onOpenOfficialLogin: (options: {
    consumer: ManagedAuthConsumer | null;
    provider: ManagedAuthProvider | null;
  }) => void;
  onOpenApiKeyBatch: () => void;
  onOpenCustomGatewayTemplate: () => void;
  onOpenSingleSourceCreate?: (options: {
    target: BatchSetupTargetId;
    kind: "personal_api_key" | "custom_gateway";
  }) => void;
  onOpenModelTarget: (target: ModelTarget) => void;
  onOpenSoftwarePage: (destination: string) => void;
}

export function SourceSetupDialog({
  open,
  originRef,
  onOpenChange,
  currentModelTarget,
  currentManagedConsumer,
  onOpenOfficialLogin,
  onOpenApiKeyBatch,
  onOpenCustomGatewayTemplate,
  onOpenSingleSourceCreate,
  onOpenModelTarget,
  onOpenSoftwarePage,
}: SourceSetupDialogProps) {
  const resolveInitialConsumer = (): ManagedAuthConsumer | "save_only" => {
    if (
      currentManagedConsumer &&
      MANAGED_LOGIN_OPTIONS.some((item) => item.id === currentManagedConsumer)
    ) {
      return currentManagedConsumer;
    }
    const fromTarget = managedConsumerFromModelTarget(currentModelTarget);
    return fromTarget ?? "save_only";
  };

  const [prevOpen, setPrevOpen] = useState(open);
  const [selectedKind, setSelectedKind] =
    useState<SourceSetupKind>("official_account");
  const [selectedLoginOption, setSelectedLoginOption] = useState<
    ManagedAuthConsumer | "save_only"
  >(resolveInitialConsumer);
  const [apiKeyMode, setApiKeyMode] = useState<ApiKeyFlowMode>("batch");
  const [gatewayMode, setGatewayMode] = useState<GatewayFlowMode>("template");
  const [selectedTarget, setSelectedTarget] = useState<ModelTarget>(() =>
    initialConfigurableTarget(currentModelTarget),
  );

  if (prevOpen !== open) {
    setPrevOpen(open);
    if (open) {
      setSelectedKind("official_account");
      setSelectedLoginOption(resolveInitialConsumer());
      setApiKeyMode("batch");
      setGatewayMode("template");
      setSelectedTarget(initialConfigurableTarget(currentModelTarget));
    }
  }

  const kindRefs = useRef<
    Partial<Record<SourceSetupKind, HTMLButtonElement | null>>
  >({});
  const loginOptionRefs = useRef<
    Partial<Record<ManagedAuthConsumer | "save_only", HTMLButtonElement | null>>
  >({});
  const apiKeyModeRefs = useRef<
    Partial<Record<ApiKeyFlowMode, HTMLButtonElement | null>>
  >({});
  const gatewayModeRefs = useRef<
    Partial<Record<GatewayFlowMode, HTMLButtonElement | null>>
  >({});
  const targetOptionRefs = useRef<
    Partial<Record<ModelTarget, HTMLButtonElement | null>>
  >({});

  const selectedLoginEntry =
    MANAGED_LOGIN_OPTIONS.find((item) => item.id === selectedLoginOption) ??
    MANAGED_LOGIN_OPTIONS[0];
  const selectedTargetEntry =
    CONFIGURABLE_DIRECTORY_TARGETS.find(
      (entry) => entry.modelTarget === selectedTarget,
    ) ?? CONFIGURABLE_DIRECTORY_TARGETS[0];

  const primaryActionLabel = (() => {
    switch (selectedKind) {
      case "official_account":
        return "打开官方登录引导";
      case "personal_api_key":
        return apiKeyMode === "batch"
          ? "打开主流服务商配置"
          : onOpenSingleSourceCreate
            ? `新建 ${selectedTargetEntry?.displayName ?? "软件"} 空白 API Key 来源`
            : `前往 ${selectedTargetEntry?.displayName ?? "软件"} 填写 API Key`;
      case "custom_gateway":
        return gatewayMode === "template"
          ? "打开自定义网关表单"
          : onOpenSingleSourceCreate
            ? `新建 ${selectedTargetEntry?.displayName ?? "软件"} 独立网关来源`
            : `前往 ${selectedTargetEntry?.displayName ?? "软件"} 配置网关`;
    }
  })();

  const handlePrimaryContinue = () => {
    if (selectedKind === "official_account") {
      onOpenOfficialLogin({
        consumer: selectedLoginEntry?.consumer ?? null,
        provider: null,
      });
      return;
    }
    if (selectedKind === "personal_api_key") {
      if (apiKeyMode === "batch") {
        onOpenApiKeyBatch();
      } else if (
        onOpenSingleSourceCreate &&
        isBatchSetupTargetId(selectedTarget)
      ) {
        onOpenSingleSourceCreate({
          target: selectedTarget,
          kind: "personal_api_key",
        });
      } else {
        onOpenModelTarget(selectedTarget);
      }
      return;
    }
    if (gatewayMode === "template") {
      onOpenCustomGatewayTemplate();
    } else if (
      onOpenSingleSourceCreate &&
      isBatchSetupTargetId(selectedTarget)
    ) {
      onOpenSingleSourceCreate({
        target: selectedTarget,
        kind: "custom_gateway",
      });
    } else {
      onOpenModelTarget(selectedTarget);
    }
  };

  return (
    <Dialog
      open={open}
      size="comfortable"
      originRef={originRef}
      presentationKey={selectedKind}
      onOpenChange={onOpenChange}
      title="新增来源"
      description="先选择接入方式，再进入对应引导或配置表单；此处选择不会自动连接、测试、确认费用或改动本地配置。"
      actions={
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          <Button
            className="fy-control-button-primary"
            onClick={handlePrimaryContinue}
          >
            {primaryActionLabel}
          </Button>
        </>
      }
    >
      <div className="fy-source-setup-body">
        <section aria-label="来源接入方式">
          <div
            className="fy-source-setup-kind-grid"
            role="radiogroup"
            aria-label="选择来源接入方式"
          >
            {SOURCE_KIND_OPTIONS.map((option) => {
              const active = option.id === selectedKind;
              return (
                <button
                  key={option.id}
                  ref={(node) => {
                    kindRefs.current[option.id] = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  tabIndex={active ? 0 : -1}
                  className="fy-source-setup-kind-card"
                  data-selected={active ? "true" : undefined}
                  onClick={() => setSelectedKind(option.id)}
                  onKeyDown={(event) =>
                    handleRovingRadioKeyDown(
                      event,
                      SOURCE_KIND_OPTIONS.map((item) => item.id),
                      selectedKind,
                      setSelectedKind,
                      (next) => kindRefs.current[next]?.focus(),
                    )
                  }
                >
                  <strong>{option.label}</strong>
                  <span>{option.summary}</span>
                </button>
              );
            })}
          </div>
        </section>

        {selectedKind === "official_account" ? (
          <div className="fy-source-setup-panel">
            <section
              className="fy-source-setup-section"
              aria-label="可在 FyAgent 中发起官方登录的软件"
            >
              <strong className="fy-source-setup-section-title">
                选择要发起官方登录的目标
              </strong>
              <div
                className="fy-source-setup-choice-list"
                role="radiogroup"
                aria-label="选择要连接的官方账号目标"
              >
                {MANAGED_LOGIN_OPTIONS.map((option) => {
                  const active = option.id === selectedLoginOption;
                  return (
                    <button
                      key={option.id}
                      ref={(node) => {
                        loginOptionRefs.current[option.id] = node;
                      }}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      tabIndex={active ? 0 : -1}
                      className="fy-source-setup-choice-chip"
                      data-selected={active ? "true" : undefined}
                      onClick={() => setSelectedLoginOption(option.id)}
                      onKeyDown={(event) =>
                        handleRovingRadioKeyDown(
                          event,
                          MANAGED_LOGIN_OPTIONS.map((item) => item.id),
                          selectedLoginOption,
                          setSelectedLoginOption,
                          (next) => loginOptionRefs.current[next]?.focus(),
                        )
                      }
                    >
                      {option.label}
                    </button>
                  );
                })}
              </div>
              {selectedLoginEntry ? (
                <p className="fy-source-setup-hint">
                  {selectedLoginEntry.hint}
                </p>
              ) : null}
            </section>

            <InlineNotice tone="info">
              下一步仅打开现有官方账号登录表单，需你本人确认并完成登录；此处选择不会自动登录、连接、测通或改动软件配置。
            </InlineNotice>

            <section
              className="fy-source-setup-filtered"
              aria-label="已按目录过滤的软件内官方登录目标"
            >
              <strong className="fy-source-setup-section-title">
                由软件内官方登录管理（不在 FyAgent 中代发官方登录）
              </strong>
              <ul className="fy-source-setup-filtered-list">
                {IN_APP_LOGIN_DIRECTORY_TARGETS.map((entry) => {
                  const officialOnly =
                    entry.modelCapability === "official-only";
                  return (
                    <li
                      key={entry.agentId}
                      className="fy-source-setup-filtered-row"
                    >
                      <div className="fy-source-setup-filtered-copy">
                        <div className="fy-source-setup-filtered-title">
                          <strong>{entry.displayName}</strong>
                          <Badge tone="neutral">
                            {officialOnly ? "仅支持官方模型" : "软件内登录"}
                          </Badge>
                        </div>
                        <span>{inAppLoginReasonCopy(entry)}</span>
                      </div>
                      <div className="fy-source-setup-filtered-actions">
                        <Button
                          aria-label={`前往软件页：${entry.displayName}`}
                          onClick={() =>
                            onOpenSoftwarePage(
                              officialOnlySoftwareDestination(entry),
                            )
                          }
                        >
                          前往软件页
                        </Button>
                        {entry.modelTarget === "trae" ? (
                          <Button
                            aria-label={`查看只读模型：${entry.displayName}`}
                            onClick={() => onOpenModelTarget("trae")}
                          >
                            查看只读模型
                          </Button>
                        ) : null}
                      </div>
                    </li>
                  );
                })}
              </ul>
            </section>
          </div>
        ) : null}

        {selectedKind === "personal_api_key" ? (
          <div className="fy-source-setup-panel">
            <section
              className="fy-source-setup-section"
              aria-label="选择 API Key 配置方式"
            >
              <strong className="fy-source-setup-section-title">
                选择进入哪一个现有表单
              </strong>
              <div
                className="fy-source-setup-mode-grid"
                role="radiogroup"
                aria-label="选择 API Key 配置方式"
              >
                <button
                  ref={(node) => {
                    apiKeyModeRefs.current.batch = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={apiKeyMode === "batch"}
                  tabIndex={apiKeyMode === "batch" ? 0 : -1}
                  className="fy-source-setup-mode-card"
                  data-selected={apiKeyMode === "batch" ? "true" : undefined}
                  onClick={() => setApiKeyMode("batch")}
                  onKeyDown={(event) =>
                    handleRovingRadioKeyDown(
                      event,
                      ["batch", "single"] as const,
                      apiKeyMode,
                      setApiKeyMode,
                      (next) => apiKeyModeRefs.current[next]?.focus(),
                    )
                  }
                >
                  <strong>主流服务商一次配置多款软件</strong>
                  <span>
                    打开批量配置抽屉，选择
                    DeepSeek、OpenAI、Anthropic、Gemini、xAI、Ollama
                    等服务商模板，粘贴 API Key 后先预览再写入。
                  </span>
                </button>
                <button
                  ref={(node) => {
                    apiKeyModeRefs.current.single = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={apiKeyMode === "single"}
                  tabIndex={apiKeyMode === "single" ? 0 : -1}
                  className="fy-source-setup-mode-card"
                  data-selected={apiKeyMode === "single" ? "true" : undefined}
                  onClick={() => setApiKeyMode("single")}
                  onKeyDown={(event) =>
                    handleRovingRadioKeyDown(
                      event,
                      ["batch", "single"] as const,
                      apiKeyMode,
                      setApiKeyMode,
                      (next) => apiKeyModeRefs.current[next]?.focus(),
                    )
                  }
                >
                  <strong>为单款软件单独填写 API Key</strong>
                  <span>
                    打开与当前页面未保存草稿完全隔离的独立空白表单，仅凭本次显式填写的参数测通、预览与写入。
                  </span>
                </button>
              </div>

              {apiKeyMode === "single" ? (
                <div className="fy-source-setup-target-picker">
                  <span className="fy-source-setup-sublabel">
                    选择兼容软件（已按目录排除官方独享软件）
                  </span>
                  <div
                    className="fy-source-setup-choice-list"
                    role="radiogroup"
                    aria-label="选择要配置的软件"
                  >
                    {CONFIGURABLE_DIRECTORY_TARGETS.map((entry) => {
                      const active = entry.modelTarget === selectedTarget;
                      return (
                        <button
                          key={entry.agentId}
                          ref={(node) => {
                            targetOptionRefs.current[entry.modelTarget] = node;
                          }}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          tabIndex={active ? 0 : -1}
                          className="fy-source-setup-choice-chip"
                          data-selected={active ? "true" : undefined}
                          onClick={() => setSelectedTarget(entry.modelTarget)}
                          onKeyDown={(event) =>
                            handleRovingRadioKeyDown(
                              event,
                              CONFIGURABLE_DIRECTORY_TARGETS.map(
                                (item) => item.modelTarget,
                              ),
                              selectedTarget,
                              setSelectedTarget,
                              (next) => targetOptionRefs.current[next]?.focus(),
                            )
                          }
                        >
                          {entry.displayName}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ) : null}
            </section>

            <InlineNotice tone="info">
              下一步仅打开对应配置表单或批量配置抽屉；填写、测通并确认写入前，不会改动本地配置，也不代表已连接或费用已确认。
            </InlineNotice>

            <section
              className="fy-source-setup-filtered"
              aria-label="已按目录过滤的官方独享软件"
            >
              <strong className="fy-source-setup-section-title">
                已按目录过滤（不支持第三方 API Key 配置）
              </strong>
              <ul className="fy-source-setup-filtered-list">
                {OFFICIAL_ONLY_DIRECTORY_TARGETS.map((entry) => (
                  <li
                    key={entry.agentId}
                    className="fy-source-setup-filtered-row"
                  >
                    <div className="fy-source-setup-filtered-copy">
                      <div className="fy-source-setup-filtered-title">
                        <strong>{entry.displayName}</strong>
                        <Badge tone="neutral">仅支持官方模型</Badge>
                      </div>
                      <span>{officialOnlyReasonCopy(entry)}</span>
                    </div>
                    <div className="fy-source-setup-filtered-actions">
                      <Button
                        aria-label={`前往软件页：${entry.displayName}`}
                        onClick={() =>
                          onOpenSoftwarePage(
                            officialOnlySoftwareDestination(entry),
                          )
                        }
                      >
                        前往软件页
                      </Button>
                      {entry.modelTarget === "trae" ? (
                        <Button
                          aria-label={`查看只读模型：${entry.displayName}`}
                          onClick={() => onOpenModelTarget("trae")}
                        >
                          查看只读模型
                        </Button>
                      ) : null}
                    </div>
                  </li>
                ))}
              </ul>
            </section>
          </div>
        ) : null}

        {selectedKind === "custom_gateway" ? (
          <div className="fy-source-setup-panel">
            <section
              className="fy-source-setup-section"
              aria-label="选择网关接入方式"
            >
              <strong className="fy-source-setup-section-title">
                选择进入哪一个现有表单
              </strong>
              <div
                className="fy-source-setup-mode-grid"
                role="radiogroup"
                aria-label="选择网关接入方式"
              >
                <button
                  ref={(node) => {
                    gatewayModeRefs.current.template = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={gatewayMode === "template"}
                  tabIndex={gatewayMode === "template" ? 0 : -1}
                  className="fy-source-setup-mode-card"
                  data-selected={
                    gatewayMode === "template" ? "true" : undefined
                  }
                  onClick={() => setGatewayMode("template")}
                  onKeyDown={(event) =>
                    handleRovingRadioKeyDown(
                      event,
                      ["template", "single"] as const,
                      gatewayMode,
                      setGatewayMode,
                      (next) => gatewayModeRefs.current[next]?.focus(),
                    )
                  }
                >
                  <strong>新建自定义网关模板（多款软件复用）</strong>
                  <span>
                    打开批量配置抽屉中的「新建自定义网关模板」表单，填写网关地址、默认模型与协议，保存后可预览并分发至兼容软件。
                  </span>
                </button>
                <button
                  ref={(node) => {
                    gatewayModeRefs.current.single = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={gatewayMode === "single"}
                  tabIndex={gatewayMode === "single" ? 0 : -1}
                  className="fy-source-setup-mode-card"
                  data-selected={gatewayMode === "single" ? "true" : undefined}
                  onClick={() => setGatewayMode("single")}
                  onKeyDown={(event) =>
                    handleRovingRadioKeyDown(
                      event,
                      ["template", "single"] as const,
                      gatewayMode,
                      setGatewayMode,
                      (next) => gatewayModeRefs.current[next]?.focus(),
                    )
                  }
                >
                  <strong>在单款软件中手动接入网关</strong>
                  <span>
                    打开与当前页面未保存草稿完全隔离的独立空白网关表单，不继承旧密钥或旧请求头，仅按本次显式输入预览与写入。
                  </span>
                </button>
              </div>

              {gatewayMode === "single" ? (
                <div className="fy-source-setup-target-picker">
                  <span className="fy-source-setup-sublabel">
                    选择兼容软件（已按目录排除官方独享软件）
                  </span>
                  <div
                    className="fy-source-setup-choice-list"
                    role="radiogroup"
                    aria-label="选择要配置的软件"
                  >
                    {CONFIGURABLE_DIRECTORY_TARGETS.map((entry) => {
                      const active = entry.modelTarget === selectedTarget;
                      return (
                        <button
                          key={entry.agentId}
                          ref={(node) => {
                            targetOptionRefs.current[entry.modelTarget] = node;
                          }}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          tabIndex={active ? 0 : -1}
                          className="fy-source-setup-choice-chip"
                          data-selected={active ? "true" : undefined}
                          onClick={() => setSelectedTarget(entry.modelTarget)}
                          onKeyDown={(event) =>
                            handleRovingRadioKeyDown(
                              event,
                              CONFIGURABLE_DIRECTORY_TARGETS.map(
                                (item) => item.modelTarget,
                              ),
                              selectedTarget,
                              setSelectedTarget,
                              (next) => targetOptionRefs.current[next]?.focus(),
                            )
                          }
                        >
                          {entry.displayName}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ) : null}

              <details className="fy-models-details">
                <summary>高级说明：底层协议模式与 omp 配置文件</summary>
                <p className="fy-source-setup-hint">
                  Claude Code 与 Codex 的连接模式切换，以及 Oh My Pi (omp) 的
                  models.yml 与 config.yml
                  原始配置，均保留在各自软件配置页内按需调整。
                </p>
              </details>
            </section>

            <InlineNotice tone="info">
              下一步仅打开自定义网关模板或目标软件表单；填写、连通测试并确认写入前，来源尚未生效，也不会自动提交或确认费用归属。
            </InlineNotice>

            <section
              className="fy-source-setup-filtered"
              aria-label="已按目录过滤的官方独享软件"
            >
              <strong className="fy-source-setup-section-title">
                已按目录过滤（不支持接入公司或第三方网关）
              </strong>
              <ul className="fy-source-setup-filtered-list">
                {OFFICIAL_ONLY_DIRECTORY_TARGETS.map((entry) => (
                  <li
                    key={entry.agentId}
                    className="fy-source-setup-filtered-row"
                  >
                    <div className="fy-source-setup-filtered-copy">
                      <div className="fy-source-setup-filtered-title">
                        <strong>{entry.displayName}</strong>
                        <Badge tone="neutral">仅支持官方模型</Badge>
                      </div>
                      <span>{officialOnlyReasonCopy(entry)}</span>
                    </div>
                    <div className="fy-source-setup-filtered-actions">
                      <Button
                        aria-label={`前往软件页：${entry.displayName}`}
                        onClick={() =>
                          onOpenSoftwarePage(
                            officialOnlySoftwareDestination(entry),
                          )
                        }
                      >
                        前往软件页
                      </Button>
                      {entry.modelTarget === "trae" ? (
                        <Button
                          aria-label={`查看只读模型：${entry.displayName}`}
                          onClick={() => onOpenModelTarget("trae")}
                        >
                          查看只读模型
                        </Button>
                      ) : null}
                    </div>
                  </li>
                ))}
              </ul>
            </section>
          </div>
        ) : null}
      </div>
    </Dialog>
  );
}

const SINGLE_TARGET_LABEL_MAP: Readonly<Record<BatchSetupTargetId, string>> =
  Object.fromEntries(
    BATCH_CONFIGURABLE_TARGETS.map((item) => [item.id, item.label]),
  ) as Record<BatchSetupTargetId, string>;

function protocolsForBatchTarget(
  target: BatchSetupTargetId,
): readonly ApiProtocol[] {
  if (target === "claude") return ["anthropic"];
  if (target === "codex" || target === "grokbuild") {
    return ["responses", "chat"];
  }
  return ["chat"];
}

function defaultProtocolForBatchTarget(
  target: BatchSetupTargetId,
): ApiProtocol {
  return protocolsForBatchTarget(target)[0] ?? "chat";
}

function buildIsolatedProviderId(
  target: BatchSetupTargetId,
  name: string,
  sessionKey: number,
): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32);
  return `new-${target}-${slug || "source"}-${sessionKey}`;
}

function createProbeRequestId(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID();
  }
  return `single-source-probe-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
}

function secretLeakValidationError(
  name: string,
  baseUrl: string,
  modelId: string,
  apiKey: string,
): string | null {
  if (!apiKey) return null;
  if (name.includes(apiKey)) return "配置名称不能包含 API Key。";
  if (modelId.includes(apiKey)) return "模型 ID 不能包含 API Key。";
  if (isHttpUrl(baseUrl)) {
    const parsed = new URL(baseUrl);
    const pathCollision = parsed.pathname.split("/").some((segment) => {
      if (segment.includes(apiKey)) return true;
      try {
        return decodeURIComponent(segment).includes(apiKey);
      } catch {
        return false;
      }
    });
    if (
      parsed.hostname.includes(apiKey.toLocaleLowerCase("en-US")) ||
      pathCollision
    ) {
      return "服务地址不能包含 API Key。";
    }
  }
  return null;
}

interface BoundSinglePreview {
  readonly previewId: string;
  readonly draftSignature: string;
  readonly spec: BatchSetupTargetSpec;
  readonly item: BatchProviderPreviewItem;
  readonly hasUnready: boolean;
}

export interface SingleSourceCreateDialogProps {
  open: boolean;
  sessionKey: number;
  target: BatchSetupTargetId;
  kind: "personal_api_key" | "custom_gateway";
  originRef: DialogOriginRef | undefined;
  blockedTargets?: BlockedWriteMap;
  onBlockTargets?: (records: readonly BlockedWriteRecord[]) => void;
  onApplyingChange?: (applying: boolean) => void;
  onOpenChange: (open: boolean) => void;
}

/**
 * Isolated blank single-software creation flow triggered from 「新增来源」.
 * Never reads or mutates the underlying editing panel's unsaved draft, saved
 * credentials, vault sessions, or existing custom headers.
 */
export function SingleSourceCreateDialog({
  open,
  sessionKey,
  target,
  kind,
  originRef,
  blockedTargets,
  onBlockTargets,
  onApplyingChange,
  onOpenChange,
}: SingleSourceCreateDialogProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const agentId = BATCH_TARGET_AGENT_ID[target];
  const targetLabel = SINGLE_TARGET_LABEL_MAP[target];
  const protocols = protocolsForBatchTarget(target);

  const readinessQuery = useQuery({
    queryKey: featureKeys.agentInstallReadiness(agentId),
    queryFn: () => ports.agentInstallReadiness.get(agentId),
    enabled: open,
    retry: false,
  });
  const readiness = evaluateTargetInstallReadiness(agentId, {
    isPending: readinessQuery.isPending,
    isError: readinessQuery.isError,
    data: readinessQuery.data,
  });

  const [name, setName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [apiKeyRevision, setApiKeyRevision] = useState(0);
  const [modelId, setModelId] = useState("");
  const [protocol, setProtocol] = useState<ApiProtocol>(() =>
    defaultProtocolForBatchTarget(target),
  );
  const [probeBusy, setProbeBusy] = useState(false);
  const [probeFeedback, setProbeFeedback] = useState<{
    tone: "info" | "error";
    text: string;
  } | null>(null);
  const [previewState, setPreviewState] = useState<BoundSinglePreview | null>(
    null,
  );
  const [outcome, setOutcome] = useState<BatchTargetOutcome | null>(null);
  const [busy, setBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [commandError, setCommandError] =
    useState<BatchCommandErrorView | null>(null);

  const writeLockRef = useRef(false);
  const previewGenRef = useRef(0);
  const probeGenRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const blockedRecord = blockedTargets?.[target];
  const blocked = Boolean(blockedRecord);
  const trimmedName = name.trim();
  const trimmedBaseUrl = baseUrl.trim();
  const trimmedApiKey = apiKey.trim();
  const trimmedModelId = modelId.trim();
  const restrictedPlan = isToolOnlyApi(trimmedBaseUrl, trimmedApiKey);
  const credentialError =
    trimmedApiKey.length > 0
      ? providerApiCredentialError(trimmedBaseUrl, trimmedApiKey, protocol)
      : null;
  const leakError = secretLeakValidationError(
    trimmedName,
    trimmedBaseUrl,
    trimmedModelId,
    trimmedApiKey,
  );

  const draftSignature = `${target}::${trimmedName}::${trimmedBaseUrl}::${trimmedModelId}::${protocol}::${apiKeyRevision}::${readiness.eligible ? "1" : "0"}`;
  const activePreview =
    previewState && previewState.draftSignature === draftSignature
      ? previewState
      : null;

  const invalidatePreviewAndProbe = () => {
    previewGenRef.current += 1;
    probeGenRef.current += 1;
    setPreviewState(null);
    setProbeFeedback(null);
    setError(null);
    setCommandError(null);
  };

  const canProbe =
    target !== "omp" &&
    !restrictedPlan &&
    !busy &&
    !probeBusy &&
    isHttpUrl(trimmedBaseUrl) &&
    trimmedApiKey.length > 0 &&
    trimmedModelId.length > 0 &&
    !credentialError &&
    !leakError;

  const canPreview =
    !busy &&
    !probeBusy &&
    !blocked &&
    readiness.eligible &&
    trimmedName.length > 0 &&
    isHttpUrl(trimmedBaseUrl) &&
    trimmedApiKey.length > 0 &&
    trimmedModelId.length > 0 &&
    !credentialError &&
    !leakError;

  const handleProbe = async () => {
    if (!canProbe) return;
    const reqGen = ++probeGenRef.current;
    setProbeBusy(true);
    setProbeFeedback(null);
    setError(null);
    const request = {
      requestId: createProbeRequestId(),
      app: target,
      baseUrl: trimmedBaseUrl,
      apiKey: trimmedApiKey,
      modelId: trimmedModelId,
      protocol,
    } as const;
    try {
      const result =
        target === "workbuddy"
          ? await ports.workbuddy.checkModel({
              ...request,
              app: "workbuddy",
              protocol: "chat",
            })
          : target === "opencode"
            ? await ports.opencodeModels.checkModel({
                ...request,
                app: "opencode",
                protocol: "chat",
              })
            : await ports.providers.checkModel({
                ...request,
                app: target,
              });
      if (!mountedRef.current || probeGenRef.current !== reqGen) return;
      if (result.success) {
        setProbeFeedback({
          tone: "info",
          text:
            result.responseTimeMs !== null
              ? `连通测试成功（模型 ${trimmedModelId}，耗时 ${result.responseTimeMs} ms）；尚未写入本地配置。`
              : `连通测试成功（模型 ${trimmedModelId}）；尚未写入本地配置。`,
        });
      } else {
        setProbeFeedback({
          tone: "error",
          text: "连通测试未通过，请核对本次填写的地址、API Key、协议与模型 ID 后重试。",
        });
      }
    } catch {
      if (!mountedRef.current || probeGenRef.current !== reqGen) return;
      setProbeFeedback({
        tone: "error",
        text: "无法完成连通测试，请检查地址与凭据后重试。",
      });
    } finally {
      if (mountedRef.current && probeGenRef.current === reqGen) {
        setProbeBusy(false);
      }
    }
  };

  const invalidateModelQueries = async () => {
    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: featureKeys.modelHealthOverview,
      }),
      queryClient.invalidateQueries({ queryKey: featureKeys.workbuddyStatus }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.workbuddyModelIds,
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.openCodeModelSnapshot,
      }),
      queryClient.invalidateQueries({ queryKey: featureKeys.ompConfig }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.providerSummary("codex"),
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.providerSummary("claude"),
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.providerSummary("grokbuild"),
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.codexReloadStatus,
      }),
    ]);
  };

  const handlePreview = async () => {
    if (writeLockRef.current || !canPreview) return;
    const reqGen = ++previewGenRef.current;
    const spec: BatchSetupTargetSpec = {
      target,
      providerId: buildIsolatedProviderId(target, trimmedName, sessionKey),
      providerName: trimmedName,
      baseUrl: trimmedBaseUrl,
      modelId: trimmedModelId,
      extraModelIds: [],
      protocol,
    };
    setBusy(true);
    setError(null);
    setCommandError(null);
    try {
      const result = await ports.providers.previewBatchSetup({
        targets: [spec],
      });
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      if (!isValidWriteMetadataValue(result.previewId)) {
        setPreviewState(null);
        setError("预览标识缺失或无效，无法继续写入，请重新预览。");
        return;
      }
      const item =
        result.items.length === 1 && result.items[0]?.target === target
          ? result.items[0]
          : null;
      if (!item) {
        setPreviewState(null);
        setError("预览结果与目标应用不一致，已拒绝继续写入，请重新预览。");
        return;
      }
      setPreviewState({
        previewId: result.previewId,
        draftSignature,
        spec,
        item,
        hasUnready: !item.ready,
      });
    } catch {
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      setPreviewState(null);
      setError("无法生成写入预览，请检查配置目录权限后重试。");
    } finally {
      if (mountedRef.current && previewGenRef.current === reqGen) {
        setBusy(false);
      }
    }
  };

  const handleApply = async () => {
    if (
      writeLockRef.current ||
      busy ||
      blocked ||
      !readiness.eligible ||
      !activePreview ||
      activePreview.hasUnready ||
      !trimmedApiKey
    ) {
      return;
    }
    const submittedPreview = activePreview;
    previewGenRef.current += 1;
    setPreviewState(null);
    writeLockRef.current = true;
    setBusy(true);
    setApplying(true);
    onApplyingChange?.(true);
    setError(null);
    setCommandError(null);

    try {
      const freshWrite = buildBatchSetupWriteRequest(
        submittedPreview.previewId,
      );
      const res = await ports.providers.applyBatchSetup(
        {
          apiKey: trimmedApiKey,
          targets: [submittedPreview.spec],
        },
        freshWrite,
      );
      const reconciled = reconcileBatchOutcomes([target], res.outcomes);
      const targetOutcome = reconciled[0] ?? null;
      const view = targetOutcome
        ? describeBatchTargetOutcome(targetOutcome)
        : null;
      if (targetOutcome && view?.blocksRetry) {
        onBlockTargets?.([
          {
            target,
            outcome:
              view.effectiveOutcome === "rollback_failed"
                ? "rollback_failed"
                : "unknown",
            ...(targetOutcome.receipt?.stage
              ? { stage: targetOutcome.receipt.stage }
              : {}),
            ...(targetOutcome.receipt?.reason
              ? { reason: targetOutcome.receipt.reason }
              : {}),
            ...(targetOutcome.receipt?.beforeRevision
              ? { beforeRevision: targetOutcome.receipt.beforeRevision }
              : {}),
            paths: targetOutcome.paths,
            undoEpochAtBlock: getUndoEpochSnapshot(),
          },
        ]);
      }
      if (view?.confirmed) {
        markFirstUseGuideCompleted(queryClient, ports);
      }
      void invalidateModelQueries();
      if (!mountedRef.current) return;
      setOutcome(targetOutcome);
      if (view?.confirmed) {
        setApiKey("");
        setApiKeyRevision((value) => value + 1);
      }
    } catch (err) {
      const code = classifyBatchSetupCommandError(err);
      const view = describeBatchCommandError(code);
      if (view.blocksWrites) {
        onBlockTargets?.([
          {
            target,
            outcome: "unknown",
            stage: "Readback",
            reason:
              code === "reconciliation_required"
                ? "reconciliation_required"
                : code === "worker_failed"
                  ? "worker_failed"
                  : "readback_failed",
            undoEpochAtBlock: getUndoEpochSnapshot(),
          },
        ]);
      }
      if (!mountedRef.current) return;
      setCommandError(view);
    } finally {
      writeLockRef.current = false;
      onApplyingChange?.(false);
      if (mountedRef.current) {
        setApplying(false);
        setBusy(false);
      }
    }
  };

  const handleDismiss = () => {
    if (writeLockRef.current || applying) return;
    setApiKey("");
    setApiKeyRevision((value) => value + 1);
    invalidatePreviewAndProbe();
    onOpenChange(false);
  };

  const outcomeView = outcome ? describeBatchTargetOutcome(outcome) : null;

  return (
    <Dialog
      open={open}
      size="comfortable"
      originRef={originRef}
      dismissible={!applying}
      onOpenChange={(next) => {
        if (!next) {
          handleDismiss();
        }
      }}
      title={`新建来源 · ${targetLabel}`}
      description={
        kind === "custom_gateway"
          ? "独立空白网关表单：与页面既有未保存草稿及已保存凭据完全隔离，仅使用本次显式填写的参数进行测通、预览与写入。"
          : "独立空白表单：与页面既有未保存草稿及已保存凭据完全隔离，仅使用本次显式填写的参数进行测通、预览与写入。"
      }
      actions={
        <>
          <Button disabled={applying} onClick={handleDismiss}>
            {outcome ? "关闭" : "取消"}
          </Button>
          {activePreview ? (
            <>
              <Button
                disabled={busy}
                onClick={() => {
                  previewGenRef.current += 1;
                  setPreviewState(null);
                  setCommandError(null);
                }}
              >
                返回修改
              </Button>
              <Button
                className="fy-control-button-primary"
                disabled={
                  busy ||
                  activePreview.hasUnready ||
                  blocked ||
                  !readiness.eligible
                }
                onClick={() => void handleApply()}
              >
                {applying ? "正在写入…" : "确认写入"}
              </Button>
            </>
          ) : (
            <Button
              className="fy-control-button-primary"
              disabled={!canPreview}
              onClick={() => void handlePreview()}
            >
              {busy ? "正在检查…" : "预览改动范围"}
            </Button>
          )}
        </>
      }
    >
      <div className="fy-preset-batch-body">
        <div className="fy-preset-batch-target-row">
          <span className="fy-preset-batch-target-name">{targetLabel}</span>
          <Badge tone={readiness.badgeTone}>{readiness.badgeLabel}</Badge>
          {blocked ? (
            <Badge tone="warning">
              {blockedRecord?.outcome === "rollback_failed"
                ? "恢复失败，已暂停写入"
                : "结果待确认，已暂停写入"}
            </Badge>
          ) : null}
        </div>

        {!readiness.eligible && readiness.hint ? (
          <InlineNotice tone="warning">{readiness.hint}</InlineNotice>
        ) : null}
        {blocked ? (
          <InlineNotice tone="error">
            该应用当前存在待核对写入限制，已暂停新建写入；请先完成重新检查后再试。
          </InlineNotice>
        ) : null}

        <div className="fy-custom-template-fields">
          <div className="fy-control-field">
            <label htmlFor="single-source-name">配置名称</label>
            <Input
              id="single-source-name"
              disabled={busy || applying}
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                invalidatePreviewAndProbe();
              }}
              placeholder={`例如 新建 ${targetLabel} 来源`}
              autoComplete="off"
            />
          </div>

          <div className="fy-control-field">
            <label htmlFor="single-source-protocol">API 协议</label>
            <select
              id="single-source-protocol"
              className="fy-control-select"
              value={protocol}
              disabled={busy || applying || protocols.length <= 1}
              onChange={(event) => {
                const next = event.target.value as ApiProtocol;
                if (protocols.includes(next)) {
                  setProtocol(next);
                  invalidatePreviewAndProbe();
                }
              }}
            >
              {protocols.map((item) => (
                <option key={item} value={item}>
                  {API_PROTOCOL_LABELS[item]}
                </option>
              ))}
            </select>
          </div>

          <div className="fy-control-field">
            <label htmlFor="single-source-base-url">服务地址</label>
            <Input
              id="single-source-base-url"
              type="url"
              disabled={busy || applying}
              value={baseUrl}
              onChange={(event) => {
                setBaseUrl(event.target.value);
                invalidatePreviewAndProbe();
              }}
              placeholder={
                target === "claude"
                  ? "https://gateway.example"
                  : "https://gateway.example/v1"
              }
              autoComplete="off"
              spellCheck={false}
            />
          </div>

          <div className="fy-control-field">
            <label htmlFor="single-source-api-key">API Key</label>
            <SecretInput
              id="single-source-api-key"
              disabled={busy || applying}
              value={apiKey}
              onChange={(event) => {
                setApiKey(event.target.value);
                setApiKeyRevision((value) => value + 1);
                invalidatePreviewAndProbe();
              }}
              placeholder="请输入本次新建来源专用的 API Key"
              autoComplete="off"
              spellCheck={false}
              revealLabel="显示 API Key"
              hideLabel="隐藏 API Key"
            />
          </div>

          <div className="fy-control-field">
            <label htmlFor="single-source-model-id">模型 ID</label>
            <Input
              id="single-source-model-id"
              disabled={busy || applying}
              value={modelId}
              onChange={(event) => {
                setModelId(event.target.value);
                invalidatePreviewAndProbe();
              }}
              placeholder="例如 gpt-5.4 或 claude-sonnet-4-6"
              autoComplete="off"
              spellCheck={false}
            />
          </div>
        </div>

        {target === "claude" && claudeBaseUrlHasExplicitV1Path(baseUrl) ? (
          <InlineNotice tone="warning">
            {CLAUDE_EXPLICIT_V1_WARNING}
          </InlineNotice>
        ) : null}
        {credentialError ? (
          <InlineNotice tone="error">{credentialError}</InlineNotice>
        ) : null}
        {leakError ? (
          <InlineNotice tone="error">{leakError}</InlineNotice>
        ) : null}
        {restrictedPlan ? (
          <InlineNotice tone="info">
            此套餐请在允许的目标编程工具中验证；独立新建表单不发送模型测试请求。
          </InlineNotice>
        ) : null}
        {target === "codex" && kind === "custom_gateway" ? (
          <InlineNotice tone="info">
            独立新建表单不会继承既有 Codex
            自定义请求头或已保存密钥，仅按本次显式填写的参数测通、预览与写入。
          </InlineNotice>
        ) : null}

        <div className="fy-models-actions">
          <Button disabled={!canProbe} onClick={() => void handleProbe()}>
            {probeBusy ? "测通中…" : "测试连通"}
          </Button>
          {target === "omp" ? (
            <span className="fy-source-setup-hint">
              Oh My Pi (omp)
              暂不支持在独立新建表单内直接测通，请先预览改动范围并写入后在对应面板验证。
            </span>
          ) : null}
        </div>

        {probeFeedback ? (
          <InlineNotice tone={probeFeedback.tone}>
            {probeFeedback.text}
          </InlineNotice>
        ) : null}

        {applying ? (
          <div className="fy-models-loading">
            <Spinner label="正在写入新建来源" />
            <span>
              正在写入 {targetLabel} 配置并核验结果，完成前请勿关闭窗口。
            </span>
          </div>
        ) : null}

        {error ? <InlineNotice tone="error">{error}</InlineNotice> : null}
        {commandError ? (
          <InlineNotice tone={commandError.tone}>
            {commandError.message}
          </InlineNotice>
        ) : null}

        {activePreview ? (
          <section
            className="fy-preset-batch-preview"
            aria-label="即将改动的配置文件预览"
          >
            <strong>即将改动的配置文件</strong>
            <ul>
              <li>
                <div>
                  <strong>{targetLabel}</strong> · 模型{" "}
                  <code>{activePreview.item.modelId}</code> · 地址{" "}
                  <code>{activePreview.item.baseUrl}</code>
                </div>
                {activePreview.item.paths.length > 0 ? (
                  <div className="fy-preset-batch-paths">
                    文件：{activePreview.item.paths.join(" , ")}
                  </div>
                ) : null}
                {activePreview.item.warning ? (
                  <InlineNotice tone="warning">
                    {activePreview.item.warning}
                  </InlineNotice>
                ) : null}
              </li>
            </ul>
          </section>
        ) : null}

        {outcome && outcomeView ? (
          <section className="fy-preset-batch-outcomes" aria-label="写入结果">
            <strong>执行结果</strong>
            <ul>
              <li className="fy-preset-batch-outcome-row">
                <Badge tone={outcomeView.badgeTone}>
                  {outcomeView.badgeLabel}
                </Badge>
                <strong>{targetLabel}</strong>
                <span>
                  {outcomeView.summary}
                  {outcomeView.blocksRetry && outcome.paths.length > 0
                    ? `（受影响文件：${outcome.paths.join(" , ")}）`
                    : ""}
                </span>
              </li>
            </ul>
          </section>
        ) : null}
      </div>
    </Dialog>
  );
}
