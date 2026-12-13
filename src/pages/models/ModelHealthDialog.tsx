import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import {
  BATCH_CONFIGURABLE_TARGETS,
  type SaveCustomGatewayTemplateRequest,
} from "../../domain/configuration/presets/desktopPresetTemplates";
import type { AgentInstallReadiness } from "../../shared/features/agent-install-readiness";
import { getUndoEpochSnapshot } from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import {
  computeHeaderProjectionDigest,
  describeHeaderProjection,
  hasBlockingHeaderProjection,
  isClonePreviewExpiredError,
  isValidBatchPreviewId,
} from "../../shared/features/models";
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
  computePreviewItemsDigest,
  describePreviewChanges,
  sanitizeDisplayWarning,
  sanitizeUrlForDisplay,
} from "./cloneFieldPlan";
import { savedProbeHeaderErrorTitle } from "./customHeadersState";
import { ModelClonePreview } from "./ModelClonePreview";
import {
  filterEligibleCloneDestinations,
  formatHealthOutcomeDisplay,
  hasIneligibleCloneTargets,
  isReadinessQueryStateEligible,
} from "./ModelCloneReadiness";
import { formatSavedProbeFailureMessage } from "./probePresentation";
import {
  BATCH_TARGET_AGENT_ID,
  evaluateTargetInstallReadiness,
  type TargetInstallReadinessView,
} from "./SourceSetupDialog";
import {
  describeBatchTargetOutcome,
  mergeBatchOutcomes,
  reconcileBatchOutcomes,
  type BatchTargetOutcomeView,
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

type BoundHealthPreview =
  | {
      readonly view: "clone";
      readonly previewId: string;
      readonly confirmationKey: string;
      readonly baseDraftSignature: string;
      readonly overviewFingerprint: string;
      readonly sourceTarget: BatchSetupTargetId;
      readonly targets: readonly BatchSetupTargetId[];
      readonly items: readonly BatchProviderPreviewItem[];
      readonly isRetry: boolean;
      readonly retryChanges: readonly string[];
      readonly hasUnready: boolean;
      readonly hasHeaderBlock: boolean;
    }
  | {
      readonly view: "rotate";
      readonly confirmationKey: string;
      readonly baseDraftSignature: string;
      readonly overviewFingerprint: string;
      readonly targets: readonly BatchSetupTargetId[];
      readonly items: readonly BatchProviderPreviewItem[];
      readonly isRetry: boolean;
      readonly retryChanges: readonly string[];
      readonly hasUnready: boolean;
      readonly hasHeaderBlock: boolean;
    };

interface LastAppliedPreview {
  readonly view: "clone" | "rotate";
  readonly sourceTarget?: BatchSetupTargetId;
  readonly overviewFingerprint: string;
  readonly items: readonly BatchProviderPreviewItem[];
}

function buildCloneSignature(
  source: BatchSetupTargetId | null,
  destinations: readonly BatchSetupTargetId[],
  selectionRevision: number,
  modelOverride: string,
  claudeUrlOverride: string,
): string {
  return `${source ?? ""}::${selectionRevision}::${destinations.join(",")}::${modelOverride.trim()}::${claudeUrlOverride.trim()}`;
}

function buildRotateSignature(
  keyRevision: number,
  targets: readonly BatchSetupTargetId[],
): string {
  return `${keyRevision}::${targets.join(",")}`;
}

function dedupTargetIds(
  targets: readonly BatchSetupTargetId[],
): BatchSetupTargetId[] {
  return [...new Set(targets)];
}

function previewMatchesRequestedTargets(
  requested: readonly BatchSetupTargetId[],
  items: readonly BatchProviderPreviewItem[],
): boolean {
  if (requested.length === 0 || items.length !== requested.length) return false;
  const requestedSet = new Set<BatchSetupTargetId>(requested);
  if (requestedSet.size !== requested.length) return false;
  const seen = new Set<BatchSetupTargetId>();
  for (const item of items) {
    if (!requestedSet.has(item.target) || seen.has(item.target)) return false;
    seen.add(item.target);
  }
  return seen.size === requestedSet.size;
}

function isSafeRetryableOutcome(view: BatchTargetOutcomeView): boolean {
  if (view.blocksRetry || !view.canRetry || view.confirmed) {
    return false;
  }
  return (
    view.effectiveOutcome === "not_written" ||
    view.effectiveOutcome === "rollback_verified"
  );
}

function synthesizeUnknownOutcomes(
  targets: readonly BatchSetupTargetId[],
): BatchTargetOutcome[] {
  return targets.map((target) => ({
    target,
    status: "failed",
    message: "",
    paths: [],
    receipt: {
      targetId: target,
      stage: "Readback",
      reason: "readback_failed",
      outcome: "unknown",
      beforeRevision: "unversioned",
    },
  }));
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

  const readinessQueries = useQueries({
    queries: BATCH_CONFIGURABLE_TARGETS.map((item) => {
      const agentId = BATCH_TARGET_AGENT_ID[item.id];
      return {
        queryKey: featureKeys.agentInstallReadiness(agentId),
        queryFn: () => ports.agentInstallReadiness.get(agentId),
        enabled: open,
        retry: false,
      };
    }),
  });

  const readinessByTarget = useMemo(() => {
    const entries = BATCH_CONFIGURABLE_TARGETS.map((item, index) => {
      const query = readinessQueries[index];
      const agentId = BATCH_TARGET_AGENT_ID[item.id];
      return [
        item.id,
        evaluateTargetInstallReadiness(agentId, {
          isPending: query?.isPending ?? true,
          isError: query?.isError ?? false,
          data: query?.data,
        }),
      ] as const;
    });
    return Object.fromEntries(entries) as Record<
      BatchSetupTargetId,
      TargetInstallReadinessView
    >;
  }, [readinessQueries]);

  const [view, setView] = useState<DialogView>("overview");
  const [previousOpen, setPreviousOpen] = useState(open);
  const [confirmingProbeAll, setConfirmingProbeAll] = useState(false);
  const [confirmedPreviewKey, setConfirmedPreviewKey] = useState<string | null>(
    null,
  );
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
  // Never pre-check clone destinations; users must explicitly select confirmed installed targets.
  const [cloneDestinations, setCloneDestinations] = useState<
    BatchSetupTargetId[]
  >([]);
  const [cloneSelectionRevision, setCloneSelectionRevision] = useState(0);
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
  const [previewBusy, setPreviewBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [recheckBusy, setRecheckBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const previewGenRef = useRef(0);
  const activePreviewGenRef = useRef<number | null>(null);
  const sessionGenRef = useRef(0);
  const consumedClonePreviewIdsRef = useRef<Set<string>>(new Set());
  const lastActiveClonePreviewIdRef = useRef<string | null>(null);
  const lastAppliedPreviewRef = useRef<LastAppliedPreview | null>(null);
  const writeLockRef = useRef(false);
  const mountedRef = useRef(true);

  if (previousOpen !== open) {
    setPreviousOpen(open);
    if (!open) {
      setCloneSource(null);
      setCloneDestinations([]);
      setCloneSelectionRevision((value) => value + 1);
      setCloneModelOverride("");
      setCloneClaudeUrlOverride("");
      setRotateApiKey("");
      setRotateKeyRevision((value) => value + 1);
      setView("overview");
      setPreviewBusy(false);
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setConfirmingProbeAll(false);
      setError(null);
      setOutcomes((prev) => {
        if (!prev) return null;
        const unresolved = prev.filter(
          (item) => describeBatchTargetOutcome(item).blocksRetry,
        );
        return unresolved.length > 0 ? unresolved : null;
      });
    }
  }

  const writing = applying || recheckBusy;
  const busy = previewBusy || writing;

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

  // Readiness can change independently of disabled controls. A failed or
  // delayed install check must drop affected selections and invalidate any
  // in-flight or active preview ticket without restoring them on reinstall.
  const eligibleSelectedDestinations = filterEligibleCloneDestinations(
    cloneDestinations,
    cloneSource,
    readinessByTarget,
  );
  const hasIneligibleCloneSelection =
    eligibleSelectedDestinations.length !== cloneDestinations.length;
  const hasIneligibleClonePreview =
    previewState?.view === "clone" &&
    hasIneligibleCloneTargets(
      previewState.targets,
      cloneSource,
      readinessByTarget,
    );
  if (hasIneligibleCloneSelection || hasIneligibleClonePreview) {
    if (hasIneligibleCloneSelection) {
      setCloneDestinations(eligibleSelectedDestinations);
    }
    setCloneSelectionRevision((value) => value + 1);
    setPreviewBusy(false);
    setPreviewState(null);
    setConfirmedPreviewKey(null);
  }

  const cloneCandidateTargets = useMemo(
    () => BATCH_CONFIGURABLE_TARGETS.filter((item) => item.id !== cloneSource),
    [cloneSource],
  );
  const anyCloneTargetChecking = cloneCandidateTargets.some(
    (item) => readinessByTarget[item.id].status === "checking",
  );
  const eligibleCloneTargetCount = cloneCandidateTargets.filter(
    (item) =>
      readinessByTarget[item.id].eligible && !effectiveBlockedTargets[item.id],
  ).length;

  const activeCloneDestinations = useMemo(
    () =>
      filterEligibleCloneDestinations(
        cloneDestinations,
        cloneSource,
        readinessByTarget,
        effectiveBlockedTargets,
      ),
    [
      cloneDestinations,
      cloneSource,
      readinessByTarget,
      effectiveBlockedTargets,
    ],
  );
  const activeRotateTargets = useMemo(
    () => rotateTargets.filter((id) => !effectiveBlockedTargets[id]),
    [rotateTargets, effectiveBlockedTargets],
  );

  const cloneSignature = buildCloneSignature(
    cloneSource,
    activeCloneDestinations,
    cloneSelectionRevision,
    cloneModelOverride,
    cloneClaudeUrlOverride,
  );
  const rotateSignature = buildRotateSignature(
    rotateKeyRevision,
    activeRotateTargets,
  );
  const clonePreviewDrifted = Boolean(
    view === "clone" &&
      previewState &&
      previewState.view === "clone" &&
      previewState.sourceTarget === cloneSource &&
      previewState.baseDraftSignature === cloneSignature &&
      previewState.overviewFingerprint !== overviewFingerprint,
  );
  const rotatePreviewDrifted = Boolean(
    view === "rotate" &&
      previewState &&
      previewState.view === "rotate" &&
      previewState.baseDraftSignature === rotateSignature &&
      previewState.overviewFingerprint !== overviewFingerprint,
  );
  const activePreview =
    previewState &&
    ((view === "clone" &&
      previewState.view === "clone" &&
      previewState.sourceTarget === cloneSource &&
      previewState.baseDraftSignature === cloneSignature &&
      previewState.overviewFingerprint === overviewFingerprint) ||
      (view === "rotate" &&
        previewState.view === "rotate" &&
        previewState.baseDraftSignature === rotateSignature &&
        previewState.overviewFingerprint === overviewFingerprint))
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
  const isPreviewConfirmed =
    activePreview !== null &&
    confirmedPreviewKey === activePreview.confirmationKey;
  const cloneRequiresExplicitConfirm = Boolean(
    activePreview?.view === "clone" &&
      (Boolean(cloneFieldAnalysis?.hasLossyChanges) || activePreview.isRetry),
  );
  const rotateRequiresExplicitConfirm = Boolean(
    activePreview?.view === "rotate" &&
      activePreview.isRetry &&
      activePreview.retryChanges.length > 0,
  );

  const latestViewRef = useRef<DialogView>(view);
  const latestOverviewFingerprintRef = useRef(overviewFingerprint);
  const latestBlockedTargetsRef = useRef<BlockedWriteMap>(
    effectiveBlockedTargets,
  );
  const latestOutcomesRef = useRef<BatchTargetOutcome[] | null>(outcomes);
  const latestRotateKeyRevisionRef = useRef(rotateKeyRevision);
  const latestCloneSourceRef = useRef<BatchSetupTargetId | null>(cloneSource);
  const latestCloneSelectionRevisionRef = useRef(cloneSelectionRevision);
  const latestReadinessByTargetRef = useRef(readinessByTarget);

  useLayoutEffect(() => {
    latestViewRef.current = view;
    latestOverviewFingerprintRef.current = overviewFingerprint;
    latestBlockedTargetsRef.current = effectiveBlockedTargets;
    latestOutcomesRef.current = outcomes;
    latestRotateKeyRevisionRef.current = rotateKeyRevision;
    latestCloneSourceRef.current = cloneSource;
    latestReadinessByTargetRef.current = readinessByTarget;

    if (latestCloneSelectionRevisionRef.current !== cloneSelectionRevision) {
      latestCloneSelectionRevisionRef.current = cloneSelectionRevision;
      if (lastActiveClonePreviewIdRef.current !== null) {
        consumedClonePreviewIdsRef.current.add(
          lastActiveClonePreviewIdRef.current,
        );
        lastActiveClonePreviewIdRef.current = null;
      }
      previewGenRef.current += 1;
      activePreviewGenRef.current = null;
    }

    if (!open) {
      sessionGenRef.current += 1;
      previewGenRef.current += 1;
      activePreviewGenRef.current = null;
      lastAppliedPreviewRef.current = null;
      lastActiveClonePreviewIdRef.current = null;
    } else if (activePreview?.view === "clone") {
      lastActiveClonePreviewIdRef.current = activePreview.previewId;
    } else if (previewState === null) {
      lastActiveClonePreviewIdRef.current = null;
    }
  }, [
    open,
    view,
    overviewFingerprint,
    effectiveBlockedTargets,
    outcomes,
    rotateKeyRevision,
    cloneSource,
    cloneSelectionRevision,
    readinessByTarget,
    activePreview,
    previewState,
  ]);

  const isLiveTargetReadinessEligible = (target: BatchSetupTargetId) => {
    const agentId = BATCH_TARGET_AGENT_ID[target];
    const queryState = queryClient.getQueryState<AgentInstallReadiness>(
      featureKeys.agentInstallReadiness(agentId),
    );
    return (
      latestReadinessByTargetRef.current[target].eligible &&
      isReadinessQueryStateEligible(agentId, queryState)
    );
  };

  const recordBlockedTargets = (records: readonly BlockedWriteRecord[]) => {
    if (records.length === 0) return;
    const epoch = getUndoEpochSnapshot();
    const enriched = records.map((record) => ({
      ...record,
      undoEpochAtBlock: record.undoEpochAtBlock ?? epoch,
    }));
    if (mountedRef.current) {
      setLocalBlockedTargets((prev) => {
        const next: BlockedWriteMap = { ...prev };
        for (const item of enriched) {
          next[item.target] = item;
        }
        return next;
      });
    }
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

  const resetActionState = (options?: { clearLastApplied?: boolean }) => {
    previewGenRef.current += 1;
    activePreviewGenRef.current = null;
    setPreviewBusy(false);
    setPreviewState(null);
    setConfirmedPreviewKey(null);
    setConfirmingProbeAll(false);
    setError(null);
    if (options?.clearLastApplied) {
      lastAppliedPreviewRef.current = null;
    }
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
        !mountedRef.current ||
        probeGenRef.current !== gen ||
        latestScopeKeysRef.current[snapshot.target] !== scopeKey
      ) {
        return;
      }
      setProbeMap((prev) => ({
        ...prev,
        [snapshot.target]: { scopeKey, status: "done", result },
      }));
    } catch (cause) {
      if (
        !mountedRef.current ||
        probeGenRef.current !== gen ||
        latestScopeKeysRef.current[snapshot.target] !== scopeKey
      ) {
        return;
      }
      const reason =
        snapshot.target === "codex"
          ? savedProbeHeaderErrorTitle(cause)
          : undefined;
      setProbeMap((prev) => ({
        ...prev,
        [snapshot.target]: {
          scopeKey,
          status: "error",
          error: reason ?? "测速请求失败",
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
          while (
            queue.length > 0 &&
            mountedRef.current &&
            probeGenRef.current === gen
          ) {
            const next = queue.shift();
            if (next) await probeSingle(next, gen);
          }
        },
      );
      await Promise.all(workers);
    } finally {
      if (mountedRef.current && probeGenRef.current === gen) {
        setProbingAll(false);
      }
    }
  };

  const clearCloneDraftSelection = (options?: { clearSource?: boolean }) => {
    if (options?.clearSource) {
      setCloneSource(null);
    }
    setCloneDestinations([]);
    setCloneSelectionRevision((value) => value + 1);
    setCloneModelOverride("");
    setCloneClaudeUrlOverride("");
  };

  const openCloneFlow = (source: TargetModelSnapshot) => {
    sessionGenRef.current += 1;
    resetActionState({ clearLastApplied: true });
    setCloneSource(source.target);
    // Never pre-check targets; require explicit selection of confirmed installed targets.
    setCloneDestinations([]);
    setCloneSelectionRevision((value) => value + 1);
    setCloneModelOverride("");
    setCloneClaudeUrlOverride("");
    setView("clone");
  };

  const openRotateFlow = (anchor?: TargetModelSnapshot) => {
    sessionGenRef.current += 1;
    resetActionState({ clearLastApplied: true });
    clearCloneDraftSelection();
    setRotateApiKey("");
    setRotateKeyRevision((value) => value + 1);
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

  const buildClonePayload = (
    overrideTargets?: readonly BatchSetupTargetId[],
  ) => {
    if (!cloneSource) return null;
    const destinationTargets = [...(overrideTargets ?? cloneDestinations)];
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
    setRecheckBusy(true);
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
      activePreviewGenRef.current = null;
      setPreviewBusy(false);
      setPreviewState(null);
      setConfirmedPreviewKey(null);
    } finally {
      if (mountedRef.current) setRecheckBusy(false);
    }
  };

  const handleConfirmDivergentHealthTarget = (target: BlockedModelTargetId) => {
    releaseBlockedTargets([target]);
    setRecheckResults((prev) =>
      prev ? prev.filter((item) => item.target !== target) : null,
    );
  };

  const handlePreviewClone = async (
    overrideTargets?: readonly BatchSetupTargetId[],
  ) => {
    if (writeLockRef.current || writing) return;
    if (!cloneSource || !activeCloneSnapshot?.canCloneSource) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError(
        "当前来源配置不可克隆（可能已切换为官方订阅或缺少可用凭据），请返回总览重新选择。",
      );
      return;
    }
    const isRetry = Boolean(overrideTargets);
    const outcomeViewByTarget = new Map<
      BatchSetupTargetId,
      BatchTargetOutcomeView
    >(
      (latestOutcomesRef.current ?? []).map((item) => [
        item.target,
        describeBatchTargetOutcome(item),
      ]),
    );
    const reqTargets = dedupTargetIds(
      overrideTargets ?? activeCloneDestinations,
    ).filter((id) => {
      if (
        id === cloneSource ||
        effectiveBlockedTargets[id] ||
        !readinessByTarget[id].eligible ||
        !isLiveTargetReadinessEligible(id)
      ) {
        return false;
      }
      if (isRetry) {
        const outcomeView = outcomeViewByTarget.get(id);
        return Boolean(outcomeView && isSafeRetryableOutcome(outcomeView));
      }
      return true;
    });
    const payload = buildClonePayload(reqTargets);
    if (!payload || payload.destinationTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选目标处于待核对状态，请先重新检查或选择其他已确认安装的应用。"
          : isRetry
            ? "当前没有已确认安装且可安全重试的失败项。"
            : "请至少勾选 1 个已确认安装且可配置的应用",
      );
      return;
    }
    if (isRetry) {
      setCloneDestinations([...reqTargets]);
    }
    const reqGen = ++previewGenRef.current;
    const reqSelectionRev = cloneSelectionRevision;
    const reqSig = buildCloneSignature(
      cloneSource,
      reqTargets,
      reqSelectionRev,
      cloneModelOverride,
      cloneClaudeUrlOverride,
    );
    const reqFingerprint = overviewFingerprint;
    const reqSource = cloneSource;
    activePreviewGenRef.current = reqGen;
    setPreviewBusy(true);
    setPreviewState(null);
    setConfirmedPreviewKey(null);
    setError(null);
    const isCurrent = () =>
      mountedRef.current &&
      previewGenRef.current === reqGen &&
      latestViewRef.current === "clone" &&
      latestCloneSourceRef.current === reqSource &&
      latestCloneSelectionRevisionRef.current === reqSelectionRev &&
      reqTargets.every(
        (id) =>
          !latestBlockedTargetsRef.current[id] &&
          isLiveTargetReadinessEligible(id),
      );
    try {
      const result = await ports.providers.previewCloneModelConfig(payload);
      if (!isCurrent()) return;
      if (latestOverviewFingerprintRef.current !== reqFingerprint) {
        setPreviewState(null);
        setError(
          "检测到配置状态在预览期间发生变化，原预览已丢弃，请重新点击「预览克隆范围」。",
        );
        return;
      }
      if (
        !isValidBatchPreviewId(result.previewId) ||
        consumedClonePreviewIdsRef.current.has(result.previewId)
      ) {
        setPreviewState(null);
        setConfirmedPreviewKey(null);
        setError(
          "克隆预览标识缺失或无效，无法继续写入，请重新点击「预览克隆范围」。",
        );
        return;
      }
      if (!previewMatchesRequestedTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError(
          "克隆预览返回的目标与所选范围不一致，已拒绝继续写入，请重新预览。",
        );
        return;
      }
      const prevApplied =
        isRetry &&
        lastAppliedPreviewRef.current?.view === "clone" &&
        lastAppliedPreviewRef.current.sourceTarget === reqSource
          ? lastAppliedPreviewRef.current
          : null;
      const retryChanges = prevApplied
        ? describePreviewChanges(
            prevApplied.items,
            result.items,
            TARGET_LABEL_MAP,
            prevApplied.overviewFingerprint !== reqFingerprint,
          )
        : [];
      if (prevApplied) {
        const prevByTarget = new Map(
          prevApplied.items.map((item) => [item.target, item]),
        );
        for (const item of result.items) {
          const prevItem = prevByTarget.get(item.target);
          if (
            prevItem &&
            computeHeaderProjectionDigest(prevItem.headers) !==
              computeHeaderProjectionDigest(item.headers)
          ) {
            retryChanges.push(
              `${TARGET_LABEL_MAP[item.target]}：自定义请求头核对状态较上次预览已变化`,
            );
          }
        }
      }
      const hasHeaderBlock = result.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      );
      const headerDigest = result.items
        .map(
          (item) =>
            `${item.target}:${computeHeaderProjectionDigest(item.headers)}`,
        )
        .join(";");
      const confirmationKey = [
        "clone",
        String(reqGen),
        result.previewId,
        reqSource,
        reqSig,
        reqFingerprint,
        computePreviewItemsDigest(result.items),
        headerDigest,
      ].join("::");
      setPreviewState({
        view: "clone",
        previewId: result.previewId,
        confirmationKey,
        baseDraftSignature: reqSig,
        overviewFingerprint: reqFingerprint,
        sourceTarget: reqSource,
        targets: reqTargets,
        items: result.items,
        isRetry,
        retryChanges,
        hasUnready: hasHeaderBlock || result.items.some((item) => !item.ready),
        hasHeaderBlock,
      });
    } catch {
      if (!isCurrent()) return;
      setPreviewState(null);
      setError("无法生成克隆预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && activePreviewGenRef.current === reqGen) {
        activePreviewGenRef.current = null;
        setPreviewBusy(false);
      }
    }
  };

  const handleApplyClone = async () => {
    if (writeLockRef.current || busy) return;
    if (!cloneSource || !activeCloneSnapshot?.canCloneSource) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError(
        "当前来源配置不可克隆（可能已切换为官方订阅或缺少可用凭据），请返回总览重新选择。",
      );
      return;
    }
    if (!activePreview || activePreview.view !== "clone") {
      setError("配置已变更或尚未预览，请先点击“预览克隆范围”。");
      return;
    }
    if (
      !isValidBatchPreviewId(activePreview.previewId) ||
      consumedClonePreviewIdsRef.current.has(activePreview.previewId)
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("克隆预览标识缺失或已失效，请重新点击「预览克隆范围」。");
      return;
    }
    if (
      activePreview.sourceTarget !== cloneSource ||
      activePreview.baseDraftSignature !== cloneSignature ||
      activePreview.overviewFingerprint !== overviewFingerprint
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("配置、来源或目标已变化，请重新预览后再确认写入。");
      return;
    }
    if (
      activePreview.targets.some((id) => Boolean(effectiveBlockedTargets[id]))
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("当前预览包含待核对阻断的应用，请先完成重新检查后重新预览。");
      return;
    }
    if (
      activePreview.targets.some(
        (id) =>
          id === cloneSource ||
          !readinessByTarget[id].eligible ||
          !isLiveTargetReadinessEligible(id),
      )
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError(
        "当前预览包含未确认安装或暂不可配置的应用，已拒绝写入，请重新预览。",
      );
      return;
    }
    if (
      !previewMatchesRequestedTargets(
        activePreview.targets,
        activePreview.items,
      )
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("克隆预览与所选目标不一致，已拒绝写入，请重新预览。");
      return;
    }
    if (
      activePreview.hasHeaderBlock ||
      activePreview.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      )
    ) {
      setError(
        "来源或目标存在需单独核对的自定义请求头，已禁止克隆写入，请取消勾选受影响目标或前往单端模型设置单独处理。",
      );
      return;
    }
    if (
      activePreview.hasUnready ||
      activePreview.items.some((item) => !item.ready)
    ) {
      setError("存在未就绪目标，请先处理预览提示或取消勾选后重新预览。");
      return;
    }
    if (
      cloneRequiresExplicitConfirm &&
      confirmedPreviewKey !== activePreview.confirmationKey
    ) {
      setError("请先核对最新预览中的变更范围并勾选确认后再写入。");
      return;
    }
    if (activePreview.isRetry && latestOutcomesRef.current) {
      const outcomeViewByTarget = new Map<
        BatchSetupTargetId,
        BatchTargetOutcomeView
      >(
        latestOutcomesRef.current.map((item) => [
          item.target,
          describeBatchTargetOutcome(item),
        ]),
      );
      if (
        activePreview.targets.some((id) => {
          const entry = outcomeViewByTarget.get(id);
          return !entry || !isSafeRetryableOutcome(entry);
        })
      ) {
        setPreviewState(null);
        setConfirmedPreviewKey(null);
        setError("重试范围状态已变化，请重新预览失败项后再确认写入。");
        return;
      }
    }

    const submittedPreview = activePreview;
    const submittedPreviewId = submittedPreview.previewId;
    const submittedTargets = [...submittedPreview.targets];
    const payload = buildClonePayload(submittedTargets);
    if (!payload || payload.destinationTargets.length === 0) {
      setError("没有可写入的目标应用");
      return;
    }

    lastAppliedPreviewRef.current = {
      view: "clone",
      sourceTarget: submittedPreview.sourceTarget,
      overviewFingerprint: submittedPreview.overviewFingerprint,
      items: submittedPreview.items,
    };

    // Consume previewId and confirmation immediately before starting IPC write
    consumedClonePreviewIdsRef.current.add(submittedPreviewId);
    previewGenRef.current += 1;
    activePreviewGenRef.current = null;
    setPreviewBusy(false);
    setPreviewState(null);
    setConfirmedPreviewKey(null);

    const applySessionGen = sessionGenRef.current;
    writeLockRef.current = true;
    setApplying(true);
    setError(null);
    try {
      const res = await ports.providers.applyCloneModelConfig(
        payload,
        submittedPreviewId,
      );
      const reconciled = reconcileBatchOutcomes(submittedTargets, res.outcomes);
      const merged = mergeBatchOutcomes(latestOutcomesRef.current, reconciled);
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

      if (mountedRef.current) {
        if (sessionGenRef.current === applySessionGen) {
          setOutcomes(merged);
        }
        setProbeMap((prev) => {
          const next = { ...prev };
          for (const entry of reconciledViews) {
            if (entry.view.confirmed) delete next[entry.outcome.target];
          }
          return next;
        });
      }
      await invalidateModelQueries();
    } catch (err) {
      if (isClonePreviewExpiredError(err)) {
        if (mountedRef.current && sessionGenRef.current === applySessionGen) {
          setError(
            "当前克隆预览已过期或配置已变化，本次未写入，请重新点击「预览克隆范围」并核对后再确认写入。",
          );
        }
        return;
      }
      recordBlockedTargets(
        submittedTargets.map((target) => ({
          target,
          outcome: "unknown",
          stage: "Readback",
          reason: "readback_failed",
        })),
      );
      if (mountedRef.current && sessionGenRef.current === applySessionGen) {
        setOutcomes(
          mergeBatchOutcomes(
            latestOutcomesRef.current,
            synthesizeUnknownOutcomes(submittedTargets),
          ),
        );
        setError(
          "克隆写入结果待确认，已暂停继续写入，请先重新检查受影响应用。",
        );
      }
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setApplying(false);
    }
  };

  const handlePreviewRotate = async (
    overrideTargets?: readonly BatchSetupTargetId[],
  ) => {
    if (writeLockRef.current || writing) return;
    if (!rotateApiKey.trim()) {
      setError("请先粘贴新的 API Key");
      return;
    }
    const isRetry = Boolean(overrideTargets);
    const outcomeViewByTarget = new Map<
      BatchSetupTargetId,
      BatchTargetOutcomeView
    >(
      (latestOutcomesRef.current ?? []).map((item) => [
        item.target,
        describeBatchTargetOutcome(item),
      ]),
    );
    const reqTargets = dedupTargetIds(
      overrideTargets ?? activeRotateTargets,
    ).filter((id) => {
      if (effectiveBlockedTargets[id]) return false;
      if (isRetry) {
        const outcomeView = outcomeViewByTarget.get(id);
        return Boolean(outcomeView && isSafeRetryableOutcome(outcomeView));
      }
      return true;
    });
    if (reqTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选目标处于待核对状态，请先重新检查或选择其他目标。"
          : isRetry
            ? "当前没有可安全重试的失败项。"
            : "请至少勾选 1 个要轮换 Key 的应用",
      );
      return;
    }
    if (isRetry) {
      setRotateTargets([...reqTargets]);
    }
    const reqGen = ++previewGenRef.current;
    const reqKeyRev = rotateKeyRevision;
    const reqSig = buildRotateSignature(reqKeyRev, reqTargets);
    const reqFingerprint = overviewFingerprint;
    activePreviewGenRef.current = reqGen;
    setPreviewBusy(true);
    setPreviewState(null);
    setConfirmedPreviewKey(null);
    setError(null);
    const isCurrent = () =>
      mountedRef.current &&
      previewGenRef.current === reqGen &&
      latestViewRef.current === "rotate" &&
      latestRotateKeyRevisionRef.current === reqKeyRev &&
      reqTargets.every((id) => !latestBlockedTargetsRef.current[id]);
    try {
      const result = await ports.providers.previewApiKeyRotation({
        targets: reqTargets,
      });
      if (!isCurrent()) return;
      if (latestOverviewFingerprintRef.current !== reqFingerprint) {
        setPreviewState(null);
        setError(
          "检测到配置状态在预览期间发生变化，原预览已丢弃，请重新点击「预览轮换范围」。",
        );
        return;
      }
      if (!previewMatchesRequestedTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError(
          "轮换预览返回的目标与所选范围不一致，已拒绝继续写入，请重新预览。",
        );
        return;
      }
      const prevApplied =
        isRetry && lastAppliedPreviewRef.current?.view === "rotate"
          ? lastAppliedPreviewRef.current
          : null;
      const retryChanges = prevApplied
        ? describePreviewChanges(
            prevApplied.items,
            result.items,
            TARGET_LABEL_MAP,
            prevApplied.overviewFingerprint !== reqFingerprint,
          )
        : [];
      const hasHeaderBlock = result.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      );
      const confirmationKey = [
        "rotate",
        String(reqGen),
        reqSig,
        reqFingerprint,
        computePreviewItemsDigest(result.items),
      ].join("::");
      setPreviewState({
        view: "rotate",
        confirmationKey,
        baseDraftSignature: reqSig,
        overviewFingerprint: reqFingerprint,
        targets: reqTargets,
        items: result.items,
        isRetry,
        retryChanges,
        hasUnready: hasHeaderBlock || result.items.some((item) => !item.ready),
        hasHeaderBlock,
      });
    } catch {
      if (!isCurrent()) return;
      setPreviewState(null);
      setError("无法生成轮换预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && activePreviewGenRef.current === reqGen) {
        activePreviewGenRef.current = null;
        setPreviewBusy(false);
      }
    }
  };

  const handleApplyRotate = async () => {
    if (writeLockRef.current || busy) return;
    const trimmedKey = rotateApiKey.trim();
    if (!trimmedKey) {
      setError("请先粘贴新的 API Key");
      return;
    }
    if (!activePreview || activePreview.view !== "rotate") {
      setError("配置已变更或尚未预览，请先点击“预览轮换范围”。");
      return;
    }
    if (
      activePreview.baseDraftSignature !== rotateSignature ||
      activePreview.overviewFingerprint !== overviewFingerprint
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("配置或目标已变化，请重新预览后再确认轮换。");
      return;
    }
    if (
      activePreview.targets.some((id) => Boolean(effectiveBlockedTargets[id]))
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("当前预览包含待核对阻断的应用，请先完成重新检查后重新预览。");
      return;
    }
    if (
      !previewMatchesRequestedTargets(
        activePreview.targets,
        activePreview.items,
      )
    ) {
      setPreviewState(null);
      setConfirmedPreviewKey(null);
      setError("轮换预览与所选目标不一致，已拒绝写入，请重新预览。");
      return;
    }
    if (
      activePreview.hasHeaderBlock ||
      activePreview.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      )
    ) {
      setError(
        "目标存在需单独核对的自定义请求头，已禁止直接写入，请取消勾选受影响应用或前往单端模型设置单独处理。",
      );
      return;
    }
    if (
      activePreview.hasUnready ||
      activePreview.items.some((item) => !item.ready)
    ) {
      setError("存在未就绪目标，请先处理预览提示或取消勾选后重新预览。");
      return;
    }
    if (
      rotateRequiresExplicitConfirm &&
      confirmedPreviewKey !== activePreview.confirmationKey
    ) {
      setError("请先核对最新预览变化并勾选确认后再执行轮换。");
      return;
    }
    if (activePreview.isRetry && latestOutcomesRef.current) {
      const outcomeViewByTarget = new Map<
        BatchSetupTargetId,
        BatchTargetOutcomeView
      >(
        latestOutcomesRef.current.map((item) => [
          item.target,
          describeBatchTargetOutcome(item),
        ]),
      );
      if (
        activePreview.targets.some((id) => {
          const entry = outcomeViewByTarget.get(id);
          return !entry || !isSafeRetryableOutcome(entry);
        })
      ) {
        setPreviewState(null);
        setConfirmedPreviewKey(null);
        setError("重试范围状态已变化，请重新预览失败项后再确认轮换。");
        return;
      }
    }

    const submittedPreview = activePreview;
    const submittedTargets = [...submittedPreview.targets];
    const submittedKeyRevision = rotateKeyRevision;

    lastAppliedPreviewRef.current = {
      view: "rotate",
      overviewFingerprint: submittedPreview.overviewFingerprint,
      items: submittedPreview.items,
    };

    // Consume preview and confirmation immediately before starting IPC write
    previewGenRef.current += 1;
    activePreviewGenRef.current = null;
    setPreviewBusy(false);
    setPreviewState(null);
    setConfirmedPreviewKey(null);

    const applySessionGen = sessionGenRef.current;
    writeLockRef.current = true;
    setApplying(true);
    setError(null);
    try {
      const res = await ports.providers.applyApiKeyRotation({
        apiKey: trimmedKey,
        targets: submittedTargets,
      });
      const reconciled = reconcileBatchOutcomes(submittedTargets, res.outcomes);
      const merged = mergeBatchOutcomes(latestOutcomesRef.current, reconciled);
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

      if (mountedRef.current) {
        if (sessionGenRef.current === applySessionGen) {
          setOutcomes(merged);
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
          res.outcomes.length === submittedTargets.length &&
          reconciledViews.every((entry) => entry.view.confirmed);
        const hasAnyUnresolvedAfterMerge =
          newlyBlocked.length > 0 ||
          Object.values(latestBlockedTargetsRef.current).some(Boolean) ||
          mergedViews.some((entry) => !entry.confirmed);
        if (
          sessionGenRef.current === applySessionGen &&
          latestRotateKeyRevisionRef.current === submittedKeyRevision &&
          exactResponseComplete &&
          !hasAnyUnresolvedAfterMerge
        ) {
          setRotateApiKey("");
        }
      }
      await invalidateModelQueries();
    } catch {
      recordBlockedTargets(
        submittedTargets.map((target) => ({
          target,
          outcome: "unknown",
          stage: "Readback",
          reason: "readback_failed",
        })),
      );
      if (mountedRef.current && sessionGenRef.current === applySessionGen) {
        setOutcomes(
          mergeBatchOutcomes(
            latestOutcomesRef.current,
            synthesizeUnknownOutcomes(submittedTargets),
          ),
        );
        setError(
          "Key 轮换结果待确认，已暂停继续写入，请先重新检查受影响应用。",
        );
      }
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setApplying(false);
    }
  };

  const handleClose = () => {
    sessionGenRef.current += 1;
    clearCloneDraftSelection({ clearSource: true });
    setRotateApiKey("");
    setRotateKeyRevision((value) => value + 1);
    setView("overview");
    resetActionState({ clearLastApplied: true });
    onOpenChange(false);
  };

  const outcomeEntries = useMemo(
    () =>
      outcomes?.map((outcome) => {
        const viewModel = describeBatchTargetOutcome(outcome);
        return {
          outcome,
          view: viewModel,
          display: formatHealthOutcomeDisplay(outcome, viewModel),
        };
      }) ?? null,
    [outcomes],
  );

  const retryableFailedTargets =
    outcomeEntries
      ?.filter(
        (entry) =>
          isSafeRetryableOutcome(entry.view) &&
          !effectiveBlockedTargets[entry.outcome.target] &&
          (view !== "clone" ||
            (entry.outcome.target !== cloneSource &&
              readinessByTarget[entry.outcome.target].eligible)),
      )
      .map((entry) => entry.outcome.target) ?? [];
  const hasPreviewStaleOutcome = Boolean(
    outcomes?.some((item) => item.receipt?.reason === "preview_stale"),
  );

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
      ? "写入前会备份。请到目标软件核对是否采用。"
      : view === "rotate"
        ? "输入新 API Key，批量更新所选软件的密钥并保留各自原有模型与接口地址；配置写入并读回一致不代表目标软件已真实采用。"
        : "默认仅执行本地只读体检；联网测速、跨端克隆与 Key 轮换均需另行手动触发。";

  return (
    <Dialog
      open={open}
      size="wide"
      originRef={originRef}
      onOpenChange={(next) => {
        if (!next) {
          sessionGenRef.current += 1;
          clearCloneDraftSelection({ clearSource: true });
          setRotateApiKey("");
          setRotateKeyRevision((value) => value + 1);
          setView("overview");
          resetActionState({ clearLastApplied: true });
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
                for (const query of readinessQueries) {
                  void query.refetch();
                }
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
              disabled={writing}
              onClick={() => {
                sessionGenRef.current += 1;
                clearCloneDraftSelection();
                setRotateApiKey("");
                setRotateKeyRevision((value) => value + 1);
                setView("overview");
                resetActionState({ clearLastApplied: true });
              }}
            >
              返回总览
            </Button>
            {activePreview ? (
              <>
                {hasBlockedTargets ? (
                  <Button
                    disabled={busy}
                    onClick={() => void handleRecheckBlocked()}
                  >
                    重新检查
                  </Button>
                ) : null}
                <Button disabled={writing} onClick={() => resetActionState()}>
                  返回修改
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={
                    busy ||
                    activePreview.hasUnready ||
                    activePreview.hasHeaderBlock ||
                    (view === "clone" &&
                      cloneRequiresExplicitConfirm &&
                      !isPreviewConfirmed) ||
                    (view === "rotate" &&
                      rotateRequiresExplicitConfirm &&
                      !isPreviewConfirmed)
                  }
                  onClick={() =>
                    void (view === "clone"
                      ? handleApplyClone()
                      : handleApplyRotate())
                  }
                >
                  {applying
                    ? "正在写入…"
                    : view === "clone"
                      ? "确认克隆写入"
                      : "确认一键轮换"}
                </Button>
              </>
            ) : outcomes && retryableFailedTargets.length > 0 ? (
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
                      ? handlePreviewClone(retryableFailedTargets)
                      : handlePreviewRotate(retryableFailedTargets))
                  }
                >
                  {previewBusy
                    ? "正在检查…"
                    : hasPreviewStaleOutcome
                      ? `重新预览 (${retryableFailedTargets.length})`
                      : `重新预览失败项 (${retryableFailedTargets.length})`}
                </Button>
              </>
            ) : hasBlockedTargets ? (
              <Button
                className="fy-control-button-primary"
                disabled={busy}
                onClick={() => void handleRecheckBlocked()}
              >
                重新检查
              </Button>
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={
                  busy ||
                  (view === "clone" && activeCloneDestinations.length === 0)
                }
                onClick={() =>
                  void (view === "clone"
                    ? handlePreviewClone()
                    : handlePreviewRotate())
                }
              >
                {previewBusy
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
          disabled={writing || probingAll}
          onClick={() => {
            sessionGenRef.current += 1;
            clearCloneDraftSelection();
            setRotateApiKey("");
            setRotateKeyRevision((value) => value + 1);
            setView("overview");
            resetActionState({ clearLastApplied: true });
          }}
        >
          只读体检
        </Button>
        <Button
          role="tab"
          aria-selected={view === "clone"}
          className={view === "clone" ? "fy-control-button-primary" : undefined}
          disabled={writing || probingAll || cloneableSources.length === 0}
          onClick={() => {
            const seed = activeCloneSnapshot ?? cloneableSources[0] ?? null;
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
          disabled={writing || probingAll || rotatableTargets.length === 0}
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
                  。预计发起 {probeableTargets.length}{" "}
                  次真实请求，可能产生少量模型用量费用。请点击下方「确认发起测速」后执行。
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
                  「配置已写」仅表示本地配置已保存；「已写回（读回一致）」仅表示文件写回后读回同值，二者均不代表目标软件已真实采用；「接口连通」表示已收到有效接口响应。修改模型后请在目标软件中重启或新建会话验证。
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
                                <span>
                                  {" · "}
                                  {sanitizeDisplayWarning(snapshot.statusNote)}
                                </span>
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
                              {sanitizeDisplayWarning(snapshot.statusNote) ||
                                "尚未配置第三方模型"}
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
            <strong>逐项勾选已确认安装的目标软件</strong>
            {!anyCloneTargetChecking && eligibleCloneTargetCount === 0 ? (
              <InlineNotice tone="info">
                当前暂无已确认安装且可克隆写入的目标软件，已禁止勾选与写入（不会为未安装或状态未知的软件自动预配配置）。
              </InlineNotice>
            ) : null}
            <div className="fy-preset-batch-target-list">
              {cloneCandidateTargets.map((item) => {
                const blocked = Boolean(effectiveBlockedTargets[item.id]);
                const readiness = readinessByTarget[item.id];
                const selectable = !blocked && readiness.eligible;
                return (
                  <label key={item.id} className="fy-preset-batch-target-row">
                    <Checkbox
                      checked={
                        selectable && activeCloneDestinations.includes(item.id)
                      }
                      disabled={!selectable || writing}
                      onCheckedChange={(checked) => {
                        if (!selectable || writing) return;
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
                      <Badge tone="warning">
                        {effectiveBlockedTargets[item.id]?.outcome ===
                        "rollback_failed"
                          ? "恢复失败，已暂停写入"
                          : "结果待确认，已暂停写入"}
                      </Badge>
                    ) : (
                      <Badge tone={readiness.badgeTone}>
                        {readiness.badgeLabel}
                      </Badge>
                    )}
                    {!blocked && readiness.hint ? (
                      <span className="fy-preset-batch-paths">
                        {readiness.hint}
                      </span>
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
                disabled={writing}
                onChange={(e) => {
                  setCloneModelOverride(e.target.value);
                  resetActionState();
                }}
                placeholder={activeCloneSnapshot?.modelId ?? "例如 gpt-5.4"}
              />
            </label>
            {cloneSource !== "claude" &&
            activeCloneDestinations.includes("claude") ? (
              <label className="fy-models-field">
                <span>Claude 专用地址（选填，留空则自动匹配）</span>
                <Input
                  value={cloneClaudeUrlOverride}
                  disabled={writing}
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
            <>
              {activePreview.isRetry ? (
                <InlineNotice
                  tone={
                    activePreview.retryChanges.length > 0 ? "warning" : "info"
                  }
                >
                  <div>
                    <strong>
                      已仅针对 {activePreview.targets.length}{" "}
                      个失败项重新生成最新预览（不含已写回项），前次确认已清除，请核对后再次确认。
                    </strong>
                    {activePreview.retryChanges.length > 0 ? (
                      <ul>
                        {activePreview.retryChanges.map((change) => (
                          <li key={change}>{change}</li>
                        ))}
                      </ul>
                    ) : (
                      <p>
                        与上次预览相比字段未变化，仍需明确再次确认后才可写入。
                      </p>
                    )}
                  </div>
                </InlineNotice>
              ) : null}
              {activePreview.hasUnready ? (
                <InlineNotice tone="warning">
                  {activePreview.hasHeaderBlock
                    ? "来源或目标存在需单独核对的自定义请求头，为防止静默丢失或覆盖已禁止克隆写入；请先取消勾选受影响目标后重新预览，或前往单端模型设置单独核对。"
                    : "存在未就绪目标，请先处理预览中的提示或取消勾选后重新预览。"}
                </InlineNotice>
              ) : null}
              {activePreview.hasHeaderBlock ? (
                <section
                  className="fy-preset-batch-preview"
                  aria-label="自定义请求头安全核对"
                >
                  <strong>自定义请求头安全核对</strong>
                  <ul className="fy-clone-plan-list">
                    {activePreview.items.map((item) => {
                      const headerNotice = describeHeaderProjection(
                        item.headers,
                        {
                          mode: "clone",
                          targetLabel: TARGET_LABEL_MAP[item.target],
                          sourceLabel:
                            TARGET_LABEL_MAP[activePreview.sourceTarget],
                        },
                      );
                      if (!headerNotice) return null;
                      return (
                        <li key={item.target} className="fy-clone-plan-card">
                          <div className="fy-clone-plan-header">
                            <strong>{TARGET_LABEL_MAP[item.target]}</strong>
                            <Badge tone="warning">需单独核对，已禁止写入</Badge>
                          </div>
                          <InlineNotice tone="warning">
                            <div>
                              <strong>{headerNotice.title}</strong>
                              <p className="fy-preset-batch-paths">
                                {headerNotice.affectedScope}
                              </p>
                              <p>{headerNotice.summary}</p>
                              {headerNotice.rows.length > 0 ? (
                                <ul
                                  aria-label={`${TARGET_LABEL_MAP[item.target]} 自定义请求头核对项`}
                                >
                                  {headerNotice.rows.map((row) => (
                                    <li key={row.key}>
                                      <span>{row.sideLabel}</span> ·{" "}
                                      {row.redacted ? (
                                        <span>{row.displayName}</span>
                                      ) : (
                                        <code>{row.displayName}</code>
                                      )}{" "}
                                      · {row.kindLabel}
                                      {row.sensitive
                                        ? " · 敏感项（不展示值）"
                                        : ""}
                                      {" · "}
                                      {row.actionLabel}
                                      {row.reasonLabel
                                        ? `（${row.reasonLabel}）`
                                        : ""}
                                    </li>
                                  ))}
                                </ul>
                              ) : null}
                              <p className="fy-preset-batch-paths">
                                {headerNotice.nextStep}
                              </p>
                            </div>
                          </InlineNotice>
                        </li>
                      );
                    })}
                  </ul>
                </section>
              ) : null}
              <ModelClonePreview
                plans={cloneFieldAnalysis.plans}
                hasLossyChanges={
                  cloneRequiresExplicitConfirm && !activePreview.hasHeaderBlock
                }
                lossyConfirmed={isPreviewConfirmed}
                onLossyConfirmedChange={(checked) =>
                  setConfirmedPreviewKey(
                    checked ? activePreview.confirmationKey : null,
                  )
                }
                disabled={busy || activePreview.hasHeaderBlock}
              />
            </>
          ) : null}

          {outcomeEntries ? (
            <section className="fy-preset-batch-outcomes" aria-label="克隆结果">
              <strong>执行结果</strong>
              <ul>
                {outcomeEntries.map(({ outcome, view: itemView, display }) => (
                  <li
                    key={outcome.target}
                    className="fy-preset-batch-outcome-row"
                  >
                    <Badge tone={display.badgeTone}>{display.badgeLabel}</Badge>
                    <strong>{TARGET_LABEL_MAP[outcome.target]}</strong>
                    <span>
                      {display.summary}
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
              disabled={writing}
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
                        disabled={blocked || writing}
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
          {rotatePreviewDrifted ? (
            <InlineNotice tone="warning">
              检测到配置状态已变化（版本漂移），原轮换预览已失效，请重新点击「预览轮换范围」后再确认写入。
            </InlineNotice>
          ) : null}
          {error ? <InlineNotice tone="error">{error}</InlineNotice> : null}

          {activePreview && activePreview.view === "rotate" ? (
            <section className="fy-preset-batch-preview" aria-label="轮换预览">
              <strong>即将更新密钥的配置文件</strong>
              <p className="fy-preset-batch-paths">
                仅替换对应供应商的 API
                Key，完整保留原有模型、服务地址、聊天记录及其他手改字段，写入前自动备份；配置写入并读回一致不等于目标软件已真实采用。
              </p>
              {activePreview.isRetry ? (
                <InlineNotice
                  tone={
                    activePreview.retryChanges.length > 0 ? "warning" : "info"
                  }
                >
                  <div>
                    <strong>
                      已仅针对 {activePreview.targets.length}{" "}
                      个失败项重新生成最新预览（不含已写回项），前次确认已清除，请核对后再次确认。
                    </strong>
                    {activePreview.retryChanges.length > 0 ? (
                      <ul>
                        {activePreview.retryChanges.map((change) => (
                          <li key={change}>{change}</li>
                        ))}
                      </ul>
                    ) : (
                      <p>
                        与上次预览相比字段未变化，仍需明确再次确认后才可写入。
                      </p>
                    )}
                  </div>
                </InlineNotice>
              ) : null}
              {activePreview.hasUnready ? (
                <InlineNotice tone="warning">
                  存在未就绪目标，请先处理预览中的提示或取消勾选后重新预览。
                </InlineNotice>
              ) : null}
              <ul>
                {activePreview.items.map((item) => {
                  const safeWarning = sanitizeDisplayWarning(item.warning);
                  const headerNotice = describeHeaderProjection(item.headers, {
                    mode: "batch",
                    targetLabel: TARGET_LABEL_MAP[item.target],
                  });
                  return (
                    <li key={item.target}>
                      <div>
                        <strong>{TARGET_LABEL_MAP[item.target]}</strong> ·
                        保留模型 <code>{item.modelId}</code> · 地址{" "}
                        <code>{sanitizeUrlForDisplay(item.baseUrl)}</code>
                      </div>
                      {item.paths.length > 0 ? (
                        <div className="fy-preset-batch-paths">
                          文件：{item.paths.join(" , ")}
                        </div>
                      ) : null}
                      {headerNotice ? (
                        <InlineNotice tone="warning">
                          <div>
                            <strong>{headerNotice.title}</strong>
                            <p className="fy-preset-batch-paths">
                              {headerNotice.affectedScope}
                            </p>
                            <p>{headerNotice.summary}</p>
                            {headerNotice.rows.length > 0 ? (
                              <ul
                                aria-label={`${TARGET_LABEL_MAP[item.target]} 自定义请求头核对项`}
                              >
                                {headerNotice.rows.map((row) => (
                                  <li key={row.key}>
                                    <span>{row.sideLabel}</span> ·{" "}
                                    {row.redacted ? (
                                      <span>{row.displayName}</span>
                                    ) : (
                                      <code>{row.displayName}</code>
                                    )}{" "}
                                    · {row.kindLabel}
                                    {row.sensitive
                                      ? " · 敏感项（不展示值）"
                                      : ""}
                                    {" · "}
                                    {row.actionLabel}
                                    {row.reasonLabel
                                      ? `（${row.reasonLabel}）`
                                      : ""}
                                  </li>
                                ))}
                              </ul>
                            ) : null}
                            <p className="fy-preset-batch-paths">
                              {headerNotice.nextStep}
                            </p>
                          </div>
                        </InlineNotice>
                      ) : null}
                      {safeWarning ? (
                        <InlineNotice tone="warning">
                          {safeWarning}
                        </InlineNotice>
                      ) : null}
                    </li>
                  );
                })}
              </ul>
              {rotateRequiresExplicitConfirm ? (
                <div className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                  <Checkbox
                    checked={isPreviewConfirmed}
                    disabled={busy}
                    onCheckedChange={(checked) =>
                      setConfirmedPreviewKey(
                        checked ? activePreview.confirmationKey : null,
                      )
                    }
                    label="我已知晓上述预览变化，确认仅对上述失败项执行 Key 轮换"
                  />
                  <span>
                    我已知晓上述预览变化，确认仅对上述失败项执行 Key 轮换
                  </span>
                </div>
              ) : null}
            </section>
          ) : null}

          {outcomeEntries ? (
            <section className="fy-preset-batch-outcomes" aria-label="轮换结果">
              <strong>执行结果</strong>
              <ul>
                {outcomeEntries.map(({ outcome, view: itemView, display }) => (
                  <li
                    key={outcome.target}
                    className="fy-preset-batch-outcome-row"
                  >
                    <Badge tone={display.badgeTone}>{display.badgeLabel}</Badge>
                    <strong>{TARGET_LABEL_MAP[outcome.target]}</strong>
                    <span>
                      {display.summary}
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
