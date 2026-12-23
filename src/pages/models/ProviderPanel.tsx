import { ChangePlanReceipts } from "../../shared/features/change-plans-ui/ChangePlanReceipts";
import { ByokBackupPanel } from "./ByokBackupPanel";
import type { AppMode } from "../../domain/configuration/types/proxy";
import type { ClaudeQuickSetupOutcome } from "../../shared/features/claude-quick-setup";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import {
  API_PROTOCOL_LABELS,
  defaultApiProtocol,
  isToolOnlyApi,
  providerApiCredentialError,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";
import { InlineModelProbeButton } from "../../shared/features/controls/InlineModelProbeButton";
import {
  ProviderApiFields,
  type ProviderApiFormFill,
} from "../../shared/features/controls/ProviderApiFields";
import {
  appendAgentReturnToPath,
  agentReturnDescriptorFromManagementSearch,
} from "../../shared/features/agent-navigation";
import {
  matchesChangeJob,
  type ChangeJobSnapshot,
  type ChangePlan,
  type ChangePlanErrorCode,
  type CredentialStorageIntent,
} from "../../shared/features/change-plans";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { formatSnapshotAppLabel } from "../../shared/features/change-snapshots-ui/formatters";
import {
  getUndoEpochSnapshot,
  subscribeUndoEpoch,
} from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  markFirstUseGuideCompleted,
  useProviderSummary,
} from "../../shared/features/queries";
import type {
  CodexProviderMutationWarning,
  ModelWriteTarget,
  ProviderAppId,
  ProviderQuickSetupRequest,
  ProviderSummaryQueryData,
} from "../../shared/features/types";
import {
  isClosedHeaderErrorCode,
  parseHeaderError,
  type HeaderApply,
  type HeaderCredentialStore,
  type HeaderDraft,
  type HeaderError,
  type HeaderSummary,
} from "../../shared/features/provider-headers";
import { Button } from "../../shared/ui/Button";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import { CatalogDetail } from "../../shared/ui/catalog";
import {
  FieldFeedback,
  focusControl,
  useSaveReceiptFocus,
  type Notice,
} from "./feedback";
import {
  buildQuickSetupRequest,
  CLAUDE_EXPLICIT_V1_WARNING,
  claudeBaseUrlHasExplicitV1Path,
  invalidBaseUrlMessage,
  isHttpUrl,
  QUICK_SETUP_PROVIDER_IDS,
  validateQuickSetup,
  type QuickSetupErrors,
} from "./quickSetup";
import { GroupedModelChips, ModelVendorIcon } from "./modelChips";
import { ModelConnectivityTest } from "./ModelConnectivityTest";
import { CodexDraftProbeDialog } from "./CodexDraftProbeDialog";
import { CodexCredentialStorageSection } from "./CodexCredentialStorageSection";
import { useCodexCredentialVault } from "./useCodexCredentialVault";
import {
  CustomHeadersSection,
  type CustomHeadersLoadState,
} from "./CustomHeadersSection";
import {
  buildHeaderDraft,
  createEmptyHeaderRow,
  describeHeaderError,
  editableRowsFromSummary,
  getOriginAuthorizationState,
  isRowSensitive,
  validateEditableHeaderRows,
  type EditableHeaderRow,
  type HeaderRowErrors,
} from "./customHeadersState";
import {
  ModelsPanelHeader,
  NoticeView,
  useModelsDraftCommit,
} from "./modelsShared";
import { XaiSubscriptionSection } from "./XaiSubscriptionSection";
import { CodexSavePlanWorkspace, hasUnconfirmedAuthority } from "./apply";
import {
  changePlanErrorCode,
  isActiveJobStatus,
  isCredentialChangePlanErrorCode,
  type CredentialChangePlanErrorCode,
} from "../../shared/features/change-plans-ui/changePlanErrors";
import {
  describeChangePlanCredentialError,
  type CredentialErrorActionKind,
} from "../../shared/features/change-plans-ui/view-model";
import { extractTargetReceipt } from "../../shared/features/write-receipts";
import { addUniqueModelIds } from "./workBuddyModels";
import {
  buildProviderQuickSetupWriteRequest,
  describeReceiptOutcome,
  type BlockedWriteRecord,
  type WriteOutcomeView,
} from "./writeReceipts";
import {
  confirmReviewedTarget,
  reconcileTargetAuthority,
  type TargetReconciliationResult,
} from "./writeReconcile";

const ProviderModesPanel = lazy(() =>
  import("./ProviderModesPanel").then((module) => ({
    default: module.ProviderModesPanel,
  })),
);

const WARNING_COPY: Record<CodexProviderMutationWarning, string> = {
  CODEX_WEBSOCKET_NON_GPT_MODEL:
    "当前模型可能与此连接方式不兼容，请确认后使用。",
  CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED:
    "当前网络代理可能影响连接，请确认后使用。",
};

// Reusing a quick-setup ID does not prove that our revision is active.
// Compare only the public fields, using the same trimming as the writer.
function confirmsSubmittedConnection(
  summary: ProviderSummaryQueryData | undefined,
  id: string,
  submitted: { baseUrl: string; modelId: string; protocol: ApiProtocol } | null,
): boolean {
  const provider = summary?.providers[id];
  return (
    submitted !== null &&
    summary?.currentId === id &&
    provider?.id === id &&
    provider.connection?.baseUrl === submitted.baseUrl.trim() &&
    provider.connection.modelId === submitted.modelId.trim() &&
    provider.connection.protocol === submitted.protocol
  );
}

function sanitizeWarningCodes(
  ...groups: ReadonlyArray<readonly string[] | undefined>
): CodexProviderMutationWarning[] {
  return [
    ...new Set(
      groups
        .flatMap((group) => group ?? [])
        .filter((code): code is CodexProviderMutationWarning =>
          Object.prototype.hasOwnProperty.call(WARNING_COPY, code),
        ),
    ),
  ];
}

const PROVIDER_LABELS: Readonly<Record<ProviderAppId, string>> = {
  claude: "Claude Code",
  codex: "Codex",
  grokbuild: "Grok Build",
};

const PROVIDER_DEFAULT_NAMES: Readonly<Record<ProviderAppId, string>> = {
  claude: "FyAgent Claude",
  codex: "FyAgent Codex",
  grokbuild: "FyAgent Grok Build",
};

function isNativeOnlyUnavailableError(cause: unknown): boolean {
  return (
    cause instanceof Error &&
    cause.message === "此操作仅在 FyAgent 桌面应用中可用"
  );
}

export function ProviderPanel({
  app,
  active,
  writesBlocked,
  blockedRecord,
  onPlanWriting,
  onBlockWrites,
  onRecoverWrites,
  initialForm,
}: {
  app: ProviderAppId;
  active: boolean;
  writesBlocked: boolean;
  blockedRecord?: BlockedWriteRecord;
  onPlanWriting?: (pending: boolean) => void;
  onBlockWrites: (
    app: ProviderAppId,
    record?: Omit<BlockedWriteRecord, "target">,
  ) => void;
  onRecoverWrites: (app: ProviderAppId) => void;
  initialForm?: ProviderApiFormFill;
}) {
  const navigate = useNavigate();
  const { search } = useLocation();
  const { ports } = useFeatures();
  const summaryQuery = useProviderSummary(app, active);
  const queryClient = useQueryClient();
  const refreshProviderModes = useCallback(async () => {
    if (app === "grokbuild") return;
    await Promise.all(
      [
        featureKeys.providerMode(app),
        featureKeys.providerStack(app),
        featureKeys.providerList(app),
      ].map((queryKey) => queryClient.invalidateQueries({ queryKey })),
    );
  }, [app, queryClient]);
  const [modeView, setModeView] = useState<AppMode>("direct");
  const [name, setName] = useState(
    initialForm?.name ?? PROVIDER_DEFAULT_NAMES[app],
  );
  const [baseUrl, setBaseUrl] = useState(initialForm?.connection.baseUrl ?? "");
  const baseUrlRef = useRef(initialForm?.connection.baseUrl ?? "");
  const [apiKey, setApiKeyState] = useState("");
  const apiKeyRef = useRef("");
  const [modelId, setModelId] = useState(initialForm?.connection.modelId ?? "");
  const [protocol, setProtocol] = useState<ApiProtocol>(
    initialForm?.connection.protocol ?? defaultApiProtocol(app),
  );
  const [requiresFreshKey, setRequiresFreshKey] = useState(
    Boolean(initialForm),
  );
  const [committedState, setCommittedState] = useState<{
    snapshot: {
      name: string;
      baseUrl: string;
      modelId: string;
      protocol: ApiProtocol;
      imageExtension: boolean;
      websockets: boolean;
    } | null;
    undoEpoch: number;
  }>(() => ({
    snapshot: initialForm
      ? null
      : {
          name: PROVIDER_DEFAULT_NAMES[app],
          baseUrl: "",
          modelId: "",
          protocol: defaultApiProtocol(app),
          imageExtension: false,
          websockets: false,
        },
    undoEpoch: getUndoEpochSnapshot(),
  }));
  const setCommittedSnapshot = useCallback(
    (
      snapshot: {
        name: string;
        baseUrl: string;
        modelId: string;
        protocol: ApiProtocol;
        imageExtension: boolean;
        websockets: boolean;
      } | null,
    ) => {
      setCommittedState({ snapshot, undoEpoch: getUndoEpochSnapshot() });
    },
    [],
  );
  const [fetchedModelIds, setFetchedModelIds] = useState<string[]>([]);
  const [ownedByById, setOwnedByById] = useState<Record<string, string>>({});
  const [fetchBusy, setFetchBusy] = useState(false);
  const [probeBusy, setProbeBusy] = useState(false);
  const [imageExtension, setImageExtension] = useState(false);
  const [websockets, setWebsockets] = useState(false);
  const [errors, setErrors] = useState<QuickSetupErrors>({});
  const [busy, setBusy] = useState(false);
  const [subscriptionBusy, setSubscriptionBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [warningCodes, setWarningCodes] = useState<
    CodexProviderMutationWarning[]
  >([]);
  const [codexSaveRequest, setCodexSaveRequest] =
    useState<ProviderQuickSetupRequest | null>(null);
  const [codexWriteTargets, setCodexWriteTargets] = useState<
    readonly ModelWriteTarget[]
  >([]);
  const codexSaveRequestRef = useRef<ProviderQuickSetupRequest | null>(null);
  useLayoutEffect(() => {
    codexSaveRequestRef.current = codexSaveRequest;
  }, [codexSaveRequest]);
  const [codexSavePlan, setCodexSavePlan] = useState<ChangePlan | null>(null);
  const [codexAutoJob, setCodexAutoJob] = useState<ChangeJobSnapshot | null>(
    null,
  );
  const [codexSavePreviewError, setCodexSavePreviewError] = useState<{
    code: ChangePlanErrorCode;
    message?: string;
  } | null>(null);
  const [headerSummary, setHeaderSummary] = useState<HeaderSummary | null>(
    null,
  );
  const [headerLoadState, setHeaderLoadState] =
    useState<CustomHeadersLoadState>("idle");
  const [headerLoadError, setHeaderLoadError] = useState<HeaderError | null>(
    null,
  );
  const [headerRows, setHeaderRows] = useState<EditableHeaderRow[]>([]);
  const [headersDirty, setHeadersDirty] = useState(false);
  const headersDirtyRef = useRef(false);
  const [headerRowErrors, setHeaderRowErrors] = useState<
    Record<string, HeaderRowErrors>
  >({});
  const [headerSummaryError, setHeaderSummaryError] = useState<string | null>(
    null,
  );
  const [authorizedByRowId, setAuthorizedByRowId] = useState<
    Record<string, string>
  >({});
  const [backendOriginRequiredRowIds, setBackendOriginRequiredRowIds] =
    useState<ReadonlySet<string>>(() => new Set());
  const [headerCredentialStore, setHeaderCredentialStore] =
    useState<HeaderCredentialStore>("native");
  const [retryingHeaderCredentials, setRetryingHeaderCredentials] =
    useState(false);
  const [forceExpandHeaders, setForceExpandHeaders] = useState(false);
  const [codexHeaderDraft, setCodexHeaderDraft] = useState<HeaderDraft | null>(
    null,
  );
  const [codexCredentialStorage, setCodexCredentialStorage] =
    useState<CredentialStorageIntent | null>(null);
  const [codexHeaderApplyBusy, setCodexHeaderApplyBusy] = useState(false);
  const [codexHeaderApplyError, setCodexHeaderApplyError] =
    useState<HeaderError | null>(null);
  const headerLoadSeqRef = useRef(0);
  const fetchSeqRef = useRef(0);
  const draftProbeOriginRef = useRef<HTMLElement | null>(null);
  const [saveCredentialError, setSaveCredentialError] =
    useState<CredentialChangePlanErrorCode | null>(null);
  const [saveFeedbackFocusTick, setSaveFeedbackFocusTick] = useState(0);
  const writeLock = useRef(false);
  const [directOutcomeView, setDirectOutcomeView] =
    useState<WriteOutcomeView | null>(null);
  const [showDirectDetails, setShowDirectDetails] = useState(false);
  const currentBlockRef = useRef(blockedRecord);
  const [review, setReview] = useState<{
    block?: BlockedWriteRecord;
    result: TargetReconciliationResult;
  } | null>(null);
  useLayoutEffect(() => {
    const prior = currentBlockRef.current;
    currentBlockRef.current = blockedRecord;
    if (prior && prior !== blockedRecord) {
      setDirectOutcomeView(null);
      setShowDirectDetails(false);
      setNotice((value) =>
        value === directOutcomeView?.notice ? null : value,
      );
    }
  }, [blockedRecord, directOutcomeView]);
  const recheckFeedback =
    review?.block === blockedRecord ? review?.result : null;
  const [claudeOutcome, setClaudeOutcome] =
    useState<ClaudeQuickSetupOutcome | null>(null);
  const previewGeneration = useRef(0);
  const draftScopeEpochRef = useRef(0);
  const submittedScopeKeyRef = useRef("");
  const activeRef = useRef(active);
  const submittedRevisionRef = useRef(0);
  const notifiedUndoSnapshotsRef = useRef<Set<string>>(new Set());
  const submittedSnapshotRef = useRef<{
    name: string;
    baseUrl: string;
    modelId: string;
    protocol: ApiProtocol;
    imageExtension: boolean;
    websockets: boolean;
  } | null>(null);
  const mountedRef = useRef(true);
  const [planWriting, setPlanWriting] = useState(false);
  const planWritingRef = useRef(false);
  const reportPlanWriting = useCallback(
    (pending: boolean) => {
      planWritingRef.current = pending;
      onPlanWriting?.(pending);
      if (mountedRef.current) setPlanWriting(pending);
    },
    [onPlanWriting],
  );
  const editingBlocked = writesBlocked || planWriting || codexHeaderApplyBusy;
  const undoEpoch = useSyncExternalStore(
    subscribeUndoEpoch,
    getUndoEpochSnapshot,
    getUndoEpochSnapshot,
  );
  const saveButtonRef = useRef<HTMLButtonElement>(null);
  const { receiptButtonRef, rememberSave, focusSavedReceipt } =
    useSaveReceiptFocus();
  const saveFeedbackRef = useRef<HTMLDivElement>(null);
  const nameInputRef = useRef<HTMLInputElement>(null);
  const baseUrlInputRef = useRef<HTMLInputElement>(null);
  const apiKeyInputRef = useRef<HTMLInputElement>(null);
  const modelIdInputRef = useRef<HTMLInputElement>(null);
  const draftCommit = useModelsDraftCommit(Boolean(initialForm));
  const providerId = QUICK_SETUP_PROVIDER_IDS[app];
  const currentScopeKey = useCallback(
    () => `${app}:${providerId}:${draftScopeEpochRef.current}`,
    [app, providerId],
  );
  const openAuthConnections = useCallback(() => {
    const descriptor = agentReturnDescriptorFromManagementSearch(search);
    const path =
      app === "codex" ? "/auth?consumer=codex&view=connections" : "/auth";
    navigate(descriptor ? appendAgentReturnToPath(path, descriptor) : path);
  }, [app, navigate, search]);
  const apiKeyErrorRef = useRef<HTMLSpanElement>(null);
  const [keyErrorFocusTick, setKeyErrorFocusTick] = useState(0);
  useLayoutEffect(() => {
    if (!keyErrorFocusTick || !apiKeyErrorRef.current) return;
    // Wait for the description to be attached before announcing the field.
    apiKeyErrorRef.current.scrollIntoView?.({
      block: "nearest",
      inline: "nearest",
    });
    focusControl(apiKeyInputRef.current);
  }, [keyErrorFocusTick]);
  const presentCredentialError = useCallback(
    (code: CredentialChangePlanErrorCode) => {
      setSaveCredentialError(code);
      setNotice(null);
      if (code === "missing_api_key") {
        setErrors((current) => ({
          ...current,
          apiKey: "尚未填写 API Key，请补充后再保存。",
        }));
        setKeyErrorFocusTick((tick) => tick + 1);
        return;
      }
      setSaveFeedbackFocusTick((tick) => tick + 1);
    },
    [],
  );
  useEffect(() => {
    if (saveFeedbackFocusTick === 0) return;
    focusControl(saveFeedbackRef.current);
  }, [saveFeedbackFocusTick]);
  const focusHeaderFeedback = (trigger: Element | null) => {
    // The browser may blur a disabled button. Respect a move to another field.
    if (
      document.activeElement === trigger ||
      document.activeElement === document.body
    ) {
      setSaveFeedbackFocusTick((tick) => tick + 1);
    }
  };
  const restoredAfterUndo =
    undoEpoch > committedState.undoEpoch &&
    !summaryQuery.isFetching &&
    summaryQuery.data !== undefined;
  const committedSnapshot = restoredAfterUndo
    ? summaryQuery.data.providers[providerId]?.connection
      ? {
          name: summaryQuery.data.providers[providerId].name,
          baseUrl: summaryQuery.data.providers[providerId].connection.baseUrl,
          modelId: summaryQuery.data.providers[providerId].connection.modelId,
          protocol: summaryQuery.data.providers[providerId].connection.protocol,
          imageExtension: false,
          websockets: false,
        }
      : {
          name: PROVIDER_DEFAULT_NAMES[app],
          baseUrl: "",
          modelId: "",
          protocol: defaultApiProtocol(app),
          imageExtension: false,
          websockets: false,
        }
    : committedState.snapshot;
  const hasUnsavedDraft =
    committedSnapshot === null ||
    apiKey !== "" ||
    name !== committedSnapshot.name ||
    baseUrl !== committedSnapshot.baseUrl ||
    modelId !== committedSnapshot.modelId ||
    protocol !== committedSnapshot.protocol ||
    imageExtension !== committedSnapshot.imageExtension ||
    websockets !== committedSnapshot.websockets ||
    (app === "codex" && headersDirty);

  const shouldIncludeHeaderDraft =
    app === "codex" &&
    headerLoadState !== "native_only" &&
    (headersDirty || (headerSummary?.rules.length ?? 0) > 0);

  const syncLoadedHeaderSummary = useCallback(
    (
      summary: HeaderSummary,
      options?: {
        readonly forceSyncRows?: boolean;
        readonly shouldSyncRows?: () => boolean;
      },
    ) => {
      setHeaderSummary(summary);
      setHeaderLoadState("ready");
      setHeaderLoadError(null);
      const allowSync =
        options?.shouldSyncRows !== undefined
          ? options.shouldSyncRows()
          : Boolean(options?.forceSyncRows || !headersDirtyRef.current);
      if (allowSync) {
        setHeaderRows(editableRowsFromSummary(summary));
        headersDirtyRef.current = false;
        setHeadersDirty(false);
        setHeaderRowErrors({});
        setHeaderSummaryError(null);
        setAuthorizedByRowId({});
        setBackendOriginRequiredRowIds(new Set());
      }
    },
    [],
  );

  const applyHeaderSummaryLoadError = useCallback((cause: unknown) => {
    if (isNativeOnlyUnavailableError(cause)) {
      setHeaderSummary(null);
      setHeaderLoadState("native_only");
      setHeaderLoadError(null);
      return;
    }
    setHeaderLoadState("error");
    setHeaderLoadError(parseHeaderError(cause) ?? { code: "unknown" });
  }, []);

  const loadCodexHeaderSummary = useCallback(
    async (options?: {
      readonly forceSyncRows?: boolean;
      readonly shouldSyncRows?: () => boolean;
    }) => {
      if (app !== "codex") return null;
      const seq = ++headerLoadSeqRef.current;
      if (mountedRef.current) {
        setHeaderLoadState((current) =>
          current === "ready" ? current : "loading",
        );
      }
      try {
        const summary =
          await ports.providers.getProviderHeaderSummary(providerId);
        if (!mountedRef.current || headerLoadSeqRef.current !== seq) {
          return summary;
        }
        syncLoadedHeaderSummary(summary, options);
        return summary;
      } catch (cause) {
        if (!mountedRef.current || headerLoadSeqRef.current !== seq) {
          return null;
        }
        applyHeaderSummaryLoadError(cause);
        return null;
      }
    },
    [
      app,
      applyHeaderSummaryLoadError,
      ports.providers,
      providerId,
      syncLoadedHeaderSummary,
    ],
  );

  useEffect(() => {
    if (app !== "codex" || !active) return;
    const seq = ++headerLoadSeqRef.current;
    let cancelled = false;
    void ports.providers.getProviderHeaderSummary(providerId).then(
      (summary) => {
        if (
          cancelled ||
          !mountedRef.current ||
          headerLoadSeqRef.current !== seq
        )
          return;
        syncLoadedHeaderSummary(summary);
      },
      (cause) => {
        if (
          cancelled ||
          !mountedRef.current ||
          headerLoadSeqRef.current !== seq
        )
          return;
        applyHeaderSummaryLoadError(cause);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [
    app,
    active,
    undoEpoch,
    ports.providers,
    providerId,
    syncLoadedHeaderSummary,
    applyHeaderSummaryLoadError,
  ]);

  const handleRetryHeaderCredentials = useCallback(async () => {
    if (app !== "codex" || retryingHeaderCredentials) return;
    setRetryingHeaderCredentials(true);
    try {
      const summary = await ports.providers.retryProviderHeaders();
      if (!mountedRef.current) return;
      setHeaderSummary(summary);
      setHeaderLoadState("ready");
      setHeaderLoadError(null);
      if (!headersDirtyRef.current) {
        setHeaderRows(editableRowsFromSummary(summary));
        setHeaderRowErrors({});
        setHeaderSummaryError(null);
      } else {
        const byId = new Map(summary.rules.map((rule) => [rule.id, rule]));
        setHeaderRows((current) =>
          current.map((row) => {
            const refreshed = byId.get(row.id);
            if (
              !refreshed ||
              row.sourceKind !== "credential" ||
              refreshed.source.kind !== "credential"
            ) {
              return row;
            }
            return {
              ...row,
              refId: refreshed.source.refId,
              boundRefId: refreshed.source.refId,
              summaryState: refreshed.state,
            };
          }),
        );
      }
    } catch (cause) {
      if (!mountedRef.current) return;
      if (isNativeOnlyUnavailableError(cause)) {
        setHeaderLoadState("native_only");
        setHeaderLoadError(null);
      } else {
        setHeaderLoadState("error");
        setHeaderLoadError(parseHeaderError(cause) ?? { code: "unknown" });
      }
    } finally {
      if (mountedRef.current) setRetryingHeaderCredentials(false);
    }
  }, [app, ports.providers, retryingHeaderCredentials]);

  const clearPendingDirectWrite = () => {
    if (planWritingRef.current || codexHeaderApplyBusy) return;
    setSaveCredentialError(null);
    const autoJobActive = Boolean(
      codexAutoJob && isActiveJobStatus(codexAutoJob.status),
    );
    if (
      !autoJobActive &&
      (codexAutoJob ||
        codexSaveRequest ||
        codexSavePlan ||
        codexSavePreviewError ||
        codexHeaderDraft ||
        codexCredentialStorage ||
        codexHeaderApplyError)
    ) {
      codexSaveRequestRef.current = null;
      setCodexAutoJob(null);
      setCodexSaveRequest(null);
      setCodexWriteTargets([]);
      setCodexSavePlan(null);
      setCodexSavePreviewError(null);
      setCodexHeaderDraft(null);
      setCodexCredentialStorage(null);
      setCodexHeaderApplyError(null);
      writeLock.current = false;
    }
    if (!writesBlocked) {
      setDirectOutcomeView(null);
      setShowDirectDetails(false);
    }
  };

  const applyBackendHeaderError = useCallback(
    (error: HeaderError, currentRows: readonly EditableHeaderRow[]) => {
      setForceExpandHeaders(true);
      if (error.code === "origin_confirmation_required") {
        setBackendOriginRequiredRowIds((prev) => {
          const next = new Set(prev);
          if (error.rowId) {
            next.add(error.rowId);
          } else {
            for (const row of currentRows) {
              if (isRowSensitive(row)) next.add(row.id);
            }
          }
          return next;
        });
      }
      if (error.rowId) {
        const matchedRow = currentRows.find((item) => item.id === error.rowId);
        const view = describeHeaderError(
          error,
          matchedRow?.name.trim() || undefined,
        );
        setHeaderRowErrors((current) => ({
          ...current,
          [error.rowId!]: {
            ...current[error.rowId!],
            general: view.description,
          },
        }));
      }
    },
    [],
  );

  const focusHeaderRow = useCallback((rowId?: string) => {
    if (!rowId || typeof document === "undefined") return;
    const selector = `[data-header-row-id="${rowId}"]`;
    const control = document.querySelector<HTMLElement>(selector);
    if (control) focusControl(control);
  }, []);

  const markHeadersChanged = (
    nextRows: readonly EditableHeaderRow[],
    nextStore = headerCredentialStore,
  ) => {
    const nextDirty =
      nextRows.length > 0 ||
      (headerSummary?.rules.length ?? 0) > 0 ||
      nextStore !== "native";
    headersDirtyRef.current = nextDirty;
    setHeadersDirty(nextDirty);
    setHeaderRowErrors({});
    setHeaderSummaryError(null);
    codexVault.onSensitiveDraftChange("headers");
    clearPendingDirectWrite();
    draftCommit.markDirty();
  };

  const validateAndBuildCodexHeaderDraft =
    useCallback((): HeaderDraft | null => {
      const validation = validateEditableHeaderRows(headerRows, {
        savedOrigin: headerSummary?.origin ?? "",
        currentBaseUrl: baseUrl,
        authorizedByRowId,
        backendRequiredRowIds: backendOriginRequiredRowIds,
      });
      if (!validation.ok) {
        setHeaderRowErrors({ ...validation.rowErrors });
        setHeaderSummaryError(validation.summaryError ?? null);
        setForceExpandHeaders(true);
        focusHeaderRow(validation.firstErrorRowId);
        return null;
      }
      setHeaderRowErrors({});
      setHeaderSummaryError(null);
      const originState = getOriginAuthorizationState(
        headerRows,
        headerSummary?.origin ?? "",
        baseUrl,
        authorizedByRowId,
        backendOriginRequiredRowIds,
      );
      return buildHeaderDraft({
        providerId,
        expectedVersion: headerSummary?.version ?? 0,
        rows: headerRows,
        authorizedForOrigin: originState.authorizedForOrigin,
        credentialStore: headerCredentialStore,
      });
    }, [
      authorizedByRowId,
      backendOriginRequiredRowIds,
      baseUrl,
      focusHeaderRow,
      headerCredentialStore,
      headerRows,
      headerSummary,
      providerId,
    ]);

  const clearApiKey = useCallback(() => {
    apiKeyRef.current = "";
    if (mountedRef.current) setApiKeyState("");
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      apiKeyRef.current = "";
    };
  }, []);

  const { resetVersion: draftVersion } = draftCommit;
  useEffect(() => {
    activeRef.current = active;
    previewGeneration.current += 1;
  }, [active, draftVersion]);

  const providerExists = Boolean(summaryQuery.data?.providers[providerId]);
  const currentId = summaryQuery.data?.currentId ?? "";
  const savedConnection = summaryQuery.data?.providers[providerId]?.connection;
  const canRetainCodexCredential =
    app === "codex" &&
    !requiresFreshKey &&
    savedConnection !== undefined &&
    savedConnection.baseUrl === baseUrl.trim() &&
    savedConnection.protocol === protocol;

  const restrictedPlan = isToolOnlyApi(baseUrl, apiKey);
  const focusFormField = useCallback(
    (field: "name" | "baseUrl" | "apiKey" | "modelId") => {
      const refs = {
        name: nameInputRef,
        baseUrl: baseUrlInputRef,
        apiKey: apiKeyInputRef,
        modelId: modelIdInputRef,
      };
      focusControl(refs[field].current);
    },
    [],
  );
  const codexVault = useCodexCredentialVault({
    app,
    active,
    undoEpoch,
    providerId,
    providerExists,
    summaryReady:
      !summaryQuery.isLoading &&
      !summaryQuery.isError &&
      summaryQuery.data !== undefined,
    credentialVaultPort: ports.credentialVault,
    baseUrl,
    baseUrlRef,
    apiKey,
    apiKeyRef,
    protocol,
    name,
    modelId,
    imageExtension,
    websockets,
    restrictedPlan,
    hasHeaderDraftOrRules: shouldIncludeHeaderDraft || headerRows.length > 0,
    headerLoadReadyForSaveOnly:
      headerLoadState === "ready" || headerLoadState === "native_only",
    formBusy:
      busy ||
      fetchBusy ||
      probeBusy ||
      subscriptionBusy ||
      Boolean(codexSaveRequest || codexSavePlan),
    writesBlocked,
    writeLockRef: writeLock,
    captureDraftRevision: draftCommit.captureRevision,
    isCurrentDraftRevision: draftCommit.isCurrentRevision,
    getScopeKey: currentScopeKey,
    clearApiKey,
    setErrors,
    setNotice,
    setSaveCredentialError,
    focusField: focusFormField,
  });
  const {
    clearPlaintextConfirmation,
    handlePlanCredentialFailure,
    refreshStatusIfObserved,
  } = codexVault;

  const setApiKey = (value: string) => {
    apiKeyRef.current = value;
    setApiKeyState(value);
    setErrors((current) =>
      current.apiKey ? { ...current, apiKey: undefined } : current,
    );
    fetchSeqRef.current += 1;
    setFetchBusy(false);
    codexVault.onSensitiveDraftChange("apiKey");
    clearPendingDirectWrite();
    draftCommit.markDirty();
  };

  const fillApiForm = (value: ProviderApiFormFill) => {
    draftScopeEpochRef.current += 1;
    fetchSeqRef.current += 1;
    setFetchBusy(false);
    setRequiresFreshKey(true);
    setName(value.name);
    baseUrlRef.current = value.connection.baseUrl;
    setBaseUrl(value.connection.baseUrl);
    setModelId(value.connection.modelId);
    setProtocol(value.connection.protocol);
    clearApiKey();
    codexVault.onSensitiveDraftChange("fill");
    setFetchedModelIds([]);
    setOwnedByById({});
    setImageExtension(false);
    setWebsockets(false);
    setErrors({});
    setNotice(null);
    setSaveCredentialError(null);
    setClaudeOutcome(null);
    setWarningCodes([]);
    setCodexSaveRequest(null);
    setCodexWriteTargets([]);
    setCodexSavePlan(null);
    setCodexAutoJob(null);
    setCodexSavePreviewError(null);
    setCodexHeaderDraft(null);
    setCodexCredentialStorage(null);
    setCodexHeaderApplyError(null);
    setAuthorizedByRowId({});
    setBackendOriginRequiredRowIds(new Set());
    setHeaderRowErrors({});
    setHeaderSummaryError(null);
    clearPendingDirectWrite();
    draftCommit.markDirty();
  };

  const fetchProviderModels = async () => {
    if (
      fetchBusy ||
      busy ||
      codexVault.saveOnlyBusy ||
      writesBlocked ||
      restrictedPlan
    )
      return;
    const trimmedUrl = baseUrl.trim();
    if (!isHttpUrl(trimmedUrl)) {
      setErrors((current) => ({
        ...current,
        baseUrl: invalidBaseUrlMessage(app),
      }));
      baseUrlInputRef.current?.focus();
      return;
    }
    const useSession = codexVault.isSessionActive;
    if (!useSession) {
      if (!apiKeyRef.current.trim()) {
        setErrors((current) => ({ ...current, apiKey: "请输入 API Key" }));
        apiKeyInputRef.current?.focus();
        return;
      }
      const credentialError = providerApiCredentialError(
        baseUrl,
        apiKeyRef.current,
        protocol,
      );
      if (credentialError) {
        setErrors((current) => ({ ...current, apiKey: credentialError }));
        return;
      }
    }
    let headerDraft: HeaderDraft | undefined;
    if (shouldIncludeHeaderDraft) {
      const built = validateAndBuildCodexHeaderDraft();
      if (!built) return;
      headerDraft = built;
    }
    const trigger = document.activeElement;
    const fetchSeq = ++fetchSeqRef.current;
    const capturedSessionEpoch = codexVault.sessionEpochRef.current;
    const capturedScope = currentScopeKey();
    setFetchBusy(true);
    setErrors((current) => ({
      ...current,
      baseUrl: undefined,
      apiKey: undefined,
    }));
    try {
      const models = useSession
        ? await ports.providers.fetchModels(
            trimmedUrl,
            "",
            headerDraft
              ? { useSession: true, requestHeaderDraft: headerDraft }
              : { useSession: true },
          )
        : headerDraft
          ? await ports.providers.fetchModels(
              trimmedUrl,
              apiKeyRef.current.trim(),
              { requestHeaderDraft: headerDraft },
            )
          : await ports.providers.fetchModels(
              trimmedUrl,
              apiKeyRef.current.trim(),
            );
      if (
        !mountedRef.current ||
        fetchSeqRef.current !== fetchSeq ||
        codexVault.sessionEpochRef.current !== capturedSessionEpoch ||
        currentScopeKey() !== capturedScope ||
        baseUrlRef.current.trim() !== trimmedUrl
      ) {
        return;
      }
      const ids = models.map((model) => model.id);
      const nextOwned: Record<string, string> = {};
      for (const model of models) {
        if (model.ownedBy) nextOwned[model.id] = model.ownedBy;
      }
      setOwnedByById((current) => ({ ...current, ...nextOwned }));
      setFetchedModelIds((current) => addUniqueModelIds(current, ids));
      if (headerDraft) {
        setNotice({
          tone: "info",
          title: "已使用当前草稿请求头拉取模型",
          description: "模型列表仅用于当前草稿试调，尚未保存配置。",
        });
      }
    } catch (cause) {
      if (
        !mountedRef.current ||
        fetchSeqRef.current !== fetchSeq ||
        codexVault.sessionEpochRef.current !== capturedSessionEpoch ||
        currentScopeKey() !== capturedScope ||
        baseUrlRef.current.trim() !== trimmedUrl
      ) {
        return;
      }
      const parsedHeaderError =
        app === "codex" ? parseHeaderError(cause) : null;
      const headerError =
        parsedHeaderError && isClosedHeaderErrorCode(parsedHeaderError.code)
          ? parsedHeaderError
          : null;
      if (headerError) {
        focusHeaderFeedback(trigger);
        applyBackendHeaderError(headerError, headerRows);
        const matchedRow = headerError.rowId
          ? headerRows.find((item) => item.id === headerError.rowId)
          : undefined;
        const view = describeHeaderError(
          headerError,
          matchedRow?.name.trim() || undefined,
        );
        setNotice({
          tone: "error",
          title: view.title,
          description: view.description,
        });
      } else {
        if (useSession) {
          const ended = await codexVault.handleSessionFetchFailure();
          if (
            ended ||
            !mountedRef.current ||
            fetchSeqRef.current !== fetchSeq
          ) {
            return;
          }
        }
        setNotice({
          tone: "error",
          title: "模型读取失败",
          description: "请检查地址、凭据和服务状态后重试。",
        });
      }
    } finally {
      if (mountedRef.current && fetchSeqRef.current === fetchSeq) {
        setFetchBusy(false);
      }
    }
  };

  const selectableModelIds = addUniqueModelIds(
    fetchedModelIds,
    modelId ? [modelId] : [],
  );

  const prepareModelProbe = () => {
    if (restrictedPlan || codexVault.isSessionActive) return false;
    const credentialError = providerApiCredentialError(
      baseUrl,
      apiKeyRef.current,
      protocol,
    );
    if (credentialError) {
      setErrors((current) => ({ ...current, apiKey: credentialError }));
      return false;
    }
    if (!isHttpUrl(baseUrl.trim())) {
      setErrors((current) => ({
        ...current,
        baseUrl: invalidBaseUrlMessage(app),
      }));
      baseUrlInputRef.current?.focus();
      return false;
    }
    if (!apiKeyRef.current.trim()) {
      setErrors((current) => ({ ...current, apiKey: "请输入 API Key" }));
      apiKeyInputRef.current?.focus();
      return false;
    }
    setErrors((current) => ({
      ...current,
      baseUrl: undefined,
      apiKey: undefined,
    }));
    return true;
  };

  const requestSave = () => {
    if (
      writeLock.current ||
      subscriptionBusy ||
      codexVault.saveOnlyBusy ||
      codexVault.isSessionActive ||
      codexVault.saveBlockedByVault ||
      writesBlocked ||
      !hasUnsavedDraft
    )
      return;
    const validated = validateQuickSetup(
      {
        name,
        baseUrl,
        apiKey: apiKeyRef.current,
        modelId,
        protocol,
      },
      app,
      canRetainCodexCredential,
    );
    if (!validated.ok) {
      setErrors(validated.errors);
      const firstInvalidField = (
        ["name", "baseUrl", "apiKey", "modelId"] as const
      ).find((field) => validated.errors[field]);
      const fieldRefs = {
        name: nameInputRef,
        baseUrl: baseUrlInputRef,
        apiKey: apiKeyInputRef,
        modelId: modelIdInputRef,
      };
      if (firstInvalidField) fieldRefs[firstInvalidField].current?.focus();
      return;
    }
    setErrors({});
    setSaveCredentialError(null);
    const targets = summaryQuery.data?.writeTargets ?? [];
    if (app !== "claude" && targets.length === 0) return;
    let headerDraft: HeaderDraft | undefined;
    if (shouldIncludeHeaderDraft) {
      const built = validateAndBuildCodexHeaderDraft();
      if (!built) return;
      headerDraft = built;
    }
    const request = buildQuickSetupRequest(
      app,
      validated.value,
      app === "codex" ? { imageExtension, websockets } : undefined,
    );
    const revision = draftCommit.captureRevision();
    const scopeKey = currentScopeKey();
    submittedScopeKeyRef.current = scopeKey;
    submittedSnapshotRef.current = {
      name,
      baseUrl,
      modelId,
      protocol,
      imageExtension,
      websockets,
    };
    if (app === "codex") {
      setCodexWriteTargets(targets);
      void submit(
        request,
        revision,
        scopeKey,
        headerDraft,
        codexVault.activeCredentialStorage,
      );
    } else if (app === "claude") {
      void saveClaude(request, revision, scopeKey);
    } else {
      void submit(request, revision, scopeKey);
    }
  };

  const saveClaude = async (
    request: ProviderQuickSetupRequest,
    revision: number,
    submittedScopeKey: string,
  ) => {
    if (writeLock.current || writesBlocked) return;
    writeLock.current = true;
    setBusy(true);
    setNotice(null);
    setSaveCredentialError(null);
    setClaudeOutcome(null);
    const generation = previewGeneration.current;
    let preview: Awaited<
      ReturnType<typeof ports.providers.previewClaudeQuickSetup>
    >;
    try {
      preview = await ports.providers.previewClaudeQuickSetup(request);
    } catch {
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
      if (
        mountedRef.current &&
        activeRef.current &&
        generation === previewGeneration.current &&
        draftCommit.isCurrentRevision(revision)
      ) {
        setNotice({
          tone: "error",
          title: "无法读取保存范围",
          description: "草稿和凭据已保留，请重试。",
        });
      }
      return;
    }
    if (
      !mountedRef.current ||
      !activeRef.current ||
      generation !== previewGeneration.current ||
      !draftCommit.isCurrentRevision(revision)
    ) {
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
      return;
    }
    let rereadAttempted = false;
    try {
      const outcome = await ports.providers.applyClaudeQuickSetupPreview({
        previewId: preview.previewId,
      });
      // The keyed panel may unmount on target switch while ModelsPage lives.
      // Preserve uncertain write authority in that parent before UI admission.
      if (outcome.overall === "unknown" || outcome.overall === "partial") {
        onBlockWrites(app, {
          outcome:
            outcome.overall === "partial" ? "rollback_failed" : "unknown",
          paths: preview.writeTargets.map((item) => item.path),
        });
      }
      if (outcome.providerState === "applied") {
        markFirstUseGuideCompleted(queryClient, ports);
      }
      let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null =
        null;
      try {
        refreshed = await summaryQuery.refetch();
        void refreshProviderModes();
      } catch {
        refreshed = null;
      } finally {
        rereadAttempted = true;
      }
      const rereadData =
        refreshed !== null && !refreshed.isError ? refreshed.data : undefined;
      const connectionConfirmed = confirmsSubmittedConnection(
        rereadData,
        providerId,
        submittedSnapshotRef.current,
      );
      if (
        ((outcome.overall === "applied" && connectionConfirmed) ||
          outcome.overall === "partial") &&
        isChangeSnapshotId(outcome.snapshotId)
      ) {
        notifyUndoableChange({
          snapshotId: outcome.snapshotId,
          summary: "保存 Claude Code 模型配置",
          apps: ["claude"],
        });
      }
      if (!mountedRef.current) return;
      setClaudeOutcome(outcome);
      if (
        outcome.overall === "applied" &&
        outcome.providerState === "applied" &&
        connectionConfirmed &&
        currentScopeKey() === submittedScopeKey &&
        draftCommit.isCurrentRevision(revision)
      ) {
        draftCommit.commitRevision(revision);
        if (submittedSnapshotRef.current) {
          setCommittedSnapshot(submittedSnapshotRef.current);
        }
        setErrors({});
        clearApiKey();
      }
      const notices: Record<ClaudeQuickSetupOutcome["overall"], Notice> = {
        applied: !connectionConfirmed
          ? {
              tone: "warning",
              title: "模型设置已保存，待确认",
              description: "请刷新状态后确认当前配置。",
            }
          : {
              tone: "info",
              title: "模型设置已保存并设为当前配置",
              description:
                "两个文件的结果已分别确认。请在 Claude 中刷新或新建会话后查看更改。",
            },
        partial: {
          tone: "warning",
          title: "模型条目已保存，部分文件未完成",
          description: "请分别检查文件结果，模型条目会保留。",
        },
        stale: {
          tone: "warning",
          title: "保存范围已变化，未写入",
          description: "草稿和凭据已保留，请重试。",
        },
        rolledBack: {
          tone: "error",
          title: "未能保存设置，已还原之前的状态",
          description: "草稿和凭据已保留，请重试。",
        },
        unknown: {
          tone: "error",
          title: "无法确认当前设置",
          description: "已暂停继续保存。请分别检查文件结果。",
        },
      };
      setNotice(notices[outcome.overall]);
    } catch {
      onBlockWrites(app, {
        outcome: "unknown",
        paths: preview.writeTargets.map((item) => item.path),
      });
      if (mountedRef.current) {
        setClaudeOutcome({
          contractVersion: 1,
          overall: "unknown",
          providerState: "unknown",
          files: [
            { target: "claude_settings", state: "unknown" },
            { target: "claude_mcp", state: "unknown" },
          ],
        });
        setNotice({
          tone: "error",
          title: "无法确认当前设置",
          description: "已暂停继续保存。请分别检查文件结果。",
        });
      }
    } finally {
      if (!rereadAttempted) {
        try {
          await summaryQuery.refetch();
          void refreshProviderModes();
        } catch {
          /* The native outcome remains authoritative. */
        }
      }
      writeLock.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleRecheckDirect = async (confirm = false) => {
    if (busy || (confirm && (!blockedRecord || !recheckFeedback))) return;
    setBusy(true);
    setReview(null);
    const isCurrent = () =>
      mountedRef.current && currentBlockRef.current === blockedRecord;
    try {
      const result =
        confirm && blockedRecord && recheckFeedback
          ? await confirmReviewedTarget(
              ports,
              queryClient,
              app,
              blockedRecord,
              recheckFeedback,
              isCurrent,
            )
          : await reconcileTargetAuthority(
              ports,
              queryClient,
              app,
              blockedRecord,
              isCurrent,
            );
      if (!isCurrent()) return;
      if (result.ok) {
        writeLock.current = false;
        if (blockedRecord) onRecoverWrites(app);
        setDirectOutcomeView(null);
        setShowDirectDetails(false);
        setNotice(null);
      } else {
        setReview({ block: blockedRecord, result });
      }
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const submit = async (
    request: ProviderQuickSetupRequest,
    submittedRevision: number,
    submittedScopeKey: string,
    headerDraft?: HeaderDraft,
    credentialStorage?: CredentialStorageIntent,
  ) => {
    if (writeLock.current || writesBlocked) return;
    writeLock.current = true;
    setBusy(true);
    setErrors({});
    setNotice(null);
    setSaveCredentialError(null);
    setDirectOutcomeView(null);
    setShowDirectDetails(false);
    setReview(null);
    setWarningCodes([]);
    if (app === "codex") {
      submittedRevisionRef.current = submittedRevision;
      submittedScopeKeyRef.current = submittedScopeKey;
      setCodexSavePreviewError(null);
      setCodexHeaderApplyError(null);
      setCodexAutoJob(null);
      const trigger = document.activeElement;
      let nextPlan: ChangePlan;
      try {
        nextPlan = credentialStorage
          ? await ports.changePlans.createCodexProviderUpsertPlan(
              request,
              headerDraft,
              credentialStorage,
            )
          : headerDraft
            ? await ports.changePlans.createCodexProviderUpsertPlan(
                request,
                headerDraft,
              )
            : await ports.changePlans.createCodexProviderUpsertPlan(request);
      } catch (cause) {
        const parsedHeaderError = parseHeaderError(cause);
        const headerError =
          parsedHeaderError &&
          isClosedHeaderErrorCode(parsedHeaderError.code) &&
          (Boolean(headerDraft) ||
            (parsedHeaderError.code !== "stale" &&
              parsedHeaderError.code !== "repreview_required" &&
              parsedHeaderError.code !== "unknown"))
            ? parsedHeaderError
            : null;
        writeLock.current = false;
        if (mountedRef.current) {
          setBusy(false);
          if (headerError) {
            focusHeaderFeedback(trigger);
            applyBackendHeaderError(headerError, headerRows);
            const matchedRow = headerError.rowId
              ? headerRows.find((item) => item.id === headerError.rowId)
              : undefined;
            const view = describeHeaderError(
              headerError,
              matchedRow?.name.trim() || undefined,
            );
            codexSaveRequestRef.current = null;
            setCodexSaveRequest(null);
            setCodexSavePlan(null);
            setCodexHeaderDraft(null);
            setCodexCredentialStorage(null);
            setNotice({
              tone: "error",
              title: view.title,
              description: view.description,
            });
            return;
          }
          const code = changePlanErrorCode(cause);
          codexVault.handlePlanCredentialFailure(code);
          if (isCredentialChangePlanErrorCode(code)) {
            codexSaveRequestRef.current = null;
            setCodexSaveRequest(null);
            setCodexSavePlan(null);
            setCodexHeaderDraft(null);
            setCodexCredentialStorage(null);
            setCodexSavePreviewError(null);
            presentCredentialError(code);
          } else {
            codexSaveRequestRef.current = request;
            setCodexSaveRequest(request);
            setCodexHeaderDraft(headerDraft ?? null);
            setCodexCredentialStorage(credentialStorage ?? null);
            setCodexSavePlan(null);
            setCodexSavePreviewError({ code });
          }
        }
        return;
      }
      if (
        !mountedRef.current ||
        !draftCommit.isCurrentRevision(submittedRevision) ||
        currentScopeKey() !== submittedScopeKey
      ) {
        writeLock.current = false;
        if (mountedRef.current) setBusy(false);
        return;
      }
      setWarningCodes(
        sanitizeWarningCodes(nextPlan.risks.map((risk) => risk.code)),
      );
      codexSaveRequestRef.current = request;
      setCodexSaveRequest(request);
      setCodexHeaderDraft(headerDraft ?? null);
      setCodexCredentialStorage(credentialStorage ?? null);
      setCodexSavePlan(nextPlan);
      setBusy(false);
      return;
    }

    let authorityRereadAttempted = false;
    // Always mint a fresh operationId for each new or retried user submission
    const directWrite = buildProviderQuickSetupWriteRequest(app);
    try {
      const applyResult = await ports.providers.applyQuickSetupWithResult(
        request,
        app,
        directWrite,
      );
      if (applyResult.receipt && applyResult.receipt.outcome !== "confirmed") {
        const view = describeReceiptOutcome(applyResult.receipt, {
          targetLabel: PROVIDER_LABELS[app],
        });
        if (view.blocksWrites) {
          onBlockWrites(app, {
            outcome:
              view.outcome === "rollback_failed"
                ? "rollback_failed"
                : "unknown",
            stage: applyResult.receipt.stage,
            reason: applyResult.receipt.reason,
            beforeRevision: applyResult.receipt.beforeRevision,
            paths: (summaryQuery.data?.writeTargets ?? []).map(
              (item) => item.path,
            ),
          });
        }
        if (mountedRef.current) {
          setDirectOutcomeView(view);
          setShowDirectDetails(false);
          setNotice(view.notice);
        }
        return;
      }
      markFirstUseGuideCompleted(queryClient, ports);
      let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null =
        null;
      try {
        refreshed = await summaryQuery.refetch();
      } catch {
        refreshed = null;
      } finally {
        authorityRereadAttempted = true;
      }
      const connectionConfirmed = confirmsSubmittedConnection(
        refreshed && !refreshed.isError ? refreshed.data : undefined,
        providerId,
        submittedSnapshotRef.current,
      );
      if (connectionConfirmed && isChangeSnapshotId(applyResult.snapshotId)) {
        notifyUndoableChange({
          snapshotId: applyResult.snapshotId,
          summary: `保存 ${formatSnapshotAppLabel(app)} 模型配置`,
          apps: [app],
        });
      }
      if (!mountedRef.current) return;
      setDirectOutcomeView(null);
      const warnings = sanitizeWarningCodes(applyResult.warningCodes);
      setWarningCodes(warnings);
      const hasPartialWarning = applyResult.value.warnings.length > 0;
      if (!connectionConfirmed) {
        setNotice({
          tone: "warning",
          title: "模型设置已保存，待确认",
          description: "请刷新状态后确认当前配置。",
        });
      } else {
        if (
          currentScopeKey() === submittedScopeKey &&
          draftCommit.isCurrentRevision(submittedRevision)
        ) {
          draftCommit.commitRevision(submittedRevision);
          if (submittedSnapshotRef.current) {
            setCommittedSnapshot(submittedSnapshotRef.current);
          }
          setErrors({});
          clearApiKey();
        }
        setNotice({
          tone: warnings.length || hasPartialWarning ? "warning" : "info",
          title: "模型设置已保存并设为当前配置",
          description: hasPartialWarning
            ? "保存完成，但部分设置仍需确认。"
            : app === "grokbuild"
              ? "保存完成，请在 Grok Build 中检查是否已采用新配置。"
              : "请在应用中刷新或新建会话后查看更改。",
        });
      }
    } catch (error) {
      const receipt = extractTargetReceipt(error);
      const legacyRollbackConfirmed =
        receipt === null &&
        typeof error === "object" &&
        error !== null &&
        "code" in error &&
        error.code === "APPLY_FAILED_ROLLED_BACK";
      const view = describeReceiptOutcome(receipt, {
        targetLabel: PROVIDER_LABELS[app],
        ...(legacyRollbackConfirmed
          ? { legacyOutcome: "rollback_verified" as const }
          : {}),
      });
      if (view.blocksWrites) {
        onBlockWrites(app, {
          outcome:
            view.outcome === "rollback_failed" ? "rollback_failed" : "unknown",
          ...(receipt?.stage ? { stage: receipt.stage } : {}),
          ...(receipt?.reason ? { reason: receipt.reason } : {}),
          beforeRevision: receipt?.beforeRevision ?? "unversioned",
          paths: (summaryQuery.data?.writeTargets ?? []).map(
            (item) => item.path,
          ),
        });
      }
      if (mountedRef.current) {
        setDirectOutcomeView(view);
        setShowDirectDetails(false);
        setNotice(view.notice);
      }
    } finally {
      if (!authorityRereadAttempted) {
        try {
          await summaryQuery.refetch();
        } catch {
          /* Preserve parsed write outcome if reread fails. */
        }
      }
      if (mountedRef.current) setBusy(false);
      // The request mutex ends here. The page owns recovery until any panel verifies it.
      writeLock.current = false;
    }
  };

  const handleCodexSaveDismiss = useCallback(() => {
    codexSaveRequestRef.current = null;
    setCodexSaveRequest(null);
    setCodexWriteTargets([]);
    setCodexSavePlan(null);
    setCodexAutoJob(null);
    setCodexSavePreviewError(null);
    setCodexHeaderDraft(null);
    setCodexCredentialStorage(null);
    setCodexHeaderApplyBusy(false);
    setCodexHeaderApplyError(null);
    writeLock.current = false;
    if (mountedRef.current) setBusy(false);
  }, []);

  const handleRefreshCodexHeaderPreview = useCallback(async () => {
    if (
      app !== "codex" ||
      !codexSaveRequest ||
      !codexHeaderDraft ||
      codexHeaderApplyBusy ||
      writesBlocked
    ) {
      return;
    }
    setCodexHeaderApplyBusy(true);
    setCodexHeaderApplyError(null);
    try {
      const refreshedPlan = codexCredentialStorage
        ? await ports.changePlans.createCodexProviderUpsertPlan(
            codexSaveRequest,
            codexHeaderDraft,
            codexCredentialStorage,
          )
        : await ports.changePlans.createCodexProviderUpsertPlan(
            codexSaveRequest,
            codexHeaderDraft,
          );
      if (!mountedRef.current) return;
      setCodexSavePlan(refreshedPlan);
      setWarningCodes(
        sanitizeWarningCodes(refreshedPlan.risks.map((risk) => risk.code)),
      );
    } catch (cause) {
      if (!mountedRef.current) return;
      const parsedHeaderError = parseHeaderError(cause);
      const headerError =
        parsedHeaderError && isClosedHeaderErrorCode(parsedHeaderError.code)
          ? parsedHeaderError
          : null;
      if (headerError) {
        applyBackendHeaderError(headerError, headerRows);
        setCodexHeaderApplyError(headerError);
      } else {
        const code = changePlanErrorCode(cause);
        handlePlanCredentialFailure(code);
        if (isCredentialChangePlanErrorCode(code)) {
          handleCodexSaveDismiss();
          presentCredentialError(code);
        } else {
          setCodexHeaderApplyError({ code });
        }
      }
    } finally {
      if (mountedRef.current) setCodexHeaderApplyBusy(false);
    }
  }, [
    app,
    applyBackendHeaderError,
    codexCredentialStorage,
    codexHeaderApplyBusy,
    codexHeaderDraft,
    codexSaveRequest,
    handleCodexSaveDismiss,
    handlePlanCredentialFailure,
    headerRows,
    ports.changePlans,
    presentCredentialError,
    writesBlocked,
  ]);

  const handleRecheckUnknownHeaders = useCallback(async () => {
    if (app !== "codex" || codexHeaderApplyBusy) return;
    setCodexHeaderApplyBusy(true);
    try {
      const [summaryRes, headerRes] = await Promise.all([
        summaryQuery.refetch().catch(() => null),
        loadCodexHeaderSummary({ forceSyncRows: false }),
      ]);
      if (!mountedRef.current) return;
      const summaryOk =
        summaryRes !== null &&
        !summaryRes.isError &&
        summaryRes.data !== undefined &&
        summaryRes.data.live?.state !== "unreadable";
      if (summaryOk && headerRes !== null) {
        onRecoverWrites(app);
        handleCodexSaveDismiss();
        setNotice({
          tone: "info",
          title: "已重新读取当前配置",
          description: "当前表单草稿已保留，请核对最新配置后再决定是否保存。",
        });
      } else {
        setNotice({
          tone: "warning",
          title: "暂时无法确认当前配置",
          description: "请稍后重试或重新打开页面核对配置。",
        });
      }
    } finally {
      if (mountedRef.current) setCodexHeaderApplyBusy(false);
    }
  }, [
    app,
    codexHeaderApplyBusy,
    handleCodexSaveDismiss,
    loadCodexHeaderSummary,
    onRecoverWrites,
    summaryQuery,
  ]);

  const handleCodexSavePlanChange = useCallback((plan: ChangePlan | null) => {
    if (plan && !codexSaveRequestRef.current) return;
    setCodexSavePlan(plan);
    if (plan) {
      setCodexSavePreviewError(null);
      setWarningCodes(
        sanitizeWarningCodes(plan.risks.map((risk) => risk.code)),
      );
    }
  }, []);

  const notifyCodexUndoOnce = useCallback((snapshotId: string | undefined) => {
    if (
      !isChangeSnapshotId(snapshotId) ||
      notifiedUndoSnapshotsRef.current.has(snapshotId)
    ) {
      return;
    }
    notifiedUndoSnapshotsRef.current.add(snapshotId);
    notifyUndoableChange({
      snapshotId,
      summary: "保存 Codex 模型配置",
      apps: ["codex"],
    });
  }, []);

  const handleUnobservedCodexApply = useCallback(
    (job: ChangeJobSnapshot | null) => {
      if (
        !job ||
        isActiveJobStatus(job.status) ||
        hasUnconfirmedAuthority(job)
      ) {
        onBlockWrites(app);
        if (mountedRef.current) {
          setNotice({
            tone: "error",
            title: "无法确认当前设置",
            description:
              "为避免覆盖现有设置，已暂停继续保存。请重新打开页面并检查当前配置。",
          });
        }
      } else if (job.status === "succeeded" || job.status === "warning") {
        markFirstUseGuideCompleted(queryClient, ports);
        notifyCodexUndoOnce(job.snapshotId);
      }
      if (job) {
        void queryClient.invalidateQueries({
          queryKey: featureKeys.providerSummary(app),
        });
        void refreshProviderModes();
      }
    },
    [
      app,
      notifyCodexUndoOnce,
      onBlockWrites,
      ports,
      queryClient,
      refreshProviderModes,
    ],
  );

  const handleCodexSaveTerminal = useCallback(
    (job: ChangeJobSnapshot) => {
      const submittedRevision = submittedRevisionRef.current;
      const submittedScopeKey = submittedScopeKeyRef.current;
      const unconfirmed = hasUnconfirmedAuthority(job);
      if (unconfirmed) {
        writeLock.current = true;
        onBlockWrites(app);
      }
      const applied =
        !unconfirmed &&
        (job.status === "succeeded" || job.status === "warning");
      void (async () => {
        let refreshed: Awaited<ReturnType<typeof summaryQuery.refetch>> | null;
        try {
          refreshed = await summaryQuery.refetch();
          void refreshProviderModes();
        } catch {
          refreshed = null;
        }
        const connectionConfirmed = confirmsSubmittedConnection(
          refreshed && !refreshed.isError ? refreshed.data : undefined,
          providerId,
          submittedSnapshotRef.current,
        );
        // Offer undo once the reread confirms the saved connection, even if
        // the user left the page while that reread was in flight.
        if (applied && connectionConfirmed) {
          notifyCodexUndoOnce(job.snapshotId);
        }
        if (!mountedRef.current) return;
        const liveDescription = job.liveConfigChanged
          ? "重启或新建会话后即可使用新的设置。"
          : "请在应用中刷新或新建会话后查看更改。";
        if (unconfirmed) {
          setNotice({
            tone: "error",
            title: "无法确认当前设置",
            description:
              "为避免覆盖现有设置，已暂停继续保存。请重新打开页面并检查当前配置。",
          });
          return;
        }
        writeLock.current = false;
        // The plan already explains the interruption. It is not a form error.
        if (
          job.status === "failed" &&
          job.resultCode === "interrupted_before_write"
        )
          return;
        if (job.status === "failed" || job.status === "cancelled") {
          setNotice({
            tone: "error",
            title:
              job.resultCode === "writer_failed_baseline_restored" &&
              job.recoveryState === "succeeded"
                ? "未能保存设置，已还原之前的状态"
                : "未能保存设置",
            description: "请检查输入后重试。",
          });
          return;
        }
        if (!applied) return;
        markFirstUseGuideCompleted(queryClient, ports);
        if (!connectionConfirmed) {
          setNotice({
            tone: "warning",
            title: "模型设置已保存，待确认",
            description: `${liveDescription} 请刷新状态后确认当前配置。`,
          });
          return;
        }
        if (
          currentScopeKey() === submittedScopeKey &&
          draftCommit.isCurrentRevision(submittedRevision)
        ) {
          draftCommit.commitRevision(submittedRevision);
          if (submittedSnapshotRef.current) {
            setCommittedSnapshot(submittedSnapshotRef.current);
          }
          setErrors({});
          setRequiresFreshKey(false);
          clearApiKey();
          setCodexCredentialStorage(null);
          clearPlaintextConfirmation();
          void refreshStatusIfObserved();
          if (app === "codex" && headerLoadState !== "native_only") {
            const refreshedHeaders = await loadCodexHeaderSummary({
              shouldSyncRows: () =>
                currentScopeKey() === submittedScopeKey &&
                draftCommit.isCurrentRevision(submittedRevision),
            });
            if (!mountedRef.current) return;
            if (refreshedHeaders === null && headersDirtyRef.current) {
              setNotice({
                tone: "warning",
                title: "模型设置已保存，自定义请求头状态待重新读取",
                description: "请点击自定义请求头中的「重新读取」确认最新状态。",
              });
              return;
            }
          }
        }
        if (
          currentScopeKey() === submittedScopeKey &&
          draftCommit.isCurrentRevision(submittedRevision)
        )
          focusSavedReceipt(job);
        setNotice({
          tone: job.status === "warning" ? "warning" : "info",
          title: "模型设置已保存并设为当前配置",
          description:
            job.status === "warning"
              ? `${liveDescription} 部分设置仍需确认。`
              : liveDescription,
        });
      })();
    },
    [
      app,
      clearApiKey,
      clearPlaintextConfirmation,
      currentScopeKey,
      draftCommit,
      focusSavedReceipt,
      headerLoadState,
      loadCodexHeaderSummary,
      notifyCodexUndoOnce,
      onBlockWrites,
      ports,
      providerId,
      queryClient,
      refreshStatusIfObserved,
      setCommittedSnapshot,
      summaryQuery,
      refreshProviderModes,
    ],
  );

  const handleConfirmWithHeaderApproval = useCallback(
    async (approval: HeaderApply) => {
      if (
        app !== "codex" ||
        !codexSavePlan ||
        codexSavePlan.status !== "ready" ||
        !codexSaveRequest ||
        planWritingRef.current ||
        codexHeaderApplyBusy ||
        writesBlocked
      ) {
        return;
      }
      setCodexHeaderApplyBusy(true);
      reportPlanWriting(true);
      setCodexHeaderApplyError(null);
      setNotice(null);
      let admitted = false;
      let observing = false;
      try {
        const outcome = await ports.changePlans.applyChangePlan({
          planId: codexSavePlan.planId,
          planDigest: codexSavePlan.planDigest,
          requestHeaderApproval: approval,
        });
        if (outcome.kind === "rejected") {
          if (!mountedRef.current) return;
          handlePlanCredentialFailure(outcome.errorCode);
          if (isCredentialChangePlanErrorCode(outcome.errorCode)) {
            handleCodexSaveDismiss();
            presentCredentialError(outcome.errorCode);
          } else {
            const mappedCode =
              outcome.errorCode === "expired"
                ? "preview_expired"
                : outcome.errorCode === "stale" ||
                    outcome.errorCode === "consumed" ||
                    outcome.errorCode === "invalid_digest" ||
                    outcome.errorCode === "plan_not_found"
                  ? "stale"
                  : outcome.errorCode;
            setCodexHeaderApplyError({ code: mappedCode });
          }
          return;
        }
        admitted = true;
        if (!matchesChangeJob(outcome.job, codexSavePlan))
          throw new Error("Change Job is unavailable");
        const refreshed = await ports.changePlans.getChangeJob(
          outcome.job.jobId,
        );
        if (!matchesChangeJob(refreshed, outcome.job))
          throw new Error("Change Job is unavailable");
        const finalJob =
          refreshed.revision < outcome.job.revision ? outcome.job : refreshed;
        const unconfirmed = hasUnconfirmedAuthority(finalJob);
        if (!mountedRef.current) {
          handleUnobservedCodexApply(finalJob);
          return;
        }
        if (unconfirmed) {
          onBlockWrites(app);
        }
        const consumedPlan: ChangePlan = {
          ...codexSavePlan,
          status: "consumed",
        };
        if (
          !isActiveJobStatus(finalJob.status) &&
          finalJob.status === "succeeded" &&
          !unconfirmed
        ) {
          setCodexSaveRequest(null);
          setCodexSavePlan(null);
          setCodexHeaderDraft(null);
          setCodexCredentialStorage(null);
          setCodexHeaderApplyError(null);
          handleCodexSaveTerminal(finalJob);
          return;
        }
        observing = isActiveJobStatus(finalJob.status);
        setCodexSavePlan(consumedPlan);
        setCodexAutoJob(finalJob);
      } catch (cause) {
        const headerError = admitted ? null : parseHeaderError(cause);
        const unknown =
          !headerError ||
          headerError.code === "unknown" ||
          !isClosedHeaderErrorCode(headerError.code);
        if (unknown) onBlockWrites(app);
        if (!mountedRef.current) return;
        if (headerError && !unknown) {
          applyBackendHeaderError(headerError, headerRows);
          setCodexHeaderApplyError(headerError);
        } else {
          setCodexHeaderApplyError({ code: "unknown" });
        }
      } finally {
        if (!observing) reportPlanWriting(false);
        if (mountedRef.current) setCodexHeaderApplyBusy(false);
      }
    },
    [
      app,
      applyBackendHeaderError,
      codexHeaderApplyBusy,
      codexSavePlan,
      codexSaveRequest,
      handleCodexSaveDismiss,
      handleCodexSaveTerminal,
      handleUnobservedCodexApply,
      handlePlanCredentialFailure,
      headerRows,
      onBlockWrites,
      ports.changePlans,
      presentCredentialError,
      reportPlanWriting,
      writesBlocked,
    ],
  );

  const label = PROVIDER_LABELS[app];
  const queryUnavailable = summaryQuery.isError;
  const queryPending = summaryQuery.isLoading;
  const credentialErrorPresentation =
    describeChangePlanCredentialError(saveCredentialError);
  const handleCredentialAction = (kind: CredentialErrorActionKind) => {
    if (codexSavePlan || codexSaveRequest) {
      handleCodexSaveDismiss();
    }
    switch (kind) {
      case "open_auth":
      case "retry_credential":
        openAuthConnections();
        break;
      case "focus_configuration":
        focusControl(baseUrlInputRef.current);
        break;
      case "focus_api_key":
        focusControl(apiKeyInputRef.current);
        break;
      case "recheck_credential":
        requestSave();
        break;
    }
  };
  const hasSaveFeedback = Boolean(
    credentialErrorPresentation ||
      notice ||
      directOutcomeView ||
      blockedRecord ||
      claudeOutcome ||
      warningCodes.length > 0,
  );

  return (
    <CatalogDetail
      className="fy-models-config-panel"
      ariaLabel={`${label} 模型配置`}
    >
      <ModelsPanelHeader
        title={label}
        summary={
          app === "claude" || app === "codex"
            ? "管理已保存供应商或快速直连配置，切换后立即生效。"
            : "填写服务地址、API Key 与模型 ID，保存后检查是否已采用。"
        }
      />
      {(app === "claude" || app === "codex") && (
        <Suspense fallback={<Spinner label="正在读取连接模式" />}>
          <ProviderModesPanel
            app={app}
            active={active}
            disabled={
              busy ||
              subscriptionBusy ||
              codexVault.saveOnlyBusy ||
              codexVault.isSessionActive ||
              writesBlocked ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            view={modeView}
            onViewChange={setModeView}
            onConfigChanged={() => {
              setErrors({});
            }}
          />
        </Suspense>
      )}
      {app === "codex" && <ByokBackupPanel port={ports.byokBackup} />}
      <div className="fy-models-direct-content" hidden={modeView !== "direct"}>
        {queryPending && <Spinner label={`正在读取 ${label} 配置`} />}
        {queryUnavailable && (
          <InlineNotice tone="error">
            暂时无法读取当前配置，请稍后重试。
          </InlineNotice>
        )}
        {!queryUnavailable &&
          !queryPending &&
          (() => {
            const savedModelId =
              summaryQuery.data?.providers[providerId]?.modelId ??
              savedConnection?.modelId;
            const activeProviderName = currentId
              ? summaryQuery.data?.providers[currentId]?.name
              : undefined;
            const statusLabel = savedModelId
              ? `已配置 · ${savedModelId}`
              : providerExists
                ? "已配置，保存将更新"
                : activeProviderName
                  ? `当前方案 · ${activeProviderName}`
                  : currentId
                    ? "已启用其他方案"
                    : "尚未配置";
            return (
              <div
                className="fy-models-status-grid"
                data-testid={active ? "provider-status" : undefined}
              >
                <div className="fy-models-status-item">
                  <span>当前配置</span>
                  <strong>{statusLabel}</strong>
                </div>
                {providerExists && savedModelId ? (
                  <div className="fy-models-status-item">
                    <span>快速测速</span>
                    <InlineModelProbeButton
                      target={app}
                      providerId={providerId}
                      modelId={savedModelId}
                      configRevision={`${summaryQuery.dataUpdatedAt}:${savedConnection?.baseUrl ?? ""}:${savedConnection?.protocol ?? ""}:${savedConnection?.modelId ?? ""}`}
                      disabled={
                        busy ||
                        fetchBusy ||
                        probeBusy ||
                        codexVault.saveOnlyBusy ||
                        codexVault.isSessionActive
                      }
                    />
                  </div>
                ) : null}
                {app === "codex" && summaryQuery.data ? (
                  <div
                    className="fy-models-status-item fy-models-source-entry"
                    style={{ margin: 0 }}
                  >
                    <span>官方账号</span>
                    <Button
                      onClick={() => {
                        const descriptor =
                          agentReturnDescriptorFromManagementSearch(search);
                        const path = "/auth?consumer=codex&view=connections";
                        navigate(
                          descriptor
                            ? appendAgentReturnToPath(path, descriptor)
                            : path,
                        );
                      }}
                    >
                      管理 Codex 账号与认证
                    </Button>
                  </div>
                ) : null}
              </div>
            );
          })()}

        {app === "codex" && summaryQuery.data ? (
          <CodexSavePlanWorkspace
            saveButtonRef={saveButtonRef}
            onApplyStart={() => rememberSave(codexSavePlan?.planId)}
            onPlanWriting={reportPlanWriting}
            key={codexSavePlan?.planId ?? "codex-save-preview"}
            active={active}
            initialJob={codexAutoJob}
            canApply={!writesBlocked}
            onUnobservedApply={handleUnobservedCodexApply}
            writeTargets={codexWriteTargets}
            request={codexSaveRequest}
            requestHeaderDraft={codexHeaderDraft}
            credentialStorage={codexCredentialStorage}
            plan={codexSavePlan}
            previewError={codexSavePreviewError}
            headerApplyBusy={codexHeaderApplyBusy}
            headerApplyError={codexHeaderApplyError}
            onRefreshHeaderPreview={() =>
              void handleRefreshCodexHeaderPreview()
            }
            onConfirmWithHeaderApproval={handleConfirmWithHeaderApproval}
            onRecheckUnknownHeaders={() => void handleRecheckUnknownHeaders()}
            onApplyError={(code) => {
              if (!mountedRef.current) return;
              codexVault.handlePlanCredentialFailure(code);
              if (isCredentialChangePlanErrorCode(code)) {
                handleCodexSaveDismiss();
                presentCredentialError(code);
              }
            }}
            onCredentialAction={handleCredentialAction}
            onPlanChange={handleCodexSavePlanChange}
            onTerminal={handleCodexSaveTerminal}
            onDismiss={handleCodexSaveDismiss}
          />
        ) : null}

        <section
          className="fy-models-section"
          aria-label={`${label} 快速直连配置`}
        >
          <div className="fy-models-collapsible-header fy-models-config-heading">
            <div>
              <h3 className="fy-models-section-title">快速直连配置</h3>
              <p className="fy-models-muted">
                直接填写服务地址、API Key 和模型 ID，保存并设为当前配置。
              </p>
            </div>
            <div className="fy-models-commit" data-testid="models-commit">
              {hasUnsavedDraft ? <Badge tone="warning">待保存</Badge> : null}
              {app === "codex" ? (
                <ChangePlanReceipts
                  active={active && modeView === "direct"}
                  operation="codex_provider_upsert_and_switch"
                  buttonRef={receiptButtonRef}
                />
              ) : null}
              <Button
                ref={saveButtonRef}
                className="fy-control-button-primary fy-models-commit-button"
                disabled={
                  busy ||
                  subscriptionBusy ||
                  probeBusy ||
                  codexVault.saveOnlyBusy ||
                  codexVault.isSessionActive ||
                  codexVault.saveBlockedByVault ||
                  writesBlocked ||
                  queryPending ||
                  queryUnavailable ||
                  !hasUnsavedDraft ||
                  Boolean(codexSaveRequest || codexSavePlan) ||
                  (app !== "claude" &&
                    (summaryQuery.data?.writeTargets.length ?? 0) === 0)
                }
                onClick={() => requestSave()}
              >
                {busy
                  ? "配置中…"
                  : writesBlocked
                    ? "暂时无法确认当前设置"
                    : "保存并设为当前配置"}
              </Button>
            </div>
          </div>

          {hasSaveFeedback ? (
            <div
              ref={saveFeedbackRef}
              tabIndex={-1}
              className="fy-models-save-feedback"
              data-testid="models-save-feedback"
              aria-live={
                credentialErrorPresentation || notice?.tone === "error"
                  ? "assertive"
                  : "polite"
              }
              aria-atomic="true"
            >
              {credentialErrorPresentation ? (
                <InlineNotice tone="error">
                  <div className="fy-models-save-feedback-body">
                    <strong>{credentialErrorPresentation.title}</strong>
                    <p>{credentialErrorPresentation.description}</p>
                    <div className="fy-models-actions">
                      {credentialErrorPresentation.action.kind !==
                      "recheck_credential" ? (
                        <Button
                          disabled={busy}
                          onClick={() =>
                            handleCredentialAction(
                              credentialErrorPresentation.action.kind,
                            )
                          }
                        >
                          {credentialErrorPresentation.action.label}
                        </Button>
                      ) : null}
                      <Button
                        className="fy-control-button-primary"
                        disabled={
                          busy ||
                          codexVault.saveOnlyBusy ||
                          codexVault.isSessionActive ||
                          codexVault.saveBlockedByVault ||
                          writesBlocked
                        }
                        onClick={() => requestSave()}
                      >
                        {credentialErrorPresentation.retryLabel}
                      </Button>
                    </div>
                  </div>
                </InlineNotice>
              ) : null}
              <NoticeView notice={notice} />
              {blockedRecord && !directOutcomeView && (
                <InlineNotice tone="warning">
                  当前应用的配置还需核对，已暂停写入。
                  <Button
                    disabled={busy}
                    onClick={() => void handleRecheckDirect()}
                  >
                    重新检查
                  </Button>
                </InlineNotice>
              )}
              {recheckFeedback && !recheckFeedback.ok ? (
                <InlineNotice tone="warning">
                  <p>{recheckFeedback.message}</p>
                  {recheckFeedback.requiresExplicitConfirm ? (
                    <div className="fy-models-actions">
                      <Button
                        disabled={busy}
                        onClick={() => void handleRecheckDirect(true)}
                      >
                        我已核对文件，解除限制
                      </Button>
                    </div>
                  ) : null}
                </InlineNotice>
              ) : null}
              {directOutcomeView && (
                <div data-testid="provider-write-outcome">
                  <div className="fy-models-actions">
                    <Badge tone={directOutcomeView.badgeTone}>
                      {directOutcomeView.badgeLabel}
                    </Badge>
                    {directOutcomeView.outcome === "not_written" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails ? "收起设置信息" : "检查设置"}
                        </Button>
                        {directOutcomeView.canRetryFresh && !writesBlocked ? (
                          <Button
                            className="fy-control-button-primary"
                            disabled={busy}
                            onClick={requestSave}
                          >
                            重试
                          </Button>
                        ) : (
                          <Button
                            disabled={busy}
                            onClick={() => void handleRecheckDirect()}
                          >
                            重新检查
                          </Button>
                        )}
                      </>
                    ) : directOutcomeView.outcome === "rollback_verified" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails ? "收起详情" : "查看详情"}
                        </Button>
                        {!writesBlocked ? (
                          <Button
                            className="fy-control-button-primary"
                            disabled={busy}
                            onClick={requestSave}
                          >
                            重试
                          </Button>
                        ) : null}
                      </>
                    ) : directOutcomeView.outcome === "rollback_failed" ? (
                      <>
                        <Button
                          disabled={busy}
                          onClick={() => setShowDirectDetails((prev) => !prev)}
                        >
                          {showDirectDetails
                            ? "收起受影响文件"
                            : "查看受影响文件"}
                        </Button>
                        <Button
                          className="fy-control-button-primary"
                          disabled={busy}
                          onClick={() => void handleRecheckDirect()}
                        >
                          重新检查
                        </Button>
                      </>
                    ) : (
                      <Button
                        className="fy-control-button-primary"
                        disabled={busy}
                        onClick={() => void handleRecheckDirect()}
                      >
                        重新检查
                      </Button>
                    )}
                  </div>
                  {showDirectDetails ? (
                    <InlineNotice tone="info">
                      {directOutcomeView.stageLabel
                        ? `中断阶段：${directOutcomeView.stageLabel}。`
                        : null}
                      {(summaryQuery.data?.writeTargets.length ?? 0) > 0 ? (
                        <>
                          涉及文件：
                          {summaryQuery
                            .data!.writeTargets.map((item) => item.path)
                            .join("、")}
                          。
                        </>
                      ) : null}
                    </InlineNotice>
                  ) : null}
                </div>
              )}
              {claudeOutcome && (
                <ul aria-label="Claude 文件保存结果">
                  {claudeOutcome.files.map((file) => (
                    <li key={file.target}>
                      {file.target === "claude_settings"
                        ? "settings.json"
                        : ".claude.json"}
                      ：
                      {
                        {
                          applied: "已写入",
                          unchanged: "保持不变",
                          rolledBack: "未完成，已保留或还原此前内容",
                          conflict: "存在外部改动，未覆盖",
                          notAttempted: "未写入",
                          unknown: "待确认",
                        }[file.state]
                      }
                    </li>
                  ))}
                </ul>
              )}
              {warningCodes.length > 0 && (
                <InlineNotice tone="warning">
                  <strong>Codex 使用提示</strong>
                  <ul className="fy-models-warning-list">
                    {warningCodes.map((code) => (
                      <li key={code}>{WARNING_COPY[code]}</li>
                    ))}
                  </ul>
                </InlineNotice>
              )}
            </div>
          ) : null}

          <div className="fy-models-form">
            <ProviderApiFields
              app={app}
              baseUrl={baseUrl}
              protocol={protocol}
              saved={Object.values(summaryQuery.data?.providers ?? {})}
              disabled={
                busy ||
                fetchBusy ||
                probeBusy ||
                codexVault.saveOnlyBusy ||
                writesBlocked ||
                Boolean(codexSaveRequest || codexSavePlan)
              }
              error={errors.protocol}
              onFill={fillApiForm}
              onProtocolChange={(next) => {
                setProtocol(next);
                if (next !== "responses") {
                  setImageExtension(false);
                  setWebsockets(false);
                }
                codexVault.onSensitiveDraftChange("protocol");
                clearPendingDirectWrite();
                draftCommit.markDirty();
              }}
            />
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-name`}>配置名称</label>
              <Input
                ref={nameInputRef}
                disabled={editingBlocked}
                id={`${app}-quick-setup-name`}
                name={`${app}-quick-setup-name`}
                value={name}
                onChange={(event) => {
                  setName(event.target.value);
                  setErrors((current) =>
                    current.name ? { ...current, name: undefined } : current,
                  );
                  clearPendingDirectWrite();
                  draftCommit.markDirty();
                }}
                aria-invalid={Boolean(errors.name)}
                aria-describedby={
                  errors.name ? `${app}-quick-setup-name-error` : undefined
                }
              />
              {errors.name && (
                <span
                  id={`${app}-quick-setup-name-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.name}
                </span>
              )}
            </div>
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-base-url`}>服务地址</label>
              <Input
                ref={baseUrlInputRef}
                disabled={editingBlocked}
                id={`${app}-quick-setup-base-url`}
                name={`${app}-quick-setup-base-url`}
                type="url"
                value={baseUrl}
                onChange={(event) => {
                  const nextUrl = event.target.value;
                  baseUrlRef.current = nextUrl;
                  setBaseUrl(nextUrl);
                  setErrors((current) =>
                    current.baseUrl
                      ? { ...current, baseUrl: undefined }
                      : current,
                  );
                  fetchSeqRef.current += 1;
                  setFetchBusy(false);
                  codexVault.onSensitiveDraftChange("baseUrl");
                  clearPendingDirectWrite();
                  draftCommit.markDirty();
                }}
                placeholder={
                  app === "claude"
                    ? "https://gateway.example"
                    : "https://gateway.example/v1"
                }
                autoComplete="off"
                spellCheck={false}
                aria-invalid={Boolean(errors.baseUrl)}
                aria-describedby={
                  [
                    errors.baseUrl ? `${app}-quick-setup-base-url-error` : null,
                    app === "claude" && claudeBaseUrlHasExplicitV1Path(baseUrl)
                      ? `${app}-quick-setup-base-url-v1-warning`
                      : null,
                  ]
                    .filter(Boolean)
                    .join(" ") || undefined
                }
              />
              {errors.baseUrl && (
                <span
                  id={`${app}-quick-setup-base-url-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.baseUrl}
                </span>
              )}
              {app === "claude" && claudeBaseUrlHasExplicitV1Path(baseUrl) ? (
                <FieldFeedback
                  id={`${app}-quick-setup-base-url-v1-warning`}
                  notice={{
                    tone: "warning",
                    title: CLAUDE_EXPLICIT_V1_WARNING,
                  }}
                />
              ) : null}
            </div>
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-api-key`}>API Key</label>
              {canRetainCodexCredential && (
                <p className="fy-models-muted">
                  留空保留已保存的 API Key，填写新值会替换它。
                </p>
              )}
              <SecretInput
                ref={apiKeyInputRef}
                disabled={editingBlocked}
                id={`${app}-quick-setup-api-key`}
                name={`${app}-quick-setup-api-key`}
                value={apiKey}
                onChange={(event) => setApiKey(event.target.value)}
                autoComplete="off"
                spellCheck={false}
                aria-invalid={Boolean(errors.apiKey)}
                aria-describedby={
                  errors.apiKey ? `${app}-quick-setup-api-key-error` : undefined
                }
                revealLabel="显示 API Key"
                hideLabel="隐藏 API Key"
              />
              {app === "codex" ? (
                <p className="fy-models-secret-warning" data-tone="neutral">
                  本地配置文件与备份包内含明文密钥，请勿分享这些文件。
                </p>
              ) : null}
              {errors.apiKey && (
                <span
                  ref={apiKeyErrorRef}
                  id={`${app}-quick-setup-api-key-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.apiKey}
                </span>
              )}
            </div>
            {app === "codex" ? (
              <CodexCredentialStorageSection
                vaultStatus={codexVault.vaultStatus}
                nativeUnavailable={codexVault.nativeUnavailable}
                recoveryDismissed={codexVault.recoveryDismissed}
                recoveryNative={codexVault.recoveryNative}
                recoveryHasExisting={codexVault.recoveryHasExisting}
                recoveryRequiresDisk={codexVault.recoveryRequiresDisk}
                isSessionActive={codexVault.isSessionActive}
                isLocalVaultSelected={codexVault.isLocalVaultSelected}
                plaintextConfirmed={codexVault.plaintextConfirmed}
                canSaveOnly={codexVault.canSaveOnly}
                saveOnlyBusy={codexVault.saveOnlyBusy}
                saveOnlyDisabledReason={codexVault.saveOnlyDisabledReason}
                controlsDisabled={
                  busy ||
                  fetchBusy ||
                  probeBusy ||
                  subscriptionBusy ||
                  writesBlocked ||
                  Boolean(codexSaveRequest || codexSavePlan)
                }
                endSessionDisabled={
                  busy ||
                  subscriptionBusy ||
                  writesBlocked ||
                  codexVault.saveOnlyBusy ||
                  Boolean(codexSaveRequest || codexSavePlan)
                }
                onRecoveryAction={codexVault.handleRecoveryAction}
                onCancelRecovery={() => {
                  fetchSeqRef.current += 1;
                  setFetchBusy(false);
                  codexVault.handleCancelRecovery();
                }}
                onReopenRecovery={() => {
                  fetchSeqRef.current += 1;
                  setFetchBusy(false);
                  codexVault.handleReopenRecovery();
                }}
                onEndSession={() => {
                  fetchSeqRef.current += 1;
                  setFetchBusy(false);
                  codexVault.handleEndSession();
                }}
                onPlaintextConfirmedChange={codexVault.setPlaintextConfirmed}
                onSaveOnly={() => void codexVault.handleSaveOnly()}
              />
            ) : null}
            <div className="fy-control-field">
              <label htmlFor={`${app}-quick-setup-model-id`}>模型 ID</label>
              <div className="fy-models-id-with-icon">
                <ModelVendorIcon modelId={modelId} />
                <Input
                  ref={modelIdInputRef}
                  disabled={editingBlocked}
                  id={`${app}-quick-setup-model-id`}
                  name={`${app}-quick-setup-model-id`}
                  value={modelId}
                  onChange={(event) => {
                    setModelId(event.target.value);
                    setErrors((current) =>
                      current.modelId
                        ? { ...current, modelId: undefined }
                        : current,
                    );
                    clearPendingDirectWrite();
                    draftCommit.markDirty();
                  }}
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={Boolean(errors.modelId)}
                  aria-describedby={
                    errors.modelId
                      ? `${app}-quick-setup-model-id-error`
                      : undefined
                  }
                />
              </div>
              {errors.modelId && (
                <span
                  id={`${app}-quick-setup-model-id-error`}
                  className="fy-control-field-error"
                  role="alert"
                >
                  {errors.modelId}
                </span>
              )}
            </div>
            <div className="fy-models-form-wide">
              <div className="fy-models-actions">
                <ModelConnectivityTest
                  searchId={`${app}-probe-search`}
                  modelIds={selectableModelIds}
                  defaultModelId={modelId}
                  targetLabel={label}
                  protocolLabel={API_PROTOCOL_LABELS[protocol]}
                  ownedByById={ownedByById}
                  disabled={
                    busy ||
                    fetchBusy ||
                    codexVault.saveOnlyBusy ||
                    codexVault.isSessionActive ||
                    writesBlocked ||
                    restrictedPlan
                  }
                  resetVersion={draftCommit.resetVersion}
                  onPrepare={prepareModelProbe}
                  onBusyChange={setProbeBusy}
                  onStatus={(requestId) =>
                    ports.providers.getModelProbeStatus(requestId)
                  }
                  onCancel={(requestId) =>
                    ports.providers.cancelModelProbe(requestId)
                  }
                  onProbe={(selectedModelId, requestId) =>
                    ports.providers.checkModel({
                      requestId,
                      app,
                      baseUrl: baseUrl.trim(),
                      apiKey: apiKeyRef.current.trim(),
                      modelId: selectedModelId,
                      protocol,
                      ...(app === "codex"
                        ? { codexImageExtension: imageExtension }
                        : {}),
                    })
                  }
                />
                <Button
                  disabled={
                    busy ||
                    fetchBusy ||
                    probeBusy ||
                    codexVault.saveOnlyBusy ||
                    writesBlocked ||
                    restrictedPlan
                  }
                  onClick={() => void fetchProviderModels()}
                >
                  {fetchBusy ? "读取中…" : "拉取模型"}
                </Button>
              </div>
            </div>
            {restrictedPlan && (
              <div className="fy-models-form-wide">
                <InlineNotice tone="info">
                  此套餐请在允许的目标编程工具中验证；本页不发送模型拉取或测试请求。
                </InlineNotice>
              </div>
            )}
            <div className="fy-models-form-wide">
              <GroupedModelChips
                ids={selectableModelIds}
                selectedId={modelId}
                onSelect={
                  editingBlocked
                    ? undefined
                    : (id) => {
                        setModelId(id);
                        clearPendingDirectWrite();
                        draftCommit.markDirty();
                      }
                }
                removable
                removeDisabled={
                  editingBlocked || busy || fetchBusy || probeBusy
                }
                ownedByById={ownedByById}
                onRemove={(id) => {
                  setFetchedModelIds((current) =>
                    current.filter((item) => item !== id),
                  );
                  if (modelId === id) {
                    setModelId("");
                    clearPendingDirectWrite();
                    draftCommit.markDirty();
                  }
                }}
                emptyLabel="尚未拉取模型。可点击拉取，或手动填入模型 ID。"
              />
            </div>
            {app === "codex" && (
              <div
                className="fy-models-codex-features"
                data-testid="codex-features"
              >
                <div className="fy-models-checkbox-row">
                  <Checkbox
                    disabled={editingBlocked || protocol !== "responses"}
                    checked={imageExtension}
                    onCheckedChange={(checked) => {
                      clearPendingDirectWrite();
                      setImageExtension(checked);
                      draftCommit.markDirty();
                    }}
                    label="启用内置生图扩展"
                  />
                  <span>启用内置生图扩展</span>
                </div>
                <div className="fy-models-checkbox-row">
                  <Checkbox
                    disabled={editingBlocked || protocol !== "responses"}
                    checked={websockets}
                    onCheckedChange={(checked) => {
                      clearPendingDirectWrite();
                      setWebsockets(checked);
                      draftCommit.markDirty();
                    }}
                    label="启用 WebSocket 传输"
                  />
                  <span>启用 WebSocket 传输</span>
                </div>
              </div>
            )}
            <CustomHeadersSection
              app={app}
              baseUrl={baseUrl}
              rows={headerRows}
              summaryOrigin={headerSummary?.origin ?? ""}
              loadState={headerLoadState}
              loadError={headerLoadError}
              rowErrors={headerRowErrors}
              summaryError={headerSummaryError}
              authorizedByRowId={authorizedByRowId}
              backendOriginRequiredRowIds={backendOriginRequiredRowIds}
              credentialStore={headerCredentialStore}
              disabled={
                busy ||
                fetchBusy ||
                probeBusy ||
                codexVault.saveOnlyBusy ||
                writesBlocked ||
                codexHeaderApplyBusy ||
                Boolean(codexSaveRequest || codexSavePlan)
              }
              retryingCredentials={retryingHeaderCredentials}
              forceExpanded={forceExpandHeaders}
              draftTrialSlot={
                app === "codex" && headerLoadState !== "native_only" ? (
                  <CodexDraftProbeDialog
                    originRef={draftProbeOriginRef}
                    baseUrl={baseUrl}
                    modelId={modelId}
                    protocolLabel={API_PROTOCOL_LABELS[protocol]}
                    rows={headerRows}
                    disabled={
                      busy ||
                      fetchBusy ||
                      probeBusy ||
                      codexVault.saveOnlyBusy ||
                      writesBlocked ||
                      restrictedPlan ||
                      Boolean(codexSaveRequest || codexSavePlan)
                    }
                    resetVersion={`${draftCommit.resetVersion}:${codexVault.sessionEpoch}`}
                    onPrepare={() => {
                      if (restrictedPlan) return false;
                      if (!isHttpUrl(baseUrl.trim())) {
                        setErrors((current) => ({
                          ...current,
                          baseUrl: invalidBaseUrlMessage(app),
                        }));
                        baseUrlInputRef.current?.focus();
                        return false;
                      }
                      if (
                        !codexVault.isSessionActive &&
                        !apiKeyRef.current.trim() &&
                        !canRetainCodexCredential
                      ) {
                        setErrors((current) => ({
                          ...current,
                          apiKey: "请输入 API Key",
                        }));
                        apiKeyInputRef.current?.focus();
                        return false;
                      }
                      if (!codexVault.isSessionActive) {
                        const credError = providerApiCredentialError(
                          baseUrl,
                          apiKeyRef.current,
                          protocol,
                        );
                        if (credError) {
                          setErrors((current) => ({
                            ...current,
                            apiKey: credError,
                          }));
                          return false;
                        }
                      }
                      if (!modelId.trim()) {
                        setErrors((current) => ({
                          ...current,
                          modelId: "请输入模型 ID",
                        }));
                        modelIdInputRef.current?.focus();
                        return false;
                      }
                      return validateAndBuildCodexHeaderDraft() !== null;
                    }}
                    onProbe={async () => {
                      const draft = validateAndBuildCodexHeaderDraft();
                      if (!draft) {
                        throw new Error("Provider header draft is invalid");
                      }
                      const useSession = codexVault.isSessionActive;
                      const capturedEpoch = codexVault.sessionEpochRef.current;
                      try {
                        const result = await ports.providers.probeCodexDraft(
                          useSession
                            ? {
                                baseUrl: baseUrl.trim(),
                                apiKey: "",
                                modelId: modelId.trim(),
                                protocol:
                                  protocol === "chat" ? "chat" : "responses",
                                requestHeaderDraft: draft,
                                useSession: true,
                              }
                            : {
                                baseUrl: baseUrl.trim(),
                                apiKey: apiKeyRef.current.trim(),
                                modelId: modelId.trim(),
                                protocol:
                                  protocol === "chat" ? "chat" : "responses",
                                requestHeaderDraft: draft,
                              },
                        );
                        if (
                          codexVault.sessionEpochRef.current !== capturedEpoch
                        ) {
                          throw new Error("Session changed");
                        }
                        return result;
                      } catch (cause) {
                        if (
                          useSession &&
                          codexVault.sessionEpochRef.current === capturedEpoch
                        ) {
                          void codexVault.handleSessionFetchFailure();
                        }
                        throw cause;
                      }
                    }}
                    onHeaderError={(error) =>
                      applyBackendHeaderError(error, headerRows)
                    }
                  />
                ) : null
              }
              onAddRow={() => {
                const nextRows = [
                  ...headerRows,
                  createEmptyHeaderRow(headerRows.map((item) => item.id)),
                ];
                setHeaderRows(nextRows);
                markHeadersChanged(nextRows);
              }}
              onUpdateRow={(updated) => {
                const nextRows = headerRows.map((item) =>
                  item.id === updated.id ? updated : item,
                );
                setHeaderRows(nextRows);
                markHeadersChanged(nextRows);
              }}
              onRemoveRow={(rowId) => {
                const nextRows = headerRows.filter((item) => item.id !== rowId);
                setHeaderRows(nextRows);
                setAuthorizedByRowId((current) => {
                  const copy = { ...current };
                  delete copy[rowId];
                  return copy;
                });
                setBackendOriginRequiredRowIds((current) => {
                  if (!current.has(rowId)) return current;
                  const next = new Set(current);
                  next.delete(rowId);
                  return next;
                });
                markHeadersChanged(nextRows);
              }}
              onToggleOriginAuth={(rowId, origin, authorized) => {
                setAuthorizedByRowId((current) => {
                  const next = { ...current };
                  if (authorized) next[rowId] = origin;
                  else delete next[rowId];
                  return next;
                });
                setHeaderRowErrors((current) => {
                  if (!current[rowId]) return current;
                  const copy = { ...current };
                  delete copy[rowId];
                  return copy;
                });
                setHeaderSummaryError(null);
                codexVault.onSensitiveDraftChange("headers");
                clearPendingDirectWrite();
                draftCommit.markDirty();
              }}
              onCredentialStoreChange={(store) => {
                setHeaderCredentialStore(store);
                markHeadersChanged(headerRows, store);
              }}
              onReload={() =>
                void loadCodexHeaderSummary({ forceSyncRows: false })
              }
              onRetryCredentials={() => void handleRetryHeaderCredentials()}
            />
          </div>
        </section>

        {app === "claude" || app === "codex" || app === "grokbuild" ? (
          <XaiSubscriptionSection
            key={app}
            app={app}
            active={active}
            collapsible
            defaultExpanded={false}
            disabled={
              busy ||
              fetchBusy ||
              probeBusy ||
              subscriptionBusy ||
              codexVault.saveOnlyBusy ||
              codexVault.isSessionActive ||
              writesBlocked ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            writeTargets={summaryQuery.data?.writeTargets ?? []}
            recoveryDisabled={
              busy ||
              fetchBusy ||
              probeBusy ||
              subscriptionBusy ||
              codexVault.saveOnlyBusy ||
              codexVault.isSessionActive ||
              Boolean(codexSaveRequest || codexSavePlan)
            }
            onBeginRecovery={() => {
              if (
                writeLock.current ||
                busy ||
                fetchBusy ||
                probeBusy ||
                codexVault.saveOnlyBusy ||
                codexVault.isSessionActive ||
                codexSaveRequest ||
                codexSavePlan
              )
                return false;
              writeLock.current = true;
              setSubscriptionBusy(true);
              return true;
            }}
            onRecoveryConfirmed={() => onRecoverWrites(app)}
            onBeginWrite={() => {
              if (
                writeLock.current ||
                writesBlocked ||
                codexVault.saveOnlyBusy ||
                codexVault.isSessionActive
              )
                return false;
              writeLock.current = true;
              setSubscriptionBusy(true);
              return true;
            }}
            onEndWrite={() => {
              writeLock.current = false;
              void refreshProviderModes();
              if (mountedRef.current) setSubscriptionBusy(false);
            }}
            onUnconfirmed={() => onBlockWrites(app)}
          />
        ) : null}
      </div>
    </CatalogDetail>
  );
}
