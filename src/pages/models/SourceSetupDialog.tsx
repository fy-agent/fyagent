/* eslint-disable react-refresh/only-export-components */
import { useRef, useState, type KeyboardEvent } from "react";

import { softwareDestinationFromReturn } from "../../shared/config/navigation";
import {
  PRODUCT_DIRECTORY,
  type ProductDirectoryEntry,
} from "../../shared/features/directory";
import type {
  ManagedAuthConsumer,
  ManagedAuthProvider,
} from "../../shared/features/managed-auth";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../shared/ui/primitives";
import type { ModelTarget } from "./quickSetup";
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
          : `前往 ${selectedTargetEntry?.displayName ?? "软件"} 填写 API Key`;
      case "custom_gateway":
        return gatewayMode === "template"
          ? "打开自定义网关表单"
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
      } else {
        onOpenModelTarget(selectedTarget);
      }
      return;
    }
    if (gatewayMode === "template") {
      onOpenCustomGatewayTemplate();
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
                    打开指定兼容软件的模型配置表单，逐项填写地址、密钥与模型并单独测通。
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
                    前往指定软件的配置表单；Codex 支持自定义 HTTP 请求头，Oh My
                    Pi (omp) 支持配置文件管理。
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
