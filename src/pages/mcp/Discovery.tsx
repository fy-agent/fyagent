import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";

import {
  MCP_CATALOG,
  MCP_CATALOG_FILTERS,
  MCP_MATURITY_LABEL,
  MCP_PRIVILEGE_LABEL,
  MCP_PROVENANCE_LABEL,
  catalogRequiresConfig,
  catalogSearchText,
  catalogTransportLabel,
  matchesCatalogRecipe,
  type McpCatalogFilterId,
  type McpCatalogItem,
  type McpInstallValues,
} from "./catalog";
import { useFeatures } from "../../shared/features/provider";
import { requirementLabel, writeScope, type RuntimeCheck } from "./mcpImpact";
import { InstallDialog } from "./InstallDialog";
import { currentMcpLaunchPlatform } from "../../shared/features/mcpLaunch";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { Button } from "../../shared/ui/Button";
import { ConfirmDialog } from "../../shared/ui/Dialog";
import {
  captureDialogOrigin,
  type DialogOriginRef,
} from "../../shared/ui/dialogOrigin";
import { useDialogState } from "../../shared/ui/useDialogState";
import { AnimatePresence } from "../../shared/ui/motion";
import { Badge, EmptyState } from "../../shared/ui/primitives";
import type { McpServer, McpTargetId } from "../../shared/features/types";

export function McpDiscovery({
  servers,
  busy,
  defaultTarget,
  onInstall,
  onPickTarget,
  onViewInstalled,
}: {
  servers: readonly McpServer[];
  busy: boolean;
  defaultTarget: McpTargetId;
  onInstall: (
    server: McpServer,
    originRef: DialogOriginRef,
  ) => Promise<boolean>;
  onPickTarget: (target: McpTargetId) => void;
  onViewInstalled: (id: string) => void;
}) {
  const { ports } = useFeatures();
  const [runtime, setRuntime] = useState<RuntimeCheck>();
  const request = useRef<symbol | null>(null);
  useEffect(() => {
    let active = true;
    async function check() {
      try {
        const result = await ports.mcp.probeRuntimes();
        if (active)
          setRuntime(
            typeof result?.node === "boolean" &&
              typeof result?.npx === "boolean"
              ? result
              : null,
          );
      } catch {
        if (active) setRuntime(null);
      }
    }
    void check();
    return () => {
      active = false;
    };
  }, [ports.mcp]);
  const [installedId, setInstalledId] = useState<string | null>(null);
  useEffect(
    () => () => {
      request.current = null;
    },
    [],
  );
  const [installError, setInstallError] = useState("");
  const originRef = useRef<HTMLElement | null>(null);
  const catalogReturnRef = useRef<HTMLElement | null>(null);
  const platform = currentMcpLaunchPlatform();
  const [search, setSearch] = useState("");
  const [category, setCategory] = useState<McpCatalogFilterId>("all");
  const [dialogItem, setDialogItem, dialogSession] =
    useDialogState<McpCatalogItem>();
  const [overwrite, setOverwrite] = useState(false);
  const [confirmItem, setConfirmItem] = useState<McpCatalogItem | null>(null);
  const [installingId, setInstallingId] = useState<string | null>(null);
  const installedById = useMemo(
    () => new Map(servers.map((server) => [server.id, server])),
    [servers],
  );

  // Retire the transient success shortcut once the library owns the row.
  if (installedId && installedById.has(installedId)) setInstalledId(null);

  const items = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    return MCP_CATALOG.filter((item) => {
      if (category === "fde" && !item.categories.includes("fde")) return false;
      if (category === "ready" && catalogRequiresConfig(item)) return false;
      if (category === "configure" && !catalogRequiresConfig(item)) {
        return false;
      }
      if (!query) return true;
      return catalogSearchText(item).includes(query);
    });
  }, [category, search]);

  const closeDialog = () => {
    request.current = null;
    setInstallingId(null);
    setInstallError("");
    setDialogItem(null);
    setOverwrite(false);
  };

  const installBuilt = async (server: McpServer, target: McpTargetId) => {
    if (request.current || busy) return;
    const token = Symbol();
    request.current = token;
    setInstallingId(server.id);
    setInstallError("");
    try {
      onPickTarget(target);
      const installed = await onInstall(server, originRef);
      if (request.current === token && installed) {
        setInstalledId(server.id);
        closeDialog();
      }
    } catch {
      // A failed or interrupted write can still have updated one target.
    } finally {
      if (request.current === token) {
        request.current = null;
        setInstallingId(null);
        setInstallError("未能确认添加结果，请核对管理列表和目标配置后再重试。");
      }
    }
  };

  const installWithValues = (
    item: McpCatalogItem,
    values: McpInstallValues,
    apps: readonly McpTargetId[],
    replaceExisting: boolean,
    event: MouseEvent<HTMLButtonElement>,
  ) => {
    if (!item.installable) {
      throw new Error(item.disabledReason ?? "暂未开放安装");
    }
    const existing = installedById.get(item.id);
    if (existing && !replaceExisting) {
      throw new Error("该 MCP 已存在");
    }
    const primaryTarget = apps[0];
    if (!primaryTarget) {
      throw new Error("请选择至少一个 Agent");
    }
    if (apps.includes("workbuddy"))
      captureDialogOrigin(
        originRef,
        event.currentTarget,
        catalogReturnRef.current,
      );
    void installBuilt(item.build(values, apps, platform), primaryTarget);
  };

  const startInstall = (item: McpCatalogItem, replaceExisting: boolean) => {
    if (!item.installable) return;
    const existing = installedById.get(item.id);
    if (existing && !replaceExisting) return;
    setInstalledId(null);
    setOverwrite(replaceExisting);
    setDialogItem(item);
  };

  return (
    <div className="fy-feature-discovery-scroll">
      <div className="fy-feature-toolbar">
        <FeatureSearch
          ariaLabel="搜索精选 MCP"
          placeholder="搜索名称、描述、标签或厂商"
          value={search}
          onValueChange={setSearch}
        />
        <select
          className="fy-control-select"
          aria-label="分类筛选"
          value={category}
          onChange={(event) =>
            setCategory(event.target.value as McpCatalogFilterId)
          }
        >
          {MCP_CATALOG_FILTERS.map((entry) => (
            <option key={entry.id} value={entry.id}>
              {entry.label}
            </option>
          ))}
        </select>
      </div>
      {items.length === 0 ? (
        <EmptyState
          title="没有匹配的精选 MCP"
          description="试试其他关键词或分类。"
        />
      ) : (
        <div
          className={items.length === 1 ? undefined : "fy-feature-grid"}
          aria-label="精选 MCP"
        >
          {items.map((item) => {
            const existing = installedById.get(item.id);
            const sameRecipe =
              item.installable && existing
                ? matchesCatalogRecipe(item, existing, platform)
                : false;
            const pending = busy || installingId === item.id;
            const maturityLabel = MCP_MATURITY_LABEL[item.maturity];
            return (
              <article key={item.id} className="fy-feature-card">
                <header className="fy-mcp-card-meta">
                  <h3>{item.name}</h3>
                  <Badge>{MCP_PROVENANCE_LABEL[item.provenance]}</Badge>
                  <Badge>{catalogTransportLabel(item)}</Badge>
                  {item.privilege && (
                    <Badge
                      tone={item.privilege === "read" ? "neutral" : "warning"}
                    >
                      {writeScope(item) ?? MCP_PRIVILEGE_LABEL[item.privilege]}
                    </Badge>
                  )}
                  {maturityLabel && (
                    <Badge tone="warning">{maturityLabel}</Badge>
                  )}
                </header>
                <p>{item.description}</p>
                <p className="fy-mcp-card-note">
                  {requirementLabel(item, runtime)} · 认证：{item.authLabel}
                </p>
                {item.risk && <p className="fy-mcp-card-note">{item.risk}</p>}
                {item.disabledReason && (
                  <p className="fy-mcp-card-note">{item.disabledReason}</p>
                )}
                <footer>
                  {!existing && installedId === item.id ? (
                    <Button onClick={() => onViewInstalled(item.id)}>
                      查看已添加项
                    </Button>
                  ) : !item.installable ? (
                    <>
                      <Button disabled>暂未开放安装</Button>
                      {existing && (
                        <Button onClick={() => onViewInstalled(item.id)}>
                          查看
                        </Button>
                      )}
                    </>
                  ) : existing && sameRecipe ? (
                    <>
                      <Button disabled>已安装</Button>
                      <Button onClick={() => onViewInstalled(item.id)}>
                        查看已添加项
                      </Button>
                    </>
                  ) : existing ? (
                    <>
                      <Button disabled>已存在</Button>
                      <Button onClick={() => onViewInstalled(item.id)}>
                        查看已添加项
                      </Button>
                      <Button
                        className="fy-control-button-primary"
                        disabled={pending}
                        onClick={(event) => {
                          catalogReturnRef.current = event.currentTarget;
                          setConfirmItem(item);
                        }}
                        dialogOriginRef={originRef}
                      >
                        重新配置
                      </Button>
                    </>
                  ) : (
                    <Button
                      className="fy-control-button-primary"
                      disabled={pending}
                      onClick={(event) => {
                        catalogReturnRef.current = event.currentTarget;
                        startInstall(item, false);
                      }}
                      dialogOriginRef={originRef}
                    >
                      {pending
                        ? "安装中…"
                        : item.fields.length > 0
                          ? "配置并安装"
                          : "安装"}
                    </Button>
                  )}
                  {item.docs && (
                    <ExternalLinkButton url={item.docs}>
                      文档
                    </ExternalLinkButton>
                  )}
                  {!item.docs && item.homepage && (
                    <ExternalLinkButton url={item.homepage}>
                      主页
                    </ExternalLinkButton>
                  )}
                </footer>
              </article>
            );
          })}
        </div>
      )}
      <AnimatePresence>
        {dialogItem && (
          <InstallDialog
            key={dialogSession}
            originRef={originRef}
            item={dialogItem}
            runtime={runtime}
            installError={installError}
            busy={busy || installingId === dialogItem.id}
            overwrite={overwrite}
            existingServer={installedById.get(dialogItem.id)}
            defaultTarget={defaultTarget}
            onClose={closeDialog}
            onInstall={(values, apps, event) =>
              installWithValues(dialogItem, values, apps, overwrite, event)
            }
          />
        )}
      </AnimatePresence>
      <ConfirmDialog
        originRef={originRef}
        open={confirmItem !== null}
        title={`重新配置 ${confirmItem?.name ?? "MCP"}`}
        description="将用精选配方替换现有配置，可在下一步调整目标软件。"
        pending={busy}
        onCancel={() => setConfirmItem(null)}
        onConfirm={(event) => {
          // The confirmation button, not the earlier catalog action, opens
          // the next dialog. Its outgoing owner is transient; return to catalog.
          captureDialogOrigin(
            originRef,
            event.currentTarget,
            originRef.current,
          );
          const item = confirmItem;
          setConfirmItem(null);
          if (item) startInstall(item, true);
        }}
      />
    </div>
  );
}
