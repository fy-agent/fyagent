import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useMemo, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import {
  buildMcpSearchText,
  convergeSelection,
  errorMessage,
  sanitizeMcpConfigurationError,
  UserFacingError,
} from "../../shared/features/helpers";
import {
  MCP_IMPORT_SOURCES,
  type McpImportReport,
  type McpImportSourceId,
} from "../../shared/features/mcp";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  useAssignmentTargetInstallStates,
  useMcpServers,
} from "../../shared/features/queries";
import {
  useCompactFeatureLayout,
  useWideFeatureLayout,
} from "../../shared/features/responsive";
import {
  MCP_TARGET_IDS,
  MCP_TARGETS,
  PRODUCT_DIRECTORY,
  type McpServer,
  type McpTargetId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { AnimatePresence } from "../../shared/ui/motion";
import { useDialogState } from "../../shared/ui/useDialogState";
import { ConfirmDialog, Dialog } from "../../shared/ui/Dialog";
import {
  Badge,
  Checkbox,
  EmptyState,
  InlineNotice,
  Spinner,
  TooltipProvider,
} from "../../shared/ui/primitives";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import { BulkAssignmentDialog } from "../../shared/features/controls/BulkAssignmentDialog";
import {
  assignmentTargetLabel,
  useBulkAssignmentActions,
  useSingleMcpAssignmentAction,
} from "../../shared/features/controls/useAssignmentActions";
import {
  resolvePendingMatrixChanges,
  ResourceAssignmentMatrix,
  type ResourceMatrixApplyOutcome,
  type ResourceMatrixChange,
  type ResourceMatrixDraft,
  type ResourceMatrixFailedChange,
  type ResourceMatrixItem,
  type ResourceMatrixTarget,
} from "../../shared/features/controls/ResourceAssignmentMatrix";
import { type BulkAssignmentItem } from "../../shared/features/bulk-assignment";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { FeatureList, FeatureListItem } from "../../shared/ui/FeatureList";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { SplitPanes } from "../../shared/ui/split";
import { DETAIL_PANE_SIZING } from "../../shared/ui/split/sizing";
import { McpDiscovery } from "./Discovery";
import { InspectorDialog } from "./InspectorDialog";
import { McpEditor } from "./McpEditor";
import { sameSavedServer, saveNewServers } from "./saveChecked";
import { ServerDetail } from "./ServerDetail";
import { transportOf } from "./constants";
import "./page.css";

const INSTALLED_SPLIT_LABELS = ["调整列表与详情的宽度", "调整详情与分配的宽度"];

function mcpMatrixIdentity(server: McpServer): string {
  // Kept in memory for drift comparison; never rendered, logged or exported.
  return JSON.stringify({ ...server, apps: undefined });
}

export function McpPage({
  creationTarget,
}: { creationTarget?: McpTargetId } = {}) {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const queryClient = useQueryClient();
  const { ports, notify, installTarget, setInstallTarget } = useFeatures();
  const wideLayout = useWideFeatureLayout();
  const compactLayout = useCompactFeatureLayout();
  const query = useMcpServers();
  const servers = useMemo(() => Object.values(query.data ?? {}), [query.data]);
  const [tab, setTab] = useState<"installed" | "discovery">("installed");
  const [layoutMode, setLayoutMode] = useState<"detail" | "matrix">("detail");
  const [matrixDraft, setMatrixDraft] = useState<ResourceMatrixDraft>({});
  const [search, setSearch] = useState("");
  const [bulkOpen, setBulkOpen] = useState(false);
  const targetInstallStates = useAssignmentTargetInstallStates(
    bulkOpen || tab === "installed",
  );
  const matrixTargets = useMemo<ResourceMatrixTarget[]>(
    () =>
      MCP_TARGETS.map((target) => ({
        id: target.id,
        label: target.label,
        installed: targetInstallStates[target.id],
      })),
    [targetInstallStates],
  );
  const matrixItems = useMemo<ResourceMatrixItem[]>(
    () =>
      servers.map((server) => ({
        id: server.id,
        name: server.name,
        subtitle: [
          server.id !== server.name ? server.id : null,
          transportOf(server),
        ]
          .filter(Boolean)
          .join(" · "),
        identity: mcpMatrixIdentity(server),
        apps: server.apps,
      })),
    [servers],
  );
  const matrixPendingCount = useMemo(
    () =>
      resolvePendingMatrixChanges(matrixDraft, matrixItems, matrixTargets)
        .length,
    [matrixDraft, matrixItems, matrixTargets],
  );
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [editing, setEditing, editingKey] = useDialogState<McpServer | "new">();
  const [inspecting, setInspecting, inspectingKey] =
    useDialogState<McpServer>();
  const [deleteTarget, setDeleteTarget] = useState<McpServer | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [importSources, setImportSources] = useState<McpImportSourceId[]>([]);
  const [importReport, setImportReport] = useState<McpImportReport | null>(
    null,
  );
  const [workbuddyTrustServerIds, setWorkbuddyTrustServerIds] = useState<
    string[]
  >([]);
  const showWorkbuddyTrustNotice =
    workbuddyTrustServerIds.length > 0 &&
    (query.data === undefined ||
      workbuddyTrustServerIds.some((id) =>
        Boolean(query.data?.[id]?.apps.workbuddy),
      ));
  const [progress, setProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);
  const writeLock = useRef(false);
  const filtered = useMemo(() => {
    const value = search.trim().toLocaleLowerCase();
    return value
      ? servers.filter((server) =>
          [
            buildMcpSearchText(server),
            ...(server.sources ?? []).map(
              (id) =>
                MCP_IMPORT_SOURCES.find((source) => source.id === id)?.label ??
                id,
            ),
          ]
            .join(" ")
            .toLocaleLowerCase()
            .includes(value),
        )
      : servers;
  }, [search, servers]);
  const convergedId = convergeSelection(filtered, selectedId);
  const selected = filtered.find((server) => server.id === convergedId) ?? null;
  const refresh = useCallback(
    () => queryClient.invalidateQueries({ queryKey: featureKeys.mcp }),
    [queryClient],
  );
  const write = async (
    title: string,
    operation: () => Promise<void>,
    onSuccess?: () => void,
    notifySuccess = true,
    onFailure?: (message: string) => void,
  ) => {
    if (writeLock.current) return false;
    writeLock.current = true;
    setBusy(true);
    try {
      await operation();
      await refresh();
      if (notifySuccess) notify({ tone: "success", title });
      onSuccess?.();
      return true;
    } catch (error) {
      try {
        await refresh();
      } catch {
        /* Keep the original failure visible. */
      }
      const message = sanitizeMcpConfigurationError(error);
      onFailure?.(message);
      // The editor callback owns visible inline feedback; a duplicate toast
      // would cover its footer actions on compact windows.
      if (!onFailure)
        notify({ tone: "error", title: `${title}失败`, description: message });
      return false;
    } finally {
      setProgress(null);
      setBusy(false);
      writeLock.current = false;
    }
  };
  const noteWorkBuddyTrust = useCallback((serverIds: readonly string[]) => {
    if (serverIds.length === 0) return;
    setWorkbuddyTrustServerIds((current) => [
      ...new Set([...current, ...serverIds]),
    ]);
  }, []);
  const bulkItem = useCallback(
    (server: McpServer): BulkAssignmentItem => ({
      id: server.id,
      name: server.name,
      apps: server.apps,
      identity: mcpMatrixIdentity(server),
      sourceLabel: transportOf(server) === "stdio" ? "本地" : "远程",
    }),
    [],
  );
  const readBulkMcpItems = useCallback(
    async () => Object.values(await ports.mcp.getAll()).map(bulkItem),
    [bulkItem, ports.mcp],
  );
  const handleBulkConfirmedActive = useCallback(
    (
      confirmedIds: readonly string[],
      plan: {
        target: McpTargetId;
        enabled: boolean;
        preconfigureOnly?: boolean;
      },
    ) => {
      if (
        plan.target === "workbuddy" &&
        plan.enabled &&
        !plan.preconfigureOnly
      ) {
        noteWorkBuddyTrust(confirmedIds);
      }
    },
    [noteWorkBuddyTrust],
  );
  const bulkActions = useBulkAssignmentActions({
    kind: "MCP",
    assignTargetId: "mcp.bulk",
    ports,
    writeLockRef: writeLock,
    setBusy,
    readItems: readBulkMcpItems,
    refresh,
    onConfirmedActiveItems: handleBulkConfirmedActive,
  });
  const handleSingleWorkBuddyConfirmed = useCallback(
    (serverId: string) => noteWorkBuddyTrust([serverId]),
    [noteWorkBuddyTrust],
  );
  const singleToggle = useSingleMcpAssignmentAction({
    ports,
    writeLockRef: writeLock,
    setBusy,
    readItems: readBulkMcpItems,
    toBulkItem: bulkItem,
    refresh,
    onWorkBuddyConfirmed: handleSingleWorkBuddyConfirmed,
  });
  const toggle = (server: McpServer, app: McpTargetId, enabled: boolean) => {
    void singleToggle.toggleSingleMcp(server, app, enabled);
  };
  const selectedPendingLocks = selected
    ? singleToggle.getPendingLocksForServer(selected.id)
    : [];
  const selectedInFlightLocks = selected
    ? singleToggle.getInFlightLocksForServer(selected.id)
    : [];
  const selectedLockedTargets = selected
    ? singleToggle.getLockedTargetsForServer(selected.id)
    : [];
  const selectedFeedback = selected
    ? (singleToggle.feedbackByServer[selected.id] ?? null)
    : null;
  const selectedPreconfiguredTargets = selected
    ? MCP_TARGETS.filter(
        (target) =>
          Boolean(selected.apps[target.id]) &&
          targetInstallStates[target.id] === false,
      )
    : [];
  const applyMatrixChanges = async (
    changes: readonly ResourceMatrixChange[],
  ): Promise<ResourceMatrixApplyOutcome> => {
    if (writeLock.current) {
      throw new UserFacingError("另一项操作仍在执行，请稍后重试。");
    }
    writeLock.current = true;
    setBusy(true);
    let applied = 0;
    const workbuddyEnabledIds: string[] = [];
    const failed: ResourceMatrixFailedChange[] = [];
    try {
      let latest = await ports.mcp.getAll();
      const pendingOps: Array<{
        change: ResourceMatrixChange;
        target: McpTargetId;
        currentIdentity: string;
        parsedIdentity: Record<string, unknown> | undefined;
      }> = [];

      for (const change of changes) {
        const target = MCP_TARGET_IDS.find((id) => id === change.targetId);
        if (!target) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "目标软件不受支持",
          });
          continue;
        }
        const current = latest[change.itemId];
        if (!current) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "资源已不存在，未应用更改",
            drifted: true,
          });
          continue;
        }
        const currentIdentity = mcpMatrixIdentity(current);
        if (
          change.identity !== undefined &&
          currentIdentity !== change.identity
        ) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "资源配置已变化，未应用更改，请核对后重新选择",
            drifted: true,
          });
          continue;
        }
        if (Boolean(current.apps[target]) === change.enabled) {
          applied += 1;
          continue;
        }
        let parsedIdentity: Record<string, unknown> | undefined;
        try {
          const parsed = JSON.parse(currentIdentity);
          if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
            parsedIdentity = parsed as Record<string, unknown>;
          }
        } catch {
          parsedIdentity = undefined;
        }
        pendingOps.push({ change, target, currentIdentity, parsedIdentity });
      }

      if (pendingOps.length > 0) {
        let writeErrorMessage: string | null = null;
        let snapshotId: string | null = null;
        try {
          const response = await ports.changeSnapshots.batchToggleMcpApp({
            operations: pendingOps.map(
              ({ change, target, parsedIdentity }) => ({
                id: change.itemId,
                target,
                enabled: change.enabled,
                ...(parsedIdentity ? { expectedIdentity: parsedIdentity } : {}),
              }),
            ),
          });
          snapshotId = response.snapshotId ?? null;
        } catch (error) {
          writeErrorMessage = sanitizeMcpConfigurationError(error);
        }

        let readbackOk = false;
        try {
          latest = await ports.mcp.getAll();
          readbackOk = true;
        } catch {
          try {
            latest = await ports.mcp.getAll();
            readbackOk = true;
          } catch {
            readbackOk = false;
          }
        }

        const confirmedApps = new Set<McpTargetId>();
        let batchConfirmed = 0;

        for (const { change, target, currentIdentity } of pendingOps) {
          const observed = readbackOk ? latest[change.itemId] : undefined;
          const identityValid =
            observed !== undefined &&
            mcpMatrixIdentity(observed) === currentIdentity;

          if (
            writeErrorMessage === null &&
            readbackOk &&
            observed &&
            identityValid &&
            Boolean(observed.apps[target]) === change.enabled
          ) {
            applied += 1;
            batchConfirmed += 1;
            confirmedApps.add(target);
            if (target === "workbuddy" && change.enabled) {
              workbuddyEnabledIds.push(change.itemId);
            }
          } else {
            const driftedAfterWrite =
              writeErrorMessage === null &&
              readbackOk &&
              observed !== undefined &&
              !identityValid;
            failed.push({
              itemId: change.itemId,
              itemName: change.itemName,
              targetId: change.targetId,
              targetLabel: change.targetLabel,
              reason:
                writeErrorMessage !== null
                  ? writeErrorMessage || "写入失败，请刷新状态后重试"
                  : !readbackOk
                    ? "写入后读取最新状态失败，请刷新确认"
                    : driftedAfterWrite
                      ? "写入后资源配置发生变化，请刷新核对"
                      : "分配状态未生效，请刷新后重试",
              ...(driftedAfterWrite ? { drifted: true } : {}),
            });
          }
        }

        if (isChangeSnapshotId(snapshotId) && batchConfirmed > 0) {
          notifyUndoableChange({
            snapshotId,
            summary: `批量更新 ${batchConfirmed} 项 MCP 分配`,
            apps: [...confirmedApps],
          });
        }
      }
      return { applied, failed };
    } finally {
      try {
        await refresh();
      } catch {
        /* Release lock even if refresh fails. */
      } finally {
        setBusy(false);
        writeLock.current = false;
        if (workbuddyEnabledIds.length > 0) {
          noteWorkBuddyTrust(workbuddyEnabledIds);
        }
      }
    }
  };
  const importExisting = () => {
    const sources = [...importSources];
    setImportOpen(false);
    return write(
      "MCP 导入",
      async () => {
        const report = await ports.mcp.importFromApps(sources);
        setImportReport(report);
        const failures = report.sources.filter(
          (source) => source.failureCode !== null,
        ).length;
        notify({
          tone: failures || report.projectionFailed ? "error" : "info",
          title: failures
            ? report.projectionFailed
              ? `MCP 导入完成，${failures} 个来源失败，${report.projectionFailed} 项工具配置写入失败`
              : `MCP 导入完成，${failures} 个来源失败`
            : report.projectionFailed
              ? "MCP 导入完成，部分工具配置写入失败"
              : "MCP 导入结果已更新",
        });
      },
      undefined,
      false,
    );
  };
  return (
    <div
      className="fy-feature-page fy-split-page fy-mcp-page"
      data-testid="mcp-page"
      data-compact-layout={compactLayout ? "true" : "false"}
      aria-label="MCP"
    >
      <header className="fy-feature-header">
        <h1 className="fy-mcp-page-title">MCP 管理</h1>
        <FeatureTabs
          id="mcp-view-tabs"
          label="MCP 视图"
          value={tab}
          onChange={setTab}
          options={[
            { id: "installed", label: "已安装" },
            { id: "discovery", label: "发现" },
          ]}
        />
        <div className="fy-feature-actions">
          <Button
            disabled={busy || !servers.length}
            dialogOriginRef={dialogOriginRef}
            onClick={() => setBulkOpen(true)}
          >
            批量分配
          </Button>
          <Button
            disabled={busy}
            dialogOriginRef={dialogOriginRef}
            onClick={() => {
              setImportSources([]);
              setImportOpen(true);
            }}
          >
            导入现有
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy}
            onClick={() => setEditing("new")}
            dialogOriginRef={dialogOriginRef}
          >
            添加 MCP
          </Button>
        </div>
      </header>
      {showWorkbuddyTrustNotice && (
        <div
          className="fy-mcp-trust-banner"
          role="status"
          aria-label="WorkBuddy 信任提示"
        >
          <InlineNotice tone="info">
            <div className="fy-mcp-trust-banner-row">
              <span>
                已在 WorkBuddy 中配置 MCP，请到「连接器 → 自定义连接器」中信任该
                MCP 后使用。
              </span>
              <Button
                className="fy-control-button-ghost fy-mcp-trust-dismiss"
                type="button"
                onClick={() => setWorkbuddyTrustServerIds([])}
              >
                知道了
              </Button>
            </div>
          </InlineNotice>
        </div>
      )}
      {importReport && (
        <section
          className="fy-mcp-import-results"
          aria-label="MCP 导入结果"
          aria-live="polite"
          tabIndex={0}
        >
          {importReport.sources.map((source) => (
            <p key={source.source}>
              <strong>
                {
                  MCP_IMPORT_SOURCES.find((item) => item.id === source.source)
                    ?.label
                }
              </strong>
              ：
              {source.failureCode
                ? "来源读取或配置冲突校验失败，本来源未写入；检查配置后重新导入。"
                : `新增 ${source.added} · 分配状态变化 ${source.assignmentChanged} · 未变化 ${source.unchanged} · 来源停用，未收录 ${source.disabledSkipped}`}
            </p>
          ))}
          {importReport.projectionFailed > 0 && (
            <>
              <p>
                <strong>
                  工具配置写入失败 {importReport.projectionFailed} 项
                </strong>
                ，已收录的数据仍保留；请检查工具配置后重试。
              </p>
              {importReport.projectionFailures.map((failure, index) => (
                <p key={`${failure.target}-${index}`}>
                  <strong>
                    {
                      MCP_IMPORT_SOURCES.find(
                        (item) => item.id === failure.target,
                      )?.label
                    }
                  </strong>
                  ：
                  {
                    {
                      invalid_config: "配置格式或服务定义无效",
                      io_failed: "配置文件读写失败",
                      projection_failed: "工具配置同步失败",
                    }[failure.reason]
                  }
                </p>
              ))}
            </>
          )}
        </section>
      )}
      {progress && (
        <>
          <div className="fy-feature-progress">
            <span
              style={{
                width: `${progress.total ? (progress.done / progress.total) * 100 : 0}%`,
              }}
            />
          </div>
          <p className="fy-feature-description">
            正在处理 {progress.done}/{progress.total}
          </p>
        </>
      )}
      {query.error && query.data !== undefined && (
        <InlineNotice tone="error">
          刷新失败，正在显示上一次成功数据：{errorMessage(query.error)}
        </InlineNotice>
      )}
      <AnimatePresence>
        {bulkOpen && (
          <BulkAssignmentDialog
            key="mcp-bulk"
            kind="MCP"
            originRef={dialogOriginRef}
            busy={busy}
            items={servers.map(bulkItem)}
            targetInstallStates={targetInstallStates}
            onClose={() => setBulkOpen(false)}
            onExecute={bulkActions.onExecute}
            onVerifyPending={bulkActions.onVerifyPending}
            onRefresh={bulkActions.onRefresh}
          />
        )}
      </AnimatePresence>
      <FeatureTabPanel
        tabsId="mcp-view-tabs"
        value="discovery"
        layout="workspace"
        active={tab === "discovery"}
        unmountOnExit
      >
        {query.isLoading ? (
          <EmptyState title="正在加载 MCP">
            <Spinner />
          </EmptyState>
        ) : (
          <div className="fy-feature-workspace">
            <McpDiscovery
              servers={servers}
              busy={busy}
              defaultTarget={installTarget}
              onPickTarget={setInstallTarget}
              onInstall={async (server) => {
                let resolvedTitle = "MCP 已保存";
                let resolvedDescription: string | undefined;
                let workbuddyEnabled = false;
                return write(
                  "MCP 安装",
                  async () => {
                    const current = (await ports.mcp.getAll())[server.id];
                    const initial = servers.find(
                      (item) => item.id === server.id,
                    );
                    if (initial) {
                      if (!sameSavedServer(initial, current))
                        throw new Error("配置已改变，请重新确认");
                      await ports.mcp.upsert(server);
                    } else {
                      if (current)
                        throw new Error("已有同名服务，请核对后再添加");
                      await ports.mcp.create(server);
                    }
                    const observed = (await ports.mcp.getAll())[server.id];
                    if (!sameSavedServer(server, observed))
                      throw new Error("无法核对添加结果，请检查管理列表");
                    setSelectedId(server.id);
                    const activeApps = observed.apps;
                    const enabledTargets = MCP_TARGETS.filter(
                      (target) => activeApps[target.id],
                    );
                    workbuddyEnabled = Boolean(activeApps.workbuddy);

                    const readinessResults = await Promise.allSettled(
                      enabledTargets.map(async (target) => {
                        const entry = PRODUCT_DIRECTORY.find(
                          (item) => item.assignmentId === target.id,
                        );
                        if (!entry) return { target, skippedMissingDir: true };
                        const readiness = await ports.agentInstallReadiness.get(
                          entry.agentId,
                        );
                        const skippedMissingDir =
                          readiness.installState !== "installed";
                        return { target, skippedMissingDir };
                      }),
                    );

                    const confirmedLabels: string[] = [];
                    const skippedLabels: string[] = [];
                    readinessResults.forEach((result, index) => {
                      const target = enabledTargets[index];
                      if (
                        result.status !== "fulfilled" ||
                        result.value.skippedMissingDir
                      ) {
                        skippedLabels.push(target.label);
                      } else {
                        confirmedLabels.push(target.label);
                      }
                    });

                    if (skippedLabels.length > 0) {
                      resolvedTitle =
                        confirmedLabels.length > 0
                          ? `MCP 已保存到 ${confirmedLabels.join("、")}`
                          : "MCP 已保存到管理库";
                      resolvedDescription = `${skippedLabels.join("、")} 未确认本地安装或外部配置，已保留分配记录，请在对应软件中核对。`;
                    } else if (confirmedLabels.length > 1) {
                      resolvedTitle = `MCP 已保存并分配到 ${confirmedLabels.join("、")}`;
                    } else if (confirmedLabels.length === 1) {
                      resolvedTitle = "MCP 已安装";
                    } else {
                      resolvedTitle = "MCP 已保存到管理库";
                    }
                  },
                  () => {
                    notify({
                      tone: "success",
                      title: resolvedTitle,
                      ...(resolvedDescription
                        ? { description: resolvedDescription }
                        : {}),
                    });
                    if (workbuddyEnabled) noteWorkBuddyTrust([server.id]);
                  },
                  false,
                );
              }}
              onViewInstalled={(id) => {
                setSelectedId(id);
                setLayoutMode("detail");
                setTab("installed");
              }}
            />
          </div>
        )}
      </FeatureTabPanel>
      <FeatureTabPanel
        tabsId="mcp-view-tabs"
        value="installed"
        layout="workspace"
        active={tab === "installed"}
        unmountOnExit
      >
        {query.isLoading ? (
          <EmptyState title="正在加载 MCP">
            <Spinner />
          </EmptyState>
        ) : query.error && query.data === undefined ? (
          <EmptyState
            title="无法加载 MCP"
            description={errorMessage(query.error)}
            actions={<Button onClick={() => void query.refetch()}>重试</Button>}
          />
        ) : servers.length === 0 ? (
          <EmptyState
            title="还没有 MCP 服务"
            description="添加新的 MCP，从现有 Agent 配置导入，或到发现页浏览精选"
            actions={
              <Button onClick={() => setTab("discovery")}>浏览发现</Button>
            }
          />
        ) : (
          <div className="fy-feature-workspace">
            <div className="fy-feature-toolbar fy-installed-toolbar">
              {layoutMode === "detail" ? (
                <FeatureSearch
                  ariaLabel="搜索 MCP"
                  placeholder="搜索名称、命令、标签或来源"
                  value={search}
                  onValueChange={setSearch}
                />
              ) : null}
              <div
                className="fy-view-mode-switch"
                role="group"
                aria-label="MCP 已安装视图切换"
              >
                <Button
                  className={classNames(
                    "fy-view-mode-button",
                    layoutMode === "detail" && "fy-view-mode-button-active",
                  )}
                  aria-pressed={layoutMode === "detail"}
                  onClick={() => setLayoutMode("detail")}
                >
                  列表详情
                </Button>
                <Button
                  className={classNames(
                    "fy-view-mode-button",
                    layoutMode === "matrix" && "fy-view-mode-button-active",
                  )}
                  aria-pressed={layoutMode === "matrix"}
                  onClick={() => setLayoutMode("matrix")}
                >
                  分配矩阵
                </Button>
              </div>
            </div>
            {layoutMode === "detail" && matrixPendingCount > 0 ? (
              <InlineNotice tone="info">
                分配矩阵中保留了 {matrixPendingCount}{" "}
                项未提交草稿，切回「分配矩阵」可继续核对或应用。
              </InlineNotice>
            ) : null}
            {layoutMode === "detail" &&
            selected &&
            (selectedPendingLocks.length > 0 ||
              selectedInFlightLocks.length > 0) ? (
              <InlineNotice tone="warning">
                <div className="fy-mcp-trust-banner-row">
                  <span>
                    {selectedPendingLocks.length > 0
                      ? `${selected.name}（${selectedPendingLocks.map((lock) => assignmentTargetLabel(lock.target)).join("、")}）：${
                          selectedPendingLocks.some(
                            (lock) =>
                              lock.reason === "submitted_readback_failed",
                          )
                            ? "已提交，待核对（已收到提交记录但读回状态失败）"
                            : "结果待核对（未收到最终状态返回）"
                        }，已锁定禁止重复写入，请先执行只读核对。`
                      : `${selected.name} 仍有操作正在后台执行，已锁定禁止重复提交。`}
                  </span>
                  {selectedPendingLocks.length > 0 ? (
                    <Button
                      type="button"
                      disabled={busy || singleToggle.verifyingPending}
                      onClick={() =>
                        void singleToggle.verifyPendingForServer(
                          selected.id,
                          servers.map(bulkItem),
                        )
                      }
                    >
                      {singleToggle.verifyingPending ? "核对中…" : "刷新核对"}
                    </Button>
                  ) : null}
                </div>
              </InlineNotice>
            ) : null}
            {layoutMode === "detail" && selectedFeedback ? (
              <InlineNotice tone={selectedFeedback.tone}>
                {selectedFeedback.badge ? (
                  <div className="fy-feature-card-meta">
                    <Badge tone="neutral">{selectedFeedback.badge}</Badge>
                    <span>{selectedFeedback.text}</span>
                  </div>
                ) : (
                  selectedFeedback.text
                )}
              </InlineNotice>
            ) : null}
            {layoutMode === "detail" &&
            selected &&
            selectedPreconfiguredTargets.length > 0 &&
            selectedFeedback?.badge !== "已保存预配置（未安装）" ? (
              <InlineNotice tone="info">
                <div className="fy-feature-card-meta">
                  <Badge tone="neutral">已保存预配置（未安装）</Badge>
                  <span>
                    {selectedPreconfiguredTargets
                      .map((target) => target.label)
                      .join("、")}
                    ：仅写入管理库，未创建外部软件目录，待软件安装后生效。
                  </span>
                </div>
              </InlineNotice>
            ) : null}
            {layoutMode === "matrix" ? (
              <TooltipProvider delayDuration={250} skipDelayDuration={100}>
                <ResourceAssignmentMatrix
                  kind="MCP"
                  items={matrixItems}
                  targets={matrixTargets}
                  busy={busy}
                  draft={matrixDraft}
                  onDraftChange={setMatrixDraft}
                  onSelectItem={(itemId) => {
                    setSearch("");
                    setSelectedId(itemId);
                    setLayoutMode("detail");
                  }}
                  onApplyChanges={applyMatrixChanges}
                />
              </TooltipProvider>
            ) : filtered.length === 0 ? (
              <EmptyState
                title="没有匹配的 MCP"
                description="请尝试名称、命令、标签或来源。"
              />
            ) : (
              <SplitPanes
                {...DETAIL_PANE_SIZING}
                separatorLabels={INSTALLED_SPLIT_LABELS}
                forceStacked={compactLayout}
              >
                <section
                  className="fy-feature-panel fy-feature-list-panel"
                  aria-label="MCP 列表"
                >
                  <h2>已安装 · {servers.length}</h2>
                  <FeatureList id="mcp-server-list">
                    {filtered.map((server) => (
                      <FeatureListItem
                        key={server.id}
                        selected={server.id === selected?.id}
                        title={server.name}
                        onSelect={() => setSelectedId(server.id)}
                      >
                        <span>
                          {[
                            server.description || server.tags?.join(" · "),
                            transportOf(server),
                            `${MCP_IMPORT_SOURCES.filter((source) => server.apps[source.id]).length} 个分配`,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </span>
                      </FeatureListItem>
                    ))}
                  </FeatureList>
                </section>
                {selected && (
                  <ServerDetail
                    key={selected.id}
                    originRef={dialogOriginRef}
                    server={selected}
                    disabledTargets={selectedLockedTargets}
                    busy={busy}
                    onToggle={(app, enabled) => toggle(selected, app, enabled)}
                    onEdit={() => setEditing(selected)}
                    onInspect={() => setInspecting(selected)}
                    onDelete={() => {
                      setDeleteError(null);
                      setDeleteTarget(selected);
                    }}
                    showAssignment={!wideLayout}
                  />
                )}
                {selected && wideLayout && (
                  <section className="fy-feature-panel fy-feature-assign-scroll">
                    <AssignmentPanel
                      dialogOriginRef={dialogOriginRef}
                      apps={selected.apps}
                      disabled={busy}
                      disabledTargets={selectedLockedTargets}
                      labelSuffix="MCP 分配"
                      onToggle={(app, enabled) =>
                        toggle(selected, app, enabled)
                      }
                      targets={MCP_TARGETS}
                    />
                    <hr />
                  </section>
                )}
              </SplitPanes>
            )}
          </div>
        )}
      </FeatureTabPanel>
      {inspecting && (
        <InspectorDialog
          key={inspectingKey}
          server={inspecting}
          originRef={dialogOriginRef}
          onClose={() => setInspecting(null)}
        />
      )}
      <Dialog
        open={importOpen}
        originRef={dialogOriginRef}
        onOpenChange={setImportOpen}
        title="选择 MCP 导入来源"
        description="从所选来源读取 MCP 配置并收录到 FyAgent。"
        actions={
          <>
            <Button onClick={() => setImportOpen(false)}>取消</Button>
            <Button
              className="fy-control-button-primary"
              disabled={busy || importSources.length === 0}
              onClick={() => void importExisting()}
            >
              开始导入
            </Button>
          </>
        }
      >
        <div className="fy-mcp-import-source-list">
          {MCP_IMPORT_SOURCES.map((source) => (
            <label className="fy-mcp-import-source" key={source.id}>
              <Checkbox
                label={source.label}
                checked={importSources.includes(source.id)}
                onCheckedChange={(checked) => {
                  setImportSources((current) =>
                    checked
                      ? [...current, source.id]
                      : current.filter((id) => id !== source.id),
                  );
                }}
              />
              <span>{source.label}</span>
            </label>
          ))}
        </div>
      </Dialog>
      <AnimatePresence>
        {editing !== null && (
          <McpEditor
            key={editingKey}
            originRef={dialogOriginRef}
            initial={editing === "new" ? null : editing}
            creationTarget={creationTarget}
            existingIds={new Set(servers.map((server) => server.id))}
            existingNames={new Set(servers.map((server) => server.name))}
            onSaveMany={async (batch) => {
              const confirmedIds: string[] = [];
              const ok = await write(
                "MCP 已添加",
                () => saveNewServers(ports.mcp, batch, confirmedIds),
                () =>
                  noteWorkBuddyTrust(
                    batch
                      .filter((server) => server.apps.workbuddy)
                      .map((server) => server.id),
                  ),
                true,
                () => {
                  /* The editor preserves unconfirmed entries and owns inline feedback. */
                },
              );
              return { confirmedIds, failed: !ok };
            }}
            busy={busy}
            onClose={() => setEditing(null)}
            onSave={async (server) => {
              const wasAssigned =
                editing !== "new" && Boolean(editing.apps.workbuddy);
              let failure =
                "MCP 操作未确认完成，请核对管理列表和目标配置后再继续。";
              const saved = await write(
                editing === "new" ? "MCP 已添加" : "MCP 已更新",
                async () => {
                  if (
                    editing === "new" ||
                    !sameSavedServer(
                      editing,
                      (await ports.mcp.getAll())[editing.id],
                    )
                  )
                    throw new Error("配置已改变，请重新确认");
                  await ports.mcp.upsert(server);
                  if (
                    !sameSavedServer(
                      server,
                      (await ports.mcp.getAll())[server.id],
                    )
                  )
                    throw new Error("无法核对保存结果，请检查管理列表");
                },
                () => {
                  if (server.apps.workbuddy && !wasAssigned)
                    noteWorkBuddyTrust([server.id]);
                },
                true,
                (message) => {
                  failure = message;
                },
              );
              return saved
                ? null
                : `${failure}。管理库或部分目标可能已更改；草稿已保留，请先核对管理列表和目标配置，再决定是否重试。`;
            }}
          />
        )}
      </AnimatePresence>
      <Dialog
        open={singleToggle.preconfigurePrompt !== null}
        originRef={dialogOriginRef}
        onOpenChange={(open) => {
          if (!open && !busy) singleToggle.cancelPreconfigurePrompt();
        }}
        title="为未安装软件预配置 MCP"
        description="该软件尚未安装，提交前不会保存任何更改；确认后仅保存预配置到管理库，不创建外部软件目录，待软件安装后生效。"
        actions={
          <>
            <Button
              disabled={busy}
              onClick={singleToggle.cancelPreconfigurePrompt}
            >
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={busy || !singleToggle.preconfigureConsent}
              onClick={() => void singleToggle.confirmPreconfigurePrompt()}
            >
              确认保存预配置
            </Button>
          </>
        }
      >
        {singleToggle.preconfigurePrompt ? (
          <div style={{ display: "grid", gap: "var(--fy-space-sm)" }}>
            <div className="fy-feature-card-meta">
              <Badge tone="neutral">未安装（仅预配置）</Badge>
              <span>
                {singleToggle.preconfigurePrompt.server.name} ·{" "}
                {assignmentTargetLabel(singleToggle.preconfigurePrompt.app)}（
                {singleToggle.preconfigurePrompt.enabled ? "启用" : "停用"}）
              </span>
            </div>
            <label
              className="fy-feature-check"
              style={{ cursor: busy ? "not-allowed" : "pointer" }}
            >
              <Checkbox
                label="仅保存预配置"
                checked={singleToggle.preconfigureConsent}
                disabled={busy}
                onCheckedChange={singleToggle.setPreconfigureConsent}
              />
              <span>仅保存预配置（确认不创建外部目录，待安装后生效）</span>
            </label>
          </div>
        ) : null}
      </Dialog>
      <ConfirmDialog
        originRef={dialogOriginRef}
        open={deleteTarget !== null}
        title={`删除 ${deleteTarget?.name ?? "MCP"}`}
        description={deleteError ?? "将从管理列表及已启用的应用中删除。"}
        pending={busy}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={async () => {
          const target = deleteTarget;
          if (!target) return;
          const removed = await write("MCP 已删除", async () => {
            await ports.mcp.delete(target.id);
          });
          if (removed) setDeleteTarget(null);
          else
            setDeleteError(
              "删除未确认完成，部分目标可能已更改。请先核对管理列表和目标配置，再决定是否重试或取消。",
            );
        }}
      />
    </div>
  );
}
