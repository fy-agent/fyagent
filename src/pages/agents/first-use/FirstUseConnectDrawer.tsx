import { useState } from "react";

import { getAgentBrand } from "../../../shared/assets/agents";
import type { AgentCatalogEntry } from "../../../shared/features/types";
import { Button, PressableButton } from "../../../shared/ui/Button";
import { BrandIconFrame } from "../../../shared/ui/catalog";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../../shared/ui/primitives";
import type { InstalledMissingAccountObservation } from "./probe";

export type FirstUseConnectSourceKind =
  | "official_account"
  | "personal_api_key"
  | "custom_gateway";

interface SourceOptionMeta {
  readonly id: FirstUseConnectSourceKind;
  readonly label: string;
  readonly summary: string;
  readonly billingDisclosure: string;
  readonly routePath:
    | "/connections/sources/auth"
    | "/connections/sources/models";
  readonly routeButtonLabel: string;
}

const CONNECT_SOURCE_OPTIONS: readonly SourceOptionMeta[] = [
  {
    id: "official_account",
    label: "官方账号登录",
    summary: "沿用你已有的官方订阅或账号额度，在统一账号中心完成授权。",
    billingDisclosure:
      "计费说明：使用你自己的官方账号额度结算，FyAgent 不代扣费，也不建立云端代付池。",
    routePath: "/connections/sources/auth",
    routeButtonLabel: "前往账号与认证中心",
  },
  {
    id: "personal_api_key",
    label: "个人 API Key",
    summary: "填入个人模型 API Key，按你自己的模型服务商账单直连计费。",
    billingDisclosure:
      "计费说明：请求将按你的个人 API Key 所属服务商资费结算，发送前可随时取消或切换。",
    routePath: "/connections/sources/models",
    routeButtonLabel: "前往统一模型来源配置",
  },
  {
    id: "custom_gateway",
    label: "自定义网关 / 本机模型",
    summary: "接入团队兼容网关或本机 Ollama / LM Studio 等离线本地接口。",
    billingDisclosure:
      "计费说明：指向你指定的自定义或本机地址，本机回环地址可在离线状态下继续使用。",
    routePath: "/connections/sources/models",
    routeButtonLabel: "前往自定义网关配置",
  },
] as const;

export interface FirstUseConnectDrawerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef | undefined;
  installedEntries: readonly InstalledMissingAccountObservation[];
  readyEntries: readonly AgentCatalogEntry[];
  checkingAgentId: string | null;
  isProbing: boolean;
  disabled: boolean;
  onInspectAndConfigure: (entry: AgentCatalogEntry) => void;
  onNavigateSourceRoute: (
    destination: "/connections/sources/auth" | "/connections/sources/models",
  ) => void;
  onRescan: () => void;
}

/**
 * Streamlined #510 / #512 slide-over connect drawer.
 * Opening, switching options, or cancelling preserves 100% of the canvas draft text.
 */
export function FirstUseConnectDrawer({
  open,
  onOpenChange,
  originRef,
  installedEntries,
  readyEntries,
  checkingAgentId,
  isProbing,
  disabled,
  onInspectAndConfigure,
  onNavigateSourceRoute,
  onRescan,
}: FirstUseConnectDrawerProps) {
  const [selectedSource, setSelectedSource] =
    useState<FirstUseConnectSourceKind>("official_account");
  const activeOption =
    CONNECT_SOURCE_OPTIONS.find((option) => option.id === selectedSource) ??
    CONNECT_SOURCE_OPTIONS[0]!;

  const configurableEntries: Array<{
    entry: AgentCatalogEntry;
    statusLabel: string;
    detail?: string;
  }> = [
    ...readyEntries.map((entry) => ({
      entry,
      statusLabel: "已有配置（只读）",
      detail: "重新配置前会先核对现有文件并询问保留或替换。",
    })),
    ...installedEntries.map((obs) => ({
      entry: obs.entry,
      statusLabel:
        obs.configStatus === "unknown"
          ? "配置待确认"
          : obs.configStatus === "official_only"
            ? "仅官方模型"
            : "已安装 · 待接通",
      detail: obs.message,
    })),
  ];

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title="接通模型或账号"
      description="你的任务草稿已在画布中完整保留；无论完成接通还是取消返回，都不会丢失任何文字。"
      presentation="drawer"
      size="comfortable"
      originRef={originRef}
      actions={
        <div className="fy-first-use-dialog-actions">
          <Button disabled={disabled || isProbing} onClick={onRescan}>
            {isProbing ? "正在复扫…" : "我已配好，立即复扫"}
          </Button>
          <Button disabled={disabled} onClick={() => onOpenChange(false)}>
            暂不接通，返回草稿
          </Button>
        </div>
      }
    >
      <div className="fy-first-use-connect-drawer">
        <div
          className="fy-first-use-source-choices"
          role="group"
          aria-label="选择模型与账号来源类型"
        >
          {CONNECT_SOURCE_OPTIONS.map((option) => {
            const active = option.id === selectedSource;
            return (
              <PressableButton
                key={option.id}
                className={
                  active
                    ? "fy-first-use-source-card fy-first-use-source-card-active"
                    : "fy-first-use-source-card"
                }
                aria-pressed={active}
                disabled={disabled}
                onClick={() => setSelectedSource(option.id)}
              >
                <strong>{option.label}</strong>
                <span>{option.summary}</span>
              </PressableButton>
            );
          })}
        </div>

        <InlineNotice tone="info">
          {activeOption.billingDisclosure}
        </InlineNotice>

        <div className="fy-first-use-drawer-route">
          <Button
            className="fy-control-button-primary"
            disabled={disabled}
            onClick={() => {
              onOpenChange(false);
              onNavigateSourceRoute(activeOption.routePath);
            }}
          >
            {activeOption.routeButtonLabel}
          </Button>
          <span className="fy-first-use-drawer-hint">
            跳转后返回本页时，画布草稿仍保留并会自动复扫。
          </span>
        </div>

        {configurableEntries.length > 0 ? (
          <div className="fy-first-use-drawer-agents">
            <h3>按已检测软件接通或切换</h3>
            <div className="fy-first-use-drawer-agent-list">
              {configurableEntries.map(({ entry, statusLabel, detail }) => (
                <article
                  key={entry.id}
                  className="fy-first-use-drawer-agent"
                  data-agent-id={entry.id}
                >
                  <BrandIconFrame
                    asset={getAgentBrand(entry.id)}
                    size="detail"
                  />
                  <div className="fy-first-use-drawer-agent-copy">
                    <div className="fy-first-use-drawer-agent-title">
                      <strong>{entry.displayName}</strong>
                      <Badge tone="neutral">{statusLabel}</Badge>
                    </div>
                    {detail ? <p>{detail}</p> : null}
                  </div>
                  <Button
                    disabled={disabled || checkingAgentId !== null}
                    onClick={() => onInspectAndConfigure(entry)}
                  >
                    {checkingAgentId === entry.id
                      ? "检查中…"
                      : `配置 ${entry.displayName}`}
                  </Button>
                </article>
              ))}
            </div>
          </div>
        ) : null}
      </div>
    </Dialog>
  );
}
