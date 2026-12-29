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
import { currentMcpLaunchPlatform } from "../../shared/features/mcpLaunch";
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
  MCP_AUDIT_TARGET_IDS,
  MCP_EXTENDED_TARGETS,
  type McpAuditTargetId,
} from "../../shared/features/directory";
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
  Checkbox,
  EmptyState,
  InlineNotice,
  Spinner,
  TooltipProvider,
} from "../../shared/ui/primitives";
import {
  AssignmentTargets,
  PreconfigureDialog,
  AssignmentFeedback,
} from "../../shared/features/controls/AssignmentTargets";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import {
  settleMatrix,
  verifyMatrixValue,
} from "../../shared/features/controls/matrixVerification";
import {
  mcpMatrixIdentity,
  mcpAssignmentItem as bulkItem,
} from "../../shared/features/assignment-items";
import { useAssignmentRecovery } from "../../shared/features/controls/useAssignmentRecovery";
import { BulkAssignmentDialog } from "../../shared/features/controls/BulkAssignmentDialog";
import {
  rejectUninstalledMatrixTargets,
  resolveFreshTargetInstallState,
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
import {
  createBulkAssignmentOperationId,
  createBulkAssignmentPendingLock,
  upsertBulkAssignmentPendingLocks,
  releaseBulkAssignmentPendingLocks,
} from "../../shared/features/bulk-assignment";
import { extractConfigWriteSnapshotId } from "../../shared/features/config-write-receipt";
import {
  isChangeSnapshotId,
  type BatchToggleAssignmentResult,
} from "../../shared/features/change-snapshots";
import type { ConfigWriteReceipt } from "../../shared/features/ports";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { FeatureList, FeatureListItem } from "../../shared/ui/FeatureList";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { SplitPanes } from "../../shared/ui/split";
import { DETAIL_PANE_SIZING } from "../../shared/ui/split/sizing";
import { McpDiscovery } from "./Discovery";
import { InspectorDialog } from "./InspectorDialog";
import { McpEditor } from "./McpEditor";
import {
  describeMatrixCellFailure,
  hasMatrixCommitEvidence,
  inspectMatrixReadback,
  isMcpExtendedTargetId,
  verifyExtendedMatrixValue,
} from "./matrixReadback";
import { matrixPermissionPreset } from "./matrixAudit";
import { useMatrixDrift } from "./useMatrixDrift";
import { sameSavedServer, saveNewServers } from "./saveChecked";
import { ServerDetail } from "./ServerDetail";
import { transportOf } from "./constants";
import "./page.css";

const INSTALLED_SPLIT_LABELS = ["调整列表与详情的宽度", "调整详情与分配的宽度"];
const SINGLE_SPLIT_LABELS = ["调整详情与分配的宽度"];
const SINGLE_DETAIL_PANE_SIZING = {
  minWidths: [360, 220],
  defaultWidths: [undefined, 280],
  maxWidths: [undefined, 360],
  flexiblePane: 0,
} as const;
const MAX_MCP_MATRIX_BATCH_OPERATIONS = 512;

function enabledMcpApps(server: McpServer): string[] {
  return Object.entries(server.apps)
    .filter(([, enabled]) => Boolean(enabled))
    .map(([id]) => id);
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
  const [matrixEmptyNotice, setMatrixEmptyNotice] = useState<{
    readonly tone: "warning" | "error";
    readonly summary: string;
    readonly details: readonly {
      readonly key: string;
      readonly label: string;
      readonly reason: string;
    }[];
  } | null>(null);
  const [prevServerCount, setPrevServerCount] = useState(servers.length);
  if (servers.length !== prevServerCount) {
    setPrevServerCount(servers.length);
    if (servers.length === 0 && Object.keys(matrixDraft).length > 0) {
      setMatrixDraft({});
    }
    if (
      prevServerCount === 0 &&
      servers.length > 0 &&
      matrixEmptyNotice !== null
    ) {
      setMatrixEmptyNotice(null);
    }
  }
  const [search, setSearch] = useState("");
  const [bulkOpen, setBulkOpen] = useState(false);
  const [editing, setEditing, editingKey] = useDialogState<McpServer | "new">();
  const targetInstallStates = useAssignmentTargetInstallStates(
    bulkOpen || editing !== null || tab === "installed",
  );
  const matrixTargets = useMemo<ResourceMatrixTarget[]>(
    () => [
      ...MCP_TARGETS.map((target) => ({
        id: target.id,
        label: target.label,
        installed: targetInstallStates[target.id],
      })),
      ...MCP_EXTENDED_TARGETS.map((target) => ({
        id: target.id,
        label: target.label,
        collapsed: true,
        revokeOnly: true,
      })),
    ],
    [targetInstallStates],
  );
  const reviewing = tab === "installed" && layoutMode === "matrix";
  const drift = useMatrixDrift(reviewing, servers, ports.toolCatalog.readDrift);
  const matrixItems = useMemo<ResourceMatrixItem[]>(() => {
    const platform = currentMcpLaunchPlatform();
    return servers.map((server) => ({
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
      permissionPreset: reviewing
        ? matrixPermissionPreset(server, platform)
        : "unknown",
      auditDrift: drift.get(server.id) ?? "unknown",
    }));
  }, [servers, drift, reviewing]);
  const matrixPendingCount = useMemo(
    () =>
      resolvePendingMatrixChanges(matrixDraft, matrixItems, matrixTargets)
        .length,
    [matrixDraft, matrixItems, matrixTargets],
  );
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [inspecting, setInspecting, inspectingKey] =
    useDialogState<McpServer>();
  const [deleteTarget, setDeleteTarget] = useState<McpServer | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [matrixApplying, setMatrixApplying] = useState(false);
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
    setMatrixEmptyNotice(null);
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
  const editorBaseline = (original: McpServer) => ({
    original,
    retainOnly: MCP_TARGET_IDS.filter(
      (id) => original.apps[id] && targetInstallStates[id] !== true,
    ),
  });
  // Recheck only changed cells, after duplicate/identity checks and immediately
  // before each write. An existing association is not a new activation.
  const editorWriter = (
    persist: (server: McpServer) => Promise<ConfigWriteReceipt | void>,
  ) => {
    const unavailableTargets: McpTargetId[] = [];
    const previous = editing && editing !== "new" ? editing.apps : undefined;
    const save = async (server: McpServer) => {
      const changed = MCP_TARGET_IDS.filter(
        (id) => Boolean(server.apps[id]) !== Boolean(previous?.[id]),
      );
      await Promise.all(
        changed.map(async (id) => {
          const state = await resolveFreshTargetInstallState(
            ports,
            id,
            (readiness) => {
              queryClient.setQueryData(
                featureKeys.agentInstallReadiness(readiness.agentId),
                readiness,
              );
            },
          );
          if (state !== "installed") unavailableTargets.push(id);
        }),
      );
      if (unavailableTargets.length)
        throw new UserFacingError("无法确认所选软件已安装。");
      return persist(server);
    };
    return { save, unavailableTargets };
  };
  const noteWorkBuddyTrust = useCallback((serverIds: readonly string[]) => {
    if (serverIds.length === 0) return;
    setWorkbuddyTrustServerIds((current) => [
      ...new Set([...current, ...serverIds]),
    ]);
  }, []);
  const readBulkMcpItems = useCallback(
    async () => Object.values(await ports.mcp.getAll()).map(bulkItem),
    [ports.mcp],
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
  const refetchPage = query.refetch;
  const readPage = useCallback(
    async () =>
      Object.values((await refetchPage({ throwOnError: true })).data ?? {}).map(
        bulkItem,
      ),
    [refetchPage],
  );
  const recovery = useAssignmentRecovery(
    "MCP",
    ports.changeSnapshots,
    readPage,
  );
  const assignmentBusy = busy || recovery.blocked;
  const bulkActions = useBulkAssignmentActions({
    kind: "MCP",
    assignTargetId: "mcp.bulk",
    ports,
    recovery,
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
    recovery,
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
  const assignmentPanel = selected && (
    <AssignmentTargets
      key={selected.id}
      item={bulkItem(selected)}
      installed={targetInstallStates}
      targets={MCP_TARGETS}
      busy={assignmentBusy}
      locked={singleToggle.getLockedTargetsForServer(selected.id)}
      originRef={dialogOriginRef}
      onToggle={(id, enabled, intent) =>
        void singleToggle.toggleSingle(selected, id, enabled, intent)
      }
    >
      {(targets, disabledTargets) => (
        <AssignmentPanel
          dialogOriginRef={dialogOriginRef}
          apps={selected.apps}
          disabled={assignmentBusy}
          disabledTargets={disabledTargets}
          labelSuffix="MCP 分配"
          onToggle={(app, enabled) => toggle(selected, app, enabled)}
          targets={targets}
        />
      )}
    </AssignmentTargets>
  );
  const applyMatrixChanges = async (
    changes: readonly ResourceMatrixChange[],
  ): Promise<ResourceMatrixApplyOutcome> => {
    if (writeLock.current || recovery.blocked) {
      throw new UserFacingError("另一项操作仍在执行，请稍后重试。");
    }
    writeLock.current = true;
    setBusy(true);
    setMatrixApplying(true);
    setMatrixEmptyNotice(null);
    let applied = 0;
    const workbuddyEnabledIds: string[] = [];
    const failed: ResourceMatrixFailedChange[] = [];
    try {
      let latest = await ports.mcp.getAll();
      const requestedOps: Array<{
        change: ResourceMatrixChange;
        target: McpAuditTargetId;
        currentIdentity: string;
        parsedIdentity: Record<string, unknown> | undefined;
      }> = [];

      for (const change of changes) {
        const target = MCP_AUDIT_TARGET_IDS.find(
          (id) => id === change.targetId,
        );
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
        const extendedTarget = isMcpExtendedTargetId(target);
        if (extendedTarget && change.enabled) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: target,
            targetLabel: change.targetLabel,
            reason: "兼容目标仅支持核对或撤回已有绑定，不支持新增授权",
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
        if (
          change.verifyOnly ||
          current.apps[target] === change.enabled ||
          (!change.enabled && typeof current.apps[target] !== "boolean")
        ) {
          const failure = extendedTarget
            ? await verifyExtendedMatrixValue(
                ports,
                target,
                change,
                bulkItem(current),
              )
            : await verifyMatrixValue(
                ports,
                "mcp.bulk",
                target,
                change,
                bulkItem(current),
              );
          if (failure) failed.push(failure);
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
        requestedOps.push({ change, target, currentIdentity, parsedIdentity });
      }

      const primaryRequestedOps = requestedOps.flatMap((op) => {
        const primaryTarget = MCP_TARGET_IDS.find((id) => id === op.target);
        return primaryTarget
          ? [{ op, target: primaryTarget, change: op.change }]
          : [];
      });
      const admittedPrimary = new Set(
        primaryRequestedOps.length > 0
          ? (
              await rejectUninstalledMatrixTargets(
                ports,
                primaryRequestedOps,
                failed,
              )
            ).map((entry) => entry.op)
          : [],
      );
      const pendingOps = requestedOps.filter(
        (op) => isMcpExtendedTargetId(op.target) || admittedPrimary.has(op),
      );
      if (pendingOps.length > MAX_MCP_MATRIX_BATCH_OPERATIONS) {
        for (const { change } of pendingOps) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "单次最多分配 512 项，请分批应用。",
          });
        }
      } else if (pendingOps.length > 0) {
        const preWriteApps = new Map(
          pendingOps.map(
            ({ change }) =>
              [change.itemId, { ...latest[change.itemId].apps }] as const,
          ),
        );
        const operationId = createBulkAssignmentOperationId();
        // Keep the original bindings until a lost response is reconciled. A
        // second read of just the selected cell cannot verify sibling bindings.
        const locks = pendingOps.map(({ target, change }) => {
          const item = bulkItem(latest[change.itemId]);
          return createBulkAssignmentPendingLock(
            "MCP",
            { operationId, target, enabled: change.enabled, items: [item] },
            item,
            "response_lost",
          );
        });
        let writeErrorMessage: string | null = null;
        let uncommitted = false;
        let response: BatchToggleAssignmentResult | undefined;
        try {
          response = await ports.changeSnapshots.batchToggleMcpApp({
            operationId,
            operations: pendingOps.map(
              ({ change, target, parsedIdentity }) => ({
                id: change.itemId,
                target,
                enabled: change.enabled,
                ...(parsedIdentity ? { expectedIdentity: parsedIdentity } : {}),
              }),
            ),
          });
        } catch (error) {
          uncommitted = Boolean(
            error &&
              typeof error === "object" &&
              "outcome" in error &&
              error.outcome === "uncommitted",
          );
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

        const inspected = inspectMatrixReadback(
          pendingOps,
          preWriteApps,
          latest,
          readbackOk,
        );
        const received = writeErrorMessage === null && readbackOk;
        const mismatch = inspected.some(
          (cell) =>
            !cell.identityValid || !cell.untouchedValid || !cell.flagMatches,
        );
        const needsRecovery = !uncommitted && (!received || mismatch);
        if (needsRecovery) upsertBulkAssignmentPendingLocks(locks);
        const result = uncommitted
          ? null
          : await settleMatrix(
              recovery,
              "mcp.bulk",
              operationId,
              pendingOps,
              response,
              received,
              mismatch,
            );
        if (result === "pending_verification" || recovery.owns(operationId)) {
          upsertBulkAssignmentPendingLocks(locks);
        } else if (needsRecovery) {
          releaseBulkAssignmentPendingLocks(
            locks.map(({ key }) => key),
            operationId,
          );
        }
        const hasCommitEvidence = hasMatrixCommitEvidence(response);
        const snapshotId =
          result && typeof result === "object" && !result.recovering
            ? result.snapshotId
            : null;
        const confirmedApps = new Set<McpAuditTargetId>();
        let batchConfirmed = 0;

        for (const [
          index,
          {
            change,
            target,
            observed,
            identityValid,
            untouchedValid,
            flagMatches,
          },
        ] of inspected.entries()) {
          if (result === "pending_verification") {
            failed.push({
              itemId: change.itemId,
              targetId: target,
              pendingVerification: true,
              reason: "未能确认分配结果，请重新读取后再操作。",
            });
            continue;
          }
          if (result === "conflict") {
            const observedMissing = readbackOk && observed === undefined;
            const observedDrifted =
              readbackOk && observed !== undefined && !identityValid;
            failed.push({
              itemId: change.itemId,
              itemName: change.itemName,
              targetId: target,
              targetLabel: change.targetLabel,
              reason: observedMissing
                ? "资源已被移除，未应用更改，请刷新核对。"
                : observedDrifted
                  ? "资源配置已变化，未应用更改，请刷新核对。"
                  : !untouchedValid
                    ? "未选择更改的绑定也发生了变化，无法确认分配结果，请核对最新设置。"
                    : "分配结果与当前配置不一致。请核对后重新预览。",
              ...(received ||
              !untouchedValid ||
              observedMissing ||
              observedDrifted
                ? { drifted: true }
                : {}),
            });
            continue;
          }
          // The recovery path has already reloaded the page and checked the
          // original locks. A direct acknowledgement still needs local readback.
          if (
            result &&
            (result.recovering ||
              (observed && identityValid && untouchedValid && flagMatches))
          ) {
            if (!result.changed.has(index)) continue;
            applied += 1;
            batchConfirmed += 1;
            confirmedApps.add(target);
            if (target === "workbuddy" && change.enabled) {
              workbuddyEnabledIds.push(change.itemId);
            }
          } else {
            failed.push(
              describeMatrixCellFailure({
                change,
                writeErrorMessage,
                readbackOk,
                observed,
                identityValid,
                untouchedValid,
                flagMatches,
                hasCommitEvidence,
              }),
            );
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
      if (failed.length > 0) {
        const pendingCount = failed.filter(
          (entry) => entry.pendingVerification,
        ).length;
        const driftedOnly = failed.every((entry) => entry.drifted);
        setMatrixEmptyNotice({
          tone: "warning",
          summary: `已应用 ${applied} 项，${failed.length} 项未完成，${
            pendingCount > 0
              ? `${pendingCount} 项仍待核对，已暂停重复提交。`
              : driftedOnly
                ? "资源已变化，未自动应用，请核对后重新选择。"
                : "未能确认最终结果，请刷新状态后核对。"
          }`,
          details: failed.map((entry, index) => ({
            key: `${entry.itemId}:${entry.targetId}:${index}`,
            label: `${entry.itemName ?? entry.itemId} · ${entry.targetLabel ?? entry.targetId}`,
            reason: entry.reason ?? "写入或状态确认失败",
          })),
        });
      }
      return { applied, failed };
    } finally {
      try {
        await refresh();
      } catch {
        /* Release lock even if refresh fails. */
      } finally {
        setMatrixApplying(false);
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
          disabled={matrixApplying}
          onChange={(nextTab) => {
            if (!matrixApplying) setTab(nextTab);
          }}
          options={[
            { id: "installed", label: "已安装" },
            { id: "discovery", label: "发现" },
          ]}
        />
        <div className="fy-feature-actions">
          <Button
            disabled={assignmentBusy || !servers.length}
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
      {recovery.notice}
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
            onVerifyUnchanged={bulkActions.onVerifyUnchanged}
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
                let isUpdate = false;
                let writeReceipt: ConfigWriteReceipt | void = undefined;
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
                      isUpdate = true;
                      writeReceipt = await ports.mcp.upsert(
                        server,
                        editorBaseline(initial),
                      );
                    } else {
                      if (current)
                        throw new Error("已有同名服务，请核对后再添加");
                      writeReceipt = await ports.mcp.create(server);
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
                      resolvedDescription = `${skippedLabels.join("、")} 无法确认本地安装或外部配置，已保留分配记录，请在对应软件中核对。`;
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
                    const snapshotId =
                      extractConfigWriteSnapshotId(writeReceipt);
                    if (snapshotId) {
                      notifyUndoableChange({
                        snapshotId,
                        summary: isUpdate
                          ? `更新 MCP「${server.name}」`
                          : `添加 MCP「${server.name}」`,
                        apps: enabledMcpApps(server),
                      });
                    }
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
          <>
            {matrixEmptyNotice ? (
              <InlineNotice tone={matrixEmptyNotice.tone}>
                <div className="fy-matrix-feedback">
                  <p className="fy-matrix-feedback-summary">
                    {matrixEmptyNotice.summary}
                  </p>
                  {matrixEmptyNotice.details.length > 0 ? (
                    <ul
                      className="fy-matrix-feedback-list"
                      aria-label="变更执行明细"
                    >
                      {matrixEmptyNotice.details.map((detail) => (
                        <li
                          key={detail.key}
                          className="fy-matrix-feedback-item"
                        >
                          <strong>{detail.label}</strong>
                          <span>：{detail.reason}</span>
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </div>
              </InlineNotice>
            ) : null}
            <EmptyState
              title="还没有 MCP 服务"
              description="添加新的 MCP，从现有 Agent 配置导入，或到发现页浏览精选"
              actions={
                <Button onClick={() => setTab("discovery")}>浏览发现</Button>
              }
            />
          </>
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
                  disabled={matrixApplying}
                  onClick={() => {
                    if (!matrixApplying) setLayoutMode("detail");
                  }}
                >
                  列表详情
                </Button>
                <Button
                  className={classNames(
                    "fy-view-mode-button",
                    layoutMode === "matrix" && "fy-view-mode-button-active",
                  )}
                  aria-pressed={layoutMode === "matrix"}
                  disabled={matrixApplying}
                  onClick={() => {
                    if (!matrixApplying) setLayoutMode("matrix");
                  }}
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
            {layoutMode === "detail" && selected && (
              <AssignmentFeedback
                item={bulkItem(selected)}
                actions={singleToggle}
                items={servers.map(bulkItem)}
                busy={assignmentBusy}
              />
            )}
            {layoutMode === "matrix" ? (
              <TooltipProvider delayDuration={250} skipDelayDuration={100}>
                <ResourceAssignmentMatrix
                  kind="MCP"
                  items={matrixItems.map((item) => ({
                    ...item,
                    lockedTargets: singleToggle.getLockedTargetsForServer(
                      item.id,
                    ),
                  }))}
                  targets={matrixTargets}
                  busy={assignmentBusy}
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
            ) : servers.length === 1 && selected ? (
              wideLayout ? (
                <SplitPanes
                  key="mcp-single-detail"
                  {...SINGLE_DETAIL_PANE_SIZING}
                  className="fy-mcp-single-split"
                  separatorLabels={SINGLE_SPLIT_LABELS}
                  forceStacked={compactLayout}
                >
                  <ServerDetail
                    key={selected.id}
                    originRef={dialogOriginRef}
                    server={selected}
                    busy={busy}
                    onToggle={(app, enabled) => toggle(selected, app, enabled)}
                    onEdit={() => setEditing(selected)}
                    onInspect={() => setInspecting(selected)}
                    onDelete={() => {
                      setDeleteError(null);
                      setDeleteTarget(selected);
                    }}
                    showAssignment={false}
                    assignmentPanel={assignmentPanel}
                  />
                  <section className="fy-feature-panel fy-feature-assign-scroll">
                    {assignmentPanel}
                  </section>
                </SplitPanes>
              ) : (
                <div
                  className="fy-mcp-single-detail"
                  data-single-item-layout="true"
                >
                  <ServerDetail
                    key={selected.id}
                    originRef={dialogOriginRef}
                    server={selected}
                    busy={busy}
                    onToggle={(app, enabled) => toggle(selected, app, enabled)}
                    onEdit={() => setEditing(selected)}
                    onInspect={() => setInspecting(selected)}
                    onDelete={() => {
                      setDeleteError(null);
                      setDeleteTarget(selected);
                    }}
                    showAssignment
                    assignmentPanel={assignmentPanel}
                  />
                </div>
              )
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
                            server.preconfiguredTargets?.length
                              ? `${server.preconfiguredTargets.length} 个预配置`
                              : null,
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
                    busy={busy}
                    onToggle={(app, enabled) => toggle(selected, app, enabled)}
                    onEdit={() => setEditing(selected)}
                    onInspect={() => setInspecting(selected)}
                    onDelete={() => {
                      setDeleteError(null);
                      setDeleteTarget(selected);
                    }}
                    showAssignment={!wideLayout}
                    assignmentPanel={assignmentPanel}
                  />
                )}
                {selected && wideLayout && (
                  <section className="fy-feature-panel fy-feature-assign-scroll">
                    {assignmentPanel}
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
            targetInstallStates={targetInstallStates}
            existingIds={new Set(servers.map((server) => server.id))}
            existingNames={new Set(servers.map((server) => server.name))}
            onSaveMany={async (batch) => {
              const confirmedIds: string[] = [];
              const createdSnapshots = new Map<
                string,
                { server: McpServer; snapshotId: string }
              >();
              const { save, unavailableTargets } = editorWriter(
                async (server) => {
                  const receipt = await ports.mcp.create(server);
                  const snapshotId = extractConfigWriteSnapshotId(receipt);
                  if (snapshotId) {
                    createdSnapshots.set(server.id, { server, snapshotId });
                  }
                  return receipt;
                },
              );
              const ok = await write(
                "MCP 已添加",
                () =>
                  saveNewServers(
                    { ...ports.mcp, create: save },
                    batch,
                    confirmedIds,
                  ),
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
              for (const confirmedId of confirmedIds) {
                const entry = createdSnapshots.get(confirmedId);
                if (entry) {
                  notifyUndoableChange({
                    snapshotId: entry.snapshotId,
                    summary: `添加 MCP「${entry.server.name}」`,
                    apps: enabledMcpApps(entry.server),
                  });
                }
              }
              return { confirmedIds, failed: !ok, unavailableTargets };
            }}
            busy={busy}
            onClose={() => setEditing(null)}
            onSave={async (server) => {
              const wasAssigned =
                editing !== "new" && Boolean(editing.apps.workbuddy);
              let writeReceipt: ConfigWriteReceipt | void = undefined;
              const { save, unavailableTargets } = editorWriter(
                async (value) => {
                  if (
                    editing === "new" ||
                    !sameSavedServer(
                      editing,
                      (await ports.mcp.getAll())[editing.id],
                    )
                  )
                    throw new Error("配置已改变，请重新确认");
                  writeReceipt = await ports.mcp.upsert(
                    value,
                    editorBaseline(editing),
                  );
                  return writeReceipt;
                },
              );
              let failure =
                "无法确认 MCP 操作是否完成，请核对管理列表和目标配置后再继续";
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
                  await save(server);
                  if (
                    !sameSavedServer(
                      server,
                      (await ports.mcp.getAll())[server.id],
                    )
                  )
                    throw new Error("无法核对保存结果，请检查管理列表");
                },
                () => {
                  const snapshotId = extractConfigWriteSnapshotId(writeReceipt);
                  if (snapshotId) {
                    notifyUndoableChange({
                      snapshotId,
                      summary: `更新 MCP「${server.name}」`,
                      apps: enabledMcpApps(server),
                    });
                  }
                  if (server.apps.workbuddy && !wasAssigned)
                    noteWorkBuddyTrust([server.id]);
                },
                true,
                (message) => {
                  failure = message;
                },
              );
              if (unavailableTargets.length) return { unavailableTargets };
              return saved
                ? null
                : `${failure}。管理库或部分目标可能已更改；草稿已保留，请先核对管理列表和目标配置，再决定是否重试。`;
            }}
          />
        )}
      </AnimatePresence>
      <PreconfigureDialog
        kind="MCP"
        busy={busy}
        actions={singleToggle}
        originRef={dialogOriginRef}
      />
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
          let writeReceipt: ConfigWriteReceipt | boolean | void = undefined;
          const removed = await write("MCP 已删除", async () => {
            writeReceipt = await ports.mcp.delete(target.id);
          });
          if (removed) {
            const snapshotId = extractConfigWriteSnapshotId(writeReceipt);
            if (snapshotId) {
              notifyUndoableChange({
                snapshotId,
                summary: `删除 MCP「${target.name}」`,
                apps: enabledMcpApps(target),
              });
            }
            setDeleteTarget(null);
          } else
            setDeleteError(
              "无法确认是否已删除，部分目标可能已更改。请先核对管理列表和目标配置，再决定是否重试或取消。",
            );
        }}
      />
    </div>
  );
}
