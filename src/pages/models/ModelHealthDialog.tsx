import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  BATCH_CONFIGURABLE_TARGETS,
  type SaveCustomGatewayTemplateRequest,
} from "../../domain/configuration/presets/desktopPresetTemplates";
import { getUndoEpochSnapshot } from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import type {
  BatchProviderPreviewItem,
  BatchSetupTargetId,
  BatchTargetOutcome,
  SavedModelProbeResult,
  TargetModelSnapshot,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  Spinner,
} from "../../shared/ui/primitives";
import {
  buildCloneFieldPlans,
  computeOverviewFingerprint,
} from "./cloneFieldPlan";
import { ModelClonePreview } from "./ModelClonePreview";
import { formatSavedProbeFailureMessage } from "./probePresentation";
import {
  describeBatchTargetOutcome,
  mergeBatchOutcomes,
  reconcileBatchOutcomes,
  type BlockedModelTargetId,
  type BlockedWriteMap,
  type BlockedWriteRecord,
} from "./writeReceipts";
import {
  reconcileBlockedTargets,
  type TargetReconciliationResult,
} from "./writeReconcile";

const TARGET_LABEL_MAP: Readonly<Record<BatchSetupTargetId, string>> =
  Object.fromEntries(
    BATCH_CONFIGURABLE_TARGETS.map((item) => [item.id, item.label]),
  ) as Record<BatchSetupTargetId, string>;

const PROBE_CONCURRENCY = 3;

type DialogView = "overview" | "clone" | "rotate";

interface ProbeEntry {
  scopeKey: string;
  status: "running" | "done" | "error";
  result?: SavedModelProbeResult;
  error?: string;
}

function snapshotProbeKey(
  snapshot: TargetModelSnapshot,
  overviewRevision: number,
): string {
  return [
    snapshot.target,
    snapshot.providerId ?? "",
    snapshot.modelId ?? "",
    snapshot.baseUrl ?? "",
    snapshot.credentialSource,
    String(overviewRevision),
  ].join("::");
}

function formatVerifiedTime(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms)) return null;
  return new Intl.DateTimeFormat("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(new Date(ms));
}

function credentialBadge(snapshot: TargetModelSnapshot): {
  label: string;
  tone: "neutral" | "accent" | "warning";
} {
  if (!snapshot.configured) return { label: "未配置", tone: "neutral" };
  if (snapshot.credentialSource === "oauth")
    return { label: "官方订阅", tone: "neutral" };
  if (snapshot.credentialSource === "env_or_command")
    return { label: "环境变量 / 命令", tone: "neutral" };
  if (snapshot.credentialSource === "api_key")
    return { label: "配置已写", tone: "accent" };
  return { label: "无密钥", tone: "warning" };
}

function formatProbeSummary(entry: ProbeEntry | undefined): {
  tone: "neutral" | "accent" | "warning";
  text: string;
} | null {
  if (!entry) return null;
  if (entry.status === "running") {
    return { tone: "neutral", text: "测速中…" };
  }
  if (entry.status === "error") {
    return { tone: "warning", text: entry.error || "测速失败" };
  }
  const result = entry.result;
  if (!result) return null;
  if (
    result.ok &&
    result.category === "ok" &&
    result.verificationStage === "endpoint_verified"
  ) {
    return {
      tone: "accent",
      text:
        result.latencyMs !== null
          ? `接口连通 · ${result.latencyMs} ms`
          : "接口连通",
    };
  }
  const shortLabel =
    result.category === "remote_unauthorized"
      ? "凭据未通过"
      : result.category === "remote_forbidden"
        ? "访问被拒绝"
        : result.category === "invalid_key"
          ? "Key 无效"
          : result.category === "quota_exhausted"
            ? "额度不足"
            : result.category === "endpoint_or_model_mismatch"
              ? "模型或路径不匹配"
              : "网络异常";
  return {
    tone: "warning",
    text:
      result.httpStatus !== null
        ? `${shortLabel} (${result.httpStatus})`
        : shortLabel,
  };
}

interface BoundHealthPreview {
  readonly view: "clone" | "rotate";
  readonly baseDraftSignature: string;
  readonly overviewFingerprint: string;
  readonly targets: readonly BatchSetupTargetId[];
  readonly items: readonly BatchProviderPreviewItem[];
}

function previewCoversRequestedTargets(
  requested: readonly BatchSetupTargetId[],
  items: readonly BatchProviderPreviewItem[],
): boolean {
  if (items.length === 0) return false;
  const seen = new Set<BatchSetupTargetId>();
  for (const item of items) {
    if (seen.has(item.target)) return false;
    seen.add(item.target);
  }
  return requested.every((target) => seen.has(target));
}

export function ModelHealthDialog({
  open,
  originRef,
  onOpenChange,
  onSaveAsTemplate,
  blockedTargets,
  onBlockTargets,
  onRecoverTargets,
}: {
  open: boolean;
  originRef?: DialogOriginRef;
  onOpenChange: (open: boolean) => void;
  onSaveAsTemplate: (draft: Partial<SaveCustomGatewayTemplateRequest>) => void;
  blockedTargets?: BlockedWriteMap;
  onBlockTargets?: (records: readonly BlockedWriteRecord[]) => void;
  onRecoverTargets?: (targets: readonly BlockedModelTargetId[]) => void;
}) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();

  const overviewQuery = useQuery({
    queryKey: featureKeys.modelHealthOverview,
    queryFn: () => ports.providers.getModelHealthOverview(),
    enabled: open,
  });

  const [view, setView] = useState<DialogView>("overview");
  const [confirmingProbeAll, setConfirmingProbeAll] = useState(false);
  const [lossyCloneConfirmed, setLossyCloneConfirmed] = useState(false);
  const [probeMap, setProbeMap] = useState<
    Partial<Record<BatchSetupTargetId, ProbeEntry>>
  >({});
  const [probingAll, setProbingAll] = useState(false);
  const probeGenRef = useRef(0);
  const latestScopeKeysRef = useRef<
    Partial<Record<BatchSetupTargetId, string>>
  >({});

  // Clone state
  const [cloneSource, setCloneSource] = useState<BatchSetupTargetId | null>(
    null,
  );
  const [cloneDestinations, setCloneDestinations] = useState<
    BatchSetupTargetId[]
  >([]);
  const [cloneModelOverride, setCloneModelOverride] = useState("");
  const [cloneClaudeUrlOverride, setCloneClaudeUrlOverride] = useState("");

  // Rotate key state
  const [rotateTargets, setRotateTargets] = useState<BatchSetupTargetId[]>([]);
  const [rotateApiKey, setRotateApiKey] = useState("");
  const [rotateKeyRevision, setRotateKeyRevision] = useState(0);

  // Shared preview / apply feedback
  const [previewState, setPreviewState] = useState<BoundHealthPreview | null>(
    null,
  );
  const [outcomes, setOutcomes] = useState<BatchTargetOutcome[] | null>(null);
  const [localBlockedTargets, setLocalBlockedTargets] =
    useState<BlockedWriteMap>({});
  const [recheckResults, setRecheckResults] = useState<
    TargetReconciliationResult[] | null
  >(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const previewGenRef = useRef(0);
  const writeLockRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveBlockedTargets = useMemo<BlockedWriteMap>(
    () => ({
      ...localBlockedTargets,
      ...(blockedTargets ?? {}),
    }),
    [localBlockedTargets, blockedTargets],
  );
  const blockedRecordList = useMemo(
    () =>
      Object.values(effectiveBlockedTargets).filter(
        (item): item is BlockedWriteRecord => Boolean(item),
      ),
    [effectiveBlockedTargets],
  );
  const hasBlockedTargets = blockedRecordList.length > 0;

  const overviewRevision = overviewQuery.dataUpdatedAt;
  const targets = useMemo(
    () => overviewQuery.data?.targets ?? [],
    [overviewQuery.data?.targets],
  );
  const currentScopeKeys = useMemo(
    () =>
      Object.fromEntries(
        targets.map((item) => [
          item.target,
          snapshotProbeKey(item, overviewRevision),
        ]),
      ) as Partial<Record<BatchSetupTargetId, string>>,
    [targets, overviewRevision],
  );
  useEffect(() => {
    latestScopeKeysRef.current = currentScopeKeys;
  }, [currentScopeKeys]);
  const probeableTargets = useMemo(
    () => targets.filter((item) => item.canProbe && Boolean(item.modelId)),
    [targets],
  );
  const cloneableSources = useMemo(
    () => targets.filter((item) => item.canCloneSource),
    [targets],
  );
  const rotatableTargets = useMemo(
    () => targets.filter((item) => item.canRotateKey),
    [targets],
  );
  const targetsById = useMemo(
    () => new Map(targets.map((item) => [item.target, item])),
    [targets],
  );
  const overviewFingerprint = useMemo(
    () => computeOverviewFingerprint(overviewRevision, targets),
    [overviewRevision, targets],
  );
  const activeCloneSnapshot = useMemo(
    () => targets.find((item) => item.target === cloneSource) ?? null,
    [targets, cloneSource],
  );

  const activeCloneDestinations = useMemo(
    () => cloneDestinations.filter((id) => !effectiveBlockedTargets[id]),
    [cloneDestinations, effectiveBlockedTargets],
  );
  const activeRotateTargets = useMemo(
    () => rotateTargets.filter((id) => !effectiveBlockedTargets[id]),
    [rotateTargets, effectiveBlockedTargets],
  );

  const cloneSignature = `${cloneSource ?? ""}::${activeCloneDestinations.join(",")}::${cloneModelOverride.trim()}::${cloneClaudeUrlOverride.trim()}`;
  const rotateSignature = `${rotateKeyRevision}::${activeRotateTargets.join(",")}`;
  const clonePreviewDrifted = Boolean(
    view === "clone" &&
      previewState &&
      previewState.view === "clone" &&
      previewState.baseDraftSignature === cloneSignature &&
      previewState.overviewFingerprint !== overviewFingerprint,
  );
  const activePreview =
    previewState &&
    ((view === "clone" &&
      previewState.view === "clone" &&
      previewState.baseDraftSignature === cloneSignature &&
      previewState.overviewFingerprint === overviewFingerprint) ||
      (view === "rotate" &&
        previewState.view === "rotate" &&
        previewState.baseDraftSignature === rotateSignature))
      ? previewState
      : null;
  const cloneFieldAnalysis = useMemo(
    () =>
      activePreview && activePreview.view === "clone"
        ? buildCloneFieldPlans(
            activeCloneSnapshot,
            targetsById,
            activePreview.items,
            TARGET_LABEL_MAP,
          )
        : null,
    [activeCloneSnapshot, activePreview, targetsById],
  );

  const recordBlockedTargets = (records: readonly BlockedWriteRecord[]) => {
    if (records.length === 0) return;
    const epoch = getUndoEpochSnapshot();
    const enriched = records.map((record) => ({
      ...record,
      undoEpochAtBlock: record.undoEpochAtBlock ?? epoch,
    }));
    setLocalBlockedTargets((prev) => {
      const next: BlockedWriteMap = { ...prev };
      for (const item of enriched) {
        next[item.target] = item;
      }
      return next;
    });
    onBlockTargets?.(enriched);
  };

  const releaseBlockedTargets = (released: readonly BlockedModelTargetId[]) => {
    if (released.length === 0) return;
    setLocalBlockedTargets((prev) => {
      const next: BlockedWriteMap = { ...prev };
      for (const item of released) {
        delete next[item];
      }
      return next;
    });
    onRecoverTargets?.(released);
    setOutcomes((prev) =>
      prev ? prev.filter((item) => !released.includes(item.target)) : prev,
    );
  };

  const resetActionState = () => {
    previewGenRef.current += 1;
    setPreviewState(null);
    setLossyCloneConfirmed(false);
    setConfirmingProbeAll(false);
    setError(null);
    // Preserve unresolved/blocked target outcomes across draft edits or closing
    setOutcomes((prev) => {
      if (!prev) return null;
      const unresolved = prev.filter(
        (item) => describeBatchTargetOutcome(item).blocksRetry,
      );
      return unresolved.length > 0 ? unresolved : null;
    });
  };

  const invalidateModelQueries = async () => {
    probeGenRef.current += 1;
    setProbeMap({});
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

  const probeSingle = async (
    snapshot: TargetModelSnapshot,
    gen = probeGenRef.current,
  ) => {
    if (!snapshot.canProbe || !snapshot.modelId) return;
    const scopeKey = snapshotProbeKey(snapshot, overviewRevision);
    setProbeMap((prev) => ({
      ...prev,
      [snapshot.target]: { scopeKey, status: "running" },
    }));
    try {
      const result = await ports.providers.probeSavedModel({
        target: snapshot.target,
        providerId: snapshot.providerId,
        modelId: snapshot.modelId,
      });
      if (
        probeGenRef.current !== gen ||
        latestScopeKeysRef.current[snapshot.target] !== scopeKey
      ) {
        return;
      }
      setProbeMap((prev) => ({
        ...prev,
        [snapshot.target]: { scopeKey, status: "done", result },
      }));
    } catch (err) {
      if (
        probeGenRef.current !== gen ||
        latestScopeKeysRef.current[snapshot.target] !== scopeKey
      ) {
        return;
      }
      setProbeMap((prev) => ({
        ...prev,
        [snapshot.target]: {
          scopeKey,
          status: "error",
          error: err instanceof Error ? err.message : "测速请求失败",
        },
      }));
    }
  };

  const handleProbeAll = async () => {
    if (probingAll || probeableTargets.length === 0) return;
    const gen = ++probeGenRef.current;
    setProbingAll(true);
    try {
      const queue = [...probeableTargets];
      const workers = Array.from(
        { length: Math.min(PROBE_CONCURRENCY, queue.length) },
        async () => {
          while (queue.length > 0 && probeGenRef.current === gen) {
            const next = queue.shift();
            if (next) await probeSingle(next, gen);
          }
        },
      );
      await Promise.all(workers);
    } finally {
      if (probeGenRef.current === gen) {
        setProbingAll(false);
      }
    }
  };

  const openCloneFlow = (source: TargetModelSnapshot) => {
    resetActionState();
    setCloneSource(source.target);
    const unconfiguredOthers = targets
      .filter(
        (item) =>
          item.target !== source.target &&
          !item.configured &&
          item.target !== "grokbuild",
      )
      .map((item) => item.target);
    const fallbackOthers = BATCH_CONFIGURABLE_TARGETS.filter((item) => {
      if (item.id === source.target || !item.defaultChecked) return false;
      const snap = targets.find((t) => t.target === item.id);
      return snap?.credentialSource !== "oauth";
    }).map((item) => item.id);
    setCloneDestinations(
      unconfiguredOthers.length > 0 ? unconfiguredOthers : fallbackOthers,
    );
    setCloneModelOverride("");
    setCloneClaudeUrlOverride("");
    setView("clone");
  };

  const openRotateFlow = (anchor?: TargetModelSnapshot) => {
    resetActionState();
    setRotateApiKey("");
    if (anchor?.endpointHost) {
      const sameHost = rotatableTargets
        .filter((item) => item.endpointHost === anchor.endpointHost)
        .map((item) => item.target);
      setRotateTargets(sameHost.length > 0 ? sameHost : [anchor.target]);
    } else if (anchor) {
      setRotateTargets([anchor.target]);
    } else {
      setRotateTargets(rotatableTargets.map((item) => item.target));
    }
    setView("rotate");
  };

  const buildClonePayload = (overrideTargets?: BatchSetupTargetId[]) => {
    if (!cloneSource) return null;
    const destinationTargets = overrideTargets ?? cloneDestinations;
    const baseUrlOverrides: Partial<Record<BatchSetupTargetId, string>> = {};
    if (
      cloneSource !== "claude" &&
      destinationTargets.includes("claude") &&
      cloneClaudeUrlOverride.trim()
    ) {
      baseUrlOverrides.claude = cloneClaudeUrlOverride.trim();
    }
    return {
      sourceTarget: cloneSource,
      destinationTargets,
      ...(cloneModelOverride.trim()
        ? { modelIdOverride: cloneModelOverride.trim() }
        : {}),
      ...(Object.keys(baseUrlOverrides).length > 0 ? { baseUrlOverrides } : {}),
    };
  };

  const handleRecheckBlocked = async () => {
    if (writeLockRef.current || busy) return;
    const targetsToCheck = blockedRecordList.map((item) => item.target);
    if (targetsToCheck.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const results = await reconcileBlockedTargets(
        ports,
        queryClient,
        targetsToCheck,
        effectiveBlockedTargets,
      );
      if (!mountedRef.current) return;
      setRecheckResults(results);
      const unlocked = results
        .filter((item) => item.ok)
        .map((item) => item.target);
      if (unlocked.length > 0) {
        releaseBlockedTargets(unlocked);
      }
      previewGenRef.current += 1;
      setPreviewState(null);
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleConfirmDivergentHealthTarget = (target: BlockedModelTargetId) => {
    releaseBlockedTargets([target]);
    setRecheckResults((prev) =>
      prev ? prev.filter((item) => item.target !== target) : null,
    );
  };

  const handlePreviewClone = async () => {
    if (writeLockRef.current || busy) return;
    const payload = buildClonePayload(activeCloneDestinations);
    if (!payload || payload.destinationTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选目标处于待核对状态，请先重新检查或选择其他目标。"
          : "请至少勾选 1 个目标应用",
      );
      return;
    }
    const reqGen = ++previewGenRef.current;
    const reqSig = cloneSignature;
    const reqFingerprint = overviewFingerprint;
    const reqTargets = [...payload.destinationTargets];
    setBusy(true);
    setLossyCloneConfirmed(false);
    setError(null);
    try {
      const result = await ports.providers.previewCloneModelConfig(payload);
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      if (!previewCoversRequestedTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError("克隆预览缺少部分目标信息，已拒绝继续写入，请重新预览。");
        return;
      }
      setPreviewState({
        view: "clone",
        baseDraftSignature: reqSig,
        overviewFingerprint: reqFingerprint,
        targets: reqTargets,
        items: result.items,
      });
    } catch {
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      setPreviewState(null);
      setError("无法生成克隆预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && previewGenRef.current === reqGen) {
        setBusy(false);
      }
    }
  };

  const handleApplyClone = async (retryTargets?: BatchSetupTargetId[]) => {
    if (writeLockRef.current || busy) return;
    const isRetry = Boolean(retryTargets);
    const requestedTargets = (retryTargets ?? activeCloneDestinations).filter(
      (id) => !effectiveBlockedTargets[id],
    );
    if (requestedTargets.length === 0) {
      setError("没有可写入的目标应用");
      return;
    }
    let boundItems: readonly BatchProviderPreviewItem[] = [];
    if (!isRetry) {
      if (!activePreview || activePreview.view !== "clone") {
        setError("配置已变更或尚未预览，请先点击“预览克隆范围”。");
        return;
      }
      if (
        !previewCoversRequestedTargets(requestedTargets, activePreview.items)
      ) {
        setError("克隆预览缺少部分目标信息，已拒绝写入。");
        return;
      }
      boundItems = activePreview.items;
    }

    writeLockRef.current = true;
    setBusy(true);
    setError(null);
    let readyTargets: BatchSetupTargetId[] = [];
    try {
      if (isRetry) {
        const retryPreviewPayload = buildClonePayload(requestedTargets);
        if (!retryPreviewPayload) return;
        const freshPreview =
          await ports.providers.previewCloneModelConfig(retryPreviewPayload);
        if (!mountedRef.current) return;
        if (
          !previewCoversRequestedTargets(requestedTargets, freshPreview.items)
        ) {
          setError("重新预览缺少部分目标信息，已拒绝写入。");
          return;
        }
        boundItems = freshPreview.items;
      }

      const itemByTarget = new Map<
        BatchSetupTargetId,
        BatchProviderPreviewItem
      >(boundItems.map((item) => [item.target, item]));
      readyTargets = requestedTargets.filter((id) => {
        const row = itemByTarget.get(id);
        return row !== undefined && row.ready === true;
      });
      const payload = buildClonePayload(readyTargets);
      if (!payload || payload.destinationTargets.length === 0) {
        setError("没有可写入的目标应用");
        return;
      }

      const res = await ports.providers.applyCloneModelConfig(payload);
      if (!mountedRef.current) return;
      const reconciled = reconcileBatchOutcomes(readyTargets, res.outcomes);
      const merged = mergeBatchOutcomes(outcomes, reconciled);
      setOutcomes(merged);
      previewGenRef.current += 1;
      setPreviewState(null);

      const reconciledViews = reconciled.map((item) => ({
        outcome: item,
        view: describeBatchTargetOutcome(item),
      }));
      const newlyBlocked: BlockedWriteRecord[] = reconciledViews
        .filter((entry) => entry.view.blocksRetry)
        .map((entry) => ({
          target: entry.outcome.target,
          outcome:
            entry.view.effectiveOutcome === "rollback_failed"
              ? "rollback_failed"
              : "unknown",
          ...(entry.outcome.receipt?.stage
            ? { stage: entry.outcome.receipt.stage }
            : {}),
          ...(entry.outcome.receipt?.reason
            ? { reason: entry.outcome.receipt.reason }
            : {}),
          ...(entry.outcome.receipt?.beforeRevision
            ? { beforeRevision: entry.outcome.receipt.beforeRevision }
            : {}),
          paths: entry.outcome.paths,
        }));
      if (newlyBlocked.length > 0) {
        recordBlockedTargets(newlyBlocked);
      }

      setProbeMap((prev) => {
        const next = { ...prev };
        for (const entry of reconciledViews) {
          if (entry.view.confirmed) delete next[entry.outcome.target];
        }
        return next;
      });
      await invalidateModelQueries();
    } catch {
      if (!mountedRef.current) return;
      const affected =
        readyTargets.length > 0 ? readyTargets : requestedTargets;
      recordBlockedTargets(
        affected.map((target) => ({
          target,
          outcome: "unknown",
          stage: "Readback",
          reason: "readback_failed",
        })),
      );
      setError("克隆写入结果待确认，已暂停继续写入，请先重新检查受影响应用。");
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handlePreviewRotate = async () => {
    if (writeLockRef.current || busy) return;
    if (!rotateApiKey.trim()) {
      setError("请先粘贴新的 API Key");
      return;
    }
    if (activeRotateTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选目标处于待核对状态，请先重新检查或选择其他目标。"
          : "请至少勾选 1 个要轮换 Key 的应用",
      );
      return;
    }
    const reqGen = ++previewGenRef.current;
    const reqSig = rotateSignature;
    const reqFingerprint = overviewFingerprint;
    const reqTargets = [...activeRotateTargets];
    setBusy(true);
    setError(null);
    try {
      const result = await ports.providers.previewApiKeyRotation({
        targets: reqTargets,
      });
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      if (!previewCoversRequestedTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError("轮换预览缺少部分目标信息，已拒绝继续写入，请重新预览。");
        return;
      }
      setPreviewState({
        view: "rotate",
        baseDraftSignature: reqSig,
        overviewFingerprint: reqFingerprint,
        targets: reqTargets,
        items: result.items,
      });
    } catch {
      if (!mountedRef.current || previewGenRef.current !== reqGen) return;
      setPreviewState(null);
      setError("无法生成轮换预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && previewGenRef.current === reqGen) {
        setBusy(false);
      }
    }
  };

  const handleApplyRotate = async (retryTargets?: BatchSetupTargetId[]) => {
    if (writeLockRef.current || busy) return;
    const trimmedKey = rotateApiKey.trim();
    if (!trimmedKey) {
      setError("请先粘贴新的 API Key");
      return;
    }
    const isRetry = Boolean(retryTargets);
    const requestedTargets = (retryTargets ?? activeRotateTargets).filter(
      (id) => !effectiveBlockedTargets[id],
    );
    if (requestedTargets.length === 0) {
      setError("没有可轮换的目标应用");
      return;
    }
    let boundItems: readonly BatchProviderPreviewItem[] = [];
    if (!isRetry) {
      if (!activePreview || activePreview.view !== "rotate") {
        setError("配置已变更或尚未预览，请先点击“预览轮换范围”。");
        return;
      }
      if (
        !previewCoversRequestedTargets(requestedTargets, activePreview.items)
      ) {
        setError("轮换预览缺少部分目标信息，已拒绝写入。");
        return;
      }
      boundItems = activePreview.items;
    }

    writeLockRef.current = true;
    setBusy(true);
    setError(null);
    let readyTargets: BatchSetupTargetId[] = [];
    try {
      if (isRetry) {
        const freshPreview = await ports.providers.previewApiKeyRotation({
          targets: requestedTargets,
        });
        if (!mountedRef.current) return;
        if (
          !previewCoversRequestedTargets(requestedTargets, freshPreview.items)
        ) {
          setError("重新预览缺少部分目标信息，已拒绝写入。");
          return;
        }
        boundItems = freshPreview.items;
      }

      const itemByTarget = new Map<
        BatchSetupTargetId,
        BatchProviderPreviewItem
      >(boundItems.map((item) => [item.target, item]));
      readyTargets = requestedTargets.filter((id) => {
        const row = itemByTarget.get(id);
        return row !== undefined && row.ready === true;
      });
      if (readyTargets.length === 0) {
        setError("没有可轮换的目标应用");
        return;
      }

      const res = await ports.providers.applyApiKeyRotation({
        apiKey: trimmedKey,
        targets: readyTargets,
      });
      if (!mountedRef.current) return;
      const reconciled = reconcileBatchOutcomes(readyTargets, res.outcomes);
      const merged = mergeBatchOutcomes(outcomes, reconciled);
      setOutcomes(merged);
      previewGenRef.current += 1;
      setPreviewState(null);

      const reconciledViews = reconciled.map((item) => ({
        outcome: item,
        view: describeBatchTargetOutcome(item),
      }));
      const newlyBlocked: BlockedWriteRecord[] = reconciledViews
        .filter((entry) => entry.view.blocksRetry)
        .map((entry) => ({
          target: entry.outcome.target,
          outcome:
            entry.view.effectiveOutcome === "rollback_failed"
              ? "rollback_failed"
              : "unknown",
          ...(entry.outcome.receipt?.stage
            ? { stage: entry.outcome.receipt.stage }
            : {}),
          ...(entry.outcome.receipt?.reason
            ? { reason: entry.outcome.receipt.reason }
            : {}),
          ...(entry.outcome.receipt?.beforeRevision
            ? { beforeRevision: entry.outcome.receipt.beforeRevision }
            : {}),
          paths: entry.outcome.paths,
        }));
      if (newlyBlocked.length > 0) {
        recordBlockedTargets(newlyBlocked);
      }

      setProbeMap((prev) => {
        const next = { ...prev };
        for (const entry of reconciledViews) {
          if (entry.view.confirmed) delete next[entry.outcome.target];
        }
        return next;
      });

      const mergedViews = merged.map(describeBatchTargetOutcome);
      const exactResponseComplete =
        res.outcomes.length === readyTargets.length &&
        reconciledViews.every((entry) => entry.view.confirmed);
      const hasAnyUnresolvedAfterMerge =
        newlyBlocked.length > 0 ||
        hasBlockedTargets ||
        mergedViews.some((entry) => !entry.confirmed);
      if (exactResponseComplete && !hasAnyUnresolvedAfterMerge) {
        setRotateApiKey("");
      }
      await invalidateModelQueries();
    } catch {
      if (!mountedRef.current) return;
      const affected =
        readyTargets.length > 0 ? readyTargets : requestedTargets;
      recordBlockedTargets(
        affected.map((target) => ({
          target,
          outcome: "unknown",
          stage: "Readback",
          reason: "readback_failed",
        })),
      );
      setError("Key 轮换结果待确认，已暂停继续写入，请先重新检查受影响应用。");
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleClose = () => {
    setRotateApiKey("");
    setView("overview");
    resetActionState();
    onOpenChange(false);
  };

  const outcomeEntries = useMemo(
    () =>
      outcomes?.map((outcome) => ({
        outcome,
        view: describeBatchTargetOutcome(outcome),
      })) ?? null,
    [outcomes],
  );

  const retryableFailedTargets =
    outcomeEntries
      ?.filter(
        (entry) =>
          entry.view.canRetry && !effectiveBlockedTargets[entry.outcome.target],
      )
      .map((entry) => entry.outcome.target) ?? [];

  const title =
    view === "clone"
      ? cloneSource
        ? `从 ${TARGET_LABEL_MAP[cloneSource]} 克隆配置`
        : "跨端克隆模型配置"
      : view === "rotate"
        ? "API Key 一键轮换"
        : "全端模型体检（只读）";

  const description =
    view === "clone"
      ? "按目标逐项核对保留、转换、丢弃与覆盖字段后再写入，写入前自动备份。"
      : view === "rotate"
        ? "输入新 API Key，批量更新所选软件的密钥并保留各自原有模型与接口地址。"
        : "默认仅执行本地只读体检；联网测速、跨端克隆与 Key 轮换均需另行手动触发。";

  return (
    <Dialog
      open={open}
      size="wide"
      originRef={originRef}
      onOpenChange={(next) => {
        if (!next) {
          setRotateApiKey("");
          setView("overview");
          resetActionState();
        }
        onOpenChange(next);
      }}
      title={title}
      description={description}
      actions={
        view === "overview" ? (
          <>
            <Button onClick={handleClose}>关闭</Button>
            {rotatableTargets.length > 0 ? (
              <Button disabled={probingAll} onClick={() => openRotateFlow()}>
                Key 一键轮换
              </Button>
            ) : null}
            <Button
              disabled={overviewQuery.isFetching || probingAll}
              onClick={() => {
                setConfirmingProbeAll(false);
                probeGenRef.current += 1;
                setProbeMap({});
                void overviewQuery.refetch();
              }}
            >
              刷新状态
            </Button>
            {confirmingProbeAll ? (
              <>
                <Button
                  disabled={probingAll}
                  onClick={() => setConfirmingProbeAll(false)}
                >
                  取消测速
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={
                    overviewQuery.isPending ||
                    probingAll ||
                    probeableTargets.length === 0
                  }
                  onClick={() => {
                    setConfirmingProbeAll(false);
                    void handleProbeAll();
                  }}
                >
                  {`确认发起测速 (${probeableTargets.length})`}
                </Button>
              </>
            ) : (
              <Button
                disabled={
                  overviewQuery.isPending ||
                  probingAll ||
                  probeableTargets.length === 0
                }
                onClick={() => setConfirmingProbeAll(true)}
              >
                {probingAll
                  ? "正在全端测速…"
                  : `一键全端测速 (${probeableTargets.length})`}
              </Button>
            )}
          </>
        ) : (
          <>
            <Button
              disabled={busy}
              onClick={() => {
                setRotateApiKey("");
                setView("overview");
                resetActionState();
              }}
            >
              返回总览
            </Button>
            {outcomes && retryableFailedTargets.length > 0 ? (
              <>
                {hasBlockedTargets ? (
                  <Button
                    disabled={busy}
                    onClick={() => void handleRecheckBlocked()}
                  >
                    重新检查
                  </Button>
                ) : null}
                <Button
                  className="fy-control-button-primary"
                  disabled={busy}
                  onClick={() =>
                    void (view === "clone"
                      ? handleApplyClone(retryableFailedTargets)
                      : handleApplyRotate(retryableFailedTargets))
                  }
                >
                  重试失败项 ({retryableFailedTargets.length})
                </Button>
              </>
            ) : hasBlockedTargets && !activePreview ? (
              <Button
                className="fy-control-button-primary"
                disabled={busy}
                onClick={() => void handleRecheckBlocked()}
              >
                重新检查
              </Button>
            ) : activePreview ? (
              <>
                <Button disabled={busy} onClick={resetActionState}>
                  返回修改
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={
                    busy ||
                    (view === "clone" &&
                      Boolean(cloneFieldAnalysis?.hasLossyChanges) &&
                      !lossyCloneConfirmed)
                  }
                  onClick={() =>
                    void (view === "clone"
                      ? handleApplyClone()
                      : handleApplyRotate())
                  }
                >
                  {busy
                    ? "正在写入…"
                    : view === "clone"
                      ? "确认克隆写入"
                      : "确认一键轮换"}
                </Button>
              </>
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={busy}
                onClick={() =>
                  void (view === "clone"
                    ? handlePreviewClone()
                    : handlePreviewRotate())
                }
              >
                {busy
                  ? "正在检查…"
                  : view === "clone"
                    ? "预览克隆范围"
                    : "预览轮换范围"}
              </Button>
            )}
          </>
        )
      }
    >
      <div
        className="fy-health-mode-tabs"
        role="tablist"
        aria-label="全端模型工具模式"
      >
        <Button
          role="tab"
          aria-selected={view === "overview"}
          className={
            view === "overview" ? "fy-control-button-primary" : undefined
          }
          disabled={busy || probingAll}
          onClick={() => {
            setRotateApiKey("");
            setView("overview");
            resetActionState();
          }}
        >
          只读体检
        </Button>
        <Button
          role="tab"
          aria-selected={view === "clone"}
          className={view === "clone" ? "fy-control-button-primary" : undefined}
          disabled={busy || probingAll || cloneableSources.length === 0}
          onClick={() => {
            const seed =
              activeCloneSnapshot ?? cloneableSources[0] ?? null;
            if (seed) openCloneFlow(seed);
          }}
        >
          跨端克隆
        </Button>
        <Button
          role="tab"
          aria-selected={view === "rotate"}
          className={
            view === "rotate" ? "fy-control-button-primary" : undefined
          }
          disabled={busy || probingAll || rotatableTargets.length === 0}
          onClick={() => openRotateFlow()}
        >
          Key 轮换
        </Button>
      </div>
      {view === "overview" ? (
        <div className="fy-model-health-body">
          {confirmingProbeAll && probeableTargets.length > 0 ? (
            <InlineNotice tone="warning">
              <div className="fy-health-probe-confirm">
                <strong>
                  即将向 {probeableTargets.length} 个已配置软件发起真实联网测速
                </strong>
                <p>
                  目标与模型：
                  {probeableTargets
                    .map(
                      (item) =>
                        `${TARGET_LABEL_MAP[item.target]}（${item.modelId}）`,
                    )
                    .join("、")}
                  。预计发起 {probeableTargets.length} 次真实请求，可能产生少量模型用量费用。请点击下方「确认发起测速」后执行。
                </p>
              </div>
            </InlineNotice>
          ) : null}
          {overviewQuery.isPending ? (
            <div className="fy-models-loading">
              <Spinner label="正在读取全端模型状态" />
              <span>正在读取全端配置…</span>
            </div>
          ) : overviewQuery.isError ? (
            <InlineNotice tone="error">
              无法读取全端模型状态，请刷新后重试。
            </InlineNotice>
          ) : (
            <>
              <details className="fy-models-details">
                <summary>测速说明</summary>
                <p className="fy-model-health-meta">
                  「配置已写」表示本地配置已保存；「接口连通」表示已收到有效接口响应。切换模型后请在目标软件中新建会话验证。
                </p>
              </details>
              <ul
                className="fy-model-health-list"
                aria-label="各软件模型状态总览"
              >
                {targets.map((snapshot) => {
                  const badge = credentialBadge(snapshot);
                  const rowScopeKey = snapshotProbeKey(
                    snapshot,
                    overviewRevision,
                  );
                  const rawEntry = probeMap[snapshot.target];
                  const activeEntry =
                    rawEntry?.scopeKey === rowScopeKey ? rawEntry : undefined;
                  const probePill = formatProbeSummary(activeEntry);
                  const rowProbing = activeEntry?.status === "running";
                  const verifiedTime = formatVerifiedTime(
                    activeEntry?.result?.verifiedAtMs,
                  );
                  return (
                    <li
                      key={snapshot.target}
                      className="fy-model-health-row"
                      data-testid={`health-row-${snapshot.target}`}
                    >
                      <div className="fy-model-health-main">
                        <div className="fy-model-health-title">
                          <strong>{TARGET_LABEL_MAP[snapshot.target]}</strong>
                          <Badge tone={badge.tone}>{badge.label}</Badge>
                          {probePill ? (
                            <Badge tone={probePill.tone}>
                              {probePill.text}
                            </Badge>
                          ) : null}
                        </div>
                        <p className="fy-model-health-meta">
                          {snapshot.configured ? (
                            <>
                              {snapshot.modelId ? (
                                <code>{snapshot.modelId}</code>
                              ) : (
                                <span>{snapshot.providerName || "已启用"}</span>
                              )}
                              {snapshot.endpointHost ? (
                                <span> · {snapshot.endpointHost}</span>
                              ) : null}
                              {snapshot.modelCount > 1 ? (
                                <span> · 共 {snapshot.modelCount} 个模型</span>
                              ) : null}
                              {snapshot.statusNote ? (
                                <span> · {snapshot.statusNote}</span>
                              ) : null}
                              {activeEntry?.status === "done" &&
                              activeEntry.result ? (
                                <>
                                  {verifiedTime ? (
                                    <span> · 上次核验 {verifiedTime}</span>
                                  ) : null}
                                  {activeEntry.result.ok &&
                                  activeEntry.result.category === "ok" &&
                                  activeEntry.result.verificationStage ===
                                    "endpoint_verified" ? null : (
                                    <span>
                                      {" · "}
                                      {formatSavedProbeFailureMessage(
                                        activeEntry.result,
                                      )}
                                    </span>
                                  )}
                                </>
                              ) : null}
                            </>
                          ) : (
                            <span>
                              {snapshot.statusNote || "尚未配置第三方模型"}
                            </span>
                          )}
                        </p>
                      </div>
                      <div className="fy-model-health-actions">
                        {snapshot.canProbe && snapshot.modelId ? (
                          <Button
                            disabled={rowProbing || probingAll}
                            onClick={() => void probeSingle(snapshot)}
                          >
                            {rowProbing ? "测速中…" : "测速"}
                          </Button>
                        ) : null}
                        {snapshot.canCloneSource ? (
                          <Button
                            disabled={probingAll}
                            onClick={() => openCloneFlow(snapshot)}
                          >
                            克隆到其他端
                          </Button>
                        ) : null}
                        {snapshot.canRotateKey ? (
                          <Button
                            disabled={probingAll}
                            onClick={() => openRotateFlow(snapshot)}
                          >
                            轮换 Key
                          </Button>
                        ) : null}
                        {snapshot.configured &&
                        snapshot.baseUrl &&
                        snapshot.modelId ? (
                          <Button
                            disabled={probingAll}
                            onClick={() => {
                              const isClaudeSource =
                                snapshot.target === "claude";
                              const rawUrl = snapshot.baseUrl!;
                              const derivedOpenAiUrl = isClaudeSource
                                ? rawUrl.replace(/\/anthropic\/?$/iu, "/v1")
                                : rawUrl;
                              const draft: Partial<SaveCustomGatewayTemplateRequest> =
                                {
                                  name:
                                    snapshot.providerName ||
                                    snapshot.endpointHost ||
                                    "自定义网关",
                                  baseUrl: derivedOpenAiUrl,
                                  ...(isClaudeSource
                                    ? { anthropicBaseUrl: rawUrl }
                                    : {}),
                                  defaultModelId: snapshot.modelId!,
                                  codexProtocol:
                                    snapshot.protocol === "chat"
                                      ? "chat"
                                      : "responses",
                                };
                              handleClose();
                              onSaveAsTemplate(draft);
                            }}
                          >
                            存为模板
                          </Button>
                        ) : null}
                      </div>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </div>
      ) : view === "clone" ? (
        <div className="fy-preset-batch-body">
          {activeCloneSnapshot ? (
            <InlineNotice tone="info">
              来源：
              <strong>{TARGET_LABEL_MAP[activeCloneSnapshot.target]}</strong>
              {" · "}
              <code>{activeCloneSnapshot.modelId}</code>
              {activeCloneSnapshot.endpointHost
                ? ` · ${activeCloneSnapshot.endpointHost}`
                : ""}
            </InlineNotice>
          ) : null}

          <div className="fy-preset-batch-targets">
            <strong>选择要克隆写入的目标软件</strong>
            <div className="fy-preset-batch-target-list">
              {BATCH_CONFIGURABLE_TARGETS.filter(
                (item) => item.id !== cloneSource,
              ).map((item) => {
                const blocked = Boolean(effectiveBlockedTargets[item.id]);
                return (
                  <label key={item.id} className="fy-preset-batch-target-row">
                    <Checkbox
                      checked={!blocked && cloneDestinations.includes(item.id)}
                      disabled={blocked || busy}
                      onCheckedChange={(checked) => {
                        if (blocked) return;
                        resetActionState();
                        setCloneDestinations((prev) =>
                          checked
                            ? prev.includes(item.id)
                              ? prev
                              : [...prev, item.id]
                            : prev.filter((id) => id !== item.id),
                        );
                      }}
                      label={item.label}
                    />
                    <span className="fy-preset-batch-target-name">
                      {item.label}
                    </span>
                    {blocked ? (
                      <Badge tone="warning">待核对，已暂停写入</Badge>
                    ) : null}
                  </label>
                );
              })}
            </div>
          </div>

          <div className="fy-model-health-overrides">
            <label className="fy-models-field">
              <span>目标模型 ID（留空则沿用来源模型）</span>
              <Input
                value={cloneModelOverride}
                onChange={(e) => {
                  setCloneModelOverride(e.target.value);
                  resetActionState();
                }}
                placeholder={activeCloneSnapshot?.modelId ?? "例如 gpt-5.4"}
              />
            </label>
            {cloneSource !== "claude" &&
            cloneDestinations.includes("claude") ? (
              <label className="fy-models-field">
                <span>Claude 专用地址（选填，留空则自动匹配）</span>
                <Input
                  value={cloneClaudeUrlOverride}
                  onChange={(e) => {
                    setCloneClaudeUrlOverride(e.target.value);
                    resetActionState();
                  }}
                  placeholder="https://gateway.example/anthropic"
                />
              </label>
            ) : null}
          </div>

          {busy ? (
            <div className="fy-models-loading">
              <Spinner label="正在处理克隆配置" />
              <span>正在处理所选应用…</span>
            </div>
          ) : null}
          {hasBlockedTargets ? (
            <InlineNotice tone="error">
              <div>
                <strong>以下应用状态待确认或恢复未完成，已暂停写入：</strong>
                <ul>
                  {blockedRecordList.map((record) => {
                    const recheck = recheckResults?.find(
                      (item) => item.target === record.target,
                    );
                    return (
                      <li key={record.target}>
                        <strong>{TARGET_LABEL_MAP[record.target]}</strong> ·{" "}
                        {record.outcome === "rollback_failed"
                          ? "恢复失败"
                          : "结果待确认"}
                        {recheck && !recheck.ok ? ` · ${recheck.message}` : ""}
                        {recheck?.requiresExplicitConfirm ? (
                          <Button
                            disabled={busy}
                            onClick={() =>
                              handleConfirmDivergentHealthTarget(record.target)
                            }
                          >
                            已核对 {TARGET_LABEL_MAP[record.target]}，解除限制
                          </Button>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              </div>
            </InlineNotice>
          ) : null}
          {clonePreviewDrifted ? (
            <InlineNotice tone="warning">
              检测到配置状态已变化（版本漂移），原克隆预览已失效，请重新点击「预览克隆范围」后再确认写入。
            </InlineNotice>
          ) : null}
          {error ? <InlineNotice tone="error">{error}</InlineNotice> : null}

          {activePreview &&
          activePreview.view === "clone" &&
          cloneFieldAnalysis ? (
            <ModelClonePreview
              plans={cloneFieldAnalysis.plans}
              hasLossyChanges={cloneFieldAnalysis.hasLossyChanges}
              lossyConfirmed={lossyCloneConfirmed}
              onLossyConfirmedChange={setLossyCloneConfirmed}
              disabled={busy}
            />
          ) : null}

          {outcomeEntries ? (
            <section className="fy-preset-batch-outcomes" aria-label="克隆结果">
              <strong>执行结果</strong>
              <ul>
                {outcomeEntries.map(({ outcome, view: itemView }) => (
                  <li
                    key={outcome.target}
                    className="fy-preset-batch-outcome-row"
                  >
                    <Badge tone={itemView.badgeTone}>
                      {itemView.badgeLabel}
                    </Badge>
                    <strong>{TARGET_LABEL_MAP[outcome.target]}</strong>
                    <span>
                      {itemView.summary}
                      {itemView.blocksRetry && outcome.paths.length > 0
                        ? `（受影响文件：${outcome.paths.join(" , ")}）`
                        : ""}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
        </div>
      ) : (
        <div className="fy-preset-batch-body">
          <label className="fy-models-field">
            <strong>1. 粘贴新的 API Key</strong>
            <Input
              type="password"
              value={rotateApiKey}
              onChange={(e) => {
                setRotateKeyRevision((value) => value + 1);
                setRotateApiKey(e.target.value);
                resetActionState();
              }}
              placeholder="粘贴新的 API Key"
              autoComplete="off"
            />
          </label>

          <div className="fy-preset-batch-targets">
            <strong>2. 勾选要同步更换 Key 的软件</strong>
            {rotatableTargets.length === 0 ? (
              <InlineNotice tone="info">
                当前没有可轮换 API Key 的自定义配置。
              </InlineNotice>
            ) : (
              <div className="fy-preset-batch-target-list">
                {rotatableTargets.map((item) => {
                  const blocked = Boolean(effectiveBlockedTargets[item.target]);
                  return (
                    <label
                      key={item.target}
                      className="fy-preset-batch-target-row"
                    >
                      <Checkbox
                        checked={
                          !blocked && rotateTargets.includes(item.target)
                        }
                        disabled={blocked || busy}
                        onCheckedChange={(checked) => {
                          if (blocked) return;
                          resetActionState();
                          setRotateTargets((prev) =>
                            checked
                              ? prev.includes(item.target)
                                ? prev
                                : [...prev, item.target]
                              : prev.filter((id) => id !== item.target),
                          );
                        }}
                        label={TARGET_LABEL_MAP[item.target]}
                      />
                      <span className="fy-preset-batch-target-name">
                        {TARGET_LABEL_MAP[item.target]}
                      </span>
                      {blocked ? (
                        <Badge tone="warning">待核对，已暂停写入</Badge>
                      ) : null}
                      <code className="fy-preset-batch-target-meta">
                        {item.modelId}
                        {item.endpointHost ? ` · ${item.endpointHost}` : ""}
                      </code>
                    </label>
                  );
                })}
              </div>
            )}
          </div>

          {busy ? (
            <div className="fy-models-loading">
              <Spinner label="正在处理 Key 轮换" />
              <span>正在处理所选应用…</span>
            </div>
          ) : null}
          {hasBlockedTargets ? (
            <InlineNotice tone="error">
              <div>
                <strong>以下应用状态待确认或恢复未完成，已暂停写入：</strong>
                <ul>
                  {blockedRecordList.map((record) => {
                    const recheck = recheckResults?.find(
                      (item) => item.target === record.target,
                    );
                    return (
                      <li key={record.target}>
                        <strong>{TARGET_LABEL_MAP[record.target]}</strong> ·{" "}
                        {record.outcome === "rollback_failed"
                          ? "恢复失败"
                          : "结果待确认"}
                        {recheck && !recheck.ok ? ` · ${recheck.message}` : ""}
                        {recheck?.requiresExplicitConfirm ? (
                          <Button
                            disabled={busy}
                            onClick={() =>
                              handleConfirmDivergentHealthTarget(record.target)
                            }
                          >
                            已核对 {TARGET_LABEL_MAP[record.target]}，解除限制
                          </Button>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              </div>
            </InlineNotice>
          ) : null}
          {error ? <InlineNotice tone="error">{error}</InlineNotice> : null}

          {activePreview && activePreview.view === "rotate" ? (
            <section className="fy-preset-batch-preview" aria-label="轮换预览">
              <strong>即将更新密钥的配置文件</strong>
              <p className="fy-preset-batch-paths">
                仅替换对应供应商的 API
                Key，完整保留原有模型、服务地址、聊天记录及其他手改字段，写入前自动备份。
              </p>
              <ul>
                {activePreview.items.map((item) => (
                  <li key={item.target}>
                    <div>
                      <strong>{TARGET_LABEL_MAP[item.target]}</strong> ·
                      保留模型 <code>{item.modelId}</code> · 地址{" "}
                      <code>{item.baseUrl}</code>
                    </div>
                    {item.paths.length > 0 ? (
                      <div className="fy-preset-batch-paths">
                        文件：{item.paths.join(" , ")}
                      </div>
                    ) : null}
                    {item.warning ? (
                      <InlineNotice tone="warning">{item.warning}</InlineNotice>
                    ) : null}
                  </li>
                ))}
              </ul>
            </section>
          ) : null}

          {outcomeEntries ? (
            <section className="fy-preset-batch-outcomes" aria-label="轮换结果">
              <strong>执行结果</strong>
              <ul>
                {outcomeEntries.map(({ outcome, view: itemView }) => (
                  <li
                    key={outcome.target}
                    className="fy-preset-batch-outcome-row"
                  >
                    <Badge tone={itemView.badgeTone}>
                      {itemView.badgeLabel}
                    </Badge>
                    <strong>{TARGET_LABEL_MAP[outcome.target]}</strong>
                    <span>
                      {itemView.summary}
                      {itemView.blocksRetry && outcome.paths.length > 0
                        ? `（受影响文件：${outcome.paths.join(" , ")}）`
                        : ""}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
        </div>
      )}
    </Dialog>
  );
}
